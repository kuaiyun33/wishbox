//! 遮罩窗口：每块屏一个（规格 §4.2、§8.1）
//!
//! 注：窗口层级、激活应用用到 AppKit，平台范围 macOS

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Emitter, EventTarget, Manager, WebviewUrl, WebviewWindowBuilder, Wry};
use tauri_plugin_global_shortcut::{Code, GlobalShortcut, Shortcut};

use super::state::{lock, snap_state};
use super::thread::{WAIT, on_main, wait_until};
use super::{SnapDisplay, permission};
use crate::applog::log_line;

/// 遮罩窗口 label 前缀，capabilities 用 `snaptrans-overlay-*` 匹配
pub(crate) const OVERLAY_PREFIX: &str = "snaptrans-overlay-";
/// 未授权时发给 main 的事件（规格 §7.5）
const NEED_PERMISSION_EVENT: &str = "snaptrans://need-permission";
/// snaptrans_show_main 显示主窗口后发给 main 的事件，不带 payload（契约补充）
const SHOW_MAIN_EVENT: &str = "snaptrans://show-main";
/// 未授权时 start 的错误（规格 §7.5）
const NO_PERMISSION: &str = "未获得屏幕录制权限";
/// 遮罩建好后等前端 ready 的时间，超时就强制显示（总架构 2026-10-17 21:33 定 2 秒）
const READY_TIMEOUT: Duration = Duration::from_secs(2);
/// 强制显示也失败时提示框里的话（总架构 2026-10-17 21:33）
const OPEN_FAILED: &str = "截图窗口打开失败";
/// 遮罩代数：每次建好一批遮罩、每次 close_overlays 都加一；超时检查发现代数变了就不动
static OVERLAY_GENERATION: AtomicU64 = AtomicU64::new(0);
/// 串行化遮罩期间 Esc 的注册、注销（含「看还有没有遮罩」的判断），见 unregister_escape_unless
static ESCAPE_LOCK: Mutex<()> = Mutex::new(());
/// 遮罩层级 = kCGMaximumWindowLevel（规格 §4.1 实测 2147483631）
#[cfg(target_os = "macos")]
pub(crate) const OVERLAY_LEVEL: isize = 2_147_483_631;
/// NSNormalWindowLevel；打开保存对话框时临时降到这一级
#[cfg(target_os = "macos")]
pub(crate) const NORMAL_LEVEL: isize = 0;

/// 截全部屏并为每块屏建一个隐藏的遮罩窗口
///
/// 注：先截屏后建窗口，遮罩不会被截进去；遮罩已打开且全部可见时直接返回现有显示器列表。
/// 建好后起一个 READY_TIMEOUT 的超时检查（见 spawn_ready_watchdog）。失败常驻写日志，成功过程按 winlog 开关门控
pub fn start(app: &AppHandle) -> Result<Vec<SnapDisplay>, String> {
    if crate::winlog::enabled() {
        log_line!("[snaptrans] start：开始");
    }
    let result = start_inner(app);
    match &result {
        Ok(displays) => {
            if crate::winlog::enabled() {
                log_line!("[snaptrans] start：完成，{} 块屏", displays.len());
            }
        }
        Err(error) => log_line!("[snaptrans] start：失败：{error}"),
    }
    result
}

