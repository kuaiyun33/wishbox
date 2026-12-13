//! 设置（规格 docs/specs/settings.md）
//!
//! 通用 5 项（§2.2 第 9–13 项）：开机启动、隐藏 Dock、关窗后不占 Dock、
//! 开机自启不占 Dock、手动打开显示主窗口；外加托盘、关窗与 Dock 重开的处理。
//! 截图翻译 18 项（§2.2 第 1–8、14–23 项）：snaptrans.json 的统一读写入口（SQ5、§3.2），
//! 4 个全局快捷键（§5、§6.7），提示音与自动朗读（§6.4、§6.5）。
//! 平台范围：Dock / 登录项 / 启动方式 / 声音 / 朗读只支持 macOS（14.0+），其他平台读回 unknown 或报错。

mod dock;
mod hotkeys;
mod launch;
mod login_item;
mod main_thread;
pub(crate) mod notice;
mod snaptrans_file;
mod sound;
mod speech;
pub(crate) mod store;
mod tray;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

pub(crate) use notice::show as show_notice;

use serde::{Deserialize, Serialize};
use tauri::{App, AppHandle, Emitter, EventTarget, Manager, State, Window, WindowEvent};
use tauri_plugin_global_shortcut::Shortcut;

use crate::applog::log_line;
use crate::snaptrans::HotkeyStatus;
use hotkeys::HotkeyRuntime;

/// settings.json 当前版本
pub(crate) const SETTINGS_VERSION: u32 = 1;
const SETTINGS_FILE: &str = "settings.json";
/// snaptrans.json 当前版本（§3.4：缺 version 按 0，0→1 只有 accelerator → captureAccelerator）
pub(crate) const SNAPTRANS_VERSION: u32 = 1;
/// 截图翻译设置文件（snaptrans 规格 Q18 定的文件名，§3.2 沿用）
const SNAPTRANS_FILE: &str = "snaptrans.json";
const MAIN_LABEL: &str = "main";
/// 设置变化，payload 为 SettingsSnapshot，全局发（所有窗口、所有 target 的监听都收到）
const EVENT_CHANGED: &str = "settings://changed";
/// 让 main 打开设置，payload 为 "general" | "snaptrans"，只发给 main
const EVENT_OPEN: &str = "settings://open";
const STATE_ERROR: &str = "设置状态异常";
/// 文件来自更新版本时修改被拒的文案（§3.4【提案】）
const READ_ONLY_ERROR: &str = "设置文件来自更新的版本，修改将不会保存";
/// 「显示菜单栏图标」和「始终隐藏 Dock」冲突时拒绝写入的文案前缀
const ENTRY_CONFLICT: &str = "菜单栏图标和 Dock 图标不能同时隐藏";

/// 总设置（settings.json 的 general）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralSettings {
    /// 始终不占 Dock（Accessory）
    pub hide_dock: bool,
    /// 显示菜单栏图标（托盘），JSON 名 showMenuBarIcon；旧文件缺这个字段时读成 true
    #[serde(default = "default_true")]
    pub show_menu_bar_icon: bool,
    /// 关闭主窗口后不占 Dock：拦截关窗、隐藏窗口、切 Accessory
    pub hide_dock_on_close: bool,
    /// 开机自启时不占 Dock、不弹主窗口
    pub hide_dock_on_login: bool,
    /// 手动打开时显示主窗口
    pub show_home_on_launch: bool,
}

impl Default for GeneralSettings {
    /// 默认保持现行为（总架构 2026-10-17 19:09）
    fn default() -> Self {
        Self {
            hide_dock: false,
            show_menu_bar_icon: true,
            hide_dock_on_close: false,
            hide_dock_on_login: false,
            show_home_on_launch: true,
        }
    }
}

/// serde 字段默认值 true（show_menu_bar_icon）
fn default_true() -> bool {
    true
}

/// 会让应用不占 Dock 的开关，按字段顺序；第二项是错误文案里用的名字
///
/// 注：名字取前端设置弹窗的开关文案 src/layouts/SettingsModal.vue L34「关闭窗口后不占用 Dock」、
/// L35「开机自启后不占 Dock、不弹主窗口」；hideDock 沿用原有文案「始终隐藏 Dock」
/// （L33 开关全文是「始终隐藏 Dock（只留菜单栏）」，L142 提示也写「已始终隐藏 Dock」）
fn dock_hiding_items(general: &GeneralSettings) -> [(bool, &'static str); 3] {
    [
        (general.hide_dock, "「始终隐藏 Dock」"),
        (general.hide_dock_on_close, "「关闭窗口后不占用 Dock」"),
        (
            general.hide_dock_on_login,
            "「开机自启后不占 Dock、不弹主窗口」",
        ),
    ]
}

/// 把开关名按字段顺序用「、」连起来
fn join_labels(labels: &[&str]) -> String {
    labels.join("、")
}

/// 写入前核对：菜单栏图标关着时，不占 Dock 的三个开关（hideDock、hideDockOnClose、
/// hideDockOnLogin）一个都不能开，否则用户可能找不回应用
///
/// 注：只看写入后的新值是否冲突，不替用户改任何一项；Err 都以「菜单栏图标和 Dock 图标不能同时隐藏：」
/// 开头。冲突时按下面的规则定文案（开关名都按字段顺序、用「、」连接）：
/// 1. 这次把菜单栏图标关掉，同时又新开了任一开关 →「请至少保留一个」；
/// 2. 这次把菜单栏图标关掉，开关都是原来就开着的 →「已开启<所有开着的开关>，不能再隐藏菜单栏图标」；
/// 3. 菜单栏图标原来就关着，这次新开了开关 →「菜单栏图标已隐藏，不能再开启<这次新开的开关>」；
/// 4. 其余（原值本身已冲突且这次两边都没改）→「请至少保留一个」
fn check_entry(old: &GeneralSettings, new: &GeneralSettings) -> Result<(), String> {
    if new.show_menu_bar_icon {
        return Ok(());
    }
    let on: Vec<&str> = dock_hiding_items(new)
        .into_iter()
        .filter(|(enabled, _)| *enabled)
        .map(|(_, label)| label)
        .collect();
    if on.is_empty() {
        return Ok(());
    }
    let turned_on: Vec<&str> = dock_hiding_items(old)
        .into_iter()
        .zip(dock_hiding_items(new))
        .filter(|((was, _), (now, _))| *now && !*was)
        .map(|(_, (_, label))| label)
        .collect();
    let icon_turned_off = old.show_menu_bar_icon;
    let detail = match (icon_turned_off, turned_on.is_empty()) {
        (true, false) => "请至少保留一个".to_string(),
        (true, true) => format!("已开启{}，不能再隐藏菜单栏图标", join_labels(&on)),
        (false, false) => format!("菜单栏图标已隐藏，不能再开启{}", join_labels(&turned_on)),
        (false, true) => "请至少保留一个".to_string(),
    };
    Err(format!("{ENTRY_CONFLICT}：{detail}"))
}

/// 启动时修复：菜单栏图标关着、又开着任一不占 Dock 的开关时，强制显示菜单栏图标（只改内存），
/// 返回要记的警告（列出冲突的开关）
///
/// 注：选菜单栏图标而不是改 Dock 相关开关，因为那些是用户明确要的行为，菜单栏图标占位更小；
/// 文件不改写，下次保存通用设置时按内存里的值写回
fn repair_entry(general: &mut GeneralSettings) -> Option<String> {
    if general.show_menu_bar_icon {
        return None;
    }
    let on: Vec<&str> = dock_hiding_items(general)
        .into_iter()
        .filter(|(enabled, _)| *enabled)
        .map(|(_, label)| label)
        .collect();
    if on.is_empty() {
        return None;
    }
    general.show_menu_bar_icon = true;
    Some(format!(
        "{ENTRY_CONFLICT}：设置文件里菜单栏图标已隐藏，同时开启了{}，本次强制显示菜单栏图标",
        join_labels(&on)
    ))
}

/// settings.json 整体
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsFile {
    /// 缺省读成 0（规格 §3.4：缺 version 按 0 处理）
    #[serde(default)]
    pub version: u32,
    pub general: GeneralSettings,
}

impl Default for SettingsFile {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            general: GeneralSettings::default(),
        }
    }
}

