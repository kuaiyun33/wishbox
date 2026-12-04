//! Antigravity 账号持久化存储与 Cockpit Tools 只读迁移导入。
//!
//! 账号数据保存在本应用独立数据目录（`app_data_dir/antigravity/accounts.json`，权限 0600，原子写盘）。
//! 读取 `~/.cockpit_tools` 时严格只读，绝不修改原 Cockpit Tools 数据。

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::{Engine as _, engine::general_purpose};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use super::models::{
    AntigravityAccount, AntigravityActivityEvent, AntigravityQuotaData, AntigravityQuotaErrorInfo,
    AntigravitySettings, AntigravityTokenData,
};

const STORE_FILE: &str = "accounts.json";
const SETTINGS_FILE: &str = "settings.json";
const EVENTS_FILE: &str = "events.json";
const MAX_EVENTS: usize = 100;
const COCKPIT_KEY_FILE: &str = "secure-account-storage.key";
const COCKPIT_LEGACY_KEY_FILE: &str = "account-token.key";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoreDocument {
    version: u32,
    current_account_id: Option<String>,
    accounts: Vec<AntigravityAccount>,
}

static STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn store_mutex() -> &'static Mutex<()> {
    STORE_LOCK.get_or_init(|| Mutex::new(()))
}

fn store_path() -> Result<PathBuf, String> {
    Ok(super::data_dir()?.join(STORE_FILE))
}

/// 原子写入私密文件（Unix 下权限设为 0600）
pub fn write_private_string_atomic(dest: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录失败 ({}): {e}", parent.display()))?;
    }
    let file_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("data");
    let tmp = dest.with_file_name(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_subsec_nanos()
    ));

    let write_res = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .mode(0o600)
                .open(&tmp)?
        };
        #[cfg(not(unix))]
        let mut file = File::create(&tmp)?;

        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        if fs::rename(&tmp, dest).is_err() {
            let _ = fs::remove_file(dest);
            fs::rename(&tmp, dest)?;
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入文件失败 ({}): {err}", dest.display()));
    }
    Ok(())
}

fn load_doc_unlocked() -> Result<StoreDocument, String> {
    let path = store_path()?;
    if !path.is_file() {
        return Ok(StoreDocument {
            version: 1,
            current_account_id: None,
            accounts: Vec::new(),
        });
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("读取 Antigravity 账号库失败: {e}"))?;
    match serde_json::from_str::<StoreDocument>(&raw) {
        Ok(doc) => Ok(doc),
        Err(primary_err) => {
            let bak = path.with_extension("json.bak");
            if let Ok(bak_raw) = fs::read_to_string(&bak) {
                if let Ok(doc) = serde_json::from_str::<StoreDocument>(&bak_raw) {
                    return Ok(doc);
                }
            }
            Err(format!("解析 Antigravity 账号库失败: {primary_err}"))
        }
    }
}

fn save_doc_unlocked(doc: &StoreDocument) -> Result<(), String> {
    let path = store_path()?;
    if path.is_file() {
        if let Ok(existing) = fs::read_to_string(&path) {
            let bak = path.with_extension("json.bak");
            let _ = write_private_string_atomic(&bak, &existing);
        }
    }
    let content = serde_json::to_string_pretty(doc)
        .map_err(|e| format!("序列化 Antigravity 账号库失败: {e}"))?;
    write_private_string_atomic(&path, &content)
}

/// 生成基于邮箱的稳定账号 ID
pub fn build_account_id(email: &str) -> String {
    let normalized = email.trim().to_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("ag_{hex}")
}

pub fn list_accounts_and_current() -> Result<(Vec<AntigravityAccount>, Option<String>), String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let doc = load_doc_unlocked()?;
    Ok((doc.accounts, doc.current_account_id))
}

pub fn get_account(account_id: &str) -> Result<AntigravityAccount, String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let doc = load_doc_unlocked()?;
    doc.accounts
        .into_iter()
        .find(|a| a.id == account_id)
        .ok_or_else(|| format!("找不到 Antigravity 账号: {account_id}"))
}