fn start_inner(app: &AppHandle) -> Result<Vec<SnapDisplay>, String> {
    let state = snap_state(app)?;
    let _starting = lock(&state.starting)?;
    if overlay_open(app) {
        let displays = {
            let frames = lock(&state.frames)?;
            let mut displays: Vec<SnapDisplay> =
                frames.values().map(|frame| frame.display.clone()).collect();
            displays.sort_by_key(|display| (!display.is_primary, display.display_id));
            displays
        };
        if !displays.is_empty() && overlays_visible(app) {
            if crate::winlog::enabled() {
                log_line!("[snaptrans] 遮罩已打开且可见，沿用现有遮罩");
            }
            return Ok(displays);
        }
        // 注：有窗口却不可见、或没有冻结帧，属于残留（总架构 2026-10-17 21:33 批准），先关掉再重新截。
        // 前端 ready 前（最多 READY_TIMEOUT）再按快捷键也会走到这里，重新截一次
        log_line!(
            "[snaptrans] 遮罩残留（不可见或没有冻结帧，冻结帧 {} 块），先关掉再重新截",
            displays.len()
        );
        close_overlays(app, "重新截屏前清理残留遮罩")?;
    }
    if !permission::permission().granted {
        return Err(NO_PERMISSION.to_string());
    }
    // 注：窗口快照紧挨着截冻结帧取；失败不阻止截图，只是 snaptrans_windows 会报「没有这块屏幕的窗口快照」
    let snapshot = super::windows::window_snapshot();
    let frames = capture(app)?;
    let displays: Vec<SnapDisplay> = frames.iter().map(|frame| frame.display.clone()).collect();
    if crate::winlog::enabled() {
        log_line!("[snaptrans] 截屏完成，{} 块屏", displays.len());
    }
    {
        let mut stored = lock(&state.frames)?;
        stored.clear();
        for frame in frames {
            stored.insert(frame.display.display_id, frame);
        }
    }
    {
        let mut stored = lock(&state.windows)?;
        stored.clear();
        match snapshot {
            Ok(raw) => {
                let windows = super::windows::filter_windows(raw, std::process::id());
                *stored = super::windows::assign_windows(&windows, &displays);
            }
            Err(error) => log_line!("[snaptrans] 读取窗口快照失败：{error}"),
        }
    }
    if let Err(error) = build_overlays(app, &displays) {
        let _ = close_overlays(app, "建遮罩失败");
        return Err(format!("遮罩窗口创建失败：{error}"));
    }
    register_escape(app);
    let generation = OVERLAY_GENERATION
        .fetch_add(1, Ordering::SeqCst)
        .wrapping_add(1);
    let display_ids = displays.iter().map(|display| display.display_id).collect();
    spawn_ready_watchdog(app, generation, display_ids);
    Ok(displays)
}

#[cfg(target_os = "macos")]
fn capture(app: &AppHandle) -> Result<Vec<super::FrozenFrame>, String> {
    let scales = super::capture::screen_scales(app)?;
    super::capture::capture_displays(&scales)
}

#[cfg(not(target_os = "macos"))]
fn capture(_app: &AppHandle) -> Result<Vec<super::FrozenFrame>, String> {
    Err("截屏失败：截图翻译只支持 macOS".to_string())
}

/// 启动内建截图翻译并处理录屏权限。
///
/// 注：在后台线程调用。未授权时不建遮罩：显示主窗口、发事件让它切到 /snaptrans，并请求一次权限
pub(crate) fn start_interactive(app: &AppHandle) -> Result<(), String> {
    if crate::winlog::enabled() {
        log_line!("[snaptrans] 开始截图翻译");
        crate::winlog::log(app, "开始截图翻译时");
    }
    if !permission::permission().granted {
        log_line!("[snaptrans] 没有屏幕录制权限，转去主窗口引导");
        if let Err(error) = crate::settings::reveal_main(app, "permission") {
            log_line!("[snaptrans] 显示主窗口失败：{error}");
        }
        if let Err(error) = emit_to_main(app, NEED_PERMISSION_EVENT) {
            log_line!("[snaptrans] 发送未授权事件失败：{error}");
        }
        if let Err(error) = permission::request_permission(app) {
            log_line!("[snaptrans] 请求屏幕录制权限失败：{error}");
        }
        return Ok(());
    }
    start(app).map(|_| ())
}

/// 在后台响应截图快捷键和菜单栏。
pub(crate) fn start_from_hotkey(app: &AppHandle) {
    if let Err(error) = start_interactive(app) {
        crate::settings::notice::show(app, error);
    }
}

/// 「重新截图」快捷键的入口（settings 规格 §2.2 第 2 项、§6.7）
///
/// 注：在后台线程调用。只在遮罩打开时响应【提案，§6.7】：关掉现有遮罩、丢掉冻结帧，
/// 重新截屏建遮罩；遮罩没打开时什么也不做（只记日志）。
/// 未核实，等产品调研查官方：官方「重新截屏」是否重新截屏、遮罩没开时是否响应
/// （snaptrans 规格 L905 遮罩工具栏的「重新截屏」是保留冻结帧；总架构 2026-10-17 19:34 裁定保持现做法）
pub(crate) fn recapture(app: &AppHandle) {
    if !overlay_open(app) {
        if crate::winlog::enabled() {
            log_line!("[snaptrans] 遮罩没有打开，忽略「重新截图」");
        }
        return;
    }
    if let Err(error) = close_overlays(app, "重新截图快捷键") {
        log_line!("[snaptrans] 重新截图时关闭遮罩失败：{error}");
        return;
    }
    if let Err(error) = start_interactive(app) {
        log_line!("[snaptrans] 重新截图失败：{error}");
    }
}

