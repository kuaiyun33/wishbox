//! 自动登录失败现场截图与诊断文件管理。
//!
//! 截图采用多层兜底策略，全程零「屏幕录制」权限要求且不会误截其他桌面窗口：
//! 1. 主通道：macOS 原生 `WKWebView.takeSnapshotWithConfiguration:completionHandler:`（支持后台/被遮挡/并发窗口）；
//! 2. 降级通道：`NSView.bitmapImageRepForCachingDisplayInRect:` 视图层级渲染快照；
//! 3. 兜底保障：若前两级均失败（如渲染进程异常），不阻断错误上报，保留完整结构化诊断摘要与日志。

use super::core::mask_email;
use crate::applog::log_line;
use base64::Engine;
use chrono::Local;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tauri::{AppHandle, WebviewWindow};
use uuid::Uuid;

pub(crate) const SCREENSHOT_DIR_NAME: &str = "auto-login-screenshots";
const MAX_SCREENSHOTS: usize = 50;
const MAX_SCREENSHOT_AGE_SECS: u64 = 14 * 24 * 60 * 60;
const MAX_READ_BYTES: u64 = 15 * 1024 * 1024;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// 截图前对密码类输入框做轻量隐私保护，避免页面明文展示密码被截入图片，同时保留所有错误提示文案
const MASK_SENSITIVE_INPUTS_SCRIPT: &str = r#"(() => {
  try {
    const inputs = [...document.querySelectorAll('input')];
    for (const el of inputs) {
      const name = (el.getAttribute('name') || '').toLowerCase();
      const ac = (el.getAttribute('autocomplete') || '').toLowerCase();
      if (name.includes('password') || ac.includes('password')) {
        if (el.type !== 'password') el.type = 'password';
      }
    }
  } catch {}
})()"#;

