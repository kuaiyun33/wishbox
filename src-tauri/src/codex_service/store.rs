//! Codex 服务配置 JSON 持久化与 SQLite 请求日志/统计引擎。

use super::models::*;
use super::routing::RecentHealthEvent;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Datelike, Local, TimeZone, Utc};
use rand::RngCore;
use rand::rngs::OsRng;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager};

const CONFIG_FILE_NAME: &str = "codex_service.json";
const LOGS_DB_FILE_NAME: &str = "codex_service_logs.sqlite";
const MAX_PAYLOAD_BYTES: usize = 64 * 1024;

static CONFIG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static DB_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn config_lock() -> &'static Mutex<()> {
    CONFIG_LOCK.get_or_init(|| Mutex::new(()))
}

fn db_lock() -> &'static Mutex<()> {
    DB_LOCK.get_or_init(|| Mutex::new(()))
}

pub(crate) fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// 生成安全随机的本地客户端 API Key（`sk-wb-` 前缀便于识别）。
pub(crate) fn generate_api_key() -> String {
    let mut bytes = [0u8; 27];
    OsRng.fill_bytes(&mut bytes);
    format!("sk-wb-{}", URL_SAFE_NO_PAD.encode(bytes))
}

pub(crate) fn service_data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{e}"))?;
    let dir = base.join("codex-service");
    fs::create_dir_all(&dir).map_err(|e| format!("创建 Codex 服务数据目录失败：{e}"))?;
    Ok(dir)
}

fn default_collection() -> CodexServiceCollection {
    let now = now_ms();
    let key = generate_api_key();
    let primary = ServiceApiKey {
        id: "primary".to_string(),
        label: "默认密钥".to_string(),
        key: key.clone(),
        inherit_account_pool: true,
        account_pool_id: None,
        account_ids: Vec::new(),
        priority_account_ids: Vec::new(),
        model_prefix: None,
        allowed_models: Vec::new(),
        excluded_models: Vec::new(),
        max_reasoning_effort: None,
        token_limit: None,
        token_used: 0,
        enabled: true,
        created_at: now,
        updated_at: now,
        last_used_at: None,
    };
    CodexServiceCollection {
        enabled: false,
        port: DEFAULT_SERVICE_PORT,
        api_key: key,
        api_keys: vec![primary],
        account_pools: Vec::new(),
        access_scope: AccessScope::Localhost,
        client_base_url_host: ClientBaseUrlHost::Loopback,
        upstream_proxy_url: None,
        routing_strategy: RoutingStrategy::Auto,
        custom_routing_rules: Vec::new(),
        account_model_rules: Vec::new(),
        account_quota_floors: HashMap::new(),
        account_speeds: HashMap::new(),
        default_speed_tier: AccountSpeedTier::Standard,
        account_concurrency_limits: HashMap::new(),
        model_aliases: Vec::new(),
        excluded_models: Vec::new(),
        model_pricing_version: MODEL_PRICING_VERSION,
        model_pricings: Vec::new(),
        debug_logs: false,
        request_payload_logging: false,
        immediate_sse_response: false,
        max_concurrent_image_requests: 1,
        max_account_concurrency: 0,
        account_concurrency_wait_ms: 0,
        session_affinity: true,
        session_affinity_ttl_ms: 3_600_000,
        session_identity_mapping: true,
        max_retry_credentials: 0,
        max_retry_interval_ms: 500,
        timeouts: ServiceTimeouts::default(),
        active_timeout_preset_id: "long_wait".to_string(),
        disable_cooling: false,
        transient_cooldown_ms: DEFAULT_TRANSIENT_COOLDOWN_MS,
        restrict_free_accounts: false,
        account_ids: Vec::new(),
        paused_account_ids: Vec::new(),
        desktop_capsule_enabled: true,
        restart_codex_on_takeover: true,
        log_retention_days: 30,
        created_at: now,
        updated_at: now,
    }
}

/// 规范化配置，保证主 Key 与成员列表无重复且结构完整。
pub(crate) fn normalize_collection(collection: &mut CodexServiceCollection) {
    let now = now_ms();
    if collection.created_at <= 0 {
        collection.created_at = now;
    }
    if collection.updated_at <= 0 {
        collection.updated_at = now;
    }
    if collection.port == 0 {
        collection.port = DEFAULT_SERVICE_PORT;
    }
    collection.max_retry_credentials = collection.max_retry_credentials.min(64);
    collection.max_retry_interval_ms = collection.max_retry_interval_ms.min(30_000);
    collection.max_concurrent_image_requests = collection.max_concurrent_image_requests.clamp(1, 16);
    collection.max_account_concurrency = collection.max_account_concurrency.min(64);
    collection.account_concurrency_wait_ms = collection.account_concurrency_wait_ms.min(1_800_000);
    collection.session_affinity_ttl_ms = collection.session_affinity_ttl_ms.clamp(60_000, 86_400_000);
    collection.transient_cooldown_ms = collection.transient_cooldown_ms.min(MAX_TRANSIENT_COOLDOWN_MS);
    collection.log_retention_days = collection.log_retention_days.clamp(1, 365);

    if collection.api_keys.is_empty() {
        let key = if collection.api_key.trim().is_empty() {
            generate_api_key()
        } else {
            collection.api_key.trim().to_string()
        };
        collection.api_key = key.clone();
        collection.api_keys.push(ServiceApiKey {
            id: "primary".to_string(),
            label: "默认密钥".to_string(),
            key,
            inherit_account_pool: true,
            account_pool_id: None,
            account_ids: Vec::new(),
            priority_account_ids: Vec::new(),
            model_prefix: None,
            allowed_models: Vec::new(),
            excluded_models: Vec::new(),
            max_reasoning_effort: None,
            token_limit: None,
            token_used: 0,
            enabled: true,
            created_at: now,
            updated_at: now,
            last_used_at: None,
        });
    } else {
        if collection.api_keys[0].key.trim().is_empty() {
            collection.api_keys[0].key = generate_api_key();
        }
        collection.api_key = collection.api_keys[0].key.clone();
    }

    // 去重 account_ids 和 paused_account_ids
    let mut seen = HashSet::new();
    collection
        .account_ids
        .retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));
    let member_set: HashSet<String> = collection.account_ids.iter().cloned().collect();
    let mut seen_paused = HashSet::new();
    collection
        .paused_account_ids
        .retain(|id| member_set.contains(id) && seen_paused.insert(id.clone()));

    // 同步绑定命名账号池的 API Key 成员列表
    let pools_map: HashMap<String, Vec<String>> = collection
        .account_pools
        .iter()
        .map(|pool| (pool.id.clone(), pool.account_ids.clone()))
        .collect();
    for api_key in &mut collection.api_keys {
        if let Some(pool_id) = api_key.account_pool_id.clone() {
            if let Some(pool_accounts) = pools_map.get(&pool_id) {
                api_key.inherit_account_pool = false;
                api_key.account_ids = pool_accounts.clone();
            } else {
                api_key.account_pool_id = None;
            }
        }
    }
}