/// 默认展示（§2.2 第 7 项）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ViewMode {
    Contrast,
    Original,
    /// 官方：对照默认关、结果默认铺译图
    #[default]
    Translated,
}

/// 完成后复制（§2.2 第 8 项）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CopyMode {
    None,
    /// 参考值，待官方实测（参考值 1 = 自动复制译文）
    #[default]
    Translation,
    Original,
    Contrast,
}

/// 提取文字的格式（§2.2 第 8 项「提取文字」；SQ12 总架构裁定补进 snaptrans.json）
///
/// 取值与前端 src/types/snaptrans.ts 的 `GetTextType` 一一对应：
/// "origin" | "trans" | "originAndTrans" | "contrast"；只有 contrast 与官方偏好同名
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum GetTextType {
    Origin,
    Trans,
    OriginAndTrans,
    /// 前端原默认值（stores/snaptrans.ts L39）
    #[default]
    Contrast,
}

/// 快捷键槽位（§4.1）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HotkeySlot {
    Capture,
    Recapture,
    Clipboard,
    ToggleResult,
}

/// 截图翻译设置（snaptrans.json 整体，§4.1）；默认值见 snaptrans_file.rs 的 `impl Default`
///
/// 快捷键存 accelerator 字符串（SQ2），未设置为 null
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SnaptransSettings {
    /// 缺省读成 0（§3.4：缺 version 按 0 处理）
    #[serde(default)]
    pub version: u32,
    /// 兼容旧文件 {"accelerator": ...}（§3.2）
    #[serde(alias = "accelerator")]
    pub capture_accelerator: Option<String>,
    pub recapture_accelerator: Option<String>,
    pub clipboard_accelerator: Option<String>,
    pub toggle_result_accelerator: Option<String>,
    pub from_lang: String,
    pub to_lang: String,
    pub view_mode: ViewMode,
    pub copy_mode: CopyMode,
    pub get_text_type: GetTextType,
    pub play_sound: bool,
    pub auto_speak: bool,
    pub pin_by_default: bool,
    pub auto_close: bool,
    pub auto_close_sec: u32,
    pub ocr_accurate: bool,
    pub show_boxes: bool,
    pub merge_lines: bool,
    pub keep_line_breaks: bool,
    pub overlay_alpha: f64,
}

/// 4 个快捷键的读回（HotkeyStatus 复用 snaptrans 的同名结构）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyStatusSet {
    pub capture: HotkeyStatus,
    pub recapture: HotkeyStatus,
    pub clipboard: HotkeyStatus,
    pub toggle_result: HotkeyStatus,
}

impl HotkeyStatusSet {
    pub(crate) fn get(&self, slot: HotkeySlot) -> &HotkeyStatus {
        match slot {
            HotkeySlot::Capture => &self.capture,
            HotkeySlot::Recapture => &self.recapture,
            HotkeySlot::Clipboard => &self.clipboard,
            HotkeySlot::ToggleResult => &self.toggle_result,
        }
    }

    fn get_mut(&mut self, slot: HotkeySlot) -> &mut HotkeyStatus {
        match slot {
            HotkeySlot::Capture => &mut self.capture,
            HotkeySlot::Recapture => &mut self.recapture,
            HotkeySlot::Clipboard => &mut self.clipboard,
            HotkeySlot::ToggleResult => &mut self.toggle_result,
        }
    }
}

/// 开机启动读回
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginItemStatus {
    /// status == enabled
    pub enabled: bool,
    /// notRegistered / enabled / requiresApproval / notFound / unknown
    pub status: String,
    pub error: Option<String>,
}

/// 本次启动方式
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchContext {
    /// 是否判定为开机自启
    pub launched_at_login: bool,
    /// 判定依据：appleEvent:lgit / appleEvent:lgitFalse / appleEvent:noLgit / none
    pub evidence: String,
}

