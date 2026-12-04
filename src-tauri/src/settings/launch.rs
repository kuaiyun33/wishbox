//! 判定本次是不是开机自启（规格 §6.1）
//!
//! 读法：启动时的 Apple Event 里有 keyAELaunchedAsLogInItem（'lgit'）且为真就算开机自启。
//! SMAppService 启动时是否带这个参数、tao 接管启动流程后 setup 里还能不能读到：
//! 规格 S1【未核实】，读不到时一律按手动打开处理（evidence 写明原因）。
//! 平台范围：macOS；其他平台恒为手动打开。

use super::LaunchContext;

#[cfg(target_os = "macos")]
pub(crate) fn detect() -> LaunchContext {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};

    /// keyAELaunchedAsLogInItem，四字符码 'lgit'
    const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");

    let manager = NSAppleEventManager::sharedAppleEventManager();
    let Some(event) = manager.currentAppleEvent() else {
        return LaunchContext {
            launched_at_login: false,
            evidence: "none".to_string(),
        };
    };
    // objc2-foundation 0.3.2 的 paramDescriptorForKeyword 要 objc2-core-services feature，
    // 本项目没开；按同一个选择子直接发消息，参数类型 AEKeyword = FourCharCode = u32
    // SAFETY: 选择子 paramDescriptorForKeyword: 接收 AEKeyword、返回可空的描述符对象
    let param: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![&*event, paramDescriptorForKeyword: LAUNCHED_AS_LOGIN_ITEM] };
    match param {
        None => LaunchContext {
            launched_at_login: false,
            evidence: "appleEvent:noLgit".to_string(),
        },
        Some(value) if value.booleanValue() != 0 => LaunchContext {
            launched_at_login: true,
            evidence: "appleEvent:lgit".to_string(),
        },
        Some(_) => LaunchContext {
            launched_at_login: false,
            evidence: "appleEvent:lgitFalse".to_string(),
        },
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn detect() -> LaunchContext {
    LaunchContext {
        launched_at_login: false,
        evidence: "none".to_string(),
    }
}