pub(crate) fn load_collection_in_dir(dir: &Path) -> Result<CodexServiceCollection, String> {
    let _guard = config_lock().lock().map_err(|e| e.to_string())?;
    let path = dir.join(CONFIG_FILE_NAME);
    if !path.exists() {
        let mut default = default_collection();
        normalize_collection(&mut default);
        write_collection_atomic(&path, &default)?;
        return Ok(default);
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("读取 Codex 服务配置失败：{e}"))?;
    let mut parsed: CodexServiceCollection = serde_json::from_str(&raw).unwrap_or_else(|_| default_collection());
    normalize_collection(&mut parsed);
    Ok(parsed)
}

pub(crate) fn load_collection(app: &AppHandle) -> Result<CodexServiceCollection, String> {
    let dir = service_data_dir(app)?;
    load_collection_in_dir(&dir)
}

pub(crate) fn mutate_collection<T>(
    app: &AppHandle,
    updater: impl FnOnce(&mut CodexServiceCollection) -> Result<T, String>,
) -> Result<(CodexServiceCollection, T), String> {
    let dir = service_data_dir(app)?;
    mutate_collection_in_dir(&dir, updater)
}

pub(crate) fn mutate_collection_in_dir<T>(
    dir: &Path,
    updater: impl FnOnce(&mut CodexServiceCollection) -> Result<T, String>,
) -> Result<(CodexServiceCollection, T), String> {
    let _guard = config_lock().lock().map_err(|e| e.to_string())?;
    let path = dir.join(CONFIG_FILE_NAME);
    let mut collection = if path.exists() {
        let raw = fs::read_to_string(&path).map_err(|e| format!("读取 Codex 服务配置失败：{e}"))?;
        serde_json::from_str(&raw).unwrap_or_else(|_| default_collection())
    } else {
        default_collection()
    };
    normalize_collection(&mut collection);
    let output = updater(&mut collection)?;
    collection.updated_at = now_ms();
    normalize_collection(&mut collection);
    write_collection_atomic(&path, &collection)?;
    Ok((collection, output))
}

fn write_collection_atomic(path: &Path, collection: &CodexServiceCollection) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
    }
    let bytes = serde_json::to_vec_pretty(collection).map_err(|e| format!("序列化配置失败：{e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &bytes).map_err(|e| format!("写入临时配置文件失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|e| format!("替换配置文件失败：{e}"))?;
    Ok(())
}

/// 根据全系统统一模型价格表计算估算美元成本（OpenAI / Codex 口径：input_tokens 已含 cached_tokens）。
pub(crate) fn estimate_cost_usd(
    model_id: &str,
    input_tokens: u64,
    cached_tokens: u64,
    output_tokens: u64,
) -> f64 {
    crate::model_pricing::estimate_codex_cost_usd(
        model_id,
        input_tokens,
        cached_tokens,
        output_tokens,
    )
}

// ───────────────────────────── SQLite 日志与统计 ─────────────────────────────

fn open_logs_db(dir: &Path) -> Result<Connection, String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建日志目录失败：{e}"))?;
    let path = dir.join(LOGS_DB_FILE_NAME);
    let conn = Connection::open(&path).map_err(|e| format!("打开请求日志数据库失败：{e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS request_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            timestamp INTEGER NOT NULL,
            request_id TEXT NOT NULL,
            account_id TEXT NOT NULL DEFAULT '',
            account_alias TEXT NOT NULL DEFAULT '',
            account_email TEXT NOT NULL DEFAULT '',
            api_key_id TEXT NOT NULL DEFAULT '',
            api_key_label TEXT NOT NULL DEFAULT '',
            client_protocol TEXT NOT NULL DEFAULT 'responses',
            upstream_protocol TEXT NOT NULL DEFAULT 'responses',
            model_id TEXT NOT NULL DEFAULT '',
            requested_model TEXT NOT NULL DEFAULT '',
            upstream_model TEXT NOT NULL DEFAULT '',
            request_kind TEXT NOT NULL DEFAULT 'text',
            reasoning_effort TEXT,
            success INTEGER NOT NULL DEFAULT 0,
            http_status INTEGER,
            error_category TEXT NOT NULL DEFAULT '',
            error_message TEXT NOT NULL DEFAULT '',
            latency_ms INTEGER NOT NULL DEFAULT 0,
            first_response_ms INTEGER,
            output_generation_ms INTEGER,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            total_tokens INTEGER NOT NULL DEFAULT 0,
            cached_tokens INTEGER NOT NULL DEFAULT 0,
            reasoning_tokens INTEGER NOT NULL DEFAULT 0,
            estimated_cost_usd REAL NOT NULL DEFAULT 0.0,
            session_id TEXT,
            thread_id TEXT,
            peer_ip TEXT NOT NULL DEFAULT '127.0.0.1',
            fallback_note TEXT,
            client_request_id TEXT,
            request_payload TEXT,
            response_payload TEXT,
            attempts_json TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_req_ts ON request_logs(timestamp DESC);
        CREATE INDEX IF NOT EXISTS idx_req_account_ts ON request_logs(account_id, timestamp DESC);
        CREATE INDEX IF NOT EXISTS idx_req_key_ts ON request_logs(api_key_id, timestamp DESC);
        CREATE INDEX IF NOT EXISTS idx_req_thread_ts ON request_logs(thread_id, timestamp DESC);
        CREATE INDEX IF NOT EXISTS idx_req_request_id ON request_logs(request_id);
        CREATE TABLE IF NOT EXISTS session_affinity (
            session_key TEXT PRIMARY KEY,
            account_id TEXT NOT NULL,
            expires_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_session_affinity_exp ON session_affinity(expires_at_ms);
        "#,
    )
    .map_err(|e| format!("初始化请求日志表失败：{e}"))?;
    ensure_request_logs_column(&conn, "client_request_id", "TEXT")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_req_client_request_id ON request_logs(client_request_id)",
        [],
    )
    .map_err(|e| format!("创建 client_request_id 索引失败：{e}"))?;
    Ok(conn)
}