pub fn upsert_account(
    email: String,
    name: Option<String>,
    token: AntigravityTokenData,
) -> Result<AntigravityAccount, String> {
    let email = email.trim().to_string();
    if email.is_empty() {
        return Err("账号邮箱不能为空".to_string());
    }
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let mut doc = load_doc_unlocked()?;
    let now = chrono::Utc::now().timestamp();

    let existing_idx = doc.accounts.iter().position(|acc| {
        (!token.refresh_token.trim().is_empty()
            && acc.token.refresh_token.trim() == token.refresh_token.trim())
            || acc.email.trim().eq_ignore_ascii_case(&email)
    });

    let result_account = if let Some(idx) = existing_idx {
        let acc = &mut doc.accounts[idx];
        let mut next_token = token;
        if next_token.project_id.is_none() {
            next_token.project_id = acc.token.project_id.clone();
        }
        if next_token.session_id.is_none() {
            next_token.session_id = acc.token.session_id.clone();
        }
        if next_token.is_gcp_tos.is_none() {
            next_token.is_gcp_tos = acc.token.is_gcp_tos;
        }
        acc.email = email;
        if name.as_ref().is_some_and(|n| !n.trim().is_empty()) {
            acc.name = name;
        }
        acc.token = next_token;
        acc.disabled = false;
        acc.disabled_reason = None;
        acc.disabled_at = None;
        acc.quota_error = None;
        acc.last_used = now;
        acc.clone()
    } else {
        let mut acc = AntigravityAccount::new(build_account_id(&email), email, token);
        if name.as_ref().is_some_and(|n| !n.trim().is_empty()) {
            acc.name = name;
        }
        let cloned = acc.clone();
        doc.accounts.push(acc);
        if doc.current_account_id.is_none() {
            doc.current_account_id = Some(cloned.id.clone());
        }
        cloned
    };

    save_doc_unlocked(&doc)?;
    Ok(result_account)
}

/// 合并完整导入的账号（保留原有配额、标签、备注等元数据）
pub fn upsert_imported_account(incoming: AntigravityAccount) -> Result<AntigravityAccount, String> {
    let email = incoming.email.trim().to_string();
    if email.is_empty() {
        return Err("导入账号缺少邮箱".to_string());
    }
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let mut doc = load_doc_unlocked()?;

    let existing_idx = doc.accounts.iter().position(|acc| {
        acc.id == incoming.id
            || (!incoming.token.refresh_token.trim().is_empty()
                && acc.token.refresh_token.trim() == incoming.token.refresh_token.trim())
            || acc.email.trim().eq_ignore_ascii_case(&email)
    });

    let saved = if let Some(idx) = existing_idx {
        let acc = &mut doc.accounts[idx];
        acc.email = email;
        if incoming.name.is_some() {
            acc.name = incoming.name;
        }
        if !incoming.token.refresh_token.trim().is_empty() {
            acc.token = incoming.token;
        }
        if acc.quota.is_none() && incoming.quota.is_some() {
            acc.quota = incoming.quota;
        }
        if acc.notes.is_none() && incoming.notes.is_some() {
            acc.notes = incoming.notes;
        }
        if acc.tags.is_empty() && !incoming.tags.is_empty() {
            acc.tags = incoming.tags;
        }
        acc.clone()
    } else {
        let mut acc = incoming;
        if acc.id.trim().is_empty() {
            acc.id = build_account_id(&email);
        }
        let cloned = acc.clone();
        doc.accounts.push(acc);
        if doc.current_account_id.is_none() {
            doc.current_account_id = Some(cloned.id.clone());
        }
        cloned
    };

    save_doc_unlocked(&doc)?;
    Ok(saved)
}

pub fn update_account_token(
    account_id: &str,
    token: AntigravityTokenData,
) -> Result<AntigravityAccount, String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let mut doc = load_doc_unlocked()?;
    let acc = doc
        .accounts
        .iter_mut()
        .find(|a| a.id == account_id)
        .ok_or_else(|| format!("找不到 Antigravity 账号: {account_id}"))?;
    acc.token = token;
    if acc.disabled
        && acc
            .disabled_reason
            .as_deref()
            .is_some_and(|r| r.starts_with("invalid_grant"))
    {
        acc.disabled = false;
        acc.disabled_reason = None;
        acc.disabled_at = None;
    }
    let updated = acc.clone();
    save_doc_unlocked(&doc)?;
    Ok(updated)
}

