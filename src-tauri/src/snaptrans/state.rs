use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard};

use tauri::{AppHandle, Manager, State};

use super::translator::SnapTranslator;
use super::{FrozenFrame, PinPayload, SnapWindow, TextTranslateResult};

/// 锁或托管状态拿不到时给界面的消息（规格 §7.3）
pub(crate) const STATE_ERROR: &str = "截图翻译状态异常";

/// 截图翻译的全局状态
///
/// 注：前三个字段照规格 §7.3；其余是实现需要的内部字段，不直接经过 IPC。
/// 规格 §7.3 的 `hotkey` 字段已移走：快捷键改由设置模块（settings/hotkeys.rs）统一持有，
/// 设置是唯一来源（settings 规格 SQ5、SQ12），这里不再留第二份
pub struct SnapState {
    /// 换翻译实现时只改这一个字段
    pub translator: Arc<dyn SnapTranslator>,
    /// 按 displayId 存的冻结帧
    pub frames: Mutex<HashMap<u32, FrozenFrame>>,
    /// 按 pinId 存的钉图内容
    pub pins: Mutex<HashMap<String, PinPayload>>,
    /// 按 displayId 存的窗口快照（和冻结帧同时取，z 序从前到后）
    pub(crate) windows: Mutex<HashMap<u32, Vec<SnapWindow>>>,
    /// 最近一次成功的翻译结果，只在内存（settings 规格 §6.9 P3）
    pub(crate) last_result: Mutex<Option<LastResult>>,
    /// 下一个钉图编号
    pub(crate) next_pin: AtomicU64,
    /// 串行化 start，避免连按快捷键时重复截屏、重复建窗口
    pub(crate) starting: Mutex<()>,
}

impl SnapState {
    pub fn new(translator: Arc<dyn SnapTranslator>) -> Self {
        Self {
            translator,
            frames: Mutex::new(HashMap::new()),
            pins: Mutex::new(HashMap::new()),
            windows: Mutex::new(HashMap::new()),
            last_result: Mutex::new(None),
            next_pin: AtomicU64::new(1),
            starting: Mutex::new(()),
        }
    }
}

/// 最近一次成功的翻译结果（settings 规格 §6.9 P3：不落盘，App 重启后为空）
///
/// 注：规格写的是 RegionImage + TranslateResult。总架构 2026-10-17 19:34 裁定「显示/隐藏结果」
/// 作用在钉图上，截图结果不再从这里重新显示，所以图片结果只记「上次是截图翻译」，不存内容
/// （存了也没有地方读）；文字结果存全文，没有钉图时再弹一遍译文
#[derive(Debug, Clone)]
pub(crate) enum LastResult {
    Image,
    Text(TextTranslateResult),
}

/// 加锁；锁中毒时转成中文错误，不 panic
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, String> {
    mutex.lock().map_err(|_| STATE_ERROR.to_string())
}

/// 取托管的 SnapState；没托管时报错而不是 panic
pub(crate) fn snap_state(app: &AppHandle) -> Result<State<'_, SnapState>, String> {
    app.try_state::<SnapState>()
        .ok_or_else(|| STATE_ERROR.to_string())
}