/// 向后兼容迁移 `request_logs` 表字段：若旧库缺少目标列则安全执行 `ALTER TABLE ADD COLUMN`。
fn ensure_request_logs_column(
    conn: &Connection,
    column_name: &str,
    column_def: &str,
) -> Result<(), String> {
    let exists = {
        let mut stmt = conn
            .prepare("PRAGMA table_info(request_logs)")
            .map_err(|e| format!("检查请求日志表结构失败：{e}"))?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("读取请求日志表字段失败：{e}"))?
            .filter_map(Result::ok)
            .collect();
        cols.iter().any(|name| name.eq_ignore_ascii_case(column_name))
    };
    if !exists {
        conn.execute(
            &format!("ALTER TABLE request_logs ADD COLUMN {column_name} {column_def}"),
            [],
        )
        .map_err(|e| format!("迁移请求日志表字段 {column_name} 失败：{e}"))?;
    }
    Ok(())
}

/// 持久化会话亲和绑定，确保应用重启后活跃会话仍路由到原账号以保留上游 KV 缓存。
pub(crate) fn save_session_affinity(
    app: &AppHandle,
    session_key: &str,
    account_id: &str,
    expires_at_ms: i64,
) {
    if let Ok(dir) = service_data_dir(app) {
        save_session_affinity_in_dir(&dir, session_key, account_id, expires_at_ms);
    }
}

pub(crate) fn save_session_affinity_in_dir(
    dir: &Path,
    session_key: &str,
    account_id: &str,
    expires_at_ms: i64,
) {
    let key = session_key.trim();
    if key.is_empty() || account_id.trim().is_empty() {
        return;
    }
    let Ok(_guard) = db_lock().lock() else {
        return;
    };
    let Ok(conn) = open_logs_db(dir) else {
        return;
    };
    let now = now_ms();
    let _ = conn.execute(
        "INSERT INTO session_affinity (session_key, account_id, expires_at_ms)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(session_key) DO UPDATE SET account_id = excluded.account_id, expires_at_ms = excluded.expires_at_ms",
        params![key, account_id, expires_at_ms],
    );
    let _ = conn.execute(
        "DELETE FROM session_affinity WHERE expires_at_ms <= ?1",
        params![now],
    );
}

/// 从 SQLite 读取未过期的会话亲和绑定（内存缓存未命中时回源）。
pub(crate) fn load_session_affinity(app: &AppHandle, session_key: &str) -> Option<(String, i64)> {
    let dir = service_data_dir(app).ok()?;
    load_session_affinity_in_dir(&dir, session_key, now_ms())
}

pub(crate) fn load_session_affinity_in_dir(
    dir: &Path,
    session_key: &str,
    now: i64,
) -> Option<(String, i64)> {
    let key = session_key.trim();
    if key.is_empty() {
        return None;
    }
    let _guard = db_lock().lock().ok()?;
    let conn = open_logs_db(dir).ok()?;
    let row = conn
        .query_row(
            "SELECT account_id, expires_at_ms FROM session_affinity WHERE session_key = ?1",
            params![key],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .ok()
        .flatten()?;
    if row.1 > now {
        Some(row)
    } else {
        let _ = conn.execute(
            "DELETE FROM session_affinity WHERE session_key = ?1",
            params![key],
        );
        None
    }
}

/// 仅当 SQLite 中该会话仍绑定到 `expected_account_id` 时删除持久化亲和记录，避免异常账号持续粘连。
pub(crate) fn delete_session_affinity_if_owner(
    app: &AppHandle,
    session_key: &str,
    expected_account_id: &str,
) {
    if let Ok(dir) = service_data_dir(app) {
        delete_session_affinity_if_owner_in_dir(&dir, session_key, expected_account_id);
    }
}

pub(crate) fn delete_session_affinity_if_owner_in_dir(
    dir: &Path,
    session_key: &str,
    expected_account_id: &str,
) {
    let key = session_key.trim();
    if key.is_empty() || expected_account_id.trim().is_empty() {
        return;
    }
    let Ok(_guard) = db_lock().lock() else {
        return;
    };
    let Ok(conn) = open_logs_db(dir) else {
        return;
    };
    let _ = conn.execute(
        "DELETE FROM session_affinity WHERE session_key = ?1 AND account_id = ?2",
        params![key, expected_account_id],
    );
}

fn text_indicates_overload(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("overloaded")
        || lower.contains("at capacity")
        || lower.contains("capacity_exceeded")
        || lower.contains("high demand")
        || lower.contains("service_unavailable")
}

/// 从近期请求日志中按时间顺序提取账号成功与过载事件，供网关启动时预热内存过载降权梯队。
pub(crate) fn load_recent_health_events(
    app: &AppHandle,
    window_ms: i64,
) -> Vec<(String, RecentHealthEvent)> {
    let Ok(dir) = service_data_dir(app) else {
        return Vec::new();
    };
    load_recent_health_events_in_dir(&dir, window_ms, now_ms())
}

pub(crate) fn load_recent_health_events_in_dir(
    dir: &Path,
    window_ms: i64,
    now: i64,
) -> Vec<(String, RecentHealthEvent)> {
    let cutoff = now.saturating_sub(window_ms.max(60_000));
    let Ok(_guard) = db_lock().lock() else {
        return Vec::new();
    };
    let Ok(conn) = open_logs_db(dir) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT timestamp, success, error_category, error_message, account_id, attempts_json
         FROM (
             SELECT id, timestamp, success, error_category, error_message, account_id, attempts_json
             FROM request_logs
             WHERE timestamp >= ?1
             ORDER BY id DESC
             LIMIT 600
         )
         ORDER BY id ASC",
    ) else {
        return Vec::new();
    };
    let rows = match stmt.query_map(params![cutoff], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)? != 0,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    }) {
        Ok(iter) => iter.filter_map(Result::ok).collect::<Vec<_>>(),
        Err(_) => return Vec::new(),
    };

    let mut events = Vec::new();
    for (ts, row_success, row_cat, row_err, row_account_id, attempts_json) in rows {
        let row_is_overload = row_cat == "upstream_overloaded" || text_indicates_overload(&row_err);
        let parsed_attempts = attempts_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Vec<serde_json::Value>>(raw).ok())
            .filter(|list| !list.is_empty());

        if let Some(attempts) = parsed_attempts {
            let last_idx = attempts.len().saturating_sub(1);
            for (idx, attempt) in attempts.iter().enumerate() {
                let Some(acc_id) = attempt
                    .get("accountId")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let att_err = attempt
                    .get("error")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let att_status = attempt.get("status").and_then(serde_json::Value::as_u64);
                let att_success = attempt
                    .get("success")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let is_last_passthrough_overload = idx == last_idx
                    && !row_success
                    && row_is_overload
                    && attempt
                        .get("peek")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|p| p.starts_with("passthrough") || p.starts_with("skip:"));
                if text_indicates_overload(att_err)
                    || matches!(att_status, Some(503 | 529))
                    || is_last_passthrough_overload
                {
                    let retry_after_ms = attempt
                        .get("cooldownMs")
                        .and_then(serde_json::Value::as_i64)
                        .filter(|v| *v > 0);
                    events.push((
                        acc_id.to_string(),
                        RecentHealthEvent::Overload {
                            timestamp: ts,
                            retry_after_ms,
                        },
                    ));
                } else if att_success && (idx < last_idx || row_success) {
                    events.push((acc_id.to_string(), RecentHealthEvent::Success(ts)));
                }
            }
        } else if !row_account_id.trim().is_empty() {
            if row_success {
                events.push((row_account_id, RecentHealthEvent::Success(ts)));
            } else if row_is_overload {
                events.push((
                    row_account_id,
                    RecentHealthEvent::Overload {
                        timestamp: ts,
                        retry_after_ms: None,
                    },
                ));
            }
        }
    }
    events
}

