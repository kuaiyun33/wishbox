//! 窗口快照：给遮罩的「鼠标下窗口高亮」用（契约补充：SnapWindow / snaptrans_windows）
//!
//! 注：快照用 CGWindowListCopyWindowInfo，平台范围 macOS；过滤和坐标换算是纯逻辑，全平台可测

use std::collections::HashMap;

use tauri::AppHandle;

use super::state::{lock, snap_state};
use super::{SnapDisplay, SnapWindow};

/// 找不到快照时的消息（参照 snaptrans_frozen_frame 的文案）
const NO_SNAPSHOT: &str = "没有这块屏幕的窗口快照";

/// 取一块屏的窗口快照，按 z 序从前到后
pub fn windows(app: &AppHandle, display_id: u32) -> Result<Vec<SnapWindow>, String> {
    let state = snap_state(app)?;
    let snapshot = lock(&state.windows)?;
    snapshot
        .get(&display_id)
        .cloned()
        .ok_or_else(|| NO_SNAPSHOT.to_string())
}

/// 窗口信息字典里读到的一条原始记录
///
/// 注：bounds 是全局坐标 (x, y, w, h)，单位 pt，原点在主显示器左上角（CGWindow.h kCGWindowBounds 注释）
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RawWindow {
    /// kCGWindowNumber
    pub window_id: Option<u32>,
    /// kCGWindowOwnerName
    pub owner_name: Option<String>,
    /// kCGWindowOwnerPID
    pub owner_pid: Option<i64>,
    /// kCGWindowLayer
    pub layer: Option<i64>,
    /// kCGWindowIsOnscreen；头文件：key 不存在就表示不在屏幕上
    pub is_onscreen: bool,
    /// kCGWindowBounds
    pub bounds: Option<(f64, f64, f64, f64)>,
}

