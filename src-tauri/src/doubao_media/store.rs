//! 豆包媒体网关配置、凭据与日志文件持久化（独立数据目录，原子写盘，0o600 权限）。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::models::{
    DEFAULT_ACCOUNT_ID, DEFAULT_EMBEDDED_SESSION_ID, DEFAULT_GATEWAY_PORT,
    DEFAULT_PROFILE_DIR_NAME, DoubaoAccountPoolFile, DoubaoAccountRecord, DoubaoMediaConfig,
    LegacyImportResult, LogEntry, UpdateConfigInput, UpdateCredentialsInput,
    VoiceCredentialsSummary,
};

static STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock_store() -> std::sync::MutexGuard<'static, ()> {
    STORE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// 返回模块独立数据根目录：`app_data_dir()/doubao-media`。
pub(crate) fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{e}"))?;
    let dir = base.join("doubao-media");
    ensure_private_dir(&dir)?;
    Ok(dir)
}

pub(crate) fn profile_dir_in(dir: &Path) -> PathBuf {
    dir.join("chrome-profile")
}

pub(crate) fn config_path_in(dir: &Path) -> PathBuf {
    dir.join("config.json")
}

pub(crate) fn env_path_in(dir: &Path) -> PathBuf {
    dir.join(".env.local")
}

pub(crate) fn ark_keys_path_in(dir: &Path) -> PathBuf {
    dir.join("ark_keys.json")
}

pub(crate) fn doubao_accounts_path_in(dir: &Path) -> PathBuf {
    dir.join("doubao_accounts.json")
}

pub(crate) fn sessions_ledger_path_in(dir: &Path) -> PathBuf {
    dir.join("doubao_sessions.json")
}

pub(crate) fn account_profile_dir_in(dir: &Path, rec: &DoubaoAccountRecord) -> PathBuf {
    if rec.id == DEFAULT_ACCOUNT_ID {
        return profile_dir_in(dir);
    }
    let rel = rec.profile_dir_name.trim();
    if rel.is_empty() {
        dir.join("chrome-profiles").join(&rec.id)
    } else {
        let p = PathBuf::from(rel);
        if p.is_absolute() { p } else { dir.join(p) }
    }
}

pub(crate) fn sanitize_account_id(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

pub(crate) fn account_worker_mode_path_in(dir: &Path, account_id: &str) -> PathBuf {
    let id = sanitize_account_id(account_id);
    if id.is_empty() || id == DEFAULT_ACCOUNT_ID {
        worker_mode_path_in(dir)
    } else {
        dir.join(format!("silent_worker_mode_{id}.txt"))
    }
}

pub(crate) fn read_account_worker_mode_in(dir: &Path, account_id: &str) -> String {
    fs::read_to_string(account_worker_mode_path_in(dir, account_id))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "headless".to_string())
}

pub(crate) fn write_account_worker_mode_in(dir: &Path, account_id: &str, mode: &str) {
    let _ = write_atomic_private(&account_worker_mode_path_in(dir, account_id), mode);
}

fn is_valid_account_strategy(s: &str) -> bool {
    matches!(s, "round-robin" | "least-used" | "random")
}

fn pick_next_cdp_port(used: &HashSet<u16>, gateway_port: u16, start_from: u16, check_bind: bool) -> u16 {
    let mut cand = start_from.max(1024);
    for _ in 0..4000 {
        if cand != gateway_port && !used.contains(&cand) {
            if !check_bind || std::net::TcpListener::bind(("127.0.0.1", cand)).is_ok() {
                return cand;
            }
        }
        cand = if cand >= 65535 { 10000 } else { cand + 1 };
    }
    // 兜底：若 bind 检测全部失败则退回仅做配置去重
    let mut fallback = start_from.max(1024);
    for _ in 0..4000 {
        if fallback != gateway_port && !used.contains(&fallback) {
            return fallback;
        }
        fallback = if fallback >= 65535 { 10000 } else { fallback + 1 };
    }
    9226
}

fn default_account_record(cdp_port: u16) -> DoubaoAccountRecord {
    DoubaoAccountRecord {
        id: DEFAULT_ACCOUNT_ID.to_string(),
        label: "主账号 #1".to_string(),
        cdp_port,
        session_id: DEFAULT_EMBEDDED_SESSION_ID.to_string(),
        profile_dir_name: DEFAULT_PROFILE_DIR_NAME.to_string(),
        enabled: true,
        auto_paused: false,
        auto_pause_reason: String::new(),
        status: "healthy".to_string(),
        cooldown_until: 0,
        daily_quota_limit: None,
        daily_used_today: 0,
        daily_used_date: chrono::Local::now().format("%Y-%m-%d").to_string(),
        last_quota_checked_at: String::new(),
        success_count: 0,
        fail_count: 0,
        consecutive_fails: 0,
        last_used_at: String::new(),
        last_error: String::new(),
        last_error_code: String::new(),
        account_hint: String::new(),
        created_at: chrono::Utc::now().to_rfc3339(),
    }
}

pub(crate) fn clamp_refresh_interval_sec(raw: u64) -> u64 {
    if raw == 0 {
        0
    } else {
        raw.clamp(60, 86400)
    }
}