#[derive(Debug, Clone)]
pub(crate) struct NewRequestLogRecord {
    pub(crate) timestamp: i64,
    pub(crate) request_id: String,
    pub(crate) account_id: String,
    pub(crate) account_alias: String,
    pub(crate) account_email: String,
    pub(crate) api_key_id: String,
    pub(crate) api_key_label: String,
    pub(crate) client_protocol: String,
    pub(crate) upstream_protocol: String,
    pub(crate) model_id: String,
    pub(crate) requested_model: String,
    pub(crate) upstream_model: String,
    pub(crate) request_kind: RequestKind,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) success: bool,
    pub(crate) http_status: Option<u16>,
    pub(crate) error_category: String,
    pub(crate) error_message: String,
    pub(crate) latency_ms: u64,
    pub(crate) first_response_ms: Option<u64>,
    pub(crate) output_generation_ms: Option<u64>,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) total_tokens: u64,
    pub(crate) cached_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) estimated_cost_usd: f64,
    pub(crate) session_id: Option<String>,
    pub(crate) thread_id: Option<String>,
    pub(crate) peer_ip: String,
    pub(crate) fallback_note: Option<String>,
    pub(crate) client_request_id: Option<String>,
    pub(crate) request_payload: Option<String>,
    pub(crate) response_payload: Option<String>,
    pub(crate) attempts_json: Option<String>,
}

fn truncate_payload(value: Option<String>) -> Option<String> {
    value.map(|text| {
        if text.len() <= MAX_PAYLOAD_BYTES {
            text
        } else {
            let mut end = MAX_PAYLOAD_BYTES;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}...[已截断，原长 {} 字节]", &text[..end], text.len())
        }
    })
}

pub(crate) fn insert_request_log(
    app: &AppHandle,
    record: NewRequestLogRecord,
    retention_days: u32,
) -> Result<(), String> {
    let dir = service_data_dir(app)?;
    insert_request_log_in_dir(&dir, record, retention_days)
}

pub(crate) fn insert_request_log_in_dir(
    dir: &Path,
    record: NewRequestLogRecord,
    retention_days: u32,
) -> Result<(), String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(dir)?;
    let req_payload = truncate_payload(record.request_payload);
    let resp_payload = truncate_payload(record.response_payload);
    conn.execute(
        r#"
        INSERT INTO request_logs (
            timestamp, request_id, account_id, account_alias, account_email,
            api_key_id, api_key_label, client_protocol, upstream_protocol,
            model_id, requested_model, upstream_model, request_kind, reasoning_effort,
            success, http_status, error_category, error_message,
            latency_ms, first_response_ms, output_generation_ms,
            input_tokens, output_tokens, total_tokens, cached_tokens, reasoning_tokens,
            estimated_cost_usd, session_id, thread_id, peer_ip, fallback_note,
            client_request_id, request_payload, response_payload, attempts_json
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5,
            ?6, ?7, ?8, ?9,
            ?10, ?11, ?12, ?13, ?14,
            ?15, ?16, ?17, ?18,
            ?19, ?20, ?21,
            ?22, ?23, ?24, ?25, ?26,
            ?27, ?28, ?29, ?30, ?31,
            ?32, ?33, ?34, ?35
        )
        "#,
        params![
            record.timestamp,
            record.request_id,
            record.account_id,
            record.account_alias,
            record.account_email,
            record.api_key_id,
            record.api_key_label,
            record.client_protocol,
            record.upstream_protocol,
            record.model_id,
            record.requested_model,
            record.upstream_model,
            record.request_kind.as_str(),
            record.reasoning_effort,
            if record.success { 1i64 } else { 0i64 },
            record.http_status.map(i64::from),
            record.error_category,
            record.error_message,
            record.latency_ms as i64,
            record.first_response_ms.map(|v| v as i64),
            record.output_generation_ms.map(|v| v as i64),
            record.input_tokens as i64,
            record.output_tokens as i64,
            record.total_tokens as i64,
            record.cached_tokens as i64,
            record.reasoning_tokens as i64,
            record.estimated_cost_usd,
            record.session_id,
            record.thread_id,
            record.peer_ip,
            record.fallback_note,
            record.client_request_id,
            req_payload,
            resp_payload,
            record.attempts_json,
        ],
    )
    .map_err(|e| format!("写入请求日志失败：{e}"))?;

    if retention_days > 0 {
        let cutoff = now_ms() - (retention_days as i64) * 86_400_000;
        let _ = conn.execute("DELETE FROM request_logs WHERE timestamp < ?1", params![cutoff]);
    }
    Ok(())
}