pub fn update_account_quota_result(
    account_id: &str,
    quota: Option<AntigravityQuotaData>,
    quota_error: Option<AntigravityQuotaErrorInfo>,
    disabled_reason: Option<String>,
) -> Result<AntigravityAccount, String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let mut doc = load_doc_unlocked()?;
    let acc = doc
        .accounts
        .iter_mut()
        .find(|a| a.id == account_id)
        .ok_or_else(|| format!("找不到 Antigravity 账号: {account_id}"))?;
    let now = chrono::Utc::now().timestamp();

    if let Some(mut next_quota) = quota {
        // 如果新返回没有 models 但原有配额有，保留原有 models 避免短暂空白
        if next_quota.models.is_empty() {
            if let Some(existing) = acc.quota.as_ref().filter(|q| !q.models.is_empty()) {
                next_quota.models = existing.models.clone();
                next_quota.quota_summary_stale = true;
                next_quota.quota_summary_groups = existing.quota_summary_groups.clone();
            }
        }
        if let Some(pid) = next_quota.project_id.clone() {
            acc.token.project_id = Some(pid);
        }
        acc.update_quota(next_quota);
        acc.usage_updated_at = Some(now);
    }

    acc.quota_error = quota_error;
    if let Some(reason) = disabled_reason {
        acc.disabled = true;
        acc.disabled_reason = Some(reason);
        acc.disabled_at = Some(now);
    } else if acc.quota_error.is_none() {
        acc.disabled = false;
        acc.disabled_reason = None;
        acc.disabled_at = None;
    }

    let updated = acc.clone();
    save_doc_unlocked(&doc)?;
    Ok(updated)
}

pub fn update_account_meta(
    account_id: &str,
    name: Option<String>,
    notes: Option<String>,
    tags: Option<Vec<String>>,
) -> Result<AntigravityAccount, String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let mut doc = load_doc_unlocked()?;
    let acc = doc
        .accounts
        .iter_mut()
        .find(|a| a.id == account_id)
        .ok_or_else(|| format!("找不到 Antigravity 账号: {account_id}"))?;

    if let Some(name) = name {
        let trimmed = name.trim().to_string();
        acc.name = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
    }
    if let Some(notes) = notes {
        let trimmed = notes.trim().to_string();
        acc.notes = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
    }
    if let Some(raw_tags) = tags {
        let mut normalized = Vec::new();
        let mut seen = HashSet::new();
        for tag in raw_tags {
            let trimmed = tag.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if seen.insert(lower.clone()) && normalized.len() < 10 {
                normalized.push(lower);
            }
        }
        acc.tags = normalized;
    }

    let updated = acc.clone();
    save_doc_unlocked(&doc)?;
    Ok(updated)
}

pub fn commit_switched_account(account_id: &str) -> Result<AntigravityAccount, String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let mut doc = load_doc_unlocked()?;
    let now = chrono::Utc::now().timestamp();
    let acc = doc
        .accounts
        .iter_mut()
        .find(|a| a.id == account_id)
        .ok_or_else(|| format!("找不到 Antigravity 账号: {account_id}"))?;
    acc.last_used = now;
    acc.last_switched_at = Some(now);
    let updated = acc.clone();
    doc.current_account_id = Some(account_id.to_string());
    save_doc_unlocked(&doc)?;
    Ok(updated)
}

pub fn delete_accounts(account_ids: &[String]) -> Result<(), String> {
    if account_ids.is_empty() {
        return Ok(());
    }
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let mut doc = load_doc_unlocked()?;
    let remove_set: HashSet<&str> = account_ids.iter().map(String::as_str).collect();
    doc.accounts.retain(|a| !remove_set.contains(a.id.as_str()));
    if doc
        .current_account_id
        .as_deref()
        .is_some_and(|id| remove_set.contains(id))
    {
        doc.current_account_id = doc.accounts.first().map(|a| a.id.clone());
    }
    save_doc_unlocked(&doc)
}

