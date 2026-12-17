use super::*;

#[tauri::command]
pub(crate) async fn accounts_codex_oauth_pending(
    app: AppHandle,
) -> Result<Option<oauth::OAuthPendingSession>, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || Ok(oauth::current_session(&app_data_dir(&app)?)))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_import_existing_profiles(app: AppHandle) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || profiles::import_existing_profiles(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_set_codex_home(
    app: AppHandle,
    codex_home: String,
) -> Result<CodexHomeScan, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || preferences::set_codex_home(app, codex_home))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_get_store(app: AppHandle) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::profiles::get_store(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_scan_codex_home(
    app: AppHandle,
    codex_home: Option<String>,
) -> Result<CodexHomeScan, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::profiles::scan_codex_home(app, codex_home))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_import_current_auth_as_profile(
    app: AppHandle,
    codex_home: Option<String>,
    alias: Option<String>,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::import_current_auth_as_profile(app, codex_home, alias)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_add_auth_json_profile(
    app: AppHandle,
    alias: Option<String>,
    documents: Vec<String>,
) -> Result<AuthImportResult, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::add_auth_json_profile(app, alias, documents)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_start_codex_oauth_login() -> Result<String, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::profiles::start_codex_oauth_login())
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_codex_oauth_login_start(
    app: AppHandle,
    open_browser: Option<bool>,
) -> Result<oauth::OAuthLoginStartResponse, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::codex_oauth_login_start(app, open_browser)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_codex_oauth_open_auth_url(login_id: String) -> Result<(), String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::codex_oauth_open_auth_url(login_id)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_codex_oauth_submit_callback_url(
    app: AppHandle,
    login_id: String,
    callback_url: String,
) -> Result<(), String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::codex_oauth_submit_callback_url(app, login_id, callback_url)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_codex_oauth_login_complete(
    app: AppHandle,
    login_id: String,
    alias: Option<String>,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    super::profiles::codex_oauth_login_complete(app, login_id, alias).await
}