/// 一次读取的全部设置（§4.1）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    pub general: GeneralSettings,
    pub snaptrans: SnaptransSettings,
    pub login_item: LoginItemStatus,
    pub hotkeys: HotkeyStatusSet,
    pub launch: LaunchContext,
    /// NSApplication.activationPolicy 读回：regular / accessory / prohibited / unknown
    pub activation_policy: String,
    pub warnings: Vec<String>,
}

/// 托管的设置状态
pub struct SettingsState {
    /// settings.json 路径；找不到配置目录时为空，修改不能保存
    path: Option<PathBuf>,
    /// 文件来自更新版本时只读
    read_only: bool,
    /// snaptrans.json 路径；找不到配置目录时为空，修改不能保存
    snap_path: Option<PathBuf>,
    /// snaptrans.json 来自更新版本时只读
    snap_read_only: bool,
    launch: LaunchContext,
    /// 同时充当 settings.json 的写锁
    inner: Mutex<Inner>,
    /// snaptrans.json 的内存副本 + 4 个快捷键的注册状态；同时充当 snaptrans.json 的写锁。
    /// 持锁时会经插件同步切主线程注册快捷键，所以主线程上只能 try_lock（见 lock_snap）
    snap: Mutex<SnapInner>,
    /// 托盘菜单里要随快捷键更新的项；托盘没建起来时为空
    tray: Option<tray::TrayItems>,
}

struct SnapInner {
    settings: SnaptransSettings,
    hotkeys: HotkeyRuntime,
}

struct Inner {
    general: GeneralSettings,
    /// 启动时记下的警告（文件损坏、托盘失败等），每次快照都带上
    warnings: Vec<String>,
}

fn lock(state: &SettingsState) -> Result<MutexGuard<'_, Inner>, String> {
    state.inner.lock().map_err(|_| STATE_ERROR.to_string())
}

/// 拿 snaptrans 锁；在主线程上只 try_lock，忙就报错，避免和「持锁等主线程」的后台线程互相等死
fn lock_snap(state: &SettingsState) -> Result<MutexGuard<'_, SnapInner>, String> {
    #[cfg(target_os = "macos")]
    if objc2::MainThreadMarker::new().is_some() {
        return match state.snap.try_lock() {
            Ok(guard) => Ok(guard),
            Err(std::sync::TryLockError::WouldBlock) => Err("设置正在保存，请稍后再试".to_string()),
            Err(std::sync::TryLockError::Poisoned(_)) => Err(STATE_ERROR.to_string()),
        };
    }
    state.snap.lock().map_err(|_| STATE_ERROR.to_string())
}

/// snaptrans.json 可写时返回路径
fn writable_snap_path(state: &SettingsState) -> Result<PathBuf, String> {
    if state.snap_read_only {
        return Err(READ_ONLY_ERROR.to_string());
    }
    state
        .snap_path
        .clone()
        .ok_or_else(|| "找不到设置目录，修改不能保存".to_string())
}

fn settings_state(app: &AppHandle) -> Result<State<'_, SettingsState>, String> {
    app.try_state::<SettingsState>()
        .ok_or_else(|| STATE_ERROR.to_string())
}

fn current_general(app: &AppHandle) -> Result<GeneralSettings, String> {
    let state = settings_state(app)?;
    let inner = lock(&state)?;
    Ok(inner.general.clone())
}

/// 启动时调用（在 setup 里、主线程）：读文件、判定启动方式、建托盘、切 policy、按需显示主窗口
///
/// 注：任何一步失败都只记警告，不返回错误（setup 返回 Err 会 panic，release 是 panic=abort）
pub fn init(app: &mut App) {
    let handle = app.handle().clone();
    let launch = launch::detect();
    let mut warnings = Vec::new();
    let (path, loaded, snap_path, snap_loaded) = match app.path().app_config_dir() {
        Ok(dir) => {
            let path = dir.join(SETTINGS_FILE);
            let snap_path = dir.join(SNAPTRANS_FILE);
            let loaded = store::load::<SettingsFile>(&path);
            let snap_loaded = store::load::<SnaptransSettings>(&snap_path);
            (Some(path), loaded, Some(snap_path), snap_loaded)
        }
        Err(error) => {
            warnings.push(format!(
                "找不到设置目录：{error}；本次用默认值，修改不会保存"
            ));
            (
                None,
                store::Loaded {
                    file: SettingsFile::default(),
                    read_only: false,
                    warnings: Vec::new(),
                },
                None,
                store::Loaded {
                    file: SnaptransSettings::default(),
                    read_only: false,
                    warnings: Vec::new(),
                },
            )
        }
    };
    warnings.extend(loaded.warnings);
    warnings.extend(snap_loaded.warnings);
    let mut general = loaded.file.general.clone();
    if let Some(warning) = repair_entry(&mut general) {
        warnings.push(warning);
    }
    let mut snap_settings = snap_loaded.file;
    warnings.extend(snaptrans_file::normalize(&mut snap_settings));

    // 按文件逐个注册非 null 槽位；某个失败只标该槽位，不改文件（§0.6【提案】）
    let mut runtime = HotkeyRuntime::default();
    hotkeys::reconcile(&handle, &snap_settings, &mut runtime);
    let statuses = hotkeys::status_set(&snap_settings, &runtime);

    let tray = match tray::build(
        &handle,
        &tray::TrayAccelerators::from_status(&statuses),
        general.show_menu_bar_icon,
    ) {
        Ok(items) => Some(items),
        Err(error) => {
            warnings.push(error);
            None
        }
    };
    let tray_ok = tray.is_some();

    let plan = startup_plan(launch.launched_at_login, &general, tray_ok);
    if plan.tray_fallback {
        warnings.push(if tray_ok {
            "菜单栏图标已隐藏，本次不隐藏 Dock，并显示主窗口".to_string()
        } else {
            "托盘没有建起来，本次不隐藏 Dock，并显示主窗口".to_string()
        });
    }
    let StartupPlan {
        accessory, show, ..
    } = plan;
    if accessory && let Err(error) = dock::set(true) {
        warnings.push(error);
    }
    if show && let Err(error) = reveal_main(&handle, "startup") {
        warnings.push(format!("显示主窗口失败：{error}"));
    }
    for warning in &warnings {
        log_line!("[settings] {warning}");
    }

    app.manage(SettingsState {
        path,
        read_only: loaded.read_only,
        snap_path,
        snap_read_only: snap_loaded.read_only,
        launch,
        inner: Mutex::new(Inner { general, warnings }),
        snap: Mutex::new(SnapInner {
            settings: snap_settings,
            hotkeys: runtime,
        }),
        tray,
    });
}