fn row_to_request_log(row: &rusqlite::Row<'_>) -> rusqlite::Result<ServiceRequestLog> {
    let request_kind_raw: String = row.get(13)?;
    Ok(ServiceRequestLog {
        id: row.get(0)?,
        timestamp: row.get(1)?,
        request_id: row.get(2)?,
        account_id: row.get(3)?,
        account_alias: row.get(4)?,
        account_email: row.get(5)?,
        api_key_id: row.get(6)?,
        api_key_label: row.get(7)?,
        client_protocol: row.get(8)?,
        upstream_protocol: row.get(9)?,
        model_id: row.get(10)?,
        requested_model: row.get(11)?,
        upstream_model: row.get(12)?,
        request_kind: RequestKind::parse(&request_kind_raw),
        reasoning_effort: row.get(14)?,
        success: row.get::<_, i64>(15)? != 0,
        http_status: row.get::<_, Option<i64>>(16)?.map(|v| v as u16),
        error_category: row.get(17)?,
        error_message: row.get(18)?,
        latency_ms: row.get::<_, i64>(19)?.max(0) as u64,
        first_response_ms: row.get::<_, Option<i64>>(20)?.map(|v| v.max(0) as u64),
        output_generation_ms: row.get::<_, Option<i64>>(21)?.map(|v| v.max(0) as u64),
        input_tokens: row.get::<_, i64>(22)?.max(0) as u64,
        output_tokens: row.get::<_, i64>(23)?.max(0) as u64,
        total_tokens: row.get::<_, i64>(24)?.max(0) as u64,
        cached_tokens: row.get::<_, i64>(25)?.max(0) as u64,
        reasoning_tokens: row.get::<_, i64>(26)?.max(0) as u64,
        estimated_cost_usd: row.get(27)?,
        session_id: row.get(28)?,
        thread_id: row.get(29)?,
        peer_ip: row.get(30)?,
        fallback_note: row.get(31)?,
        client_request_id: row.get(32)?,
    })
}

const LOG_SELECT_COLUMNS: &str = "id, timestamp, request_id, account_id, account_alias, account_email, \
    api_key_id, api_key_label, client_protocol, upstream_protocol, \
    model_id, requested_model, upstream_model, request_kind, reasoning_effort, \
    success, http_status, error_category, error_message, \
    latency_ms, first_response_ms, output_generation_ms, \
    input_tokens, output_tokens, total_tokens, cached_tokens, reasoning_tokens, \
    estimated_cost_usd, session_id, thread_id, peer_ip, fallback_note, client_request_id";

pub(crate) fn query_request_logs(
    app: &AppHandle,
    query: &RequestLogQuery,
) -> Result<RequestLogPage, String> {
    let dir = service_data_dir(app)?;
    query_request_logs_in_dir(&dir, query)
}

pub(crate) fn query_request_logs_in_dir(
    dir: &Path,
    query: &RequestLogQuery,
) -> Result<RequestLogPage, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(dir)?;

    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    let mut push_param = |val: rusqlite::types::Value| -> String {
        values.push(val);
        format!("?{}", values.len())
    };

    if let Some(start_at) = query.start_at {
        let p = push_param(rusqlite::types::Value::Integer(start_at));
        clauses.push(format!("timestamp >= {p}"));
    }
    if let Some(end_at) = query.end_at {
        let p = push_param(rusqlite::types::Value::Integer(end_at));
        clauses.push(format!("timestamp <= {p}"));
    }
    if let Some(account_id) = query.account_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let p = push_param(rusqlite::types::Value::Text(account_id.to_string()));
        clauses.push(format!("account_id = {p}"));
    }
    if let Some(api_key_id) = query.api_key_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let p = push_param(rusqlite::types::Value::Text(api_key_id.to_string()));
        clauses.push(format!("api_key_id = {p}"));
    }
    if let Some(protocol) = query.protocol.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let p = push_param(rusqlite::types::Value::Text(protocol.to_string()));
        clauses.push(format!("client_protocol = {p}"));
    }
    if let Some(success) = query.success {
        let p = push_param(rusqlite::types::Value::Integer(if success { 1 } else { 0 }));
        clauses.push(format!("success = {p}"));
    }
    if let Some(model_q) = query.model_query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = format!("%{}%", model_q.to_ascii_lowercase());
        let p = push_param(rusqlite::types::Value::Text(pattern));
        clauses.push(format!(
            "(LOWER(model_id) LIKE {p} OR LOWER(requested_model) LIKE {p} OR LOWER(upstream_model) LIKE {p})"
        ));
    }
    if let Some(search) = query.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = format!("%{}%", search.to_ascii_lowercase());
        let p = push_param(rusqlite::types::Value::Text(pattern));
        clauses.push(format!(
            "(LOWER(request_id) LIKE {p} OR LOWER(COALESCE(client_request_id, '')) LIKE {p} OR LOWER(COALESCE(session_id, '')) LIKE {p} OR LOWER(COALESCE(thread_id, '')) LIKE {p} OR LOWER(account_alias) LIKE {p} OR LOWER(account_email) LIKE {p} OR LOWER(api_key_label) LIKE {p} OR LOWER(requested_model) LIKE {p} OR LOWER(error_message) LIKE {p})"
        ));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    drop(push_param);

    let count_sql = format!("SELECT COUNT(*) FROM request_logs {where_sql}");
    let total: u64 = conn
        .query_row(
            &count_sql,
            rusqlite::params_from_iter(values.iter()),
            |row| row.get::<_, i64>(0),
        )
        .map(|v| v.max(0) as u64)
        .map_err(|e| format!("查询日志总数失败：{e}"))?;

    let page_size = query.page_size.clamp(1, 200);
    let total_pages = ((total as f64) / (page_size as f64)).ceil().max(1.0) as u32;
    let page = query.page.clamp(1, total_pages);
    let offset = ((page - 1) as i64) * (page_size as i64);

    values.push(rusqlite::types::Value::Integer(page_size as i64));
    let limit_p = format!("?{}", values.len());
    values.push(rusqlite::types::Value::Integer(offset));
    let offset_p = format!("?{}", values.len());
    let data_sql = format!(
        "SELECT {LOG_SELECT_COLUMNS} FROM request_logs {where_sql} ORDER BY timestamp DESC, id DESC LIMIT {limit_p} OFFSET {offset_p}"
    );
    let mut stmt = conn
        .prepare(&data_sql)
        .map_err(|e| format!("准备日志查询失败：{e}"))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values.iter()), row_to_request_log)
        .map_err(|e| format!("执行日志查询失败：{e}"))?;
    let mut items = Vec::new();
    for item in rows {
        if let Ok(log) = item {
            items.push(log);
        }
    }

    Ok(RequestLogPage {
        items,
        total,
        page,
        page_size,
        total_pages,
    })
}

