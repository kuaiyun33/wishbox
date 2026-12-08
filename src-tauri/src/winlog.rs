//! 窗口与应用激活状态的证据日志（排查「按截图快捷键时主窗口先出来」）
//!
//! 每行写：应用是否活动（isActive）、activationPolicy、是否隐藏（isHidden）、keyWindow、
//! mainWindow、最前面的应用（NSWorkspace.frontmostApplication），以及本应用每个窗口的
//! visible / key / main / level。时间戳由 applog 加在行首（UTC）。
//! AppKit 只能在主线程读：已在主线程时就地读，否则排到主线程，最多等 READ_WAIT

use std::sync::OnceLock;

use tauri::AppHandle;

use crate::applog::log_line;

/// 控制窗口焦点/激活调试日志开关的环境变量名（默认关闭）
const DEBUG_ENV: &str = "WISHBOX_DEBUG_WINSTATE";

/// 从后台线程读状态时最多等主线程多久
#[cfg(target_os = "macos")]
const READ_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// 解析调试开关环境变量值；仅 `"1"` / `"true"` / `"yes"`（忽略大小写与首尾空白）为开启
fn parse_flag(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed == "1"
        || trimmed.eq_ignore_ascii_case("true")
        || trimmed.eq_ignore_ascii_case("yes")
}

/// 是否开启窗口焦点/激活调试日志（读取 `WISHBOX_DEBUG_WINSTATE`，默认关闭）
pub(crate) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var(DEBUG_ENV)
            .map(|value| parse_flag(&value))
            .unwrap_or(false)
    })
}

/// 写一行状态快照；stage 写明是哪一步、谁调用的
pub(crate) fn log(app: &AppHandle, stage: &str) {
    if !enabled() {
        return;
    }
    match read(app) {
        Ok(text) => log_line!("[winstate] {stage}：{text}"),
        Err(error) => log_line!("[winstate] {stage}：读取失败：{error}"),
    }
}

#[cfg(target_os = "macos")]
fn read(app: &AppHandle) -> Result<String, String> {
    use objc2::MainThreadMarker;
    use std::sync::mpsc;

    if let Some(mtm) = MainThreadMarker::new() {
        return Ok(describe(mtm));
    }
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let text = match MainThreadMarker::new() {
            Some(mtm) => describe(mtm),
            None => "不在主线程".to_string(),
        };
        let _ = tx.send(text);
    })
    .map_err(|error| format!("无法切到主线程：{error}"))?;
    rx.recv_timeout(READ_WAIT)
        .map_err(|_| "主线程没有及时响应".to_string())
}

#[cfg(not(target_os = "macos"))]
fn read(_app: &AppHandle) -> Result<String, String> {
    Ok("非 macOS，不读窗口状态".to_string())
}

/// 拼状态文本；只在主线程调用
#[cfg(target_os = "macos")]
fn describe(mtm: objc2::MainThreadMarker) -> String {
    use objc2_app_kit::{NSApplication, NSWorkspace};

    let ns_app = NSApplication::sharedApplication(mtm);
    let key = ns_app
        .keyWindow()
        .map(|window| window.title().to_string())
        .unwrap_or_else(|| "无".to_string());
    let main = ns_app
        .mainWindow()
        .map(|window| window.title().to_string())
        .unwrap_or_else(|| "无".to_string());
    let front = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|running| running.localizedName())
        .map(|name| name.to_string())
        .unwrap_or_else(|| "未知".to_string());
    let mut parts = vec![format!(
        "active={} policy={} hidden={} key=「{key}」 main=「{main}」 front=「{front}」",
        ns_app.isActive(),
        policy_name(ns_app.activationPolicy()),
        ns_app.isHidden()
    )];
    for window in ns_app.windows().iter() {
        parts.push(format!(
            "「{}」visible={} key={} main={} level={}",
            window.title(),
            window.isVisible(),
            window.isKeyWindow(),
            window.isMainWindow(),
            window.level()
        ));
    }
    parts.join("，")
}

/// activationPolicy 的名字：regular / accessory / prohibited / unknown(n)
#[cfg(target_os = "macos")]
pub(crate) fn policy_name(policy: objc2_app_kit::NSApplicationActivationPolicy) -> String {
    use objc2_app_kit::NSApplicationActivationPolicy as Policy;
    if policy == Policy::Regular {
        "regular".to_string()
    } else if policy == Policy::Accessory {
        "accessory".to_string()
    } else if policy == Policy::Prohibited {
        "prohibited".to_string()
    } else {
        format!("unknown({})", policy.0)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_flag;

    #[test]
    fn parse_flag_accepts_truthy_values_case_insensitively() {
        for raw in ["1", " 1 ", "true", "TRUE", "True", " true\n", "yes", "YES", "Yes"] {
            assert!(parse_flag(raw), "期望 {raw:?} 解析为开启");
        }
    }

    #[test]
    fn parse_flag_rejects_falsy_and_unknown_values() {
        for raw in ["", "   ", "0", "false", "FALSE", "no", "NO", "off", "on", "2", "true1", "y"] {
            assert!(!parse_flag(raw), "期望 {raw:?} 解析为关闭");
        }
    }
}
