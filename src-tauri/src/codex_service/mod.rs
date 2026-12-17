//! Wishbox 本地 Codex API 服务模块（完整复刻 cockpit-tools codexapi 能力 + Codex 桌面端底栏状态胶囊）。

pub(crate) mod cdp_ws;
pub(crate) mod commands;
pub(crate) mod desktop_capsule;
pub(crate) mod gateway;
pub(crate) mod identity;
mod model_catalog;
pub(crate) mod models;
pub(crate) mod protocol;
pub(crate) mod routing;
pub(crate) mod store;
pub(crate) mod takeover;
pub(crate) mod test_chat;

#[cfg(test)]
mod tests;

use crate::accounts::load_store;
use models::*;
use tauri::AppHandle;

/// 构建完整服务运行态快照。
pub(crate) fn build_state(app: &AppHandle) -> Result<CodexServiceState, String> {
    let collection = store::load_collection(app)?;
    let accounts_store = load_store(app).unwrap_or_default();
    let profiles = &accounts_store.profiles;
    let (model_ids, model_ids_by_key) = {
        let catalogs = model_catalog::read(app);
        let global = protocol::effective_model_catalog(&collection, profiles, &catalogs, None);
        let by_key = collection
            .api_keys
            .iter()
            .filter(|key| key.enabled)
            .map(|key| {
                (
                    key.id.clone(),
                    protocol::effective_model_catalog(&collection, profiles, &catalogs, Some(key)),
                )
            })
            .collect();
        (global, by_key)
    };
    let quota_overview = routing::compute_pool_quota_overview(&collection, profiles);
    let account_health = routing::build_account_health_list(&collection, profiles);
    let default_profile = takeover::inspect_codex_attachment(app, &collection);
    let desktop_capsule = desktop_capsule::current_capsule_status(app, &collection);
    let daily_stats = store::query_stats_window(app, store::today_start_ms(), store::now_ms())
        .unwrap_or_default();

    let model_pricing_presets: Vec<ModelPricing> = crate::model_pricing::list_all_rates_cached()
        .into_iter()
        .map(|rate| ModelPricing {
            model_id: rate.model_id,
            input_usd_per_million: rate.input,
            output_usd_per_million: rate.output,
            cached_input_usd_per_million: Some(rate.cache_read),
        })
        .collect();

    Ok(CodexServiceState {
        running: gateway::is_running(),
        active_connections: gateway::active_connections(),
        base_url: gateway::service_base_url(&collection),
        lan_base_url: gateway::service_lan_base_url(&collection),
        model_ids,
        model_ids_by_key,
        model_pricing_presets,
        last_error: gateway::get_last_error(),
        default_profile,
        quota_overview,
        account_health,
        desktop_capsule,
        daily_stats,
        collection,
    })
}

/// 应用启动时自动恢复上次已启用的 Codex 服务与桌面端状态胶囊注入任务。
pub(crate) fn init(app: AppHandle) {
    tauri::async_runtime::spawn(model_catalog::run_refresh_worker(app.clone()));
    std::thread::Builder::new()
        .name("codex-service-init".to_string())
        .spawn(move || {
            let Ok(collection) = store::load_collection(&app) else {
                return;
            };
            if collection.enabled {
                if gateway::start_gateway(&app, &collection).is_ok() {
                    // 启动恢复阶段不强行杀掉用户正在使用的 Codex，仅自动连接已有 CDP 端口；
                    // 若用户主动点「启动服务」或「重启 Codex 桌面端」则自动附带 CDP 启动。
                    desktop_capsule::sync_capsule_runtime(&app, false);
                }
            }
        })
        .ok();
}

/// 应用退出时清理 Codex 桌面端状态胶囊并关闭网关。
pub(crate) fn shutdown(app: &AppHandle) {
    desktop_capsule::shutdown_capsule();
    let _ = gateway::stop_gateway(app);
}
