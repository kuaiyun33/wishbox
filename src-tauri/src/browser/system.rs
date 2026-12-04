use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use block2::RcBlock;
use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
use objc2::rc::autoreleasepool;
use objc2::runtime::{AnyObject, Bool};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSCompositingOperation, NSImage, NSRunningApplication,
    NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{
    NSBundle, NSDictionary, NSError, NSFileManager, NSRect, NSSize, NSString, NSURL,
};
use objc2_uniform_type_identifiers::UTTypeHTML;
use plist::Value;

use super::plist::is_browser_plist;
use super::{BrowserApp, BrowserBindings, BrowserSnapshot, SetDefaultResult};

const ROLE_VIEWER: u32 = 0x0000_0002;
const ROLE_EDITOR: u32 = 0x0000_0004;
const ROLE_ALL: u32 = 0xFFFF_FFFF;
/// 等 openApplicationAtURL 完成回调的时间（冷启动浏览器可能要几秒）
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(90);
static DEFAULT_CHANGE: Mutex<()> = Mutex::new(());

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn LSCopyDefaultHandlerForURLScheme(in_url_scheme: CFStringRef) -> CFStringRef;
    fn LSCopyAllHandlersForURLScheme(in_url_scheme: CFStringRef) -> CFArrayRef;
    fn LSCopyDefaultRoleHandlerForContentType(
        in_content_type: CFStringRef,
        in_role: u32,
    ) -> CFStringRef;
    fn LSSetDefaultRoleHandlerForContentType(
        in_content_type: CFStringRef,
        in_role: u32,
        in_handler_bundle_id: CFStringRef,
    ) -> i32;
    fn LSCopyApplicationURLsForBundleIdentifier(
        in_bundle_identifier: CFStringRef,
        out_error: *mut *const std::ffi::c_void,
    ) -> CFArrayRef;
}

struct Candidate {
    bundle_id: String,
    path: PathBuf,
    name: String,
}

pub fn snapshot() -> Result<BrowserSnapshot, String> {
    autoreleasepool(|_| {
        let browsers = discover()?
            .into_iter()
            .map(|candidate| BrowserApp {
                bundle_id: candidate.bundle_id,
                name: candidate.name,
                icon_png_base64: icon_png_base64(&candidate.path),
            })
            .collect();
        Ok(BrowserSnapshot {
            browsers,
            bindings: read_bindings(),
        })
    })
}

#[derive(Clone, Copy)]
enum BindingKind {
    Https,
    Http,
    Html,
}

impl BindingKind {
    fn matches(self, bindings: &BrowserBindings, bundle_id: &str) -> bool {
        let current = match self {
            Self::Https => &bindings.https_bundle_id,
            Self::Http => &bindings.http_bundle_id,
            Self::Html if !bindings.html_mismatch => &bindings.html_bundle_id,
            Self::Html => return false,
        };
        current.as_deref() == Some(bundle_id)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Https => "HTTPS",
            Self::Http => "HTTP",
            Self::Html => "HTML",
        }
    }
}

/// 请求 macOS 修改系统默认项；等待用户确认后以三项系统读回为准。
pub fn set_default(bundle_id: &str) -> Result<SetDefaultResult, String> {
    let _guard = DEFAULT_CHANGE
        .try_lock()
        .map_err(|_| "正在等待上一次默认浏览器切换完成".to_string())?;
    let path = browser_path(bundle_id)?;
    let mut bindings = read_bindings();
    let mut warning = None;
    for kind in [BindingKind::Https, BindingKind::Http, BindingKind::Html] {
        if kind.matches(&bindings, bundle_id) {
            continue;
        }
        let change = request_binding(&path, kind);
        bindings = read_bindings();
        if let Err(error) = change {
            if !kind.matches(&bindings, bundle_id) {
                warning = Some(format!("{}：{error}", kind.label()));
                break;
            }
        } else if matches!(kind, BindingKind::Html) && bindings.html_mismatch {
            // 系统已允许设置 HTML 默认项；继续统一旧系统可能遗留的 Viewer / Editor 角色。
            let _ = set_role("public.html", ROLE_VIEWER, bundle_id);
            let _ = set_role("public.html", ROLE_EDITOR, bundle_id);
            bindings = read_bindings();
        }
    }
    let applied = bindings.agreed_bundle_id.as_deref() == Some(bundle_id);
    Ok(SetDefaultResult {
        requested_bundle_id: bundle_id.to_string(),
        applied,
        bindings,
        warning,
    })
}

