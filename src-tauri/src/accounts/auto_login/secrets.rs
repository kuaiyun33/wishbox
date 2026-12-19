//! 自动登录密钥串与设置的本地 SQLite 加密存储（复用 Wishbox AES-256-GCM 主密钥）。

use super::core::{BatchItem, ParsedCredential, parse_credential, with_pickup_url};
use crate::accounts::{SecretEnvelope, decrypt_secret, display_err, encrypt_secret};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use uuid::Uuid;

const META_SETTINGS_KEY: &str = "settings";
const META_STABLE_ID_KEY: &str = "oauth_stable_id";

/// 自动登录与后台自动重授权设置
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutoLoginSettings {
    #[serde(default = "default_true")]
    pub(crate) auto_reauth: bool,
    #[serde(default = "default_concurrency")]
    pub(crate) concurrency: u32,
    #[serde(default = "default_cooldown_minutes")]
    pub(crate) cooldown_minutes: u32,
    #[serde(default = "default_retry_limit")]
    pub(crate) retry_limit: u32,
    #[serde(default = "default_true")]
    pub(crate) join_api_pool: bool,
    /// 本机首次登录成功时提醒手动更换 2FA。旧配置缺少此项时默认开启。
    #[serde(default = "default_true")]
    pub(crate) remind_twofa_on_first_login: bool,
}

/// 前端局部更新自动登录设置的入参
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutoLoginSettingsPatch {
    pub(crate) auto_reauth: Option<bool>,
    pub(crate) concurrency: Option<u32>,
    pub(crate) cooldown_minutes: Option<u32>,
    pub(crate) retry_limit: Option<u32>,
    pub(crate) join_api_pool: Option<bool>,
    pub(crate) remind_twofa_on_first_login: Option<bool>,
}

fn default_true() -> bool {
    true
}

fn default_concurrency() -> u32 {
    2
}

fn default_cooldown_minutes() -> u32 {
    30
}

fn default_retry_limit() -> u32 {
    5
}

impl Default for AutoLoginSettings {
    fn default() -> Self {
        Self {
            auto_reauth: true,
            concurrency: default_concurrency(),
            cooldown_minutes: default_cooldown_minutes(),
            retry_limit: default_retry_limit(),
            join_api_pool: true,
            remind_twofa_on_first_login: true,
        }
    }
}

/// 校验自动登录配置范围
pub(crate) fn validate_settings(value: AutoLoginSettings) -> Result<AutoLoginSettings, String> {
    if !(1..=5).contains(&value.concurrency) {
        return Err("并发数必须为 1–5 的整数".to_string());
    }
    if !(5..=1440).contains(&value.cooldown_minutes) {
        return Err("失败重试间隔（分钟）必须为 5–1440 的整数".to_string());
    }
    if !(1..=10).contains(&value.retry_limit) {
        return Err("最大连续失败次数必须为 1–10 的整数".to_string());
    }
    Ok(value)
}

/// 展示给界面的已存密钥串摘要（绝对不含密码或 2FA 密钥明文）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedLoginRow {
    pub(crate) email: String,
    pub(crate) profile_id: Option<String>,
    pub(crate) enabled: bool,
    pub(crate) has_pickup_url: bool,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    pub(crate) last_login_at: Option<i64>,
    pub(crate) last_error: Option<String>,
    pub(crate) error_code: Option<String>,
    pub(crate) fail_count: u32,
    pub(crate) next_attempt_at: Option<i64>,
    #[serde(default)]
    pub(crate) last_screenshot_path: Option<String>,
}

/// 新增或更新密钥串后的结果摘要
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpsertSecretResult {
    pub(crate) email: String,
    pub(crate) created: bool,
    pub(crate) has_pickup_url: bool,
}

/// 多账号密钥串的本地加密仓库
pub(crate) struct LoginSecretsStore {
    conn: Connection,
    master_key: [u8; 32],
}

