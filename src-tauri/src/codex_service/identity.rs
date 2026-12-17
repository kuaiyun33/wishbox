//! 账号级设备安装标识（`x-codex-installation-id`）与会话/线程/缓存键隔离映射引擎。
//!
//! 完整对齐 cockpit-tools `codex_api_identity.rs` 与 `codex_native_api/identity.rs`：
//! 1. 为每个账号持久化分配独立的 UUIDv4 `x-codex-installation-id`，避免多号共用同一客户端安装 ID；
//! 2. 按 `(api_key_id, account_owner, original_id)` 持久化映射 `session-id`、`thread-id`、`prompt_cache_key`、
//!    `x-client-request-id`、`x-codex-window-id` 与 `x-codex-turn-metadata` 内的全部会话/线程/缓存标识，
//!    同一账号内保持稳定命中 Prompt Cache，跨号切换时自动完全隔离，避免把同一会话/缓存键连打多个账号；
//! 3. 跨账号切换时同步剥离原账号专属的后端状态锚点（`x-codex-turn-state`、`previous_response_id`、
//!    `parent_response_id`、`conversation`、`conversation_id`）。

use super::store::{now_ms, service_data_dir};
use crate::accounts::AccountProfile;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::AppHandle;
use uuid::Uuid;

const IDENTITY_DB_FILE_NAME: &str = "codex_service_identity.sqlite";
const INSTALLATION_HEADER: &str = "x-codex-installation-id";
const TURN_STATE_HEADER: &str = "x-codex-turn-state";
const TURN_METADATA_HEADER: &str = "x-codex-turn-metadata";
const INSTALLATION_FIELDS: [&str; 2] = ["installation_id", INSTALLATION_HEADER];
const MAX_IDENTITY_CACHE_ENTRIES: usize = 8192;
const SESSION_IDENTITY_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

static INSTALLATION_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
static SESSION_MAP_CACHE: OnceLock<Mutex<HashMap<(String, String, String), String>>> =
    OnceLock::new();
static IDENTITY_DB_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn installation_cache() -> &'static Mutex<HashMap<String, String>> {
    INSTALLATION_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn session_map_cache() -> &'static Mutex<HashMap<(String, String, String), String>> {
    SESSION_MAP_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn identity_db_lock() -> &'static Mutex<()> {
    IDENTITY_DB_LOCK.get_or_init(|| Mutex::new(()))
}

/// 构造账号稳定的安装标识作用域（刷新 Token 或调整代理不改变作用域；切换账号/主体验证则隔离）。
pub(crate) fn account_installation_scope(profile: &AccountProfile) -> String {
    let mut hasher = Sha256::new();
    let kind = if profile.api_config.is_some() {
        "api_key"
    } else {
        "chatgpt_oauth"
    };
    let realm = profile
        .api_config
        .as_ref()
        .map(|cfg| cfg.base_url.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or("chatgpt");
    let principal = profile.summary.user_id.as_deref().unwrap_or("");
    let workspace = profile.summary.account_id.as_deref().unwrap_or("");
    for part in ["v1", profile.id.trim(), realm, kind, principal, workspace] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

/// 构造账号的会话隔离命名空间标识（按本地账号 + 上游 workspace 稳定隔离）。
pub(crate) fn account_identity_owner(profile: &AccountProfile) -> String {
    let workspace = profile
        .summary
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    if workspace.is_empty() {
        profile.id.trim().to_string()
    } else {
        format!("{}:{workspace}", profile.id.trim())
    }
}

fn ensure_private_db_file(path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "身份存储路径缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("创建身份存储目录失败：{e}"))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(format!("创建身份存储文件失败：{err}")),
    }
    let meta = fs::symlink_metadata(path).map_err(|e| format!("读取身份存储元数据失败：{e}"))?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err("身份存储文件必须为普通文件".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o777 != 0o600 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
    Ok(())
}

fn open_identity_db(path: &Path) -> Result<Connection, String> {
    ensure_private_db_file(path)?;
    let conn = Connection::open(path).map_err(|e| format!("打开身份隔离数据库失败：{e}"))?;
    let _ = conn.busy_timeout(Duration::from_millis(250));
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS account_installation_v1 (
             scope TEXT PRIMARY KEY,
             installation_id TEXT NOT NULL UNIQUE,
             revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0)
         );
         CREATE TABLE IF NOT EXISTS session_identity_v1 (
             caller TEXT NOT NULL,
             owner TEXT NOT NULL,
             original TEXT NOT NULL,
             mapped TEXT NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (caller, owner, original)
         );
         CREATE INDEX IF NOT EXISTS idx_session_identity_updated ON session_identity_v1(updated_at);",
    )
    .map_err(|e| format!("初始化身份隔离数据库失败：{e}"))?;
    Ok(conn)
}