/// 凭本次系统发现结果取得应用路径，拒绝任意路径及非浏览器 Bundle ID。
fn browser_path(bundle_id: &str) -> Result<PathBuf, String> {
    if bundle_id.is_empty() {
        return Err(super::EMPTY_BUNDLE_ID.to_string());
    }
    autoreleasepool(|_| discover())?
        .into_iter()
        .find(|candidate| candidate.bundle_id == bundle_id)
        .map(|candidate| candidate.path)
        .ok_or_else(|| super::UNKNOWN_BROWSER.to_string())
}

fn request_binding(path: &Path, kind: BindingKind) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<Result<(), String>>();
    autoreleasepool(|_| {
        let url =
            NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path.to_string_lossy()), true);
        let workspace = NSWorkspace::sharedWorkspace();
        let handler = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: 系统只在此回调期间借出 NSError；跨线程仅返回其文字。
            let result = unsafe { error.as_ref() }.map_or(Ok(()), |error| {
                Err(error.localizedDescription().to_string())
            });
            let _ = tx.send(result);
        });
        match kind {
            BindingKind::Https | BindingKind::Http => {
                workspace.setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
                    &url,
                    &NSString::from_str(&kind.label().to_ascii_lowercase()),
                    Some(&handler),
                );
            }
            BindingKind::Html => {
                // SAFETY: UTTypeHTML 是系统导出的常量，随 macOS 提供。
                workspace.setDefaultApplicationAtURL_toOpenContentType_completionHandler(
                    &url,
                    unsafe { UTTypeHTML },
                    Some(&handler),
                );
            }
        }
    });
    rx.recv_timeout(CONFIRM_TIMEOUT)
        .map_err(|_| "等待系统确认超时，请重新读取后再试".to_string())?
}

/// 打开并激活已发现的浏览器；等待系统完成进程启动。
pub fn open(bundle_id: &str) -> Result<(), String> {
    let path = browser_path(bundle_id)?;
    let done = autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let url =
            NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path.to_string_lossy()), true);
        let configuration = NSWorkspaceOpenConfiguration::configuration();
        configuration.setActivates(true);
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        // 注：回调在系统队列上执行，NSError 只在回调里读，跨线程只传字符串
        let handler = RcBlock::new(
            move |_app: *mut NSRunningApplication, error: *mut NSError| {
                let outcome = match unsafe { error.as_ref() } {
                    Some(error) => Err(error.localizedDescription().to_string()),
                    None => Ok(()),
                };
                let _ = tx.send(outcome);
            },
        );
        workspace.openApplicationAtURL_configuration_completionHandler(
            &url,
            &configuration,
            Some(&*handler),
        );
        rx
    });
    done.recv_timeout(OPEN_TIMEOUT)
        .map_err(|_| format!("打开浏览器超时（{} 秒没有回应）", OPEN_TIMEOUT.as_secs()))?
}

fn discover() -> Result<Vec<Candidate>, String> {
    let mut bundle_ids = BTreeSet::new();
    bundle_ids.extend(scheme_handlers("https"));
    bundle_ids.extend(scheme_handlers("http"));

    let mut candidates = Vec::new();
    for bundle_id in bundle_ids {
        let Some(path) = preferred_browser_path(&bundle_id) else {
            continue;
        };
        candidates.push(Candidate {
            name: localized_name(&path),
            bundle_id,
            path,
        });
    }
    candidates.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.bundle_id.cmp(&right.bundle_id))
    });
    Ok(candidates)
}

/// 同一 bundle id 的多份安装只留一份，优先 /Applications
fn preferred_browser_path(bundle_id: &str) -> Option<PathBuf> {
    let mut paths = application_paths(bundle_id);
    paths.sort_by(|left, right| path_rank(right).cmp(&path_rank(left)));
    paths.into_iter().find(|path| plist_is_browser(path))
}