fn normalize_accounts_pool(mut pool: DoubaoAccountPoolFile, cfg: &DoubaoMediaConfig) -> DoubaoAccountPoolFile {
    pool.version = 1;
    let strat = pool.strategy.trim().to_ascii_lowercase();
    pool.strategy = if is_valid_account_strategy(&strat) {
        strat
    } else {
        "round-robin".to_string()
    };

    let mut used_ports: HashSet<u16> = HashSet::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (idx, mut rec) in pool.accounts.into_iter().enumerate() {
        let mut id = sanitize_account_id(&rec.id);
        if id.is_empty() {
            id = if idx == 0 {
                DEFAULT_ACCOUNT_ID.to_string()
            } else {
                format!("acc_{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
            };
        }
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let is_default = id == DEFAULT_ACCOUNT_ID;
        rec.id = id.clone();
        if rec.label.trim().is_empty() {
            rec.label = if is_default {
                "主账号 #1".to_string()
            } else {
                format!("豆包账号 #{}", out.len() + 1)
            };
        } else {
            rec.label = rec.label.trim().to_string();
        }
        if rec.cdp_port < 1024 || rec.cdp_port == cfg.gateway_port || used_ports.contains(&rec.cdp_port) {
            let start = if is_default {
                cfg.cdp_port
            } else {
                cfg.cdp_port.saturating_add((out.len() + 1) as u16)
            };
            rec.cdp_port = pick_next_cdp_port(&used_ports, cfg.gateway_port, start, false);
        }
        used_ports.insert(rec.cdp_port);
        if rec.session_id.trim().is_empty() {
            rec.session_id = if is_default {
                DEFAULT_EMBEDDED_SESSION_ID.to_string()
            } else {
                format!("doubao-media-{id}")
            };
        }
        if rec.profile_dir_name.trim().is_empty() {
            rec.profile_dir_name = if is_default {
                DEFAULT_PROFILE_DIR_NAME.to_string()
            } else {
                format!("chrome-profiles/{id}")
            };
        }
        if rec.status.trim().is_empty() {
            rec.status = "healthy".to_string();
        }
        if rec.created_at.trim().is_empty() {
            rec.created_at = chrono::Utc::now().to_rfc3339();
        }
        out.push(rec);
    }

    if out.is_empty() {
        out.push(default_account_record(cfg.cdp_port));
    }
    if pool.last_account_id.trim().is_empty() || !out.iter().any(|a| a.id == pool.last_account_id) {
        pool.last_account_id = out[0].id.clone();
    }
    pool.accounts = out;
    pool
}

/// 读取并归一化 `doubao_accounts.json`（文件缺失时自动以 `cfg.cdp_port` 引导默认主账号，零迁移升级）。
pub(crate) fn load_accounts_pool_file_in(dir: &Path, cfg: &DoubaoMediaConfig) -> DoubaoAccountPoolFile {
    let path = doubao_accounts_path_in(dir);
    let parsed = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<DoubaoAccountPoolFile>(&raw).ok())
        .unwrap_or_else(|| DoubaoAccountPoolFile {
            version: 1,
            strategy: "round-robin".to_string(),
            rr_cursor: 0,
            last_rr_account_id: String::new(),
            last_account_id: DEFAULT_ACCOUNT_ID.to_string(),
            auto_refresh_interval_sec: 600,
            last_quota_refresh_at: String::new(),
            accounts: vec![default_account_record(cfg.cdp_port)],
        });
    normalize_accounts_pool(parsed, cfg)
}

pub(crate) fn save_accounts_pool_file_in(
    dir: &Path,
    pool: &DoubaoAccountPoolFile,
) -> Result<(), String> {
    let text = serde_json::to_string_pretty(pool)
        .map_err(|e| format!("序列化豆包账号池失败：{e}"))?;
    write_atomic_private(&doubao_accounts_path_in(dir), &text)
}

pub(crate) fn find_account_record(
    dir: &Path,
    cfg: &DoubaoMediaConfig,
    account_id: Option<&str>,
) -> Result<DoubaoAccountRecord, String> {
    let pool = load_accounts_pool_file_in(dir, cfg);
    let target = account_id.map(sanitize_account_id).unwrap_or_default();
    if target.is_empty() {
        return pool
            .accounts
            .iter()
            .find(|a| a.id == DEFAULT_ACCOUNT_ID)
            .or_else(|| pool.accounts.first())
            .cloned()
            .ok_or_else(|| "豆包账号池为空".to_string());
    }
    pool.accounts
        .into_iter()
        .find(|a| a.id == target)
        .ok_or_else(|| format!("未找到豆包账号 ID：{target}"))
}

