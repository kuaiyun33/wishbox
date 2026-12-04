//! 4 个全局快捷键槽位（规格 §5 settings_set_hotkey / reset / suspend，§6.7）
//!
//! 用 tauri-plugin-global-shortcut 2.4.1，逐个 `register`（L168），每个槽位单独得到结果；
//! registered 只认 register() 返回 Ok（不代表系统层面没被别的应用占用）。
//! 这里的函数都要在 SettingsState.snap 锁里调用，锁同时充当 snaptrans.json 的写锁。
//! 插件的 register / unregister 会同步切到主线程执行（插件 src/lib.rs L113–122 run_main_thread!），
//! 所以主线程上不能等这把锁（见 mod.rs lock_snap）。

use tauri::{AppHandle, Manager, State, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcut, Shortcut};

use super::snaptrans_file::{conflict_message, parse_accelerator, same_combo};
use super::{HotkeySlot, HotkeyStatusSet, SnaptransSettings};
use crate::applog::log_line;
use crate::snaptrans::HotkeyStatus;

/// 注册失败的官方文案（〔分析〕L72，规格 §5）
pub(crate) const IN_USE: &str = "热键已被使用，请重新设置";

/// 一个槽位的注册情况
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SlotRecord {
    /// 当前在插件里注册着的快捷键：register() 返回 Ok 后记下，注销成功后清空
    pub active: Option<String>,
    /// 最近一次注册失败的消息
    pub error: Option<String>,
}

/// 4 个槽位的运行时状态（不落盘）
#[derive(Debug, Default)]
pub(crate) struct HotkeyRuntime {
    /// 下标见 HotkeySlot::index
    pub records: [SlotRecord; 4],
    /// 录键时暂停：4 个都已注销，按键也不分派
    pub suspended: bool,
}

/// 一个槽位的读回：已注册 = 当前设置值就是插件里注册着的那个
pub(crate) fn status_of(accelerator: &Option<String>, record: &SlotRecord) -> HotkeyStatus {
    let registered = accelerator.is_some() && record.active == *accelerator;
    let error = if accelerator.is_none() || registered {
        None
    } else {
        record.error.clone()
    };
    HotkeyStatus {
        accelerator: accelerator.clone(),
        registered,
        error,
    }
}

pub(crate) fn status_set(settings: &SnaptransSettings, runtime: &HotkeyRuntime) -> HotkeyStatusSet {
    let one =
        |slot: HotkeySlot| status_of(settings.accelerator(slot), &runtime.records[slot.index()]);
    HotkeyStatusSet {
        capture: one(HotkeySlot::Capture),
        recapture: one(HotkeySlot::Recapture),
        clipboard: one(HotkeySlot::Clipboard),
        toggle_result: one(HotkeySlot::ToggleResult),
    }
}

/// 取插件状态；插件没注册时报错而不是 panic
fn manager(app: &AppHandle) -> Result<State<'_, GlobalShortcut<Wry>>, String> {
    app.try_state::<GlobalShortcut<Wry>>()
        .ok_or_else(|| "快捷键插件未初始化".to_string())
}

/// 解析并注册；解析失败报解析错误，注册失败报官方文案（原始错误只记日志）
fn plugin_register(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    let shortcut = parse_accelerator(accelerator)?;
    manager(app)?.register(shortcut).map_err(|error| {
        log_line!("[settings] 注册快捷键 {accelerator} 失败：{error}");
        IN_USE.to_string()
    })
}

fn plugin_unregister(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    let shortcut = parse_accelerator(accelerator)?;
    manager(app)?
        .unregister(shortcut)
        .map_err(|error| error.to_string())
}

fn record_from(result: Result<(), String>, accelerator: &str) -> SlotRecord {
    match result {
        Ok(()) => SlotRecord {
            active: Some(accelerator.to_string()),
            error: None,
        },
        Err(error) => SlotRecord {
            active: None,
            error: Some(error),
        },
    }
}

