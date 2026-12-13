//! 发现并缓存 Codex 账号的可用模型目录。

use super::desktop_capsule::find_codex_desktop_app_path;
use super::gateway::{
    authenticate_codex_oauth_request, get_or_build_upstream_client, resolve_proxy_url,
};
use super::models::{CodexServiceCollection, ServiceApiKey};
use super::routing::{account_allows_model, scoped_account_ids_for_key};
use super::store::{load_collection, now_ms, service_data_dir};
use crate::accounts::{
    AccountProfile, decrypt_secret, load_master_key, load_store, write_private_file_atomic,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{Mutex, OnceLock, RwLock, RwLockReadGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

const CODEX_MODELS_URL: &str = "https://chatgpt.com/backend-api/codex/models";
const MINIMUM_CLIENT_VERSION: [u32; 3] = [0, 177, 1];
const CACHE_FILE: &str = "account-model-catalog.json";
const REFRESH_INTERVAL_MS: i64 = 30 * 60 * 1_000;
const FAILED_RETRY_INTERVAL_MS: i64 = 300_000;
const MAX_CATALOG_BYTES: u64 = 8 * 1024 * 1024;
const REFRESH_CONCURRENCY: usize = 6;

/// 单账号最近一次成功获取的模型目录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AccountModels {
    pub(crate) model_ids: Vec<String>,
    pub(crate) fetched_at: i64,
    #[serde(default)]
    pub(super) client_version: String,
    #[serde(default)]
    pub(super) model_details: Option<HashMap<String, Map<String, Value>>>,
}

impl AccountModels {
    /// 目录到期或请求版本变化时，重新向账号上游获取。
    fn needs_refresh(&self, now: i64, client_version: &str) -> bool {
        self.client_version != client_version
            || self.model_details.is_none()
            || now.saturating_sub(self.fetched_at) >= REFRESH_INTERVAL_MS
    }
}

pub(crate) type AccountCatalogs = HashMap<String, AccountModels>;

/// 一次主动刷新的账号级结果。
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RefreshReport {
    updated_accounts: usize,
    failed_accounts: usize,
    first_error: Option<String>,
}

static CATALOG: OnceLock<RwLock<AccountCatalogs>> = OnceLock::new();
static REFRESH_ATTEMPTS: Mutex<Option<HashMap<String, i64>>> = Mutex::new(None);

fn catalog(app: &AppHandle) -> &'static RwLock<AccountCatalogs> {
    CATALOG.get_or_init(|| {
        let existing = service_data_dir(app)
            .ok()
            .and_then(|dir| std::fs::read(dir.join(CACHE_FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        RwLock::new(existing)
    })
}

/// 读取当前目录快照，供界面和各协议模型接口共用。
pub(crate) fn read(app: &AppHandle) -> RwLockReadGuard<'static, AccountCatalogs> {
    catalog(app).read().unwrap_or_else(|err| err.into_inner())
}

/// 提供账号发布的模型 ID，API 源使用其配置的上游模型。
pub(super) fn account_model_ids<'a>(
    profile: &'a AccountProfile,
    catalogs: &'a AccountCatalogs,
) -> &'a [String] {
    match &profile.api_config {
        Some(config) => std::slice::from_ref(&config.model),
        None => catalogs
            .get(&profile.id)
            .map_or(&[], |entry| entry.model_ids.as_slice()),
    }
}

/// 当 Key 范围内有账号发布该模型时，将候选限制到这些账号。
/// 未发布的模型仍可通过原有路由请求，例如尚未进入目录的模型和自定义 ID。
pub(super) fn retain_accounts_advertising_model(
    collection: &CodexServiceCollection,
    key: &ServiceApiKey,
    profiles: &mut Vec<AccountProfile>,
    catalogs: &AccountCatalogs,
    model: &str,
) {
    let member_ids: HashSet<_> = scoped_account_ids_for_key(collection, key).iter().collect();
    let advertisers: HashSet<_> = profiles
        .iter()
        .filter(|profile| {
            member_ids.contains(&profile.id)
                && profile.enabled
                && !collection.paused_account_ids.contains(&profile.id)
                && account_allows_model(collection, &profile.id, model)
                && account_model_ids(profile, catalogs)
                    .iter()
                    .any(|id| id.trim().eq_ignore_ascii_case(model))
        })
        .map(|profile| profile.id.clone())
        .collect();
    if !advertisers.is_empty() {
        profiles.retain(|profile| advertisers.contains(&profile.id));
    }
}

/// 周期检查新增账号和过期目录，失败账号按较短周期重试。
pub(crate) async fn run_refresh_worker(app: AppHandle) {
    let mut timer = tokio::time::interval(Duration::from_secs(60));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let app = app.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || refresh(&app, false)).await;
    }
}

