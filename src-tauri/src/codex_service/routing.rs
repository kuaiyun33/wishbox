//! Codex 服务账号调度引擎：10 种策略、命名池/Key 范围、会话亲和、额度下限保护、并发限制与健康冷却追踪。

use super::models::*;
use super::protocol::matches_any_pattern;
use super::store::now_ms;
use crate::accounts::{AccountProfile, DetectedLimit, parse_time};
use chrono::Utc;
use rand::seq::SliceRandom;
use sha2::{Digest, Sha256};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering};

/// 账号运行时冷却类型（对齐 cockpit-tools 的硬/软冷却分层）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CooldownKind {
    /// 确认额度耗尽（硬冷却）：即使开启 `disable_cooling` 仍阻止调度，直到到期、额度刷新确认可用或手动恢复。
    ConfirmedQuota,
    /// 瞬时/可绕过冷却（软冷却）：有其他健康账号时优先切号；池中无健康账号时由 `soft_fallback` 自动兜底放行。
    Soft,
}

/// 写入上游失败冷却时的附加分类信息。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FailureCooldownOptions {
    /// 上游 `Retry-After` / `resets_in_seconds` / `resets_at` 解析出的等待毫秒数。
    pub(crate) retry_after_ms: Option<i64>,
    /// 上游 429 是否已确认为真实额度耗尽（如 `usage_limit_reached` / `insufficient_quota`）。
    pub(crate) confirmed_quota: bool,
    /// 上游 429 是否为瞬时限流/容量抖动（默认短冷却 1s，属软冷却）。
    pub(crate) transient_rate_limit: bool,
}

#[derive(Debug, Clone, Default)]
struct ModelSoftHealthEntry {
    consecutive_failures: u32,
    backoff_level: u8,
    last_failure_at: Option<i64>,
    last_failure_status: Option<u16>,
    last_failure_category: Option<String>,
    last_failure_message: Option<String>,
    cooldown_until_ms: Option<i64>,
    cooldown_recorded_at_ms: Option<i64>,
    overload_strikes: u8,
    last_overload_at: Option<i64>,
    overload_demote_until_ms: Option<i64>,
}

#[derive(Debug, Clone, Default)]
struct RuntimeHealthEntry {
    active_connections: u32,
    last_dispatch_order: u64,
    consecutive_failures: u32,
    backoff_level: u8,
    non_quota_failures: u8,
    last_success_at: Option<i64>,
    last_failure_at: Option<i64>,
    last_failure_status: Option<u16>,
    last_failure_category: Option<String>,
    last_failure_message: Option<String>,
    cooldown_until_ms: Option<i64>,
    cooldown_recorded_at_ms: Option<i64>,
    cooldown_kind: Option<CooldownKind>,
    /// 当前活跃冷却是否源自上游过载 / 5xx / 瞬时限流等非账号故障，供动态收敛冷却上限使用。
    cooldown_is_transient: bool,
    /// 最近上游过载/瞬时限流的连续命中次数（独立于 UI 冷却倒计时，用于调度降权；成功一次或手动恢复即清零）。
    overload_strikes: u8,
    /// 最近一次触发上游过载/瞬时限流的时间戳（用于按时间窗口衰减 `overload_strikes`）。
    last_overload_at: Option<i64>,
    /// 过载优先级降权截止时间（参考上游 `retry-after` 300~360s 并随连续过载递增至最高 10 分钟）。
    /// 期间不阻断账号可用性，但只要池中存在未降权的健康账号便优先走健康账号，防止受限高额度号堵死重试队列。
    overload_demote_until_ms: Option<i64>,
    /// 按模型维度的瞬时软冷却与过载降权（对齐 cockpit-tools `NativeCooldownScope::Model`，
    /// 使单模型容量过载不牵连同一账号对其他模型的可用性）。
    model_soft: HashMap<String, ModelSoftHealthEntry>,
}

const BACKOFF_DECAY_WINDOW_MS: i64 = 5 * 60 * 1000;
const TRANSIENT_UPSTREAM_DELAYS_MS: [i64; 4] = [3_000, 8_000, 15_000, 30_000];
const MAX_QUOTA_BACKOFF_MS: i64 = 1_800_000;
const MIN_CONFIRMED_QUOTA_HINT_MS: i64 = 10_000;
const AUTH_FAILURE_COOLDOWN_MS: i64 = 60_000;
const TRANSIENT_STREAK_FLOOR_MS: i64 = 15_000;
const DEFAULT_TRANSIENT_RATE_LIMIT_MS: i64 = 1_000;
const OVERLOAD_DEMOTE_DELAYS_MS: [i64; 4] = [90_000, 180_000, 360_000, 600_000];
const MIN_OVERLOAD_DEMOTE_MS: i64 = 60_000;
const MAX_OVERLOAD_DEMOTE_MS: i64 = 600_000;
const OVERLOAD_STRIKE_DECAY_MS: i64 = 15 * 60 * 1000;
pub(crate) const OVERLOAD_HYDRATE_WINDOW_MS: i64 = 30 * 60 * 1000;

fn normalize_model_scope(model: Option<&str>) -> Option<String> {
    model
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| m.to_ascii_lowercase())
}

fn clear_entry_overload_state(entry: &mut RuntimeHealthEntry) {
    entry.overload_strikes = 0;
    entry.last_overload_at = None;
    entry.overload_demote_until_ms = None;
    for model_entry in entry.model_soft.values_mut() {
        model_entry.overload_strikes = 0;
        model_entry.last_overload_at = None;
        model_entry.overload_demote_until_ms = None;
    }
}

fn compute_effective_strikes(
    strikes: u8,
    last_overload_at: Option<i64>,
    demote_until_ms: Option<i64>,
    now: i64,
) -> u8 {
    if strikes == 0 {
        return 0;
    }
    if demote_until_ms.is_some_and(|u| u > now) {
        return strikes;
    }
    let Some(last) = last_overload_at else {
        return 0;
    };
    let elapsed = now.saturating_sub(last).max(0);
    let decayed = (elapsed / OVERLOAD_STRIKE_DECAY_MS).min(i64::from(u8::MAX)) as u8;
    strikes.saturating_sub(decayed)
}

fn effective_overload_strikes_for(
    entry: &RuntimeHealthEntry,
    model_scope: Option<&str>,
    now: i64,
) -> u8 {
    let account_strikes = compute_effective_strikes(
        entry.overload_strikes,
        entry.last_overload_at,
        entry.overload_demote_until_ms,
        now,
    );
    let model_strikes = model_scope
        .and_then(|m| entry.model_soft.get(m))
        .map_or(0, |m| {
            compute_effective_strikes(
                m.overload_strikes,
                m.last_overload_at,
                m.overload_demote_until_ms,
                now,
            )
        });
    account_strikes.max(model_strikes)
}

