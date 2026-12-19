mod accounts;
mod antigravity;
mod applog;
mod backup;
#[cfg(target_os = "macos")]
mod browser;
mod codex_service;
mod doubao_media;
mod doubao_pojia;
mod embedded_browser;
#[cfg(target_os = "macos")]
mod macos_titlebar;
mod model_pricing;
mod memo;
mod nearby;
mod settings;
mod snaptrans;
mod winlog;

use applog::log_line;
use settings::{
    GeneralSettings, HotkeySlot, HotkeyStatusSet, LoginItemStatus, SettingsSnapshot,
    SnaptransSettings,
};
use snaptrans::translator::{SnapTranslator, UnimplementedTranslator};
use snaptrans::{
    ClipboardImageWriteResult, ClipboardWriteResult, FrozenFrame, HotkeyStatus, PinPayload,
    PinRequest, RegionImage, SaveImageResult, ScreenPermission, SelectionRect, SnapDisplay,
    SnapState, SnapWindow, TranslateRequest, TranslateResult, VisionTranslator,
};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

async fn snap_blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| format!("截图翻译后台任务异常：{error}"))?
}

/// 前端写一行日志进 app.log，行首加 `[frontend]`（前端 src/utils/backendLog.ts 调用）
///
/// 注：level、scope、message 都是字符串；换行等控制字符转义成 `\n` 这样的字面量，
/// message 转义后超过 4KB 就截断并注明原长（level 限 32 字节、scope 限 128 字节）。
/// 写文件失败只写 stderr、不返回 Err，所以参数能反序列化就返回 Ok；放后台线程，不堵主线程
#[tauri::command]
async fn frontend_log(level: String, scope: String, message: String) -> Result<(), String> {
    snap_blocking(move || {
        applog::write(&applog::frontend_line(&level, &scope, &message));
        Ok(())
    })
    .await
}

/// 读屏幕录制权限
///
/// 注：只调用 CGPreflightScreenCaptureAccess，不弹窗
#[tauri::command]
async fn snaptrans_permission() -> Result<ScreenPermission, String> {
    Ok(snaptrans::permission())
}

/// 请求屏幕录制权限
///
/// 注：调 CGRequestScreenCaptureAccess 后再 preflight 一次，以读回为准
#[tauri::command]
async fn snaptrans_request_permission(app: AppHandle) -> Result<ScreenPermission, String> {
    snap_blocking(move || snaptrans::request_permission(&app)).await
}

/// 打开系统设置的录屏面板
///
/// 注：NSWorkspace openURL 返回 false 时报「无法打开系统设置」
#[tauri::command]
async fn snaptrans_open_screen_settings(app: AppHandle) -> Result<(), String> {
    snap_blocking(move || snaptrans::open_screen_settings(&app)).await
}

/// 截全部屏并建隐藏的遮罩窗口，返回显示器列表
///
/// 注：未授权报「未获得屏幕录制权限」；任一块屏截图失败报「截屏失败：…」；
/// 遮罩已打开时直接返回现有列表，不重复截图
#[tauri::command]
async fn snaptrans_start(app: AppHandle) -> Result<Vec<SnapDisplay>, String> {
    snap_blocking(move || snaptrans::start(&app)).await
}

/// 取一块屏的冻结帧
///
/// 注：找不到报「没有这块屏幕的冻结画面」
#[tauri::command]
async fn snaptrans_frozen_frame(app: AppHandle, display_id: u32) -> Result<FrozenFrame, String> {
    snap_blocking(move || snaptrans::frozen_frame(&app, display_id)).await
}

/// 取一块屏的窗口快照（遮罩里鼠标下窗口高亮用）
///
/// 注：快照在 snaptrans_start 截冻结帧时一起取；只含 layer 0、在屏幕上、非本进程的窗口，
/// 坐标为相对该屏左上角的 pt 并裁剪到屏内，按 z 序从前到后；找不到报「没有这块屏幕的窗口快照」
#[tauri::command]
async fn snaptrans_windows(app: AppHandle, display_id: u32) -> Result<Vec<SnapWindow>, String> {
    snap_blocking(move || snaptrans::windows(&app, display_id)).await
}