fn path_rank(path: &Path) -> (i32, i32) {
    let text = path.to_string_lossy();
    let mut score = 0;
    if text.starts_with("/Applications/") {
        score += 100;
    } else if text.contains("/System/Applications/") {
        score += 80;
    } else if text.contains("/Applications/") {
        score += 50;
    }
    if text.starts_with("/Volumes/") {
        score -= 50;
    }
    if text.contains("/updates/") {
        score -= 40;
    }
    (score, -(text.len() as i32))
}

fn plist_is_browser(app_path: &Path) -> bool {
    let plist_path = app_path.join("Contents").join("Info.plist");
    let Ok(value) = Value::from_file(plist_path) else {
        return false;
    };
    is_browser_plist(&value)
}

pub fn read_bindings() -> BrowserBindings {
    let https_bundle_id = default_scheme("https");
    let http_bundle_id = default_scheme("http");
    let html_all = default_role("public.html", ROLE_ALL);
    let html_viewer = default_role("public.html", ROLE_VIEWER);
    let html_editor = default_role("public.html", ROLE_EDITOR);
    let (html_bundle_id, html_mismatch) = html_binding(html_all, html_viewer, html_editor);
    let agreed_bundle_id = agreed_id(
        &https_bundle_id,
        &http_bundle_id,
        &html_bundle_id,
        html_mismatch,
    );
    BrowserBindings {
        https_bundle_id,
        http_bundle_id,
        html_bundle_id,
        html_mismatch,
        agreed_bundle_id,
    }
}

fn agreed_id(
    https_bundle_id: &Option<String>,
    http_bundle_id: &Option<String>,
    html_bundle_id: &Option<String>,
    html_mismatch: bool,
) -> Option<String> {
    if html_mismatch {
        return None;
    }
    match (https_bundle_id, http_bundle_id, html_bundle_id) {
        (Some(https), Some(http), Some(html)) if https == http && http == html => {
            Some(https.clone())
        }
        _ => None,
    }
}

/// 三项角色读回一致才算 HTML 绑定已确定
fn html_binding(
    all: Option<String>,
    viewer: Option<String>,
    editor: Option<String>,
) -> (Option<String>, bool) {
    let present = [all.as_deref(), viewer.as_deref(), editor.as_deref()];
    let values: Vec<&str> = present.into_iter().flatten().collect();
    if values.is_empty() {
        return (None, false);
    }
    let agreed = values.iter().all(|value| *value == values[0]);
    if agreed && all.is_some() {
        return (all, false);
    }
    (None, true)
}

fn scheme_handlers(scheme: &str) -> Vec<String> {
    let scheme = CFString::new(scheme);
    let raw = unsafe { LSCopyAllHandlersForURLScheme(scheme.as_concrete_TypeRef()) };
    copy_strings(raw)
}

fn default_scheme(scheme: &str) -> Option<String> {
    let scheme = CFString::new(scheme);
    let raw = unsafe { LSCopyDefaultHandlerForURLScheme(scheme.as_concrete_TypeRef()) };
    copy_string(raw)
}

fn default_role(content_type: &str, role: u32) -> Option<String> {
    let content_type = CFString::new(content_type);
    let raw =
        unsafe { LSCopyDefaultRoleHandlerForContentType(content_type.as_concrete_TypeRef(), role) };
    copy_string(raw)
}

fn set_role(content_type: &str, role: u32, bundle_id: &str) -> i32 {
    let content_type = CFString::new(content_type);
    let bundle_id = CFString::new(bundle_id);
    unsafe {
        LSSetDefaultRoleHandlerForContentType(
            content_type.as_concrete_TypeRef(),
            role,
            bundle_id.as_concrete_TypeRef(),
        )
    }
}

fn application_paths(bundle_id: &str) -> Vec<PathBuf> {
    let bundle_id = CFString::new(bundle_id);
    let raw = unsafe {
        LSCopyApplicationURLsForBundleIdentifier(bundle_id.as_concrete_TypeRef(), ptr::null_mut())
    };
    if raw.is_null() {
        return Vec::new();
    }
    let array = unsafe { <CFArray<CFURL> as TCFType>::wrap_under_create_rule(raw) };
    array.iter().filter_map(|url| url.to_path()).collect()
}

