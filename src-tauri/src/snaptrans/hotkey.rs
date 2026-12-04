//! 全局快捷键的插件与分派（规格 §5；settings 规格 §5、§6.7）
//!
//! 注：用 tauri-plugin-global-shortcut 2.4.1，只在 Rust 侧注册。4 个槽位的注册、持久化
//! （snaptrans.json）都在设置模块 settings/hotkeys.rs，这里不再自己读写文件（settings 规格 SQ5）；
//! snaptrans_hotkey_status / snaptrans_set_hotkey 只是「截图翻译」槽位的薄包装，走同一套逻辑

use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Wry};
use tauri_plugin_global_shortcut::{Builder, ShortcutState};

use super::HotkeyStatus;
use crate::applog::log_line;
use crate::settings::{self, HotkeySlot};

/// 快捷键插件；按下（Pressed）时到后台线程按槽位分派
///
/// 注：回调在主线程（global-hotkey 的事件回调）。分派要等设置锁、动作要等系统回调，
/// 所以整个挪到后台线程；暂停中（录键）和找不到槽位时什么也不做
pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new()
        .with_handler(|app, shortcut, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            let app = app.clone();
            let shortcut = *shortcut;
            // 遮罩期间临时注册的 Esc（overlay.rs register_escape），不走槽位
            if super::overlay::is_escape(&shortcut) {
                log_line!("[hotkey] 按下 Esc（遮罩期间的临时快捷键）");
                drop(tauri::async_runtime::spawn_blocking(move || {
                    super::overlay::escape_pressed(&app)
                }));
                return;
            }
            log_line!("[hotkey] 按下 {shortcut}");
            // 不等结果，丢掉句柄不会取消任务
            drop(tauri::async_runtime::spawn_blocking(
                move || match settings::hotkey_slot_for(&app, &shortcut) {
                    Some(slot) => {
                        log_line!("[hotkey] {shortcut} 对应槽位 {slot:?}");
                        run_slot(&app, slot);
                    }
                    None => {
                        log_line!("[hotkey] {shortcut} 没有对应槽位（录键暂停中或已改键），忽略")
                    }
                },
            ));
        })
        .build()
}

/// 各槽位的动作
///
/// 注：在后台线程调用
fn run_slot(app: &AppHandle, slot: HotkeySlot) {
    match slot {
        HotkeySlot::Capture => super::overlay::start_from_hotkey(app),
        HotkeySlot::Recapture => super::overlay::recapture(app),
        HotkeySlot::Clipboard => super::translate::translate_clipboard_from_ui(app),
        HotkeySlot::ToggleResult => super::translate::toggle_result_from_ui(app),
    }
}

/// 读「截图翻译」快捷键状态
///
/// 注：registered 是最近一次 register() 的结果，只有返回 Ok 才算已注册；
/// 不代表系统层面没被别的应用占用
pub fn hotkey_status(app: &AppHandle) -> Result<HotkeyStatus, String> {
    Ok(settings::hotkey_statuses(app)?
        .get(HotkeySlot::Capture)
        .clone())
}

/// 改「截图翻译」快捷键，None 表示取消；和 settings_set_hotkey(capture) 是同一套
///
/// 注：解析失败、没有修饰键、和其他槽位重复时返回 Err；register 失败时恢复旧的、不写设置，
/// 返回新快捷键、registered = false 和错误
pub fn set_hotkey(app: &AppHandle, accelerator: Option<String>) -> Result<HotkeyStatus, String> {
    Ok(settings::set_hotkey(app, HotkeySlot::Capture, accelerator)?
        .get(HotkeySlot::Capture)
        .clone())
}