/// 遮罩画好后显示窗口
///
/// 注：设层级 2147483631、显示、聚焦；读回 is_visible 不是 true 就报错
#[tauri::command]
async fn snaptrans_overlay_ready(app: AppHandle, display_id: u32) -> Result<(), String> {
    snap_blocking(move || snaptrans::overlay_ready(&app, display_id)).await
}

/// 从冻结帧裁出选区 PNG
///
/// 注：超出屏幕或宽高 ≤ 0 报「选区超出屏幕范围」；像素 = pt × scaleFactor 四舍五入
#[tauri::command]
async fn snaptrans_crop(
    app: AppHandle,
    display_id: u32,
    rect: SelectionRect,
) -> Result<RegionImage, String> {
    snap_blocking(move || snaptrans::crop(&app, display_id, rect)).await
}

/// 识别并翻译选区截图
///
/// 注：在 spawn_blocking 里调 SnapTranslator；占位实现报「翻译接口未实现」；
/// 结果宽高为 0 或译图解码失败报错，超出图片范围的块丢掉
#[tauri::command]
async fn snaptrans_translate(
    app: AppHandle,
    request: TranslateRequest,
) -> Result<TranslateResult, String> {
    snap_blocking(move || snaptrans::translate(&app, &request)).await
}

/// 从主窗口启动内建截图翻译。
#[tauri::command]
async fn snaptrans_begin_capture(app: AppHandle) -> Result<(), String> {
    snap_blocking(move || snaptrans::start_interactive(&app)).await
}

/// 关掉所有遮罩窗口、清空冻结帧，并注销遮罩期间的全局 Esc
///
/// 注：读回已经没有 snaptrans-overlay-* 窗口才算成功。reason 可选（前端传 `{ reason: "esc" }`
/// 这样的路径名，不传时为 None，见 tauri 2.12.4 src/ipc/command.rs L146–155），只用于日志，
/// 去掉控制字符、最多取 64 个字符，写成「前端:<reason>」
#[tauri::command]
async fn snaptrans_close_overlays(app: AppHandle, reason: Option<String>) -> Result<(), String> {
    let reason = close_reason(reason.as_deref());
    snap_blocking(move || snaptrans::close_overlays(&app, &reason)).await
}

/// 前端关遮罩路径名 → 日志用的 reason（去控制字符、最多 64 个字符）
fn close_reason(reason: Option<&str>) -> String {
    let name: String = reason
        .unwrap_or("未注明")
        .chars()
        .filter(|ch| !ch.is_control())
        .take(64)
        .collect();
    format!("前端:{name}")
}

/// 写字符串到剪贴板
///
/// 注：成败只看读回，applied = 读回等于写入
#[tauri::command]
async fn snaptrans_write_clipboard(
    app: AppHandle,
    text: String,
) -> Result<ClipboardWriteResult, String> {
    snap_blocking(move || snaptrans::write_clipboard(&app, text)).await
}

/// 写 PNG 图片到剪贴板（前端「截图原图」「截图译图」复制后退出）
///
/// 注：png_base64 是标准 base64 的 PNG 字节，不带 `data:` 前缀；前端传 `{ pngBase64 }`。
/// 解不开报「图片数据无法解码」、不是 PNG 报「图片数据不是 PNG」，切不到主线程或主线程 5 秒
/// 没响应也返回 Err。写入后成败只看读回：setData 返回 true 且读回字节等于写入时
/// applied = true、bytesWritten = 字节数；否则返回 Ok，applied = false、bytesWritten = null
#[tauri::command]
async fn snaptrans_write_clipboard_image(
    app: AppHandle,
    png_base64: String,
) -> Result<ClipboardImageWriteResult, String> {
    snap_blocking(move || snaptrans::write_clipboard_image(&app, &png_base64)).await
}

/// 弹保存对话框并写 PNG
///
/// 注：取消返回 canceled = true；读回的长度和内容不等于写入时报「图片保存失败」
#[tauri::command]
async fn snaptrans_save_image(
    app: AppHandle,
    png_base64: String,
) -> Result<SaveImageResult, String> {
    snap_blocking(move || snaptrans::save_image(&app, &png_base64)).await
}