fn valid_uuid_v4(raw: &str) -> bool {
    Uuid::parse_str(raw).is_ok_and(|u| {
        u.get_version_num() == 4
            && u.get_variant() == uuid::Variant::RFC4122
            && u.to_string() == raw
    })
}

/// 为账号解析或生成持久化独立 `x-codex-installation-id`（UUIDv4）。
pub(crate) fn resolve_account_installation_id(
    app: &AppHandle,
    profile: &AccountProfile,
) -> Result<String, String> {
    let dir = service_data_dir(app)?;
    resolve_account_installation_id_at(&dir.join(IDENTITY_DB_FILE_NAME), profile)
}

pub(crate) fn resolve_account_installation_id_at(
    path: &Path,
    profile: &AccountProfile,
) -> Result<String, String> {
    let scope = account_installation_scope(profile);
    let cache_key = format!("{}|{scope}", path.display());
    if let Ok(cache) = installation_cache().lock()
        && let Some(cached) = cache.get(&cache_key)
    {
        return Ok(cached.clone());
    }

    let _guard = identity_db_lock()
        .lock()
        .map_err(|e| format!("身份库锁异常：{e}"))?;
    if let Ok(cache) = installation_cache().lock()
        && let Some(cached) = cache.get(&cache_key)
    {
        return Ok(cached.clone());
    }

    let mut conn = open_identity_db(path)?;
    if let Some(existing) = conn
        .query_row(
            "SELECT installation_id FROM account_installation_v1 WHERE scope = ?1",
            [&scope],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("读取账号安装 ID 失败：{e}"))?
        && valid_uuid_v4(&existing)
    {
        if let Ok(mut cache) = installation_cache().lock() {
            cache.insert(cache_key, existing.clone());
        }
        return Ok(existing);
    }

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("开启安装 ID 事务失败：{e}"))?;
    let id = if let Some(existing) = tx
        .query_row(
            "SELECT installation_id FROM account_installation_v1 WHERE scope = ?1",
            [&scope],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("读取账号安装 ID 失败：{e}"))?
        && valid_uuid_v4(&existing)
    {
        existing
    } else {
        let generated = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT OR REPLACE INTO account_installation_v1(scope, installation_id, revision) VALUES(?1, ?2, 1)",
            params![&scope, &generated],
        )
        .map_err(|e| format!("写入账号安装 ID 失败：{e}"))?;
        generated
    };
    tx.commit()
        .map_err(|e| format!("提交账号安装 ID 失败：{e}"))?;
    if let Ok(mut cache) = installation_cache().lock() {
        cache.insert(cache_key, id.clone());
    }
    Ok(id)
}

/// 将原始会话/线程/缓存标识映射为指定 `(caller, owner)` 专属的稳定持久化 UUID。
pub(crate) fn map_session_identity(
    app: &AppHandle,
    caller: &str,
    owner: &str,
    original: &str,
) -> Result<String, String> {
    let dir = service_data_dir(app)?;
    map_session_identity_at(&dir.join(IDENTITY_DB_FILE_NAME), caller, owner, original)
}

