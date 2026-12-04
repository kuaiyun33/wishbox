//! 菜单栏托盘（规格 §6.3、§7）
//!
//! 菜单从上到下：截图翻译、翻译剪贴板、显示上次结果、—、主窗口、设置…、—、退出 随心百宝。
//! 「打开图片翻译…」「翻译历史」不做（§14）。隐藏 Dock 后靠它找回应用。
//! 左键单击打开主窗口，右键弹菜单（见 click_action）；「显示菜单栏图标」关掉时 set_visible(false)。
//! 菜单回调、托盘事件回调都在主线程执行：会阻塞或要等主线程的动作都挪到后台线程。
//! 菜单上显示的快捷键只在该槽位 register() 返回 Ok 时显示（§6.3：accelerator 字符串解析失败会被
//! 静默丢掉，tauri 2.12.4 src/menu/normal.rs L34，所以以注册结果为准）。

use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Wry};

use super::HotkeyStatusSet;
use crate::applog::log_line;

const ID_CAPTURE: &str = "tray-capture";
const ID_CLIPBOARD: &str = "tray-clipboard";
const ID_TOGGLE_RESULT: &str = "tray-toggle-result";
const ID_OPEN_MAIN: &str = "tray-open-main";
const ID_SETTINGS: &str = "tray-settings";
const ID_QUIT: &str = "tray-quit";
/// 托盘 id（AppHandle::tray_by_id 用）
const TRAY_ID: &str = "main-tray";
const TOOLTIP: &str = "随心百宝 · 点击打开主窗口";

/// 托盘图标上一次鼠标事件该做什么
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClickAction {
    /// 打开或显示主窗口
    OpenMain,
    /// 什么也不做（右键菜单由 tray-icon 自己弹，左键按下、中键都不处理）
    Ignore,
}

/// 托盘点击分派：只有左键抬起（Up）打开主窗口
///
/// 注：tray-icon 0.25.1 src/platform_impl/macos/mod.rs：mouseDown: 发 Left/Down 后调 on_tray_click
/// （L319–331），mouseUp: 先取消按钮高亮再发 Left/Up（L333–347）；rightMouseDown: 发 Right/Down 后
/// on_tray_click（L349–361）在 menu_on_right_click 时 setMenu + performClick 弹菜单（L468–493）。
/// menu_on_right_click 默认 true（tray-icon src/lib.rs L255），tauri 2.12.4 TrayIconBuilder 没有改它的
/// 方法，所以右键菜单不用自己弹。选 Up：按下时按钮高亮、抬起时才取消（L337），抬起再开窗口
/// 和一次完整单击对应；Down 和 Up 每次单击各来一次，只认一种才不会开两次
fn click_action(button: MouseButton, state: MouseButtonState) -> ClickAction {
    match (button, state) {
        (MouseButton::Left, MouseButtonState::Up) => ClickAction::OpenMain,
        _ => ClickAction::Ignore,
    }
}

/// 要随快捷键变化更新显示的 3 个菜单项
pub(crate) struct TrayItems {
    capture: MenuItem<Wry>,
    clipboard: MenuItem<Wry>,
    toggle_result: MenuItem<Wry>,
}

/// 菜单上要显示的快捷键（只放已注册的）
pub(crate) struct TrayAccelerators {
    capture: Option<String>,
    clipboard: Option<String>,
    toggle_result: Option<String>,
}

impl TrayAccelerators {
    pub(crate) fn from_status(set: &HotkeyStatusSet) -> Self {
        let shown = |status: &crate::snaptrans::HotkeyStatus| {
            if status.registered {
                status.accelerator.clone()
            } else {
                None
            }
        };
        Self {
            capture: shown(&set.capture),
            clipboard: shown(&set.clipboard),
            toggle_result: shown(&set.toggle_result),
        }
    }
}

/// 建托盘；失败返回 Err，由调用方记警告（启动时托盘失败不隐藏 Dock）
///
/// 注：visible 为「显示菜单栏图标」；为 false 时建好后马上 set_visible(false)
/// （tauri 2.12.4 TrayIconBuilder 没有 visible 选项，src/tray/mod.rs L544 只有 TrayIcon::set_visible）
pub(crate) fn build(
    app: &AppHandle,
    accelerators: &TrayAccelerators,
    visible: bool,
) -> Result<TrayItems, String> {
    let make = || -> tauri::Result<TrayItems> {
        let capture = MenuItem::with_id(
            app,
            ID_CAPTURE,
            "截图翻译",
            true,
            accelerators.capture.as_deref(),
        )?;
        let clipboard = MenuItem::with_id(
            app,
            ID_CLIPBOARD,
            "翻译剪贴板",
            true,
            accelerators.clipboard.as_deref(),
        )?;
        let toggle_result = MenuItem::with_id(
            app,
            ID_TOGGLE_RESULT,
            "显示上次结果",
            true,
            accelerators.toggle_result.as_deref(),
        )?;
        let separator_top = PredefinedMenuItem::separator(app)?;
        let open = MenuItem::with_id(app, ID_OPEN_MAIN, "主窗口", true, None::<&str>)?;
        let settings = MenuItem::with_id(app, ID_SETTINGS, "设置…", true, Some("CmdOrCtrl+,"))?;
        let separator_bottom = PredefinedMenuItem::separator(app)?;
        let quit = MenuItem::with_id(app, ID_QUIT, "退出 随心百宝", true, Some("CmdOrCtrl+Q"))?;
        let menu = Menu::with_items(
            app,
            &[
                &capture,
                &clipboard,
                &toggle_result,
                &separator_top,
                &open,
                &settings,
                &separator_bottom,
                &quit,
            ],
        )?;
        // 复用应用的 32×32 图标，关闭模板渲染以保留原图外观；macOS 托盘按 18pt 高度显示。
        let tray = TrayIconBuilder::<Wry>::with_id(TRAY_ID)
            .icon(tauri::include_image!("icons/32x32.png"))
            .icon_as_template(false)
            .tooltip(TOOLTIP)
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(on_menu_event)
            .on_tray_icon_event(on_tray_icon_event)
            .build(app)?;
        log_line!("[tray] 已创建 id={TRAY_ID} visible={visible}");
        // 注：隐藏失败不算建托盘失败（托盘已经在了），只记日志
        if !visible {
            match tray.set_visible(false) {
                Ok(()) => log_line!("[settings] 显示菜单栏图标已关，托盘建好后隐藏"),
                Err(error) => log_line!("[settings] 显示菜单栏图标已关，但隐藏托盘失败：{error}"),
            }
        }
        Ok(TrayItems {
            capture,
            clipboard,
            toggle_result,
        })
    };
    make().map_err(|error| {
        log_line!("[tray] 创建失败：{error}");
        format!("托盘创建失败：{error}")
    })
}