fn overload_demote_until_for(
    entry: &RuntimeHealthEntry,
    model_scope: Option<&str>,
    now: i64,
) -> Option<i64> {
    let acc = entry.overload_demote_until_ms.filter(|u| *u > now);
    let mdl = model_scope
        .and_then(|m| entry.model_soft.get(m))
        .and_then(|m| m.overload_demote_until_ms)
        .filter(|u| *u > now);
    match (acc, mdl) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// 计算账号在指定模型上的过载降权梯队：
/// - `0`: 正常健康账号（无近期过载记录）
/// - `1`: 过载缓冲窗已到期、待自然衰减或兜底探活（近期有过载但尚未成功恢复）
/// - `2`: 处于活跃过载降权窗口内（对齐上游 `retry-after` 300~360s 等软限流恢复期）
fn overload_demotion_tier_for(
    entry: Option<&RuntimeHealthEntry>,
    model_scope: Option<&str>,
    now: i64,
) -> u8 {
    let Some(entry) = entry else {
        return 0;
    };
    if overload_demote_until_for(entry, model_scope, now).is_some() {
        2
    } else if effective_overload_strikes_for(entry, model_scope, now) > 0 {
        1
    } else {
        0
    }
}

fn record_overload_demotion_fields(
    strikes: &mut u8,
    last_overload_at: &mut Option<i64>,
    demote_until_ms: &mut Option<i64>,
    retry_after_ms: Option<i64>,
    now: i64,
) {
    let prev_effective = compute_effective_strikes(*strikes, *last_overload_at, *demote_until_ms, now);
    let next_strikes = prev_effective.saturating_add(1).min(10);
    let idx = usize::from(next_strikes.saturating_sub(1).min(3));
    let mut demote_ms = OVERLOAD_DEMOTE_DELAYS_MS[idx];
    if let Some(hint) = retry_after_ms.filter(|ms| *ms > 0) {
        demote_ms = demote_ms.max(hint.clamp(MIN_OVERLOAD_DEMOTE_MS, MAX_OVERLOAD_DEMOTE_MS));
    }
    demote_ms = demote_ms.clamp(MIN_OVERLOAD_DEMOTE_MS, MAX_OVERLOAD_DEMOTE_MS);
    let candidate_until = now.saturating_add(demote_ms);
    *strikes = next_strikes;
    *last_overload_at = Some(now);
    *demote_until_ms = Some(
        demote_until_ms
            .filter(|u| *u > now)
            .map_or(candidate_until, |cur| cur.max(candidate_until)),
    );
}

fn record_overload_demotion(entry: &mut RuntimeHealthEntry, retry_after_ms: Option<i64>, now: i64) {
    record_overload_demotion_fields(
        &mut entry.overload_strikes,
        &mut entry.last_overload_at,
        &mut entry.overload_demote_until_ms,
        retry_after_ms,
        now,
    );
}

fn clear_model_soft_failure_state(
    model_entry: &mut ModelSoftHealthEntry,
    reset_backoff: bool,
    clear_overload: bool,
) {
    model_entry.consecutive_failures = 0;
    model_entry.cooldown_until_ms = None;
    model_entry.cooldown_recorded_at_ms = None;
    model_entry.last_failure_status = None;
    model_entry.last_failure_category = None;
    model_entry.last_failure_message = None;
    if reset_backoff {
        model_entry.backoff_level = 0;
    }
    if clear_overload {
        model_entry.overload_strikes = 0;
        model_entry.last_overload_at = None;
        model_entry.overload_demote_until_ms = None;
    }
}

/// 清空条目的活跃冷却与对外失败字段。`reset_backoff` 为 true 时同步清零退避阶梯；
/// `clear_overload` 为 true 时同步清零过载降权记录（仅用于成功恢复、手动恢复或禁用冷却，自然冷却到期不误清）。
fn clear_entry_failure_state(
    entry: &mut RuntimeHealthEntry,
    reset_backoff: bool,
    clear_overload: bool,
) {
    entry.consecutive_failures = 0;
    entry.cooldown_until_ms = None;
    entry.cooldown_recorded_at_ms = None;
    entry.cooldown_kind = None;
    entry.cooldown_is_transient = false;
    entry.last_failure_status = None;
    entry.last_failure_category = None;
    entry.last_failure_message = None;
    if reset_backoff {
        entry.backoff_level = 0;
        entry.non_quota_failures = 0;
    }
    if clear_overload {
        clear_entry_overload_state(entry);
    }
    for model_entry in entry.model_soft.values_mut() {
        clear_model_soft_failure_state(model_entry, reset_backoff, clear_overload);
    }
    if reset_backoff && clear_overload {
        entry.model_soft.clear();
    }
}

/// 当冷却窗口自然到期时自动清理过期冷却与残留失败标记，避免界面和状态统计永久滞留；
/// 同时独立按过载缓冲窗与衰减周期清理已过期的过载降权，避免短冷却结束就把高频过载号重新顶回队列最前。
fn prune_expired_entry(entry: &mut RuntimeHealthEntry, now: i64) {
    if entry.cooldown_until_ms.is_some_and(|until| until <= now) {
        let reset_backoff = entry
            .last_failure_at
            .is_none_or(|at| now.saturating_sub(at) >= BACKOFF_DECAY_WINDOW_MS);
        entry.consecutive_failures = 0;
        entry.cooldown_until_ms = None;
        entry.cooldown_recorded_at_ms = None;
        entry.cooldown_kind = None;
        entry.cooldown_is_transient = false;
        entry.last_failure_status = None;
        entry.last_failure_category = None;
        entry.last_failure_message = None;
        if reset_backoff {
            entry.backoff_level = 0;
            entry.non_quota_failures = 0;
        }
    } else if entry.cooldown_until_ms.is_none()
        && entry
            .last_failure_at
            .is_some_and(|at| now.saturating_sub(at) >= BACKOFF_DECAY_WINDOW_MS)
    {
        entry.backoff_level = 0;
        entry.non_quota_failures = 0;
    }
    if entry.overload_demote_until_ms.is_some_and(|until| until <= now) {
        entry.overload_demote_until_ms = None;
    }
    if entry.overload_strikes > 0
        && compute_effective_strikes(
            entry.overload_strikes,
            entry.last_overload_at,
            entry.overload_demote_until_ms,
            now,
        ) == 0
    {
        entry.overload_strikes = 0;
        entry.last_overload_at = None;
        entry.overload_demote_until_ms = None;
    }

    entry.model_soft.retain(|_, model_entry| {
        if model_entry.cooldown_until_ms.is_some_and(|until| until <= now) {
            let reset_backoff = model_entry
                .last_failure_at
                .is_none_or(|at| now.saturating_sub(at) >= BACKOFF_DECAY_WINDOW_MS);
            clear_model_soft_failure_state(model_entry, reset_backoff, false);
        } else if model_entry.cooldown_until_ms.is_none()
            && model_entry
                .last_failure_at
                .is_some_and(|at| now.saturating_sub(at) >= BACKOFF_DECAY_WINDOW_MS)
        {
            model_entry.backoff_level = 0;
        }
        if model_entry
            .overload_demote_until_ms
            .is_some_and(|until| until <= now)
        {
            model_entry.overload_demote_until_ms = None;
        }
        if model_entry.overload_strikes > 0
            && compute_effective_strikes(
                model_entry.overload_strikes,
                model_entry.last_overload_at,
                model_entry.overload_demote_until_ms,
                now,
            ) == 0
        {
            model_entry.overload_strikes = 0;
            model_entry.last_overload_at = None;
            model_entry.overload_demote_until_ms = None;
        }
        model_entry.cooldown_until_ms.is_some()
            || model_entry.backoff_level > 0
            || model_entry.overload_strikes > 0
            || model_entry.overload_demote_until_ms.is_some()
    });
}

/// 按账号列表清理过期冷却并返回对应健康快照（仅操作目标范围，避免无关条目被跨时间戳误清理）。
fn snapshot_health_pruned_for(ids: &[String], now: i64) -> HashMap<String, RuntimeHealthEntry> {
    let Ok(mut map) = health_map().lock() else {
        return HashMap::new();
    };
    let mut snapshot = HashMap::with_capacity(ids.len());
    for id in ids {
        if let Some(entry) = map.get_mut(id) {
            prune_expired_entry(entry, now);
            snapshot.insert(id.clone(), entry.clone());
        }
    }
    snapshot
}

#[derive(Debug, Clone)]
struct AffinityEntry {
    account_id: String,
    expires_at_ms: i64,
}

#[derive(Debug, Clone)]
struct TurnStateOwnerEntry {
    account_id: String,
    expires_at_ms: i64,
    /// 为 `false` 表示该粘性令牌关联的原账号已过载/限流/鉴权失败或已切号，
    /// 保留 `account_id` 仅用于跨号剥离检测，不再把会话强行拉回原异常账号。
    routable: bool,
}

static HEALTH_STATE: OnceLock<Mutex<HashMap<String, RuntimeHealthEntry>>> = OnceLock::new();
static AFFINITY_STATE: OnceLock<Mutex<HashMap<String, AffinityEntry>>> = OnceLock::new();
static TURN_STATE_OWNERS: OnceLock<Mutex<HashMap<String, TurnStateOwnerEntry>>> = OnceLock::new();
static IMAGE_INFLIGHT: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
static DISPATCH_LOCK: Mutex<()> = Mutex::new(());
static DISPATCH_ORDER: AtomicU64 = AtomicU64::new(0);

const TURN_STATE_OWNER_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const TURN_STATE_OWNER_MAX_ENTRIES: usize = 4096;

fn health_map() -> &'static Mutex<HashMap<String, RuntimeHealthEntry>> {
    HEALTH_STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn affinity_map() -> &'static Mutex<HashMap<String, AffinityEntry>> {
    AFFINITY_STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn turn_state_owner_map() -> &'static Mutex<HashMap<String, TurnStateOwnerEntry>> {
    TURN_STATE_OWNERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn image_inflight_map() -> &'static Mutex<HashMap<String, u32>> {
    IMAGE_INFLIGHT.get_or_init(|| Mutex::new(HashMap::new()))
}

fn turn_state_digest(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 并发连接 RAII 守卫：释放时自动减少账号活跃连接计数。
pub(crate) struct ConnectionGuard {
    account_id: String,
    is_image: bool,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = health_map().lock()
            && let Some(entry) = map.get_mut(&self.account_id)
        {
            entry.active_connections = entry.active_connections.saturating_sub(1);
        }
        if self.is_image
            && let Ok(mut map) = image_inflight_map().lock()
            && let Some(count) = map.get_mut(&self.account_id)
        {
            *count = count.saturating_sub(1);
        }
    }
}

pub(crate) fn acquire_connection(account_id: &str, is_image: bool) -> ConnectionGuard {
    if let Ok(mut map) = health_map().lock() {
        let entry = map.entry(account_id.to_string()).or_default();
        entry.active_connections = entry.active_connections.saturating_add(1);
        entry.last_dispatch_order = DISPATCH_ORDER.fetch_add(1, Ordering::Relaxed) + 1;
    }
    if is_image && let Ok(mut map) = image_inflight_map().lock() {
        let count = map.entry(account_id.to_string()).or_insert(0);
        *count = count.saturating_add(1);
    }
    ConnectionGuard {
        account_id: account_id.to_string(),
        is_image,
    }
}

#[cfg(test)]
pub(crate) fn mark_account_success(account_id: &str) {
    mark_account_model_success(account_id, None);
}

/// 记录账号（及可选模型）请求成功：清零该模型的软冷却与过载降权，同时释放账号级瞬时软冷却。
pub(crate) fn mark_account_model_success(account_id: &str, model: Option<&str>) {
    let now = now_ms();
    let model_scope = normalize_model_scope(model);
    if let Ok(mut map) = health_map().lock() {
        let entry = map.entry(account_id.to_string()).or_default();
        entry.last_success_at = Some(now);
        if let Some(scope) = model_scope {
            entry.model_soft.remove(&scope);
            entry.non_quota_failures = 0;
            entry.overload_strikes = 0;
            entry.last_overload_at = None;
            entry.overload_demote_until_ms = None;
            if entry.cooldown_kind != Some(CooldownKind::ConfirmedQuota) {
                entry.consecutive_failures = 0;
                entry.backoff_level = 0;
                entry.cooldown_until_ms = None;
                entry.cooldown_recorded_at_ms = None;
                entry.cooldown_kind = None;
                entry.cooldown_is_transient = false;
                entry.last_failure_status = None;
                entry.last_failure_category = None;
                entry.last_failure_message = None;
            }
        } else {
            clear_entry_failure_state(entry, true, true);
        }
    }
}

/// 启动预热单条历史事件（按时间顺序回放，仅恢复 `last_success_at` 与过载降权梯队，不写入 UI 冷却）。
#[derive(Debug, Clone, Copy)]
pub(crate) enum RecentHealthEvent {
    Success(i64),
    Overload { timestamp: i64, retry_after_ms: Option<i64> },
}

/// 从近期请求日志按时间顺序预热内存健康状态（不覆盖当前进程已记录的更新事件，不产生任何 UI 冷却）。
pub(crate) fn hydrate_recent_health_events_at(
    events: &[(String, RecentHealthEvent)],
    now: i64,
) -> usize {
    let Ok(mut map) = health_map().lock() else {
        return 0;
    };
    let mut touched: HashSet<String> = HashSet::new();
    for (account_id, event) in events {
        let id = account_id.trim();
        if id.is_empty() {
            continue;
        }
        let entry = map.entry(id.to_string()).or_default();
        // 避免回放覆盖本进程启动后已经实时产生的新状态
        let event_ts = match *event {
            RecentHealthEvent::Success(ts) => ts,
            RecentHealthEvent::Overload { timestamp, .. } => timestamp,
        };
        let newest_live = entry
            .last_success_at
            .into_iter()
            .chain(entry.last_failure_at)
            .chain(entry.last_overload_at)
            .max();
        if newest_live.is_some_and(|live| live > event_ts) {
            continue;
        }
        match *event {
            RecentHealthEvent::Success(ts) => {
                entry.last_success_at = Some(entry.last_success_at.map_or(ts, |cur| cur.max(ts)));
                clear_entry_overload_state(entry);
            }
            RecentHealthEvent::Overload {
                timestamp,
                retry_after_ms,
            } => {
                record_overload_demotion(entry, retry_after_ms, timestamp);
            }
        }
        touched.insert(id.to_string());
    }
    for id in &touched {
        if let Some(entry) = map.get_mut(id) {
            prune_expired_entry(entry, now);
        }
    }
    touched.len()
}

