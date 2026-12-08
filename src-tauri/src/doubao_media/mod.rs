//! 随心百宝 · 豆包媒体网关模块（macOS 原生适配：隔离无头豆包 Seedream 5.5 + 火山方舟 Seed-Audio-1.5 + 语音 TTS + 本地零依赖 SFX + MCP 一键接入）。

pub(crate) mod alerts;
pub(crate) mod commands;
pub(crate) mod mcp_setup;
pub(crate) mod models;
pub(crate) mod runtime;
pub(crate) mod store;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use tauri::AppHandle;

use models::DoubaoMediaState;

/// 构建完整豆包媒体网关运行态快照。
pub(crate) fn build_state(app: &AppHandle) -> Result<DoubaoMediaState, String> {
    let config = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let env = runtime::detect_runtime_env(app, &config)?;
    let voice_credentials = store::read_voice_credentials_summary(&data_dir);
    let ark_pool = runtime::read_ark_pool_state_fast(&data_dir);
    let (worker, gateway, account_pool) = runtime::inspect_live_statuses(
        app,
        &data_dir,
        &config,
        &ark_pool,
        voice_credentials.configured,
    );
    alerts::sync_from_live_state(app, &config, &account_pool, &gateway, &ark_pool);

    let mcp_script_path = PathBuf::from(&env.engine_dir)
        .join("mcp_server.mjs")
        .display()
        .to_string();
    let cli_script_path = PathBuf::from(&env.engine_dir)
        .join("media_cli.mjs")
        .display()
        .to_string();
    let mcp_clients = mcp_setup::list_mcp_clients(&mcp_script_path);
    let mcp_command = if env.node_bin.is_empty() {
        format!("node {mcp_script_path}")
    } else {
        format!("{} {mcp_script_path}", env.node_bin)
    };

    Ok(DoubaoMediaState {
        config,
        voice_credentials,
        env,
        worker,
        account_pool,
        gateway,
        ark_pool,
        autostart_enabled: runtime::is_autostart_enabled(),
        autostart_plist_path: runtime::autostart_plist_path().display().to_string(),
        mcp_clients,
        mcp_command,
        mcp_script_path,
        cli_script_path,
        last_error: runtime::get_last_error(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    })
}

/// 应用启动时后台恢复上次已启用的豆包媒体网关并启动异常告警监听（绝不阻塞主窗口首屏）。
pub(crate) fn init(app: AppHandle) {
    alerts::start_monitor(app.clone());
    std::thread::Builder::new()
        .name("doubao-media-init".to_string())
        .spawn(move || {
            let Ok(cfg) = store::load_config(&app) else {
                return;
            };
            if !cfg.enabled {
                return;
            }
            alerts::mark_boot_grace();
            alerts::set_gateway_manually_stopped(false);
            if let Err(e) = runtime::start_worker(&app, false) {
                runtime::set_last_error(Some(e.clone()));
                runtime::push_activity("warn", "init", format!("自动拉起隔离工位失败：{e}"), None);
            }
            if let Err(e) = runtime::start_gateway(&app) {
                runtime::set_last_error(Some(e.clone()));
                runtime::push_activity("warn", "init", format!("自动拉起本地媒体网关失败：{e}"), None);
            }
        })
        .ok();
}

/// 应用退出时停止异常告警提示音，并按配置清理网关与隔离工位进程（开启开机自启、显式关闭 `stop_on_exit` 或开发热重载模式时保留后台常驻）。
pub(crate) fn shutdown(app: &AppHandle) {
    alerts::shutdown(app);
    // 开发环境（tauri dev）热重载 Rust 时保留后台隔离工位与网关，避免频繁开关浏览器中断体验
    if cfg!(debug_assertions) {
        return;
    }
    let Ok(cfg) = store::load_config(app) else {
        return;
    };
    if !cfg.stop_on_exit || runtime::is_autostart_enabled() {
        return;
    }
    let _ = runtime::stop_gateway(app);
    let _ = runtime::stop_worker(app);
}
