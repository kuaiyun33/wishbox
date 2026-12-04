//! Dock 显示：NSApplication activationPolicy 的切换与读回（规格 §6.2）
//!
//! 平台范围：macOS；其他平台返回 "unknown" / Err。所有函数必须在主线程调用。

/// 读回当前 activationPolicy：regular / accessory / prohibited / unknown
#[cfg(target_os = "macos")]
pub(crate) fn read() -> String {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    match MainThreadMarker::new() {
        Some(mtm) => name(NSApplication::sharedApplication(mtm).activationPolicy()).to_string(),
        None => "unknown".to_string(),
    }
}

/// 切到 Accessory（不占 Dock）或 Regular，成败只看读回
#[cfg(target_os = "macos")]
pub(crate) fn set(accessory: bool) -> Result<(), String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy as Policy};
    let mtm = MainThreadMarker::new().ok_or("切换 Dock 显示必须在主线程")?;
    let app = NSApplication::sharedApplication(mtm);
    let want = if accessory {
        Policy::Accessory
    } else {
        Policy::Regular
    };
    let accepted = app.setActivationPolicy(want);
    let back = app.activationPolicy();
    if back == want {
        Ok(())
    } else {
        Err(format!(
            "切换 Dock 显示失败：请求 {}，系统返回 {accepted}，读回 {}",
            name(want),
            name(back)
        ))
    }
}

/// 激活应用（最低系统 14.0，`activate` 可直接用，规格 §6.2）
#[cfg(target_os = "macos")]
pub(crate) fn activate() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).activate();
    }
}

#[cfg(target_os = "macos")]
fn name(policy: objc2_app_kit::NSApplicationActivationPolicy) -> &'static str {
    use objc2_app_kit::NSApplicationActivationPolicy as Policy;
    if policy == Policy::Regular {
        "regular"
    } else if policy == Policy::Accessory {
        "accessory"
    } else if policy == Policy::Prohibited {
        "prohibited"
    } else {
        "unknown"
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn read() -> String {
    "unknown".to_string()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set(_accessory: bool) -> Result<(), String> {
    Err("Dock 显示只支持 macOS".to_string())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn activate() {}
