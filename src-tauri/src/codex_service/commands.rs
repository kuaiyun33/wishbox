//! Codex 服务 Tauri 命令边界。

use super::*;
use crate::accounts::load_store;
use serde::Deserialize;
use std::collections::HashSet;
use tauri::{AppHandle, Emitter};
use uuid::Uuid;

async fn blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| format!("Codex 服务后台任务异常：{e}"))?
}

#[tauri::command]
pub(crate) async fn codex_service_get_state(app: AppHandle) -> Result<CodexServiceState, String> {
    blocking(move || build_state(&app)).await
}

/// 立即向账号上游刷新模型目录。
#[tauri::command]
pub(crate) async fn codex_service_refresh_models(
    app: AppHandle,
) -> Result<model_catalog::RefreshReport, String> {
    blocking(move || model_catalog::refresh(&app, true)).await
}

#[tauri::command]
pub(crate) async fn codex_service_toggle_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let (collection, _) = store::mutate_collection(&app, |col| {
            col.enabled = enabled;
            Ok(())
        })?;
        if enabled {
            if let Err(err) = gateway::start_gateway(&app, &collection) {
                let _ = store::mutate_collection(&app, |col| {
                    col.enabled = false;
                    Ok(())
                });
                return Err(err);
            }
            // 服务启动且开关开启时，确保底栏状态胶囊自动出现（若 Codex 已运行但无 CDP 端口则优雅附带 CDP 重启）
            desktop_capsule::sync_capsule_runtime(&app, true);
        } else {
            gateway::stop_gateway(&app)?;
            // 服务停止时立即清理 Codex 桌面端底栏状态胶囊
            desktop_capsule::sync_capsule_runtime(&app, false);
        }
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_restart(app: AppHandle) -> Result<CodexServiceState, String> {
    blocking(move || {
        let collection = store::load_collection(&app)?;
        gateway::restart_gateway(&app, &collection)?;
        desktop_capsule::sync_capsule_runtime(&app, false);
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_update_port(
    app: AppHandle,
    port: u16,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        if port < 1024 {
            return Err("端口范围需在 1024 至 65535 之间".to_string());
        }
        let (collection, _) = store::mutate_collection(&app, |col| {
            col.port = port;
            Ok(())
        })?;
        if collection.enabled {
            gateway::restart_gateway(&app, &collection)?;
        }
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_kill_port(app: AppHandle) -> Result<CodexServiceState, String> {
    blocking(move || {
        let collection = store::load_collection(&app)?;
        gateway::kill_port_listeners(collection.port)?;
        if collection.enabled {
            gateway::start_gateway(&app, &collection)?;
            desktop_capsule::sync_capsule_runtime(&app, false);
        }
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_change_random_port(
    app: AppHandle,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let port = gateway::allocate_free_port()?;
        let (collection, _) = store::mutate_collection(&app, |col| {
            col.port = port;
            Ok(())
        })?;
        if collection.enabled {
            gateway::restart_gateway(&app, &collection)?;
        }
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateNetworkInput {
    pub(crate) access_scope: AccessScope,
    pub(crate) client_base_url_host: ClientBaseUrlHost,
    pub(crate) upstream_proxy_url: Option<String>,
}

#[tauri::command]
pub(crate) async fn codex_service_update_network(
    app: AppHandle,
    input: UpdateNetworkInput,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let proxy_clean = input
            .upstream_proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        if let Some(ref p) = proxy_clean {
            reqwest::Proxy::all(p).map_err(|e| format!("上游代理地址格式无效：{e}"))?;
        }
        let (collection, scope_changed) = store::mutate_collection(&app, |col| {
            let changed = col.access_scope != input.access_scope;
            col.access_scope = input.access_scope;
            col.client_base_url_host = input.client_base_url_host;
            col.upstream_proxy_url = proxy_clean;
            Ok(changed)
        })?;
        if scope_changed && collection.enabled {
            gateway::restart_gateway(&app, &collection)?;
        }
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_update_timeouts(
    app: AppHandle,
    timeouts: ServiceTimeouts,
    active_preset_id: Option<String>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            col.timeouts = ServiceTimeouts {
                upstream_connect_timeout_ms: timeouts.upstream_connect_timeout_ms.clamp(2_000, 120_000),
                stream_open_timeout_ms: timeouts.stream_open_timeout_ms.clamp(5_000, 600_000),
                stream_idle_timeout_ms: timeouts.stream_idle_timeout_ms.clamp(5_000, 600_000),
                request_timeout_ms: timeouts.request_timeout_ms.clamp(10_000, 1_800_000),
            };
            if let Some(id) = active_preset_id {
                col.active_timeout_preset_id = id;
            }
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_set_desktop_capsule(
    app: AppHandle,
    enabled: bool,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            col.desktop_capsule_enabled = enabled;
            Ok(())
        })?;
        // 关闭时立刻从 Codex 桌面端移除底栏胶囊；开启且服务运行中时立刻注入（必要时附带 CDP 重启）
        desktop_capsule::sync_capsule_runtime(&app, enabled);
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

/// 保存接管弹窗的桌面端启动偏好。
#[tauri::command]
pub(crate) async fn codex_service_set_restart_on_takeover(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    blocking(move || {
        store::mutate_collection(&app, |col| {
            col.restart_codex_on_takeover = enabled;
            Ok(())
        })?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_launch_codex_desktop(
    app: AppHandle,
    relaunch_if_running: Option<bool>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _port = desktop_capsule::launch_codex_desktop_with_cdp(
            relaunch_if_running.unwrap_or(true),
        )?;
        // 等待 Codex 桌面端窗口初始化后立即同步状态胶囊
        std::thread::sleep(std::time::Duration::from_millis(600));
        desktop_capsule::sync_capsule_runtime(&app, false);
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_apply_codex_takeover(
    app: AppHandle,
    key_id: Option<String>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let (collection, _) = store::mutate_collection(&app, |col| {
            col.enabled = true;
            Ok(())
        })?;
        gateway::start_gateway(&app, &collection)?;
        let _ = model_catalog::refresh(&app, false);
        takeover::apply_codex_takeover(&app, &collection, key_id.as_deref())?;
        if collection.restart_codex_on_takeover
            && desktop_capsule::find_codex_desktop_app_path().is_some()
        {
            let _ = desktop_capsule::launch_codex_desktop_with_cdp(true);
        }
        desktop_capsule::sync_capsule_runtime(&app, false);
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_restore_codex_takeover(
    app: AppHandle,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let collection = store::load_collection(&app)?;
        takeover::restore_codex_takeover(&app, &collection)?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_preview_claude_code(
    app: AppHandle,
    key_id: Option<String>,
) -> Result<ClaudeCodeSettingsPreview, String> {
    blocking(move || {
        let collection = store::load_collection(&app)?;
        takeover::preview_claude_code_settings(&collection, key_id.as_deref())
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_apply_claude_code(
    app: AppHandle,
    key_id: Option<String>,
) -> Result<ClaudeCodeSettingsPreview, String> {
    blocking(move || {
        let collection = store::load_collection(&app)?;
        takeover::apply_claude_code_settings(&collection, key_id.as_deref())
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_restore_claude_code(
    app: AppHandle,
) -> Result<ClaudeCodeSettingsPreview, String> {
    blocking(move || {
        let collection = store::load_collection(&app)?;
        takeover::restore_claude_code_settings(&collection)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_save_members(
    app: AppHandle,
    account_ids: Vec<String>,
    restrict_free_accounts: Option<bool>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let store_data = load_store(&app)?;
        let valid_ids: HashSet<String> = store_data.profiles.iter().map(|p| p.id.clone()).collect();
        let filtered: Vec<String> = account_ids
            .into_iter()
            .filter(|id| valid_ids.contains(id))
            .collect();
        let _ = store::mutate_collection(&app, |col| {
            col.account_ids = filtered;
            if let Some(restrict) = restrict_free_accounts {
                col.restrict_free_accounts = restrict;
            }
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_append_members(
    app: AppHandle,
    account_ids: Vec<String>,
) -> Result<AppendMembersResult, String> {
    blocking(move || {
        let store_data = load_store(&app)?;
        let valid_ids: HashSet<String> = store_data.profiles.iter().map(|p| p.id.clone()).collect();
        let (_, (added, skipped)) = store::mutate_collection(&app, |col| {
            let mut added = Vec::new();
            let mut skipped = Vec::new();
            for id in account_ids {
                if !valid_ids.contains(&id) {
                    skipped.push(id);
                    continue;
                }
                if col.account_ids.contains(&id) {
                    skipped.push(id);
                    continue;
                }
                col.account_ids.push(id.clone());
                added.push(id);
            }
            Ok((added, skipped))
        })?;
        let _ = app.emit("codex-service://updated", ());
        let state = build_state(&app)?;
        let message = if added.is_empty() {
            "所选账号已在 Codex 服务账号池中".to_string()
        } else {
            format!("已将 {} 个账号加入 Codex 服务账号池", added.len())
        };
        Ok(AppendMembersResult {
            state,
            added_account_ids: added,
            skipped_account_ids: skipped,
            message,
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_remove_member(
    app: AppHandle,
    account_id: String,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            col.account_ids.retain(|id| id != &account_id);
            col.paused_account_ids.retain(|id| id != &account_id);
            col.custom_routing_rules.retain(|r| r.account_id != account_id);
            col.account_model_rules.retain(|r| r.account_id != account_id);
            col.account_quota_floors.remove(&account_id);
            col.account_speeds.remove(&account_id);
            col.account_concurrency_limits.remove(&account_id);
            for pool in &mut col.account_pools {
                pool.account_ids.retain(|id| id != &account_id);
            }
            for key in &mut col.api_keys {
                key.account_ids.retain(|id| id != &account_id);
                key.priority_account_ids.retain(|id| id != &account_id);
            }
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_toggle_member_paused(
    app: AppHandle,
    account_id: String,
    paused: bool,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            if !col.account_ids.contains(&account_id) {
                return Err("该账号尚未加入 Codex 服务账号池".to_string());
            }
            if paused {
                if !col.paused_account_ids.contains(&account_id) {
                    col.paused_account_ids.push(account_id);
                }
            } else {
                col.paused_account_ids.retain(|id| id != &account_id);
            }
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_recover_accounts(
    app: AppHandle,
    account_ids: Vec<String>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        routing::recover_accounts(&account_ids);
        // 同步清除 store.json 中的持久化冷却（profile.cooldown_until / route_health），
        // 避免仅清内存冷却后账号仍被 `account_cooling` 拦截。
        let target_set: HashSet<String> = account_ids
            .iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();
        let pool_ids: HashSet<String> = if target_set.is_empty() {
            store::load_collection(&app)
                .map(|c| c.account_ids.into_iter().collect())
                .unwrap_or_default()
        } else {
            target_set
        };
        let cleared_persisted = crate::accounts::mutate_store(&app, |s| {
            let mut changed = false;
            for p in &mut s.profiles {
                if !pool_ids.is_empty() && !pool_ids.contains(&p.id) {
                    continue;
                }
                if p.cooldown_until.is_some()
                    || p.route_health.cooldown_reason.is_some()
                    || p.route_health.consecutive_failures > 0
                    || p.route_health.last_error.is_some()
                {
                    p.cooldown_until = None;
                    p.route_health.cooldown_reason = None;
                    p.route_health.consecutive_failures = 0;
                    p.route_health.last_error = None;
                    changed = true;
                }
            }
            Ok(changed)
        })
        .unwrap_or(false);
        if cleared_persisted {
            let _ = app.emit("accounts-updated", ());
        }
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateMemberPolicyInput {
    pub(crate) account_id: String,
    pub(crate) quota_floors: Option<AccountQuotaFloors>,
    pub(crate) concurrency_limit: Option<u32>,
    pub(crate) speed_tier: Option<AccountSpeedTier>,
    pub(crate) excluded_models: Option<Vec<String>>,
    pub(crate) custom_rule: Option<CustomRoutingRule>,
}

#[tauri::command]
pub(crate) async fn codex_service_update_member_policy(
    app: AppHandle,
    input: UpdateMemberPolicyInput,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            let id = input.account_id.clone();
            if let Some(floors) = input.quota_floors {
                if floors.hourly_percent.is_none() && floors.weekly_percent.is_none() {
                    col.account_quota_floors.remove(&id);
                } else {
                    col.account_quota_floors.insert(
                        id.clone(),
                        AccountQuotaFloors {
                            hourly_percent: floors.hourly_percent.map(|v| v.min(99)),
                            weekly_percent: floors.weekly_percent.map(|v| v.min(99)),
                        },
                    );
                }
            }
            if let Some(limit) = input.concurrency_limit {
                if limit == 0 {
                    col.account_concurrency_limits.remove(&id);
                } else {
                    col.account_concurrency_limits.insert(id.clone(), limit.min(64));
                }
            }
            if let Some(speed) = input.speed_tier {
                col.account_speeds.insert(id.clone(), speed);
            } else {
                col.account_speeds.remove(&id);
            }
            if let Some(models) = input.excluded_models {
                let clean: Vec<String> = models
                    .into_iter()
                    .map(|m| m.trim().to_string())
                    .filter(|m| !m.is_empty())
                    .collect();
                col.account_model_rules.retain(|r| r.account_id != id);
                if !clean.is_empty() {
                    col.account_model_rules.push(AccountModelRule {
                        account_id: id.clone(),
                        excluded_models: clean,
                    });
                }
            }
            if let Some(mut rule) = input.custom_rule {
                rule.account_id = id.clone();
                rule.weight = rule.weight.clamp(1, 1000);
                col.custom_routing_rules.retain(|r| r.account_id != id);
                col.custom_routing_rules.push(rule);
            }
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_get_account_api_detail(
    app: AppHandle,
    account_id: String,
) -> Result<AccountApiDetail, String> {
    blocking(move || {
        let collection = store::load_collection(&app)?;
        let accounts_store = load_store(&app)?;
        let health_list = routing::build_account_health_list(&collection, &accounts_store.profiles);
        let in_pool = collection.account_ids.contains(&account_id);
        let paused = collection.paused_account_ids.contains(&account_id);
        let health = health_list.into_iter().find(|h| h.account_id == account_id);
        let quota_floors = collection
            .account_quota_floors
            .get(&account_id)
            .cloned()
            .unwrap_or_default();
        let concurrency_limit = collection.account_concurrency_limits.get(&account_id).copied();
        let speed_tier = collection.account_speeds.get(&account_id).copied();
        let excluded_models = collection
            .account_model_rules
            .iter()
            .find(|r| r.account_id == account_id)
            .map(|r| r.excluded_models.clone())
            .unwrap_or_default();
        let custom_rule = collection
            .custom_routing_rules
            .iter()
            .find(|r| r.account_id == account_id)
            .cloned()
            .unwrap_or(CustomRoutingRule {
                account_id: account_id.clone(),
                priority: 100,
                weight: 100,
                is_backup: false,
                is_preferred: false,
            });
        let named_pool_labels = collection
            .account_pools
            .iter()
            .filter(|pool| pool.account_ids.contains(&account_id))
            .map(|pool| pool.label.clone())
            .collect();
        let scoped_api_key_labels = collection
            .api_keys
            .iter()
            .filter(|k| {
                (k.inherit_account_pool && in_pool) || k.account_ids.contains(&account_id)
            })
            .map(|k| k.label.clone())
            .collect();
        let (stats_today, stats_all, recent_logs) =
            store::query_account_stats_and_logs(&app, &account_id, 12)?;

        Ok(AccountApiDetail {
            account_id,
            in_pool,
            paused,
            service_running: gateway::is_running(),
            service_base_url: gateway::service_base_url(&collection),
            health,
            quota_floors,
            concurrency_limit,
            speed_tier,
            excluded_models,
            custom_rule,
            named_pool_labels,
            scoped_api_key_labels,
            stats_today,
            stats_all,
            recent_logs,
        })
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateRoutingInput {
    pub(crate) routing_strategy: RoutingStrategy,
    pub(crate) session_affinity: bool,
    pub(crate) session_affinity_ttl_ms: u64,
    #[serde(default)]
    pub(crate) session_identity_mapping: Option<bool>,
    pub(crate) max_retry_credentials: u32,
    pub(crate) max_retry_interval_ms: u64,
    pub(crate) disable_cooling: bool,
    #[serde(default = "default_transient_cooldown_ms")]
    pub(crate) transient_cooldown_ms: u64,
    pub(crate) restrict_free_accounts: bool,
    pub(crate) immediate_sse_response: bool,
    pub(crate) max_concurrent_image_requests: u32,
    pub(crate) max_account_concurrency: u32,
    pub(crate) account_concurrency_wait_ms: u64,
    pub(crate) debug_logs: bool,
    pub(crate) request_payload_logging: bool,
    pub(crate) log_retention_days: u32,
}

#[tauri::command]
pub(crate) async fn codex_service_update_routing(
    app: AppHandle,
    input: UpdateRoutingInput,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            col.routing_strategy = input.routing_strategy;
            col.session_affinity = input.session_affinity;
            col.session_affinity_ttl_ms = input.session_affinity_ttl_ms;
            if let Some(enabled) = input.session_identity_mapping {
                col.session_identity_mapping = enabled;
            }
            col.max_retry_credentials = input.max_retry_credentials;
            col.max_retry_interval_ms = input.max_retry_interval_ms;
            col.disable_cooling = input.disable_cooling;
            col.transient_cooldown_ms = input.transient_cooldown_ms;
            col.restrict_free_accounts = input.restrict_free_accounts;
            col.immediate_sse_response = input.immediate_sse_response;
            col.max_concurrent_image_requests = input.max_concurrent_image_requests;
            col.max_account_concurrency = input.max_account_concurrency;
            col.account_concurrency_wait_ms = input.account_concurrency_wait_ms;
            col.debug_logs = input.debug_logs;
            col.request_payload_logging = input.request_payload_logging;
            col.log_retention_days = input.log_retention_days;
            Ok(())
        })?;
        if input.disable_cooling {
            routing::clear_soft_cooldowns_on_disable_cooling();
        } else {
            routing::clamp_active_transient_cooldowns(input.transient_cooldown_ms);
        }
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_save_named_pool(
    app: AppHandle,
    id: Option<String>,
    label: String,
    account_ids: Vec<String>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let clean_label = label.trim().to_string();
        if clean_label.is_empty() {
            return Err("账号池名称不能为空".to_string());
        }
        let _ = store::mutate_collection(&app, |col| {
            let pool_id = id
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("pool_{}", Uuid::new_v4().simple()));
            if let Some(existing) = col.account_pools.iter_mut().find(|p| p.id == pool_id) {
                existing.label = clean_label;
                existing.account_ids = account_ids;
            } else {
                col.account_pools.push(NamedAccountPool {
                    id: pool_id,
                    label: clean_label,
                    account_ids,
                });
            }
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_delete_named_pool(
    app: AppHandle,
    pool_id: String,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            col.account_pools.retain(|p| p.id != pool_id);
            for key in &mut col.api_keys {
                if key.account_pool_id.as_deref() == Some(pool_id.as_str()) {
                    key.account_pool_id = None;
                    key.inherit_account_pool = true;
                }
            }
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_create_api_key(
    app: AppHandle,
    label: Option<String>,
    account_pool_id: Option<String>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let now = store::now_ms();
        let _ = store::mutate_collection(&app, |col| {
            let idx = col.api_keys.len() + 1;
            let key_label = label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("客户端密钥 #{idx}"));
            let pool_accounts = account_pool_id
                .as_deref()
                .and_then(|pid| col.account_pools.iter().find(|p| p.id == pid))
                .map(|p| p.account_ids.clone());
            col.api_keys.push(ServiceApiKey {
                id: format!("key_{}", Uuid::new_v4().simple()),
                label: key_label,
                key: store::generate_api_key(),
                inherit_account_pool: pool_accounts.is_none(),
                account_pool_id: pool_accounts.as_ref().and(account_pool_id),
                account_ids: pool_accounts.unwrap_or_default(),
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
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateApiKeyInput {
    pub(crate) id: String,
    pub(crate) label: Option<String>,
    pub(crate) enabled: Option<bool>,
    pub(crate) inherit_account_pool: Option<bool>,
    pub(crate) account_pool_id: Option<Option<String>>,
    pub(crate) account_ids: Option<Vec<String>>,
    pub(crate) priority_account_ids: Option<Vec<String>>,
    pub(crate) model_prefix: Option<Option<String>>,
    pub(crate) allowed_models: Option<Vec<String>>,
    pub(crate) excluded_models: Option<Vec<String>>,
    pub(crate) max_reasoning_effort: Option<Option<String>>,
    pub(crate) token_limit: Option<Option<u64>>,
}

#[tauri::command]
pub(crate) async fn codex_service_update_api_key(
    app: AppHandle,
    input: UpdateApiKeyInput,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let now = store::now_ms();
        let _ = store::mutate_collection(&app, |col| {
            let Some(key) = col.api_keys.iter_mut().find(|k| k.id == input.id) else {
                return Err("指定的客户端 Key 不存在".to_string());
            };
            if let Some(label) = input.label.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                key.label = label;
            }
            if let Some(enabled) = input.enabled {
                key.enabled = enabled;
            }
            if let Some(inherit) = input.inherit_account_pool {
                key.inherit_account_pool = inherit;
                if inherit {
                    key.account_pool_id = None;
                }
            }
            if let Some(pool_opt) = input.account_pool_id {
                key.account_pool_id = pool_opt.filter(|s| !s.trim().is_empty());
                if key.account_pool_id.is_some() {
                    key.inherit_account_pool = false;
                }
            }
            if let Some(ids) = input.account_ids {
                key.account_ids = ids;
            }
            if let Some(pids) = input.priority_account_ids {
                key.priority_account_ids = pids;
            }
            if let Some(prefix_opt) = input.model_prefix {
                key.model_prefix = prefix_opt
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
            }
            if let Some(allowed) = input.allowed_models {
                key.allowed_models = allowed
                    .into_iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            if let Some(excluded) = input.excluded_models {
                key.excluded_models = excluded
                    .into_iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            if let Some(effort_opt) = input.max_reasoning_effort {
                key.max_reasoning_effort = effort_opt
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
            }
            if let Some(limit_opt) = input.token_limit {
                key.token_limit = limit_opt.filter(|v| *v > 0);
            }
            key.updated_at = now;
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_rotate_api_key(
    app: AppHandle,
    key_id: String,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let now = store::now_ms();
        let _ = store::mutate_collection(&app, |col| {
            let Some(key) = col.api_keys.iter_mut().find(|k| k.id == key_id) else {
                return Err("指定的客户端 Key 不存在".to_string());
            };
            key.key = store::generate_api_key();
            key.updated_at = now;
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_reset_api_key_usage(
    app: AppHandle,
    key_id: String,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            if let Some(key) = col.api_keys.iter_mut().find(|k| k.id == key_id) {
                key.token_used = 0;
            }
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_delete_api_key(
    app: AppHandle,
    key_id: String,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            if col.api_keys.len() <= 1 {
                return Err("至少需要保留一个客户端 API Key".to_string());
            }
            col.api_keys.retain(|k| k.id != key_id);
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_update_model_rules(
    app: AppHandle,
    model_aliases: Vec<ModelAliasRule>,
    excluded_models: Vec<String>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            col.model_aliases = model_aliases
                .into_iter()
                .filter(|r| !r.source_model.trim().is_empty() && !r.alias.trim().is_empty())
                .map(|r| ModelAliasRule {
                    source_model: r.source_model.trim().to_string(),
                    alias: r.alias.trim().to_string(),
                    fork: r.fork,
                })
                .collect();
            col.excluded_models = excluded_models
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_update_model_pricings(
    app: AppHandle,
    model_pricings: Vec<ModelPricing>,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        // 兼容旧接口：逐条写入全系统统一模型定价表（标为自定义）
        for p in model_pricings {
            let id = p.model_id.trim();
            if id.is_empty() {
                continue;
            }
            let input_str = crate::model_pricing::catalog::format_million(p.input_usd_per_million);
            let output_str = crate::model_pricing::catalog::format_million(p.output_usd_per_million);
            let cache_read_str = crate::model_pricing::catalog::format_million(
                p.cached_input_usd_per_million.unwrap_or(0.0),
            );
            let _ = crate::model_pricing::save(
                &app,
                &crate::model_pricing::types::ModelPricingSaveInput {
                    model_id: id.to_string(),
                    display_name: id.to_string(),
                    input_cost_per_million: input_str,
                    output_cost_per_million: output_str,
                    cache_read_cost_per_million: cache_read_str,
                    cache_creation_cost_per_million: "0".to_string(),
                },
            )?;
        }
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_reprice_logs(app: AppHandle) -> Result<u64, String> {
    blocking(move || {
        let updated = store::reprice_request_logs(&app)?;
        let _ = app.emit("codex-service://updated", ());
        Ok(updated)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_query_stats(
    app: AppHandle,
    start_at: i64,
    end_at: i64,
) -> Result<ServiceStatsWindow, String> {
    blocking(move || store::query_stats_window(&app, start_at, end_at)).await
}

#[tauri::command]
pub(crate) async fn codex_service_query_logs(
    app: AppHandle,
    query: RequestLogQuery,
) -> Result<RequestLogPage, String> {
    blocking(move || store::query_request_logs(&app, &query)).await
}

#[tauri::command]
pub(crate) async fn codex_service_get_log_detail(
    app: AppHandle,
    id: Option<i64>,
    request_id: Option<String>,
) -> Result<Option<ServiceRequestDetail>, String> {
    blocking(move || {
        // 优先按自增主键 id 精确查询，避免历史数据中重复 request_id 互相遮蔽；
        // 未提供 id 时保留按 request_id 查询以向后兼容旧调用方。
        if let Some(row_id) = id {
            return store::get_request_detail_by_id(&app, row_id);
        }
        if let Some(req_id) = request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return store::get_request_detail(&app, req_id);
        }
        Ok(None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_clear_stats(app: AppHandle) -> Result<CodexServiceState, String> {
    blocking(move || {
        store::clear_all_logs(&app)?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn codex_service_clear_payloads(app: AppHandle) -> Result<u64, String> {
    blocking(move || store::clear_request_payloads(&app)).await
}

#[tauri::command]
pub(crate) async fn codex_service_test(
    app: AppHandle,
    input: ServiceTestRequest,
) -> Result<ServiceTestResult, String> {
    blocking(move || test_chat::run_service_test(&app, input)).await
}

#[tauri::command]
pub(crate) async fn codex_service_update_default_speed(
    app: AppHandle,
    speed_tier: AccountSpeedTier,
) -> Result<CodexServiceState, String> {
    blocking(move || {
        let _ = store::mutate_collection(&app, |col| {
            col.default_speed_tier = speed_tier;
            Ok(())
        })?;
        let _ = app.emit("codex-service://updated", ());
        build_state(&app)
    })
    .await
}

/// 使用 POSIX 单引号安全转义 shell 参数，避免注入或特殊字符解析问题。
pub(crate) fn shell_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// 生成指向本地 Codex API 服务的 CLI 启动命令。
pub(crate) fn build_cli_launch_command(
    base_url: &str,
    api_key: &str,
    working_dir: Option<&str>,
    custom_command: Option<&str>,
) -> String {
    let dir_prefix = working_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|dir| format!("cd {} && ", shell_single_quote(dir)))
        .unwrap_or_default();
    let launch_cmd = custom_command
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("codex");
    format!(
        "{dir_prefix}OPENAI_BASE_URL={} OPENAI_API_KEY={} CODEX_API_KEY={} {launch_cmd}",
        shell_single_quote(base_url),
        shell_single_quote(api_key),
        shell_single_quote(api_key),
    )
}

#[cfg(target_os = "macos")]
fn open_command_in_terminal(command: &str) -> Result<(), String> {
    let escaped = command.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "tell application \"Terminal\"\nactivate\ndo script \"{escaped}\"\nend tell"
    );
    let output = std::process::Command::new("osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("无法调用系统终端：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "在系统终端中执行启动命令失败".to_string()
        } else {
            format!("在系统终端中执行启动命令失败：{stderr}")
        });
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn open_command_in_terminal(_command: &str) -> Result<(), String> {
    Err("当前平台暂不支持一键唤起系统终端，请复制命令后手动在终端中执行".to_string())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LaunchCliInput {
    pub(crate) key_id: Option<String>,
    pub(crate) working_dir: Option<String>,
    pub(crate) custom_command: Option<String>,
    #[serde(default)]
    pub(crate) open_terminal: bool,
}

#[tauri::command]
pub(crate) async fn codex_service_launch_cli(
    app: AppHandle,
    input: LaunchCliInput,
) -> Result<CliLaunchPlan, String> {
    blocking(move || {
        let mut collection = store::load_collection(&app)?;
        if input.open_terminal && !collection.enabled {
            let (updated, _) = store::mutate_collection(&app, |col| {
                col.enabled = true;
                Ok(())
            })?;
            collection = updated;
            gateway::start_gateway(&app, &collection)?;
            desktop_capsule::sync_capsule_runtime(&app, false);
            let _ = app.emit("codex-service://updated", ());
        } else if input.open_terminal && !gateway::is_running() {
            gateway::start_gateway(&app, &collection)?;
            let _ = app.emit("codex-service://updated", ());
        }

        let chosen_key = input
            .key_id
            .as_deref()
            .and_then(|id| collection.api_keys.iter().find(|k| k.id == id && k.enabled))
            .or_else(|| collection.api_keys.iter().find(|k| k.enabled))
            .ok_or_else(|| "没有可用的客户端 API Key，请先启用至少一个密钥".to_string())?;

        let base_url = gateway::service_base_url(&collection);
        let working_dir = input
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| {
                dirs::home_dir()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| "~".to_string())
            });
        let command = build_cli_launch_command(
            &base_url,
            &chosen_key.key,
            Some(&working_dir),
            input.custom_command.as_deref(),
        );
        if input.open_terminal {
            open_command_in_terminal(&command)?;
        }
        Ok(CliLaunchPlan {
            command,
            base_url,
            working_dir,
            key_label: chosen_key.label.clone(),
            launched: input.open_terminal,
        })
    })
    .await
}
