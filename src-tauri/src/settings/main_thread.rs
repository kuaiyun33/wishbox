//! 切到主线程执行并带回结果（照 feat/snaptrans-backend 的 snaptrans/thread.rs 写法）

use std::sync::mpsc;
use std::time::Duration;

use tauri::AppHandle;

/// 等主线程任务的超时
const WAIT: Duration = Duration::from_secs(5);

/// 在主线程执行 `task` 并把结果带回来
///
/// 已在主线程（托盘菜单回调、窗口事件、Reopen）时就地执行，不排队等自己
pub(crate) fn on_main<T, F>(app: &AppHandle, task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    #[cfg(target_os = "macos")]
    if objc2::MainThreadMarker::new().is_some() {
        return Ok(task());
    }
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(task());
    })
    .map_err(|error| format!("无法切到主线程：{error}"))?;
    rx.recv_timeout(WAIT)
        .map_err(|_| "主线程没有响应".to_string())
}