fn row_to_request_detail(row: &rusqlite::Row<'_>) -> rusqlite::Result<ServiceRequestDetail> {
    let log = row_to_request_log(row)?;
    Ok(ServiceRequestDetail {
        log,
        request_payload: row.get(33)?,
        response_payload: row.get(34)?,
        attempts_json: row.get(35)?,
    })
}

/// 按自增主键 `id` 精确读取请求详情，避免历史重复 `request_id` 互相遮蔽。
pub(crate) fn get_request_detail_by_id(
    app: &AppHandle,
    id: i64,
) -> Result<Option<ServiceRequestDetail>, String> {
    let dir = service_data_dir(app)?;
    get_request_detail_by_id_in_dir(&dir, id)
}

pub(crate) fn get_request_detail_by_id_in_dir(
    dir: &Path,
    id: i64,
) -> Result<Option<ServiceRequestDetail>, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(dir)?;
    let sql = format!(
        "SELECT {LOG_SELECT_COLUMNS}, request_payload, response_payload, attempts_json FROM request_logs WHERE id = ?1 LIMIT 1"
    );
    conn.query_row(&sql, params![id], row_to_request_detail)
        .optional()
        .map_err(|e| format!("读取请求详情失败：{e}"))
}

/// 按 `request_id` 读取最新一条请求详情（仅用于兼容未传 `id` 的旧调用方）。
pub(crate) fn get_request_detail(
    app: &AppHandle,
    request_id: &str,
) -> Result<Option<ServiceRequestDetail>, String> {
    let dir = service_data_dir(app)?;
    get_request_detail_in_dir(&dir, request_id)
}

pub(crate) fn get_request_detail_in_dir(
    dir: &Path,
    request_id: &str,
) -> Result<Option<ServiceRequestDetail>, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(dir)?;
    let sql = format!(
        "SELECT {LOG_SELECT_COLUMNS}, request_payload, response_payload, attempts_json FROM request_logs WHERE request_id = ?1 ORDER BY id DESC LIMIT 1"
    );
    conn.query_row(&sql, params![request_id], row_to_request_detail)
        .optional()
        .map_err(|e| format!("读取请求详情失败：{e}"))
}

pub(crate) fn today_start_ms() -> i64 {
    let now_local = Local::now();
    Local
        .with_ymd_and_hms(now_local.year(), now_local.month(), now_local.day(), 0, 0, 0)
        .single()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or_else(|| now_ms() - 86_400_000)
}

fn accumulate_usage(target: &mut UsageStatsSummary, log: &ServiceRequestLog) {
    target.request_count += 1;
    if log.success {
        target.success_count += 1;
    } else {
        target.failure_count += 1;
    }
    target.total_latency_ms += log.latency_ms;
    if let Some(ttft) = log.first_response_ms {
        target.total_first_response_ms += ttft;
        target.first_response_samples += 1;
    }
    if log.success
        && log.output_tokens > 0
        && let Some(gen_ms) = log.output_generation_ms
        && gen_ms >= 50
    {
        target.total_output_generation_ms += gen_ms;
        target.speed_output_tokens += log.output_tokens;
    }
    target.input_tokens += log.input_tokens;
    target.output_tokens += log.output_tokens;
    target.total_tokens += log.total_tokens;
    target.cached_tokens += log.cached_tokens;
    target.reasoning_tokens += log.reasoning_tokens;
    target.estimated_cost_usd += log.estimated_cost_usd;
}

pub(crate) fn query_stats_window(
    app: &AppHandle,
    start_at: i64,
    end_at: i64,
) -> Result<ServiceStatsWindow, String> {
    let dir = service_data_dir(app)?;
    query_stats_window_in_dir(&dir, start_at, end_at)
}

