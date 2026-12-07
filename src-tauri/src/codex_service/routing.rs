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

#[derive(Debug, Clone, Default)]
struct RuntimeHealthEntry {
    active_connections: u32,
    consecutive_failures: u32,
    last_success_at: Option<i64>,
    last_failure_at: Option<i64>,
    last_failure_status: Option<u16>,
    last_failure_category: Option<String>,
    last_failure_message: Option<String>,
    cooldown_until_ms: Option<i64>,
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
        entry.consecutive_failures = 0;
        entry.last_success_at = Some(now);
        entry.cooldown_until_ms = None;
        entry.last_failure_category = None;
        entry.last_failure_message = None;
    }
}

pub(crate) fn mark_account_failure(
    account_id: &str,
    http_status: Option<u16>,
    category: &str,
    message: &str,
    disable_cooling: bool,
) {
    let now = now_ms();
    if let Ok(mut map) = health_map().lock() {
        let entry = map.entry(account_id.to_string()).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.last_failure_at = Some(now);
        entry.last_failure_status = http_status;
        entry.last_failure_category = Some(category.to_string());
        entry.last_failure_message = Some(message.chars().take(240).collect());

        if !disable_cooling {
            let cooldown_ms = match http_status {
                Some(429) => 300_000,                   // 限流冷却 5 分钟
                Some(401 | 403) => 600_000,             // 鉴权失败冷却 10 分钟
                Some(500..=599) => 60_000 * entry.consecutive_failures.min(5) as i64,
                None => 45_000 * entry.consecutive_failures.min(4) as i64,
                _ => 30_000,
            };
            entry.cooldown_until_ms = Some(now + cooldown_ms);
        }
    }
}