pub(crate) fn add_doubao_account_in(
    dir: &Path,
    label: &str,
    cdp_port: Option<u16>,
    enabled: bool,
) -> Result<DoubaoAccountRecord, String> {
    let _g = lock_store();
    let cfg = load_config_from_dir(dir);
    let mut pool = load_accounts_pool_file_in(dir, &cfg);
    let used: HashSet<u16> = pool.accounts.iter().map(|a| a.cdp_port).collect();

    let port = if let Some(p) = cdp_port {
        if p < 1024 {
            return Err(format!("CDP 端口无效：{p}（需在 1024~65535 之间）"));
        }
        if p == cfg.gateway_port {
            return Err(format!("CDP 端口 {p} 与本地 HTTP 网关端口冲突"));
        }
        if let Some(dup) = pool.accounts.iter().find(|a| a.cdp_port == p) {
            return Err(format!("CDP 端口 {p} 已被账号「{}」占用", dup.label));
        }
        p
    } else {
        let max_port = pool.accounts.iter().map(|a| a.cdp_port).max().unwrap_or(cfg.cdp_port);
        pick_next_cdp_port(&used, cfg.gateway_port, max_port.saturating_add(1), true)
    };

    let mut id = format!("acc_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    while pool.accounts.iter().any(|a| a.id == id) {
        id = format!("acc_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    }
    let clean_label = label.trim();
    let final_label = if clean_label.is_empty() {
        format!("豆包账号 #{}", pool.accounts.len() + 1)
    } else {
        clean_label.to_string()
    };

    let rec = DoubaoAccountRecord {
        id: id.clone(),
        label: final_label,
        cdp_port: port,
        session_id: format!("doubao-media-{id}"),
        profile_dir_name: format!("chrome-profiles/{id}"),
        enabled,
        auto_paused: false,
        auto_pause_reason: String::new(),
        status: "healthy".to_string(),
        cooldown_until: 0,
        daily_quota_limit: None,
        daily_used_today: 0,
        daily_used_date: chrono::Local::now().format("%Y-%m-%d").to_string(),
        last_quota_checked_at: String::new(),
        success_count: 0,
        fail_count: 0,
        consecutive_fails: 0,
        last_used_at: String::new(),
        last_error: String::new(),
        last_error_code: String::new(),
        account_hint: String::new(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    pool.accounts.push(rec.clone());
    save_accounts_pool_file_in(dir, &pool)?;
    Ok(rec)
}

pub(crate) fn update_doubao_account_in(
    dir: &Path,
    id: &str,
    label: Option<String>,
    enabled: Option<bool>,
    cdp_port: Option<u16>,
) -> Result<(DoubaoAccountRecord, DoubaoAccountRecord), String> {
    let _g = lock_store();
    let mut cfg = load_config_from_dir(dir);
    let mut pool = load_accounts_pool_file_in(dir, &cfg);
    let target = sanitize_account_id(id);
    let Some(idx) = pool.accounts.iter().position(|a| a.id == target) else {
        return Err(format!("未找到豆包账号 ID：{id}"));
    };
    let prev = pool.accounts[idx].clone();

    if let Some(p) = cdp_port {
        if p < 1024 {
            return Err(format!("CDP 端口无效：{p}（需在 1024~65535 之间）"));
        }
        if p == cfg.gateway_port {
            return Err(format!("CDP 端口 {p} 与本地 HTTP 网关端口冲突"));
        }
        if let Some(dup) = pool.accounts.iter().find(|a| a.id != target && a.cdp_port == p) {
            return Err(format!("CDP 端口 {p} 已被账号「{}」占用", dup.label));
        }
        pool.accounts[idx].cdp_port = p;
        if target == DEFAULT_ACCOUNT_ID && cfg.cdp_port != p {
            cfg.cdp_port = p;
            save_config_to_dir(dir, &cfg)?;
        }
    }
    if let Some(l) = label {
        let trimmed = l.trim();
        if !trimmed.is_empty() {
            pool.accounts[idx].label = trimmed.to_string();
        }
    }
    if let Some(en) = enabled {
        pool.accounts[idx].enabled = en;
    }

    let next = pool.accounts[idx].clone();
    save_accounts_pool_file_in(dir, &pool)?;
    Ok((prev, next))
}

pub(crate) fn delete_doubao_account_in(dir: &Path, id: &str) -> Result<DoubaoAccountRecord, String> {
    let _g = lock_store();
    let cfg = load_config_from_dir(dir);
    let mut pool = load_accounts_pool_file_in(dir, &cfg);
    let target = sanitize_account_id(id);
    if target == DEFAULT_ACCOUNT_ID {
        return Err("默认主账号不可删除（如暂不参与轮询，可关闭其「启用」开关）".to_string());
    }
    let Some(idx) = pool.accounts.iter().position(|a| a.id == target) else {
        return Err(format!("未找到豆包账号 ID：{id}"));
    };
    if pool.accounts.len() <= 1 {
        return Err("至少需要保留 1 个豆包账号".to_string());
    }
    let removed = pool.accounts.remove(idx);
    if pool.last_account_id == target {
        pool.last_account_id = pool
            .accounts
            .first()
            .map(|a| a.id.clone())
            .unwrap_or_else(|| DEFAULT_ACCOUNT_ID.to_string());
    }
    if pool.last_rr_account_id == target {
        pool.last_rr_account_id.clear();
    }
    save_accounts_pool_file_in(dir, &pool)?;
    let _ = fs::remove_file(account_worker_mode_path_in(dir, &target));
    Ok(removed)
}

pub(crate) fn update_doubao_account_quota_in(
    dir: &Path,
    id: &str,
    daily_quota_limit: Option<i64>,
    reset_daily_used: bool,
) -> Result<DoubaoAccountRecord, String> {
    let _g = lock_store();
    let cfg = load_config_from_dir(dir);
    let mut pool = load_accounts_pool_file_in(dir, &cfg);
    let target = sanitize_account_id(id);
    let Some(acc) = pool.accounts.iter_mut().find(|a| a.id == target) else {
        return Err(format!("未找到豆包账号 ID：{id}"));
    };
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if acc.daily_used_date != today {
        acc.daily_used_date = today.clone();
        acc.daily_used_today = 0;
    }
    if reset_daily_used {
        acc.daily_used_today = 0;
        acc.daily_used_date = today;
    }
    if let Some(lim) = daily_quota_limit {
        acc.daily_quota_limit = if lim <= 0 {
            None
        } else {
            Some((lim as u64).min(100_000))
        };
    }
    if let Some(lim) = acc.daily_quota_limit {
        if acc.daily_used_today >= lim {
            acc.status = "exhausted".to_string();
            acc.auto_paused = true;
            acc.auto_pause_reason = format!("已达今日参考上限（{}/{lim}），次日自动恢复", acc.daily_used_today);
        } else if acc.status == "exhausted" && acc.auto_pause_reason.contains("今日参考上限") {
            acc.status = "healthy".to_string();
            acc.auto_paused = false;
            acc.auto_pause_reason.clear();
            acc.cooldown_until = 0;
        }
    } else if acc.status == "exhausted" && acc.auto_pause_reason.contains("今日参考上限") {
        acc.status = "healthy".to_string();
        acc.auto_paused = false;
        acc.auto_pause_reason.clear();
        acc.cooldown_until = 0;
    }
    let next = acc.clone();
    save_accounts_pool_file_in(dir, &pool)?;
    Ok(next)
}

pub(crate) fn set_doubao_account_refresh_interval_in(
    dir: &Path,
    interval_sec: u64,
) -> Result<u64, String> {
    let clamped = clamp_refresh_interval_sec(interval_sec);
    let _g = lock_store();
    let cfg = load_config_from_dir(dir);
    let mut pool = load_accounts_pool_file_in(dir, &cfg);
    pool.auto_refresh_interval_sec = clamped;
    save_accounts_pool_file_in(dir, &pool)?;
    Ok(clamped)
}

pub(crate) fn set_doubao_account_strategy_in(dir: &Path, strategy: &str) -> Result<String, String> {
    let s = strategy.trim().to_ascii_lowercase();
    if !is_valid_account_strategy(&s) {
        return Err(format!("不支持的调度策略：{strategy}（可选 round-robin / least-used / random）"));
    }
    let _g = lock_store();
    let cfg = load_config_from_dir(dir);
    let mut pool = load_accounts_pool_file_in(dir, &cfg);
    pool.strategy = s.clone();
    save_accounts_pool_file_in(dir, &pool)?;
    Ok(s)
}

pub(crate) fn reset_doubao_account_in(dir: &Path, id: Option<&str>) -> Result<usize, String> {
    let _g = lock_store();
    let cfg = load_config_from_dir(dir);
    let mut pool = load_accounts_pool_file_in(dir, &cfg);
    let target = id.map(sanitize_account_id).unwrap_or_default();
    let mut count = 0usize;
    for acc in &mut pool.accounts {
        if target.is_empty() || acc.id == target {
            // 注意：绝不修改用户手动关闭的 enabled=false
            acc.status = "healthy".to_string();
            acc.auto_paused = false;
            acc.auto_pause_reason.clear();
            acc.cooldown_until = 0;
            acc.consecutive_fails = 0;
            acc.last_error.clear();
            acc.last_error_code.clear();
            count += 1;
        }
    }
    save_accounts_pool_file_in(dir, &pool)?;
    Ok(count)
}

/// 当登录监听或手动验证后确认该账号已登录且无验证浮层时，更新其健康态与昵称提示。
pub(crate) fn mark_doubao_account_healthy_in(
    dir: &Path,
    account_id: &str,
    account_hint: Option<&str>,
) {
    let _g = lock_store();
    let cfg = load_config_from_dir(dir);
    let path = doubao_accounts_path_in(dir);
    if !path.is_file() && account_id == DEFAULT_ACCOUNT_ID && account_hint.unwrap_or("").is_empty() {
        return;
    }
    let mut pool = load_accounts_pool_file_in(dir, &cfg);
    let target = sanitize_account_id(account_id);
    if let Some(acc) = pool.accounts.iter_mut().find(|a| a.id == target) {
        let mut changed = false;
        if matches!(acc.status.as_str(), "login_required" | "needs_verify" | "offline") {
            acc.status = "healthy".to_string();
            acc.auto_paused = false;
            acc.auto_pause_reason.clear();
            acc.cooldown_until = 0;
            acc.consecutive_fails = 0;
            acc.last_error.clear();
            acc.last_error_code.clear();
            changed = true;
        }
        if let Some(h) = account_hint.map(str::trim).filter(|s| !s.is_empty()) {
            let clipped: String = h.chars().take(48).collect();
            if acc.account_hint != clipped {
                acc.account_hint = clipped;
                changed = true;
            }
        }
        if changed {
            let _ = save_accounts_pool_file_in(dir, &pool);
        }
    }
}

/// 读取本地会话账本。
fn read_sessions_ledger_in(dir: &Path) -> Vec<Value> {
    let Some(ledger) = fs::read_to_string(sessions_ledger_path_in(dir))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
    else {
        return Vec::new();
    };
    match ledger {
        Value::Array(items) => items,
        Value::Object(mut object) => match object.remove("sessions") {
            Some(Value::Array(items)) => items,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// 读取会话已绑定的账号 ID，未绑定时返回空字符串。
fn session_account_id(item: &Value) -> String {
    item.get("accountId")
        .and_then(Value::as_str)
        .map(sanitize_account_id)
        .unwrap_or_default()
}

/// 统计每个账号绑定的会话数，未绑定的会话归入默认主账号。
pub(crate) fn count_sessions_by_account(dir: &Path) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for item in read_sessions_ledger_in(dir) {
        let mut key = session_account_id(&item);
        if key.is_empty() {
            key = DEFAULT_ACCOUNT_ID.to_string();
        }
        *map.entry(key).or_insert(0) += 1;
    }
    map
}

/// 离线时按更新时间倒序读取指定账号的最近会话，并补齐当前工位信息。
pub(crate) fn list_local_conversations_in(
    dir: &Path,
    cfg: &DoubaoMediaConfig,
    account_id: &str,
    limit: usize,
) -> Vec<Value> {
    let pool = load_accounts_pool_file_in(dir, cfg);
    let mut sessions = read_sessions_ledger_in(dir);
    sessions.retain(|item| {
        if account_id.is_empty() {
            return true;
        }
        let id = session_account_id(item);
        let effective = if id.is_empty() { DEFAULT_ACCOUNT_ID } else { &id };
        effective == account_id
    });
    sessions.sort_by_cached_key(|item| {
        let time = item
            .get("updatedAt")
            .and_then(Value::as_str)
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .map(|time| time.timestamp_millis());
        let id = item.get("conversationId").and_then(Value::as_str).unwrap_or_default();
        (std::cmp::Reverse(time), id.to_owned())
    });
    sessions.truncate(limit);

    for item in &mut sessions {
        let id = session_account_id(item);
        let resolved_id = if id.is_empty() && pool.accounts.len() == 1 {
            &pool.accounts[0].id
        } else {
            &id
        };
        if let Some(account) = pool.accounts.iter().find(|account| &account.id == resolved_id)
            && let Some(object) = item.as_object_mut()
        {
            object.insert("accountId".to_string(), json!(account.id));
            object.insert("accountLabel".to_string(), json!(account.label));
            object.insert("cdpPort".to_string(), json!(account.cdp_port));
        }
    }
    sessions
}

pub(crate) fn api_log_path_in(dir: &Path) -> PathBuf {
    dir.join("media_api_server.log")
}

pub(crate) fn boot_log_path_in(dir: &Path) -> PathBuf {
    dir.join("media_boot.log")
}

pub(crate) fn worker_mode_path_in(dir: &Path) -> PathBuf {
    dir.join("silent_worker_mode.txt")
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|e| format!("创建目录失败（{}）：{e}", dir.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// 原子写入敏感文件并设置权限为 `0o600`。
pub(crate) fn write_atomic_private(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let tmp = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    fs::write(&tmp, content.as_bytes())
        .map_err(|e| format!("写入临时文件失败（{}）：{e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("原子替换文件失败（{}）：{e}", path.display())
    })
}

pub(crate) fn mask_secret(val: &str) -> String {
    let s = val.trim();
    if s.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 10 {
        return "****".to_string();
    }
    let head: String = chars[..6].iter().collect();
    let tail: String = chars[chars.len() - 5..].iter().collect();
    format!("{head}****{tail}")
}

/// 归一化配置值，确保端口与 URL 落在合法范围。
pub(crate) fn normalize_config(mut cfg: DoubaoMediaConfig) -> DoubaoMediaConfig {
    if cfg.gateway_port < 1024 {
        cfg.gateway_port = DEFAULT_GATEWAY_PORT;
    }
    if cfg.cdp_port < 1024 {
        cfg.cdp_port = 9226;
    }
    if cfg.cdp_port == cfg.gateway_port {
        cfg.cdp_port = if cfg.gateway_port == 9226 { 9227 } else { 9226 };
    }
    let trimmed_browser = cfg.browser_bin.trim();
    cfg.browser_bin = if trimmed_browser.eq_ignore_ascii_case("embedded") {
        String::new()
    } else {
        trimmed_browser.to_string()
    };
    cfg.node_bin = cfg.node_bin.trim().to_string();
    cfg.python_bin = cfg.python_bin.trim().to_string();
    cfg.ffmpeg_bin = cfg.ffmpeg_bin.trim().to_string();
    cfg.default_project_root = cfg.default_project_root.trim().to_string();
    let base = cfg.ark_base_url.trim().trim_end_matches('/');
    cfg.ark_base_url = if base.is_empty() {
        DoubaoMediaConfig::default().ark_base_url
    } else {
        base.to_string()
    };
    if cfg.ark_audio_model.trim().is_empty() {
        cfg.ark_audio_model = DoubaoMediaConfig::default().ark_audio_model;
    } else {
        cfg.ark_audio_model = cfg.ark_audio_model.trim().to_string();
    }
    if cfg.ark_image_model.trim().is_empty() {
        cfg.ark_image_model = DoubaoMediaConfig::default().ark_image_model;
    } else {
        cfg.ark_image_model = cfg.ark_image_model.trim().to_string();
    }
    cfg
}

pub(crate) fn load_config_from_dir(dir: &Path) -> DoubaoMediaConfig {
    let path = config_path_in(dir);
    let parsed = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<DoubaoMediaConfig>(&raw).ok())
        .unwrap_or_default();
    normalize_config(parsed)
}

pub(crate) fn load_config(app: &AppHandle) -> Result<DoubaoMediaConfig, String> {
    let _g = lock_store();
    let dir = data_dir(app)?;
    let path = config_path_in(&dir);
    if !path.is_file() {
        let mut init_cfg = DoubaoMediaConfig::default();
        if let Ok(port) = super::runtime::allocate_free_port() {
            init_cfg.gateway_port = port;
        }
        return save_config_to_dir(&dir, &init_cfg).or_else(|_| Ok(normalize_config(init_cfg)));
    }
    Ok(load_config_from_dir(&dir))
}

pub(crate) fn save_config_to_dir(dir: &Path, cfg: &DoubaoMediaConfig) -> Result<DoubaoMediaConfig, String> {
    let norm = normalize_config(cfg.clone());
    let text = serde_json::to_string_pretty(&norm)
        .map_err(|e| format!("序列化配置失败：{e}"))?;
    write_atomic_private(&config_path_in(dir), &text)?;
    sync_env_with_config(dir, &norm)?;
    Ok(norm)
}

pub(crate) fn update_config(app: &AppHandle, input: UpdateConfigInput) -> Result<DoubaoMediaConfig, String> {
    let _g = lock_store();
    let dir = data_dir(app)?;
    let mut cfg = load_config_from_dir(&dir);
    if let Some(p) = input.gateway_port {
        cfg.gateway_port = p;
    }
    if let Some(p) = input.cdp_port {
        let accounts_path = doubao_accounts_path_in(&dir);
        if accounts_path.is_file() {
            let mut pool = load_accounts_pool_file_in(&dir, &cfg);
            if let Some(dup) = pool.accounts.iter().find(|a| a.id != DEFAULT_ACCOUNT_ID && a.cdp_port == p) {
                return Err(format!("主账号 CDP 端口 {p} 与账号「{}」冲突", dup.label));
            }
            if let Some(def) = pool.accounts.iter_mut().find(|a| a.id == DEFAULT_ACCOUNT_ID) {
                def.cdp_port = p;
                save_accounts_pool_file_in(&dir, &pool)?;
            }
        }
        cfg.cdp_port = p;
    }
    if let Some(v) = input.stop_on_exit {
        cfg.stop_on_exit = v;
    }
    if let Some(v) = input.browser_bin {
        cfg.browser_bin = v;
    }
    if let Some(v) = input.node_bin {
        cfg.node_bin = v;
    }
    if let Some(v) = input.python_bin {
        cfg.python_bin = v;
    }
    if let Some(v) = input.ffmpeg_bin {
        cfg.ffmpeg_bin = v;
    }
    if let Some(v) = input.default_project_root {
        cfg.default_project_root = v;
    }
    if let Some(v) = input.ark_base_url {
        cfg.ark_base_url = v;
    }
    if let Some(v) = input.ark_audio_model {
        cfg.ark_audio_model = v;
    }
    if let Some(v) = input.ark_image_model {
        cfg.ark_image_model = v;
    }
    if let Some(v) = input.ark_image_enabled {
        cfg.ark_image_enabled = v;
    }
    if let Some(v) = input.alert_sound_enabled {
        cfg.alert_sound_enabled = v;
    }
    save_config_to_dir(&dir, &cfg)
}

pub(crate) fn set_enabled_flag(app: &AppHandle, enabled: bool) -> Result<DoubaoMediaConfig, String> {
    let _g = lock_store();
    let dir = data_dir(app)?;
    let mut cfg = load_config_from_dir(&dir);
    cfg.enabled = enabled;
    save_config_to_dir(&dir, &cfg)
}

/// 解析 `.env.local` 为有序键值对。
pub(crate) fn parse_env_file(path: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return map;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let mut val = v.trim().to_string();
        if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            val = val[1..val.len() - 1].to_string();
        }
        map.insert(key.to_string(), val);
    }
    map
}

fn format_env_value(val: &str) -> String {
    if val.contains(' ') || val.contains('#') || val.contains('"') || val.contains('\'') {
        let escaped = val.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        val.to_string()
    }
}

pub(crate) fn write_env_file(path: &Path, map: &BTreeMap<String, String>) -> Result<(), String> {
    let mut lines = vec!["# 随心百宝 · 豆包媒体网关本地环境配置（自动同步，含敏感凭据，权限 0600）".to_string()];
    for (k, v) in map {
        if !v.trim().is_empty() {
            lines.push(format!("{k}={}", format_env_value(v.trim())));
        }
    }
    lines.push(String::new());
    write_atomic_private(path, &lines.join("\n"))
}

/// 将 `DoubaoMediaConfig` 中的公共项同步写入 `.env.local`，保留用户配置的敏感凭据。
pub(crate) fn sync_env_with_config(dir: &Path, cfg: &DoubaoMediaConfig) -> Result<(), String> {
    let env_path = env_path_in(dir);
    let mut map = parse_env_file(&env_path);
    map.insert("MEDIA_API_PORT".to_string(), cfg.gateway_port.to_string());
    map.insert("DOUBAO_CDP_PORT".to_string(), cfg.cdp_port.to_string());
    map.insert("ARK_BASE_URL".to_string(), cfg.ark_base_url.clone());
    map.insert("ARK_AUDIO_MODEL".to_string(), cfg.ark_audio_model.clone());
    map.insert("ARK_IMAGE_MODEL".to_string(), cfg.ark_image_model.clone());
    if cfg.ark_image_enabled {
        map.insert("ARK_IMAGE_ENABLED".to_string(), "1".to_string());
    } else {
        map.remove("ARK_IMAGE_ENABLED");
    }
    let set_opt = |m: &mut BTreeMap<String, String>, k: &str, v: &str| {
        if v.trim().is_empty() {
            m.remove(k);
        } else {
            m.insert(k.to_string(), v.trim().to_string());
        }
    };
    set_opt(&mut map, "DOUBAO_BROWSER_BIN", &cfg.browser_bin);
    set_opt(&mut map, "DOUBAO_PYTHON_BIN", &cfg.python_bin);
    set_opt(&mut map, "FFMPEG_BIN", &cfg.ffmpeg_bin);
    set_opt(&mut map, "DEFAULT_PROJECT_ROOT", &cfg.default_project_root);
    write_env_file(&env_path, &map)
}

pub(crate) fn read_voice_credentials_summary(dir: &Path) -> VoiceCredentialsSummary {
    let map = parse_env_file(&env_path_in(dir));
    let api_key = map
        .get("DOUBAO_VOICE_API_KEY")
        .or_else(|| map.get("OPENSPEECH_API_KEY"))
        .cloned()
        .unwrap_or_default();
    let app_id = map.get("OPENSPEECH_APP_ID").cloned().unwrap_or_default();
    let access_key = map.get("OPENSPEECH_ACCESS_KEY").cloned().unwrap_or_default();
    let has_api_key = !api_key.trim().is_empty();
    let has_app_id = !app_id.trim().is_empty();
    let has_access_key = !access_key.trim().is_empty();
    VoiceCredentialsSummary {
        has_voice_api_key: has_api_key,
        masked_voice_api_key: mask_secret(&api_key),
        has_app_id,
        masked_app_id: mask_secret(&app_id),
        has_access_key,
        masked_access_key: mask_secret(&access_key),
        configured: has_api_key || (has_app_id && has_access_key),
    }
}

pub(crate) fn update_credentials(
    app: &AppHandle,
    input: UpdateCredentialsInput,
) -> Result<(), String> {
    let _g = lock_store();
    let dir = data_dir(app)?;
    let env_path = env_path_in(&dir);
    let mut map = parse_env_file(&env_path);

    if let Some(v) = input.voice_api_key {
        let t = v.trim().to_string();
        if t.is_empty() {
            map.remove("DOUBAO_VOICE_API_KEY");
            map.remove("OPENSPEECH_API_KEY");
        } else {
            map.insert("DOUBAO_VOICE_API_KEY".to_string(), t);
        }
    }
    if let Some(v) = input.openspeech_app_id {
        let t = v.trim().to_string();
        if t.is_empty() {
            map.remove("OPENSPEECH_APP_ID");
        } else {
            map.insert("OPENSPEECH_APP_ID".to_string(), t);
        }
    }
    if let Some(v) = input.openspeech_access_key {
        let t = v.trim().to_string();
        if t.is_empty() {
            map.remove("OPENSPEECH_ACCESS_KEY");
        } else {
            map.insert("OPENSPEECH_ACCESS_KEY".to_string(), t);
        }
    }
    write_env_file(&env_path, &map)?;

    let mut cfg = load_config_from_dir(&dir);
    let mut cfg_changed = false;
    if let Some(v) = input.ark_base_url {
        cfg.ark_base_url = v;
        cfg_changed = true;
    }
    if let Some(v) = input.ark_audio_model {
        cfg.ark_audio_model = v;
        cfg_changed = true;
    }
    if let Some(v) = input.ark_image_model {
        cfg.ark_image_model = v;
        cfg_changed = true;
    }
    if let Some(v) = input.ark_image_enabled {
        cfg.ark_image_enabled = v;
        cfg_changed = true;
    }
    if cfg_changed {
        save_config_to_dir(&dir, &cfg)?;
    }
    Ok(())
}

/// 从用户显式指定的旧版 `DoubaoMediaGateway` 根目录或 `.tmp` 目录安全导入 Ark Key 与环境凭据（只读源目录）。
pub(crate) fn import_legacy_from_dir(
    target_dir: &Path,
    source_input: &Path,
) -> Result<LegacyImportResult, String> {
    let source_dir = if source_input.join(".tmp").is_dir() {
        source_input.join(".tmp")
    } else if source_input.is_dir() {
        source_input.to_path_buf()
    } else {
        return Err(format!("所选目录不存在：{}", source_input.display()));
    };

    let mut candidate_keys: Vec<(String, String)> = Vec::new();
    let legacy_keys_file = source_dir.join("ark_keys.json");
    if legacy_keys_file.is_file() {
        if let Ok(raw) = fs::read_to_string(&legacy_keys_file) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some(arr) = val.get("keys").and_then(|x| x.as_array()) {
                    for item in arr {
                        let api_key = item
                            .get("apiKey")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !api_key.is_empty() {
                            let label = item
                                .get("label")
                                .and_then(|x| x.as_str())
                                .unwrap_or("导入密钥")
                                .trim()
                                .to_string();
                            candidate_keys.push((label, api_key));
                        }
                    }
                }
            }
        }
    }

    let mut imported_env_fields = Vec::new();
    let legacy_env_file = source_dir.join(".env.local");
    if legacy_env_file.is_file() {
        let src_env = parse_env_file(&legacy_env_file);
        if let Some(k) = src_env.get("ARK_API_KEY") {
            if !k.trim().is_empty() {
                candidate_keys.push(("主密钥 (导入)".to_string(), k.trim().to_string()));
            }
        }
        if let Some(multi) = src_env.get("ARK_API_KEYS") {
            for part in multi.split([',', ';', '\n', '\r']) {
                let t = part.trim();
                if !t.is_empty() {
                    candidate_keys.push(("备用密钥 (导入)".to_string(), t.to_string()));
                }
            }
        }

        let dst_env_path = env_path_in(target_dir);
        let mut dst_env = parse_env_file(&dst_env_path);
        let mut cfg = load_config_from_dir(target_dir);
        for key in [
            "DOUBAO_VOICE_API_KEY",
            "OPENSPEECH_API_KEY",
            "OPENSPEECH_APP_ID",
            "OPENSPEECH_ACCESS_KEY",
        ] {
            if let Some(val) = src_env.get(key) {
                if !val.trim().is_empty() {
                    dst_env.insert(key.to_string(), val.trim().to_string());
                    imported_env_fields.push(key.to_string());
                }
            }
        }
        if let Some(v) = src_env.get("ARK_BASE_URL") {
            if !v.trim().is_empty() {
                cfg.ark_base_url = v.trim().to_string();
                imported_env_fields.push("ARK_BASE_URL".to_string());
            }
        }
        if let Some(v) = src_env.get("ARK_AUDIO_MODEL") {
            if !v.trim().is_empty() {
                cfg.ark_audio_model = v.trim().to_string();
                imported_env_fields.push("ARK_AUDIO_MODEL".to_string());
            }
        }
        if let Some(v) = src_env.get("ARK_IMAGE_MODEL") {
            if !v.trim().is_empty() {
                cfg.ark_image_model = v.trim().to_string();
                imported_env_fields.push("ARK_IMAGE_MODEL".to_string());
            }
        }
        write_env_file(&dst_env_path, &dst_env)?;
        save_config_to_dir(target_dir, &cfg)?;
    }

    // 合并写入目标 ark_keys.json（按 apiKey 去重）
    let dst_keys_path = ark_keys_path_in(target_dir);
    let mut pool: Value = fs::read_to_string(&dst_keys_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "version": 1, "strategy": "random", "rrCursor": 0, "keys": [] }));
    let keys_arr = pool
        .get_mut("keys")
        .and_then(|v| v.as_array_mut())
        .ok_or_else(|| "ark_keys.json 格式异常".to_string())?;

    let mut existing: std::collections::HashSet<String> = keys_arr
        .iter()
        .filter_map(|item| item.get("apiKey").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();

    let mut imported_keys = 0usize;
    let mut skipped_keys = 0usize;
    let now = chrono::Utc::now().to_rfc3339();
    for (label, api_key) in candidate_keys {
        if existing.contains(&api_key) {
            skipped_keys += 1;
            continue;
        }
        existing.insert(api_key.clone());
        let id = format!("ark_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        keys_arr.push(json!({
            "id": id,
            "label": if label.is_empty() { format!("导入密钥 #{}", keys_arr.len() + 1) } else { label },
            "apiKey": api_key,
            "enabled": true,
            "status": "healthy",
            "cooldownUntil": 0,
            "successCount": 0,
            "failCount": 0,
            "consecutiveFails": 0,
            "lastUsedAt": "",
            "lastError": "",
            "lastHttpStatus": 0,
            "createdAt": now,
        }));
        imported_keys += 1;
    }

    if imported_keys > 0 {
        let text = serde_json::to_string_pretty(&pool)
            .map_err(|e| format!("序列化密钥池失败：{e}"))?;
        write_atomic_private(&dst_keys_path, &text)?;
    }

    if imported_keys == 0 && skipped_keys == 0 && imported_env_fields.is_empty() {
        return Err(format!(
            "在 {} 中未发现 ark_keys.json 或 .env.local 可导入项",
            source_dir.display()
        ));
    }

    Ok(LegacyImportResult {
        imported_keys,
        skipped_keys,
        imported_env_fields,
        source_dir: source_dir.display().to_string(),
    })
}