/// 按 cockpit-tools 冷却策略记录上游失败：
/// - 共享网络抖动、连接/超时、流中断、客户端取消及请求级 4xx（400/普通 404/409/413/422）不冷却账号；
/// - 仅真实上游状态码（401/402/403/408/429/5xx）或本地凭据解密损坏写入冷却；
/// - 确认额度耗尽（429 + `confirmed_quota`）记为硬冷却，不受 `disable_cooling` 绕过；
/// - 上游过载 / 5xx / 瞬时限流属于非账号故障，严格按 `[3s, 8s, 15s, 30s]` 阶梯受 `transient_cooldown_ms` 约束
///   （不直接套用上游 300s+ `retry-after`），且传了 `model` 时仅冷却当前模型，不牵连同账号其他模型；
/// - 其余故障记为短时软冷却，池中无健康账号时允许 `soft_fallback` 自动兜底恢复。
#[allow(clippy::too_many_arguments)]
pub(crate) fn mark_account_model_failure_at(
    account_id: &str,
    model: Option<&str>,
    http_status: Option<u16>,
    category: &str,
    message: &str,
    disable_cooling: bool,
    transient_cooldown_ms: u64,
    options: FailureCooldownOptions,
    now: i64,
) -> bool {
    if account_id.trim().is_empty() {
        return false;
    }
    let is_local_credential_error = http_status.is_none() && category == "credential_error";
    let is_coolable_status = matches!(
        http_status,
        Some(401 | 402 | 403 | 408 | 429 | 500..=599)
    );
    if !is_coolable_status && !is_local_credential_error {
        return false;
    }

    let is_confirmed_quota = http_status == Some(429) && options.confirmed_quota;
    if disable_cooling && !is_confirmed_quota {
        return false;
    }

    let is_transient_upstream = matches!(http_status, Some(408 | 500..=599));
    let is_transient_rate_limit = http_status == Some(429) && options.transient_rate_limit;
    let transient_cap_ms = transient_cooldown_ms.min(MAX_TRANSIENT_COOLDOWN_MS) as i64;
    let model_scope = normalize_model_scope(model);

    let Ok(mut map) = health_map().lock() else {
        return false;
    };
    let entry = map.entry(account_id.to_string()).or_default();
    prune_expired_entry(entry, now);

    let active_confirmed_quota = entry.cooldown_kind == Some(CooldownKind::ConfirmedQuota)
        && entry.cooldown_until_ms.is_some_and(|until| until > now);
    // 已确认额度耗尽的硬冷却不能被非 429 的软错误覆盖或缩短。
    if active_confirmed_quota && !is_confirmed_quota {
        if !is_transient_upstream {
            entry.non_quota_failures = 0;
        }
        return false;
    }

    // 按模型维度的瞬时上游过载 / 5xx / 瞬时限流（对齐 cockpit-tools `NativeCooldownScope::Model`）
    if (is_transient_upstream || is_transient_rate_limit)
        && let Some(scope) = model_scope
    {
        if is_transient_upstream {
            entry.non_quota_failures = entry.non_quota_failures.saturating_add(1);
        } else {
            entry.non_quota_failures = 0;
        }
        let m_entry = entry.model_soft.entry(scope).or_default();
        record_overload_demotion_fields(
            &mut m_entry.overload_strikes,
            &mut m_entry.last_overload_at,
            &mut m_entry.overload_demote_until_ms,
            options.retry_after_ms,
            now,
        );
        if transient_cap_ms <= 0 {
            return false;
        }
        let delay = if is_transient_rate_limit {
            let min_delay = DEFAULT_TRANSIENT_RATE_LIMIT_MS.min(transient_cap_ms);
            options
                .retry_after_ms
                .filter(|ms| *ms > 0)
                .unwrap_or(min_delay)
                .clamp(min_delay, transient_cap_ms)
        } else {
            // 对齐 cockpit-tools：503/5xx 严格按 [3s, 8s, 15s, 30s] 阶梯退避，不直接套用上游 300s+ retry-after
            let prev_was_transient = matches!(m_entry.last_failure_status, Some(408 | 500..=599));
            let level = if prev_was_transient {
                m_entry.backoff_level
            } else {
                0
            };
            let d = TRANSIENT_UPSTREAM_DELAYS_MS[usize::from(level.min(3))];
            m_entry.backoff_level = level.saturating_add(1).min(3);
            d.min(transient_cap_ms)
        };
        let candidate = now.saturating_add(delay);
        let prev_until = m_entry
            .cooldown_until_ms
            .filter(|u| *u > now)
            .map(|cur| cur.min(now.saturating_add(transient_cap_ms)));
        let merged = prev_until.map_or(candidate, |cur| cur.max(candidate));
        m_entry.consecutive_failures = m_entry.consecutive_failures.saturating_add(1);
        m_entry.last_failure_at = Some(now);
        m_entry.last_failure_status = http_status;
        m_entry.last_failure_category = Some(category.to_string());
        m_entry.last_failure_message = Some(message.chars().take(240).collect());
        m_entry.cooldown_recorded_at_ms = Some(now);
        m_entry.cooldown_until_ms = Some(merged);

        // 连续 >= 3 次 5xx 才施加账号级 15s（受上限约束）UpstreamFailure 保护，对齐 cockpit-tools
        if is_transient_upstream && entry.non_quota_failures >= 3 {
            let floor_delay = TRANSIENT_STREAK_FLOOR_MS.min(transient_cap_ms);
            let acc_until = now.saturating_add(floor_delay);
            let prev_acc = entry.cooldown_until_ms.filter(|u| *u > now);
            entry.cooldown_kind = Some(CooldownKind::Soft);
            entry.cooldown_is_transient = true;
            entry.cooldown_recorded_at_ms = Some(now);
            entry.cooldown_until_ms = Some(prev_acc.map_or(acc_until, |cur| cur.max(acc_until)));
            entry.last_failure_at = Some(now);
            entry.last_failure_status = http_status;
            entry.last_failure_category = Some(category.to_string());
            entry.last_failure_message = Some(message.chars().take(240).collect());
        }
        return true;
    }

    // 上游服务端过载/瞬时限流（账号级调用）：
    // 即使冷却上限设为 0（不显示冷却、不阻断兜底），仍记录过载降权梯队以优先把新请求路由给健康账号。
    if (is_transient_upstream || is_transient_rate_limit) && transient_cap_ms <= 0 {
        record_overload_demotion(entry, options.retry_after_ms, now);
        return false;
    }

    if is_transient_upstream || is_transient_rate_limit {
        record_overload_demotion(entry, options.retry_after_ms, now);
    }

    if is_transient_upstream {
        entry.non_quota_failures = entry.non_quota_failures.saturating_add(1);
    } else {
        entry.non_quota_failures = 0;
    }

    let prev_until = entry.cooldown_until_ms.filter(|u| *u > now);
    let hint_ms = options.retry_after_ms.filter(|ms| *ms > 0);
    let prev_was_quota = entry.cooldown_kind == Some(CooldownKind::ConfirmedQuota)
        || entry.last_failure_status == Some(429);
    let prev_was_transient = matches!(entry.last_failure_status, Some(408 | 500..=599));
    let mut backoff_level = if (http_status == Some(429) && prev_was_quota)
        || (is_transient_upstream && prev_was_transient)
    {
        entry.backoff_level
    } else {
        0
    };

    let (kind, cooldown_is_transient, next_until) = if is_confirmed_quota {
        let candidate = if let Some(hint) = hint_ms {
            now.saturating_add(hint.max(MIN_CONFIRMED_QUOTA_HINT_MS))
        } else if let Some(current) = prev_until.filter(|_| active_confirmed_quota) {
            current
        } else {
            let delay = (1_000_i64 << backoff_level.min(11)).min(MAX_QUOTA_BACKOFF_MS);
            if delay < MAX_QUOTA_BACKOFF_MS {
                backoff_level = backoff_level.saturating_add(1);
            }
            now.saturating_add(delay)
        };
        let merged = prev_until.map_or(candidate, |cur| cur.max(candidate));
        (CooldownKind::ConfirmedQuota, false, merged)
    } else if is_transient_rate_limit {
        let min_delay = DEFAULT_TRANSIENT_RATE_LIMIT_MS.min(transient_cap_ms);
        let delay = hint_ms
            .unwrap_or(min_delay)
            .clamp(min_delay, transient_cap_ms);
        let candidate = now.saturating_add(delay);
        let effective_prev = if entry.cooldown_is_transient {
            prev_until.map(|cur| cur.min(now.saturating_add(transient_cap_ms)))
        } else {
            prev_until
        };
        let merged = effective_prev.map_or(candidate, |cur| cur.max(candidate));
        (CooldownKind::Soft, true, merged)
    } else if http_status == Some(429) {
        let candidate = if let Some(hint) = hint_ms {
            now.saturating_add(hint.clamp(DEFAULT_TRANSIENT_RATE_LIMIT_MS, MAX_QUOTA_BACKOFF_MS))
        } else {
            let delay = (1_000_i64 << backoff_level.min(11)).min(MAX_QUOTA_BACKOFF_MS);
            if delay < MAX_QUOTA_BACKOFF_MS {
                backoff_level = backoff_level.saturating_add(1);
            }
            now.saturating_add(delay)
        };
        let merged = prev_until.map_or(candidate, |cur| cur.max(candidate));
        (CooldownKind::Soft, false, merged)
    } else if matches!(http_status, Some(401 | 402 | 403)) || is_local_credential_error {
        backoff_level = 0;
        (CooldownKind::Soft, false, now.saturating_add(AUTH_FAILURE_COOLDOWN_MS))
    } else {
        // 408 / 500..=599 瞬时上游故障（含 server_is_overloaded）：
        // 严格对齐 cockpit-tools `[3s, 8s, 15s, 30s]` 阶梯，受用户自定义上限 `transient_cap_ms` 约束，
        // 不再被上游 300s+ `retry-after` 在首次过载时一击打满上限。
        let idx = usize::from(backoff_level.min(3));
        let mut delay = TRANSIENT_UPSTREAM_DELAYS_MS[idx];
        backoff_level = backoff_level.saturating_add(1).min(3);
        if entry.non_quota_failures >= 3 {
            delay = delay.max(TRANSIENT_STREAK_FLOOR_MS);
        }
        delay = delay.min(transient_cap_ms);
        let candidate = now.saturating_add(delay);
        let effective_prev = if entry.cooldown_is_transient {
            prev_until.map(|cur| cur.min(now.saturating_add(transient_cap_ms)))
        } else {
            prev_until
        };
        let merged = effective_prev.map_or(candidate, |cur| cur.max(candidate));
        (CooldownKind::Soft, true, merged)
    };
    entry.backoff_level = backoff_level;

    entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
    entry.last_failure_at = Some(now);
    entry.last_failure_status = http_status;
    entry.last_failure_category = Some(category.to_string());
    entry.last_failure_message = Some(message.chars().take(240).collect());
    entry.cooldown_kind = Some(kind);
    entry.cooldown_is_transient = cooldown_is_transient;
    entry.cooldown_recorded_at_ms = Some(now);
    entry.cooldown_until_ms = Some(next_until);
    true
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn mark_account_failure_at(
    account_id: &str,
    http_status: Option<u16>,
    category: &str,
    message: &str,
    disable_cooling: bool,
    transient_cooldown_ms: u64,
    options: FailureCooldownOptions,
    now: i64,
) -> bool {
    mark_account_model_failure_at(
        account_id,
        None,
        http_status,
        category,
        message,
        disable_cooling,
        transient_cooldown_ms,
        options,
        now,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn mark_account_model_failure(
    account_id: &str,
    model: Option<&str>,
    http_status: Option<u16>,
    category: &str,
    message: &str,
    disable_cooling: bool,
    transient_cooldown_ms: u64,
    options: FailureCooldownOptions,
) -> bool {
    mark_account_model_failure_at(
        account_id,
        model,
        http_status,
        category,
        message,
        disable_cooling,
        transient_cooldown_ms,
        options,
        now_ms(),
    )
}

#[cfg(test)]
pub(crate) fn mark_account_failure(
    account_id: &str,
    http_status: Option<u16>,
    category: &str,
    message: &str,
    disable_cooling: bool,
    transient_cooldown_ms: u64,
    options: FailureCooldownOptions,
) -> bool {
    mark_account_model_failure_at(
        account_id,
        None,
        http_status,
        category,
        message,
        disable_cooling,
        transient_cooldown_ms,
        options,
        now_ms(),
    )
}

/// 清除全部或指定账号的内存冷却、过载降权与失败残留（含 `last_failure_status`）。
pub(crate) fn recover_accounts(account_ids: &[String]) {
    if let Ok(mut map) = health_map().lock() {
        if account_ids.is_empty() {
            for entry in map.values_mut() {
                clear_entry_failure_state(entry, true, true);
            }
        } else {
            for id in account_ids {
                if let Some(entry) = map.get_mut(id) {
                    clear_entry_failure_state(entry, true, true);
                }
            }
        }
    }
}

/// 开启 `disable_cooling` 时立即释放所有非确认额度耗尽的软冷却与过载降权（对齐 cockpit-tools `set_cooling_disabled`）。
pub(crate) fn clear_soft_cooldowns_on_disable_cooling() {
    if let Ok(mut map) = health_map().lock() {
        for entry in map.values_mut() {
            if entry.cooldown_kind != Some(CooldownKind::ConfirmedQuota) {
                clear_entry_failure_state(entry, true, true);
            }
        }
    }
}

/// 调整上游过载/瞬时故障冷却上限后，立即收敛或释放已处于该类软冷却中的账号。
/// 不影响确认额度耗尽（`ConfirmedQuota`）与 401/402/403 鉴权冷却；同时保留内部过载降权，避免刚释放的受限号再次堵塞重试队列。
pub(crate) fn clamp_active_transient_cooldowns_at(transient_cooldown_ms: u64, now: i64) -> usize {
    let cap_ms = transient_cooldown_ms.min(MAX_TRANSIENT_COOLDOWN_MS) as i64;
    let Ok(mut map) = health_map().lock() else {
        return 0;
    };
    let mut updated = 0usize;
    for entry in map.values_mut() {
        let mut entry_changed = false;
        if entry.cooldown_kind == Some(CooldownKind::Soft)
            && entry.cooldown_is_transient
            && let Some(until) = entry.cooldown_until_ms
            && until > now
        {
            if cap_ms <= 0 {
                entry.consecutive_failures = 0;
                entry.cooldown_until_ms = None;
                entry.cooldown_recorded_at_ms = None;
                entry.cooldown_kind = None;
                entry.cooldown_is_transient = false;
                entry.last_failure_status = None;
                entry.last_failure_category = None;
                entry.last_failure_message = None;
                entry.backoff_level = 0;
                entry.non_quota_failures = 0;
                entry_changed = true;
            } else {
                let max_until = now.saturating_add(cap_ms);
                if until > max_until {
                    entry.cooldown_until_ms = Some(max_until);
                    entry_changed = true;
                }
            }
        }
        for model_entry in entry.model_soft.values_mut() {
            let Some(until) = model_entry.cooldown_until_ms else {
                continue;
            };
            if until <= now {
                continue;
            }
            if cap_ms <= 0 {
                clear_model_soft_failure_state(model_entry, true, false);
                entry_changed = true;
            } else {
                let max_until = now.saturating_add(cap_ms);
                if until > max_until {
                    model_entry.cooldown_until_ms = Some(max_until);
                    entry_changed = true;
                }
            }
        }
        if entry_changed {
            updated += 1;
        }
    }
    updated
}

pub(crate) fn clamp_active_transient_cooldowns(transient_cooldown_ms: u64) -> usize {
    clamp_active_transient_cooldowns_at(transient_cooldown_ms, now_ms())
}

/// Token 刷新或重新授权成功后，立即清除该账号的鉴权/凭据软冷却（不误清确认额度硬冷却）。
pub(crate) fn clear_auth_cooldown(account_id: &str) -> bool {
    let Ok(mut map) = health_map().lock() else {
        return false;
    };
    let Some(entry) = map.get_mut(account_id) else {
        return false;
    };
    if entry.cooldown_kind == Some(CooldownKind::ConfirmedQuota) {
        return false;
    }
    let is_auth = matches!(entry.last_failure_status, Some(401 | 402 | 403))
        || entry.last_failure_category.as_deref() == Some("credential_error");
    if is_auth {
        clear_entry_failure_state(entry, true, false);
        return true;
    }
    false
}

/// 额度探测 HTTP 200 后联动清理旧冷却（对齐 cockpit-tools `clear_native_quota_cooldown_after_refresh`）：
/// - 仅清理在本次探测发起（`query_started_ms`）之前写入的冷却，避免旧快照误清并发新触发的 429；
/// - 探测 200 说明凭据可用，始终清理早于 `query_started_ms` 的 401/402/403 鉴权软冷却；
/// - 若 `included_usable` 为 true（主额度窗口确认可用），同时清理早于 `query_started_ms` 的 429/额度冷却。
pub(crate) fn clear_cooldown_after_quota_refresh(
    account_id: &str,
    query_started_ms: i64,
    included_usable: bool,
) -> bool {
    let Ok(mut map) = health_map().lock() else {
        return false;
    };
    let Some(entry) = map.get_mut(account_id) else {
        return false;
    };
    let recorded_at = entry
        .cooldown_recorded_at_ms
        .or(entry.last_failure_at)
        .unwrap_or(0);
    if recorded_at >= query_started_ms {
        return false;
    }
    let is_quota = entry.cooldown_kind == Some(CooldownKind::ConfirmedQuota)
        || entry.last_failure_status == Some(429);
    let is_auth = matches!(entry.last_failure_status, Some(401 | 402 | 403))
        || entry.last_failure_category.as_deref() == Some("credential_error");
    if (is_quota && included_usable) || is_auth {
        clear_entry_failure_state(entry, true, false);
        return true;
    }
    false
}

pub(crate) fn bind_session_affinity(session_key: Option<&str>, account_id: &str, ttl_ms: u64) -> Option<i64> {
    let key = session_key.map(str::trim).filter(|s| !s.is_empty())?;
    let expires = now_ms() + ttl_ms.clamp(60_000, 86_400_000) as i64;
    hydrate_session_affinity(key, account_id, expires);
    Some(expires)
}

pub(crate) fn hydrate_session_affinity(session_key: &str, account_id: &str, expires_at_ms: i64) {
    let key = session_key.trim();
    if key.is_empty() || account_id.trim().is_empty() || expires_at_ms <= now_ms() {
        return;
    }
    if let Ok(mut map) = affinity_map().lock() {
        if map.len() > 2048 {
            let now = now_ms();
            map.retain(|_, v| v.expires_at_ms > now);
        }
        map.insert(
            key.to_string(),
            AffinityEntry {
                account_id: account_id.to_string(),
                expires_at_ms,
            },
        );
    }
}

pub(crate) fn lookup_session_affinity(session_key: Option<&str>) -> Option<String> {
    let key = session_key.map(str::trim).filter(|s| !s.is_empty())?;
    let now = now_ms();
    let mut map = affinity_map().lock().ok()?;
    match map.get(key) {
        Some(entry) if entry.expires_at_ms > now => Some(entry.account_id.clone()),
        Some(_) => {
            map.remove(key);
            None
        }
        None => None,
    }
}

/// 仅当指定会话当前仍绑定到 `expected_account_id` 时移除内存中的亲和记录，避免误清并发切号后的新绑定。
pub(crate) fn clear_session_affinity_if_owner(
    session_key: Option<&str>,
    expected_account_id: &str,
) -> bool {
    let Some(key) = session_key.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(mut map) = affinity_map().lock() else {
        return false;
    };
    if map
        .get(key)
        .is_some_and(|entry| entry.account_id == expected_account_id)
    {
        map.remove(key);
        return true;
    }
    false
}

/// 记录上游签发的 `x-codex-turn-state` 粘性路由令牌所属账号（仅存 SHA-256 摘要，避免常驻原始令牌）。
pub(crate) fn record_turn_state_owner(turn_state: &str, account_id: &str) {
    let token = turn_state.trim();
    if token.is_empty() || account_id.trim().is_empty() {
        return;
    }
    let now = now_ms();
    let digest = turn_state_digest(token);
    if let Ok(mut map) = turn_state_owner_map().lock() {
        if map.len() >= TURN_STATE_OWNER_MAX_ENTRIES {
            map.retain(|_, v| v.expires_at_ms > now);
            if map.len() >= TURN_STATE_OWNER_MAX_ENTRIES
                && let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, v)| v.expires_at_ms)
                    .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_key);
            }
        }
        map.insert(
            digest,
            TurnStateOwnerEntry {
                account_id: account_id.to_string(),
                expires_at_ms: now.saturating_add(TURN_STATE_OWNER_TTL_MS),
                routable: true,
            },
        );
    }
}