impl LoginSecretsStore {
    /// 打开指定路径的 SQLite 数据库并初始化表结构
    pub(crate) fn open(path: &Path, master_key: [u8; 32]) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(display_err)?;
        }
        let conn = Connection::open(path).map_err(display_err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Self::init(conn, master_key)
    }

    /// 供单元测试使用的内存数据库
    #[cfg(test)]
    pub(crate) fn open_in_memory(master_key: [u8; 32]) -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(display_err)?;
        Self::init(conn, master_key)
    }

    fn init(conn: Connection, master_key: [u8; 32]) -> Result<Self, String> {
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = DELETE;
            PRAGMA synchronous = FULL;
            CREATE TABLE IF NOT EXISTS auto_login_accounts (
                email TEXT PRIMARY KEY COLLATE NOCASE,
                value BLOB NOT NULL,
                profile_id TEXT,
                enabled INTEGER NOT NULL DEFAULT 1,
                has_pickup_url INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                last_login_at INTEGER,
                last_error TEXT,
                last_error_code TEXT,
                fail_count INTEGER NOT NULL DEFAULT 0,
                next_attempt_at INTEGER,
                last_screenshot_path TEXT
            );
            CREATE TABLE IF NOT EXISTS auto_login_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            "#,
        )
        .map_err(display_err)?;
        // 兼容旧版数据库：按需补齐 last_screenshot_path 列，不破坏已有密钥数据
        let has_screenshot_col = {
            let mut stmt = conn
                .prepare("PRAGMA table_info(auto_login_accounts)")
                .map_err(display_err)?;
            let cols = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(display_err)?;
            let mut found = false;
            for col in cols {
                if col.map_err(display_err)? == "last_screenshot_path" {
                    found = true;
                    break;
                }
            }
            found
        };
        if !has_screenshot_col {
            conn.execute(
                "ALTER TABLE auto_login_accounts ADD COLUMN last_screenshot_path TEXT",
                [],
            )
            .map_err(display_err)?;
        }
        Ok(Self { conn, master_key })
    }

    /// 读取持久化的自动登录设置
    pub(crate) fn load_settings(&self) -> AutoLoginSettings {
        self.get_meta(META_SETTINGS_KEY)
            .and_then(|raw| serde_json::from_str::<AutoLoginSettings>(&raw).ok())
            .and_then(|settings| validate_settings(settings).ok())
            .unwrap_or_default()
    }

    /// 保存自动登录设置
    pub(crate) fn save_settings(
        &self,
        settings: &AutoLoginSettings,
    ) -> Result<AutoLoginSettings, String> {
        let validated = validate_settings(settings.clone())?;
        let text = serde_json::to_string(&validated).map_err(display_err)?;
        self.set_meta(META_SETTINGS_KEY, &text)?;
        Ok(validated)
    }

    /// 读取或生成持久化的 OAuth 设备稳定标识
    pub(crate) fn ensure_stable_id(&self) -> Result<String, String> {
        if let Some(existing) = self
            .get_meta(META_STABLE_ID_KEY)
            .filter(|v| !v.trim().is_empty())
        {
            return Ok(existing);
        }
        let generated = Uuid::new_v4().to_string();
        self.set_meta(META_STABLE_ID_KEY, &generated)?;
        Ok(generated)
    }

    fn get_meta(&self, key: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT value FROM auto_login_meta WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO auto_login_meta(key, value) VALUES(?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(display_err)?;
        Ok(())
    }

    /// 列出所有已存密钥串的脱敏摘要
    pub(crate) fn list(&self) -> Result<Vec<SavedLoginRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT email, profile_id, enabled, has_pickup_url, created_at, updated_at,
                        last_login_at, last_error, last_error_code, fail_count, next_attempt_at,
                        last_screenshot_path
                 FROM auto_login_accounts
                 ORDER BY updated_at DESC",
            )
            .map_err(display_err)?;
        let rows = stmt
            .query_map([], |row| {
                let raw_screenshot: Option<String> = row.get(11)?;
                let last_screenshot_path = raw_screenshot
                    .filter(|p| !p.trim().is_empty() && Path::new(p).is_file());
                Ok(SavedLoginRow {
                    email: row.get(0)?,
                    profile_id: row.get(1)?,
                    enabled: row.get::<_, i64>(2)? != 0,
                    has_pickup_url: row.get::<_, i64>(3)? != 0,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                    last_login_at: row.get(6)?,
                    last_error: row.get(7)?,
                    error_code: row.get(8)?,
                    fail_count: row.get::<_, i64>(9)?.max(0) as u32,
                    next_attempt_at: row.get(10)?,
                    last_screenshot_path,
                })
            })
            .map_err(display_err)?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row.map_err(display_err)?);
        }
        Ok(result)
    }

    /// 检查是否已存在指定邮箱的密钥串
    pub(crate) fn has(&self, email: &str) -> Result<bool, String> {
        let key = email.trim();
        if key.is_empty() {
            return Ok(false);
        }
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM auto_login_accounts WHERE email = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(display_err)?;
        Ok(exists.is_some())
    }

    /// 解密并读取指定邮箱的密钥账号串（仅限后端登录流程使用）
    pub(crate) fn get(&self, email: &str) -> Result<String, String> {
        let key = email.trim();
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT value FROM auto_login_accounts WHERE email = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(display_err)?;
        let bytes = blob.ok_or_else(|| "未找到该账号的密钥账号串".to_string())?;
        let envelope: SecretEnvelope = serde_json::from_slice(&bytes)
            .map_err(|_| "密钥账号串格式损坏，请重新填写".to_string())?;
        let plaintext = decrypt_secret(&envelope, &self.master_key)
            .map_err(|_| "密钥账号串无法解密，请检查本地密钥文件（local-profile.key）或重新填写".to_string())?;
        String::from_utf8(plaintext).map_err(|_| "密钥账号串编码无效，请重新填写".to_string())
    }

    /// 只保存时新账号限手动登录，已有账号保留自动重授权设置和失败记录
    pub(crate) fn save_batch(&self, items: &[BatchItem], now_ms: i64) -> Result<(), String> {
        let transaction = self.conn.unchecked_transaction().map_err(display_err)?;
        for item in items {
            self.write_credential(&item.parsed, &item.text, now_ms, false)?;
        }
        transaction.commit().map_err(display_err)
    }

    /// 加密写入或更新单条密钥账号串，并重置历史失败状态
    pub(crate) fn upsert(&self, text: &str, now_ms: i64) -> Result<UpsertSecretResult, String> {
        let parsed = parse_credential(text)?;
        let created = !self.has(&parsed.email)?;
        self.write_credential(&parsed, text, now_ms, true)?;
        Ok(UpsertSecretResult {
            email: parsed.email,
            created,
            has_pickup_url: !parsed.pickup_url.is_empty(),
        })
    }

    /// 仅登录流程允许重新启用自动重授权并重置历史失败状态
    fn write_credential(
        &self,
        parsed: &ParsedCredential,
        text: &str,
        now_ms: i64,
        enable: bool,
    ) -> Result<(), String> {
        let envelope = encrypt_secret(text.as_bytes(), &self.master_key)?;
        let encrypted_blob = serde_json::to_vec(&envelope).map_err(display_err)?;
        self.conn
            .prepare_cached(
                "INSERT INTO auto_login_accounts(
                    email, value, enabled, has_pickup_url, created_at, updated_at
                 )
                 VALUES(?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT(email) DO UPDATE SET
                    value = excluded.value,
                    has_pickup_url = excluded.has_pickup_url,
                    updated_at = excluded.updated_at,
                    enabled = iif(excluded.enabled, 1, enabled),
                    last_error = iif(excluded.enabled, NULL, last_error),
                    last_error_code = iif(excluded.enabled, NULL, last_error_code),
                    fail_count = iif(excluded.enabled, 0, fail_count),
                    next_attempt_at = iif(excluded.enabled, NULL, next_attempt_at),
                    last_screenshot_path = iif(excluded.enabled, NULL, last_screenshot_path)",
            )
            .map_err(display_err)?
            .execute(params![
                &parsed.email,
                encrypted_blob,
                enable,
                !parsed.pickup_url.is_empty(),
                now_ms
            ])
            .map_err(display_err)?;
        Ok(())
    }

    /// 更新已存密钥串的接码网址
    pub(crate) fn update_pickup_url(
        &self,
        email: &str,
        pickup_url: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        let existing = self.get(email)?;
        let updated = with_pickup_url(&existing, pickup_url)?;
        self.upsert(&updated, now_ms)?;
        Ok(())
    }

    /// 删除已存密钥串
    pub(crate) fn remove(&self, email: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM auto_login_accounts WHERE email = ?1",
                params![email.trim()],
            )
            .map_err(display_err)?;
        Ok(())
    }

    /// 启用或停用自动重授权；重新启用时清空连续失败计数和错误
    pub(crate) fn set_enabled(&self, email: &str, enabled: bool) -> Result<(), String> {
        let key = email.trim();
        if enabled {
            self.conn
                .execute(
                    "UPDATE auto_login_accounts
                     SET enabled = 1, fail_count = 0, last_error = NULL, last_error_code = NULL,
                         next_attempt_at = NULL, last_screenshot_path = NULL
                     WHERE email = ?1",
                    params![key],
                )
                .map_err(display_err)?;
        } else {
            self.conn
                .execute(
                    "UPDATE auto_login_accounts
                     SET enabled = 0, next_attempt_at = NULL
                     WHERE email = ?1",
                    params![key],
                )
                .map_err(display_err)?;
        }
        Ok(())
    }

    /// 记录成功并返回该邮箱是否没有历史成功记录。未保存密钥时由账号库判定是否首次登录。
    pub(crate) fn record_success(
        &self,
        email: &str,
        profile_id: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, String> {
        let transaction = self.conn.unchecked_transaction().map_err(display_err)?;
        let first_login = transaction
            .query_row(
                "SELECT NOT EXISTS (
                    SELECT 1 FROM auto_login_accounts
                    WHERE email = ?1 AND (last_login_at IS NOT NULL OR profile_id IS NOT NULL)
                 )",
                params![email.trim()],
                |row| row.get::<_, bool>(0),
            )
            .map_err(display_err)?;
        transaction
            .execute(
                "UPDATE auto_login_accounts
                 SET profile_id = COALESCE(?1, profile_id),
                     last_login_at = ?2,
                     last_error = NULL,
                     last_error_code = NULL,
                     fail_count = 0,
                     next_attempt_at = NULL,
                     last_screenshot_path = NULL,
                     updated_at = ?2
                 WHERE email = ?3",
                params![profile_id, now_ms, email.trim()],
            )
            .map_err(display_err)?;
        transaction.commit().map_err(display_err)?;
        Ok(first_login)
    }

    /// 记录登录失败、可选错误截图路径并计算指数退避时间；封禁账号自动停用
    pub(crate) fn record_failure(
        &self,
        email: &str,
        code: &str,
        message: &str,
        screenshot_path: Option<&str>,
        now_ms: i64,
        cooldown_ms: i64,
    ) -> Result<(), String> {
        let key = email.trim();
        let existing_fails: Option<i64> = self
            .conn
            .query_row(
                "SELECT fail_count FROM auto_login_accounts WHERE email = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(display_err)?;
        let Some(prev_fails) = existing_fails else {
            return Ok(());
        };
        let fail_count = (prev_fails.max(0) + 1).min(20);
        let banned = code == "banned";
        let shift = (fail_count - 1).min(5) as u32;
        let max_delay_ms = 24 * 60 * 60 * 1000i64;
        let delay_ms = cooldown_ms
            .max(60_000)
            .saturating_mul(1i64 << shift)
            .min(max_delay_ms);
        let next_attempt_at = if banned {
            None
        } else {
            Some(now_ms.saturating_add(delay_ms))
        };
        let truncated_msg: String = message.chars().take(500).collect();
        let clean_screenshot = screenshot_path
            .map(str::trim)
            .filter(|value| !value.is_empty());
        self.conn
            .execute(
                "UPDATE auto_login_accounts
                 SET last_error = ?1,
                     last_error_code = ?2,
                     fail_count = ?3,
                     next_attempt_at = ?4,
                     enabled = CASE WHEN ?5 = 1 THEN 0 ELSE enabled END,
                     last_screenshot_path = ?6,
                     updated_at = ?7
                 WHERE email = ?8",
                params![
                    truncated_msg,
                    code,
                    fail_count,
                    next_attempt_at,
                    if banned { 1 } else { 0 },
                    clean_screenshot,
                    now_ms,
                    key
                ],
            )
            .map_err(display_err)?;
        Ok(())
    }
}
