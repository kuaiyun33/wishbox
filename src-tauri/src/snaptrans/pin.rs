//! 钉图窗口（规格 §4.5、S10）

use std::sync::atomic::Ordering;

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use super::capture::NO_FRAME;
use super::state::{lock, snap_state};
use super::thread::{WAIT, wait_until};
use super::{PinPayload, PinRequest};
use crate::applog::log_line;

/// 钉图窗口 label 前缀，capabilities 用 `snaptrans-pin-*` 匹配
pub(crate) const PIN_PREFIX: &str = "snaptrans-pin-";

/// 建钉图窗口：和选区同大、同位置，置顶行为遵循用户偏好
///
/// 注：读回窗口存在且可见；失败时删掉内容并关窗口
pub fn pin(app: &AppHandle, request: PinRequest) -> Result<PinPayload, String> {
    let rect = &request.rect;
    let values = [rect.x, rect.y, rect.width, rect.height];
    if values.iter().any(|value| !value.is_finite()) || rect.width <= 0.0 || rect.height <= 0.0 {
        return Err("钉图尺寸无效".to_string());
    }
    let state = snap_state(app)?;
    let display = lock(&state.frames)?
        .get(&request.display_id)
        .map(|frame| frame.display.clone())
        .ok_or_else(|| NO_FRAME.to_string())?;
    let always_on_top = crate::settings::snaptrans_settings(app)?.pin_by_default;
    let pin_id = state.next_pin.fetch_add(1, Ordering::Relaxed).to_string();
    let payload = PinPayload {
        pin_id: pin_id.clone(),
        image: request.image,
        copy_text: request.copy_text,
        width: request.rect.width,
        height: request.rect.height,
    };
    lock(&state.pins)?.insert(pin_id.clone(), payload.clone());

    let label = format!("{PIN_PREFIX}{pin_id}");
    let url = WebviewUrl::App(format!("index.html#/snaptrans/pin?pin={pin_id}").into());
    let built = WebviewWindowBuilder::new(app, label, url)
        .title("截图翻译")
        .position(display.x + request.rect.x, display.y + request.rect.y)
        .inner_size(request.rect.width, request.rect.height)
        .decorations(false)
        .resizable(false)
        .always_on_top(always_on_top)
        .visible(true)
        .focused(true)
        .build();
    let window = match built {
        Ok(window) => window,
        Err(error) => {
            lock(&state.pins)?.remove(&pin_id);
            return Err(format!("钉图窗口创建失败：{error}"));
        }
    };
    if matches!(window.is_visible(), Ok(true)) {
        Ok(payload)
    } else {
        let _ = window.destroy();
        lock(&state.pins)?.remove(&pin_id);
        Err("钉图窗口没有显示出来".to_string())
    }
}

/// 钉图窗口加载后取内容
pub fn pin_payload(app: &AppHandle, pin_id: &str) -> Result<PinPayload, String> {
    let state = snap_state(app)?;
    let pins = lock(&state.pins)?;
    pins.get(pin_id)
        .cloned()
        .ok_or_else(|| "没有这个钉图".to_string())
}

/// 关掉钉图窗口、删掉内容；读回窗口已经不存在
pub fn close_pin(app: &AppHandle, pin_id: &str) -> Result<(), String> {
    let state = snap_state(app)?;
    lock(&state.pins)?.remove(pin_id);
    let label = format!("{PIN_PREFIX}{pin_id}");
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.destroy();
    }
    if wait_until(|| app.get_webview_window(&label).is_none(), WAIT) {
        Ok(())
    } else {
        Err("钉图窗口没有关闭".to_string())
    }
}

/// 「显示/隐藏结果」对钉图要做的事
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinToggle {
    /// 一个钉图都没有
    NoPins,
    /// 至少一个可见：全部隐藏
    HideAll,
    /// 一个都不可见：全部显示
    ShowAll,
}

/// 由每个钉图当前是否可见决定全部显示还是全部隐藏
pub(crate) fn decide_toggle(visible: &[bool]) -> PinToggle {
    if visible.is_empty() {
        PinToggle::NoPins
    } else if visible.iter().any(|shown| *shown) {
        PinToggle::HideAll
    } else {
        PinToggle::ShowAll
    }
}

/// 「显示/隐藏结果」作用在已有的钉图窗口上
///
/// 注：官方「显示/隐藏结果窗口」到底作用在哪个窗口还在等产品调研查；
/// 当前作用在钉图是总架构的临时裁定（2026-10-17 19:34）。
/// 线程和 API 照 pin() 的现有做法：在后台线程直接调 WebviewWindow 的 show / hide / is_visible
/// （tauri 会把消息排到主线程，is_visible 是同一队列里排在后面的同步读取，
/// tauri-runtime-wry 2.12.2 src/lib.rs L2108–2118、L1923–1925），不另调层级或激活：
/// 置顶偏好在建窗时应用，此处不改变窗口层级。
/// 返回做了什么；有窗口读回和目标不一致时报错
pub(crate) fn toggle_pins(app: &AppHandle) -> Result<PinToggle, String> {
    let windows: Vec<_> = app
        .webview_windows()
        .into_iter()
        .filter(|(label, _)| label.starts_with(PIN_PREFIX))
        .map(|(_, window)| window)
        .collect();
    let mut visible = Vec::with_capacity(windows.len());
    for window in &windows {
        visible.push(window.is_visible().map_err(|error| error.to_string())?);
    }
    let action = decide_toggle(&visible);
    let target = match action {
        PinToggle::NoPins => return Ok(action),
        PinToggle::HideAll => false,
        PinToggle::ShowAll => true,
    };
    let mut failed = 0usize;
    for window in &windows {
        let result = if target { window.show() } else { window.hide() };
        if let Err(error) = result {
            log_line!("[snaptrans] 切换钉图 {} 失败：{error}", window.label());
        }
        if !matches!(window.is_visible(), Ok(shown) if shown == target) {
            failed += 1;
        }
    }
    if failed == 0 {
        Ok(action)
    } else if target {
        Err(format!("有 {failed} 个钉图没有显示出来"))
    } else {
        Err(format!("有 {failed} 个钉图没有隐藏"))
    }
}

#[cfg(test)]
mod tests {
    use super::{PinToggle, decide_toggle};

    #[test]
    fn toggle_empty_list_means_no_pins() {
        assert_eq!(decide_toggle(&[]), PinToggle::NoPins);
    }

    #[test]
    fn toggle_all_visible_hides_all() {
        assert_eq!(decide_toggle(&[true]), PinToggle::HideAll);
        assert_eq!(decide_toggle(&[true, true, true]), PinToggle::HideAll);
    }

    #[test]
    fn toggle_all_hidden_shows_all() {
        assert_eq!(decide_toggle(&[false]), PinToggle::ShowAll);
        assert_eq!(decide_toggle(&[false, false]), PinToggle::ShowAll);
    }

    #[test]
    fn toggle_partly_visible_hides_all() {
        assert_eq!(decide_toggle(&[false, true]), PinToggle::HideAll);
        assert_eq!(decide_toggle(&[true, false, false]), PinToggle::HideAll);
    }
}
