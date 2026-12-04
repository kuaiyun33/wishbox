//! 开机启动：SMAppService.mainApp 登记 / 注销 / 读回（规格 §5、§6.1）
//!
//! 平台范围：macOS 13+（本项目最低 14.0）；其他平台读回 "unknown"。
//! 真值只认 `status()` 读回，不落盘。

use super::LoginItemStatus;

#[cfg(target_os = "macos")]
fn name(status: objc2_service_management::SMAppServiceStatus) -> &'static str {
    use objc2_service_management::SMAppServiceStatus as Status;
    if status == Status::NotRegistered {
        "notRegistered"
    } else if status == Status::Enabled {
        "enabled"
    } else if status == Status::RequiresApproval {
        "requiresApproval"
    } else if status == Status::NotFound {
        "notFound"
    } else {
        "unknown"
    }
}

/// 读取系统状态；ServiceManagement 的同步系统调用不得阻塞 UI 主线程
#[cfg(target_os = "macos")]
pub(crate) fn read() -> LoginItemStatus {
    use objc2_service_management::{SMAppService, SMAppServiceStatus as Status};
    let status = objc2::rc::autoreleasepool(|_| {
        // SAFETY: 无参类方法和只读属性，服务对象不跨线程传递
        unsafe { SMAppService::mainAppService().status() }
    });
    LoginItemStatus {
        enabled: status == Status::Enabled,
        status: name(status).to_string(),
        error: None,
    }
}

/// 在工作线程登记或注销；读回和请求一致时忽略幂等操作的系统错误
#[cfg(target_os = "macos")]
pub(crate) fn set(enabled: bool) -> LoginItemStatus {
    use objc2_service_management::{SMAppService, SMAppServiceStatus as Status};
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: 服务对象不跨线程传递；NSError 由 objc2 转成 Result
        let service = unsafe { SMAppService::mainAppService() };
        let result = unsafe {
            if enabled {
                service.registerAndReturnError()
            } else {
                service.unregisterAndReturnError()
            }
        };
        let status = unsafe { service.status() };
        let mut out = LoginItemStatus {
            enabled: status == Status::Enabled,
            status: name(status).to_string(),
            error: None,
        };
        if out.enabled != enabled {
            let system = match &result {
                Err(error) => format!(
                    "{}（{} {}）",
                    error.localizedDescription(),
                    error.domain(),
                    error.code()
                ),
                Ok(()) => "系统调用返回成功".to_string(),
            };
            out.error = Some(if enabled && status == Status::RequiresApproval {
                format!("已登记，需要在系统设置中允许；{system}")
            } else {
                format!("{system}；读回状态 {}", out.status)
            });
        }
        out
    })
}

/// 打开系统设置的登录项面板
#[cfg(target_os = "macos")]
pub(crate) fn open_settings() {
    // SAFETY: 无参类方法
    unsafe { objc2_service_management::SMAppService::openSystemSettingsLoginItems() };
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn read() -> LoginItemStatus {
    LoginItemStatus {
        enabled: false,
        status: "unknown".to_string(),
        error: Some("开机启动只支持 macOS".to_string()),
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set(_enabled: bool) -> LoginItemStatus {
    read()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn open_settings() {}