/// 查询 `x-codex-turn-state` 令牌对应的上游账号 ID（含已降级不可路由的历史归属，供测试与跨号剥离检测使用）。
#[cfg(test)]
pub(crate) fn lookup_turn_state_owner(turn_state: &str) -> Option<String> {
    lookup_turn_state_owner_status(turn_state).map(|(account_id, _)| account_id)
}

/// 查询 `x-codex-turn-state` 令牌归属与是否仍允许参与粘性路由：`(account_id, routable)`。
pub(crate) fn lookup_turn_state_owner_status(turn_state: &str) -> Option<(String, bool)> {
    let token = turn_state.trim();
    if token.is_empty() {
        return None;
    }
    let now = now_ms();
    let digest = turn_state_digest(token);
    let mut map = turn_state_owner_map().lock().ok()?;
    match map.get(&digest) {
        Some(entry) if entry.expires_at_ms > now => Some((entry.account_id.clone(), entry.routable)),
        Some(_) => {
            map.remove(&digest);
            None
        }
        None => None,
    }
}

/// 当原账号触发过载/限流/额度耗尽/鉴权失败时，将入站 `x-codex-turn-state` 标记为不可路由（保留归属用于剥离），
/// 防止原异常账号冷却到期后借旧令牌把已切到健康账号的会话强行拉回过载节点。
pub(crate) fn demote_turn_state_owners_for_account(tokens: &[String], failed_account_id: &str) {
    if tokens.is_empty() || failed_account_id.trim().is_empty() {
        return;
    }
    let Ok(mut map) = turn_state_owner_map().lock() else {
        return;
    };
    for raw in tokens {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let digest = turn_state_digest(token);
        if let Some(entry) = map.get_mut(&digest)
            && entry.account_id == failed_account_id
        {
            entry.routable = false;
        }
    }
}