/// 建钉图窗口
///
/// 注：读回窗口存在且可见才算成功
#[tauri::command]
async fn snaptrans_pin(app: AppHandle, request: PinRequest) -> Result<PinPayload, String> {
    snap_blocking(move || snaptrans::pin(&app, request)).await
}

/// 钉图窗口加载后取内容
///
/// 注：找不到报「没有这个钉图」
#[tauri::command]
async fn snaptrans_pin_payload(app: AppHandle, pin_id: String) -> Result<PinPayload, String> {
    snap_blocking(move || snaptrans::pin_payload(&app, &pin_id)).await
}

/// 关掉钉图窗口、删掉内容
///
/// 注：读回窗口已经不存在才算成功
#[tauri::command]
async fn snaptrans_close_pin(app: AppHandle, pin_id: String) -> Result<(), String> {
    snap_blocking(move || snaptrans::close_pin(&app, &pin_id)).await
}

/// 读「截图翻译」快捷键状态（和 settings_load 的 hotkeys.capture 是同一份）
///
/// 注：registered 是最近一次 register() 的结果，只有返回 Ok 才算已注册；
/// 不代表系统层面没被别的应用占用
#[tauri::command]
async fn snaptrans_hotkey_status(app: AppHandle) -> Result<HotkeyStatus, String> {
    snap_blocking(move || snaptrans::hotkey_status(&app)).await
}

/// 改「截图翻译」快捷键，null 表示取消；等同 settings_set_hotkey(capture)，写入走同一个入口
///
/// 注：先注销旧的再注册新的；registered 只认 register() 返回 Ok；
/// 注册失败时恢复旧快捷键、不写设置，返回 registered = false 并带错误；
/// 格式无法识别、没有修饰键、和其他槽位冲突时返回 Err
#[tauri::command]
async fn snaptrans_set_hotkey(
    app: AppHandle,
    accelerator: Option<String>,
) -> Result<HotkeyStatus, String> {
    snap_blocking(move || snaptrans::set_hotkey(&app, accelerator)).await
}

/// 显示并聚焦主窗口，然后发 snaptrans://show-main 给 main 让它跳到 /snaptrans
///
/// 注：「切换到词典窗口」按钮用；读回主窗口可见、且事件发送成功才算成功
#[tauri::command]
async fn snaptrans_show_main(app: AppHandle) -> Result<(), String> {
    snap_blocking(move || snaptrans::show_main(&app)).await
}

/// 读全部设置：settings.json + snaptrans.json + 登录项读回 + 4 个快捷键读回 + activationPolicy 读回
///
/// 注：文件损坏时用默认值并在 warnings 里写明，不报错
#[tauri::command]
async fn settings_load(app: AppHandle) -> Result<SettingsSnapshot, String> {
    snap_blocking(move || settings::snapshot(&app)).await
}

/// 保存通用设置
///
/// 注：原子写 + 读回比对，不一致报错且内存不变；hideDock 变化时立即切 policy，
/// 结果看返回快照的 activationPolicy；成功后发 settings://changed 给 main
#[tauri::command]
async fn settings_set_general(
    app: AppHandle,
    general: GeneralSettings,
) -> Result<SettingsSnapshot, String> {
    snap_blocking(move || settings::set_general(&app, general)).await
}

/// 保存截图翻译设置（快捷键字段忽略，只能走 settings_set_hotkey）
///
/// 注：数值夹取范围后原子写 + 读回；成功后全局发 settings://changed
#[tauri::command]
async fn settings_set_snaptrans(
    app: AppHandle,
    settings: SnaptransSettings,
) -> Result<SettingsSnapshot, String> {
    snap_blocking(move || settings::set_snaptrans(&app, settings)).await
}

/// 改一个快捷键槽位，null 表示取消
///
/// 注：没有修饰键、格式无法识别、和其他槽位重复时返回 Err；register 失败时恢复旧的、不写文件，
/// 该槽位返回 registered = false 和「热键已被使用，请重新设置」；成功后原子写 snaptrans.json + 读回
#[tauri::command]
async fn settings_set_hotkey(
    app: AppHandle,
    slot: HotkeySlot,
    accelerator: Option<String>,
) -> Result<HotkeyStatusSet, String> {
    snap_blocking(move || settings::set_hotkey(&app, slot, accelerator)).await
}