/// 并行刷新参与服务的 OAuth 账号，按账号保留上一次成功结果。
pub(crate) fn refresh(app: &AppHandle, force: bool) -> Result<RefreshReport, String> {
    let report = refresh_accounts(app, force);
    let synced = super::takeover::sync_attached_model_catalog(app);
    report.and_then(|report| synced.map(|()| report))
}

fn refresh_accounts(app: &AppHandle, force: bool) -> Result<RefreshReport, String> {
    let mut guard = REFRESH_ATTEMPTS
        .lock()
        .map_err(|_| "模型目录刷新状态不可用")?;
    let attempts = guard.get_or_insert_with(HashMap::new);
    let collection = load_collection(app)?;
    let store = load_store(app)?;
    let mut member_ids: HashSet<&str> = collection.account_ids.iter().map(String::as_str).collect();
    for pool in &collection.account_pools {
        member_ids.extend(pool.account_ids.iter().map(String::as_str));
    }
    for key in &collection.api_keys {
        if key.enabled && !key.inherit_account_pool {
            member_ids.extend(
                scoped_account_ids_for_key(&collection, key)
                    .iter()
                    .map(String::as_str),
            );
        }
    }
    let profiles: Vec<_> = store
        .profiles
        .iter()
        .filter(|profile| profile.api_config.is_none())
        .collect();
    let valid_ids: HashSet<_> = profiles.iter().map(|profile| profile.id.as_str()).collect();
    attempts.retain(|id, _| valid_ids.contains(id.as_str()));

    let client_version = codex_client_version();
    let now = now_ms();
    let snapshot = read(app);
    let candidates: Vec<_> = profiles
        .into_iter()
        .filter(|profile| {
            profile.enabled
                && member_ids.contains(profile.id.as_str())
                && !collection.paused_account_ids.contains(&profile.id)
                && (force
                    || (snapshot
                        .get(&profile.id)
                        .is_none_or(|entry| entry.needs_refresh(now, &client_version))
                        && attempts.get(&profile.id).is_none_or(|last| {
                            now.saturating_sub(*last) >= FAILED_RETRY_INTERVAL_MS
                        })))
        })
        .collect();
    let has_removed_accounts = snapshot.keys().any(|id| !valid_ids.contains(id.as_str()));
    drop(snapshot);
    if candidates.is_empty() && !has_removed_accounts {
        return Ok(RefreshReport::default());
    }

    let mut report = RefreshReport::default();
    let mut updated = HashMap::new();
    if !candidates.is_empty() {
        let master_key = load_master_key(app)?;
        let proxy = resolve_proxy_url(&collection, &store.settings.probe_proxy);
        let connect_timeout = collection.timeouts.upstream_connect_timeout_ms.min(5_000);
        for batch in candidates.chunks(REFRESH_CONCURRENCY) {
            std::thread::scope(|scope| {
                let master_key = &master_key;
                let tasks: Vec<_> = batch
                    .iter()
                    .map(|&profile| {
                        let proxy = proxy.clone();
                        let client_version = &client_version;
                        (
                            profile,
                            scope.spawn(move || {
                                fetch_account_models(
                                    profile,
                                    master_key,
                                    proxy,
                                    client_version,
                                    connect_timeout,
                                )
                            }),
                        )
                    })
                    .collect();
                for (profile, task) in tasks {
                    match task
                        .join()
                        .unwrap_or_else(|_| Err("模型目录查询异常".into()))
                    {
                        Ok(entry) => {
                            attempts.remove(&profile.id);
                            report.updated_accounts += 1;
                            updated.insert(profile.id.clone(), entry);
                        }
                        Err(error) => {
                            attempts.insert(profile.id.clone(), now_ms());
                            report.failed_accounts += 1;
                            report.first_error.get_or_insert(error);
                        }
                    }
                }
            });
        }
    }

    if !updated.is_empty() || has_removed_accounts {
        let mut snapshot = read(app).clone();
        snapshot.retain(|id, _| valid_ids.contains(id.as_str()));
        snapshot.extend(updated);
        let bytes = serde_json::to_vec(&snapshot).map_err(|_| "序列化模型目录缓存失败")?;
        write_private_file_atomic(&service_data_dir(app)?.join(CACHE_FILE), &bytes)
            .map_err(|err| format!("保存模型目录缓存失败：{err}"))?;
        *catalog(app).write().unwrap_or_else(|err| err.into_inner()) = snapshot;
        let _ = app.emit("codex-service://updated", ());
    }
    Ok(report)
}

/// 从桌面端安装包和 Codex 本地缓存选择最新的可用版本。
fn codex_client_version() -> String {
    let desktop_package = find_codex_desktop_app_path()
        .map(|app| app.join("Contents/Resources/codex-cli/codex-package.json"));
    let cli_cache =
        crate::accounts::default_codex_home().map(|home| home.join("models_cache.json"));
    latest_client_version(
        [desktop_package, cli_cache]
            .into_iter()
            .flatten()
            .filter_map(|path| {
                let bytes = std::fs::read(path).ok()?;
                let metadata: ClientVersionMetadata = serde_json::from_slice(&bytes).ok()?;
                Some(metadata.version)
            }),
    )
}

