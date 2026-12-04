//! 截屏、裁图、PNG 编码（规格 §4.2、§4.3）
//!
//! 注：截屏用 ScreenCaptureKit 的 SCScreenshotManager（macOS 14.0+）；平台范围 macOS

use tauri::AppHandle;

use super::state::{lock, snap_state};
use super::{FrozenFrame, RegionImage, SelectionRect};

/// 找不到冻结帧时的消息（规格 §7.5）
pub(crate) const NO_FRAME: &str = "没有这块屏幕的冻结画面";
/// 选区不合法时的消息（规格 §7.5）
const OUT_OF_SCREEN: &str = "选区超出屏幕范围";
/// 浮点比较的容差（pt）
const EPSILON: f64 = 1e-6;

/// 取一块屏的冻结帧
pub fn frozen_frame(app: &AppHandle, display_id: u32) -> Result<FrozenFrame, String> {
    let state = snap_state(app)?;
    let frames = lock(&state.frames)?;
    frames
        .get(&display_id)
        .cloned()
        .ok_or_else(|| NO_FRAME.to_string())
}

/// 从冻结帧裁出选区
///
/// 注：像素 = pt × scaleFactor，四舍五入；超出屏幕或宽高 ≤ 0 时报错
pub fn crop(app: &AppHandle, display_id: u32, rect: SelectionRect) -> Result<RegionImage, String> {
    let (display, width_px, height_px, png_base64) = {
        let state = snap_state(app)?;
        let frames = lock(&state.frames)?;
        let frame = frames
            .get(&display_id)
            .ok_or_else(|| NO_FRAME.to_string())?;
        (
            frame.display.clone(),
            frame.width_px,
            frame.height_px,
            frame.png_base64.clone(),
        )
    };
    let pixels = pixel_rect(
        &rect,
        display.width,
        display.height,
        display.scale_factor,
        width_px,
        height_px,
    )?;
    let (crop_width, crop_height, png) = platform::crop_png(&png_base64, pixels)?;
    Ok(RegionImage {
        display_id,
        rect,
        width_px: crop_width,
        height_px: crop_height,
        scale_factor: display.scale_factor,
        png_base64: png,
    })
}

/// 选区换算成冻结帧里的像素矩形 (x, y, w, h)
///
/// 注：先按 pt 校验范围，再按 scale 四舍五入，最后夹到图片尺寸内
pub(crate) fn pixel_rect(
    rect: &SelectionRect,
    display_width: f64,
    display_height: f64,
    scale: f64,
    width_px: u32,
    height_px: u32,
) -> Result<(f64, f64, f64, f64), String> {
    let values = [rect.x, rect.y, rect.width, rect.height, scale];
    if values.iter().any(|value| !value.is_finite()) || scale <= 0.0 {
        return Err(OUT_OF_SCREEN.to_string());
    }
    if rect.width <= 0.0
        || rect.height <= 0.0
        || rect.x < -EPSILON
        || rect.y < -EPSILON
        || rect.x + rect.width > display_width + EPSILON
        || rect.y + rect.height > display_height + EPSILON
    {
        return Err(OUT_OF_SCREEN.to_string());
    }
    let x = (rect.x.max(0.0) * scale).round();
    let y = (rect.y.max(0.0) * scale).round();
    let width = (rect.width * scale).round().min(f64::from(width_px) - x);
    let height = (rect.height * scale).round().min(f64::from(height_px) - y);
    if width < 1.0 || height < 1.0 {
        return Err(OUT_OF_SCREEN.to_string());
    }
    Ok((x, y, width, height))
}

/// 由 pt 和缩放比例算像素长度，四舍五入
#[cfg(target_os = "macos")]
fn pixel_len(points: f64, scale: f64) -> u32 {
    let value = (points * scale).round();
    if value.is_finite() && value >= 1.0 && value <= f64::from(u32::MAX) {
        // 注：上面已确认在 u32 范围内，as 不会截断
        value as u32
    } else {
        0
    }
}

#[cfg(target_os = "macos")]
pub(crate) use platform::{capture_displays, screen_scales};

#[cfg(target_os = "macos")]
mod platform {
    use std::collections::HashMap;
    use std::sync::mpsc::{self, Sender};
    use std::time::Instant;

