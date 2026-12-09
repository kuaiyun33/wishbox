//! Codex 服务账号调度引擎：10 种策略、命名池/Key 范围、会话亲和、额度下限保护、并发限制与健康冷却追踪。

use super::models::*;
use super::protocol::matches_any_pattern;
use super::store::now_ms;
use crate::accounts::{AccountProfile, DetectedLimit, parse_time};
use chrono::Utc;
use rand::seq::SliceRandom;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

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
struct RuntimeHealthEntry {
    active_connections: u32,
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
}

const BACKOFF_DECAY_WINDOW_MS: i64 = 5 * 60 * 1000;
const TRANSIENT_UPSTREAM_DELAYS_MS: [i64; 4] = [3_000, 8_000, 15_000, 30_000];
const MAX_QUOTA_BACKOFF_MS: i64 = 1_800_000;
const MIN_CONFIRMED_QUOTA_HINT_MS: i64 = 10_000;
const AUTH_FAILURE_COOLDOWN_MS: i64 = 60_000;
const TRANSIENT_STREAK_FLOOR_MS: i64 = 15_000;
const DEFAULT_TRANSIENT_RATE_LIMIT_MS: i64 = 1_000;
const MAX_TRANSIENT_RATE_LIMIT_MS: i64 = 10 * 60 * 1000;

/// 清空条目的活跃冷却与对外失败字段。`reset_backoff` 为 true 时同步清零退避阶梯。
fn clear_entry_failure_state(entry: &mut RuntimeHealthEntry, reset_backoff: bool) {
    entry.consecutive_failures = 0;
    entry.cooldown_until_ms = None;
    entry.cooldown_recorded_at_ms = None;
    entry.cooldown_kind = None;
    entry.last_failure_status = None;
    entry.last_failure_category = None;
    entry.last_failure_message = None;
    if reset_backoff {
        entry.backoff_level = 0;
        entry.non_quota_failures = 0;
    }
}

/// 当冷却窗口自然到期时自动清理过期冷却与残留失败标记，避免界面和状态统计永久滞留。
fn prune_expired_entry(entry: &mut RuntimeHealthEntry, now: i64) {
    if entry.cooldown_until_ms.is_some_and(|until| until <= now) {
        let reset_backoff = entry
            .last_failure_at
            .is_none_or(|at| now.saturating_sub(at) >= BACKOFF_DECAY_WINDOW_MS);
        clear_entry_failure_state(entry, reset_backoff);
    } else if entry.cooldown_until_ms.is_none()
        && entry
            .last_failure_at
            .is_some_and(|at| now.saturating_sub(at) >= BACKOFF_DECAY_WINDOW_MS)
    {
        entry.backoff_level = 0;
        entry.non_quota_failures = 0;
    }
}

/// 批量清理过期冷却并返回最新健康快照。
fn snapshot_health_pruned(now: i64) -> HashMap<String, RuntimeHealthEntry> {
    let Ok(mut map) = health_map().lock() else {
        return HashMap::new();
    };
    for entry in map.values_mut() {
        prune_expired_entry(entry, now);
    }
    map.clone()
}

#[derive(Debug, Clone)]
struct AffinityEntry {
    account_id: String,
    expires_at_ms: i64,
}

static HEALTH_STATE: OnceLock<Mutex<HashMap<String, RuntimeHealthEntry>>> = OnceLock::new();
static AFFINITY_STATE: OnceLock<Mutex<HashMap<String, AffinityEntry>>> = OnceLock::new();
static TURN_STATE_OWNERS: OnceLock<Mutex<HashMap<String, AffinityEntry>>> = OnceLock::new();
static IMAGE_INFLIGHT: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();

const TURN_STATE_OWNER_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const TURN_STATE_OWNER_MAX_ENTRIES: usize = 4096;

fn health_map() -> &'static Mutex<HashMap<String, RuntimeHealthEntry>> {
    HEALTH_STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn affinity_map() -> &'static Mutex<HashMap<String, AffinityEntry>> {
    AFFINITY_STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn turn_state_owner_map() -> &'static Mutex<HashMap<String, AffinityEntry>> {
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

pub(crate) fn mark_account_success(account_id: &str) {
    let now = now_ms();
    if let Ok(mut map) = health_map().lock() {
        let entry = map.entry(account_id.to_string()).or_default();
        entry.last_success_at = Some(now);
        clear_entry_failure_state(entry, true);
    }
}