/// 是否还有遮罩窗口
fn overlay_open(app: &AppHandle) -> bool {
    app.webview_windows()
        .keys()
        .any(|label| label.starts_with(OVERLAY_PREFIX))
}

/// 遮罩窗口是否全部可见；读不到可见性的按不可见算
fn overlays_visible(app: &AppHandle) -> bool {
    app.webview_windows()
        .iter()
        .filter(|(label, _)| label.starts_with(OVERLAY_PREFIX))
        .all(|(_, window)| matches!(window.is_visible(), Ok(true)))
}

/// 在主线程里一次建好所有遮罩；建的期间临时把 activationPolicy 切到 Prohibited
///
/// 注：wry 0.57.0 每建一个 webview 都会激活应用（src/wkwebview/mod.rs L694–703，macOS 14+
/// 调 NSApplication::activate），和 visible(false)/focused(false) 无关。应用一激活，系统把它的
/// main 和 key 窗口带到前面（Apple 文档 NSApplication.ActivationOptions.activateAllWindows），
/// 主窗口就先于遮罩出来（app.log 15:52:48Z：建遮罩前 active=false，建遮罩后 active=true，
/// 主窗口 key=true）。
/// 这里照 tauri-nspanel 的 no_activate（src/builder.rs L982–1046）：建窗口期间切 Prohibited
/// （Apple 文档：Prohibited 的应用不能被激活），建完在同一个主线程闭包里切回，build 失败也切回
fn build_overlays(app: &AppHandle, displays: &[SnapDisplay]) -> Result<(), String> {
    let handle = app.clone();
    let displays = displays.to_vec();
    on_main(app, move || {
        let previous = platform::suspend_activation();
        let mut result: Result<(), String> = Ok(());
        for display in &displays {
            if let Err(error) = build_overlay(&handle, display) {
                result = Err(error);
                break;
            }
        }
        platform::resume_activation(previous);
        result
    })?
}

/// 建一块屏的遮罩窗口（规格 §4.2 表格）
///
/// 注：由 build_overlays 在主线程调用
fn build_overlay(app: &AppHandle, display: &SnapDisplay) -> Result<(), String> {
    let label = format!("{OVERLAY_PREFIX}{}", display.display_id);
    if crate::winlog::enabled() {
        log_line!(
            "[snaptrans] 建遮罩 {label}：{}x{} @ ({}, {})",
            display.width,
            display.height,
            display.x,
            display.y
        );
        crate::winlog::log(app, "建遮罩前");
    }
    let url = WebviewUrl::App(
        format!(
            "index.html#/snaptrans/overlay?display={}",
            display.display_id
        )
        .into(),
    );
    WebviewWindowBuilder::new(app, label, url)
        .title("截图翻译")
        .decorations(false)
        .position(display.x, display.y)
        .inner_size(display.width, display.height)
        .resizable(false)
        .shadow(false)
        .visible(false)
        // 注：不在创建时抢焦点。focused(true) 会让窗口创建时 makeKeyAndOrderFront，
        // 应用被激活，隐藏的主窗口跟着出来
        .focused(false)
        .accept_first_mouse(true)
        .visible_on_all_workspaces(true)
        .transparent(false)
        .build()
        .map(|_| ())
        .map_err(|error| error.to_string())?;
    crate::winlog::log(app, "建遮罩后");
    Ok(())
}

/// 前端画好冻结帧后调用：设层级、显示、聚焦，读回 is_visible；失败常驻写日志，成功按 winlog 门控
pub fn overlay_ready(app: &AppHandle, display_id: u32) -> Result<(), String> {
    if crate::winlog::enabled() {
        log_line!("[snaptrans] 前端报 ready：遮罩 {display_id}");
    }
    let result = show_overlay(app, display_id);
    match &result {
        Ok(()) => {
            if crate::winlog::enabled() {
                log_line!("[snaptrans] 遮罩 {display_id} 已显示");
            }
        }
        Err(error) => log_line!("[snaptrans] 显示遮罩 {display_id} 失败：{error}"),
    }
    result
}