/// 让插件里的注册和设置一致：已对上的不动，其余先注销再按设置注册
///
/// 启动、恢复（settings_suspend_hotkeys false）都走这里。某个槽位失败只标该槽位，
/// 不改文件、不影响其他槽位；和前面槽位重复的不注册，标「与「X」冲突」
pub(crate) fn reconcile(
    app: &AppHandle,
    settings: &SnaptransSettings,
    runtime: &mut HotkeyRuntime,
) {
    for slot in HotkeySlot::ALL {
        let desired = settings.accelerator(slot).clone();
        let record = &mut runtime.records[slot.index()];
        if record.active.is_some() && record.active == desired {
            record.error = None;
            continue;
        }
        if let Some(active) = record.active.take()
            && let Err(error) = plugin_unregister(app, &active)
        {
            log_line!("[settings] 注销快捷键 {active} 失败：{error}");
        }
        record.error = None;
        let Some(value) = desired else {
            continue;
        };
        let earlier = HotkeySlot::ALL[..slot.index()]
            .iter()
            .copied()
            .find(|other| {
                settings
                    .accelerator(*other)
                    .as_deref()
                    .is_some_and(|text| same_combo(text, &value))
            });
        *record = match earlier {
            Some(other) => SlotRecord {
                active: None,
                error: Some(conflict_message(other)),
            },
            None => record_from(plugin_register(app, &value), &value),
        };
        if let Some(error) = &record.error {
            log_line!(
                "[settings] 「{}」快捷键 {value} 没有注册：{error}",
                slot.label()
            );
        }
    }
}

/// 改一个槽位：先注销旧的、注册新的；注册失败恢复旧的、不写文件。
/// 暂停中（录键）只试注册一次再注销，保证能用，恢复时再正式注册。
///
/// 返回 `Ok(None)` 表示已生效、调用方可以写文件；`Ok(Some(status))` 表示注册失败已回滚，
/// status 是这次尝试的值和错误（沿用 snaptrans_set_hotkey 的返回方式）
pub(crate) fn apply(
    app: &AppHandle,
    runtime: &mut HotkeyRuntime,
    slot: HotkeySlot,
    accelerator: &Option<String>,
) -> Result<Option<HotkeyStatus>, String> {
    let index = slot.index();
    let suspended = runtime.suspended;
    let before = runtime.records[index].clone();
    if let Some(active) = &before.active {
        plugin_unregister(app, active).map_err(|error| format!("无法注销旧快捷键：{error}"))?;
        runtime.records[index] = SlotRecord::default();
    }
    let Some(value) = accelerator else {
        runtime.records[index] = SlotRecord::default();
        return Ok(None);
    };
    if let Err(error) = plugin_register(app, value) {
        runtime.records[index] = restore(app, &before, suspended);
        return Ok(Some(HotkeyStatus {
            accelerator: Some(value.clone()),
            registered: false,
            error: Some(error),
        }));
    }
    runtime.records[index] = SlotRecord {
        active: Some(value.clone()),
        error: None,
    };
    if suspended {
        match plugin_unregister(app, value) {
            Ok(()) => runtime.records[index].active = None,
            // 注销失败时它仍在插件里；暂停期间分派前会先看 suspended，不会触发
            Err(error) => log_line!("[settings] 暂停中试注册后注销 {value} 失败：{error}"),
        }
    }
    Ok(None)
}

/// 写文件失败时撤销 apply：注销新的、恢复旧的
pub(crate) fn undo(
    app: &AppHandle,
    runtime: &mut HotkeyRuntime,
    slot: HotkeySlot,
    before: &SlotRecord,
) {
    let index = slot.index();
    if let Some(active) = runtime.records[index].active.take()
        && let Err(error) = plugin_unregister(app, &active)
    {
        log_line!("[settings] 撤销时注销 {active} 失败：{error}");
    }
    runtime.records[index] = restore(app, before, runtime.suspended);
}

/// 恢复到改之前：之前注册着的重新注册（暂停中不注册，恢复时再注册）
fn restore(app: &AppHandle, before: &SlotRecord, suspended: bool) -> SlotRecord {
    match (&before.active, suspended) {
        (Some(active), false) => record_from(plugin_register(app, active), active),
        (Some(_), true) => SlotRecord {
            active: None,
            error: before.error.clone(),
        },
        (None, _) => before.clone(),
    }
}