/// 当请求在 `active_account_id` 上成功建立响应后，将仍归属其他旧账号的入站 `x-codex-turn-state` 降级为不可路由，
/// 确保客户端在同轮次后续子请求继续携带旧令牌时不会反向跳回旧账号。
pub(crate) fn demote_turn_state_owners_other_than(tokens: &[String], active_account_id: &str) {
    if tokens.is_empty() || active_account_id.trim().is_empty() {
        return;
    }
    let Ok(mut map) = turn_state_owner_map().lock() else {
        return;
    };
    for raw in tokens {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let digest = turn_state_digest(token);
        if let Some(entry) = map.get_mut(&digest)
            && entry.account_id != active_account_id
        {
            entry.routable = false;
        }
    }
}

// ───────────────────────────── 额度窗口提取 ─────────────────────────────

fn limit_remaining_percent(limit: &DetectedLimit) -> Option<u32> {
    if let Some(rem) = limit.remaining_percent {
        return Some(rem.min(100));
    }
    if let Some(used) = limit.used_percent {
        return Some(100u32.saturating_sub(used.min(100)));
    }
    match (limit.remaining, limit.limit) {
        (Some(rem), Some(total)) if total > 0 => {
            Some(((rem.min(total) as f64 / total as f64) * 100.0).round() as u32)
        }
        _ => None,
    }
}

enum QuotaWindowKind {
    FiveHour,
    Weekly,
}

/// 周窗口也可能位于 primary 槽，显式窗口名称优先于槽位。
fn quota_window_kind(limit: &DetectedLimit) -> Option<QuotaWindowKind> {
    let window = limit.window.trim().to_ascii_lowercase();
    let label = limit
        .label
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let explicit_kind = |name: &str| match name {
        "5h" | "5小时" | "5 小时" | "5 hours" | "5 hour" | "five_hour" | "short" => {
            Some(QuotaWindowKind::FiveHour)
        }
        "1w" | "week" | "weekly" | "1week" | "1 week" | "1周" | "1 周" | "周" | "7d" | "7 days"
        | "7天" | "7 天" => Some(QuotaWindowKind::Weekly),
        _ => None,
    };
    explicit_kind(&window)
        .or_else(|| explicit_kind(&label))
        .or(match window.as_str() {
            "primary" | "primary_window" => Some(QuotaWindowKind::FiveHour),
            "secondary" | "secondary_window" => Some(QuotaWindowKind::Weekly),
            _ => None,
        })
}

/// 识别 `additional_rate_limits` 产生的附加限额窗口（如 GPT reserve / code review / 专项模型限额），
/// 避免主窗口缺失时误把附加窗口当成主 5h 或主周额度。
fn is_additional_rate_limit(limit: &DetectedLimit) -> bool {
    let Some(raw_label) = limit
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let label = raw_label.to_ascii_lowercase();
    let window = limit.window.trim().to_ascii_lowercase();
    if label == window {
        return false;
    }
    label.contains("reserve")
        || label.contains("code_review")
        || label.contains("code review")
        || label.contains("spark")
        || label.contains("bengalfox")
        || (label.contains(' ')
            && !matches!(
                label.as_str(),
                "5 hours" | "5 hour" | "5 小时" | "1 week" | "1 周" | "7 days" | "7 天"
            ))
}

#[derive(Debug, Clone, Copy)]
struct QuotaWindowSnapshot {
    remaining_percent: Option<u32>,
    reset_at_ms: Option<i64>,
}

impl QuotaWindowSnapshot {
    /// 到达上游重置时间后，按新窗口恢复调度，直到收到更新的快照。
    fn remaining_at(self, now: i64) -> Option<u32> {
        if self.reset_at_ms.is_some_and(|reset| reset <= now) {
            Some(100)
        } else {
            self.remaining_percent
        }
    }
}

#[derive(Clone, Copy, Default)]
struct QuotaWindows {
    five_hour: Option<QuotaWindowSnapshot>,
    weekly: Option<QuotaWindowSnapshot>,
}

fn extract_profile_quota_windows(profile: &AccountProfile) -> QuotaWindows {
    let mut windows = QuotaWindows::default();
    if profile.api_config.is_some() {
        return windows;
    }
    for limit in &profile.usage.detected_limits {
        if is_additional_rate_limit(limit) {
            continue;
        }
        let dest = match quota_window_kind(limit) {
            Some(QuotaWindowKind::FiveHour) => &mut windows.five_hour,
            Some(QuotaWindowKind::Weekly) => &mut windows.weekly,
            None => continue,
        };
        let remaining_percent = limit_remaining_percent(limit);
        if dest.is_none()
            || (dest.is_some_and(|window| window.remaining_percent.is_none())
                && remaining_percent.is_some())
        {
            *dest = Some(QuotaWindowSnapshot {
                remaining_percent,
                reset_at_ms: limit
                    .reset_at
                    .as_deref()
                    .and_then(parse_time)
                    .map(|dt| dt.timestamp_millis()),
            });
        }
    }
    windows
}

pub(crate) fn extract_profile_quota_percents(
    profile: &AccountProfile,
) -> (Option<u32>, Option<u32>) {
    let QuotaWindows { five_hour, weekly } = extract_profile_quota_windows(profile);
    (
        five_hour.and_then(|w| w.remaining_percent),
        weekly.and_then(|w| w.remaining_percent),
    )
}

/// 额度刷新成功后，判断账号主窗口快照是否明确证实存在可用额度（对齐 cockpit-tools `quota_refresh_confirms_usable_allowance`）。
pub(crate) fn profile_quota_confirms_usable(profile: &AccountProfile, now_ms: i64) -> bool {
    if profile.api_config.is_some() {
        return true;
    }
    let QuotaWindows { five_hour, weekly } = extract_profile_quota_windows(profile);
    let usable = |w: QuotaWindowSnapshot| {
        w.remaining_percent.is_some_and(|remaining| remaining > 0)
            && w.reset_at_ms.is_none_or(|reset| reset > now_ms)
    };
    (five_hour.is_some() || weekly.is_some())
        && five_hour.is_none_or(usable)
        && weekly.is_none_or(usable)
}

/// 计算账号因额度耗尽或保留下限导致的活跃冷却状态及最晚重置时间（对齐 cockpit-tools `account_quota_cooldown_at_floors`）。
/// 若某个受限窗口的 `reset_at <= now_ms`，视为已自动重置，不再阻塞调度。
fn profile_quota_cooldown_state(
    windows: QuotaWindows,
    floors: Option<&AccountQuotaFloors>,
    now_ms: i64,
) -> Option<(&'static str, Option<i64>)> {
    let QuotaWindows { five_hour, weekly } = windows;
    let hourly_floor = floors.and_then(|f| f.hourly_percent).unwrap_or(0);
    let weekly_floor = floors.and_then(|f| f.weekly_percent).unwrap_or(0);

    let mut reason: Option<&'static str> = None;
    let mut reset_at_ms: Option<i64> = Some(0);
    let mut blocked = false;

    let checks = [
        (
            five_hour,
            hourly_floor,
            if hourly_floor > 0 {
                "hourly_quota_floor"
            } else {
                "quota_exhausted"
            },
        ),
        (
            weekly,
            weekly_floor,
            if weekly_floor > 0 {
                "weekly_quota_floor"
            } else {
                "quota_exhausted"
            },
        ),
    ];

    for (window_opt, floor, floor_reason) in checks {
        let Some(window) = window_opt else {
            continue;
        };
        if window
            .remaining_at(now_ms)
            .is_none_or(|remaining| remaining > floor)
        {
            continue;
        }
        blocked = true;
        if reason.is_none() {
            reason = Some(floor_reason);
        }
        reset_at_ms = match (reset_at_ms, window.reset_at_ms.filter(|v| *v > 0)) {
            (Some(current), Some(next)) => Some(current.max(next)),
            _ => None,
        };
    }

    if blocked {
        Some((
            reason.unwrap_or("quota_exhausted"),
            reset_at_ms.filter(|v| *v > 0),
        ))
    } else {
        None
    }
}

struct RoutingQuota {
    five_hour: Option<u32>,
    weekly: Option<u32>,
    next_five_hour_reset: Option<i64>,
    has_five_hour: bool,
}

