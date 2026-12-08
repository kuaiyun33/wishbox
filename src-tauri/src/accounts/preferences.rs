use super::*;

/// 保存通过扫描验证的 Codex 目录
pub(crate) fn set_codex_home(app: AppHandle, codex_home: String) -> Result<CodexHomeScan, String> {
    let path = resolve_codex_home(&app, Some(codex_home))?;
    let scan = scan_codex_home_path(&path)?;
    let mut store = load_store(&app)?;
    store.settings.codex_home = Some(path.to_string_lossy().to_string());
    save_store_with_trigger(&app, &store, "set_codex_home", None)?;
    Ok(scan)
}

pub(crate) fn save_proxy_settings(
    app: AppHandle,
    enabled: bool,
    url: String,
) -> Result<StoreView, String> {
    let mut store = load_store(&app)?;
    let normalized = normalize_proxy_url(&url)?;
    if enabled && normalized.is_empty() {
        return Err("启用代理时必须填写代理地址".to_string());
    }
    store.settings.probe_proxy = ProxySettings {
        enabled,
        url: normalized,
    };
    if let Ok(codex_home) = resolve_codex_home(&app, store.settings.codex_home.clone()) {
        sync_codex_proxy_env_file(&codex_home, &store.settings.probe_proxy)?;
    }
    push_event(
        &mut store,
        "info",
        if enabled {
            "已保存代理设置并同步 Codex .env"
        } else {
            "已关闭代理并同步 Codex .env"
        },
    );
    save_store_with_trigger(&app, &store, "save_proxy_settings", None)?;
    Ok(store_view(store))
}

pub(crate) fn open_codex_home(app: AppHandle, codex_home: Option<String>) -> Result<(), String> {
    let path = resolve_codex_home(&app, codex_home)?;
    if !path.exists() {
        return Err(format!("目录不存在：{}", path.to_string_lossy()));
    }
    open_path_in_file_manager(&path)
}

pub(crate) fn open_logs_directory(app: AppHandle) -> Result<(), String> {
    let path = app_data_dir(&app)?.join(APP_LOG_DIR);
    fs::create_dir_all(&path).map_err(display_err)?;
    open_path_in_file_manager(&path)
}

pub(crate) fn save_auto_settings(
    app: AppHandle,
    auto_token_refresh_enabled: bool,
    auto_refresh_interval_secs: u64,
    background_token_refresh_enabled: bool,
    background_token_refresh_interval_secs: u64,
    token_refresh_threshold_secs: u64,
    auto_probe_enabled: bool,
    auto_probe_interval_secs: u64,
) -> Result<StoreView, String> {
    let mut store = load_store(&app)?;
    let _ = auto_token_refresh_enabled;
    store.settings.auto_token_refresh_enabled = false;
    store.settings.auto_refresh_interval_secs = clamp_interval(auto_refresh_interval_secs);
    store.settings.background_token_refresh_enabled = background_token_refresh_enabled;
    store.settings.background_token_refresh_interval_secs =
        clamp_background_token_refresh_interval(background_token_refresh_interval_secs);
    store.settings.token_refresh_threshold_secs =
        clamp_token_refresh_threshold(token_refresh_threshold_secs);
    store.settings.auto_probe_enabled = auto_probe_enabled;
    store.settings.auto_probe_interval_secs = clamp_interval(auto_probe_interval_secs);
    push_event(&mut store, "info", "已保存自动刷新设置");
    save_store_with_trigger(&app, &store, "save_auto_settings", None)?;
    Ok(store_view(store))
}

pub(crate) fn routing_apply_codex_config(
    app: AppHandle,
    restart_codex: bool,
) -> Result<routing::RoutingStatus, String> {
    let codex_runtime = restart_codex.then(collect_codex_process_snapshot);
    let status = routing::apply_codex_config(app.clone())?;
    let Some(codex_runtime) = codex_runtime.filter(CodexProcessSnapshot::is_running) else {
        return Ok(status);
    };
    let proxy = load_store(&app)?.settings.probe_proxy;
    let mut relaunch_guard = CodexRelaunchGuard::default();
    relaunch_guard.arm(codex_runtime.clone(), Some(proxy));
    terminate_codex_processes(&codex_runtime)?;
    relaunch_guard.relaunch()?;
    thread::sleep(Duration::from_millis(800));
    routing::status(app)
}