    use base64::Engine;
    use block2::RcBlock;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSScreen};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{CGImage, CGMainDisplayID};
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSNumber, NSString};
    use objc2_screen_capture_kit::{
        SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
    };
    use tauri::AppHandle;

    use super::pixel_len;
    use crate::snaptrans::thread::{WAIT, on_main};
    use crate::snaptrans::{FrozenFrame, SnapDisplay};

    /// 一块屏的截图结果
    struct Shot {
        display: SnapDisplay,
        result: Result<(u32, u32, Vec<u8>), String>,
    }

    /// 读每块屏的 backingScaleFactor，按 NSScreenNumber 对应 displayID
    ///
    /// 注：NSScreen 在 objc2-app-kit 0.3.2 里标为 MainThreadOnly，所以放到主线程
    pub(crate) fn screen_scales(app: &AppHandle) -> Result<HashMap<u32, f64>, String> {
        on_main(app, || {
            let Some(mtm) = MainThreadMarker::new() else {
                return Err("读取屏幕缩放比例时不在主线程".to_string());
            };
            let key = NSString::from_str("NSScreenNumber");
            let mut scales = HashMap::new();
            for screen in NSScreen::screens(mtm).iter() {
                let description = screen.deviceDescription();
                let Some(value) = description.objectForKey(&key) else {
                    continue;
                };
                if let Ok(number) = value.downcast::<NSNumber>() {
                    scales.insert(number.unsignedIntValue(), screen.backingScaleFactor());
                }
            }
            Ok(scales)
        })?
    }

    /// 每块屏截一张全屏冻结帧
    ///
    /// 注：SCShareableContent / SCScreenshotManager 的回调在系统队列上执行，
    /// ObjC 对象只在回调里使用，跨线程只传纯数据；每步等待 5 秒超时
    pub(crate) fn capture_displays(scales: &HashMap<u32, f64>) -> Result<Vec<FrozenFrame>, String> {
        let (count_tx, count_rx) = mpsc::channel::<Result<usize, String>>();
        let (shot_tx, shot_rx) = mpsc::channel::<Shot>();
        let scales = scales.clone();
        let main_id = CGMainDisplayID();
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                let outcome =
                    autoreleasepool(|_| start_shots(content, error, &scales, main_id, &shot_tx));
                let _ = count_tx.send(outcome);
            },
        );
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };

        let count = count_rx
            .recv_timeout(WAIT)
            .map_err(|_| "截屏失败：读取显示器列表超时".to_string())?
            .map_err(|error| format!("截屏失败：{error}"))?;
        if count == 0 {
            return Err("截屏失败：没有找到显示器".to_string());
        }

        let deadline = Instant::now() + WAIT;
        let mut frames = Vec::with_capacity(count);
        for _ in 0..count {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let shot = shot_rx
                .recv_timeout(remaining)
                .map_err(|_| "截屏失败：等待截图超时".to_string())?;
            let (width_px, height_px, png) = shot
                .result
                .map_err(|error| format!("截屏失败：显示器 {} {error}", shot.display.display_id))?;
            frames.push(FrozenFrame {
                display: shot.display,
                width_px,
                height_px,
                png_base64: base64::engine::general_purpose::STANDARD.encode(png),
            });
        }
        frames.sort_by_key(|frame| (!frame.display.is_primary, frame.display.display_id));
        Ok(frames)
    }

    /// 在 SCShareableContent 回调里对每块屏发起截图，返回发起的数量
    fn start_shots(
        content: *mut SCShareableContent,
        error: *mut NSError,
        scales: &HashMap<u32, f64>,
        main_id: u32,
        shot_tx: &Sender<Shot>,
    ) -> Result<usize, String> {
        if let Some(error) = unsafe { error.as_ref() } {
            return Err(error.localizedDescription().to_string());
        }
        let Some(content) = (unsafe { content.as_ref() }) else {
            return Err("系统没有返回可截取的内容".to_string());
        };
        let displays = unsafe { content.displays() };
        let mut plans = Vec::new();
        for display in displays.iter() {
            let display_id = unsafe { display.displayID() };
            let frame = unsafe { display.frame() };
            let Some(&scale) = scales.get(&display_id) else {
                return Err(format!("找不到显示器 {display_id} 的缩放比例"));
            };
            let snap = SnapDisplay {
                display_id,
                x: frame.origin.x,
                y: frame.origin.y,
                width: frame.size.width,
                height: frame.size.height,
                scale_factor: scale,
                is_primary: display_id == main_id,
            };
            let width_px = pixel_len(snap.width, scale);
            let height_px = pixel_len(snap.height, scale);
            if width_px == 0 || height_px == 0 {
                return Err(format!("显示器 {display_id} 的尺寸无效"));
            }
            plans.push((display, snap, width_px, height_px));
        }
        // 注：全部校验通过后才发起截图，避免中途报错时留下没人收的回调
        let count = plans.len();
        for (display, snap, width_px, height_px) in plans {
            let excluded = NSArray::<SCWindow>::new();
            let filter = unsafe {
                SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &excluded,
                )
            };
            let config = unsafe { SCStreamConfiguration::new() };
            unsafe {
                config.setWidth(width_px as usize);
                config.setHeight(height_px as usize);
                config.setShowsCursor(false);
            }
            let tx = shot_tx.clone();
            let block = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                let result = autoreleasepool(|_| encode_shot(image, error));
                let _ = tx.send(Shot {
                    display: snap.clone(),
                    result,
                });
            });
            unsafe {
                SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                    &filter,
                    &config,
                    Some(&block),
                );
            }
        }
        Ok(count)
    }

    /// 截图回调：错误转文字，成功编成 PNG
    fn encode_shot(
        image: *mut CGImage,
        error: *mut NSError,
    ) -> Result<(u32, u32, Vec<u8>), String> {
        if let Some(error) = unsafe { error.as_ref() } {
            return Err(error.localizedDescription().to_string());
        }
        let Some(image) = (unsafe { image.as_ref() }) else {
            return Err("系统没有返回画面".to_string());
        };
        encode_png(image)
    }

    /// CGImage 编成 PNG，返回 (宽 px, 高 px, 字节)
    fn encode_png(image: &CGImage) -> Result<(u32, u32, Vec<u8>), String> {
        let width = u32::try_from(CGImage::width(Some(image)))
            .map_err(|_| "图片宽度超出范围".to_string())?;
        let height = u32::try_from(CGImage::height(Some(image)))
            .map_err(|_| "图片高度超出范围".to_string())?;
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
        let properties = NSDictionary::<NSString, AnyObject>::new();
        let png = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties)
        }
        .ok_or_else(|| "PNG 编码失败".to_string())?;
        Ok((width, height, png.to_vec()))
    }

    /// 解码冻结帧 PNG，按像素矩形裁剪，再编成 PNG 的 Base64
    pub(super) fn crop_png(
        png_base64: &str,
        (x, y, width, height): (f64, f64, f64, f64),
    ) -> Result<(u32, u32, String), String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(png_base64)
            .map_err(|_| "冻结画面无法解码".to_string())?;
        let (crop_width, crop_height, png) = autoreleasepool(|_| {
            let data = NSData::with_bytes(&bytes);
            let rep: Retained<NSBitmapImageRep> = NSBitmapImageRep::imageRepWithData(&data)
                .ok_or_else(|| "冻结画面无法解码".to_string())?;
            let image = rep
                .CGImage()
                .ok_or_else(|| "冻结画面无法解码".to_string())?;
            let rect = CGRect::new(CGPoint::new(x, y), CGSize::new(width, height));
            let cropped = CGImage::with_image_in_rect(Some(&image), rect)
                .ok_or_else(|| "裁剪选区失败".to_string())?;
            encode_png(&cropped)
        })?;
        Ok((
            crop_width,
            crop_height,
            base64::engine::general_purpose::STANDARD.encode(png),
        ))
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(super) fn crop_png(
        _png_base64: &str,
        _pixels: (f64, f64, f64, f64),
    ) -> Result<(u32, u32, String), String> {
        Err("截图翻译只支持 macOS".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> SelectionRect {
        SelectionRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn pixel_rect_scales_and_rounds() {
        let result = pixel_rect(
            &rect(10.25, 20.0, 100.5, 50.0),
            1440.0,
            900.0,
            2.0,
            2880,
            1800,
        );
        assert_eq!(result, Ok((21.0, 40.0, 201.0, 100.0)));
    }

    #[test]
    fn pixel_rect_rejects_out_of_screen() {
        let outside = pixel_rect(
            &rect(1400.0, 0.0, 100.0, 10.0),
            1440.0,
            900.0,
            2.0,
            2880,
            1800,
        );
        assert_eq!(outside, Err(OUT_OF_SCREEN.to_string()));
        let empty = pixel_rect(&rect(0.0, 0.0, 0.0, 10.0), 1440.0, 900.0, 2.0, 2880, 1800);
        assert_eq!(empty, Err(OUT_OF_SCREEN.to_string()));
        let negative = pixel_rect(&rect(-1.0, 0.0, 10.0, 10.0), 1440.0, 900.0, 2.0, 2880, 1800);
        assert_eq!(negative, Err(OUT_OF_SCREEN.to_string()));
        let nan = pixel_rect(
            &rect(f64::NAN, 0.0, 10.0, 10.0),
            1440.0,
            900.0,
            2.0,
            2880,
            1800,
        );
        assert_eq!(nan, Err(OUT_OF_SCREEN.to_string()));
    }

    #[test]
    fn pixel_rect_clamps_to_image() {
        // 注：右下角四舍五入后不超出图片
        let result = pixel_rect(
            &rect(0.0, 0.0, 1440.0, 900.0),
            1440.0,
            900.0,
            1.5,
            2160,
            1350,
        );
        assert_eq!(result, Ok((0.0, 0.0, 2160.0, 1350.0)));
    }
}