/// 启动时怎么摆：要不要切 Accessory、要不要显示主窗口
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StartupPlan {
    accessory: bool,
    show: bool,
    /// 托盘失败导致不得不改成留在 Dock 并显示主窗口
    tray_fallback: bool,
}

/// §6.2 启动流程；hideDock 打开时 hideDockOnLogin 不起作用（§2.3）
///
/// 保证（见测试 startup_plan_never_strands_app）：不显示主窗口时，一定有可见的托盘可以找回；
/// 托盘失败或菜单栏图标隐藏时，要隐藏 Dock 或不弹窗口就改成显示主窗口并留在 Dock
fn startup_plan(launched_at_login: bool, general: &GeneralSettings, tray_ok: bool) -> StartupPlan {
    let tray_ok = tray_ok && general.show_menu_bar_icon;
    let hide_on_login = launched_at_login && general.hide_dock_on_login && !general.hide_dock;
    let accessory = general.hide_dock || hide_on_login;
    let show = if launched_at_login {
        !hide_on_login
    } else {
        general.show_home_on_launch
    };
    if !tray_ok && (accessory || !show) {
        // 没有托盘时，不占 Dock 或不弹窗口都会让用户找不回应用
        return StartupPlan {
            accessory: false,
            show: true,
            tray_fallback: true,
        };
    }
    StartupPlan {
        accessory,
        show,
        tray_fallback: false,
    }
}

/// 在工作线程读取登录项并组装设置快照
pub fn snapshot(app: &AppHandle) -> Result<SettingsSnapshot, String> {
    snapshot_with(app, login_item::read(), Vec::new())
}

fn snapshot_with(
    app: &AppHandle,
    login_item: LoginItemStatus,
    extra: Vec<String>,
) -> Result<SettingsSnapshot, String> {
    let (general, mut warnings, launch, snaptrans, hotkeys) = {
        let state = settings_state(app)?;
        let (general, warnings) = {
            let inner = lock(&state)?;
            (inner.general.clone(), inner.warnings.clone())
        };
        let snap = lock_snap(&state)?;
        let statuses = hotkeys::status_set(&snap.settings, &snap.hotkeys);
        (
            general,
            warnings,
            state.launch.clone(),
            snap.settings.clone(),
            statuses,
        )
    };
    warnings.extend(extra);
    let activation_policy = main_thread::on_main(app, dock::read)?;
    Ok(SettingsSnapshot {
        general,
        snaptrans,
        login_item,
        hotkeys,
        launch,
        activation_policy,
        warnings,
    })
}

/// 截图翻译设置的内存副本（snaptrans 模块只读这一份，SQ12）
pub(crate) fn snaptrans_settings(app: &AppHandle) -> Result<SnaptransSettings, String> {
    let state = settings_state(app)?;
    let snap = lock_snap(&state)?;
    Ok(snap.settings.clone())
}

/// 保存截图翻译设置（§5 settings_set_snaptrans）
///
/// 快捷键字段忽略（只能走 settings_set_hotkey，防止绕过注册校验）；其余字段夹取范围后原子写 + 读回；
/// 成功后全局发 settings://changed
pub fn set_snaptrans(
    app: &AppHandle,
    settings: SnaptransSettings,
) -> Result<SettingsSnapshot, String> {
    {
        let state = settings_state(app)?;
        let path = writable_snap_path(&state)?;
        let mut snap = lock_snap(&state)?;
        let mut next = settings;
        snaptrans_file::clamp_values(&mut next);
        next.version = SNAPTRANS_VERSION;
        for slot in HotkeySlot::ALL {
            *next.accelerator_mut(slot) = snap.settings.accelerator(slot).clone();
        }
        store::save(&path, &next)?;
        snap.settings = next;
    }
    let snapshot = snapshot(app)?;
    emit_changed(app, &snapshot);
    Ok(snapshot)
}

/// 改一个快捷键（§5 settings_set_hotkey）
///
/// ①解析、必须有修饰键 ②和其他 3 个槽位重复 → Err「与「X」冲突」 ③注销旧的、register 新的，
/// 失败恢复旧的且不写文件，返回该槽位 registered = false 和错误 ④成功后原子写 snaptrans.json + 读回；
/// 写文件失败撤销注册并报错
pub fn set_hotkey(
    app: &AppHandle,
    slot: HotkeySlot,
    accelerator: Option<String>,
) -> Result<HotkeyStatusSet, String> {
    let accelerator = snaptrans_file::clean_accelerator(accelerator);
    if let Some(value) = &accelerator {
        snaptrans_file::parse_accelerator(value)?;
    }
    let statuses = {
        let state = settings_state(app)?;
        let path = writable_snap_path(&state)?;
        let mut guard = lock_snap(&state)?;
        let snap = &mut *guard;
        if let Some(value) = &accelerator
            && let Some(other) = snaptrans_file::conflict_with(&snap.settings, slot, value)
        {
            return Err(snaptrans_file::conflict_message(other));
        }
        let before = snap.hotkeys.records[slot.index()].clone();
        match hotkeys::apply(app, &mut snap.hotkeys, slot, &accelerator)? {
            Some(failed) => {
                let mut statuses = hotkeys::status_set(&snap.settings, &snap.hotkeys);
                *statuses.get_mut(slot) = failed;
                statuses
            }
            None => {
                let mut next = snap.settings.clone();
                *next.accelerator_mut(slot) = accelerator;
                next.version = SNAPTRANS_VERSION;
                if let Err(error) = store::save(&path, &next) {
                    hotkeys::undo(app, &mut snap.hotkeys, slot, &before);
                    return Err(format!("保存设置失败，已恢复原快捷键：{error}"));
                }
                snap.settings = next;
                hotkeys::status_set(&snap.settings, &snap.hotkeys)
            }
        }
    };
    after_hotkeys_changed(app);
    Ok(statuses)
}