impl RoutingQuota {
    fn new(windows: QuotaWindows, floors: Option<&AccountQuotaFloors>, now: i64) -> Self {
        let headroom = |window: Option<QuotaWindowSnapshot>, floor| {
            window
                .and_then(|w| w.remaining_at(now))
                .map(|remaining| remaining.saturating_sub(floor))
        };
        Self {
            five_hour: headroom(
                windows.five_hour,
                floors.and_then(|f| f.hourly_percent).unwrap_or(0),
            ),
            weekly: headroom(
                windows.weekly,
                floors.and_then(|f| f.weekly_percent).unwrap_or(0),
            ),
            next_five_hour_reset: windows
                .five_hour
                .and_then(|w| w.reset_at_ms)
                .filter(|at| *at > now),
            has_five_hour: windows.five_hour.is_some(),
        }
    }

    /// 实际已知窗口中距离拦截最近的额度，按扣除保留下限后的百分点计算。
    fn headroom(&self) -> Option<u32> {
        self.five_hour.into_iter().chain(self.weekly).min()
    }

    /// 以周额度为基准。5h 接近下限时降低优先级，每五个百分点为一档。
    fn balance_band(&self) -> Option<u32> {
        const SHORT_WINDOW_HEADROOM_FACTOR: u32 = 4;
        const BALANCE_BAND_PERCENT: u32 = 5;
        let base = self.weekly.or(self.five_hour)?;
        let score = self
            .five_hour
            .map_or(base, |short| base.min(short * SHORT_WINDOW_HEADROOM_FACTOR));
        Some(score.div_ceil(BALANCE_BAND_PERCENT))
    }
}

fn plan_rank(profile: &AccountProfile) -> i32 {
    if profile.api_config.is_some() {
        return 50;
    }
    let plan = profile
        .summary
        .plan
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if plan.contains("enterprise") {
        500
    } else if plan.contains("pro") {
        400
    } else if plan.contains("team") || plan.contains("business") {
        300
    } else if plan.contains("plus") || plan.contains("edu") || plan.contains("go") {
        200
    } else if plan.contains("free") {
        50
    } else {
        100
    }
}

fn is_free_profile(profile: &AccountProfile) -> bool {
    profile.api_config.is_none()
        && profile
            .summary
            .plan
            .as_deref()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("free")
}

fn subscription_expiry_timestamp(profile: &AccountProfile) -> i64 {
    profile
        .summary
        .subscription_active_until
        .as_deref()
        .and_then(parse_time)
        .map(|dt| dt.timestamp())
        .unwrap_or(i64::MAX)
}

fn profile_expired(profile: &AccountProfile) -> bool {
    if profile.api_config.is_some() {
        return false;
    }
    if let Some(until) = profile
        .summary
        .subscription_active_until
        .as_deref()
        .and_then(parse_time)
    {
        return until <= Utc::now();
    }
    false
}

/// 单账号路由资格评估结果：区分完全就绪、可兜底绕过的软冷却、以及硬阻塞。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccountEligibility {
    Ready,
    SoftCooling {
        reason: &'static str,
        until_ms: i64,
    },
    Blocked {
        reason: &'static str,
        retry_until_ms: Option<i64>,
    },
}

impl AccountEligibility {
    fn reason(self) -> Option<&'static str> {
        match self {
            Self::Ready => None,
            Self::SoftCooling { reason, .. } | Self::Blocked { reason, .. } => Some(reason),
        }
    }

    fn retry_until_ms(self) -> Option<i64> {
        match self {
            Self::Ready => None,
            Self::SoftCooling { until_ms, .. } => Some(until_ms),
            Self::Blocked { retry_until_ms, .. } => retry_until_ms,
        }
    }
}

/// 检查该账号配置的模型排除规则。
pub(super) fn account_allows_model(
    collection: &CodexServiceCollection,
    account_id: &str,
    model: &str,
) -> bool {
    !collection
        .account_model_rules
        .iter()
        .find(|rule| rule.account_id == account_id)
        .is_some_and(|rule| matches_any_pattern(&rule.excluded_models, model))
}

/// 评估单账号当前是否可用于路由，以及不可用原因与预期恢复时间。
fn evaluate_account_eligibility(
    collection: &CodexServiceCollection,
    profile: &AccountProfile,
    quota_windows: QuotaWindows,
    upstream_model: Option<&str>,
    is_image: bool,
    health: Option<&RuntimeHealthEntry>,
    now: i64,
) -> AccountEligibility {
    if !profile.enabled {
        return AccountEligibility::Blocked {
            reason: "disabled",
            retry_until_ms: None,
        };
    }
    if collection.paused_account_ids.iter().any(|id| id == &profile.id) {
        return AccountEligibility::Blocked {
            reason: "paused",
            retry_until_ms: None,
        };
    }
    if collection.restrict_free_accounts && is_free_profile(profile) {
        return AccountEligibility::Blocked {
            reason: "free_restricted",
            retry_until_ms: None,
        };
    }
    if profile_expired(profile) {
        return AccountEligibility::Blocked {
            reason: "subscription_expired",
            retry_until_ms: None,
        };
    }

    // 账号级禁用模型（硬校验，先于软冷却避免 soft_fallback 误放行禁用模型）
    if let Some(model) = upstream_model
        && !account_allows_model(collection, &profile.id, model)
    {
        return AccountEligibility::Blocked {
            reason: "model_excluded",
            retry_until_ms: None,
        };
    }

    // 硬冷却 1：确认额度耗尽（内存 429 confirmed_quota + 探测快照 0% / 额度保留下限）
    // 窗口 reset_at <= now 时自动解除拦截；confirmed_quota 不受 disable_cooling 绕过。
    let memory_confirmed_quota_until = health
        .filter(|h| h.cooldown_kind == Some(CooldownKind::ConfirmedQuota))
        .and_then(|h| h.cooldown_until_ms)
        .filter(|until| *until > now);
    let snapshot_quota = profile_quota_cooldown_state(
        quota_windows, collection.account_quota_floors.get(&profile.id), now,
    );
    if snapshot_quota.is_some() || memory_confirmed_quota_until.is_some() {
        let (reason, snap_until) = snapshot_quota.unwrap_or(("quota_exhausted", None));
        let merged_until = match (snap_until, memory_confirmed_quota_until) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        return AccountEligibility::Blocked {
            reason,
            retry_until_ms: merged_until,
        };
    }

    // 硬冷却 2：账号级持久化冷却（profile.cooldown_until）
    if !collection.disable_cooling
        && let Some(until_ms) = profile
            .cooldown_until
            .as_deref()
            .and_then(parse_time)
            .map(|dt| dt.timestamp_millis())
            .filter(|until| *until > now)
    {
        return AccountEligibility::Blocked {
            reason: "account_cooling",
            retry_until_ms: Some(until_ms),
        };
    }

    // 并发槽位限制（硬校验，先于软冷却避免 soft_fallback 突破并发上限）
    let active = health.map(|h| h.active_connections).unwrap_or(0);
    let max_conc = collection
        .account_concurrency_limits
        .get(&profile.id)
        .copied()
        .filter(|v| *v > 0)
        .unwrap_or(collection.max_account_concurrency);
    if max_conc > 0 && active >= max_conc {
        return AccountEligibility::Blocked {
            reason: "concurrency_limit",
            retry_until_ms: None,
        };
    }
    if is_image {
        let img_active = image_inflight_map()
            .lock()
            .ok()
            .and_then(|m| m.get(&profile.id).copied())
            .unwrap_or(0);
        if img_active >= collection.max_concurrent_image_requests.max(1) {
            return AccountEligibility::Blocked {
                reason: "image_concurrency_limit",
                retry_until_ms: None,
            };
        }
    }

    // 软冷却：瞬时上游 408/5xx、瞬时 429、401/402/403（池中有健康号时跳过，无健康号时由 soft_fallback 放行）
    // 指定 `upstream_model` 时仅检查账号级软冷却与该模型专属软冷却，使单模型过载绝不阻断其他模型。
    if !collection.disable_cooling
        && let Some(h) = health
    {
        let account_soft = h.cooldown_until_ms.filter(|until| *until > now);
        let model_soft = match normalize_model_scope(upstream_model) {
            Some(scope) => h
                .model_soft
                .get(&scope)
                .and_then(|m| m.cooldown_until_ms)
                .filter(|until| *until > now),
            None => h
                .model_soft
                .values()
                .filter_map(|m| m.cooldown_until_ms.filter(|until| *until > now))
                .max(),
        };
        let active_soft = match (account_soft, model_soft) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        if let Some(until_ms) = active_soft {
            return AccountEligibility::SoftCooling {
                reason: "cooling",
                until_ms,
            };
        }
    }

    AccountEligibility::Ready
}

/// 构建服务账号池中所有成员的健康快照（先自动清理已过期的内存冷却与失败残留）。
pub(crate) fn build_account_health_list(
    collection: &CodexServiceCollection,
    profiles: &[AccountProfile],
) -> Vec<AccountHealthState> {
    build_account_health_list_at(collection, profiles, now_ms())
}

