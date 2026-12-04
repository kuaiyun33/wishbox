//! 浏览器页面的 IPC 边界；发现应用和系统绑定操作归属系统模型。

use super::{BrowserBindings, BrowserSnapshot, SetDefaultResult};
use tauri::WebviewWindow;

async fn run_on_worker<T: Send + 'static>(
    window: &WebviewWindow,
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    if window.label() != "main" {
        return Err("只能在主窗口管理默认浏览器".to_string());
    }
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|_| "浏览器后台任务异常".to_string())?
}

/// 读取本机浏览器列表及现有系统绑定。
#[tauri::command]
pub async fn browser_read(window: WebviewWindow) -> Result<BrowserSnapshot, String> {
    run_on_worker(&window, super::snapshot).await
}

/// 只读系统绑定，用于主窗口重新获得焦点时同步。
#[tauri::command]
pub async fn browser_read_bindings(window: WebviewWindow) -> Result<BrowserBindings, String> {
    run_on_worker(&window, || Ok(super::read_bindings())).await
}

/// 请求设为默认浏览器，返回系统确认后的实际绑定。
#[tauri::command]
pub async fn browser_select_default(
    window: WebviewWindow,
    bundle_id: String,
) -> Result<SetDefaultResult, String> {
    run_on_worker(&window, move || super::set_default(&bundle_id)).await
}

/// 打开列表中已发现的浏览器。
#[tauri::command]
pub async fn browser_launch(window: WebviewWindow, bundle_id: String) -> Result<(), String> {
    run_on_worker(&window, move || super::open(&bundle_id)).await
}