/// 暂停：注销全部；任一注销失败就把已注销的重新注册回去并报错（前端据此不进入录键）
pub(crate) fn suspend(app: &AppHandle, runtime: &mut HotkeyRuntime) -> Result<(), String> {
    if runtime.suspended {
        return Ok(());
    }
    let mut released: Vec<(usize, String)> = Vec::new();
    for slot in HotkeySlot::ALL {
        let index = slot.index();
        let Some(active) = runtime.records[index].active.clone() else {
            continue;
        };
        if let Err(error) = plugin_unregister(app, &active) {
            for (back, value) in released {
                runtime.records[back] = record_from(plugin_register(app, &value), &value);
            }
            return Err(format!("无法暂停全局快捷键：{error}"));
        }
        runtime.records[index].active = None;
        released.push((index, active));
    }
    runtime.suspended = true;
    Ok(())
}

/// 按下的快捷键属于哪个槽位；暂停中一律不分派
pub(crate) fn slot_for(runtime: &HotkeyRuntime, shortcut: &Shortcut) -> Option<HotkeySlot> {
    if runtime.suspended {
        return None;
    }
    HotkeySlot::ALL.into_iter().find(|slot| {
        runtime.records[slot.index()]
            .active
            .as_deref()
            .and_then(|value| parse_accelerator(value).ok())
            .is_some_and(|parsed| parsed.id() == shortcut.id())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_only_counts_register_ok() {
        let accelerator = Some("Shift+Command+2".to_string());
        let ok = record_from(Ok(()), "Shift+Command+2");
        let failed = record_from(Err(IN_USE.to_string()), "Shift+Command+2");
        let status = status_of(&accelerator, &ok);
        assert!(status.registered);
        assert_eq!(status.error, None);
        let status = status_of(&accelerator, &failed);
        assert!(!status.registered);
        assert_eq!(status.error, Some(IN_USE.to_string()));
        let status = status_of(&None, &ok);
        assert!(!status.registered);
        assert_eq!(status.accelerator, None);
        assert_eq!(status.error, None);
        // 插件里注册着的和设置值不同：不算已注册
        let other = record_from(Ok(()), "Shift+Command+3");
        assert!(!status_of(&accelerator, &other).registered);
    }

    #[test]
    fn suspended_runtime_dispatches_nothing() -> Result<(), String> {
        let shortcut = parse_accelerator("Shift+Command+2")?;
        let mut runtime = HotkeyRuntime::default();
        runtime.records[HotkeySlot::Capture.index()] = record_from(Ok(()), "Shift+Command+2");
        runtime.records[HotkeySlot::Clipboard.index()] = record_from(Ok(()), "Alt+Command+C");
        assert_eq!(slot_for(&runtime, &shortcut), Some(HotkeySlot::Capture));
        let clip = parse_accelerator("command+alt+c")?;
        assert_eq!(slot_for(&runtime, &clip), Some(HotkeySlot::Clipboard));
        runtime.suspended = true;
        assert_eq!(slot_for(&runtime, &shortcut), None);
        Ok(())
    }

    #[test]
    fn status_set_maps_each_slot() {
        let settings = SnaptransSettings::default();
        let mut runtime = HotkeyRuntime::default();
        runtime.records[HotkeySlot::Capture.index()] = record_from(Ok(()), "Shift+Command+2");
        runtime.records[HotkeySlot::Recapture.index()] =
            record_from(Err(IN_USE.to_string()), "Shift+Command+R");
        let set = status_set(&settings, &runtime);
        assert!(set.capture.registered);
        assert_eq!(set.recapture.error.as_deref(), Some(IN_USE));
        assert_eq!(set.clipboard.accelerator, None);
        assert!(!set.clipboard.registered);
        assert_eq!(
            set.toggle_result.accelerator.as_deref(),
            Some("Shift+Command+1")
        );
        assert!(!set.toggle_result.registered);
    }
}