pub fn export_accounts_json(account_ids: &[String]) -> Result<String, String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "Antigravity 账号库锁已损坏".to_string())?;
    let doc = load_doc_unlocked()?;
    let filter: HashSet<&str> = account_ids.iter().map(String::as_str).collect();
    let list: Vec<Value> = doc
        .accounts
        .iter()
        .filter(|a| filter.is_empty() || filter.contains(a.id.as_str()))
        .map(|a| {
            serde_json::json!({
                "email": a.email,
                "name": a.name,
                "refresh_token": a.token.refresh_token,
                "tags": a.tags,
                "notes": a.notes,
            })
        })
        .collect();
    serde_json::to_string_pretty(&list).map_err(|e| format!("序列化导出 JSON 失败: {e}"))
}

// ---------- Cockpit Tools (~/.cockpit_tools) 只读探测与解密导入 ----------

fn cockpit_data_roots() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for name in [".cockpit_tools", ".antigravity_cockpit"] {
        let path = home.join(name);
        if path.is_dir() {
            roots.push(path);
        }
    }
    roots
}

/// 统计本机 Cockpit Tools 中存在的 Antigravity 账号数量（只读，不解密）
pub fn detect_cockpit_tools_accounts() -> (bool, usize) {
    for root in cockpit_data_roots() {
        let accounts_dir = root.join("accounts");
        if !accounts_dir.is_dir() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(&accounts_dir) {
            let count = entries
                .flatten()
                .filter(|entry| {
                    let path = entry.path();
                    path.is_file()
                        && path.extension().and_then(|e| e.to_str()) == Some("json")
                        && !path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("")
                            .starts_with('.')
                })
                .count();
            if count > 0 {
                return (true, count);
            }
        }
    }
    (false, 0)
}

#[derive(Deserialize)]
struct CockpitSecureEnvelope {
    version: u32,
    algorithm: String,
    nonce: String,
    ciphertext: String,
}

#[derive(Deserialize)]
struct CockpitLegacyTokenEnvelope {
    version: u32,
    nonce: String,
    ciphertext: String,
}

fn read_aes_key(path: &Path) -> Result<[u8; 32], String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("读取密钥文件失败: {e}"))?;
    let bytes = general_purpose::STANDARD
        .decode(raw.trim())
        .map_err(|e| format!("解码密钥失败: {e}"))?;
    bytes.try_into().map_err(|_| "密钥长度无效".to_string())
}

fn decrypt_aes_gcm_json(
    key: &[u8; 32],
    nonce_b64: &str,
    ciphertext_b64: &str,
) -> Result<Value, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("初始化解密器失败: {e}"))?;
    let nonce_bytes = general_purpose::STANDARD
        .decode(nonce_b64.trim())
        .map_err(|e| format!("解码 nonce 失败: {e}"))?;
    if nonce_bytes.len() != 12 {
        return Err("nonce 长度无效".to_string());
    }
    let ciphertext = general_purpose::STANDARD
        .decode(ciphertext_b64.trim())
        .map_err(|e| format!("解码密文失败: {e}"))?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
        .map_err(|e| format!("解密失败: {e:?}"))?;
    serde_json::from_slice::<Value>(&plaintext).map_err(|e| format!("解析明文 JSON 失败: {e}"))
}