/// 恢复一个槽位的默认值（§5 settings_reset_hotkey；clipboard 默认 null）
pub fn reset_hotkey(app: &AppHandle, slot: HotkeySlot) -> Result<HotkeyStatusSet, String> {
    set_hotkey(app, slot, slot.default_accelerator())
}

/// 录键时暂停 / 恢复全部快捷键（§5 settings_suspend_hotkeys，§0.7 第 9 条）
///
/// 暂停：注销全部 4 个并记状态，任一注销失败就恢复已注销的并报错；
/// 恢复：按设置重新注册；返回读回的状态
pub fn suspend_hotkeys(app: &AppHandle, suspended: bool) -> Result<HotkeyStatusSet, String> {
    let statuses = {
        let state = settings_state(app)?;
        let mut guard = lock_snap(&state)?;
        let snap = &mut *guard;
        if suspended {
            hotkeys::suspend(app, &mut snap.hotkeys)?;
        } else {
            snap.hotkeys.suspended = false;
            hotkeys::reconcile(app, &snap.settings, &mut snap.hotkeys);
        }
        hotkeys::status_set(&snap.settings, &snap.hotkeys)
    };
    after_hotkeys_changed(app);
    Ok(statuses)
}

/// 读 4 个快捷键的状态
pub(crate) fn hotkey_statuses(app: &AppHandle) -> Result<HotkeyStatusSet, String> {
    let state = settings_state(app)?;
    let snap = lock_snap(&state)?;
    Ok(hotkeys::status_set(&snap.settings, &snap.hotkeys))
}

/// 按下的快捷键属于哪个槽位；暂停中、状态未就绪时为 None
///
/// 注：要在后台线程调用（会等 snaptrans 锁）
pub(crate) fn hotkey_slot_for(app: &AppHandle, shortcut: &Shortcut) -> Option<HotkeySlot> {
    let state = app.try_state::<SettingsState>()?;
    let snap = lock_snap(&state).ok()?;
    hotkeys::slot_for(&snap.hotkeys, shortcut)
}

/// 快捷键变了：更新托盘上显示的快捷键，全局发 settings://changed（锁已释放后调用）
fn after_hotkeys_changed(app: &AppHandle) {
    if let Ok(state) = settings_state(app)
        && let Some(items) = &state.tray
    {
        match hotkey_statuses(app) {
            Ok(statuses) => {
                if let Err(error) =
                    tray::refresh(items, &tray::TrayAccelerators::from_status(&statuses))
                {
                    log_line!("[settings] {error}");
                }
            }
            Err(error) => log_line!("[settings] 读快捷键状态失败：{error}"),
        }
    }
    match snapshot(app) {
        Ok(snapshot) => emit_changed(app, &snapshot),
        Err(error) => log_line!("[settings] 快捷键已更新，但读设置快照失败：{error}"),
    }
}

/// 试听提示音（§5 settings_preview_sound）：返回 NSSound.play() 的结果
pub fn preview_sound(app: &AppHandle) -> Result<bool, String> {
    main_thread::on_main(app, sound::play)?
}

/// 一次翻译完成后：按设置播提示音（playSound）、朗读译文（autoSpeak）
///
/// 注：在后台线程调用；失败只记日志，不影响翻译结果
pub(crate) fn on_translated(app: &AppHandle, translated_text: &str, target_lang: &str) {
    let settings = match snaptrans_settings(app) {
        Ok(settings) => settings,
        Err(error) => {
            log_line!("[settings] 读截图翻译设置失败：{error}");
            return;
        }
    };
    if settings.play_sound {
        match main_thread::on_main(app, sound::play) {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => log_line!("[settings] 提示音没有播放（NSSound.play 返回 false）"),
            Ok(Err(error)) | Err(error) => log_line!("[settings] 提示音失败：{error}"),
        }
    }
    let text = translated_text.trim().to_string();
    if settings.auto_speak && !text.is_empty() {
        let lang = target_lang.to_string();
        match main_thread::on_main(app, move || speech::speak(&text, &lang)) {
            Ok(Ok(())) => {}
            Ok(Err(error)) | Err(error) => log_line!("[settings] 朗读失败：{error}"),
        }
    }
}

/// 保存通用设置：原子写 + 读回，hideDock 变化时立即切 policy，showMenuBarIcon 变化时立即显示或隐藏托盘
///
/// 注：showMenuBarIcon 为 false 且 hideDock / hideDockOnClose / hideDockOnLogin 任一为 true 时拒绝写入，返回以
/// 「菜单栏图标和 Dock 图标不能同时隐藏」开头的 Err（见 check_entry）；
/// 写文件失败返回 Err、内存不变；文件已写好但切 policy 或托盘失败时返回快照并在 warnings 里写明
pub fn set_general(app: &AppHandle, general: GeneralSettings) -> Result<SettingsSnapshot, String> {
    let old = {
        let state = settings_state(app)?;
        if state.read_only {
            return Err(READ_ONLY_ERROR.to_string());
        }
        let path = state
            .path
            .clone()
            .ok_or_else(|| "找不到设置目录，修改不能保存".to_string())?;
        let mut inner = lock(&state)?;
        check_entry(&inner.general, &general)?;
        let file = SettingsFile {
            version: SETTINGS_VERSION,
            general: general.clone(),
        };
        store::save(&path, &file)?;
        std::mem::replace(&mut inner.general, general.clone())
    };

    let mut extra = Vec::new();
    if old.show_menu_bar_icon != general.show_menu_bar_icon
        && let Err(error) = tray::set_visible(app, general.show_menu_bar_icon)
    {
        extra.push(format!("设置已保存，但{error}"));
    }
    if old.hide_dock != general.hide_dock {
        // 关掉 hideDock 时只在主窗口可见时切回 Regular；窗口隐藏着就留在 Accessory，等显示时再切
        let visible = app
            .get_webview_window(MAIN_LABEL)
            .and_then(|window| window.is_visible().ok())
            .unwrap_or(false);
        let accessory = general.hide_dock;
        if accessory || visible {
            match main_thread::on_main(app, move || dock::set(accessory)) {
                Ok(Ok(())) => {}
                Ok(Err(error)) | Err(error) => extra.push(format!("设置已保存，但{error}")),
            }
        }
    }
    let snapshot = snapshot_with(app, login_item::read(), extra)?;
    emit_changed(app, &snapshot);
    Ok(snapshot)
}