/// 按 cockpit-tools 冷却策略记录上游失败：
/// - 共享网络抖动、连接/超时、流中断、客户端取消及请求级 4xx（400/普通 404/409/413/422）不冷却账号；
/// - 仅真实上游状态码（401/402/403/408/429/5xx）或本地凭据解密损坏写入冷却；
/// - 确认额度耗尽（429 + `confirmed_quota`）记为硬冷却，不受 `disable_cooling` 绕过；
/// - 其余故障记为短时软冷却，池中无健康账号时允许 `soft_fallback` 自动兜底恢复。
pub(crate) fn mark_account_failure_at(
    account_id: &str,
    http_status: Option<u16>,
    category: &str,
    message: &str,
    disable_cooling: bool,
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

    let Ok(mut map) = health_map().lock() else {
        return false;
    };
    let entry = map.entry(account_id.to_string()).or_default();
    prune_expired_entry(entry, now);

    let active_confirmed_quota = entry.cooldown_kind == Some(CooldownKind::ConfirmedQuota)
        && entry.cooldown_until_ms.is_some_and(|until| until > now);
    // 已确认额度耗尽的硬冷却不能被非 429 的软错误覆盖或缩短。
    if active_confirmed_quota && !is_confirmed_quota {
        if !matches!(http_status, Some(408 | 500..=599)) {
            entry.non_quota_failures = 0;
        }
        return false;
    }

    let is_transient_upstream = matches!(http_status, Some(408 | 500..=599));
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

    let (kind, next_until) = if is_confirmed_quota {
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
        (CooldownKind::ConfirmedQuota, merged)
    } else if http_status == Some(429) && options.transient_rate_limit {
        let delay = hint_ms
            .unwrap_or(DEFAULT_TRANSIENT_RATE_LIMIT_MS)
            .clamp(DEFAULT_TRANSIENT_RATE_LIMIT_MS, MAX_TRANSIENT_RATE_LIMIT_MS);
        let candidate = now.saturating_add(delay);
        let merged = prev_until.map_or(candidate, |cur| cur.max(candidate));
        (CooldownKind::Soft, merged)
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
        (CooldownKind::Soft, merged)
    } else if matches!(http_status, Some(401 | 402 | 403)) || is_local_credential_error {
        backoff_level = 0;
        (CooldownKind::Soft, now.saturating_add(AUTH_FAILURE_COOLDOWN_MS))
    } else {
        // 408 / 500..=599 瞬时上游故障：默认 3s -> 8s -> 15s -> 30s，连续 3 次非配额失败保底 15s；
        // 若上游显式给出 retry-after（如 SSE server_is_overloaded 携带 323s~360s），按该提示延长软冷却，避免双号乒乓。
        let idx = usize::from(backoff_level.min(3));
        let mut delay = TRANSIENT_UPSTREAM_DELAYS_MS[idx];
        backoff_level = backoff_level.saturating_add(1).min(3);
        if entry.non_quota_failures >= 3 {
            delay = delay.max(TRANSIENT_STREAK_FLOOR_MS);
        }
        if let Some(hint) = hint_ms {
            delay = delay.max(hint.min(MAX_TRANSIENT_RATE_LIMIT_MS));
        }
        let candidate = now.saturating_add(delay);
        let merged = prev_until.map_or(candidate, |cur| cur.max(candidate));
        (CooldownKind::Soft, merged)
    };
    entry.backoff_level = backoff_level;

    entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
    entry.last_failure_at = Some(now);
    entry.last_failure_status = http_status;
    entry.last_failure_category = Some(category.to_string());
    entry.last_failure_message = Some(message.chars().take(240).collect());
    entry.cooldown_kind = Some(kind);
    entry.cooldown_recorded_at_ms = Some(now);
    entry.cooldown_until_ms = Some(next_until);
    true
}

pub(crate) fn mark_account_failure(
    account_id: &str,
    http_status: Option<u16>,
    category: &str,
    message: &str,
    disable_cooling: bool,
    options: FailureCooldownOptions,
) -> bool {
    mark_account_failure_at(
        account_id,
        http_status,
        category,
        message,
        disable_cooling,
        options,
        now_ms(),
    )
}