pub(crate) fn map_session_identity_at(
    path: &Path,
    caller: &str,
    owner: &str,
    original: &str,
) -> Result<String, String> {
    let original = original.trim();
    if original.is_empty() || original.chars().any(char::is_control) {
        return Ok(original.to_string());
    }
    let cache_caller = format!("{}|{caller}", path.display());
    let cache_key = (cache_caller.clone(), owner.to_string(), original.to_string());
    if let Ok(cache) = session_map_cache().lock()
        && let Some(mapped) = cache.get(&cache_key)
    {
        return Ok(mapped.clone());
    }

    let _guard = identity_db_lock()
        .lock()
        .map_err(|e| format!("身份库锁异常：{e}"))?;
    if let Ok(cache) = session_map_cache().lock()
        && let Some(mapped) = cache.get(&cache_key)
    {
        return Ok(mapped.clone());
    }

    let mut conn = open_identity_db(path)?;
    let now = now_ms();
    if let Some(mapped) = conn
        .query_row(
            "SELECT mapped FROM session_identity_v1 WHERE caller = ?1 AND owner = ?2 AND original = ?3",
            params![caller, owner, original],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("读取会话隔离映射失败：{e}"))?
    {
        let _ = conn.execute(
            "UPDATE session_identity_v1 SET updated_at = ?1 WHERE caller = ?2 AND owner = ?3 AND original = ?4",
            params![now, caller, owner, original],
        );
        remember_session_cache(cache_key, mapped.clone());
        return Ok(mapped);
    }

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("开启会话映射事务失败：{e}"))?;
    let mapped = if let Some(existing) = tx
        .query_row(
            "SELECT mapped FROM session_identity_v1 WHERE caller = ?1 AND owner = ?2 AND original = ?3",
            params![caller, owner, original],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("读取会话隔离映射失败：{e}"))?
    {
        existing
    } else {
        let generated = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO session_identity_v1(caller, owner, original, mapped, updated_at) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![caller, owner, original, &generated, now],
        )
        .map_err(|e| format!("写入会话隔离映射失败：{e}"))?;
        let cutoff = now.saturating_sub(SESSION_IDENTITY_RETENTION_MS);
        let _ = tx.execute(
            "DELETE FROM session_identity_v1 WHERE updated_at < ?1",
            params![cutoff],
        );
        generated
    };
    tx.commit()
        .map_err(|e| format!("提交会话映射失败：{e}"))?;
    remember_session_cache(cache_key, mapped.clone());
    Ok(mapped)
}

fn remember_session_cache(key: (String, String, String), mapped: String) {
    if let Ok(mut cache) = session_map_cache().lock() {
        if cache.len() >= MAX_IDENTITY_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, mapped);
    }
}

/// 将 JSON 序列化为纯 ASCII 字符串（非 ASCII 转为 `\uXXXX`），确保安全写入 HTTP Header。
pub(crate) fn ascii_json(value: &Value) -> Result<String, String> {
    let serialized = serde_json::to_string(value).map_err(|e| format!("序列化元数据失败：{e}"))?;
    let mut out = String::with_capacity(serialized.len());
    for ch in serialized.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                let _ = write!(&mut out, "\\u{unit:04x}");
            }
        }
    }
    Ok(out)
}

fn replace_installation_fields(installation_id: &str, value: &mut Value) -> bool {
    let Some(obj) = value.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    for field in INSTALLATION_FIELDS {
        if let Some(slot) = obj.get_mut(field) {
            *slot = Value::String(installation_id.to_string());
            changed = true;
        }
    }
    changed
}