/// 返回自动登录失败截图的私密目录（不存在时自动创建并限制为仅当前用户可读写）
pub(crate) fn screenshots_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = crate::accounts::app_data_dir(app)?.join(SCREENSHOT_DIR_NAME);
    ensure_private_dir(&dir)?;
    Ok(dir)
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(crate::accounts::display_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// 生成安全且脱敏的截图文件名片段（不包含完整本地部，防止文件名泄露敏感信息）
pub(crate) fn sanitize_filename_token(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        let valid = ch.is_ascii_alphanumeric() || ch == '.' || ch == '_';
        if valid {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= max_chars {
            break;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '.');
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 构造脱敏但易排查的失败截图文件名：`YYYYMMDD-HHMMSS_邮箱脱敏_错误码_短ID.png`
pub(crate) fn build_screenshot_filename(email: &str, error_code: &str) -> String {
    let ts = Local::now().format("%Y%m%d-%H%M%S");
    let masked = mask_email(email);
    let email_token = sanitize_filename_token(&masked.replace('*', ""), 32);
    let code_token = sanitize_filename_token(error_code, 24);
    let short_id = &Uuid::new_v4().simple().to_string()[..6];
    format!("{ts}_{email_token}_{code_token}_{short_id}.png")
}

/// 校验文件头是否为合法 PNG
pub(crate) fn is_valid_png(bytes: &[u8]) -> bool {
    bytes.len() > 64 && bytes.starts_with(PNG_MAGIC)
}

/// 将 PNG 字节写入目录，设置 `0600` 权限，并执行数量与保留天数滚动清理
pub(crate) fn save_png_with_retention(
    dir: &Path,
    filename: &str,
    png_bytes: &[u8],
    max_files: usize,
    max_age: Duration,
) -> Result<PathBuf, String> {
    if !is_valid_png(png_bytes) {
        return Err("截图 PNG 数据无效".to_string());
    }
    ensure_private_dir(dir)?;
    let path = dir.join(filename);
    fs::write(&path, png_bytes).map_err(crate::accounts::display_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    let _ = prune_screenshots_dir(dir, max_files, max_age);
    Ok(path)
}

/// 按时间与数量上限清理过期失败截图，防止长期运行占满磁盘
pub(crate) fn prune_screenshots_dir(
    dir: &Path,
    max_files: usize,
    max_age: Duration,
) -> Result<usize, String> {
    if !dir.is_dir() {
        return Ok(0);
    }
    let now = SystemTime::now();
    let mut entries: Vec<(PathBuf, SystemTime)> = Vec::new();
    let read_dir = fs::read_dir(dir).map_err(crate::accounts::display_err)?;
    for entry in read_dir.flatten() {
        let path = entry.path();
        let is_png = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
        if !is_png || !path.is_file() {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        entries.push((path, modified));
    }

    // 最新修改时间排前
    entries.sort_by(|a, b| b.1.cmp(&a.1));

    let mut removed = 0usize;
    for (idx, (path, modified)) in entries.into_iter().enumerate() {
        let too_old = now
            .duration_since(modified)
            .map(|age| age > max_age)
            .unwrap_or(false);
        if idx >= max_files || too_old {
            if fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// 严格校验前端传入的截图路径，防止目录穿越读取任意本地文件
pub(crate) fn resolve_safe_screenshot_path(dir: &Path, raw_path: &str) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("截图路径为空".to_string());
    }
    let canonical_dir = fs::canonicalize(dir).map_err(|_| "错误截图目录不存在".to_string())?;
    let candidate = Path::new(trimmed);
    let canonical_file = fs::canonicalize(candidate).map_err(|_| "错误截图文件不存在或已被清理".to_string())?;
    if !canonical_file.starts_with(&canonical_dir) {
        return Err("无权访问该路径的文件".to_string());
    }
    let is_png = canonical_file
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
    if !is_png || !canonical_file.is_file() {
        return Err("目标不是有效的 PNG 截图文件".to_string());
    }
    Ok(canonical_file)
}

/// 读取指定失败截图并编码为 `data:image/png;base64,...` 供前端内置抽屉预览
pub(crate) fn read_screenshot_data_url(app: &AppHandle, raw_path: &str) -> Result<String, String> {
    let dir = screenshots_dir(app)?;
    let path = resolve_safe_screenshot_path(&dir, raw_path)?;
    let meta = fs::metadata(&path).map_err(crate::accounts::display_err)?;
    if meta.len() > MAX_READ_BYTES {
        return Err("截图文件过大，无法预览".to_string());
    }
    let bytes = fs::read(&path).map_err(crate::accounts::display_err)?;
    if !is_valid_png(&bytes) {
        return Err("截图文件内容已损坏".to_string());
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:image/png;base64,{encoded}"))
}

/// 用系统查看器打开指定失败截图，或在 Finder 中定位选中
pub(crate) fn open_screenshot(app: &AppHandle, raw_path: &str, reveal: bool) -> Result<(), String> {
    let dir = screenshots_dir(app)?;
    let path = resolve_safe_screenshot_path(&dir, raw_path)?;
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if reveal {
            cmd.arg("-R");
        }
        cmd.arg(&path);
        cmd.spawn().map_err(crate::accounts::display_err)?;
        return Ok(());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = reveal;
        crate::accounts::open_path_in_file_manager(&path)
    }
}

/// 在文件管理器中打开自动登录失败截图目录
pub(crate) fn open_screenshots_dir(app: &AppHandle) -> Result<(), String> {
    let dir = screenshots_dir(app)?;
    crate::accounts::open_path_in_file_manager(&dir)
}

/// 在无痕登录窗口关闭前捕获失败现场 PNG 截图并落盘（失败时静默降级返回 `None`，绝不阻断流程）
pub(crate) async fn capture_failure_screenshot(
    app: &AppHandle,
    window: &WebviewWindow,
    email: &str,
    error_code: &str,
) -> Option<String> {
    let masked = mask_email(email);

    // 尝试遮蔽可能明文显示的密码字段，防止截入敏感信息；超时或报错直接忽略
    let _ = window.eval(MASK_SENSITIVE_INPUTS_SCRIPT);
    tokio::time::sleep(Duration::from_millis(80)).await;

    let captured = capture_webview_png_with_fallback(window).await;
    let (method, png_bytes) = match captured {
        Ok(result) => result,
        Err(reason) => {
            log_line!("[auto-login] [{masked}] 捕获失败现场截图未成功：{reason}");
            return None;
        }
    };

    let dir = match screenshots_dir(app) {
        Ok(dir) => dir,
        Err(err) => {
            log_line!("[auto-login] [{masked}] 无法创建错误截图目录：{err}");
            return None;
        }
    };
    let filename = build_screenshot_filename(email, error_code);
    match save_png_with_retention(
        &dir,
        &filename,
        &png_bytes,
        MAX_SCREENSHOTS,
        Duration::from_secs(MAX_SCREENSHOT_AGE_SECS),
    ) {
        Ok(path) => {
            let path_str = path.to_string_lossy().to_string();
            log_line!(
                "[auto-login] [{masked}] 已保存失败现场截图 method={method} bytes={} file={filename}",
                png_bytes.len()
            );
            Some(path_str)
        }
        Err(err) => {
            log_line!("[auto-login] [{masked}] 写入失败现场截图出错：{err}");
            None
        }
    }
}

/// 多层截图通道：优先 WKWebView 原生异步快照，失败自动降级到 NSView 缓存快照
///
/// 对 `embedded_browser::cdp_bridge` 暴露，让内置浏览器的 CDP 兼容端点具备
/// `Page.captureScreenshot` 能力（视觉识别流程的前提）。该通道不要求窗口可见，
/// 也不需要屏幕录制权限。
#[cfg(target_os = "macos")]
pub(crate) async fn capture_webview_png_with_fallback(
    window: &WebviewWindow,
) -> Result<(&'static str, Vec<u8>), String> {
    match capture_macos_wkwebview_snapshot(window).await {
        Ok(bytes) if is_valid_png(&bytes) => return Ok(("wkwebview_snapshot", bytes)),
        Ok(_) => {
            log_line!("[auto-login] WKWebView 快照返回空图，降级到 NSView 渲染快照");
        }
        Err(err) => {
            log_line!("[auto-login] WKWebView 快照失败（{err}），降级到 NSView 渲染快照");
        }
    }

    let bytes = capture_macos_nsview_snapshot(window).await?;
    if !is_valid_png(&bytes) {
        return Err("NSView 降级快照返回无效 PNG".to_string());
    }
    Ok(("nsview_cache_display", bytes))
}

#[cfg(not(target_os = "macos"))]
pub(crate) async fn capture_webview_png_with_fallback(
    _window: &WebviewWindow,
) -> Result<(&'static str, Vec<u8>), String> {
    Err("当前平台暂不支持无痕 WebView 原生截图".to_string())
}

#[cfg(target_os = "macos")]
async fn capture_macos_wkwebview_snapshot(window: &WebviewWindow) -> Result<Vec<u8>, String> {
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::autoreleasepool;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSError;
    use std::sync::{Arc, Mutex};
    use tokio::sync::oneshot;

    let (tx, rx) = oneshot::channel::<Result<Vec<u8>, String>>();
    let tx_slot = Arc::new(Mutex::new(Some(tx)));
    let dispatch_slot = Arc::clone(&tx_slot);

    window
        .with_webview(move |webview| {
            let wk_ptr = webview.inner() as *mut AnyObject;
            if wk_ptr.is_null() {
                if let Ok(mut guard) = dispatch_slot.lock() {
                    if let Some(sender) = guard.take() {
                        let _ = sender.send(Err("WKWebView 指针为空".to_string()));
                    }
                }
                return;
            }
            let cb_slot = Arc::clone(&dispatch_slot);
            let block = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
                let encoded = autoreleasepool(|_| encode_ns_image_to_png(image, error));
                if let Ok(mut guard) = cb_slot.lock() {
                    if let Some(sender) = guard.take() {
                        let _ = sender.send(encoded);
                    }
                }
            });
            unsafe {
                let _: () = msg_send![
                    wk_ptr,
                    takeSnapshotWithConfiguration: std::ptr::null::<AnyObject>(),
                    completionHandler: &*block
                ];
            }
        })
        .map_err(|err| format!("调度 WKWebView 快照失败：{err}"))?;

    match tokio::time::timeout(Duration::from_secs(4), rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("WKWebView 快照回调通道关闭".to_string()),
        Err(_) => Err("WKWebView 快照超时（4s）".to_string()),
    }
}

#[cfg(target_os = "macos")]
async fn capture_macos_nsview_snapshot(window: &WebviewWindow) -> Result<Vec<u8>, String> {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSBitmapImageFileType, NSView, NSWindow};
    use objc2_foundation::{NSDictionary, NSString};
    use objc2::runtime::AnyObject;
    use std::sync::{Arc, Mutex};
    use tokio::sync::oneshot;

    let (tx, rx) = oneshot::channel::<Result<Vec<u8>, String>>();
    let tx_slot = Arc::new(Mutex::new(Some(tx)));

    window
        .with_webview(move |webview| {
            let result = autoreleasepool(|_| -> Result<Vec<u8>, String> {
                let view_ptr = webview.inner() as *const NSView;
                let fallback_window = webview.ns_window() as *const NSWindow;
                let view_opt: Option<&NSView> = unsafe { view_ptr.as_ref() };
                let owned_content = if view_opt.is_none() {
                    unsafe { fallback_window.as_ref() }.and_then(|win| win.contentView())
                } else {
                    None
                };
                let Some(view) = view_opt.or(owned_content.as_deref()) else {
                    return Err("无法获取窗口视图".to_string());
                };
                let bounds = view.bounds();
                if bounds.size.width < 2.0 || bounds.size.height < 2.0 {
                    return Err("窗口视图尺寸过小".to_string());
                }
                let rep = view
                    .bitmapImageRepForCachingDisplayInRect(bounds)
                    .ok_or_else(|| "无法创建视图位图缓存".to_string())?;
                view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
                let props = NSDictionary::<NSString, AnyObject>::new();
                let png = unsafe {
                    rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
                }
                .ok_or_else(|| "NSView 快照 PNG 编码失败".to_string())?;
                Ok(png.to_vec())
            });
            if let Ok(mut guard) = tx_slot.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.send(result);
                }
            }
        })
        .map_err(|err| format!("调度 NSView 快照失败：{err}"))?;

    match tokio::time::timeout(Duration::from_secs(3), rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("NSView 快照通道关闭".to_string()),
        Err(_) => Err("NSView 快照超时（3s）".to_string()),
    }
}

#[cfg(target_os = "macos")]
fn encode_ns_image_to_png(
    image: *mut objc2_app_kit::NSImage,
    error: *mut objc2_foundation::NSError,
) -> Result<Vec<u8>, String> {
    use objc2::AnyThread;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::{NSDictionary, NSString};

    if let Some(err) = unsafe { error.as_ref() } {
        return Err(err.localizedDescription().to_string());
    }
    let Some(img) = (unsafe { image.as_ref() }) else {
        return Err("WKWebView 未返回图像对象".to_string());
    };

    let props = NSDictionary::<NSString, AnyObject>::new();

    // 优先走 CGImage 直接保留 Retina 分辨率
    if let Some(cg_image) =
        unsafe { img.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }
    {
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg_image);
        if let Some(png) =
            unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }
        {
            return Ok(png.to_vec());
        }
    }

    // 回退走 TIFFRepresentation -> NSBitmapImageRep -> PNG
    let tiff = img
        .TIFFRepresentation()
        .ok_or_else(|| "NSImage 无法导出 TIFF 数据".to_string())?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff)
        .ok_or_else(|| "无法从 TIFF 构建位图对象".to_string())?;
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }
        .ok_or_else(|| "NSImage PNG 编码失败".to_string())?;
    Ok(png.to_vec())
}