fn copy_string(raw: CFStringRef) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    let value = unsafe { CFString::wrap_under_create_rule(raw) };
    let text = value.to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn copy_strings(raw: CFArrayRef) -> Vec<String> {
    if raw.is_null() {
        return Vec::new();
    }
    let array = unsafe { <CFArray<CFString> as TCFType>::wrap_under_create_rule(raw) };
    array
        .iter()
        .map(|item| item.to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn localized_name(path: &Path) -> String {
    let fallback = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("未命名应用")
        .to_string();
    let text = path.to_string_lossy();
    let ns_path = NSString::from_str(&text);
    if let Some(bundle) = NSBundle::bundleWithURL(&NSURL::fileURLWithPath(&ns_path)) {
        if let Some(name) = bundle_display_name(&bundle) {
            return name;
        }
    }
    let displayed = NSFileManager::defaultManager().displayNameAtPath(&ns_path);
    let name = displayed.to_string();
    if name.is_empty() { fallback } else { name }
}

fn bundle_display_name(bundle: &NSBundle) -> Option<String> {
    for key in ["CFBundleDisplayName", "CFBundleName"] {
        let key = NSString::from_str(key);
        let Some(value) = bundle.objectForInfoDictionaryKey(&key) else {
            continue;
        };
        let Ok(text) = value.downcast::<NSString>() else {
            continue;
        };
        let name = text.to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_mismatch_prevents_claiming_all_bindings_applied() {
        let id = Some("com.example.Browser".into());
        let (html, mismatch) =
            html_binding(id.clone(), id.clone(), Some("com.example.Editor".into()));
        assert_eq!((html.clone(), mismatch), (None, true));
        assert_eq!(agreed_id(&id, &id, &html, mismatch), None);
        let (html, mismatch) = html_binding(id.clone(), id.clone(), id.clone());
        assert_eq!(agreed_id(&id, &id, &html, mismatch), id);
    }

    #[test]
    fn rejects_non_browser_target_without_opening_anything() {
        assert!(browser_path("").is_err());
        assert!(browser_path("com.apple.Terminal").is_err());
    }

    #[test]
    #[ignore = "只读本机系统浏览器，手动运行"]
    fn live_snapshot_reads_system_browsers() -> Result<(), String> {
        let snapshot = snapshot()?;
        let mut seen = BTreeSet::new();
        assert!(!snapshot.browsers.is_empty());
        for browser in &snapshot.browsers {
            assert!(seen.insert(browser.bundle_id.clone()), "发现重复应用");
            assert!(!browser.name.is_empty());
            let icon = base64::engine::general_purpose::STANDARD
                .decode(&browser.icon_png_base64)
                .map_err(|error| error.to_string())?;
            assert!(icon.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        assert!(!seen.contains("com.apple.TextEdit"));
        println!(
            "读取 {} 个浏览器；三项绑定一致：{}",
            seen.len(),
            snapshot.bindings.agreed_bundle_id.is_some()
        );
        Ok(())
    }
}

fn icon_cache() -> &'static Mutex<HashMap<PathBuf, String>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn icon_png_base64(path: &Path) -> String {
    if let Some(cached) = icon_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(path).cloned())
    {
        return cached;
    }
    let encoded = render_icon(path);
    if !encoded.is_empty() {
        if let Ok(mut cache) = icon_cache().lock() {
            cache.insert(path.to_path_buf(), encoded.clone());
        }
    }
    encoded
}

/// 把应用图标画成小图再编码
///
/// 注：不取原始大图，避免进入页面时卡住
fn render_icon(path: &Path) -> String {
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let image = NSWorkspace::sharedWorkspace().iconForFile(&ns_path);
    let size = NSSize {
        width: 64.0,
        height: 64.0,
    };
    let draw = RcBlock::new(move |rect: NSRect| {
        image.drawInRect_fromRect_operation_fraction(
            rect,
            NSRect::ZERO,
            NSCompositingOperation::SourceOver,
            1.0,
        );
        Bool::YES
    });
    let canvas = NSImage::imageWithSize_flipped_drawingHandler(size, false, &draw);
    let Some(tiff) = canvas.TIFFRepresentation() else {
        return String::new();
    };
    let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff) else {
        return String::new();
    };
    let properties = NSDictionary::<NSString, AnyObject>::new();
    let Some(png) = (unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties)
    }) else {
        return String::new();
    };
    base64::engine::general_purpose::STANDARD.encode(png.to_vec())
}