/// 清除全部或指定账号的内存冷却与失败残留（含 `last_failure_status`）。
pub(crate) fn recover_accounts(account_ids: &[String]) {
    if let Ok(mut map) = health_map().lock() {
        if account_ids.is_empty() {
            for entry in map.values_mut() {
                clear_entry_failure_state(entry, true);
            }
        } else {
            for id in account_ids {
                if let Some(entry) = map.get_mut(id) {
                    clear_entry_failure_state(entry, true);
                }
            }
        }
    }
}

/// 开启 `disable_cooling` 时立即释放所有非确认额度耗尽的软冷却（对齐 cockpit-tools `set_cooling_disabled`）。
pub(crate) fn clear_soft_cooldowns_on_disable_cooling() {
    if let Ok(mut map) = health_map().lock() {
        for entry in map.values_mut() {
            if entry.cooldown_kind != Some(CooldownKind::ConfirmedQuota) {
                clear_entry_failure_state(entry, true);
            }
        }
    }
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
        clear_entry_failure_state(entry, true);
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
        clear_entry_failure_state(entry, true);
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
            AffinityEntry {
                account_id: account_id.to_string(),
                expires_at_ms: now.saturating_add(TURN_STATE_OWNER_TTL_MS),
            },
        );
    }
}

/// 查询 `x-codex-turn-state` 令牌对应的上游账号 ID。
pub(crate) fn lookup_turn_state_owner(turn_state: &str) -> Option<String> {
    let token = turn_state.trim();
    if token.is_empty() {
        return None;
    }
    let now = now_ms();
    let digest = turn_state_digest(token);
    let mut map = turn_state_owner_map().lock().ok()?;
    match map.get(&digest) {
        Some(entry) if entry.expires_at_ms > now => Some(entry.account_id.clone()),
        Some(_) => {
            map.remove(&digest);
            None
        }
        None => None,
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
        (Some(rem), Some(total)) if total > 0 => Some(((rem as f64 / total as f64) * 100.0).round() as u32),
        _ => None,
    }
}

fn is_five_hour_limit(limit: &DetectedLimit) -> bool {
    let w = limit.window.to_ascii_lowercase();
    let l = limit.label.as_deref().unwrap_or("").to_ascii_lowercase();
    w.contains("5h")
        || w.contains("5小时")
        || w.contains("5 小时")
        || w.contains("five")
        || w.contains("primary")
        || w.contains("short")
        || l.contains("5h")
        || l.contains("5小时")
        || l.contains("5 小时")
}

fn is_weekly_limit(limit: &DetectedLimit) -> bool {
    let w = limit.window.to_ascii_lowercase();
    let l = limit.label.as_deref().unwrap_or("").to_ascii_lowercase();
    w.contains("week")
        || w.contains("7d")
        || w.contains("周")
        || w.contains("7天")
        || w.contains("secondary")
        || l.contains("周")
        || l.contains("week")
        || l.contains("7天")
}

/// 识别 `additional_rate_limits` 产生的附加限额窗口（如 GPT reserve / code review / 专项模型限额），
/// 避免主窗口缺失时误把附加窗口当成主 5h 或主周额度。
fn is_additional_rate_limit(limit: &DetectedLimit) -> bool {
    let Some(raw_label) = limit.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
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
    remaining_percent: u32,
    reset_at_ms: Option<i64>,
}

fn limit_snapshot(limit: &DetectedLimit) -> Option<QuotaWindowSnapshot> {
    let remaining_percent = limit_remaining_percent(limit)?;
    let reset_at_ms = limit
        .reset_at
        .as_deref()
        .and_then(parse_time)
        .map(|dt| dt.timestamp_millis());
    Some(QuotaWindowSnapshot {
        remaining_percent,
        reset_at_ms,
    })
}

fn extract_profile_quota_windows(
    profile: &AccountProfile,
) -> (Option<QuotaWindowSnapshot>, Option<QuotaWindowSnapshot>) {
    if profile.api_config.is_some() {
        return (None, None);
    }
    let primary_limits: Vec<&DetectedLimit> = profile
        .usage
        .detected_limits
        .iter()
        .filter(|limit| !is_additional_rate_limit(limit))
        .collect();
    let mut five_hour = None;
    let mut weekly = None;
    for limit in &primary_limits {
        if five_hour.is_none() && is_five_hour_limit(limit) {
            five_hour = limit_snapshot(limit);
        } else if weekly.is_none() && is_weekly_limit(limit) {
            weekly = limit_snapshot(limit);
        }
    }
    // 兜底：若窗口名称非标准，仅将未被识别为周窗口的首项回填到 5h
    if five_hour.is_none()
        && let Some(first) = primary_limits.first()
        && !is_weekly_limit(first)
    {
        five_hour = limit_snapshot(first);
    }
    if weekly.is_none()
        && let Some(second) = primary_limits.get(1)
        && !is_five_hour_limit(second)
    {
        weekly = limit_snapshot(second);
    }
    (five_hour, weekly)
}

