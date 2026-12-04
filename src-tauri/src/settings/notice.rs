//! 截图翻译后台通知，等待主窗口读回后交给应用内弹窗

use std::sync::Mutex;

use tauri::{AppHandle, Emitter, EventTarget, Manager, State, Webview};

use crate::applog::log_line;

use super::MAIN_LABEL;

/// 通知待取事件，不广播可能含剪贴板内容的正文
const EVENT_NOTICE: &str = "snaptrans://notice";

/// 主窗口尚未挂载或重载期间留存的通知
#[derive(Default)]
pub(crate) struct PendingNotices(Mutex<Vec<String>>);

/// 唤起主窗口并通知其读取待显示的文本
pub(crate) fn show(app: &AppHandle, message: String) {
    let state = app.state::<PendingNotices>();
    match state.0.lock() {
        Ok(mut pending) => pending.push(message),
        Err(_) => {
            log_line!("[settings] 截图翻译通知队列不可用");
            return;
        }
    }
    if let Err(error) = super::reveal_main(app, "snaptrans:notice") {
        log_line!("[settings] 显示截图翻译通知时唤起主窗口失败：{error}");
    }
    if let Err(error) = app.emit_to(EventTarget::webview_window(MAIN_LABEL), EVENT_NOTICE, ()) {
        log_line!("[settings] 发送截图翻译通知失败：{error}");
    }
}

/// 仅主窗口可取走尚未显示的通知
#[tauri::command]
pub(crate) fn settings_take_snaptrans_notices(
    webview: Webview,
    notices: State<'_, PendingNotices>,
) -> Result<Vec<String>, String> {
    if webview.label() != MAIN_LABEL {
        return Err("截图翻译通知仅允许在主窗口读取".to_string());
    }
    let mut pending = notices
        .0
        .lock()
        .map_err(|_| "截图翻译通知队列不可用".to_string())?;
    Ok(std::mem::take(&mut *pending))
}