const BOOT_LOG_MAX_BYTES: u64 = 512 * 1024;
const BOOT_LOG_MAX_LINES: usize = 2000;
const BOOT_LOG_KEEP_LINES: usize = 1000;

static BOOT_LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// 追加一条本地时间格式的启动引导日志；当文件超过 512KB 或 2000 行时自动截断保留末尾 1000 行。
pub(crate) fn append_boot_log_in(dir: &Path, message: &str) {
    let _g = BOOT_LOG_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = ensure_private_dir(dir);
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let line = format!("[{ts}] {message}\n");
    let path = boot_log_path_in(dir);
    use std::io::Write;
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
    if let Ok(raw) = fs::read_to_string(&path) {
        let lines: Vec<&str> = raw.lines().collect();
        if raw.len() as u64 > BOOT_LOG_MAX_BYTES || lines.len() > BOOT_LOG_MAX_LINES {
            let start = lines.len().saturating_sub(BOOT_LOG_KEEP_LINES);
            let mut kept = lines[start..].join("\n");
            kept.push('\n');
            let _ = write_atomic_private(&path, &kept);
        }
    }
}

/// 从请求日志 JSON 的 `file` 字段提取简洁输出路径（优先「上级目录/文件名」，否则仅文件名）。
fn short_log_file_tag(val: &Value) -> String {
    let raw = val
        .get("file")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if raw.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = raw.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let short = match parts.as_slice() {
        [] => return String::new(),
        [only] => (*only).to_string(),
        [.., parent, name] => format!("{parent}/{name}"),
    };
    format!(" · {short}")
}