pub(crate) fn build_account_health_list_at(
    collection: &CodexServiceCollection,
    profiles: &[AccountProfile],
    now: i64,
) -> Vec<AccountHealthState> {
    let health_snapshot = snapshot_health_pruned_for(&collection.account_ids, now);
    let profile_map: HashMap<&str, &AccountProfile> =
        profiles.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut seen_ids: HashSet<&str> = HashSet::new();

    collection
        .account_ids
        .iter()
        .filter(|account_id| seen_ids.insert(account_id.as_str()))
        .filter_map(|account_id| {
            let profile = profile_map.get(account_id.as_str())?;
            let entry = health_snapshot.get(account_id);
            let paused = collection.paused_account_ids.iter().any(|id| id == account_id);
            let eligibility = evaluate_account_eligibility(
                collection,
                profile,
                extract_profile_quota_windows(profile),
                None,
                false,
                entry,
                now,
            );
            let account_memory_cooldown_until = entry
                .filter(|e| {
                    !collection.disable_cooling
                        || e.cooldown_kind == Some(CooldownKind::ConfirmedQuota)
                })
                .and_then(|e| e.cooldown_until_ms)
                .filter(|u| *u > now);
            let active_model_soft = entry
                .filter(|_| !collection.disable_cooling)
                .and_then(|e| {
                    e.model_soft
                        .values()
                        .filter(|m| m.cooldown_until_ms.is_some_and(|u| u > now))
                        .max_by_key(|m| m.cooldown_until_ms.unwrap_or(0))
                });
            let memory_cooldown_until = match (
                account_memory_cooldown_until,
                active_model_soft.and_then(|m| m.cooldown_until_ms),
            ) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let cooldown_until = match (memory_cooldown_until, eligibility.retry_until_ms()) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
            .filter(|u| *u > now);
            let cooldown_remaining_ms = cooldown_until
                .map(|until| (until - now).max(0) as u64)
                .unwrap_or(0);
            let show_failure_meta = memory_cooldown_until.is_some();
            let prefer_model_meta =
                account_memory_cooldown_until.is_none() && active_model_soft.is_some();
            let scheduler_reason = match eligibility.reason() {
                Some(reason @ ("disabled" | "paused" | "free_restricted" | "subscription_expired")) => {
                    Some(reason)
                }
                _ if profile.api_config.is_none()
                    && crate::accounts::usage_has_credential_failure(&profile.usage) =>
                {
                    Some("unauthorized")
                }
                Some("cooling") if entry.is_some_and(|entry| {
                    entry.last_failure_category.as_deref() == Some("auth_error")
                        || entry.last_failure_status == Some(401)
                }) => {
                    Some("unauthorized")
                }
                Some("cooling") if entry.is_some_and(|entry| entry.last_failure_category.as_deref() == Some("credential_error")) => {
                    Some("credential_error")
                }
                reason => reason,
            };
            let (five_h, weekly) = extract_profile_quota_percents(profile);
            Some(AccountHealthState {
                account_id: profile.id.clone(),
                alias: profile.alias.clone(),
                email: profile
                    .summary
                    .email
                    .clone()
                    .or_else(|| profile.api_config.as_ref().map(|c| c.base_url.clone()))
                    .unwrap_or_default(),
                available: scheduler_reason.is_none(),
                paused,
                active_connections: entry.map(|e| e.active_connections).unwrap_or(0),
                consecutive_failures: if show_failure_meta {
                    if prefer_model_meta {
                        active_model_soft.map(|m| m.consecutive_failures).unwrap_or(0)
                    } else {
                        entry.map(|e| e.consecutive_failures).unwrap_or(0)
                    }
                } else {
                    0
                },
                last_success_at: entry.and_then(|e| e.last_success_at),
                last_failure_at: entry
                    .and_then(|e| e.last_failure_at)
                    .into_iter()
                    .chain(active_model_soft.and_then(|m| m.last_failure_at))
                    .max(),
                last_failure_status: show_failure_meta
                    .then(|| {
                        if prefer_model_meta {
                            active_model_soft.and_then(|m| m.last_failure_status)
                        } else {
                            entry.and_then(|e| e.last_failure_status)
                        }
                    })
                    .flatten(),
                last_failure_category: show_failure_meta
                    .then(|| {
                        if prefer_model_meta {
                            active_model_soft.and_then(|m| m.last_failure_category.clone())
                        } else {
                            entry.and_then(|e| e.last_failure_category.clone())
                        }
                    })
                    .flatten(),
                last_failure_message: show_failure_meta
                    .then(|| {
                        if prefer_model_meta {
                            active_model_soft.and_then(|m| m.last_failure_message.clone())
                        } else {
                            entry.and_then(|e| e.last_failure_message.clone())
                        }
                    })
                    .flatten(),
                cooldown_until,
                cooldown_remaining_ms,
                scheduler_reason: scheduler_reason.map(ToString::to_string),
                five_hour_remaining_percent: five_h,
                weekly_remaining_percent: weekly,
            })
        })
        .collect()
}

/// 聚合计算账号池的实时 5h 额度、周额度与套餐分布（5h 与周均按账号剩余百分比累加，例如两个 100% 账号合计 200%，同步提供给服务页与 Codex 桌面端底栏状态胶囊）。
pub(crate) fn compute_pool_quota_overview(
    collection: &CodexServiceCollection,
    profiles: &[AccountProfile],
) -> PoolQuotaOverview {
    let health_list = build_account_health_list(collection, profiles);
    let profile_map: HashMap<&str, &AccountProfile> =
        profiles.iter().map(|p| (p.id.as_str(), p)).collect();

    let mut total_accounts = 0usize;
    let mut available_accounts = 0usize;
    let mut paused_accounts = 0usize;
    let mut cooling_accounts = 0usize;
    let mut quota_limited_accounts = 0usize;
    let mut inactive_accounts = 0usize;
    let mut abnormal_accounts = 0usize;

    let mut five_h_sum = 0.0f64;
    let mut five_h_cnt = 0usize;
    let mut weekly_sum = 0.0f64;
    let mut weekly_cnt = 0usize;

    struct PlanBucket {
        count: usize,
        available: usize,
        five_h_sum: f64,
        five_h_cnt: usize,
        weekly_sum: f64,
        weekly_cnt: usize,
    }
    let mut plan_buckets: HashMap<String, PlanBucket> = HashMap::new();

    for item in &health_list {
        let Some(profile) = profile_map.get(item.account_id.as_str()) else {
            continue;
        };
        total_accounts += 1;
        if item.paused {
            paused_accounts += 1;
        } else {
            match item.scheduler_reason.as_deref() {
                None => available_accounts += 1,
                Some("quota_exhausted" | "hourly_quota_floor" | "weekly_quota_floor") => {
                    quota_limited_accounts += 1;
                }
                Some("cooling" | "account_cooling") => cooling_accounts += 1,
                Some("disabled" | "free_restricted" | "concurrency_limit") => inactive_accounts += 1,
                Some(_) => abnormal_accounts += 1,
            }
        }

        if let Some(v) = item.five_hour_remaining_percent {
            five_h_sum += v as f64;
            five_h_cnt += 1;
        }
        if let Some(v) = item.weekly_remaining_percent {
            weekly_sum += v as f64;
            weekly_cnt += 1;
        }

        let plan_label = if profile.api_config.is_some() {
            "API_KEY".to_string()
        } else {
            profile
                .summary
                .plan
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| "CHATGPT".to_string())
        };
        let bucket = plan_buckets.entry(plan_label).or_insert(PlanBucket {
            count: 0,
            available: 0,
            five_h_sum: 0.0,
            five_h_cnt: 0,
            weekly_sum: 0.0,
            weekly_cnt: 0,
        });
        bucket.count += 1;
        if item.available {
            bucket.available += 1;
        }
        if let Some(v) = item.five_hour_remaining_percent {
            bucket.five_h_sum += v as f64;
            bucket.five_h_cnt += 1;
        }
        if let Some(v) = item.weekly_remaining_percent {
            bucket.weekly_sum += v as f64;
            bucket.weekly_cnt += 1;
        }
    }

    // 如果账号池里尚无探测数据，保持 None（界面与胶囊显示 —）；有探测数据时按各账号剩余百分比直接累加（可超过 100%）。
    let mut plans: Vec<PlanQuotaSummary> = plan_buckets
        .into_iter()
        .map(|(plan, b)| PlanQuotaSummary {
            plan,
            count: b.count,
            available_count: b.available,
            five_hour_remaining_percent: (b.five_h_cnt > 0).then_some(b.five_h_sum),
            weekly_remaining_percent: (b.weekly_cnt > 0).then_some(b.weekly_sum),
        })
        .collect();
    plans.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.plan.cmp(&b.plan)));

    PoolQuotaOverview {
        total_accounts,
        available_accounts,
        paused_accounts,
        cooling_accounts,
        quota_limited_accounts,
        inactive_accounts,
        abnormal_accounts,
        five_hour_remaining_percent: (five_h_cnt > 0).then_some(five_h_sum),
        weekly_remaining_percent: (weekly_cnt > 0).then_some(weekly_sum),
        plans,
    }
}

/// 解析客户端 Key 的全局池、命名池或指定账号范围。
pub(super) fn scoped_account_ids_for_key<'a>(
    collection: &'a CodexServiceCollection,
    api_key: &'a ServiceApiKey,
) -> &'a [String] {
    if api_key.inherit_account_pool {
        &collection.account_ids
    } else if let Some(pool_id) = &api_key.account_pool_id {
        collection
            .account_pools
            .iter()
            .find(|p| &p.id == pool_id)
            .map(|p| p.account_ids.as_slice())
            .unwrap_or(&api_key.account_ids)
    } else {
        &api_key.account_ids
    }
}

/// 当所有未尝试候选账号均处于硬冷却/额度等待时，返回最短剩余等待毫秒数（供网关在 `max_retry_interval_ms` 内短暂等待后重试）。
pub(crate) fn closest_hard_cooldown_wait_ms(
    collection: &CodexServiceCollection,
    api_key: &ServiceApiKey,
    profiles: &[AccountProfile],
    upstream_model: &str,
    attempted: &HashSet<String>,
    is_image: bool,
) -> Option<u64> {
    let now = now_ms();
    let scoped_ids = scoped_account_ids_for_key(collection, api_key);
    let health_snapshot = snapshot_health_pruned_for(scoped_ids, now);
    let profile_map: HashMap<&str, &AccountProfile> =
        profiles.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut closest: Option<u64> = None;
    for id in scoped_ids {
        if attempted.contains(id) {
            continue;
        }
        let Some(profile) = profile_map.get(id.as_str()) else {
            continue;
        };
        let entry = health_snapshot.get(id);
        match evaluate_account_eligibility(
            collection,
            profile,
            extract_profile_quota_windows(profile),
            Some(upstream_model),
            is_image,
            entry,
            now,
        ) {
            AccountEligibility::Ready | AccountEligibility::SoftCooling { .. } => return Some(0),
            AccountEligibility::Blocked {
                retry_until_ms: Some(until_ms),
                ..
            } if until_ms > now => {
                let wait = (until_ms - now) as u64;
                closest = Some(closest.map_or(wait, |cur| cur.min(wait)));
            }
            AccountEligibility::Blocked { .. } => {}
        }
    }
    closest
}

/// 为实际请求选账号并预留并发槽。重试探测仅调用 `select_upstream_account`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn reserve_upstream_account(
    collection: &CodexServiceCollection,
    api_key: &ServiceApiKey,
    profiles: &[AccountProfile],
    upstream_model: &str,
    session_key: Option<&str>,
    preferred_turn_state_account_id: Option<&str>,
    attempted: &HashSet<String>,
    is_image: bool,
) -> Result<(AccountProfile, ConnectionGuard), String> {
    let _dispatch = DISPATCH_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let account = select_upstream_account(
        collection,
        api_key,
        profiles,
        upstream_model,
        session_key,
        preferred_turn_state_account_id,
        attempted,
        is_image,
    )?;
    let connection = acquire_connection(&account.id, is_image);
    Ok((account, connection))
}

