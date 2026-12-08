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
    AntigravityAccount, AntigravityActivityEvent, AntigravityCreditInfo, AntigravityModelQuota,
    AntigravityQuotaData, AntigravityQuotaErrorInfo, AntigravityQuotaSummaryGroup,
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

fn apply_token_to_account(acc: &mut AntigravityAccount, token: AntigravityTokenData) {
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
}

/// 生成模型配额的实质比较键：满额（`percentage >= 100`）时忽略滑动窗口 `reset_time` 平移，
/// 非满额（`percentage < 100`）时保留 `reset_time` 参与比较。
fn model_sort_key(
    model: &AntigravityModelQuota,
) -> (&str, Option<&str>, Option<bool>, i32, &str) {
    let reset_time = if model.percentage < 100 {
        model.reset_time.as_str()
    } else {
        ""
    };
    (
        model.name.as_str(),
        model.display_name.as_deref(),
        model.summary_exhausted,
        model.percentage,
        reset_time,
    )
}

fn models_materially_equal(a: &[AntigravityModelQuota], b: &[AntigravityModelQuota]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut lhs: Vec<&AntigravityModelQuota> = a.iter().collect();
    let mut rhs: Vec<&AntigravityModelQuota> = b.iter().collect();
    lhs.sort_by(|l, r| model_sort_key(l).cmp(&model_sort_key(r)));
    rhs.sort_by(|l, r| model_sort_key(l).cmp(&model_sort_key(r)));
    lhs.iter()
        .zip(rhs.iter())
        .all(|(l, r)| model_sort_key(l) == model_sort_key(r))
}

fn credit_sort_key(credit: &AntigravityCreditInfo) -> (&str, Option<&str>, Option<&str>) {
    (
        credit.credit_type.as_str(),
        credit.credit_amount.as_deref(),
        credit.minimum_credit_amount_for_usage.as_deref(),
    )
}

fn credits_materially_equal(a: &[AntigravityCreditInfo], b: &[AntigravityCreditInfo]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut lhs: Vec<&AntigravityCreditInfo> = a.iter().collect();
    let mut rhs: Vec<&AntigravityCreditInfo> = b.iter().collect();
    lhs.sort_by(|l, r| credit_sort_key(l).cmp(&credit_sort_key(r)));
    rhs.sort_by(|l, r| credit_sort_key(l).cmp(&credit_sort_key(r)));
    lhs.iter()
        .zip(rhs.iter())
        .all(|(l, r)| credit_sort_key(l) == credit_sort_key(r))
}

fn summary_groups_materially_equal(
    a: &Option<Vec<AntigravityQuotaSummaryGroup>>,
    b: &Option<Vec<AntigravityQuotaSummaryGroup>>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(lhs), Some(rhs)) => {
            lhs.len() == rhs.len()
                && lhs.iter().zip(rhs.iter()).all(|(g1, g2)| {
                    g1.id == g2.id
                        && g1.name == g2.name
                        && g1.models == g2.models
                        && g1.windows.len() == g2.windows.len()
                        && g1.windows.iter().zip(g2.windows.iter()).all(|(w1, w2)| {
                            w1.id == w2.id
                                && w1.period == w2.period
                                && w1.percentage == w2.percentage
                        })
                })
        }
        _ => false,
    }
}

fn quota_materially_equal(
    a: &Option<AntigravityQuotaData>,
    b: &Option<AntigravityQuotaData>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(lhs), Some(rhs)) => {
            lhs.is_forbidden == rhs.is_forbidden
                && lhs.subscription_tier == rhs.subscription_tier
                && lhs.tier_id == rhs.tier_id
                && lhs.is_gcp_tos == rhs.is_gcp_tos
                && lhs.project_id == rhs.project_id
                && lhs.quota_summary_stale == rhs.quota_summary_stale
                && models_materially_equal(&lhs.models, &rhs.models)
                && credits_materially_equal(&lhs.credits, &rhs.credits)
                && summary_groups_materially_equal(
                    &lhs.quota_summary_groups,
                    &rhs.quota_summary_groups,
                )
        }
        _ => false,
    }
}

