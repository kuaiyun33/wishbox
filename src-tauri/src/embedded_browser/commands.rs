//! 全局共用内置浏览器（Tauri 原生 WKWebView）Tauri IPC 命令，供应用内所有模块复用。

use serde::Deserialize;
use tauri::AppHandle;

use super::{BrowserSessionOptions, EmbeddedSessionInfo};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenEmbeddedBrowserInput {
    pub id: String,
    pub title: Option<String>,
    pub url: String,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub visible: Option<bool>,
    pub persistent: Option<bool>,
    pub hide_on_close: Option<bool>,
    pub mute_when_hidden: Option<bool>,
    pub cdp_port: Option<u16>,
}

async fn blocking<F, T>(task: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| format!("内置浏览器任务中断：{e}"))?
}

/// 列出当前活跃的所有内置浏览器会话。
#[tauri::command]
pub(crate) async fn embedded_browser_list(app: AppHandle) -> Result<Vec<EmbeddedSessionInfo>, String> {
    blocking(move || Ok(super::list_sessions(&app))).await
}

/// 打开或复用一个独立分舱的内置浏览器窗口（可选同时开启本地回环 CDP 兼容桥接）。
#[tauri::command]
pub(crate) async fn embedded_browser_open(
    app: AppHandle,
    input: OpenEmbeddedBrowserInput,
) -> Result<EmbeddedSessionInfo, String> {
    blocking(move || {
        let mut opts = BrowserSessionOptions::new(
            input.id.clone(),
            input
                .title
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("随心百宝 · {}", input.id)),
            input.url,
        );
        if let Some(w) = input.width {
            opts.width = w;
        }
        if let Some(h) = input.height {
            opts.height = h;
        }
        opts.visible = input.visible.unwrap_or(true);
        opts.persistent = input.persistent.unwrap_or(true);
        opts.hide_on_close = input.hide_on_close.unwrap_or(true);
        opts.mute_when_hidden = input.mute_when_hidden.unwrap_or(true);

        let info = super::ensure_session(&app, opts)?;
        if let Some(port) = input.cdp_port {
            if port >= 1024 {
                super::cdp_bridge::ensure_bridge(&app, &info.id, port)?;
            }
        }
        Ok(super::get_session_info(&app, &info.id).unwrap_or(info))
    })
    .await
}

/// 将指定内置浏览器会话切到前台显示。
#[tauri::command]
pub(crate) async fn embedded_browser_show(
    app: AppHandle,
    id: String,
) -> Result<EmbeddedSessionInfo, String> {
    blocking(move || super::show_session(&app, &id)).await
}

/// 将指定内置浏览器会话隐藏至纯后台静默运行。
#[tauri::command]
pub(crate) async fn embedded_browser_hide(
    app: AppHandle,
    id: String,
) -> Result<EmbeddedSessionInfo, String> {
    blocking(move || super::hide_session(&app, &id)).await
}

/// 关闭并释放指定内置浏览器会话（持久化 Cookie 仍保留）。
#[tauri::command]
pub(crate) async fn embedded_browser_close(app: AppHandle, id: String) -> Result<bool, String> {
    blocking(move || super::close_session(&app, &id)).await
}