/// 按当前服务策略、粘性 turn-state 归属、会话亲和与 API Key 范围选择最佳上游账号。
/// 当池中无完全健康账号但存在仅处于软冷却的候选账号时，按 cockpit-tools `soft_fallback` 策略
/// 自动绕过软冷却（优先剩余冷却最短的账号），避免单号或瞬时抖动把整个池子锁死在 503。
#[allow(clippy::too_many_arguments)]
pub(crate) fn select_upstream_account(
    collection: &CodexServiceCollection,
    api_key: &ServiceApiKey,
    profiles: &[AccountProfile],
    upstream_model: &str,
    session_key: Option<&str>,
    preferred_turn_state_account_id: Option<&str>,
    attempted: &HashSet<String>,
    is_image: bool,
) -> Result<AccountProfile, String> {
    select_upstream_account_at(
        collection,
        api_key,
        profiles,
        upstream_model,
        session_key,
        preferred_turn_state_account_id,
        attempted,
        is_image,
        now_ms(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn select_upstream_account_at(
    collection: &CodexServiceCollection,
    api_key: &ServiceApiKey,
    profiles: &[AccountProfile],
    upstream_model: &str,
    session_key: Option<&str>,
    preferred_turn_state_account_id: Option<&str>,
    attempted: &HashSet<String>,
    is_image: bool,
    now: i64,
) -> Result<AccountProfile, String> {
    let scoped_ids = scoped_account_ids_for_key(collection, api_key);

    if scoped_ids.is_empty() {
        return Err("API 账号池为空，请先在「账号池」或账号卡片中加入至少一个账号".to_string());
    }

    let health_snapshot = snapshot_health_pruned_for(scoped_ids, now);
    let profile_map: HashMap<&str, &AccountProfile> =
        profiles.iter().map(|p| (p.id.as_str(), p)).collect();

    let mut eligible = Vec::new();
    let mut soft_candidates = Vec::new();
    let mut reject_reasons: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    for id in scoped_ids {
        if !seen.insert(id.as_str()) || attempted.contains(id) {
            continue;
        }
        let Some(profile) = profile_map.get(id.as_str()) else {
            continue;
        };
        let entry = health_snapshot.get(id);
        let windows = extract_profile_quota_windows(profile);
        match evaluate_account_eligibility(
            collection,
            profile,
            windows,
            Some(upstream_model),
            is_image,
            entry,
            now,
        ) {
            AccountEligibility::Ready => eligible.push((*profile, windows)),
            AccountEligibility::SoftCooling { until_ms, .. } => {
                soft_candidates.push((until_ms, (*profile, windows)));
            }
            AccountEligibility::Blocked { reason, .. } => {
                reject_reasons.push(format!("{}({})", profile.alias, reason));
            }
        }
    }

    // 对齐 cockpit-tools：若所有候选账号均无硬阻断之外的可用项，则按剩余软冷却最短顺序兜底放行。
    if eligible.is_empty()
        && let Some(earliest) = soft_candidates.iter().map(|(until, _)| *until).min()
    {
        eligible.extend(
            soft_candidates
                .into_iter()
                .filter_map(|(until, candidate)| (until == earliest).then_some(candidate)),
        );
    }

    if eligible.is_empty() {
        let hint = if reject_reasons.is_empty() {
            "所有候选账号均已尝试失败".to_string()
        } else {
            format!(
                "无可用账号：{}",
                reject_reasons
                    .into_iter()
                    .take(4)
                    .collect::<Vec<_>>()
                    .join("、")
            )
        };
        return Err(hint);
    }

    // 0. 按当前模型做过载降权梯队过滤（单账号固定模式除外）：
    // 只要池中存在更健康的梯队（Tier 0 无近期过载 > Tier 1 缓冲已到期 > Tier 2 处于上游 retry-after 降权期），
    // 优先只在最健康梯队内做亲和与策略调度，且不同模型互不牵连。
    let model_scope = normalize_model_scope(Some(upstream_model));
    let model_scope_ref = model_scope.as_deref();
    let strategy = collection.routing_strategy;
    if strategy != RoutingStrategy::SingleAccount {
        let min_demote_tier = eligible
            .iter()
            .map(|(p, _)| overload_demotion_tier_for(health_snapshot.get(&p.id), model_scope_ref, now))
            .min()
            .unwrap_or(0);
        eligible.retain(|(p, _)| {
            overload_demotion_tier_for(health_snapshot.get(&p.id), model_scope_ref, now)
                == min_demote_tier
        });
    }

    // 1. 非生图请求优先命中 x-codex-turn-state 签发账号，再回退会话亲和绑定（最大化 KV 缓存命中）
    if !is_image {
        if let Some(owner_id) = preferred_turn_state_account_id
            && let Some((found, _)) = eligible.iter().find(|(p, _)| p.id == owner_id)
        {
            return Ok((*found).clone());
        }
        if collection.session_affinity
            && let Some(bound_id) = lookup_session_affinity(session_key)
            && let Some((found, _)) = eligible.iter().find(|(p, _)| p.id == bound_id)
        {
            return Ok((*found).clone());
        }
    }

    // 2. 生图优先使用负载最低的账号组，组内继续执行所选策略。
    if is_image {
        if let Ok(img_map) = image_inflight_map().lock() {
            let active = |p: &AccountProfile| img_map.get(&p.id).copied().unwrap_or(0);
            let min_active = eligible.iter().map(|(p, _)| active(p)).min().unwrap_or(0);
            eligible.retain(|(p, _)| active(p) == min_active);
        }
    }

    // 3. API Key 优先账号列表
    if !api_key.priority_account_ids.is_empty() {
        for pref_id in &api_key.priority_account_ids {
            if let Some((found, _)) = eligible.iter().find(|(p, _)| &p.id == pref_id) {
                return Ok((*found).clone());
            }
        }
    }

    let rules_map: HashMap<&str, &CustomRoutingRule> = collection
        .custom_routing_rules
        .iter()
        .map(|r| (r.account_id.as_str(), r))
        .collect();

    let custom_group = |p: &AccountProfile| {
        let rule = rules_map.get(p.id.as_str());
        (
            !rule.is_some_and(|r| r.is_backup),
            rule.is_some_and(|r| r.is_preferred),
            rule.map_or(100, |r| r.priority),
        )
    };

    // 4. 策略只在通过共同准入的账号中排序或抽样。
    let is_failover = !attempted.is_empty();
    let selected = match strategy {
        RoutingStrategy::Random => eligible.choose(&mut rand::thread_rng()),
        RoutingStrategy::SingleAccount => eligible
            .iter()
            .find(|(p, _)| rules_map.get(p.id.as_str()).is_some_and(|r| r.is_preferred))
            .or_else(|| eligible.first()),
        RoutingStrategy::Custom => {
            if let Some(top_group) = eligible.iter().map(|(p, _)| custom_group(p)).max() {
                eligible.retain(|(p, _)| custom_group(p) == top_group);
            }
            eligible
                .choose_weighted(&mut rand::thread_rng(), |(p, _)| {
                    rules_map
                        .get(p.id.as_str())
                        .map_or(100, |r| u64::from(r.weight.max(1)))
                })
                .ok()
        }
        RoutingStrategy::Auto => eligible.iter().min_by_key(|(p, windows)| {
            let (primary, preferred, _) = custom_group(p);
            let health = health_snapshot.get(&p.id);
            let quota =
                RoutingQuota::new(*windows, collection.account_quota_floors.get(&p.id), now);
            let strikes =
                health.map_or(0, |h| effective_overload_strikes_for(h, model_scope_ref, now));
            let demote_until = health
                .and_then(|h| overload_demote_until_for(h, model_scope_ref, now))
                .unwrap_or(0);
            // 故障转移时优先挑近期已验证成功且在当前模型上无过载的健康账号，避免继续逐个撞进受限高额度号队列。
            let unproven_on_failover = is_failover
                && !health.is_some_and(|h| {
                    h.last_success_at.is_some()
                        && overload_demotion_tier_for(Some(h), model_scope_ref, now) == 0
                });
            (
                !primary,
                !preferred,
                strikes,
                demote_until,
                unproven_on_failover,
                health.map_or(0, |h| h.active_connections),
                Reverse(quota.balance_band()),
                health.map_or(0, |h| h.consecutive_failures),
                Reverse(p.priority),
                health.map_or(0, |h| h.last_dispatch_order),
            )
        }),
        RoutingStrategy::QuotaHighFirst
        | RoutingStrategy::QuotaLowFirst
        | RoutingStrategy::PlanHighFirst
        | RoutingStrategy::PlanLowFirst
        | RoutingStrategy::ExpirySoonFirst
        | RoutingStrategy::FiveHourResetSoonFirst => eligible.iter().min_by_key(|(p, windows)| {
            let health = health_snapshot.get(&p.id);
            let strikes =
                health.map_or(0, |h| effective_overload_strikes_for(h, model_scope_ref, now));
            let demote_until = health
                .and_then(|h| overload_demote_until_for(h, model_scope_ref, now))
                .unwrap_or(0);
            let quota =
                RoutingQuota::new(*windows, collection.account_quota_floors.get(&p.id), now);
            let (primary, missing_five_hour) = match strategy {
                RoutingStrategy::PlanHighFirst => (-i64::from(plan_rank(p)), false),
                RoutingStrategy::PlanLowFirst => (i64::from(plan_rank(p)), false),
                RoutingStrategy::ExpirySoonFirst => (subscription_expiry_timestamp(p), false),
                RoutingStrategy::FiveHourResetSoonFirst => (
                    quota.next_five_hour_reset.unwrap_or(i64::MAX),
                    !quota.has_five_hour,
                ),
                _ => (0, false),
            };
            let headroom = quota
                .headroom()
                .map(|remaining| {
                    let remaining = i64::from(remaining);
                    if strategy == RoutingStrategy::QuotaLowFirst {
                        remaining
                    } else {
                        -remaining
                    }
                })
                .unwrap_or(i64::MAX);
            let last_dispatch = health.map_or(0, |h| h.last_dispatch_order);
            (
                strikes,
                demote_until,
                primary,
                missing_five_hour,
                headroom,
                last_dispatch,
            )
        }),
    };
    selected
        .map(|(profile, _)| (*profile).clone())
        .ok_or_else(|| "无可用账号".to_string())
}