/// 将目标账号专属 `x-codex-installation-id` 覆写到请求头、请求体及嵌套元数据中。
pub(crate) fn apply_account_installation_id(
    installation_id: &str,
    headers: &mut Vec<(String, String)>,
    body: &mut Value,
) {
    let installation_id = installation_id.trim();
    if installation_id.is_empty() || installation_id.chars().any(char::is_control) {
        return;
    }
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case(INSTALLATION_HEADER));
    headers.push((INSTALLATION_HEADER.to_string(), installation_id.to_string()));

    for (k, v) in headers.iter_mut() {
        if k.eq_ignore_ascii_case(TURN_METADATA_HEADER)
            && let Ok(mut parsed) = serde_json::from_str::<Value>(v)
            && replace_installation_fields(installation_id, &mut parsed)
            && let Ok(encoded) = ascii_json(&parsed)
        {
            *v = encoded;
        }
    }

    replace_installation_fields(installation_id, body);
    if let Some(meta) = body.get_mut("client_metadata") {
        replace_installation_fields(installation_id, meta);
        if let Some(raw) = meta.get(TURN_METADATA_HEADER).and_then(Value::as_str)
            && let Ok(mut parsed) = serde_json::from_str::<Value>(raw)
            && replace_installation_fields(installation_id, &mut parsed)
            && let Ok(encoded) = serde_json::to_string(&parsed)
            && let Some(meta_obj) = meta.as_object_mut()
        {
            meta_obj.insert(TURN_METADATA_HEADER.to_string(), Value::String(encoded));
        }
    }
}

fn non_empty_identity(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .map(ToString::to_string)
}

fn map_window_with<F>(raw: &str, map_id: &mut F) -> String
where
    F: FnMut(&str) -> String,
{
    if let Some((prefix, suffix)) = raw.rsplit_once(':')
        && !prefix.is_empty()
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
    {
        return format!("{}:{suffix}", map_id(prefix));
    }
    map_id(raw)
}

fn map_json_field<F>(obj: &mut Value, key: &str, window: bool, map_id: &mut F)
where
    F: FnMut(&str) -> String,
{
    let Some(original) = non_empty_identity(obj.get(key)) else {
        return;
    };
    let mapped = if window {
        map_window_with(&original, map_id)
    } else {
        map_id(&original)
    };
    if let Some(map) = obj.as_object_mut() {
        map.insert(key.to_string(), Value::String(mapped));
    }
}

fn rewrite_canonical_metadata_with<F>(metadata: &mut Value, map_id: &mut F)
where
    F: FnMut(&str) -> String,
{
    for key in [
        "session_id",
        "thread_id",
        "turn_id",
        "parent_thread_id",
        "forked_from_thread_id",
        "parent_turn_id",
        "root_turn_id",
        "context_window_id",
        "first_window_id",
        "previous_window_id",
        "prompt_cache_key",
    ] {
        map_json_field(metadata, key, false, map_id);
    }
    map_json_field(metadata, "window_id", true, map_id);
}

/// 纯函数：使用自定义映射函数重写请求头与请求体中的全部会话/线程/窗口/缓存标识（对齐 cockpit-tools `identity.rs`）。
pub(crate) fn rewrite_session_identities_with<F>(
    headers: &mut Vec<(String, String)>,
    body: &mut Value,
    mut map_id: F,
) where
    F: FnMut(&str) -> String,
{
    for (name, value) in headers.iter_mut() {
        let lower = name.to_ascii_lowercase();
        let trimmed = value.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            continue;
        }
        match lower.as_str() {
            "session-id"
            | "thread-id"
            | "x-client-request-id"
            | "x-codex-parent-thread-id"
            | "conversation_id" => {
                *value = map_id(trimmed);
            }
            "x-codex-window-id" => {
                *value = map_window_with(trimmed, &mut map_id);
            }
            TURN_METADATA_HEADER => {
                if let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed)
                    && parsed.is_object()
                {
                    rewrite_canonical_metadata_with(&mut parsed, &mut map_id);
                    if let Ok(encoded) = ascii_json(&parsed) {
                        *value = encoded;
                    }
                }
            }
            _ => {}
        }
    }

    map_json_field(body, "prompt_cache_key", false, &mut map_id);
    if let Some(meta) = body.get_mut("client_metadata")
        && meta.is_object()
    {
        for key in [
            "session_id",
            "thread_id",
            "turn_id",
            "parent_turn_id",
            "root_turn_id",
            "x-codex-parent-thread-id",
        ] {
            map_json_field(meta, key, false, &mut map_id);
        }
        map_json_field(meta, "x-codex-window-id", true, &mut map_id);
        if let Some(raw) = meta.get(TURN_METADATA_HEADER).and_then(Value::as_str)
            && let Ok(mut parsed) = serde_json::from_str::<Value>(raw)
            && parsed.is_object()
        {
            rewrite_canonical_metadata_with(&mut parsed, &mut map_id);
            if let Ok(encoded) = serde_json::to_string(&parsed)
                && let Some(obj) = meta.as_object_mut()
            {
                obj.insert(TURN_METADATA_HEADER.to_string(), Value::String(encoded));
            }
        }
    }
}