/// 过滤后的窗口，仍是全局坐标
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GlobalWindow {
    pub window_id: u32,
    pub owner_name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 只留 layer == 0、在屏幕上、不属于本进程、有窗口号和有效 bounds 的窗口
///
/// 注：保持输入顺序；CGWindowListCopyWindowInfo 的 OnScreenOnly 结果是从前到后（CGWindow.h L143）
pub(crate) fn filter_windows(raw: Vec<RawWindow>, own_pid: u32) -> Vec<GlobalWindow> {
    let own_pid = i64::from(own_pid);
    raw.into_iter()
        .filter_map(|item| {
            if item.layer != Some(0) || !item.is_onscreen || item.owner_pid == Some(own_pid) {
                return None;
            }
            let window_id = item.window_id?;
            let (x, y, width, height) = item.bounds?;
            let values = [x, y, width, height];
            if values.iter().any(|value| !value.is_finite()) || width <= 0.0 || height <= 0.0 {
                return None;
            }
            Some(GlobalWindow {
                window_id,
                owner_name: item.owner_name.unwrap_or_default(),
                x,
                y,
                width,
                height,
            })
        })
        .collect()
}

/// 按显示器分配窗口，换算成相对显示器左上角的坐标，并裁剪到显示器范围内
///
/// 注：跨屏窗口在每块相交的屏上各给一条（裁剪后的部分）；只碰到边、面积为 0 的不算相交。
/// 每块屏都有一项（可能为空表），这样「这块屏没有窗口」和「没有快照」能区分
pub(crate) fn assign_windows(
    windows: &[GlobalWindow],
    displays: &[SnapDisplay],
) -> HashMap<u32, Vec<SnapWindow>> {
    displays
        .iter()
        .map(|display| {
            let local = windows
                .iter()
                .filter_map(|window| clip_to_display(window, display))
                .collect();
            (display.display_id, local)
        })
        .collect()
}

fn clip_to_display(window: &GlobalWindow, display: &SnapDisplay) -> Option<SnapWindow> {
    let left = window.x.max(display.x);
    let top = window.y.max(display.y);
    let right = (window.x + window.width).min(display.x + display.width);
    let bottom = (window.y + window.height).min(display.y + display.height);
    if right <= left || bottom <= top {
        return None;
    }
    Some(SnapWindow {
        window_id: window.window_id,
        owner_name: window.owner_name.clone(),
        x: left - display.x,
        y: top - display.y,
        width: right - left,
        height: bottom - top,
    })
}

/// 读一次系统窗口列表
///
/// 注：选项 OnScreenOnly | ExcludeDesktopElements，relativeToWindow = kCGNullWindowID；可在任意线程调用
#[cfg(target_os = "macos")]
pub(crate) fn window_snapshot() -> Result<Vec<RawWindow>, String> {
    use objc2_core_foundation::{
        CFArray, CFBoolean, CFDictionary, CFNumber, CFString, CFType, CGPoint, CGRect, CGSize,
    };
    use objc2_core_graphics::{
        CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
        kCGNullWindowID, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowNumber,
        kCGWindowOwnerName, kCGWindowOwnerPID,
    };

    let list = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        kCGNullWindowID,
    )
    .ok_or_else(|| "读取窗口列表失败".to_string())?;
    // SAFETY: 数组元素都是 CF 对象；按 CFType 取出后逐个 downcast 校验真实类型
    let list: &CFArray<CFType> = unsafe { list.cast_unchecked() };
    // SAFETY: 这些是 CoreGraphics 导出的只读常量
    let (key_number, key_owner, key_pid, key_layer, key_onscreen, key_bounds) = unsafe {
        (
            kCGWindowNumber,
            kCGWindowOwnerName,
            kCGWindowOwnerPID,
            kCGWindowLayer,
            kCGWindowIsOnscreen,
            kCGWindowBounds,
        )
    };

    let mut raw = Vec::with_capacity(list.len());
    for item in list.iter() {
        let Some(dict) = item.downcast_ref::<CFDictionary>() else {
            continue;
        };
        // SAFETY: 窗口信息字典的 key 是 CFString；值按 CFType 取出后再 downcast
        let dict: &CFDictionary<CFString, CFType> = unsafe { dict.cast_unchecked() };
        let number = |key: &CFString| {
            dict.get(key)
                .and_then(|value| value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i64))
        };
        let bounds = dict.get(key_bounds).and_then(|value| {
            let rect_dict = value.downcast_ref::<CFDictionary>()?;
            let mut rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0));
            // SAFETY: rect_dict 是 kCGWindowBounds 的矩形字典，rect 指向本地变量
            let ok = unsafe { CGRectMakeWithDictionaryRepresentation(Some(rect_dict), &mut rect) };
            ok.then_some((
                rect.origin.x,
                rect.origin.y,
                rect.size.width,
                rect.size.height,
            ))
        });
        raw.push(RawWindow {
            window_id: number(key_number).and_then(|value| u32::try_from(value).ok()),
            owner_name: dict.get(key_owner).and_then(|value| {
                value
                    .downcast_ref::<CFString>()
                    .map(|text| text.to_string())
            }),
            owner_pid: number(key_pid),
            layer: number(key_layer),
            is_onscreen: dict
                .get(key_onscreen)
                .and_then(|value| value.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool))
                == Some(true),
            bounds,
        });
    }
    Ok(raw)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn window_snapshot() -> Result<Vec<RawWindow>, String> {
    Err("截图翻译只支持 macOS".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(id: u32, pid: i64, layer: i64, onscreen: bool) -> RawWindow {
        RawWindow {
            window_id: Some(id),
            owner_name: Some(format!("app{id}")),
            owner_pid: Some(pid),
            layer: Some(layer),
            is_onscreen: onscreen,
            bounds: Some((10.0, 20.0, 300.0, 200.0)),
        }
    }

    fn display(id: u32, x: f64, y: f64, width: f64, height: f64) -> SnapDisplay {
        SnapDisplay {
            display_id: id,
            x,
            y,
            width,
            height,
            scale_factor: 2.0,
            is_primary: id == 1,
        }
    }

    fn global(id: u32, x: f64, y: f64, width: f64, height: f64) -> GlobalWindow {
        GlobalWindow {
            window_id: id,
            owner_name: format!("app{id}"),
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn filter_keeps_normal_onscreen_foreign_windows_in_order() {
        let mut missing_owner = raw(7, 100, 0, true);
        missing_owner.owner_name = None;
        let mut missing_bounds = raw(8, 100, 0, true);
        missing_bounds.bounds = None;
        let mut missing_id = raw(9, 100, 0, true);
        missing_id.window_id = None;
        let mut zero_size = raw(10, 100, 0, true);
        zero_size.bounds = Some((0.0, 0.0, 0.0, 50.0));
        let mut no_layer = raw(11, 100, 0, true);
        no_layer.layer = None;
        let input = vec![
            raw(1, 100, 0, true),
            raw(2, 100, 25, true),
            raw(3, 100, 0, false),
            raw(4, 42, 0, true),
            missing_owner,
            missing_bounds,
            missing_id,
            zero_size,
            no_layer,
            raw(5, 200, 0, true),
        ];
        let kept: Vec<(u32, String)> = filter_windows(input, 42)
            .into_iter()
            .map(|window| (window.window_id, window.owner_name))
            .collect();
        assert_eq!(
            kept,
            vec![
                (1, "app1".to_string()),
                (7, String::new()),
                (5, "app5".to_string())
            ]
        );
    }

    #[test]
    fn assign_converts_to_display_local_coordinates() {
        let displays = [display(1, 0.0, 0.0, 1440.0, 900.0)];
        let result = assign_windows(&[global(1, 100.0, 50.0, 300.0, 200.0)], &displays);
        let windows = result.get(&1).cloned().unwrap_or_default();
        assert_eq!(windows.len(), 1);
        let first = windows.first();
        assert_eq!(
            first.map(|w| (w.window_id, w.x, w.y, w.width, w.height)),
            Some((1, 100.0, 50.0, 300.0, 200.0))
        );
    }

    #[test]
    fn assign_splits_cross_display_window_and_clips() {
        // 注：副屏在主屏右侧、上移 100pt（全局坐标可为负）
        let displays = [
            display(1, 0.0, 0.0, 1440.0, 900.0),
            display(2, 1440.0, -100.0, 1920.0, 1080.0),
        ];
        let window = global(3, 1340.0, -50.0, 300.0, 200.0);
        let result = assign_windows(&[window], &displays);
        let on_main: Vec<(f64, f64, f64, f64)> = result
            .get(&1)
            .map(|list| list.iter().map(|w| (w.x, w.y, w.width, w.height)).collect())
            .unwrap_or_default();
        let on_second: Vec<(f64, f64, f64, f64)> = result
            .get(&2)
            .map(|list| list.iter().map(|w| (w.x, w.y, w.width, w.height)).collect())
            .unwrap_or_default();
        assert_eq!(on_main, vec![(1340.0, 0.0, 100.0, 150.0)]);
        assert_eq!(on_second, vec![(0.0, 50.0, 200.0, 200.0)]);
    }

    #[test]
    fn assign_skips_non_intersecting_and_edge_touching() {
        let displays = [
            display(1, 0.0, 0.0, 1440.0, 900.0),
            display(2, 1440.0, 0.0, 1440.0, 900.0),
        ];
        let touching = global(1, 1340.0, 0.0, 100.0, 100.0);
        let elsewhere = global(2, 5000.0, 0.0, 100.0, 100.0);
        let result = assign_windows(&[touching, elsewhere], &displays);
        assert_eq!(result.get(&1).map(Vec::len), Some(1));
        assert_eq!(result.get(&2).map(Vec::len), Some(0));
    }

    #[test]
    fn assign_keeps_front_to_back_order() {
        let displays = [display(1, 0.0, 0.0, 1440.0, 900.0)];
        let result = assign_windows(
            &[
                global(9, 0.0, 0.0, 10.0, 10.0),
                global(4, 0.0, 0.0, 20.0, 20.0),
                global(6, 0.0, 0.0, 30.0, 30.0),
            ],
            &displays,
        );
        let ids: Vec<u32> = result
            .get(&1)
            .map(|list| list.iter().map(|w| w.window_id).collect())
            .unwrap_or_default();
        assert_eq!(ids, vec![9, 4, 6]);
    }
}