pub(crate) fn query_stats_window_in_dir(
    dir: &Path,
    start_at: i64,
    end_at: i64,
) -> Result<ServiceStatsWindow, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(dir)?;
    let sql = format!(
        "SELECT {LOG_SELECT_COLUMNS} FROM request_logs WHERE timestamp >= ?1 AND timestamp <= ?2 ORDER BY timestamp ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("查询统计数据失败：{e}"))?;
    let rows = stmt
        .query_map(params![start_at, end_at], row_to_request_log)
        .map_err(|e| format!("读取统计数据失败：{e}"))?;

    let span_ms = (end_at - start_at).max(1);
    let trend_hourly = span_ms <= 72 * 3_600_000;
    let bucket_ms: i64 = if trend_hourly { 3_600_000 } else { 86_400_000 };

    let mut totals = UsageStatsSummary::default();
    let mut updated_at = 0i64;
    let mut account_map: HashMap<String, AccountUsageStat> = HashMap::new();
    let mut model_map: HashMap<String, ModelUsageStat> = HashMap::new();
    let mut key_map: HashMap<String, ApiKeyUsageStat> = HashMap::new();
    let mut trend_map: HashMap<i64, UsageStatsSummary> = HashMap::new();

    for row in rows {
        let Ok(log) = row else {
            continue;
        };
        updated_at = updated_at.max(log.timestamp);
        accumulate_usage(&mut totals, &log);

        if !log.account_id.is_empty() {
            let entry = account_map
                .entry(log.account_id.clone())
                .or_insert_with(|| AccountUsageStat {
                    account_id: log.account_id.clone(),
                    alias: log.account_alias.clone(),
                    email: log.account_email.clone(),
                    usage: UsageStatsSummary::default(),
                    updated_at: log.timestamp,
                });
            accumulate_usage(&mut entry.usage, &log);
            entry.updated_at = entry.updated_at.max(log.timestamp);
        }

        let model_key = if !log.model_id.is_empty() {
            log.model_id.clone()
        } else {
            log.requested_model.clone()
        };
        if !model_key.is_empty() {
            let entry = model_map
                .entry(model_key.clone())
                .or_insert_with(|| ModelUsageStat {
                    model_id: model_key,
                    usage: UsageStatsSummary::default(),
                    updated_at: log.timestamp,
                });
            accumulate_usage(&mut entry.usage, &log);
            entry.updated_at = entry.updated_at.max(log.timestamp);
        }

        if !log.api_key_id.is_empty() {
            let entry = key_map
                .entry(log.api_key_id.clone())
                .or_insert_with(|| ApiKeyUsageStat {
                    api_key_id: log.api_key_id.clone(),
                    label: log.api_key_label.clone(),
                    usage: UsageStatsSummary::default(),
                    updated_at: log.timestamp,
                });
            accumulate_usage(&mut entry.usage, &log);
            entry.updated_at = entry.updated_at.max(log.timestamp);
        }

        let bucket_start = (log.timestamp / bucket_ms) * bucket_ms;
        let bucket = trend_map.entry(bucket_start).or_default();
        accumulate_usage(bucket, &log);
    }

    let mut accounts: Vec<AccountUsageStat> = account_map.into_values().collect();
    accounts.sort_by(|a, b| {
        b.usage.total_tokens.cmp(&a.usage.total_tokens)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.account_id.cmp(&b.account_id))
    });

    let mut models: Vec<ModelUsageStat> = model_map.into_values().collect();
    models.sort_by(|a, b| {
        b.usage.total_tokens.cmp(&a.usage.total_tokens)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.model_id.cmp(&b.model_id))
    });

    let mut api_keys: Vec<ApiKeyUsageStat> = key_map.into_values().collect();
    api_keys.sort_by(|a, b| {
        b.usage.total_tokens.cmp(&a.usage.total_tokens)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.api_key_id.cmp(&b.api_key_id))
    });

    let mut trend: Vec<UsageTrendPoint> = trend_map
        .into_iter()
        .map(|(bucket_start, usage)| UsageTrendPoint { bucket_start, usage })
        .collect();
    trend.sort_by_key(|p| p.bucket_start);

    Ok(ServiceStatsWindow {
        since: start_at,
        until: end_at,
        updated_at,
        totals,
        accounts,
        models,
        api_keys,
        trend,
        trend_hourly,
    })
}

/// 查询单个账号的统计摘要与最近日志（供账号卡「API 详情」抽屉使用）。
pub(crate) fn query_account_stats_and_logs(
    app: &AppHandle,
    account_id: &str,
    limit: usize,
) -> Result<(UsageStatsSummary, UsageStatsSummary, Vec<ServiceRequestLog>), String> {
    let dir = service_data_dir(app)?;
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(&dir)?;
    let today_start = today_start_ms();

    let sql = format!(
        "SELECT {LOG_SELECT_COLUMNS} FROM request_logs WHERE account_id = ?1 ORDER BY timestamp DESC, id DESC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("查询账号统计失败：{e}"))?;
    let rows = stmt
        .query_map(params![account_id], row_to_request_log)
        .map_err(|e| format!("读取账号日志失败：{e}"))?;

    let mut today = UsageStatsSummary::default();
    let mut all = UsageStatsSummary::default();
    let mut recent = Vec::new();
    for item in rows {
        let Ok(log) = item else {
            continue;
        };
        accumulate_usage(&mut all, &log);
        if log.timestamp >= today_start {
            accumulate_usage(&mut today, &log);
        }
        if recent.len() < limit {
            recent.push(log);
        }
    }
    Ok((today, all, recent))
}

/// 供 Codex 桌面端底栏状态胶囊使用的实时性能指标（tok/s、缓存命中率、最近请求）。
#[derive(Debug, Clone, Default)]
pub(crate) struct CapsuleLiveMetrics {
    pub(crate) tokens_per_second: Option<f64>,
    pub(crate) cache_hit_rate: Option<f64>,
    pub(crate) observed_at_ms: Option<i64>,
    pub(crate) sample_requests: u64,
    pub(crate) total_input_tokens: u64,
    pub(crate) total_cached_tokens: u64,
    pub(crate) total_output_tokens: u64,
    pub(crate) today_requests: u64,
    pub(crate) today_success_requests: u64,
    pub(crate) today_total_tokens: u64,
    pub(crate) today_cost_usd: f64,
    pub(crate) recent_logs: Vec<ServiceRequestLog>,
}

/// 读取最近一段时间的真实吞吐速率与缓存命中率；优先使用当前 threadId，没有时回退到服务最近有效请求。
pub(crate) fn query_capsule_live_metrics(
    app: &AppHandle,
    thread_id: Option<&str>,
) -> Result<CapsuleLiveMetrics, String> {
    let dir = service_data_dir(app)?;
    query_capsule_live_metrics_in_dir(&dir, thread_id)
}

pub(crate) fn query_capsule_live_metrics_in_dir(
    dir: &Path,
    thread_id: Option<&str>,
) -> Result<CapsuleLiveMetrics, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(dir)?;
    let today_start = today_start_ms();

    let mut metrics = CapsuleLiveMetrics::default();

    // 1. 今日服务级汇总
    let _ = conn.query_row(
        "SELECT COUNT(*), SUM(CASE WHEN success = 1 THEN 1 ELSE 0 END), COALESCE(SUM(total_tokens), 0), COALESCE(SUM(estimated_cost_usd), 0.0) FROM request_logs WHERE timestamp >= ?1",
        params![today_start],
        |row| {
            metrics.today_requests = row.get::<_, i64>(0)?.max(0) as u64;
            metrics.today_success_requests = row.get::<_, Option<i64>>(1)?.unwrap_or(0).max(0) as u64;
            metrics.today_total_tokens = row.get::<_, i64>(2)?.max(0) as u64;
            metrics.today_cost_usd = row.get::<_, f64>(3)?;
            Ok(())
        },
    );

    // 2. 拉取用于速度和缓存计算的样本：如果指定了 thread_id 且该会话有记录，优先取该会话最近 20 条成功请求；否则取最近 20 条成功请求。
    let load_samples = |filter_thread: Option<&str>| -> Vec<ServiceRequestLog> {
        let mut out = Vec::new();
        if let Some(tid) = filter_thread.filter(|s| !s.trim().is_empty()) {
            let sql = format!(
                "SELECT {LOG_SELECT_COLUMNS} FROM request_logs WHERE thread_id = ?1 AND success = 1 ORDER BY timestamp DESC, id DESC LIMIT 20"
            );
            if let Ok(mut stmt) = conn.prepare(&sql) {
                if let Ok(rows) = stmt.query_map(params![tid], row_to_request_log) {
                    for row in rows.flatten() {
                        out.push(row);
                    }
                }
            }
        } else {
            let sql = format!(
                "SELECT {LOG_SELECT_COLUMNS} FROM request_logs WHERE success = 1 ORDER BY timestamp DESC, id DESC LIMIT 20"
            );
            if let Ok(mut stmt) = conn.prepare(&sql) {
                if let Ok(rows) = stmt.query_map([], row_to_request_log) {
                    for row in rows.flatten() {
                        out.push(row);
                    }
                }
            }
        }
        out
    };

    let mut samples = load_samples(thread_id);
    if samples.is_empty() && thread_id.is_some() {
        samples = load_samples(None);
    }

    let mut speed_output_tokens = 0u64;
    let mut speed_gen_ms = 0u64;
    let mut total_input = 0u64;
    let mut total_cached = 0u64;
    let mut total_output = 0u64;
    let mut observed_at: Option<i64> = None;

    for row in &samples {
        observed_at = Some(observed_at.map_or(row.timestamp, |prev| prev.max(row.timestamp)));
        total_output += row.output_tokens;
        if row.input_tokens > 0 {
            total_input += row.input_tokens;
            total_cached += row.cached_tokens.min(row.input_tokens);
        }
        // 使用真实流式生成耗时（无流式记录时若输出 token 足够大回退使用总耗时）
        let duration_ms = row
            .output_generation_ms
            .filter(|ms| *ms >= 50)
            .or_else(|| (row.output_tokens > 0 && row.latency_ms >= 50).then_some(row.latency_ms));
        if row.output_tokens > 0
            && let Some(ms) = duration_ms
        {
            speed_output_tokens += row.output_tokens;
            speed_gen_ms += ms;
        }
    }

    metrics.sample_requests = samples.len() as u64;
    metrics.observed_at_ms = observed_at;
    metrics.total_input_tokens = total_input;
    metrics.total_cached_tokens = total_cached;
    metrics.total_output_tokens = total_output;

    if speed_output_tokens > 0 && speed_gen_ms > 0 {
        metrics.tokens_per_second = Some((speed_output_tokens as f64) / (speed_gen_ms as f64 / 1000.0));
    }
    if total_input > 0 {
        // 向下截断到 1 位小数，避免向上虚标缓存命中率
        let tenths = (total_cached as u128 * 1000) / (total_input as u128);
        metrics.cache_hit_rate = Some((tenths as f64) / 10.0);
    }

    // 3. 最近 10 条请求（含失败）供弹框展示
    let recent_sql = format!(
        "SELECT {LOG_SELECT_COLUMNS} FROM request_logs ORDER BY timestamp DESC, id DESC LIMIT 10"
    );
    if let Ok(mut stmt) = conn.prepare(&recent_sql) {
        if let Ok(rows) = stmt.query_map([], row_to_request_log) {
            metrics.recent_logs = rows.flatten().collect();
        }
    }

    Ok(metrics)
}