fn decode_cockpit_account_file(root: &Path, path: &Path) -> Result<AntigravityAccount, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("读取文件失败: {e}"))?;
    let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut value: Value =
        serde_json::from_str(content).map_err(|e| format!("解析 JSON 失败: {e}"))?;

    if value.get("ciphertext").is_some() {
        let env: CockpitSecureEnvelope =
            serde_json::from_value(value).map_err(|e| format!("解析加密信封失败: {e}"))?;
        if env.version != 1 || env.algorithm != "AES-256-GCM" {
            return Err("不支持的 Cockpit 账号加密版本".to_string());
        }
        let key = read_aes_key(&root.join(COCKPIT_KEY_FILE))?;
        value = decrypt_aes_gcm_json(&key, &env.nonce, &env.ciphertext)?;
    } else if let Some(enc_val) = value
        .as_object_mut()
        .and_then(|m| m.remove("token_encrypted"))
    {
        if value.get("token").is_none() {
            let legacy: CockpitLegacyTokenEnvelope = serde_json::from_value(enc_val)
                .map_err(|e| format!("解析旧版加密 token 失败: {e}"))?;
            if legacy.version != 1 {
                return Err("不支持的旧版 token 加密版本".to_string());
            }
            let key = read_aes_key(&root.join(COCKPIT_LEGACY_KEY_FILE))?;
            let token_val = decrypt_aes_gcm_json(&key, &legacy.nonce, &legacy.ciphertext)?;
            if let Some(obj) = value.as_object_mut() {
                obj.insert("token".to_string(), token_val);
            }
        }
    }

    serde_json::from_value::<AntigravityAccount>(value)
        .map_err(|e| format!("转换 Antigravity 账号结构失败: {e}"))
}

/// 从本机 Cockpit Tools（~/.cockpit_tools）只读导入全部 Antigravity 账号
pub fn import_accounts_from_cockpit_tools() -> Result<(Vec<AntigravityAccount>, Vec<String>), String>
{
    let roots = cockpit_data_roots();
    if roots.is_empty() {
        return Err("未在本机找到 Cockpit Tools 数据目录 (~/.cockpit_tools)".to_string());
    }

    let mut imported = Vec::new();
    let mut failed = Vec::new();
    let mut preferred_current_email: Option<String> = None;

    for root in roots {
        // 读取 Cockpit Tools 的 current_account.json 作为默认当前账号提示
        if preferred_current_email.is_none() {
            if let Ok(raw) = fs::read_to_string(root.join("current_account.json")) {
                if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                    preferred_current_email = val
                        .get("email")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                }
            }
        }

        let accounts_dir = root.join("accounts");
        if !accounts_dir.is_dir() {
            continue;
        }
        let entries = fs::read_dir(&accounts_dir)
            .map_err(|e| format!("读取 Cockpit Tools 账号目录失败: {e}"))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown")
                .to_string();
            if name.starts_with('.') {
                continue;
            }
            match decode_cockpit_account_file(&root, &path) {
                Ok(mut account) => {
                    if account.token.refresh_token.trim().is_empty() {
                        failed.push(format!("{}: 缺少 refresh_token", account.email));
                        continue;
                    }
                    // 统一归一化 ID，保留原配额、标签与备注
                    account.id = build_account_id(&account.email);
                    match upsert_imported_account(account) {
                        Ok(saved) => imported.push(saved),
                        Err(err) => failed.push(format!("{name}: {err}")),
                    }
                }
                Err(err) => {
                    failed.push(format!("{name}: {err}"));
                }
            }
        }
        if !imported.is_empty() {
            break;
        }
    }

    if let Some(current_email) = preferred_current_email {
        if let Some(matched) = imported
            .iter()
            .find(|a| a.email.eq_ignore_ascii_case(&current_email))
        {
            let _ = commit_switched_account(&matched.id);
        }
    }

    if imported.is_empty() && failed.is_empty() {
        return Err("未在 Cockpit Tools 中找到可导入的 Antigravity 账号".to_string());
    }

    Ok((imported, failed))
}

// ---------- 设置与操作记录持久化 ----------

fn settings_path() -> Result<PathBuf, String> {
    Ok(super::data_dir()?.join(SETTINGS_FILE))
}

fn events_path() -> Result<PathBuf, String> {
    Ok(super::data_dir()?.join(EVENTS_FILE))
}

/// 读取 Antigravity 账号管理设置（文件缺失或损坏时回落默认值）
pub fn load_settings() -> AntigravitySettings {
    let Ok(path) = settings_path() else {
        return AntigravitySettings::default();
    };
    if !path.is_file() {
        return AntigravitySettings::default();
    }
    let Ok(raw) = fs::read_to_string(&path) else {
        return AntigravitySettings::default();
    };
    serde_json::from_str::<AntigravitySettings>(&raw)
        .map(AntigravitySettings::normalized)
        .unwrap_or_default()
}

