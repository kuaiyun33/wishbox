//! 剪贴板写入（规格 §7.5 snaptrans_write_clipboard、snap-copy-shot-clipboard-image.md
//! snaptrans_write_clipboard_image）与读取（settings 规格 §6.7 翻译剪贴板）
//!
//! 注：平台范围 macOS，用 NSPasteboard，在主线程执行

use tauri::AppHandle;

#[cfg(target_os = "macos")]
use crate::applog::log_line;

use super::{ClipboardImageWriteResult, ClipboardWriteResult};

/// 写字符串到剪贴板并读回；applied = 读回等于写入
#[cfg(target_os = "macos")]
pub fn write_clipboard(app: &AppHandle, text: String) -> Result<ClipboardWriteResult, String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    let expected = text.clone();
    let read_back = super::thread::on_main(app, move || {
        let pasteboard = NSPasteboard::generalPasteboard();
        let kind = unsafe { NSPasteboardTypeString };
        pasteboard.clearContents();
        let _ = pasteboard.setString_forType(&NSString::from_str(&text), kind);
        pasteboard
            .stringForType(kind)
            .map(|value| value.to_string())
    })?;
    Ok(ClipboardWriteResult {
        applied: read_back.as_deref() == Some(expected.as_str()),
        read_back,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn write_clipboard(_app: &AppHandle, _text: String) -> Result<ClipboardWriteResult, String> {
    Err("截图翻译只支持 macOS".to_string())
}

/// 写 PNG 图片到剪贴板并读回核对
///
/// 注：base64 解码和 PNG 文件头核对复用 export::decode_png，不合法直接返回 Err；
/// 主线程上 generalPasteboard → clearContents → setData_forType(PNG) → dataForType(PNG) 读回，
/// 读回的比对在调用线程做。setData 返回 true 且读回字节等于写入时 applied = true，
/// bytes_written 为写入字节数；否则返回 Ok，applied = false、bytes_written = None。
/// objc2-app-kit 0.3.2 `NSPasteboard.rs`：`NSPasteboardTypePNG`（L31）、`generalPasteboard`（L326）、
/// `clearContents`（L358）、`setData_forType`（L440）、`dataForType`（L459）；
/// objc2-foundation 0.3.2 `data.rs`：`NSData::with_bytes`（L39）、`to_vec`（L108）
#[cfg(target_os = "macos")]
pub fn write_clipboard_image(
    app: &AppHandle,
    png_base64: &str,
) -> Result<ClipboardImageWriteResult, String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG};
    use objc2_foundation::NSData;

    let bytes = super::export::decode_png(png_base64)?;
    let data = bytes.clone();
    let (accepted, read_back) = super::thread::on_main(app, move || {
        let pasteboard = NSPasteboard::generalPasteboard();
        let kind = unsafe { NSPasteboardTypePNG };
        pasteboard.clearContents();
        let ns_data = NSData::with_bytes(&data);
        let accepted = pasteboard.setData_forType(Some(&*ns_data), kind);
        let read_back = pasteboard.dataForType(kind).map(|value| value.to_vec());
        (accepted, read_back)
    })?;
    let result = image_result(accepted, read_back.as_deref(), &bytes);
    log_line!(
        "[snaptrans] 写图片到剪贴板：写入 {} 字节，setData 返回 {accepted}，读回 {}，applied={}",
        bytes.len(),
        read_back.as_ref().map_or_else(
            || "无 PNG 数据".to_string(),
            |value| format!("{} 字节", value.len())
        ),
        result.applied
    );
    Ok(result)
}

#[cfg(not(target_os = "macos"))]
pub fn write_clipboard_image(
    _app: &AppHandle,
    _png_base64: &str,
) -> Result<ClipboardImageWriteResult, String> {
    Err("截图翻译只支持 macOS".to_string())
}

/// 按 setData 返回值和读回内容得出结果：都对上才 applied，bytes_written 只在 applied 时有值
#[cfg(any(target_os = "macos", test))]
fn image_result(
    accepted: bool,
    read_back: Option<&[u8]>,
    expected: &[u8],
) -> ClipboardImageWriteResult {
    let applied = accepted && read_back == Some(expected);
    ClipboardImageWriteResult {
        applied,
        bytes_written: if applied {
            u64::try_from(expected.len()).ok()
        } else {
            None
        },
    }
}

/// 读剪贴板里的字符串；没有字符串类型时为 None
///
/// 注：objc2-app-kit 0.3.2 `NSPasteboard.rs`：`generalPasteboard()`（L326）、`stringForType`（L470）；
/// 在主线程执行
#[cfg(target_os = "macos")]
pub(crate) fn read_text(app: &AppHandle) -> Result<Option<String>, String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

    super::thread::on_main(app, || {
        let pasteboard = NSPasteboard::generalPasteboard();
        let kind = unsafe { NSPasteboardTypeString };
        pasteboard
            .stringForType(kind)
            .map(|value| value.to_string())
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn read_text(_app: &AppHandle) -> Result<Option<String>, String> {
    Err("截图翻译只支持 macOS".to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{ClipboardImageWriteResult, image_result};

    #[test]
    fn image_result_serializes_camel_case() -> Result<(), String> {
        let done = ClipboardImageWriteResult {
            applied: true,
            bytes_written: Some(8),
        };
        let failed = ClipboardImageWriteResult {
            applied: false,
            bytes_written: None,
        };
        let done = serde_json::to_value(done).map_err(|error| error.to_string())?;
        let failed = serde_json::to_value(failed).map_err(|error| error.to_string())?;
        assert_eq!(done, json!({ "applied": true, "bytesWritten": 8 }));
        assert_eq!(failed, json!({ "applied": false, "bytesWritten": null }));
        Ok(())
    }

    #[test]
    fn image_result_applied_only_when_accepted_and_read_back_matches() {
        let bytes: &[u8] = b"\x89PNG\r\n\x1a\nrest";
        let other: &[u8] = b"\x89PNG\r\n\x1a\nother";
        let done = image_result(true, Some(bytes), bytes);
        assert!(done.applied);
        assert_eq!(done.bytes_written, Some(12));
        for result in [
            image_result(false, Some(bytes), bytes),
            image_result(true, None, bytes),
            image_result(true, Some(other), bytes),
        ] {
            assert!(!result.applied);
            assert_eq!(result.bytes_written, None);
        }
    }
}