pub(crate) fn write_worker_mode_in(dir: &Path, mode: &str) {
    let _ = write_atomic_private(&worker_mode_path_in(dir), mode);
}

pub(crate) fn read_request_logs(dir: &Path, limit: usize) -> Vec<LogEntry> {
    let Ok(raw) = fs::read_to_string(api_log_path_in(dir)) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for trimmed in raw
        .lines()
        .rev()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(limit)
    {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            let ts = val
                .get("ts")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let event = val
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("info");
            let level = match event {
                "error" | "unhandledRejection" | "uncaughtException" | "server_error" => "error",
                "warn" | "client_error" | "video_upgrade_required" => "warn",
                "image_ok" | "video_ok" | "continue_ok" | "audio_ok" | "speech_ok" | "media_api_ready" => "success",
                "video_awaiting_confirm" | "reply_no_video" | "reply_no_image" => "info",
                _ => "info",
            };
            let message = match event {
                "media_api_ready" => format!(
                    "本地网关已就绪（{}）",
                    val.get("url").and_then(|v| v.as_str()).unwrap_or("")
                ),
                "image_ok" => {
                    let acc_tag = val
                        .get("accountLabel")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" · [{s}]"))
                        .unwrap_or_default();
                    let file_tag = short_log_file_tag(&val);
                    format!(
                        "生图成功{acc_tag} · {} · {:.1}s{}{file_tag}",
                        val.get("model").and_then(|v| v.as_str()).unwrap_or("seedream-5-5"),
                        val.get("seconds").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        if val.get("hasAlpha").and_then(|v| v.as_bool()).unwrap_or(false) {
                            " · 透明通道"
                        } else {
                            ""
                        }
                    )
                }
                "video_ok" => {
                    let acc_tag = val
                        .get("accountLabel")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" · [{s}]"))
                        .unwrap_or_default();
                    let w = val.get("width").and_then(Value::as_u64).unwrap_or(0);
                    let h = val.get("height").and_then(Value::as_u64).unwrap_or(0);
                    let res_tag = if w > 0 && h > 0 { format!(" · {w}×{h}") } else { String::new() };
                    let dur_tag = val
                        .get("durationSec")
                        .and_then(Value::as_f64)
                        .filter(|d| *d > 0.0)
                        .map(|d| format!(" · {d:.1}s视频"))
                        .unwrap_or_default();
                    let fetched_tag = if val.get("fetchedExisting").and_then(|v| v.as_bool()).unwrap_or(false) {
                        " · 零扣费回捞"
                    } else {
                        ""
                    };
                    let file_tag = short_log_file_tag(&val);
                    format!(
                        "{}{acc_tag} · {}{res_tag}{dur_tag} · 耗时 {:.1}s{}{fetched_tag}{file_tag}",
                        if fetched_tag.is_empty() { "视频生成成功" } else { "视频回捞成功" },
                        val.get("modelLabel")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .or_else(|| val.get("model").and_then(|v| v.as_str()))
                            .unwrap_or("seedance-2.0-mini"),
                        val.get("seconds").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        if val.get("unwatermarked").and_then(|v| v.as_bool()).unwrap_or(false) {
                            " · 无水印"
                        } else {
                            ""
                        }
                    )
                }
                "video_awaiting_confirm" => {
                    let acc_tag = val
                        .get("accountLabel")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" · [{s}]"))
                        .unwrap_or_default();
                    format!(
                        "视频参数待确认{acc_tag} · {} · #{} · {:.1}s",
                        val.get("modelLabel")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .or_else(|| val.get("model").and_then(|v| v.as_str()))
                            .unwrap_or("seedance-2.0-mini"),
                        val.get("conversationId").and_then(|v| v.as_str()).unwrap_or("-"),
                        val.get("seconds").and_then(|v| v.as_f64()).unwrap_or(0.0)
                    )
                }
                "video_upgrade_required" => {
                    let failover = val.get("failoverCount").and_then(Value::as_u64).unwrap_or(0);
                    let fo_tag = if failover > 0 { format!("（已检查 {failover} 个账号，未触发冷却）") } else { String::new() };
                    let err = val.get("error").and_then(|v| v.as_str()).unwrap_or("目标模型需要开通豆包会员升级");
                    format!("付费视频模型拦截{fo_tag} · {err}")
                }
                "reply_no_video" => {
                    let code = val.get("errorCode").and_then(|v| v.as_str()).unwrap_or("NO_VIDEO");
                    let err = val.get("error").and_then(|v| v.as_str()).unwrap_or("豆包未返回视频");
                    format!("视频未产出 [{code}] · {err}")
                }
                "reply_no_image" => {
                    let code = val.get("errorCode").and_then(|v| v.as_str()).unwrap_or("TEXT_ONLY");
                    let err = val.get("error").and_then(|v| v.as_str()).unwrap_or("豆包仅返回文本回复");
                    format!("未产出图片 [{code}] · {err}")
                }
                "client_error" => {
                    let code = val.get("errorCode").and_then(|v| v.as_str()).unwrap_or("INVALID_ARGUMENT");
                    let err = val.get("error").and_then(|v| v.as_str()).unwrap_or("请求参数无效");
                    format!("参数校验拦截 [{code}] · {err}")
                }
                "continue_ok" => {
                    let acc_tag = val
                        .get("accountLabel")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" · [{s}]"))
                        .unwrap_or_default();
                    let file_tag = short_log_file_tag(&val);
                    format!(
                        "会话续接完成{acc_tag} · #{} · {:.1}s{file_tag}",
                        val.get("conversationId").and_then(|v| v.as_str()).unwrap_or("-"),
                        val.get("seconds").and_then(|v| v.as_f64()).unwrap_or(0.0)
                    )
                }
                "audio_ok" => format!(
                    "音频生成成功 · {} · {:.1}s{}",
                    val.get("provider").and_then(|v| v.as_str()).unwrap_or(""),
                    val.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    short_log_file_tag(&val)
                ),
                "speech_ok" => format!(
                    "语音合成成功 · {} ({}) · {:.1}s{}",
                    val.get("voice").and_then(|v| v.as_str()).unwrap_or(""),
                    val.get("provider").and_then(|v| v.as_str()).unwrap_or(""),
                    val.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    short_log_file_tag(&val)
                ),
                _ => val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .map(|s| format!("[{event}] {s}"))
                    .unwrap_or_else(|| trimmed.to_string()),
            };
            rows.push(LogEntry {
                ts,
                level: level.to_string(),
                source: "gateway".to_string(),
                message,
                detail: Some(val),
            });
        } else {
            rows.push(LogEntry {
                ts: String::new(),
                level: "info".to_string(),
                source: "gateway".to_string(),
                message: trimmed.to_string(),
                detail: None,
            });
        }
    }
    rows
}

pub(crate) fn read_boot_logs(dir: &Path, limit: usize) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(boot_log_path_in(dir)) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = raw
        .lines()
        .map(|s| s.trim_end().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if lines.len() > limit {
        lines.drain(0..lines.len() - limit);
    }
    lines.reverse();
    lines
}