/// 在工作线程登记或注销登录项，并复用同一次读回广播快照
pub fn set_launch_at_login(app: &AppHandle, enabled: bool) -> Result<LoginItemStatus, String> {
    let status = login_item::set(enabled);
    if let Ok(snapshot) = snapshot_with(app, status.clone(), Vec::new()) {
        emit_changed(app, &snapshot);
    }
    Ok(status)
}

/// 打开系统设置的登录项面板
pub fn open_login_items(app: &AppHandle) -> Result<(), String> {
    main_thread::on_main(app, login_item::open_settings)
}

/// 显示主窗口；page 为 "general" | "snaptrans" 时再发 settings://open
///
/// 注：hideDock 为 false 时先切回 Regular；读回主窗口可见才算成功。
/// source 写明是谁要显示主窗口（tray / on_reopen / 命令名），只用于日志
pub fn show_main(app: &AppHandle, page: Option<&str>, source: &str) -> Result<(), String> {
    if let Some(value) = page
        && value != "general"
        && value != "snaptrans"
    {
        return Err(format!("未知的设置页：{value}"));
    }
    let hide_dock = current_general(app)?.hide_dock;
    let mut policy_error = None;
    if !hide_dock {
        match main_thread::on_main(app, || dock::set(false)) {
            Ok(Ok(())) => {}
            Ok(Err(error)) | Err(error) => policy_error = Some(error),
        }
    }
    reveal_main(app, source)?;
    crate::doubao_media::alerts::on_app_opened(app, source);
    if let Some(value) = page {
        app.emit_to(EventTarget::webview_window(MAIN_LABEL), EVENT_OPEN, value)
            .map_err(|error| format!("主窗口已显示，但发送打开设置事件失败：{error}"))?;
    }
    match policy_error {
        Some(error) => Err(format!("主窗口已显示，但{error}")),
        None => Ok(()),
    }
}