pub(crate) fn clear_all_logs(app: &AppHandle) -> Result<(), String> {
    let dir = service_data_dir(app)?;
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(&dir)?;
    conn.execute("DELETE FROM request_logs", [])
        .map_err(|e| format!("清除统计与请求日志失败：{e}"))?;
    let _ = conn.execute("VACUUM", []);
    Ok(())
}

pub(crate) fn clear_request_payloads(app: &AppHandle) -> Result<u64, String> {
    let dir = service_data_dir(app)?;
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_logs_db(&dir)?;
    let affected = conn
        .execute(
            "UPDATE request_logs SET request_payload = NULL, response_payload = NULL WHERE request_payload IS NOT NULL OR response_payload IS NOT NULL",
            [],
        )
        .map_err(|e| format!("清理请求体记录失败：{e}"))?;
    Ok(affected as u64)
}

pub(crate) fn reprice_request_logs(app: &AppHandle) -> Result<u64, String> {
    let dir = service_data_dir(app)?;
    reprice_request_logs_in_dir(&dir)
}

pub(crate) fn reprice_request_logs_in_dir(dir: &Path) -> Result<u64, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let mut conn = open_logs_db(dir)?;
    let rows: Vec<(i64, String, String, u64, u64, u64)> = {
        let mut stmt = conn
            .prepare("SELECT id, upstream_model, model_id, input_tokens, cached_tokens, output_tokens FROM request_logs")
            .map_err(|e| format!("读取历史日志失败：{e}"))?;
        let mapped = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?.max(0) as u64,
                    row.get::<_, i64>(4)?.max(0) as u64,
                    row.get::<_, i64>(5)?.max(0) as u64,
                ))
            })
            .map_err(|e| format!("遍历历史日志失败：{e}"))?;
        mapped.flatten().collect()
    };

    let tx = conn
        .transaction()
        .map_err(|e| format!("开启价格重算事务失败：{e}"))?;
    let mut updated = 0u64;
    for (id, upstream_model, model_id, input_tokens, cached_tokens, output_tokens) in rows {
        let target_model = if !upstream_model.trim().is_empty() {
            upstream_model.as_str()
        } else {
            model_id.as_str()
        };
        let cost = estimate_cost_usd(target_model, input_tokens, cached_tokens, output_tokens);
        tx.execute(
            "UPDATE request_logs SET estimated_cost_usd = ?1 WHERE id = ?2",
            params![cost, id],
        )
        .map_err(|e| format!("更新日志费用失败：{e}"))?;
        updated += 1;
    }
    tx.commit()
        .map_err(|e| format!("提交价格重算事务失败：{e}"))?;
    Ok(updated)
}