pub(crate) fn extract_profile_quota_percents(profile: &AccountProfile) -> (Option<u32>, Option<u32>) {
    let (five_h, weekly) = extract_profile_quota_windows(profile);
    (
        five_h.map(|w| w.remaining_percent),
        weekly.map(|w| w.remaining_percent),
    )
}

/// 额度刷新成功后，判断账号主窗口快照是否明确证实存在可用额度（对齐 cockpit-tools `quota_refresh_confirms_usable_allowance`）。
pub(crate) fn profile_quota_confirms_usable(profile: &AccountProfile, now_ms: i64) -> bool {
    if profile.api_config.is_some() {
        return true;
    }
    let (five_h, weekly) = extract_profile_quota_windows(profile);
    let usable = |w: QuotaWindowSnapshot| {
        w.remaining_percent > 0 && w.reset_at_ms.is_none_or(|reset| reset > now_ms)
    };
    (five_h.is_some() || weekly.is_some())
        && five_h.is_none_or(usable)
        && weekly.is_none_or(usable)
}

/// 计算账号因额度耗尽或保留下限导致的活跃冷却状态及最晚重置时间（对齐 cockpit-tools `account_quota_cooldown_at_floors`）。
/// 若某个受限窗口的 `reset_at <= now_ms`，视为已自动重置，不再阻塞调度。
fn profile_quota_cooldown_state(
    collection: &CodexServiceCollection,
    profile: &AccountProfile,
    now_ms: i64,
) -> Option<(&'static str, Option<i64>)> {
    if profile.api_config.is_some() {
        return None;
    }
    let (five_h, weekly) = extract_profile_quota_windows(profile);
    let floors = collection.account_quota_floors.get(&profile.id);
    let hourly_floor = floors.and_then(|f| f.hourly_percent).unwrap_or(0);
    let weekly_floor = floors.and_then(|f| f.weekly_percent).unwrap_or(0);

    let mut reason: Option<&'static str> = None;
    let mut reset_at_ms: Option<i64> = Some(0);
    let mut blocked = false;

    let checks = [
        (five_h, hourly_floor, if hourly_floor > 0 { "hourly_quota_floor" } else { "quota_exhausted" }),
        (weekly, weekly_floor, if weekly_floor > 0 { "weekly_quota_floor" } else { "quota_exhausted" }),
    ];

    for (window_opt, floor, floor_reason) in checks {
        let Some(window) = window_opt else {
            continue;
        };
        if window.remaining_percent > floor {
            continue;
        }
        // 关键：窗口重置时间已过则自动解除拦截，无需等待下一轮网络探测。
        if window.reset_at_ms.is_some_and(|reset| reset <= now_ms) {
            continue;
        }
        blocked = true;
        if reason.is_none() {
            reason = Some(if window.remaining_percent == 0 && floor == 0 {
                "quota_exhausted"
            } else {
                floor_reason
            });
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

fn five_hour_reset_timestamp(profile: &AccountProfile) -> i64 {
    profile
        .usage
        .detected_limits
        .iter()
        .find(|l| is_five_hour_limit(l))
        .and_then(|l| l.reset_at.as_deref())
        .and_then(parse_time)
        .map(|dt| dt.timestamp())
        .unwrap_or(i64::MAX)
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
    fn is_ready(self) -> bool {
        matches!(self, Self::Ready)
    }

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

fn is_cooling_scheduler_reason(reason: Option<&str>) -> bool {
    matches!(
        reason,
        Some(
            "cooling"
                | "account_cooling"
                | "quota_exhausted"
                | "hourly_quota_floor"
                | "weekly_quota_floor"
        )
    )
}

/// 评估单账号当前是否可用于路由，以及不可用原因与预期恢复时间。
fn evaluate_account_eligibility(
    collection: &CodexServiceCollection,
    profile: &AccountProfile,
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
        && let Some(rule) = collection
            .account_model_rules
            .iter()
            .find(|r| r.account_id == profile.id)
        && matches_any_pattern(&rule.excluded_models, model)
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
    let snapshot_quota = profile_quota_cooldown_state(collection, profile, now);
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
    if !collection.disable_cooling
        && let Some(until_ms) = health
            .and_then(|h| h.cooldown_until_ms)
            .filter(|until| *until > now)
    {
        return AccountEligibility::SoftCooling {
            reason: "cooling",
            until_ms,
        };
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
    let health_snapshot = snapshot_health_pruned(now);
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
            let eligibility =
                evaluate_account_eligibility(collection, profile, None, false, entry, now);
            let memory_cooldown_until = entry
                .filter(|e| {
                    !collection.disable_cooling
                        || e.cooldown_kind == Some(CooldownKind::ConfirmedQuota)
                })
                .and_then(|e| e.cooldown_until_ms)
                .filter(|u| *u > now);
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
                available: eligibility.is_ready(),
                paused,
                active_connections: entry.map(|e| e.active_connections).unwrap_or(0),
                consecutive_failures: if show_failure_meta {
                    entry.map(|e| e.consecutive_failures).unwrap_or(0)
                } else {
                    0
                },
                last_success_at: entry.and_then(|e| e.last_success_at),
                last_failure_at: entry.and_then(|e| e.last_failure_at),
                last_failure_status: show_failure_meta
                    .then(|| entry.and_then(|e| e.last_failure_status))
                    .flatten(),
                last_failure_category: show_failure_meta
                    .then(|| entry.and_then(|e| e.last_failure_category.clone()))
                    .flatten(),
                last_failure_message: show_failure_meta
                    .then(|| entry.and_then(|e| e.last_failure_message.clone()))
                    .flatten(),
                cooldown_until,
                cooldown_remaining_ms,
                scheduler_reason: eligibility.reason().map(ToString::to_string),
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
        if item.available {
            available_accounts += 1;
        }
        if item.paused {
            paused_accounts += 1;
        } else if item.cooldown_remaining_ms > 0
            || is_cooling_scheduler_reason(item.scheduler_reason.as_deref())
        {
            // 对齐 cockpit-tools：运行时冷却与额度耗尽/保留下限等待重置均计入“冷却”，不误报为“异常”。
            cooling_accounts += 1;
        } else if !item.available {
            abnormal_accounts += 1;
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
        abnormal_accounts,
        five_hour_remaining_percent: (five_h_cnt > 0).then_some(five_h_sum),
        weekly_remaining_percent: (weekly_cnt > 0).then_some(weekly_sum),
        plans,
    }
}

fn scoped_account_ids_for_key(
    collection: &CodexServiceCollection,
    api_key: &ServiceApiKey,
) -> Vec<String> {
    if api_key.inherit_account_pool {
        collection.account_ids.clone()
    } else if let Some(pool_id) = &api_key.account_pool_id {
        collection
            .account_pools
            .iter()
            .find(|p| &p.id == pool_id)
            .map(|p| p.account_ids.clone())
            .unwrap_or_else(|| api_key.account_ids.clone())
    } else {
        api_key.account_ids.clone()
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
    let health_snapshot = snapshot_health_pruned(now);
    let profile_map: HashMap<&str, &AccountProfile> =
        profiles.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut closest: Option<u64> = None;
    for id in &scoped_ids {
        if attempted.contains(id) {
            continue;
        }
        let Some(profile) = profile_map.get(id.as_str()) else {
            continue;
        };
        let entry = health_snapshot.get(id);
        match evaluate_account_eligibility(collection, profile, Some(upstream_model), is_image, entry, now) {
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

    let health_snapshot = snapshot_health_pruned(now);
    let profile_map: HashMap<&str, &AccountProfile> =
        profiles.iter().map(|p| (p.id.as_str(), p)).collect();

    let mut eligible: Vec<AccountProfile> = Vec::new();
    let mut soft_candidates: Vec<(i64, AccountProfile)> = Vec::new();
    let mut reject_reasons: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    for id in &scoped_ids {
        if !seen.insert(id.as_str()) || attempted.contains(id) {
            continue;
        }
        let Some(profile) = profile_map.get(id.as_str()) else {
            continue;
        };
        let entry = health_snapshot.get(id);
        match evaluate_account_eligibility(
            collection,
            profile,
            Some(upstream_model),
            is_image,
            entry,
            now,
        ) {
            AccountEligibility::Ready => eligible.push((*profile).clone()),
            AccountEligibility::SoftCooling { until_ms, .. } => {
                soft_candidates.push((until_ms, (*profile).clone()));
            }
            AccountEligibility::Blocked { reason, .. } => {
                reject_reasons.push(format!("{}({})", profile.alias, reason));
            }
        }
    }

    // 对齐 cockpit-tools：若所有候选账号均无硬阻断之外的可用项，则按剩余软冷却最短顺序兜底放行。
    if eligible.is_empty() && !soft_candidates.is_empty() {
        soft_candidates.sort_by_key(|(until_ms, _)| *until_ms);
        return Ok(soft_candidates.remove(0).1);
    }

    if eligible.is_empty() {
        let hint = if reject_reasons.is_empty() {
            "所有候选账号均已尝试失败".to_string()
        } else {
            format!("无可用账号：{}", reject_reasons.into_iter().take(4).collect::<Vec<_>>().join("、"))
        };
        return Err(hint);
    }

    // 1. 非生图请求优先命中 x-codex-turn-state 签发账号，再回退会话亲和绑定（最大化 KV 缓存命中）
    if !is_image {
        if let Some(owner_id) = preferred_turn_state_account_id
            && let Some(found) = eligible.iter().find(|p| p.id == owner_id)
        {
            return Ok(found.clone());
        }
        if collection.session_affinity
            && let Some(bound_id) = lookup_session_affinity(session_key)
            && let Some(found) = eligible.iter().find(|p| p.id == bound_id)
        {
            return Ok(found.clone());
        }
    }

    // 2. 生图请求优先选择当前图片任务最少的账号
    if is_image {
        let img_map = image_inflight_map().lock().ok().map(|m| m.clone()).unwrap_or_default();
        eligible.sort_by_key(|p| img_map.get(&p.id).copied().unwrap_or(0));
        return Ok(eligible.remove(0));
    }

    // 3. API Key 优先账号列表
    if !api_key.priority_account_ids.is_empty() {
        for pref_id in &api_key.priority_account_ids {
            if let Some(found) = eligible.iter().find(|p| &p.id == pref_id) {
                return Ok(found.clone());
            }
        }
    }

    let rules_map: HashMap<&str, &CustomRoutingRule> = collection
        .custom_routing_rules
        .iter()
        .map(|r| (r.account_id.as_str(), r))
        .collect();

    let quota_score = |p: &AccountProfile| -> u32 {
        let (h, w) = extract_profile_quota_percents(p);
        match (h, w) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => 80,
        }
    };

    // 4. 按策略排序或抽样
    match collection.routing_strategy {
        RoutingStrategy::Random => {
            let mut rng = rand::thread_rng();
            eligible.shuffle(&mut rng);
            Ok(eligible.remove(0))
        }
        RoutingStrategy::SingleAccount => {
            // 优先选标记了 is_preferred 的账号，否则按账号池顺序第一个
            if let Some(pos) = eligible
                .iter()
                .position(|p| rules_map.get(p.id.as_str()).is_some_and(|r| r.is_preferred))
            {
                return Ok(eligible.remove(pos));
            }
            Ok(eligible.remove(0))
        }
        RoutingStrategy::QuotaHighFirst => {
            eligible.sort_by(|a, b| quota_score(b).cmp(&quota_score(a)));
            Ok(eligible.remove(0))
        }
        RoutingStrategy::QuotaLowFirst => {
            eligible.sort_by(|a, b| quota_score(a).cmp(&quota_score(b)));
            Ok(eligible.remove(0))
        }
        RoutingStrategy::PlanHighFirst => {
            eligible.sort_by(|a, b| plan_rank(b).cmp(&plan_rank(a)).then_with(|| quota_score(b).cmp(&quota_score(a))));
            Ok(eligible.remove(0))
        }
        RoutingStrategy::PlanLowFirst => {
            eligible.sort_by(|a, b| plan_rank(a).cmp(&plan_rank(b)).then_with(|| quota_score(b).cmp(&quota_score(a))));
            Ok(eligible.remove(0))
        }
        RoutingStrategy::ExpirySoonFirst => {
            eligible.sort_by(|a, b| {
                subscription_expiry_timestamp(a)
                    .cmp(&subscription_expiry_timestamp(b))
                    .then_with(|| quota_score(b).cmp(&quota_score(a)))
            });
            Ok(eligible.remove(0))
        }
        RoutingStrategy::FiveHourResetSoonFirst => {
            eligible.sort_by(|a, b| {
                five_hour_reset_timestamp(a)
                    .cmp(&five_hour_reset_timestamp(b))
                    .then_with(|| quota_score(b).cmp(&quota_score(a)))
            });
            Ok(eligible.remove(0))
        }
        RoutingStrategy::Custom => {
            // 优先组：先非备用，再按 is_preferred -> priority 降序 -> 按权重随机
            let primary: Vec<AccountProfile> = eligible
                .iter()
                .filter(|p| !rules_map.get(p.id.as_str()).is_some_and(|r| r.is_backup))
                .cloned()
                .collect();
            let mut pool = if primary.is_empty() { eligible } else { primary };
            pool.sort_by(|a, b| {
                let ra = rules_map.get(a.id.as_str());
                let rb = rules_map.get(b.id.as_str());
                let pref_a = ra.is_some_and(|r| r.is_preferred);
                let pref_b = rb.is_some_and(|r| r.is_preferred);
                let pri_a = ra.map(|r| r.priority).unwrap_or(100);
                let pri_b = rb.map(|r| r.priority).unwrap_or(100);
                pref_b.cmp(&pref_a).then_with(|| pri_b.cmp(&pri_a))
            });
            let top_pref = rules_map.get(pool[0].id.as_str()).is_some_and(|r| r.is_preferred);
            let top_pri = rules_map.get(pool[0].id.as_str()).map(|r| r.priority).unwrap_or(100);
            let top_group: Vec<AccountProfile> = pool
                .into_iter()
                .filter(|p| {
                    let r = rules_map.get(p.id.as_str());
                    r.is_some_and(|x| x.is_preferred) == top_pref
                        && r.map(|x| x.priority).unwrap_or(100) == top_pri
                })
                .collect();
            if top_group.len() == 1 {
                return Ok(top_group[0].clone());
            }
            let total_weight: u64 = top_group
                .iter()
                .map(|p| rules_map.get(p.id.as_str()).map(|r| r.weight.max(1) as u64).unwrap_or(100))
                .sum();
            let mut pick = (rand::random::<u64>()) % total_weight.max(1);
            for candidate in &top_group {
                let w = rules_map
                    .get(candidate.id.as_str())
                    .map(|r| r.weight.max(1) as u64)
                    .unwrap_or(100);
                if pick < w {
                    return Ok(candidate.clone());
                }
                pick -= w;
            }
            Ok(top_group[0].clone())
        }
        RoutingStrategy::Auto => {
            // 智能均衡：非备用 -> 首选 -> 活跃连接少 -> 剩余额度高 -> 连续失败少 -> 优先级高
            eligible.sort_by(|a, b| {
                let ra = rules_map.get(a.id.as_str());
                let rb = rules_map.get(b.id.as_str());
                let backup_a = ra.is_some_and(|r| r.is_backup);
                let backup_b = rb.is_some_and(|r| r.is_backup);
                let pref_a = ra.is_some_and(|r| r.is_preferred);
                let pref_b = rb.is_some_and(|r| r.is_preferred);
                let active_a = health_snapshot.get(&a.id).map(|h| h.active_connections).unwrap_or(0);
                let active_b = health_snapshot.get(&b.id).map(|h| h.active_connections).unwrap_or(0);
                let fail_a = health_snapshot.get(&a.id).map(|h| h.consecutive_failures).unwrap_or(0);
                let fail_b = health_snapshot.get(&b.id).map(|h| h.consecutive_failures).unwrap_or(0);
                backup_a
                    .cmp(&backup_b)
                    .then_with(|| pref_b.cmp(&pref_a))
                    .then_with(|| active_a.cmp(&active_b))
                    .then_with(|| quota_score(b).cmp(&quota_score(a)))
                    .then_with(|| fail_a.cmp(&fail_b))
                    .then_with(|| b.priority.cmp(&a.priority))
            });
            Ok(eligible.remove(0))
        }
    }
}