/// 显示一块屏的遮罩：设层级、放到最前、设为本应用的 key 窗口，读回 is_visible
///
/// 注：overlay_ready 和超时强制显示共用这一套。
/// 不用 window.show()/set_focus()：tao 0.37.1 的 set_visible(true) 是 makeKeyAndOrderFront
/// （src/platform_impl/macos/window.rs L666–671），set_focus 还会 activateIgnoringOtherApps
/// （util/async.rs L237–244），应用一激活系统就把主窗口带到前面。
/// 这里用 orderFrontRegardless（Apple 文档：应用不在前台也能放到本层最前，不改 key/main 窗口），
/// 再 makeKeyWindow 让遮罩成为本应用的 key/main 窗口，都不激活应用
fn show_overlay(app: &AppHandle, display_id: u32) -> Result<(), String> {
    let label = format!("{OVERLAY_PREFIX}{display_id}");
    let window = app
        .get_webview_window(&label)
        .ok_or_else(|| "没有这块屏幕的遮罩窗口".to_string())?;
    let debug = crate::winlog::enabled();
    if debug {
        crate::winlog::log(app, &format!("显示遮罩 {display_id} 前"));
    }
    platform::raise_overlay(app, &window)?;
    platform::order_front(app, &window)?;
    if debug {
        crate::winlog::log(app, &format!("显示遮罩 {display_id} 后"));
    }
    match window.is_visible() {
        Ok(true) => Ok(()),
        Ok(false) => Err("遮罩窗口没有显示出来".to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// 遮罩建好后等 READY_TIMEOUT，还有没显示出来的就强制显示（总架构 2026-10-17 21:33 批准）
///
/// 注：前端 ready 之前遮罩是隐藏的。merge-9 日志里遮罩窗口一直 visible 0、前端没有走到 ready，
/// 原因未实测。强制显示走和 overlay_ready 相同的 show_overlay；强制显示也失败才关掉遮罩、
/// 弹提示框（OPEN_FAILED + 日志路径）。期间遮罩被关掉或重新截过（代数变了）就什么也不做
fn spawn_ready_watchdog(app: &AppHandle, generation: u64, display_ids: Vec<u32>) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("snaptrans-ready-watchdog".to_string())
        .spawn(move || {
            std::thread::sleep(READY_TIMEOUT);
            ready_watchdog(&app, generation, &display_ids);
        });
    if let Err(error) = spawned {
        log_line!("[snaptrans] 启动遮罩超时检查失败：{error}");
    }
}

/// 超时检查本体；在后台线程调用（要等主线程、要弹提示框）
fn ready_watchdog(app: &AppHandle, generation: u64, display_ids: &[u32]) {
    let state = match snap_state(app) {
        Ok(state) => state,
        Err(error) => {
            log_line!("[snaptrans] 遮罩超时检查：{error}");
            return;
        }
    };
    // 注：和 start 互斥，避免检查到一半遮罩被重新截
    let _starting = match lock(&state.starting) {
        Ok(guard) => guard,
        Err(error) => {
            log_line!("[snaptrans] 遮罩超时检查：{error}");
            return;
        }
    };
    if OVERLAY_GENERATION.load(Ordering::SeqCst) != generation {
        return;
    }
    let mut failed = Vec::new();
    for &display_id in display_ids {
        let label = format!("{OVERLAY_PREFIX}{display_id}");
        let Some(window) = app.get_webview_window(&label) else {
            continue;
        };
        if matches!(window.is_visible(), Ok(true)) {
            continue;
        }
        log_line!(
            "[snaptrans] 遮罩 {display_id} 建好 {} 毫秒后仍不可见（前端没有 ready），强制显示",
            READY_TIMEOUT.as_millis()
        );
        match show_overlay(app, display_id) {
            Ok(()) => log_line!("[snaptrans] 强制显示遮罩 {display_id} 成功"),
            Err(error) => {
                log_line!("[snaptrans] 强制显示遮罩 {display_id} 失败：{error}");
                failed.push(display_id);
            }
        }
    }
    if failed.is_empty() {
        return;
    }
    if OVERLAY_GENERATION.load(Ordering::SeqCst) != generation {
        log_line!("[snaptrans] 强制显示失败时遮罩已被关闭或重新截，不再提示");
        return;
    }
    if let Err(error) = close_overlays(app, "超时强制显示失败") {
        log_line!("[snaptrans] 强制显示失败后关闭遮罩也失败：{error}");
    }
    let path = crate::applog::log_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "（文件日志没有初始化）".to_string());
    crate::settings::show_notice(app, format!("{OPEN_FAILED}\n日志：{path}"));
}

/// 关掉所有遮罩窗口、清空冻结帧和窗口快照；读回已经没有这类 label 才算成功
///
/// 注：先把遮罩代数加一，让还没触发的超时检查作废。reason 写明是哪条路径关的，
/// 写进日志并带给注销 Esc 的日志。所有主动关遮罩的路径都走这里；
/// 其他方式销毁的遮罩由 overlay_destroyed（WindowEvent::Destroyed）兜底注销 Esc
pub fn close_overlays(app: &AppHandle, reason: &str) -> Result<(), String> {
    OVERLAY_GENERATION.fetch_add(1, Ordering::SeqCst);
    if crate::winlog::enabled() {
        log_line!("[snaptrans] 关闭遮罩（{reason}）");
    }
    unregister_escape_unless(app, reason, None);
    crate::winlog::log(app, "关闭遮罩前");
    let state = snap_state(app)?;
    lock(&state.frames)?.clear();
    lock(&state.windows)?.clear();
    for (label, window) in app.webview_windows() {
        if label.starts_with(OVERLAY_PREFIX) {
            let _ = platform::order_out(app, &window);
            let _ = window.destroy();
        }
    }
    let closed = wait_until(|| !overlay_open(app), WAIT);
    crate::winlog::log(app, "关闭遮罩后");
    if closed {
        Ok(())
    } else {
        Err("遮罩窗口没有全部关闭".to_string())
    }
}

/// 遮罩打开期间临时注册的全局 Esc（不带修饰键）
///
/// 注：遮罩不激活应用，应用不在前台时键盘事件不会送到遮罩的 webview（前端 OverlayView.vue
/// L81–86 的 keydown 收不到），所以 Esc 改由全局快捷键接住。tauri-plugin-global-shortcut 2.4.1
/// 的 register / unregister 会同步切到主线程（src/lib.rs L111–122、L132、L227）；
/// global-hotkey 0.8.0 在 macOS 上允许不带修饰键（src/platform_impl/macos/mod.rs L83–123，
/// Escape 扫描码 0x35 见 L464）
fn escape_shortcut() -> Shortcut {
    Shortcut::new(None, Code::Escape)
}

/// 是不是遮罩期间的 Esc（快捷键回调用来分派）
pub(crate) fn is_escape(shortcut: &Shortcut) -> bool {
    *shortcut == escape_shortcut()
}

/// 注册遮罩期间的 Esc；失败只记日志（那样只能点遮罩上的按钮退出）
///
/// 注：持 ESCAPE_LOCK，和注销互斥
fn register_escape(app: &AppHandle) {
    let _guard = ESCAPE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(manager) = app.try_state::<GlobalShortcut<Wry>>() else {
        log_line!("[snaptrans] 快捷键插件未初始化，遮罩期间的 Esc 没有注册");
        return;
    };
    let shortcut = escape_shortcut();
    if manager.is_registered(shortcut) {
        if crate::winlog::enabled() {
            log_line!("[snaptrans] 遮罩期间的 Esc 已经注册着");
        }
        return;
    }
    match manager.register(shortcut) {
        Ok(()) => {
            if crate::winlog::enabled() {
                log_line!("[snaptrans] 遮罩期间注册全局 Esc 成功");
            }
        }
        Err(error) => log_line!("[snaptrans] 遮罩期间注册全局 Esc 失败：{error}"),
    }
}

/// 注销遮罩期间的 Esc；失败常驻记日志，常规成功/跳过按 winlog 开关门控（幂等）
///
/// 注：destroyed 为 Some(label) 时（遮罩窗口销毁事件），除这个 label 外还有遮罩就保留 Esc。
/// 判断和注销都持 ESCAPE_LOCK：register_escape 在建完新遮罩后才注册，所以旧遮罩的销毁事件
/// 要么看到新遮罩而保留，要么在注册之前注销完。只能在后台线程调用：插件的 unregister
/// 会 run_on_main_thread 再阻塞等结果（tauri-plugin-global-shortcut 2.4.1 src/lib.rs L111–122）
fn unregister_escape_unless(app: &AppHandle, reason: &str, destroyed: Option<&str>) {
    let _guard = ESCAPE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(label) = destroyed {
        let others = app
            .webview_windows()
            .keys()
            .filter(|other| other.starts_with(OVERLAY_PREFIX) && other.as_str() != label)
            .count();
        if others > 0 {
            if crate::winlog::enabled() {
                log_line!("[snaptrans] 注销全局 Esc（{reason}）：还有 {others} 个遮罩，保留");
            }
            return;
        }
    }
    let Some(manager) = app.try_state::<GlobalShortcut<Wry>>() else {
        log_line!("[snaptrans] 注销全局 Esc（{reason}）：快捷键插件未初始化，跳过");
        return;
    };
    let shortcut = escape_shortcut();
    if !manager.is_registered(shortcut) {
        if crate::winlog::enabled() {
            log_line!("[snaptrans] 注销全局 Esc（{reason}）：没有注册着，跳过");
        }
        return;
    }
    match manager.unregister(shortcut) {
        Ok(()) => {
            if crate::winlog::enabled() {
                log_line!("[snaptrans] 注销全局 Esc（{reason}）：成功");
            }
        }
        Err(error) => log_line!("[snaptrans] 注销全局 Esc（{reason}）：失败：{error}"),
    }
}

/// 遮罩窗口销毁（WindowEvent::Destroyed）时兜底注销 Esc
///
/// 注：窗口事件在主线程回调，这里另起线程再注销，避免在主线程上阻塞等主线程
/// （见 unregister_escape_unless）。覆盖不经 close_overlays 的销毁（例如系统或其他代码关窗）
pub(crate) fn overlay_destroyed(app: &AppHandle, label: &str) {
    let app = app.clone();
    let label = label.to_string();
    let spawned = std::thread::Builder::new()
        .name("snaptrans-overlay-destroyed".to_string())
        .spawn(move || {
            let reason = format!("遮罩窗口 {label} 销毁");
            unregister_escape_unless(&app, &reason, Some(&label));
        });
    if let Err(error) = spawned {
        log_line!("[snaptrans] 遮罩窗口销毁后起线程注销 Esc 失败：{error}");
    }
}

/// 全局 Esc 按下：有遮罩就关掉；没有遮罩说明是残留注册，注销掉
///
/// 注：在后台线程调用（close_overlays 要等窗口销毁）
pub(crate) fn escape_pressed(app: &AppHandle) {
    if overlay_open(app) {
        if crate::winlog::enabled() {
            log_line!("[snaptrans] 遮罩期间按下 Esc，关闭遮罩");
        }
        if let Err(error) = close_overlays(app, "全局 Esc") {
            log_line!("[snaptrans] 按 Esc 关闭遮罩失败：{error}");
        }
    } else {
        log_line!("[snaptrans] 按下 Esc 时没有遮罩，注销残留的 Esc");
        unregister_escape_unless(app, "全局 Esc 时没有遮罩（残留注册）", None);
    }
}

/// 显示并聚焦 main 窗口，再通知它跳到 /snaptrans
///
/// 注：用于「切换到词典窗口」（用户决定：打开主窗口）。复用 `settings::reveal_main` 显示、聚焦、
/// 读回可见后，发 `snaptrans://show-main` 给 main；发事件失败也报错。未授权引导同样复用
/// `settings::reveal_main`，只发 need-permission
pub fn show_main(app: &AppHandle) -> Result<(), String> {
    crate::settings::reveal_main(app, "snaptrans_show_main")?;
    emit_to_main(app, SHOW_MAIN_EVENT)
        .map_err(|error| format!("主窗口已显示，但发送跳转事件失败：{error}"))
}

/// 发不带 payload 的事件给 label 为 main 的 WebviewWindow
///
/// 注：tauri 2.12.4 `Emitter::emit_to`（src/lib.rs L1009）+ `EventTarget::webview_window`；
/// Rust 侧只匹配 main，但 tauri 会把事件也交给任何 webview 里 target 为 Any 的 JS 监听
/// （src/event/listener.rs L346–351 match_any_or_filter），前端要用当前窗口的 listen
fn emit_to_main(app: &AppHandle, event: &str) -> Result<(), String> {
    app.emit_to(EventTarget::webview_window("main"), event, ())
        .map_err(|error| error.to_string())
}

/// 把所有遮罩窗口设到指定层级
///
/// 注：保存对话框（NSSavePanel）层级低于遮罩，打开前降级、关闭后恢复（规格 §8.3【提案】）
#[cfg(target_os = "macos")]
pub(crate) fn set_overlay_level(app: &AppHandle, level: isize) -> Result<(), String> {
    for (label, window) in app.webview_windows() {
        if label.starts_with(OVERLAY_PREFIX) {
            platform::set_level(app, &window, level)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSWindow, NSWindowAnimationBehavior,
        NSWindowCollectionBehavior,
    };
    use tauri::{AppHandle, WebviewWindow};

    use super::{NORMAL_LEVEL, OVERLAY_LEVEL};
    use crate::applog::log_line;
    use crate::snaptrans::thread::on_main;
    use crate::winlog::policy_name;

    /// 设遮罩层级 2147483631，并加 canJoinAllSpaces | fullScreenAuxiliary
    ///
    /// 注：在主线程执行
    pub(super) fn raise_overlay(app: &AppHandle, window: &WebviewWindow) -> Result<(), String> {
        let window = window.clone();
        on_main(app, move || {
            let ns_window = ns_window(&window)?;
            ns_window.setLevel(OVERLAY_LEVEL);
            ns_window.setCollectionBehavior(
                ns_window.collectionBehavior()
                    | NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
            Ok(())
        })?
    }

    /// 改窗口层级
    ///
    /// 注：在主线程执行
    pub(super) fn set_level(
        app: &AppHandle,
        window: &WebviewWindow,
        level: isize,
    ) -> Result<(), String> {
        let window = window.clone();
        on_main(app, move || {
            ns_window(&window)?.setLevel(level);
            Ok(())
        })?
    }

    /// 关闭遮罩前先降回普通层级并立即从屏幕移除（`orderOut`）。
    ///
    /// 注：上游 `tao 0.37.1`（`platform_impl/macos/window.rs` L246–255）在 `alloc/init`（+1）后
    /// 误用 `Retained::retain`（再 +1）而非 `Retained::from_raw`，且 L262 设置了
    /// `setReleasedWhenClosed(false)`，导致 `window.destroy()` 后 `TaoWindow` 仍以 `visible=false`
    /// 滞留在 `NSApp.windows()`；同时 `wry 0.57.0`（`wkwebview/mod.rs` L1432–1435）在 Drop 时
    /// 也会额外 `retain` webview。此处绝不调用 `setReleasedWhenClosed(true)` 或手动 `release`，
    /// 避免在上游修复后或 `UnownedWindow`/`WindowDelegate` Drop 时触发 double-free / UAF。
    pub(super) fn order_out(app: &AppHandle, window: &WebviewWindow) -> Result<(), String> {
        let window = window.clone();
        on_main(app, move || {
            let ns_window = ns_window(&window)?;
            ns_window.setLevel(NORMAL_LEVEL);
            ns_window.orderOut(None);
            Ok(())
        })?
    }

    /// 把遮罩放到最前并设为本应用的 key 窗口，不激活应用
    ///
    /// 注：orderFrontRegardless 不要求应用是前台（Apple 文档：even if its application isn't
    /// active），所以主窗口不会被一起拉出来。animationBehavior 设 None，免得系统做出现动画。
    /// makeKeyWindow 只改本应用的 keyWindow/mainWindow（objc2-app-kit 0.3.2 NSWindow.rs L1171），
    /// 不激活应用（Apple 文档 activate(ignoringOtherApps:)：makeKey 只保证应用激活时它是 key）；
    /// 这样用户点遮罩把应用激活时，系统带到前面的 main/key 窗口是遮罩而不是主窗口。
    /// 在主线程执行
    pub(super) fn order_front(app: &AppHandle, window: &WebviewWindow) -> Result<(), String> {
        let window = window.clone();
        on_main(app, move || {
            let ns_window = ns_window(&window)?;
            ns_window.setAnimationBehavior(NSWindowAnimationBehavior::None);
            ns_window.orderFrontRegardless();
            ns_window.makeKeyWindow();
            Ok(())
        })?
    }

    /// 建遮罩前临时把 activationPolicy 切到 Prohibited，返回建完要恢复的 policy
    ///
    /// 注：只在主线程调用（build_overlays 的闭包里）。应用已经是活动状态时不切：
    /// 这时 wry 的 activate 不会再带出别的窗口，也避免切 policy 打断正在用的应用；
    /// 原来就是 Prohibited 也不切。原来是 Regular 时切换会让 Dock 图标暂时消失（未核实）
    pub(super) fn suspend_activation() -> Option<NSApplicationActivationPolicy> {
        let Some(mtm) = MainThreadMarker::new() else {
            log_line!("[snaptrans] 建遮罩：不在主线程，没有临时禁止激活");
            return None;
        };
        let ns_app = NSApplication::sharedApplication(mtm);
        let previous = ns_app.activationPolicy();
        if ns_app.isActive() {
            if crate::winlog::enabled() {
                log_line!(
                    "[snaptrans] 建遮罩：应用已是活动状态（policy={}），不切 policy",
                    policy_name(previous)
                );
            }
            return None;
        }
        if previous == NSApplicationActivationPolicy::Prohibited {
            return None;
        }
        let accepted = ns_app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
        let back = ns_app.activationPolicy();
        if !accepted || back != NSApplicationActivationPolicy::Prohibited || crate::winlog::enabled()
        {
            log_line!(
                "[snaptrans] 建遮罩：policy {} → prohibited，系统返回 {accepted}，读回 {}",
                policy_name(previous),
                policy_name(back)
            );
        }
        Some(previous)
    }

    /// 建完遮罩后恢复 suspend_activation 记下的 policy；None 时什么也不做
    ///
    /// 注：只在主线程调用
    pub(super) fn resume_activation(previous: Option<NSApplicationActivationPolicy>) {
        let Some(previous) = previous else {
            return;
        };
        let Some(mtm) = MainThreadMarker::new() else {
            log_line!("[snaptrans] 建遮罩后：不在主线程，policy 没有恢复");
            return;
        };
        let ns_app = NSApplication::sharedApplication(mtm);
        let accepted = ns_app.setActivationPolicy(previous);
        let back = ns_app.activationPolicy();
        if !accepted || back != previous || crate::winlog::enabled() {
            log_line!(
                "[snaptrans] 建遮罩后：policy 恢复为 {}，系统返回 {accepted}，读回 {}，active={}",
                policy_name(previous),
                policy_name(back),
                ns_app.isActive()
            );
        }
    }

    /// 取 NSWindow 引用
    ///
    /// 注：只能在主线程调用；指针来自 tauri 的 ns_window()，窗口存活期间有效
    fn ns_window(window: &WebviewWindow) -> Result<&NSWindow, String> {
        let pointer = window.ns_window().map_err(|error| error.to_string())?;
        let pointer = pointer as *const NSWindow;
        unsafe { pointer.as_ref() }.ok_or_else(|| "拿不到原生窗口".to_string())
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use tauri::{AppHandle, WebviewWindow};

    pub(super) fn raise_overlay(_app: &AppHandle, _window: &WebviewWindow) -> Result<(), String> {
        Err("截图翻译只支持 macOS".to_string())
    }

    pub(super) fn order_front(_app: &AppHandle, _window: &WebviewWindow) -> Result<(), String> {
        Err("截图翻译只支持 macOS".to_string())
    }

    pub(super) fn suspend_activation() -> Option<()> {
        None
    }

    pub(super) fn resume_activation(_previous: Option<()>) {}

    pub(super) fn order_out(_app: &AppHandle, _window: &WebviewWindow) -> Result<(), String> {
        Ok(())
    }
}