pub(crate) fn recover_accounts(account_ids: &[String]) {
    if let Ok(mut map) = health_map().lock() {
        if account_ids.is_empty() {
            for entry in map.values_mut() {
                entry.consecutive_failures = 0;
                entry.cooldown_until_ms = None;
                entry.last_failure_category = None;
                entry.last_failure_message = None;
            }
        } else {
            for id in account_ids {
                if let Some(entry) = map.get_mut(id) {
                    entry.consecutive_failures = 0;
                    entry.cooldown_until_ms = None;
                    entry.last_failure_category = None;
                    entry.last_failure_message = None;
                }
            }
        }
    }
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

pub(crate) fn extract_profile_quota_percents(profile: &AccountProfile) -> (Option<u32>, Option<u32>) {
    if profile.api_config.is_some() {
        return (None, None);
    }
    let mut five_hour = None;
    let mut weekly = None;
    for limit in &profile.usage.detected_limits {
        if five_hour.is_none() && is_five_hour_limit(limit) {
            five_hour = limit_remaining_percent(limit);
        } else if weekly.is_none() && is_weekly_limit(limit) {
            weekly = limit_remaining_percent(limit);
        }
    }
    // 兜底：若窗口名称非标准，仅将未被识别为周窗口的首项回填到 5h
    if five_hour.is_none()
        && let Some(first) = profile.usage.detected_limits.first()
        && !is_weekly_limit(first)
    {
        five_hour = limit_remaining_percent(first);
    }
    if weekly.is_none()
        && let Some(second) = profile.usage.detected_limits.get(1)
        && !is_five_hour_limit(second)
    {
        weekly = limit_remaining_percent(second);
    }
    (five_hour, weekly)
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

/// 评估单账号当前是否可用于路由，以及不可用原因。
fn evaluate_account_eligibility(
    collection: &CodexServiceCollection,
    profile: &AccountProfile,
    upstream_model: Option<&str>,
    is_image: bool,
    health: Option<&RuntimeHealthEntry>,
) -> Result<(), &'static str> {
    if !profile.enabled {
        return Err("disabled");
    }
    if collection.paused_account_ids.iter().any(|id| id == &profile.id) {
        return Err("paused");
    }
    if collection.restrict_free_accounts && is_free_profile(profile) {
        return Err("free_restricted");
    }
    if profile_expired(profile) {
        return Err("subscription_expired");
    }
    if !collection.disable_cooling {
        let now = now_ms();
        if let Some(h) = health
            && h.cooldown_until_ms.is_some_and(|until| until > now)
        {
            return Err("cooling");
        }
        if let Some(until) = profile.cooldown_until.as_deref().and_then(parse_time)
            && until > Utc::now()
        {
            return Err("account_cooling");
        }
    }

    // 额度下限保护
    let (five_h, weekly) = extract_profile_quota_percents(profile);
    if let Some(floors) = collection.account_quota_floors.get(&profile.id) {
        if let (Some(min_h), Some(cur_h)) = (floors.hourly_percent, five_h)
            && cur_h <= min_h
        {
            return Err("hourly_quota_floor");
        }
        if let (Some(min_w), Some(cur_w)) = (floors.weekly_percent, weekly)
            && cur_w <= min_w
        {
            return Err("weekly_quota_floor");
        }
    }
    // 0% 剩余额度的 OAuth 账号默认排在不可用（除非没有探测数据）
    if profile.api_config.is_none() && (five_h == Some(0) || weekly == Some(0)) {
        return Err("quota_exhausted");
    }

    // 账号级禁用模型
    if let Some(model) = upstream_model {
        if let Some(rule) = collection
            .account_model_rules
            .iter()
            .find(|r| r.account_id == profile.id)
        {
            if matches_any_pattern(&rule.excluded_models, model) {
                return Err("model_excluded");
            }
        }
    }

    // 并发槽位限制
    let active = health.map(|h| h.active_connections).unwrap_or(0);
    let max_conc = collection
        .account_concurrency_limits
        .get(&profile.id)
        .copied()
        .filter(|v| *v > 0)
        .unwrap_or(collection.max_account_concurrency);
    if max_conc > 0 && active >= max_conc {
        return Err("concurrency_limit");
    }
    if is_image {
        let img_active = image_inflight_map()
            .lock()
            .ok()
            .and_then(|m| m.get(&profile.id).copied())
            .unwrap_or(0);
        if img_active >= collection.max_concurrent_image_requests.max(1) {
            return Err("image_concurrency_limit");
        }
    }

    Ok(())
}

/// 构建服务账号池中所有成员的健康快照。
pub(crate) fn build_account_health_list(
    collection: &CodexServiceCollection,
    profiles: &[AccountProfile],
) -> Vec<AccountHealthState> {
    let now = now_ms();
    let health_snapshot = health_map().lock().ok().map(|m| m.clone()).unwrap_or_default();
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
            let cooldown_until = entry.and_then(|e| e.cooldown_until_ms).filter(|u| *u > now);
            let cooldown_remaining_ms = cooldown_until
                .map(|until| (until - now).max(0) as u64)
                .unwrap_or(0);
            let eligibility = evaluate_account_eligibility(collection, profile, None, false, entry);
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
                available: eligibility.is_ok(),
                paused,
                active_connections: entry.map(|e| e.active_connections).unwrap_or(0),
                consecutive_failures: entry.map(|e| e.consecutive_failures).unwrap_or(0),
                last_success_at: entry.and_then(|e| e.last_success_at),
                last_failure_at: entry.and_then(|e| e.last_failure_at),
                last_failure_status: entry.and_then(|e| e.last_failure_status),
                last_failure_category: entry.and_then(|e| e.last_failure_category.clone()),
                last_failure_message: entry.and_then(|e| e.last_failure_message.clone()),
                cooldown_until,
                cooldown_remaining_ms,
                scheduler_reason: eligibility.err().map(ToString::to_string),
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
            || item.scheduler_reason.as_deref() == Some("cooling")
            || item.scheduler_reason.as_deref() == Some("account_cooling")
        {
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

/// 按当前服务策略、粘性 turn-state 归属、会话亲和与 API Key 范围选择最佳上游账号。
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
    let scoped_ids: Vec<String> = if api_key.inherit_account_pool {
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
    };

    if scoped_ids.is_empty() {
        return Err("API 账号池为空，请先在「账号池」或账号卡片中加入至少一个账号".to_string());
    }

    let health_snapshot = health_map().lock().ok().map(|m| m.clone()).unwrap_or_default();
    let profile_map: HashMap<&str, &AccountProfile> =
        profiles.iter().map(|p| (p.id.as_str(), p)).collect();

    let mut eligible: Vec<AccountProfile> = Vec::new();
    let mut reject_reasons: Vec<String> = Vec::new();

    for id in &scoped_ids {
        if attempted.contains(id) {
            continue;
        }
        let Some(profile) = profile_map.get(id.as_str()) else {
            continue;
        };
        let entry = health_snapshot.get(id);
        match evaluate_account_eligibility(collection, profile, Some(upstream_model), is_image, entry) {
            Ok(()) => eligible.push((*profile).clone()),
            Err(reason) => reject_reasons.push(format!("{}({})", profile.alias, reason)),
        }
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