/// 快捷键变化后更新菜单上显示的快捷键
///
/// 注：set_accelerator 会同步切主线程（tauri src/menu/mod.rs L26–40），调用方不能持有设置锁
pub(crate) fn refresh(items: &TrayItems, accelerators: &TrayAccelerators) -> Result<(), String> {
    let pairs = [
        (&items.capture, &accelerators.capture),
        (&items.clipboard, &accelerators.clipboard),
        (&items.toggle_result, &accelerators.toggle_result),
    ];
    for (item, accelerator) in pairs {
        item.set_accelerator(accelerator.as_deref())
            .map_err(|error| format!("更新托盘菜单快捷键失败：{error}"))?;
    }
    Ok(())
}

/// 显示或隐藏菜单栏图标（「显示菜单栏图标」设置）
///
/// 注：TrayIcon::set_visible 会同步切主线程（tauri 2.12.4 src/tray/mod.rs L544–546）；
/// tray-icon 0.25.1 隐藏时移除 NSStatusItem、显示时按原属性重建（platform_impl/macos/mod.rs L176–188）
pub(crate) fn set_visible(app: &AppHandle, visible: bool) -> Result<(), String> {
    let tray = app
        .tray_by_id(TRAY_ID)
        .ok_or_else(|| "托盘没有建起来".to_string())?;
    tray.set_visible(visible)
        .map_err(|error| format!("切换菜单栏图标失败：{error}"))?;
    log_line!("[settings] 菜单栏图标 set_visible({visible})");
    Ok(())
}

/// 托盘图标的鼠标事件（主线程回调）
///
/// 注：左键抬起时走和菜单「主窗口」相同的 show_main；tauri 回调时持有托盘监听表的锁
/// （tauri 2.12.4 src/app.rs L2783–2789），这里不能再注册或取托盘监听
fn on_tray_icon_event(tray: &TrayIcon<Wry>, event: TrayIconEvent) {
    let TrayIconEvent::Click {
        button,
        button_state,
        ..
    } = event
    else {
        return;
    };
    if click_action(button, button_state) == ClickAction::OpenMain
        && let Err(error) = super::show_main(tray.app_handle(), None, "tray:左键")
    {
        log_line!("[settings] 托盘左键打开主窗口失败：{error}");
    }
}

/// 在后台线程执行需要等待系统回调、翻译结果或窗口读回的托盘操作
fn in_background(app: &AppHandle, task: fn(&AppHandle)) {
    let app = app.clone();
    // 不等结果，丢掉句柄不会取消任务
    drop(tauri::async_runtime::spawn_blocking(move || task(&app)));
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    let result = match event.id().as_ref() {
        ID_CAPTURE => {
            in_background(app, crate::snaptrans::start_from_hotkey);
            Ok(())
        }
        ID_CLIPBOARD => {
            in_background(app, crate::snaptrans::translate_clipboard_from_ui);
            Ok(())
        }
        ID_TOGGLE_RESULT => {
            in_background(app, crate::snaptrans::toggle_result_from_ui);
            Ok(())
        }
        ID_OPEN_MAIN => super::show_main(app, None, "tray:主窗口"),
        ID_SETTINGS => super::show_main(app, Some("general"), "tray:设置"),
        ID_QUIT => {
            app.exit(0);
            Ok(())
        }
        _ => Ok(()),
    };
    if let Err(error) = result {
        log_line!("[settings] 托盘菜单执行失败：{error}");
    }
}

#[cfg(test)]
mod tests {
    use tauri::tray::{MouseButton, MouseButtonState};

    use super::{ClickAction, click_action};

    #[test]
    fn only_left_up_opens_main() {
        assert_eq!(
            click_action(MouseButton::Left, MouseButtonState::Up),
            ClickAction::OpenMain
        );
        for (button, state) in [
            (MouseButton::Left, MouseButtonState::Down),
            (MouseButton::Right, MouseButtonState::Down),
            (MouseButton::Right, MouseButtonState::Up),
            (MouseButton::Middle, MouseButtonState::Down),
            (MouseButton::Middle, MouseButtonState::Up),
        ] {
            assert_eq!(click_action(button, state), ClickAction::Ignore);
        }
    }
}
