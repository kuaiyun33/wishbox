//! 保存图片（规格 §7.5 snaptrans_save_image、S11）
//!
//! 注：原图、译图上下拼接由前端合成（规格 §8.1），这里只负责对话框、写文件、读回

use std::fs;
use std::sync::mpsc;

use base64::Engine;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use super::SaveImageResult;
use crate::applog::log_line;

/// 写入失败的官方文案（规格 S11）
const SAVE_FAILED: &str = "图片保存失败";
/// PNG 文件头
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// 弹保存对话框，写 PNG 后读回核对
///
/// 注：取消返回 canceled = true，不算错误；读回的长度和内容都要等于解码后的字节
pub fn save_image(app: &AppHandle, png_base64: &str) -> Result<SaveImageResult, String> {
    let bytes = decode_png(png_base64)?;

    lower_overlays(app);
    let picked = pick_path(app);
    restore_overlays(app);
    let Some(file) = picked? else {
        return Ok(SaveImageResult {
            canceled: true,
            path: None,
            bytes_written: None,
        });
    };

    let path = file.into_path().map_err(|_| SAVE_FAILED.to_string())?;
    fs::write(&path, &bytes).map_err(|_| SAVE_FAILED.to_string())?;
    let length = fs::metadata(&path)
        .map_err(|_| SAVE_FAILED.to_string())?
        .len();
    let read_back = fs::read(&path).map_err(|_| SAVE_FAILED.to_string())?;
    if usize::try_from(length).ok() != Some(bytes.len()) || read_back != bytes {
        return Err(SAVE_FAILED.to_string());
    }
    Ok(SaveImageResult {
        canceled: false,
        path: Some(path.to_string_lossy().into_owned()),
        bytes_written: Some(length),
    })
}

/// 把前端传来的 PNG base64 解成字节并核对 PNG 文件头
///
/// 注：标准 base64（`general_purpose::STANDARD`），先去掉首尾空白；带 `data:` 前缀的字符串
/// 含 `:` `,` 等非 base64 字符，会解码失败。解不开报「图片数据无法解码」，
/// 不以 PNG 文件头开头报「图片数据不是 PNG」。save_image 和写图片到剪贴板共用
pub(crate) fn decode_png(png_base64: &str) -> Result<Vec<u8>, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(png_base64.trim())
        .map_err(|_| "图片数据无法解码".to_string())?;
    if !bytes.starts_with(PNG_MAGIC) {
        return Err("图片数据不是 PNG".to_string());
    }
    Ok(bytes)
}

/// 弹 NSSavePanel，等用户选完
///
/// 注：没用 blocking_save_file，因为插件 2.8.3 的 blocking_fn! 里有 unwrap（src/lib.rs L85–93）；
/// 这里用 save_file 回调加自己的通道，等价但出错时返回 Err。只能在后台线程调用
fn pick_path(app: &AppHandle) -> Result<Option<tauri_plugin_dialog::FilePath>, String> {
    let (tx, rx) = mpsc::channel();
    app.dialog()
        .file()
        .set_title("选择保存图片位置")
        .set_file_name("未命名.png")
        .add_filter("PNG", &["png"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    rx.recv().map_err(|_| "保存对话框没有返回结果".to_string())
}

#[cfg(target_os = "macos")]
fn lower_overlays(app: &AppHandle) {
    use super::overlay::{NORMAL_LEVEL, set_overlay_level};
    if let Err(error) = set_overlay_level(app, NORMAL_LEVEL) {
        log_line!("[snaptrans] 降低遮罩层级失败：{error}");
    }
}

#[cfg(target_os = "macos")]
fn restore_overlays(app: &AppHandle) {
    use super::overlay::{OVERLAY_LEVEL, set_overlay_level};
    if let Err(error) = set_overlay_level(app, OVERLAY_LEVEL) {
        log_line!("[snaptrans] 恢复遮罩层级失败：{error}");
    }
}

#[cfg(not(target_os = "macos"))]
fn lower_overlays(_app: &AppHandle) {}

#[cfg(not(target_os = "macos"))]
fn restore_overlays(_app: &AppHandle) {}

#[cfg(test)]
mod tests {
    use base64::Engine;

    use super::{PNG_MAGIC, decode_png};

    fn encode(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn decode_png_accepts_png_and_trims_whitespace() {
        let mut png = PNG_MAGIC.to_vec();
        png.extend_from_slice(b"rest");
        assert_eq!(decode_png(&format!("  {}\n", encode(&png))), Ok(png));
    }

    #[test]
    fn decode_png_rejects_data_url_prefix() {
        let mut png = PNG_MAGIC.to_vec();
        png.extend_from_slice(b"rest");
        let input = format!("data:image/png;base64,{}", encode(&png));
        assert_eq!(decode_png(&input), Err("图片数据无法解码".to_string()));
    }

    #[test]
    fn decode_png_rejects_invalid_base64() {
        assert_eq!(
            decode_png("不是base64!"),
            Err("图片数据无法解码".to_string())
        );
    }

    #[test]
    fn decode_png_rejects_non_png_header() {
        assert_eq!(
            decode_png(&encode(b"GIF89a....")),
            Err("图片数据不是 PNG".to_string())
        );
    }
}