#[tauri::command]
pub(crate) async fn accounts_codex_oauth_login_cancel(
    app: AppHandle,
    login_id: Option<String>,
) -> Result<(), String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::codex_oauth_login_cancel(app, login_id)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_add_api_profile(
    app: AppHandle,
    alias: String,
    provider_id: String,
    base_url: String,
    model: String,
    wire_api: String,
    api_key: String,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::add_api_profile(
            app,
            alias,
            provider_id,
            base_url,
            model,
            wire_api,
            api_key,
        )
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_save_quota_rule(
    app: AppHandle,
    profile_id: String,
    alias: String,
    hourly_limit: Option<u32>,
    daily_limit: Option<u32>,
    cooldown_minutes: u32,
    enabled: bool,
    priority: i32,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::save_quota_rule(
            app,
            profile_id,
            alias,
            hourly_limit,
            daily_limit,
            cooldown_minutes,
            enabled,
            priority,
        )
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_update_profile_details(
    app: AppHandle,
    profile_id: String,
    alias: String,
    note: String,
    hourly_limit: Option<u32>,
    daily_limit: Option<u32>,
    cooldown_minutes: u32,
    enabled: bool,
    priority: i32,
    provider_id: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    wire_api: Option<String>,
    api_key: Option<String>,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::profiles::update_profile_details(
            app,
            profile_id,
            alias,
            note,
            hourly_limit,
            daily_limit,
            cooldown_minutes,
            enabled,
            priority,
            provider_id,
            base_url,
            model,
            wire_api,
            api_key,
        )
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_delete_profile(
    app: AppHandle,
    profile_id: String,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::profiles::delete_profile(app, profile_id))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_save_proxy_settings(
    app: AppHandle,
    enabled: bool,
    url: String,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::preferences::save_proxy_settings(app, enabled, url)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_test_proxy_settings(
    enabled: bool,
    url: String,
) -> Result<proxy::ProbeProxyTestResult, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    super::proxy::test_proxy_settings(enabled, url).await
}

#[tauri::command]
pub(crate) async fn accounts_open_codex_home(
    app: AppHandle,
    codex_home: Option<String>,
) -> Result<(), String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::preferences::open_codex_home(app, codex_home)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_open_logs_directory(app: AppHandle) -> Result<(), String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::preferences::open_logs_directory(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_save_auto_settings(
    app: AppHandle,
    auto_token_refresh_enabled: bool,
    auto_refresh_interval_secs: u64,
    background_token_refresh_enabled: bool,
    background_token_refresh_interval_secs: u64,
    token_refresh_threshold_secs: u64,
    auto_probe_enabled: bool,
    auto_probe_interval_secs: u64,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::preferences::save_auto_settings(
            app,
            auto_token_refresh_enabled,
            auto_refresh_interval_secs,
            background_token_refresh_enabled,
            background_token_refresh_interval_secs,
            token_refresh_threshold_secs,
            auto_probe_enabled,
            auto_probe_interval_secs,
        )
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_status(
    app: AppHandle,
) -> Result<routing::RoutingStatus, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::routing::status(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_save_settings(
    app: AppHandle,
    input: routing::SaveRoutingSettingsInput,
) -> Result<routing::RoutingStatus, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::routing::save_settings(app, input))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_save_log_settings(
    app: AppHandle,
    retention_days: u32,
) -> Result<routing::RoutingStatus, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::routing::save_log_settings(app, retention_days)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_start(
    app: AppHandle,
) -> Result<routing::RoutingStatus, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::routing::start(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_stop(
    app: AppHandle,
) -> Result<routing::RoutingStatus, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::routing::stop(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_regenerate_access_key(
    app: AppHandle,
) -> Result<routing::RoutingStatus, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::routing::regenerate_access_key(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_read_logs(
    app: AppHandle,
    limit: usize,
) -> Result<Vec<routing::RoutingLogEntry>, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::routing::read_logs(app, limit))
        .await
        .map_err(display_err)
}

#[tauri::command]
pub(crate) async fn accounts_routing_test_request(
    app: AppHandle,
) -> Result<routing::RoutingProbeResult, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::routing::test_request(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_apply_codex_config(
    app: AppHandle,
    restart_codex: bool,
) -> Result<routing::RoutingStatus, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::preferences::routing_apply_codex_config(app, restart_codex)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_routing_restore_codex_config(
    app: AppHandle,
) -> Result<routing::RoutingStatus, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::routing::restore_codex_config(app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_refresh_profile_tokens_from_codex_home(
    app: AppHandle,
    codex_home: Option<String>,
    profile_id: Option<String>,
) -> Result<StoreView, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::tokens::refresh_profile_tokens_from_codex_home(app, codex_home, profile_id)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_refresh_all_profile_tokens(
    app: AppHandle,
    include_current: bool,
    threshold_secs: Option<u64>,
) -> Result<TokenRefreshBatchResult, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    super::tokens::refresh_all_profile_tokens(app, include_current, threshold_secs).await
}

#[tauri::command]
pub(crate) async fn accounts_is_codex_process_running() -> Result<bool, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || super::switching::is_codex_process_running())
        .await
        .map_err(display_err)
}

#[tauri::command]
pub(crate) async fn accounts_switch_profile(
    app: AppHandle,
    profile_id: String,
    codex_home: Option<String>,
    force: bool,
) -> Result<SwitchResult, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    super::switching::switch_profile(app, profile_id, codex_home, force).await
}

#[tauri::command]
pub(crate) async fn accounts_probe_usage(
    app: AppHandle,
    profile_id: String,
) -> Result<UsageProbeResult, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    super::usage::probe_usage(app, profile_id).await
}

#[tauri::command]
pub(crate) async fn accounts_consume_usage_reset(
    app: AppHandle,
    profile_id: String,
) -> Result<UsageResetResult, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    super::usage::consume_usage_reset(app, profile_id).await
}

#[tauri::command]
pub(crate) async fn accounts_export_all_accounts_bundle(
    app: AppHandle,
    output_path: String,
    password: String,
    include_conversations: bool,
    profile_ids: Option<Vec<String>>,
) -> Result<BundleManifest, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::migration::export_all_accounts_bundle(
            app,
            output_path,
            password,
            include_conversations,
            profile_ids,
        )
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_preview_bundle(
    bundle_path: String,
    password: String,
) -> Result<BundleManifest, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::migration::preview_bundle(bundle_path, password)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_import_accounts_bundle(
    app: AppHandle,
    bundle_path: String,
    password: String,
    restore_conversations: bool,
    codex_home: Option<String>,
) -> Result<ImportResult, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::migration::import_accounts_bundle(
            app,
            bundle_path,
            password,
            restore_conversations,
            codex_home,
        )
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_restore_backup(
    app: AppHandle,
    codex_home: Option<String>,
    backup_path: Option<String>,
) -> Result<String, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::config::restore_backup(app, codex_home, backup_path)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_load_codex_config_files(
    app: AppHandle,
    codex_home: Option<String>,
) -> Result<CodexConfigFiles, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::config::load_codex_config_files(app, codex_home)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_save_codex_config_file(
    app: AppHandle,
    codex_home: Option<String>,
    file_name: String,
    content: String,
) -> Result<CodexConfigFiles, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::config::save_codex_config_file(app, codex_home, file_name, content)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_format_codex_config_file(
    file_name: String,
    content: String,
) -> Result<String, String> {
    let _guard = runtime::OPERATIONS.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        super::config::format_codex_config_content(&file_name, &content)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_state(
    app: AppHandle,
) -> Result<auto_login::manager::AutoLoginState, String> {
    tauri::async_runtime::spawn_blocking(move || super::auto_login::cmd_state(&app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_batch(
    app: AppHandle,
    text: String,
    save: Option<bool>,
    join_api_pool: Option<bool>,
) -> Result<auto_login::manager::AutoLoginBatchResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        super::auto_login::cmd_batch(&app, text, save, join_api_pool)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_save_batch(
    app: AppHandle,
    text: String,
) -> Result<auto_login::manager::AutoLoginBatchResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        auto_login::ensure_manager(&app)?.save_batch(&text)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_saved_list(
    app: AppHandle,
) -> Result<Vec<auto_login::secrets::SavedLoginRow>, String> {
    tauri::async_runtime::spawn_blocking(move || super::auto_login::cmd_saved_list(&app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_start_saved(
    app: AppHandle,
    email: String,
    join_api_pool: Option<bool>,
) -> Result<auto_login::manager::AutoLoginState, String> {
    tauri::async_runtime::spawn_blocking(move || {
        super::auto_login::cmd_start_saved(&app, email, join_api_pool)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_reauth(
    app: AppHandle,
    email: String,
) -> Result<auto_login::manager::AutoLoginState, String> {
    tauri::async_runtime::spawn_blocking(move || super::auto_login::cmd_reauth(&app, email))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_change_twofa(
    app: AppHandle,
    email: String,
) -> Result<String, String> {
    super::auto_login::cmd_change_twofa(app, email).await
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_provide_code(
    app: AppHandle,
    email: String,
    url: Option<String>,
    code: Option<String>,
) -> Result<auto_login::manager::AutoLoginState, String> {
    tauri::async_runtime::spawn_blocking(move || {
        super::auto_login::cmd_provide_code(&app, email, url, code)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_cancel(
    app: AppHandle,
) -> Result<auto_login::manager::AutoLoginState, String> {
    tauri::async_runtime::spawn_blocking(move || super::auto_login::cmd_cancel(&app))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_remove(
    app: AppHandle,
    email: String,
) -> Result<Vec<auto_login::secrets::SavedLoginRow>, String> {
    tauri::async_runtime::spawn_blocking(move || super::auto_login::cmd_remove(&app, email))
        .await
        .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_set_enabled(
    app: AppHandle,
    email: String,
    enabled: bool,
) -> Result<Vec<auto_login::secrets::SavedLoginRow>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        super::auto_login::cmd_set_enabled(&app, email, enabled)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_save_settings(
    app: AppHandle,
    settings: auto_login::secrets::AutoLoginSettingsPatch,
) -> Result<auto_login::manager::AutoLoginState, String> {
    tauri::async_runtime::spawn_blocking(move || {
        super::auto_login::cmd_save_settings(&app, settings)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_read_screenshot(
    app: AppHandle,
    path: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        super::auto_login::cmd_read_screenshot(&app, path)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_open_screenshot(
    app: AppHandle,
    path: String,
    reveal: Option<bool>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        super::auto_login::cmd_open_screenshot(&app, path, reveal)
    })
    .await
    .map_err(display_err)?
}

#[tauri::command]
pub(crate) async fn accounts_auto_login_open_screenshots_dir(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        super::auto_login::cmd_open_screenshots_dir(&app)
    })
    .await
    .map_err(display_err)?
}