/// 两处记录使用不同的字段名，但都提供三段式版本号。
#[derive(Deserialize)]
struct ClientVersionMetadata {
    #[serde(alias = "client_version")]
    version: String,
}

/// 按数字比较版本分段，忽略损坏的版本记录。
fn latest_client_version(versions: impl IntoIterator<Item = String>) -> String {
    let [major, minor, patch] = versions
        .into_iter()
        .filter_map(|version| {
            let mut parts = version.split('.').map(str::parse::<u32>);
            let parsed = [
                parts.next()?.ok()?,
                parts.next()?.ok()?,
                parts.next()?.ok()?,
            ];
            parts.next().is_none().then_some(parsed)
        })
        .fold(MINIMUM_CLIENT_VERSION, std::cmp::max);
    format!("{major}.{minor}.{patch}")
}

fn fetch_account_models(
    profile: &AccountProfile,
    master_key: &[u8; 32],
    proxy: Option<String>,
    client_version: &str,
    connect_timeout: u64,
) -> Result<AccountModels, String> {
    let auth = decrypt_secret(&profile.encrypted_auth_json, master_key)?;
    let auth = serde_json::from_slice(&auth).map_err(|_| "无法读取 OAuth 凭据")?;
    let (client, _) = get_or_build_upstream_client(&profile.id, proxy, connect_timeout, 10_000)
        .map_err(|_| "无法创建模型目录网络连接")?;
    let request = client
        .get(CODEX_MODELS_URL)
        .query(&[("client_version", client_version)])
        .header("originator", "codex_cli_rs")
        .header("accept", "application/json");
    let response = authenticate_codex_oauth_request(request, profile, &auth)?
        .send()
        .map_err(|_| "无法连接 Codex 模型接口")?;
    if !response.status().is_success() {
        return Err(format!(
            "Codex 模型接口返回 HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_CATALOG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "读取 Codex 模型目录失败")?;
    if bytes.len() as u64 > MAX_CATALOG_BYTES {
        return Err("Codex 模型目录超出大小限制".into());
    }
    parse_account_models(&bytes, client_version, now_ms())
}

#[derive(Deserialize)]
struct CodexModelsResponse {
    models: Vec<CodexModel>,
}

#[derive(Deserialize)]
struct CodexModel {
    slug: String,
    visibility: Option<String>,
    supported_in_api: Option<bool>,
    #[serde(flatten)]
    details: Map<String, Value>,
}

/// 只发布上游允许列出且支持 API 调用的模型，保留上游顺序。
pub(super) fn parse_account_models(
    bytes: &[u8],
    client_version: &str,
    fetched_at: i64,
) -> Result<AccountModels, String> {
    let response: CodexModelsResponse =
        serde_json::from_slice(bytes).map_err(|_| "Codex 模型目录格式无效")?;
    let mut model_ids = Vec::new();
    let mut details = HashMap::new();
    for model in response.models {
        let slug = model.slug.trim();
        if slug.is_empty()
            || model.visibility.is_some_and(|value| !value.eq_ignore_ascii_case("list"))
            || model.supported_in_api == Some(false)
        {
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(entry) =
            details.entry(slug.to_ascii_lowercase())
        {
            model_ids.push(slug.to_owned());
            entry.insert(model.details);
        }
    }
    Ok(AccountModels {
        model_ids,
        model_details: Some(details),
        fetched_at,
        client_version: client_version.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_version_uses_newest_valid_local_record() {
        assert_eq!(
            latest_client_version(["0.178.1", "0.174.0"].map(str::to_owned)),
            "0.178.1"
        );
        assert_eq!(
            latest_client_version(["0.178.9", "0.178.10"].map(str::to_owned)),
            "0.178.10"
        );
        assert_eq!(
            latest_client_version(["invalid", "0.174.0"].map(str::to_owned)),
            "0.177.1"
        );
    }

    #[test]
    fn catalog_refreshes_after_30_minutes_or_a_client_version_change() {
        let mut entry: AccountModels =
            serde_json::from_str(r#"{"model_ids":["model"],"fetched_at":1000}"#).unwrap();
        assert!(entry.needs_refresh(1000, "0.177.1"));

        entry.client_version = "0.177.1".into();
        assert!(entry.needs_refresh(1000, "0.177.1"));
        entry.model_details = Some(HashMap::new());
        assert!(!entry.needs_refresh(1000 + 1_799_999, "0.177.1"));
        assert!(entry.needs_refresh(1000 + 1_800_000, "0.177.1"));
        assert!(entry.needs_refresh(1000, "0.178.0"));
    }
}
