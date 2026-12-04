//! 完成提示音：系统声音 Glass（规格 §6.5）
//!
//! objc2-app-kit 0.3.2 `NSSound.rs`：`initWithContentsOfFile_byReference`（L75）、`play() -> bool`（L117）；
//! NSSound 在 objc2-app-kit 默认 features 里（Cargo.toml default 列表含 "NSSound"）。
//! 播放是异步的，最近一次的 NSSound 留在主线程的 thread_local 里，避免播到一半被释放。
//! 平台范围 macOS；必须在主线程调用。

/// 系统声音 Glass 的路径（§6.5，本机 /System/Library/Sounds 有这个文件）
pub(crate) const GLASS_PATH: &str = "/System/Library/Sounds/Glass.aiff";

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::RefCell;

    use objc2::AnyThread;
    use objc2::rc::Retained;
    use objc2_app_kit::NSSound;
    use objc2_foundation::NSString;

    use super::GLASS_PATH;

    thread_local! {
        /// 正在播放的声音；只在主线程访问
        static PLAYING: RefCell<Option<Retained<NSSound>>> = const { RefCell::new(None) };
    }

    /// 播 Glass，返回 NSSound.play() 的结果
    pub(crate) fn play() -> Result<bool, String> {
        if objc2::MainThreadMarker::new().is_none() {
            return Err("提示音必须在主线程播放".to_string());
        }
        let path = NSString::from_str(GLASS_PATH);
        let sound = NSSound::initWithContentsOfFile_byReference(NSSound::alloc(), &path, true)
            .ok_or_else(|| format!("找不到系统提示音：{GLASS_PATH}"))?;
        let played = sound.play();
        PLAYING.with(|slot| {
            if let Ok(mut slot) = slot.try_borrow_mut() {
                *slot = Some(sound);
            }
        });
        Ok(played)
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(crate) fn play() -> Result<bool, String> {
        Err("提示音只支持 macOS".to_string())
    }
}

pub(crate) use platform::play;