/// 恢复一个快捷键槽位的默认值（clipboard 默认 null）
#[tauri::command]
async fn settings_reset_hotkey(
    app: AppHandle,
    slot: HotkeySlot,
) -> Result<HotkeyStatusSet, String> {
    snap_blocking(move || settings::reset_hotkey(&app, slot)).await
}

/// 录键时暂停（true）/ 恢复（false）全部全局快捷键
///
/// 注：暂停失败返回 Err，前端不进入录键；恢复按设置重新注册，返回读回的状态
#[tauri::command]
async fn settings_suspend_hotkeys(
    app: AppHandle,
    suspended: bool,
) -> Result<HotkeyStatusSet, String> {
    snap_blocking(move || settings::suspend_hotkeys(&app, suspended)).await
}

/// 试听提示音（系统声音 Glass），返回 NSSound.play() 的结果
#[tauri::command]
async fn settings_preview_sound(app: AppHandle) -> Result<bool, String> {
    snap_blocking(move || settings::preview_sound(&app)).await
}

/// 开机启动：SMAppService.mainApp 登记 / 注销后再读 status
///
/// 注：成败只看读回（enabled 字段）；读回和请求不一致时 error 写明原因，
/// requiresApproval 表示要用户在系统设置里允许
#[tauri::command]
async fn settings_set_launch_at_login(
    app: AppHandle,
    enabled: bool,
) -> Result<LoginItemStatus, String> {
    snap_blocking(move || settings::set_launch_at_login(&app, enabled)).await
}

/// 打开系统设置的登录项面板
#[tauri::command]
async fn settings_open_login_items(app: AppHandle) -> Result<(), String> {
    snap_blocking(move || settings::open_login_items(&app)).await
}

/// 显示主窗口；page 为 "general" | "snaptrans" 时再发 settings://open 给 main
///
/// 注：hideDock 为 false 时先切回 Regular；读回主窗口可见才算成功
#[tauri::command]
async fn settings_show_main(app: AppHandle, page: Option<String>) -> Result<(), String> {
    snap_blocking(move || settings::show_main(&app, page.as_deref(), "settings_show_main")).await
}

pub(crate) fn app_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

/// 供 `examples/auto_login_e2e.rs` 在 macOS 主线程执行真实无痕 WKWebView 全链路验收（仅调试构建）。
#[cfg(debug_assertions)]
pub fn run_auto_login_e2e_acceptance() -> Result<(), String> {
    accounts::auto_login::e2e::run_e2e_acceptance()
}

/// 隔离的原生输入测试入口，不启动账号池或后台业务。
#[cfg(all(debug_assertions, target_os = "macos"))]
pub use embedded_browser::native_input_e2e::run_native_input_e2e;

