//! 屏幕录制权限（规格 §3）
//!
//! 注：平台范围 macOS；其他平台读回未授权

use tauri::AppHandle;

use super::ScreenPermission;

/// 系统设置「录屏与系统录音」面板的地址（规格 §3.1；能否直达面板见规格 U4）
#[cfg(target_os = "macos")]
const SCREEN_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// 只做 preflight，不弹窗
#[cfg(target_os = "macos")]
pub fn permission() -> ScreenPermission {
    ScreenPermission {
        granted: objc2_core_graphics::CGPreflightScreenCaptureAccess(),
    }
}

/// 请求权限，再 preflight 一次，以读回为准
///
/// 注：请求放在主线程执行（会触发系统弹窗；之前拒绝过的不会再弹）
#[cfg(target_os = "macos")]
pub fn request_permission(app: &AppHandle) -> Result<ScreenPermission, String> {
    super::thread::on_main(app, || {
        let _ = objc2_core_graphics::CGRequestScreenCaptureAccess();
    })?;
    Ok(permission())
}

/// 用 NSWorkspace 打开系统设置；openURL 返回 false 时报错
///
/// 注：在主线程执行
#[cfg(target_os = "macos")]
pub fn open_screen_settings(app: &AppHandle) -> Result<(), String> {
    let opened = super::thread::on_main(app, || {
        let text = objc2_foundation::NSString::from_str(SCREEN_SETTINGS_URL);
        let Some(url) = objc2_foundation::NSURL::URLWithString(&text) else {
            return false;
        };
        objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url)
    })?;
    if opened {
        Ok(())
    } else {
        Err("无法打开系统设置".to_string())
    }
}

#[cfg(not(target_os = "macos"))]
pub fn permission() -> ScreenPermission {
    ScreenPermission { granted: false }
}

#[cfg(not(target_os = "macos"))]
pub fn request_permission(_app: &AppHandle) -> Result<ScreenPermission, String> {
    Ok(permission())
}

#[cfg(not(target_os = "macos"))]
pub fn open_screen_settings(_app: &AppHandle) -> Result<(), String> {
    Err("无法打开系统设置".to_string())
}