fn quota_error_materially_equal(
    a: &Option<AntigravityQuotaErrorInfo>,
    b: &Option<AntigravityQuotaErrorInfo>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(lhs), Some(rhs)) => {
            lhs.code == rhs.code
                && lhs.message == rhs.message
                && lhs.reason == rhs.reason
                && lhs.validation_url == rhs.validation_url
        }
        _ => false,
    }
}

fn account_quota_state_changed(
    before: &AntigravityAccount,
    after: &AntigravityAccount,
) -> bool {
    !quota_materially_equal(&before.quota, &after.quota)
        || !quota_error_materially_equal(&before.quota_error, &after.quota_error)
        || before.disabled != after.disabled
        || before.disabled_reason != after.disabled_reason
        || before.token.project_id != after.token.project_id
}

fn token_materially_changed(
    before: &AntigravityTokenData,
    after: &AntigravityTokenData,
) -> bool {
    before.access_token != after.access_token
        || before.refresh_token != after.refresh_token
        || before.expires_in != after.expires_in
        || before.expiry_timestamp != after.expiry_timestamp
        || before.token_type != after.token_type
        || before.email != after.email
        || before.project_id != after.project_id
        || before.is_gcp_tos != after.is_gcp_tos
        || before.oauth_client_key != after.oauth_client_key
        || before.id_token != after.id_token
        || before.session_id != after.session_id
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QuotaRefreshApplyOutcome {
    should_persist: bool,
    quota_changed: bool,
}

fn apply_quota_refresh_to_account(
    acc: &mut AntigravityAccount,
    refreshed_token: Option<AntigravityTokenData>,
    quota: Option<AntigravityQuotaData>,
    quota_error: Option<AntigravityQuotaErrorInfo>,
    disabled_reason: Option<String>,
    force_persist: bool,
    now: i64,
) -> QuotaRefreshApplyOutcome {
    let mut candidate = acc.clone();
    if let Some(new_token) = refreshed_token {
        apply_token_to_account(&mut candidate, new_token);
    }

    if let Some(mut next_quota) = quota {
        // 如果新返回没有 models 但原有配额有，保留原有 models 避免短暂空白
        if next_quota.models.is_empty() {
            if let Some(existing) = candidate.quota.as_ref().filter(|q| !q.models.is_empty()) {
                next_quota.models = existing.models.clone();
                next_quota.quota_summary_stale = true;
                next_quota.quota_summary_groups = existing.quota_summary_groups.clone();
            }
        }
        if let Some(pid) = next_quota.project_id.clone() {
            candidate.token.project_id = Some(pid);
        }
        candidate.update_quota(next_quota);
        candidate.usage_updated_at = Some(now);
    }

    candidate.quota_error = quota_error;
    if let Some(reason) = disabled_reason {
        let same_reason = acc.disabled && acc.disabled_reason.as_deref() == Some(reason.as_str());
        candidate.disabled = true;
        candidate.disabled_reason = Some(reason);
        candidate.disabled_at = if same_reason {
            acc.disabled_at.or(Some(now))
        } else {
            Some(now)
        };
    } else if candidate.quota_error.is_none() {
        candidate.disabled = false;
        candidate.disabled_reason = None;
        candidate.disabled_at = None;
    }

    let quota_changed = account_quota_state_changed(acc, &candidate);
    let token_changed = token_materially_changed(&acc.token, &candidate.token);

    if force_persist || quota_changed {
        *acc = candidate;
        QuotaRefreshApplyOutcome {
            should_persist: true,
            quota_changed,
        }
    } else if token_changed {
        // 仅 OAuth 凭据续期、配额与账号状态无实质变化：落盘新 token，避免无意义覆写配额时间戳
        acc.token = candidate.token;
        QuotaRefreshApplyOutcome {
            should_persist: true,
            quota_changed: false,
        }
    } else {
        QuotaRefreshApplyOutcome {
            should_persist: false,
            quota_changed: false,
        }
    }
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
    apply_token_to_account(acc, token);
    let updated = acc.clone();
    save_doc_unlocked(&doc)?;
    Ok(updated)
}

/// 合并应用单次配额刷新结果（含可选新 token）；`force_persist` 为 `false` 且无实质变化时跳过写盘与 `.bak` 覆盖。
/// 返回 `(最新账号, 配额或状态是否发生实质变化)`。
pub fn apply_account_quota_refresh(
    account_id: &str,
    refreshed_token: Option<AntigravityTokenData>,
    quota: Option<AntigravityQuotaData>,
    quota_error: Option<AntigravityQuotaErrorInfo>,
    disabled_reason: Option<String>,
    force_persist: bool,
) -> Result<(AntigravityAccount, bool), String> {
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
    let outcome = apply_quota_refresh_to_account(
        acc,
        refreshed_token,
        quota,
        quota_error,
        disabled_reason,
        force_persist,
        now,
    );
    let updated = acc.clone();
    if outcome.should_persist {
        save_doc_unlocked(&doc)?;
    }
    Ok((updated, outcome.quota_changed))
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

    fn sample_token(access: &str, expiry: i64) -> AntigravityTokenData {
        AntigravityTokenData {
            access_token: access.to_string(),
            refresh_token: "1//0g-refresh".to_string(),
            expires_in: 3600,
            expiry_timestamp: expiry,
            token_type: "Bearer".to_string(),
            email: Some("user@example.com".to_string()),
            project_id: Some("proj-a".to_string()),
            is_gcp_tos: Some(false),
            oauth_client_key: None,
            id_token: None,
            session_id: None,
        }
    }

    fn sample_quota(
        models: Vec<(&str, i32, &str)>,
        last_updated: i64,
        tier: Option<&str>,
    ) -> AntigravityQuotaData {
        let mut q = AntigravityQuotaData::new();
        q.last_updated = last_updated;
        q.subscription_tier = tier.map(str::to_string);
        q.project_id = Some("proj-a".to_string());
        q.is_gcp_tos = Some(false);
        for (name, pct, reset) in models {
            q.add_model(name.to_string(), None, pct, reset.to_string());
        }
        q
    }

    #[test]
    fn background_refresh_skips_persist_for_full_quota_sliding_reset_and_reordered_models() {
        let mut acc = AntigravityAccount::new(
            "ag_1".to_string(),
            "user@example.com".to_string(),
            sample_token("ya29.old", 2_000_000_000),
        );
        acc.quota = Some(sample_quota(
            vec![
                ("gemini-2.5-pro", 100, "2026-12-08T05:00:00Z"),
                ("claude-sonnet-4", 100, "2026-12-08T05:00:00Z"),
            ],
            1000,
            Some("PRO"),
        ));
        acc.usage_updated_at = Some(1000);

        // 满额 100% 仅滑动窗口 reset_time 平移 + 模型顺序变化 + last_updated 推进
        let next = sample_quota(
            vec![
                ("claude-sonnet-4", 100, "2026-12-08T05:15:00Z"),
                ("gemini-2.5-pro", 100, "2026-12-08T05:15:00Z"),
            ],
            1900,
            Some("PRO"),
        );

        let bg = apply_quota_refresh_to_account(&mut acc, None, Some(next.clone()), None, None, false, 1900);
        assert_eq!(
            bg,
            QuotaRefreshApplyOutcome {
                should_persist: false,
                quota_changed: false,
            }
        );
        assert_eq!(acc.quota.as_ref().map(|q| q.last_updated), Some(1000));
        assert_eq!(acc.usage_updated_at, Some(1000));

        // 手动刷新仍强制写盘并更新 last_updated / usage_updated_at
        let manual = apply_quota_refresh_to_account(&mut acc, None, Some(next), None, None, true, 1900);
        assert_eq!(
            manual,
            QuotaRefreshApplyOutcome {
                should_persist: true,
                quota_changed: false,
            }
        );
        assert_eq!(acc.quota.as_ref().map(|q| q.last_updated), Some(1900));
        assert_eq!(acc.usage_updated_at, Some(1900));
    }

    #[test]
    fn background_refresh_detects_non_full_reset_time_and_percentage_changes() {
        let mut acc = AntigravityAccount::new(
            "ag_1".to_string(),
            "user@example.com".to_string(),
            sample_token("ya29.old", 2_000_000_000),
        );
        acc.quota = Some(sample_quota(
            vec![("claude-sonnet-4", 80, "2026-12-08T05:00:00Z")],
            1000,
            Some("PRO"),
        ));

        // 非满额模型 reset_time 变化属于实质变化
        let reset_shifted = sample_quota(
            vec![("claude-sonnet-4", 80, "2026-12-08T06:00:00Z")],
            1900,
            Some("PRO"),
        );
        let outcome = apply_quota_refresh_to_account(
            &mut acc,
            None,
            Some(reset_shifted),
            None,
            None,
            false,
            1900,
        );
        assert_eq!(
            outcome,
            QuotaRefreshApplyOutcome {
                should_persist: true,
                quota_changed: true,
            }
        );
        assert_eq!(
            acc.quota.as_ref().unwrap().models[0].reset_time,
            "2026-12-08T06:00:00Z"
        );

        // 百分比变化属于实质变化
        let pct_changed = sample_quota(
            vec![("claude-sonnet-4", 60, "2026-12-08T06:00:00Z")],
            2800,
            Some("PRO"),
        );
        let outcome2 = apply_quota_refresh_to_account(
            &mut acc,
            None,
            Some(pct_changed),
            None,
            None,
            false,
            2800,
        );
        assert_eq!(
            outcome2,
            QuotaRefreshApplyOutcome {
                should_persist: true,
                quota_changed: true,
            }
        );
        assert_eq!(acc.quota.as_ref().unwrap().models[0].percentage, 60);
    }

    #[test]
    fn background_refresh_persists_token_renewal_without_marking_quota_changed() {
        let mut acc = AntigravityAccount::new(
            "ag_1".to_string(),
            "user@example.com".to_string(),
            sample_token("ya29.old", 2_000_000_000),
        );
        acc.quota = Some(sample_quota(
            vec![("claude-sonnet-4", 100, "2026-12-08T05:00:00Z")],
            1000,
            Some("PRO"),
        ));

        let next = sample_quota(
            vec![("claude-sonnet-4", 100, "2026-12-08T06:00:00Z")],
            4600,
            Some("PRO"),
        );
        let outcome = apply_quota_refresh_to_account(
            &mut acc,
            Some(sample_token("ya29.new", 2_000_003_600)),
            Some(next),
            None,
            None,
            false,
            4600,
        );
        assert_eq!(
            outcome,
            QuotaRefreshApplyOutcome {
                should_persist: true,
                quota_changed: false,
            }
        );
        assert_eq!(acc.token.access_token, "ya29.new");
        assert_eq!(acc.quota.as_ref().map(|q| q.last_updated), Some(1000));
    }

    #[test]
    fn background_refresh_detects_invalid_grant_recovery_and_skips_identical_error() {
        let mut acc = AntigravityAccount::new(
            "ag_1".to_string(),
            "user@example.com".to_string(),
            sample_token("ya29.old", 2_000_000_000),
        );
        let err1 = AntigravityQuotaErrorInfo {
            code: Some(403),
            message: "Verify your account".to_string(),
            reason: Some("VALIDATION_REQUIRED".to_string()),
            validation_url: Some("https://example.com/verify".to_string()),
            timestamp: 1000,
        };
        let first = apply_quota_refresh_to_account(
            &mut acc,
            None,
            None,
            Some(err1.clone()),
            Some("verification_required".to_string()),
            false,
            1000,
        );
        assert!(first.should_persist && first.quota_changed);

        // 相同错误仅 timestamp 变化时跳过写盘
        let mut err2 = err1;
        err2.timestamp = 1900;
        let dup = apply_quota_refresh_to_account(
            &mut acc,
            None,
            None,
            Some(err2),
            Some("verification_required".to_string()),
            false,
            1900,
        );
        assert_eq!(
            dup,
            QuotaRefreshApplyOutcome {
                should_persist: false,
                quota_changed: false,
            }
        );

        // 从 invalid_grant 禁用状态通过 token 刷新恢复属于实质状态变化
        acc.disabled = true;
        acc.disabled_reason = Some("invalid_grant: expired".to_string());
        acc.quota_error = None;
        let recovered = apply_quota_refresh_to_account(
            &mut acc,
            Some(sample_token("ya29.fresh", 2_000_003_600)),
            None,
            None,
            None,
            false,
            2800,
        );
        assert!(recovered.should_persist && recovered.quota_changed);
        assert!(!acc.disabled);
        assert!(acc.disabled_reason.is_none());
    }
}