/// 显示、聚焦、激活主窗口并读回可见
///
/// 注：开启 `WISHBOX_DEBUG_WINSTATE` 时前后各写一行窗口状态，source 写明调用方（排查主窗口被谁拉出来）
pub(crate) fn reveal_main(app: &AppHandle, source: &str) -> Result<(), String> {
    let debug = crate::winlog::enabled();
    if debug {
        log_line!("[main-window] {source}：unminimize + show + set_focus + activate 主窗口");
        crate::winlog::log(app, &format!("{source} 显示主窗口前"));
    }
    let window = app
        .get_webview_window(MAIN_LABEL)
        .ok_or_else(|| "找不到主窗口".to_string())?;
    window.unminimize().map_err(|error| error.to_string())?;
    window.show().map_err(|error| error.to_string())?;
    window.set_focus().map_err(|error| error.to_string())?;
    main_thread::on_main(app, dock::activate)?;
    if debug {
        crate::winlog::log(app, &format!("{source} 显示主窗口后"));
    }
    match window.is_visible() {
        Ok(true) => Ok(()),
        Ok(false) => Err("主窗口没有显示出来".to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// 发 settings://changed
///
/// 注：这里用全局 `emit`，不用 `emit_to`（总架构 2026-10-17 19:17 裁定）。设置是整个应用
/// 共用的状态，托盘、设置弹窗、设置页和其他窗口改的都要互相同步；这和 snaptrans 按窗口
/// `emit_to` 的规则不同，后者的事件只属于某一个遮罩或钉图窗口
fn emit_changed(app: &AppHandle, snapshot: &SettingsSnapshot) {
    if let Err(error) = app.emit(EVENT_CHANGED, snapshot) {
        log_line!("[settings] 发送 {EVENT_CHANGED} 失败：{error}");
    }
}

/// 关窗处理（总架构 2026-10-17 裁定）：
/// hideDock、hideDockOnClose 都为 false 时照旧（最后一个窗口关掉后应用退出）；
/// 任一为 true 时拦截关闭、隐藏主窗口、切到 Accessory。
///
/// 注：窗口事件在主线程回调。主窗口和遮罩的 Focused 事件写日志（排查主窗口被谁拉出来）；
/// 遮罩的 Destroyed 事件交给 snaptrans::overlay_destroyed 兜底注销遮罩期间的全局 Esc
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if matches!(event, WindowEvent::Focused(true)) {
        let label = window.label();
        if label == MAIN_LABEL || label.starts_with(crate::embedded_browser::WINDOW_PREFIX) {
            crate::doubao_media::alerts::on_app_opened(window.app_handle(), label);
        }
    }
    if crate::embedded_browser::handle_window_event(window, event) {
        return;
    }
    if let WindowEvent::Focused(focused) = event {
        if crate::winlog::enabled() {
            let label = window.label();
            if label == MAIN_LABEL || label.starts_with(crate::snaptrans::OVERLAY_PREFIX) {
                log_line!("[window] {label} Focused({focused})");
                crate::winlog::log(
                    window.app_handle(),
                    &format!("{label} Focused({focused}) 时"),
                );
            }
        }
    }
    if matches!(event, WindowEvent::Destroyed)
        && window.label().starts_with(crate::snaptrans::OVERLAY_PREFIX)
    {
        if crate::winlog::enabled() {
            log_line!("[window] {} Destroyed", window.label());
        }
        crate::snaptrans::overlay_destroyed(window.app_handle(), window.label());
    }
    if window.label() != MAIN_LABEL {
        return;
    }
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let Ok(general) = current_general(window.app_handle()) else {
        return;
    };
    if !(general.hide_dock || general.hide_dock_on_close) {
        return;
    }
    api.prevent_close();
    if let Err(error) = window.hide() {
        log_line!("[settings] 关窗时隐藏主窗口失败：{error}");
    }
    if let Err(error) = dock::set(true) {
        log_line!("[settings] 关窗时{error}");
    }
}

/// Dock 图标被点击且没有可见窗口时，把主窗口找回来
pub fn on_reopen(app: &AppHandle, has_visible_windows: bool) {
    if crate::winlog::enabled() {
        log_line!("[main-window] on_reopen：has_visible_windows={has_visible_windows}");
    }
    if has_visible_windows {
        return;
    }
    if let Err(error) = show_main(app, None, "on_reopen") {
        log_line!("[settings] Dock 重开主窗口失败：{error}");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ENTRY_CONFLICT, GeneralSettings, HotkeySlot, HotkeyStatusSet, LaunchContext,
        LoginItemStatus, SettingsFile, SettingsSnapshot, SnaptransSettings, check_entry,
        repair_entry, startup_plan,
    };
    use crate::snaptrans::HotkeyStatus;

    fn idle() -> HotkeyStatus {
        HotkeyStatus {
            accelerator: None,
            registered: false,
            error: None,
        }
    }

    /// 字段名对照 §4.2 TS interface（SettingsSnapshot / HotkeyStatusSet / HotkeySlot）
    #[test]
    fn snapshot_field_names_match_ts() -> Result<(), String> {
        let snapshot = SettingsSnapshot {
            general: GeneralSettings::default(),
            snaptrans: SnaptransSettings::default(),
            login_item: LoginItemStatus {
                enabled: false,
                status: "notRegistered".to_string(),
                error: None,
            },
            hotkeys: HotkeyStatusSet {
                capture: idle(),
                recapture: idle(),
                clipboard: idle(),
                toggle_result: idle(),
            },
            launch: LaunchContext {
                launched_at_login: false,
                evidence: "none".to_string(),
            },
            activation_policy: "regular".to_string(),
            warnings: Vec::new(),
        };
        let value = serde_json::to_value(&snapshot).map_err(|e| e.to_string())?;
        let object = value.as_object().ok_or("不是对象")?;
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "activationPolicy",
                "general",
                "hotkeys",
                "launch",
                "loginItem",
                "snaptrans",
                "warnings"
            ]
        );
        let hotkeys = object
            .get("hotkeys")
            .and_then(|v| v.as_object())
            .ok_or("hotkeys 不是对象")?;
        let mut keys: Vec<&str> = hotkeys.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["capture", "clipboard", "recapture", "toggleResult"]
        );
        let slot: HotkeySlot =
            serde_json::from_str("\"toggleResult\"").map_err(|e| e.to_string())?;
        assert_eq!(slot, HotkeySlot::ToggleResult);
        assert_eq!(
            slot.default_accelerator().as_deref(),
            Some("Shift+Command+1")
        );
        assert_eq!(HotkeySlot::Clipboard.default_accelerator(), None);
        Ok(())
    }

    fn all_cases() -> Vec<(bool, GeneralSettings, bool)> {
        let mut cases = Vec::new();
        for bits in 0u8..128 {
            let bit = |n: u8| bits & (1 << n) != 0;
            let general = GeneralSettings {
                hide_dock: bit(0),
                hide_dock_on_close: bit(1),
                hide_dock_on_login: bit(2),
                show_home_on_launch: bit(3),
                show_menu_bar_icon: bit(6),
            };
            cases.push((bit(4), general, bit(5)));
        }
        cases
    }

    /// 128 种组合全跑：要么显示主窗口，要么有可见的托盘可点；没有可见托盘时必显示且留在 Dock
    #[test]
    fn startup_plan_never_strands_app() {
        for (login, general, tray_ok) in all_cases() {
            let plan = startup_plan(login, &general, tray_ok);
            let tray_entry = tray_ok && general.show_menu_bar_icon;
            assert!(
                plan.show || tray_entry,
                "{login} {general:?} {tray_ok} {plan:?}"
            );
            if !tray_entry {
                assert!(plan.show && !plan.accessory, "{login} {general:?} {plan:?}");
            }
        }
    }

    /// 默认设置下：手动打开、开机自启都显示主窗口并留在 Dock（保持现行为）
    #[test]
    fn startup_plan_defaults_show_window() {
        let general = GeneralSettings::default();
        for login in [false, true] {
            for tray_ok in [false, true] {
                let plan = startup_plan(login, &general, tray_ok);
                assert!(plan.show && !plan.accessory, "{login} {tray_ok} {plan:?}");
            }
        }
    }

    /// 开机自启 + hideDockOnLogin + 托盘正常：不弹窗、不占 Dock；hideDock 打开时它不起作用
    #[test]
    fn startup_plan_hide_on_login() {
        let mut general = GeneralSettings {
            hide_dock_on_login: true,
            ..GeneralSettings::default()
        };
        let plan = startup_plan(true, &general, true);
        assert!(!plan.show && plan.accessory, "{plan:?}");
        general.hide_dock = true;
        let plan = startup_plan(true, &general, true);
        assert!(plan.show && plan.accessory, "{plan:?}");
    }

    /// 旧文件没有 showMenuBarIcon：读成 true，其余字段照读
    #[test]
    fn missing_show_menu_bar_icon_defaults_true() -> Result<(), String> {
        let old = serde_json::json!({
            "version": 1,
            "general": {
                "hideDock": true,
                "hideDockOnClose": true,
                "hideDockOnLogin": false,
                "showHomeOnLaunch": false
            }
        });
        let file: SettingsFile = serde_json::from_value(old).map_err(|e| e.to_string())?;
        assert!(file.general.show_menu_bar_icon);
        assert!(file.general.hide_dock && file.general.hide_dock_on_close);
        assert!(!file.general.show_home_on_launch);
        let value = serde_json::to_value(&file.general).map_err(|e| e.to_string())?;
        assert_eq!(
            value.get("showMenuBarIcon").and_then(|v| v.as_bool()),
            Some(true)
        );
        Ok(())
    }

    const DOCK: &str = "「始终隐藏 Dock」";
    const CLOSE: &str = "「关闭窗口后不占用 Dock」";
    const LOGIN: &str = "「开机自启后不占 Dock、不弹主窗口」";

    /// 三个开关各自的设置函数和文案名
    fn items() -> [(fn(&mut GeneralSettings), &'static str); 3] {
        [
            (|g: &mut GeneralSettings| g.hide_dock = true, DOCK),
            (|g: &mut GeneralSettings| g.hide_dock_on_close = true, CLOSE),
            (|g: &mut GeneralSettings| g.hide_dock_on_login = true, LOGIN),
        ]
    }

    fn conflict(detail: &str) -> Result<(), String> {
        Err(format!("{ENTRY_CONFLICT}：{detail}"))
    }

    /// 每个开关开着时关菜单栏图标：拒绝，文案点名该开关
    #[test]
    fn check_entry_rejects_hiding_icon_while_item_on() {
        for (turn_on, label) in items() {
            let mut old = GeneralSettings::default();
            turn_on(&mut old);
            let new = GeneralSettings {
                show_menu_bar_icon: false,
                ..old.clone()
            };
            assert_eq!(
                check_entry(&old, &new),
                conflict(&format!("已开启{label}，不能再隐藏菜单栏图标")),
                "{label}"
            );
        }
    }

    /// 菜单栏图标关着时开每个开关：拒绝，文案点名该开关
    #[test]
    fn check_entry_rejects_item_while_icon_hidden() {
        for (turn_on, label) in items() {
            let old = GeneralSettings {
                show_menu_bar_icon: false,
                ..GeneralSettings::default()
            };
            let mut new = old.clone();
            turn_on(&mut new);
            assert_eq!(
                check_entry(&old, &new),
                conflict(&format!("菜单栏图标已隐藏，不能再开启{label}")),
                "{label}"
            );
        }
    }

    /// 多项冲突：列出全部（按字段顺序）；同时改两边：请至少保留一个
    #[test]
    fn check_entry_multiple_conflicts() {
        let all_on = GeneralSettings {
            hide_dock: true,
            hide_dock_on_close: true,
            hide_dock_on_login: true,
            ..GeneralSettings::default()
        };
        let all_on_icon_off = GeneralSettings {
            show_menu_bar_icon: false,
            ..all_on.clone()
        };
        assert_eq!(
            check_entry(&all_on, &all_on_icon_off),
            conflict(&format!(
                "已开启{DOCK}、{CLOSE}、{LOGIN}，不能再隐藏菜单栏图标"
            ))
        );

        let icon_off = GeneralSettings {
            show_menu_bar_icon: false,
            ..GeneralSettings::default()
        };
        let close_and_login = GeneralSettings {
            hide_dock_on_close: true,
            hide_dock_on_login: true,
            ..icon_off.clone()
        };
        assert_eq!(
            check_entry(&icon_off, &close_and_login),
            conflict(&format!("菜单栏图标已隐藏，不能再开启{CLOSE}、{LOGIN}"))
        );

        // 只列这次新开的：hideDockOnLogin 原来就开着（原值已冲突）时只点名 hideDockOnClose
        let login_on_icon_off = GeneralSettings {
            hide_dock_on_login: true,
            ..icon_off.clone()
        };
        assert_eq!(
            check_entry(&login_on_icon_off, &close_and_login),
            conflict(&format!("菜单栏图标已隐藏，不能再开启{CLOSE}"))
        );

        // 一次同时关菜单栏图标、开开关
        assert_eq!(
            check_entry(&GeneralSettings::default(), &close_and_login),
            conflict("请至少保留一个")
        );
        // 原值已冲突、这次两边都没动
        assert_eq!(
            check_entry(&login_on_icon_off, &login_on_icon_off),
            conflict("请至少保留一个")
        );
    }

    /// 放行：菜单栏图标开着时任意组合；菜单栏图标关着且三个开关都关
    #[test]
    fn check_entry_allows_combinations() {
        let default = GeneralSettings::default();
        for bits in 0u8..8 {
            let new = GeneralSettings {
                hide_dock: bits & 1 != 0,
                hide_dock_on_close: bits & 2 != 0,
                hide_dock_on_login: bits & 4 != 0,
                ..default.clone()
            };
            assert_eq!(check_entry(&default, &new), Ok(()), "{new:?}");
        }
        let icon_off = GeneralSettings {
            show_menu_bar_icon: false,
            show_home_on_launch: false,
            ..default.clone()
        };
        assert_eq!(check_entry(&default, &icon_off), Ok(()));
        let all_on = GeneralSettings {
            hide_dock: true,
            hide_dock_on_close: true,
            hide_dock_on_login: true,
            ..default.clone()
        };
        assert_eq!(check_entry(&icon_off, &all_on), Ok(()));
    }

    /// 启动修复：每个开关单独开着 + 菜单栏图标关 → 强制显示并点名；多项时列全部
    #[test]
    fn repair_entry_forces_menu_bar_icon() {
        for (turn_on, label) in items() {
            let mut general = GeneralSettings {
                show_menu_bar_icon: false,
                ..GeneralSettings::default()
            };
            turn_on(&mut general);
            let expected = general.clone();
            let warning = repair_entry(&mut general);
            assert_eq!(
                warning,
                Some(format!(
                    "{ENTRY_CONFLICT}：设置文件里菜单栏图标已隐藏，同时开启了{label}，\
                     本次强制显示菜单栏图标"
                )),
                "{label}"
            );
            assert_eq!(
                general,
                GeneralSettings {
                    show_menu_bar_icon: true,
                    ..expected
                }
            );
        }
        let mut all = GeneralSettings {
            show_menu_bar_icon: false,
            hide_dock: true,
            hide_dock_on_close: true,
            hide_dock_on_login: true,
            ..GeneralSettings::default()
        };
        let warning = repair_entry(&mut all).unwrap_or_default();
        assert!(
            warning.contains(&format!("同时开启了{DOCK}、{CLOSE}、{LOGIN}，")),
            "{warning}"
        );
        assert!(all.show_menu_bar_icon);

        let mut icon_off = GeneralSettings {
            show_menu_bar_icon: false,
            ..GeneralSettings::default()
        };
        assert_eq!(repair_entry(&mut icon_off), None);
        assert!(!icon_off.show_menu_bar_icon);
        let mut default = GeneralSettings::default();
        assert_eq!(repair_entry(&mut default), None);
    }
}