/// 保存 Antigravity 账号管理设置（原子写盘）
pub fn save_settings(settings: AntigravitySettings) -> Result<AntigravitySettings, String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "设置存储锁异常".to_string())?;
    let normalized = settings.normalized();
    let path = settings_path()?;
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("序列化 Antigravity 设置失败: {e}"))?;
    write_private_string_atomic(&path, &json)?;
    Ok(normalized)
}

/// 读取最近操作记录（新到旧，最多 100 条）
pub fn list_events() -> Vec<AntigravityActivityEvent> {
    let Ok(path) = events_path() else {
        return Vec::new();
    };
    if !path.is_file() {
        return Vec::new();
    }
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<AntigravityActivityEvent>>(&raw).unwrap_or_default()
}

/// 追加一条操作记录（静默忽略写盘错误，不阻塞业务）
pub fn append_event(action: &str, summary: impl Into<String>, level: &str) {
    let Ok(_guard) = store_mutex().lock() else {
        return;
    };
    let Ok(path) = events_path() else {
        return;
    };
    let mut events = if path.is_file() {
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<AntigravityActivityEvent>>(&raw).ok())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    events.insert(
        0,
        AntigravityActivityEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp: chrono::Utc::now().timestamp(),
            action: action.to_string(),
            summary: summary.into(),
            level: level.to_string(),
        },
    );
    events.truncate(MAX_EVENTS);
    if let Ok(json) = serde_json::to_string_pretty(&events) {
        let _ = write_private_string_atomic(&path, &json);
    }
}

/// 清空操作记录
pub fn clear_events() -> Result<(), String> {
    let _guard = store_mutex()
        .lock()
        .map_err(|_| "操作记录锁异常".to_string())?;
    let path = events_path()?;
    write_private_string_atomic(&path, "[]")
}

/// 在系统文件管理器中打开指定目录
pub fn open_directory(path: &Path) -> Result<(), String> {
    if !path.exists() {
        fs::create_dir_all(path).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("打开目录失败: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .map_err(|e| format!("打开目录失败: {e}"))?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("打开目录失败: {e}"))?;
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypts_cockpit_tools_encrypted_account_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let key_bytes = [0x42u8; 32];
        fs::write(
            dir.path().join(COCKPIT_KEY_FILE),
            general_purpose::STANDARD.encode(key_bytes),
        )
        .expect("write key");

        let plain_account = serde_json::json!({
            "id": "old-id",
            "email": "tester@example.com",
            "name": "Tester",
            "tags": ["主力"],
            "token": {
                "access_token": "ya29.test",
                "refresh_token": "1//0gtest-refresh",
                "expires_in": 3600,
                "expiry_timestamp": 1900000000,
                "token_type": "Bearer"
            },
            "created_at": 1700000000,
            "last_used": 1700000100
        });
        let plain_bytes = serde_json::to_vec(&plain_account).expect("serialize");
        let cipher = Aes256Gcm::new_from_slice(&key_bytes).expect("cipher");
        let nonce_bytes = [7u8; 12];
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), plain_bytes.as_slice())
            .expect("encrypt");
        let wrapped = serde_json::json!({
            "version": 1,
            "kind": "antigravity_account",
            "algorithm": "AES-256-GCM",
            "nonce": general_purpose::STANDARD.encode(nonce_bytes),
            "ciphertext": general_purpose::STANDARD.encode(ciphertext),
        });
        let acc_path = dir.path().join("antigravity_tester.json");
        fs::write(&acc_path, serde_json::to_string(&wrapped).expect("wrap")).expect("write");

        let decoded = decode_cockpit_account_file(dir.path(), &acc_path).expect("decrypt");
        assert_eq!(decoded.email, "tester@example.com");
        assert_eq!(decoded.token.refresh_token, "1//0gtest-refresh");
        assert_eq!(decoded.tags, vec!["主力".to_string()]);
    }
}
