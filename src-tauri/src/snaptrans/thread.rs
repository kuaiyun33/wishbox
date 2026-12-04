use std::sync::mpsc;
use std::time::{Duration, Instant};

use tauri::AppHandle;

/// 等系统回调、主线程任务的超时（规格 §7.5【提案】5 秒）
pub(crate) const WAIT: Duration = Duration::from_secs(5);

/// 在主线程执行并把结果带回来
///
/// 注：用 Tauri 的 run_on_main_thread；当前已在主线程时 Tauri 会就地执行。
/// 调用方本身不能在主线程上等待别的主线程事件
pub(crate) fn on_main<T, F>(app: &AppHandle, task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(task());
    })
    .map_err(|error| format!("无法切到主线程：{error}"))?;
    rx.recv_timeout(WAIT)
        .map_err(|_| "主线程没有响应".to_string())
}

/// 轮询直到条件成立或超时，返回最后是否成立
///
/// 注：只能在后台线程调用；窗口销毁要靠主线程事件循环推进
pub(crate) fn wait_until(mut done: impl FnMut() -> bool, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