/// 按 `(api_key_id, account_owner)` 将出站请求中的所有会话/线程/窗口/缓存键持久化映射为目标账号专属独立 UUID。
pub(crate) fn rewrite_session_identities_for_account(
    app: &AppHandle,
    api_key_id: &str,
    profile: &AccountProfile,
    headers: &mut Vec<(String, String)>,
    body: &mut Value,
) {
    let owner = account_identity_owner(profile);
    let mut local_cache: HashMap<String, String> = HashMap::new();
    rewrite_session_identities_with(headers, body, |original| {
        if let Some(hit) = local_cache.get(original) {
            return hit.clone();
        }
        let mapped = map_session_identity(app, api_key_id, &owner, original)
            .unwrap_or_else(|_| original.to_string());
        local_cache.insert(original.to_string(), mapped.clone());
        mapped
    });
}

/// 跨账号切换时剥离原账号专属的后端状态锚点（`x-codex-turn-state`、`previous_response_id`、
/// `parent_response_id`、`conversation`、`conversation_id`），防止向新账号发送他号状态引用。
pub(crate) fn strip_cross_account_state_anchors(
    headers: &mut Vec<(String, String)>,
    body: &mut Value,
) {
    headers.retain(|(k, _)| {
        !k.eq_ignore_ascii_case(TURN_STATE_HEADER) && !k.eq_ignore_ascii_case("conversation_id")
    });
    for (k, v) in headers.iter_mut() {
        if k.eq_ignore_ascii_case(TURN_METADATA_HEADER)
            && let Ok(mut parsed) = serde_json::from_str::<Value>(v)
            && let Some(obj) = parsed.as_object_mut()
        {
            let removed = obj.remove(TURN_STATE_HEADER).is_some()
                | obj.remove("parent_response_id").is_some();
            if removed && let Ok(encoded) = ascii_json(&parsed) {
                *v = encoded;
            }
        }
    }
    if let Some(obj) = body.as_object_mut() {
        obj.remove("previous_response_id");
        obj.remove("conversation");
        obj.remove("conversation_id");
    }
    if let Some(meta) = body.get_mut("client_metadata").and_then(Value::as_object_mut) {
        meta.remove(TURN_STATE_HEADER);
        meta.remove("parent_response_id");
        if let Some(raw) = meta.get(TURN_METADATA_HEADER).and_then(Value::as_str)
            && let Ok(mut parsed) = serde_json::from_str::<Value>(raw)
            && let Some(obj) = parsed.as_object_mut()
        {
            let removed = obj.remove(TURN_STATE_HEADER).is_some()
                | obj.remove("parent_response_id").is_some();
            if removed && let Ok(encoded) = serde_json::to_string(&parsed) {
                meta.insert(TURN_METADATA_HEADER.to_string(), Value::String(encoded));
            }
        }
    }
}