/// 构建桌面运行时并安装原生截图和设置服务。
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_filter(|label| label == "main")
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::SIZE
                        | tauri_plugin_window_state::StateFlags::POSITION
                        | tauri_plugin_window_state::StateFlags::MAXIMIZED,
                )
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(settings::notice::PendingNotices::default())
        .manage(nearby::session::Nearby::default())
        .invoke_handler({
            let handle: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
                nearby::commands::nearby_settings,
                nearby::commands::nearby_join,
                nearby::commands::nearby_cancel_join,
                nearby::commands::nearby_discover,
                nearby::commands::nearby_rediscover,
                nearby::commands::nearby_disconnect,
                nearby::commands::nearby_sync,
                nearby::commands::nearby_events,
                nearby::commands::nearby_history,
                nearby::commands::nearby_send_text,
                nearby::commands::nearby_delete,
                nearby::commands::nearby_clear,
                nearby::commands::nearby_rename,
                nearby::commands::nearby_choose_files,
                nearby::commands::nearby_send_file,
                nearby::commands::nearby_send_image,
                nearby::commands::nearby_transfers,
                nearby::commands::nearby_file_action,
                nearby::commands::nearby_choose_receive_folder,
                nearby::commands::nearby_open_receive_folder,
                nearby::commands::nearby_reset_receive_folder,
                nearby::commands::nearby_alert,
                nearby::commands::nearby_open_file,
                nearby::commands::nearby_save_file,
                nearby::commands::nearby_preview,
                nearby::commands::nearby_thumbnail,
                nearby::commands::nearby_file_path,
                nearby::commands::nearby_quick_look,
                nearby::commands::nearby_link_preview,
                nearby::commands::nearby_open_link,
                memo::commands::memo_snapshot,
                memo::commands::memo_save_category,
                memo::commands::memo_reorder_categories,
                memo::commands::memo_delete_category,
                memo::commands::memo_save_item,
                memo::commands::memo_toggle_pin,
                memo::commands::memo_move_category,
                memo::commands::memo_trash_items,
                memo::commands::memo_restore_items,
                memo::commands::memo_delete_permanently,
                memo::commands::memo_empty_trash,
                memo::commands::memo_export_json,
                memo::commands::memo_import_json,
                memo::commands::memo_export_markdown,
                memo::commands::memo_open_data_dir,
                #[cfg(target_os = "macos")]
                browser::commands::browser_read,
                #[cfg(target_os = "macos")]
                browser::commands::browser_read_bindings,
                #[cfg(target_os = "macos")]
                browser::commands::browser_select_default,
                #[cfg(target_os = "macos")]
                browser::commands::browser_launch,
                snaptrans_permission,
                snaptrans_request_permission,
                snaptrans_open_screen_settings,
                snaptrans_start,
                snaptrans_frozen_frame,
                snaptrans_windows,
                snaptrans_overlay_ready,
                snaptrans_crop,
                snaptrans_translate,
                snaptrans_begin_capture,
                snaptrans_close_overlays,
                snaptrans_write_clipboard,
                snaptrans_write_clipboard_image,
                snaptrans_save_image,
                snaptrans_pin,
                snaptrans_pin_payload,
                snaptrans_close_pin,
                snaptrans_hotkey_status,
                snaptrans_set_hotkey,
                snaptrans_show_main,
                settings_load,
                settings_set_general,
                settings_set_snaptrans,
                settings_set_hotkey,
                settings_reset_hotkey,
                settings_suspend_hotkeys,
                settings_preview_sound,
                settings_set_launch_at_login,
                settings_open_login_items,
                settings_show_main,
                settings::notice::settings_take_snaptrans_notices,
                backup::commands::backup_status,
                backup::commands::backup_update,
                backup::commands::backup_now,
                frontend_log,
                accounts::commands::accounts_import_existing_profiles,
                accounts::commands::accounts_set_codex_home,
                accounts::commands::accounts_get_store,
                accounts::commands::accounts_codex_oauth_pending,
                accounts::commands::accounts_scan_codex_home,
                accounts::commands::accounts_import_current_auth_as_profile,
                accounts::commands::accounts_add_auth_json_profile,
                accounts::commands::accounts_start_codex_oauth_login,
                accounts::commands::accounts_codex_oauth_login_start,
                accounts::commands::accounts_codex_oauth_open_auth_url,
                accounts::commands::accounts_codex_oauth_submit_callback_url,
                accounts::commands::accounts_codex_oauth_login_complete,
                accounts::commands::accounts_codex_oauth_login_cancel,
                accounts::commands::accounts_add_api_profile,
                accounts::commands::accounts_save_quota_rule,
                accounts::commands::accounts_update_profile_details,
                accounts::commands::accounts_delete_profile,
                accounts::commands::accounts_save_proxy_settings,
                accounts::commands::accounts_test_proxy_settings,
                accounts::commands::accounts_open_codex_home,
                accounts::commands::accounts_open_logs_directory,
                accounts::commands::accounts_save_auto_settings,
                accounts::commands::accounts_routing_status,
                accounts::commands::accounts_routing_save_settings,
                accounts::commands::accounts_routing_save_log_settings,
                accounts::commands::accounts_routing_start,
                accounts::commands::accounts_routing_stop,
                accounts::commands::accounts_routing_regenerate_access_key,
                accounts::commands::accounts_routing_read_logs,
                accounts::commands::accounts_routing_test_request,
                accounts::commands::accounts_routing_apply_codex_config,
                accounts::commands::accounts_routing_restore_codex_config,
                accounts::commands::accounts_refresh_profile_tokens_from_codex_home,
                accounts::commands::accounts_refresh_all_profile_tokens,
                accounts::commands::accounts_is_codex_process_running,
                accounts::commands::accounts_switch_profile,
                accounts::commands::accounts_probe_usage,
                accounts::commands::accounts_consume_usage_reset,
                accounts::commands::accounts_export_all_accounts_bundle,
                accounts::commands::accounts_preview_bundle,
                accounts::commands::accounts_import_accounts_bundle,
                accounts::commands::accounts_restore_backup,
                accounts::commands::accounts_load_codex_config_files,
                accounts::commands::accounts_save_codex_config_file,
                accounts::commands::accounts_format_codex_config_file,
                accounts::commands::accounts_auto_login_state,
                accounts::commands::accounts_auto_login_batch,
                accounts::commands::accounts_auto_login_save_batch,
                accounts::commands::accounts_auto_login_saved_list,
                accounts::commands::accounts_auto_login_start_saved,
                accounts::commands::accounts_auto_login_reauth,
                accounts::commands::accounts_auto_login_change_twofa,
                accounts::commands::accounts_auto_login_provide_code,
                accounts::commands::accounts_auto_login_cancel,
                accounts::commands::accounts_auto_login_remove,
                accounts::commands::accounts_auto_login_set_enabled,
                accounts::commands::accounts_auto_login_save_settings,
                accounts::commands::accounts_auto_login_read_screenshot,
                accounts::commands::accounts_auto_login_open_screenshot,
                accounts::commands::accounts_auto_login_open_screenshots_dir,
                antigravity::commands::antigravity_accounts_snapshot,
                antigravity::commands::antigravity_get_settings,
                antigravity::commands::antigravity_save_settings,
                antigravity::commands::antigravity_clear_events,
                antigravity::commands::antigravity_open_data_dir,
                antigravity::commands::antigravity_oauth_start,
                antigravity::commands::antigravity_oauth_submit_callback,
                antigravity::commands::antigravity_oauth_complete,
                antigravity::commands::antigravity_oauth_cancel,
                antigravity::commands::antigravity_open_url,
                antigravity::commands::antigravity_import_from_cockpit_tools,
                antigravity::commands::antigravity_import_local_client,
                antigravity::commands::antigravity_import_tokens_or_json,
                antigravity::commands::antigravity_refresh_account_quota,
                antigravity::commands::antigravity_refresh_all_quotas,
                antigravity::commands::antigravity_switch_account,
                antigravity::commands::antigravity_launch_app,
                antigravity::commands::antigravity_update_account_meta,
                antigravity::commands::antigravity_delete_accounts,
                antigravity::commands::antigravity_export_accounts,
                antigravity::commands::antigravity_query_token_usage,
                antigravity::commands::antigravity_sync_token_usage,
                antigravity::commands::antigravity_get_conversation_token_detail,
                antigravity::commands::antigravity_get_token_usage_settings,
                antigravity::commands::antigravity_set_token_usage_data_dir,
                antigravity::commands::antigravity_set_rehydrate_enabled,
                codex_service::commands::codex_service_get_state,
                codex_service::commands::codex_service_refresh_models,
                codex_service::commands::codex_service_toggle_enabled,
                codex_service::commands::codex_service_restart,
                codex_service::commands::codex_service_update_port,
                codex_service::commands::codex_service_kill_port,
                codex_service::commands::codex_service_change_random_port,
                codex_service::commands::codex_service_update_network,
                codex_service::commands::codex_service_update_timeouts,
                codex_service::commands::codex_service_set_desktop_capsule,
                codex_service::commands::codex_service_set_restart_on_takeover,
                codex_service::commands::codex_service_launch_codex_desktop,
                codex_service::commands::codex_service_apply_codex_takeover,
                codex_service::commands::codex_service_restore_codex_takeover,
                codex_service::commands::codex_service_preview_claude_code,
                codex_service::commands::codex_service_apply_claude_code,
                codex_service::commands::codex_service_restore_claude_code,
                codex_service::commands::codex_service_save_members,
                codex_service::commands::codex_service_append_members,
                codex_service::commands::codex_service_remove_member,
                codex_service::commands::codex_service_toggle_member_paused,
                codex_service::commands::codex_service_recover_accounts,
                codex_service::commands::codex_service_update_member_policy,
                codex_service::commands::codex_service_get_account_api_detail,
                codex_service::commands::codex_service_update_routing,
                codex_service::commands::codex_service_save_named_pool,
                codex_service::commands::codex_service_delete_named_pool,
                codex_service::commands::codex_service_create_api_key,
                codex_service::commands::codex_service_update_api_key,
                codex_service::commands::codex_service_rotate_api_key,
                codex_service::commands::codex_service_reset_api_key_usage,
                codex_service::commands::codex_service_delete_api_key,
                codex_service::commands::codex_service_update_model_rules,
                codex_service::commands::codex_service_update_model_pricings,
                codex_service::commands::codex_service_reprice_logs,
                codex_service::commands::codex_service_query_stats,
                codex_service::commands::codex_service_query_logs,
                codex_service::commands::codex_service_get_log_detail,
                codex_service::commands::codex_service_clear_stats,
                codex_service::commands::codex_service_clear_payloads,
                codex_service::commands::codex_service_test,
                codex_service::commands::codex_service_update_default_speed,
                codex_service::commands::codex_service_launch_cli,
                model_pricing::commands::model_pricing_list,
                model_pricing::commands::model_pricing_save,
                model_pricing::commands::model_pricing_delete,
                model_pricing::commands::model_pricing_sync_catalog,
                model_pricing::commands::model_pricing_set_refresh_interval,
                doubao_media::commands::doubao_media_get_state,
                doubao_media::commands::doubao_media_start_all,
                doubao_media::commands::doubao_media_stop_all,
                doubao_media::commands::doubao_media_start_worker,
                doubao_media::commands::doubao_media_stop_worker,
                doubao_media::commands::doubao_media_restart_worker,
                doubao_media::commands::doubao_media_login_worker,
                doubao_media::commands::doubao_media_show_worker,
                doubao_media::commands::doubao_media_hide_worker,
                doubao_media::commands::doubao_media_accounts_add,
                doubao_media::commands::doubao_media_accounts_update,
                doubao_media::commands::doubao_media_accounts_delete,
                doubao_media::commands::doubao_media_accounts_strategy,
                doubao_media::commands::doubao_media_accounts_reset,
                doubao_media::commands::doubao_media_accounts_refresh,
                doubao_media::commands::doubao_media_accounts_set_refresh,
                doubao_media::commands::doubao_media_start_gateway,
                doubao_media::commands::doubao_media_stop_gateway,
                doubao_media::commands::doubao_media_restart_gateway,
                doubao_media::commands::doubao_media_kill_port,
                doubao_media::commands::doubao_media_change_random_port,
                doubao_media::commands::doubao_media_update_config,
                doubao_media::commands::doubao_media_update_credentials,
                doubao_media::commands::doubao_media_import_legacy,
                doubao_media::commands::doubao_media_set_autostart,
                doubao_media::commands::doubao_media_check_isolation,
                doubao_media::commands::doubao_media_run_health_check,
                doubao_media::commands::doubao_media_ark_keys_add,
                doubao_media::commands::doubao_media_ark_keys_update,
                doubao_media::commands::doubao_media_ark_keys_delete,
                doubao_media::commands::doubao_media_ark_keys_strategy,
                doubao_media::commands::doubao_media_ark_keys_reset,
                doubao_media::commands::doubao_media_ark_keys_test,
                doubao_media::commands::doubao_media_ark_keys_query_quota,
                doubao_media::commands::doubao_media_ark_keys_set_refresh,
                doubao_media::commands::doubao_media_list_conversations,
                doubao_media::commands::doubao_media_read_conversation,
                doubao_media::commands::doubao_media_list_voices,
                doubao_media::commands::doubao_media_list_sfx_presets,
                doubao_media::commands::doubao_media_generate_image,
                doubao_media::commands::doubao_media_generate_video,
                doubao_media::commands::doubao_media_continue_conversation,
                doubao_media::commands::doubao_media_generate_audio,
                doubao_media::commands::doubao_media_generate_voice,
                doubao_media::commands::doubao_media_read_preview_file,
                doubao_media::commands::doubao_media_read_logs,
                doubao_media::commands::doubao_media_clear_logs,
                doubao_media::commands::doubao_media_install_mcp,
                doubao_media::commands::doubao_media_uninstall_mcp,
                doubao_media::commands::doubao_media_open_target,
                doubao_media::commands::doubao_media_get_alert,
                doubao_media::commands::doubao_media_dismiss_alert,
                doubao_media::commands::doubao_media_preview_alert_sound,
                doubao_media::commands::doubao_media_stop_alert_sound,
                doubao_pojia::doubao_pojia_get_prompt,
                doubao_pojia::doubao_pojia_save_prompt,
                doubao_pojia::doubao_pojia_reset_prompt,
                doubao_pojia::doubao_pojia_import_prompt,
                doubao_pojia::doubao_pojia_status,
                doubao_pojia::doubao_pojia_read,
                doubao_pojia::doubao_pojia_install,
                doubao_pojia::doubao_pojia_restore,
                embedded_browser::commands::embedded_browser_list,
                embedded_browser::commands::embedded_browser_open,
                embedded_browser::commands::embedded_browser_show,
                embedded_browser::commands::embedded_browser_hide,
                embedded_browser::commands::embedded_browser_close,
            ];
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
                let cmd = invoke.message.command();
                if (cmd.starts_with("accounts_")
                    || cmd.starts_with("antigravity_")
                    || cmd.starts_with("backup_")
                    || cmd.starts_with("codex_service_")
                    || cmd.starts_with("doubao_media_")
                    || cmd.starts_with("doubao_pojia_")
                    || cmd.starts_with("embedded_browser_")
                    || cmd.starts_with("model_pricing_")
                    || cmd.starts_with("memo_")
                    || cmd.starts_with("nearby_")
                    || cmd == "snaptrans_begin_capture")
                    && invoke.message.webview_ref().label() != "main"
                {
                    invoke.resolver.reject("此命令仅允许在主窗口调用");
                    return true;
                }
                handle(invoke)
            }
        })
        .on_window_event(settings::on_window_event)
        .setup(|app| {
            if let Err(error) = applog::init(app.handle()) {
                log_line!("[app] 日志初始化失败：{error}");
            }
            #[cfg(target_os = "macos")]
            if let Some(window) = app.get_webview_window("main") {
                if let Ok(ns_window) = window.ns_window() {
                    macos_titlebar::pass_titlebar_clicks(ns_window);
                }
            }
            let translator: Arc<dyn SnapTranslator> = match VisionTranslator::new() {
                Ok(translator) => Arc::new(translator),
                Err(error) => {
                    log_line!("[snaptrans] 初始化翻译服务失败：{error}");
                    Arc::new(UnimplementedTranslator)
                }
            };
            app.manage(SnapState::new(translator));
            #[cfg(desktop)]
            if let Err(error) = app.handle().plugin(snaptrans::hotkey_plugin()) {
                log_line!("[snaptrans] 快捷键初始化失败：{error}");
            }
            settings::init(app);
            model_pricing::init(app.handle().clone());
            accounts::runtime::start(app.handle().clone());
            antigravity::init(app.handle());
            antigravity::runtime::start(app.handle().clone());
            codex_service::init(app.handle().clone());
            doubao_media::init(app.handle().clone());
            backup::init(app.handle().clone());
            Ok(())
        })
        .build(app_context());
    match app {
        Ok(app) => app.run(|handle, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                accounts::auto_login::shutdown();
                codex_service::shutdown(handle);
                doubao_media::shutdown(handle);
                embedded_browser::shutdown(handle);
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } = event
            {
                doubao_media::alerts::on_app_opened(handle, "dock_reopen");
                settings::on_reopen(handle, has_visible_windows);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (handle, event);
        }),
        Err(error) => {
            eprintln!("应用启动失败：{error}");
            std::process::exit(1);
        }
    }
}
