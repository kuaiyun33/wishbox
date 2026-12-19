//! Wishbox Codex 账号自动登录模块（完全自包含，不依赖 Cockpit Tools）。
//!
//! 负责密钥账号串批量登录、无痕 Webview 自动化、多会话并发 OAuth 回调、
//! 邮箱验证码人工补录、本机加密存储以及后台自动重授权。

pub(crate) mod broker;
pub(crate) mod browser;
pub(crate) mod core;
pub(crate) mod diagnostics;
#[cfg(debug_assertions)]
pub(crate) mod e2e;
pub(crate) mod manager;
pub(crate) mod secrets;
pub(crate) mod twofa_rotation;

#[cfg(test)]
mod tests;

use broker::{ExchangedTokens, OAuthEndpoints};
use browser::{TauriLoginBrowser, close_all_login_windows};
use manager::{
    AutoLoginAccountSummary, AutoLoginBatchResult, AutoLoginHost, AutoLoginManager, AutoLoginState,
    PendingEmailRequest, build_auth_json_from_tokens,
};
use secrets::{AutoLoginSettingsPatch, LoginSecretsStore, SavedLoginRow};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

pub(crate) const SECRETS_DB_FILE: &str = "auto-login.sqlite3";

static MANAGER: OnceLock<Mutex<Option<Arc<AutoLoginManager>>>> = OnceLock::new();

fn manager_slot() -> &'static Mutex<Option<Arc<AutoLoginManager>>> {
    MANAGER.get_or_init(|| Mutex::new(None))
}

struct WishboxAutoLoginHost {
    app: AppHandle,
}

impl AutoLoginHost for WishboxAutoLoginHost {
    fn proxy_settings(&self) -> crate::accounts::ProxySettings {
        crate::accounts::load_store(&self.app)
            .map(|store| store.settings.probe_proxy)
            .unwrap_or_default()
    }

    fn gateway_port(&self) -> Option<u16> {
        crate::codex_service::gateway::running_port()
    }

    fn oauth_endpoints(&self, stable_id: String) -> OAuthEndpoints {
        let mut endpoints = OAuthEndpoints {
            stable_id,
            ..OAuthEndpoints::default()
        };
        // 仅在调试构建下允许测试环境变量重定向到本机模拟 OAuth 服务
        #[cfg(debug_assertions)]
        {
            if let Ok(auth) = std::env::var("WISHBOX_AUTO_LOGIN_AUTH_ENDPOINT") {
                if !auth.trim().is_empty() {
                    endpoints.auth_endpoint = auth.trim().to_string();
                }
            }
            if let Ok(token) = std::env::var("WISHBOX_AUTO_LOGIN_TOKEN_ENDPOINT") {
                if !token.trim().is_empty() {
                    endpoints.token_endpoint = token.trim().to_string();
                }
            }
            if let Ok(hosted) = std::env::var("WISHBOX_AUTO_LOGIN_HOSTED_AUTH") {
                endpoints.hosted_auth = if hosted.trim().is_empty() {
                    None
                } else {
                    Some(hosted.trim().to_string())
                };
            }
        }
        endpoints
    }

    fn save_exchanged_account(
        &self,
        tokens: ExchangedTokens,
        join_api_pool: bool,
        reason: String,
    ) -> Pin<Box<dyn Future<Output = Result<AutoLoginAccountSummary, String>> + Send>> {
        let app = self.app.clone();
        Box::pin(async move { save_tokens_to_wishbox(&app, tokens, join_api_pool, &reason).await })
    }

    fn publish_state(&self, state: AutoLoginState) {
        let _ = self.app.emit("codex-auto-login://state", state);
    }

    fn notify_pending(&self, request: PendingEmailRequest) {
        let _ = self.app.emit("codex-auto-login://pending", &request);
        let _ = self
            .app
            .notification()
            .builder()
            .title("Codex 自动登录需要邮箱验证码")
            .body(format!("{}：{}", request.email, request.reason))
            .show();
        if let Some(window) = self.app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
        }
    }

    fn notify_reauth_failure(&self, email: &str, error_code: &str, error: &str) {
        let is_banned = error_code == "banned";
        let title = if is_banned {
            "Codex 账号已被封禁或停用"
        } else {
            "Codex 自动重授权失败"
        };
        let message = format!("{title}：{email}（{error}）");
        let _ = crate::accounts::mutate_store(&self.app, |store| {
            crate::accounts::push_event(store, if is_banned { "error" } else { "warn" }, &message);
            Ok(())
        });
        let _ = self.app.emit("accounts-updated", ());
        let _ = self
            .app
            .notification()
            .builder()
            .title(title)
            .body(format!("{email}：{error}"))
            .show();
    }

    fn close_all_windows(&self) {
        close_all_login_windows(&self.app);
    }
}

async fn save_tokens_to_wishbox(
    app: &AppHandle,
    tokens: ExchangedTokens,
    join_api_pool: bool,
    reason: &str,
) -> Result<AutoLoginAccountSummary, String> {
    let auth_json = build_auth_json_from_tokens(&tokens)?;
    let fallback_email = tokens.email.clone();
    let event_message = if reason == "reauth" {
        format!("已通过自动重授权更新 Codex 账号：{fallback_email}")
    } else {
        format!("已通过自动登录添加 Codex 账号：{fallback_email}")
    };

    let (profile_id, email, plan, is_new_account) = {
        let _guard = crate::accounts::runtime::OPERATIONS.lock().await;
        let app_for_write = app.clone();
        let auth_for_write = auth_json.clone();
        let event_for_write = event_message.clone();
        tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
            let summary = crate::accounts::summarize_auth(&auth_for_write)?;
            let key = crate::accounts::load_master_key(&app_for_write)?;
            let mut store = crate::accounts::load_store(&app_for_write)?;
            // 同一邮箱加入不同工作区也只提醒一次，关闭密钥保存时仍可依据 OAuth 账号去重。
            let email = summary.email.as_deref().unwrap_or(&fallback_email);
            let known_email = store.profiles.iter().any(|profile| {
                profile.api_config.is_none()
                    && profile.summary.email.as_deref().is_some_and(|saved| {
                        saved.trim().eq_ignore_ascii_case(email.trim())
                    })
            });
            let updated = crate::accounts::profiles::upsert_auth_profile_in_store(
                &mut store,
                auth_for_write,
                None,
                &key,
            )?;
            let saved = store
                .profiles
                .iter()
                .rev()
                .find(|p| {
                    p.api_config.is_none()
                        && crate::accounts::tokens::auth_summaries_match(&p.summary, &summary)
                })
                .ok_or_else(|| "自动登录写入账号后未找到对应记录".to_string())?;
            let id = saved.id.clone();
            let resolved_email = saved
                .summary
                .email
                .clone()
                .unwrap_or_else(|| fallback_email.clone());
            let resolved_plan = saved.summary.plan.clone().unwrap_or_default();
            crate::accounts::push_event(&mut store, "info", &event_for_write);
            crate::accounts::save_store(&app_for_write, &store)?;
            Ok((id, resolved_email, resolved_plan, !updated && !known_email))
        })
        .await
        .map_err(crate::accounts::display_err)??
    };

    let _ = app.emit("accounts-updated", ());
    let _ = app.emit("codex-service://updated", ());

    // 尝试立即探测一次额度以刷新 5h / 周剩余比例；探测失败不阻断账号保存成功
    let mut hourly_remaining = None;
    let mut weekly_remaining = None;
    let mut final_plan = plan;
    {
        let _guard = crate::accounts::runtime::OPERATIONS.lock().await;
        let _ = crate::accounts::usage::probe_usage(app.clone(), profile_id.clone()).await;
    }
    if let Ok(store) = crate::accounts::load_store(app) {
        if let Some(profile) = store.profiles.iter().find(|p| p.id == profile_id) {
            if let Some(p) = &profile.summary.plan {
                if !p.trim().is_empty() {
                    final_plan = p.clone();
                }
            }
            for limit in &profile.usage.detected_limits {
                let remaining = limit
                    .remaining_percent
                    .or_else(|| limit.used_percent.map(|used| 100u32.saturating_sub(used)));
                let label = limit
                    .label
                    .as_deref()
                    .unwrap_or(&limit.window)
                    .to_ascii_lowercase();
                if label.contains("5") || label.contains("hour") || label.contains("小时") {
                    if hourly_remaining.is_none() {
                        hourly_remaining = remaining;
                    }
                } else if label.contains("week") || label.contains("周") || label.contains("7") {
                    if weekly_remaining.is_none() {
                        weekly_remaining = remaining;
                    }
                }
            }
        }
    }

    let mut joined_api_pool = false;
    if join_api_pool {
        if let Ok(res) = crate::codex_service::commands::codex_service_append_members(
            app.clone(),
            vec![profile_id.clone()],
        )
        .await
        {
            joined_api_pool = res.added_account_ids.contains(&profile_id)
                || res.state.collection.account_ids.contains(&profile_id);
        }
    }

    let _ = app.emit("accounts-updated", ());
    let _ = app.emit("codex-service://updated", ());

    Ok(AutoLoginAccountSummary {
        profile_id,
        is_new_account,
        email,
        plan: final_plan,
        hourly_remaining,
        weekly_remaining,
        joined_api_pool,
    })
}

/// 懒加载并获取全局自动登录管理器实例
pub(crate) fn ensure_manager(app: &AppHandle) -> Result<Arc<AutoLoginManager>, String> {
    let mut slot = manager_slot()
        .lock()
        .map_err(|_| "自动登录管理器锁已损坏".to_string())?;
    if let Some(existing) = slot.as_ref() {
        return Ok(Arc::clone(existing));
    }
    let data_dir = crate::accounts::app_data_dir(app)?;
    let master_key = crate::accounts::load_master_key(app)?;
    let db_path = data_dir.join(SECRETS_DB_FILE);
    let store = LoginSecretsStore::open(&db_path, master_key)?;
    let host: Arc<dyn AutoLoginHost> = Arc::new(WishboxAutoLoginHost { app: app.clone() });
    let browser: Arc<dyn browser::LoginBrowserDriver> = Arc::new(TauriLoginBrowser::new(app.clone()));
    let manager = AutoLoginManager::new(Arc::new(Mutex::new(store)), host, browser);
    *slot = Some(Arc::clone(&manager));
    Ok(manager)
}

/// 供共享 Codex 服务网关透传 `/auth/callback`
pub(crate) fn handle_gateway_oauth_callback(raw_target: &str) -> Option<(u16, String)> {
    let manager = manager_slot().lock().ok()?.as_ref()?.clone();
    manager.handle_gateway_callback(raw_target)
}

/// 供后台维护协程定期扫描并触发已存密钥串的自动重授权
pub(crate) fn scan_expired_profiles(app: &AppHandle, profiles: &[crate::accounts::AccountProfileView]) {
    let data_root = match crate::accounts::app_data_root(app) {
        Ok(dir) => dir,
        Err(_) => return,
    };
    // 未保存过自动登录数据时不初始化管理器或新建数据库
    if !data_root.join(SECRETS_DB_FILE).exists()
        && manager_slot().lock().ok().and_then(|g| g.clone()).is_none()
    {
        return;
    }
    if let Ok(manager) = ensure_manager(app) {
        let _ = manager.scan_profiles(profiles);
    }
}

/// 应用退出时清理自动登录窗口与回调端口
pub(crate) fn shutdown() {
    if let Ok(slot) = manager_slot().lock() {
        if let Some(manager) = slot.as_ref() {
            manager.shutdown();
        }
    }
}

// ========================== Tauri 命令适配 ==========================

fn has_existing_db_or_manager(app: &AppHandle) -> bool {
    if manager_slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|_| ()))
        .is_some()
    {
        return true;
    }
    crate::accounts::app_data_root(app)
        .map(|dir| dir.join(SECRETS_DB_FILE).exists())
        .unwrap_or(false)
}

pub(crate) fn cmd_state(app: &AppHandle) -> Result<AutoLoginState, String> {
    if !has_existing_db_or_manager(app) {
        return Ok(AutoLoginState {
            running: false,
            settings: secrets::AutoLoginSettings::default(),
            jobs: Vec::new(),
            pending: Vec::new(),
        });
    }
    Ok(ensure_manager(app)?.state())
}

pub(crate) fn cmd_batch(
    app: &AppHandle,
    text: String,
    save: Option<bool>,
    join_api_pool: Option<bool>,
) -> Result<AutoLoginBatchResult, String> {
    ensure_manager(app)?.start_batch(&text, save.unwrap_or(true), join_api_pool)
}

pub(crate) fn cmd_saved_list(app: &AppHandle) -> Result<Vec<SavedLoginRow>, String> {
    if !has_existing_db_or_manager(app) {
        return Ok(Vec::new());
    }
    ensure_manager(app)?.saved_list()
}

pub(crate) fn cmd_start_saved(
    app: &AppHandle,
    email: String,
    join_api_pool: Option<bool>,
) -> Result<AutoLoginState, String> {
    ensure_manager(app)?.start_saved(&email, join_api_pool)
}

/// 「一键更换 2FA」等待中的手动邮箱验证码回传通道（email -> oneshot）。
pub(crate) fn cmd_reauth(app: &AppHandle, email: String) -> Result<AutoLoginState, String> {
    ensure_manager(app)?.reauth(&email)
}

/// 一键更换指定已存账号的 ChatGPT 2FA，并把新密钥加密回存。
///
/// 复用自动登录的无痕 WebView 与 TOTP 能力：先在 ChatGPT 网页完成登录，
/// 再进入安全设置关闭旧验证器、启用新验证器，最后把页面生成的新密钥写回本机密钥库。
pub(crate) async fn cmd_change_twofa(app: AppHandle, email: String) -> Result<String, String> {
    let data_dir = crate::accounts::app_data_dir(&app)?;
    let master_key = crate::accounts::load_master_key(&app)?;
    let db_path = data_dir.join(SECRETS_DB_FILE);
    let store = LoginSecretsStore::open(&db_path, master_key)?;
    let credential = store.get(&email)?;
    let parsed = core::parse_credential(&credential)?;
    let proxy = crate::accounts::load_store(&app)?.settings.probe_proxy;
    let http_client = crate::accounts::build_probe_client(&proxy)?;

    let progress_app = app.clone();
    let progress_email = parsed.email.clone();
    let on_progress: Arc<dyn Fn(&str, &str) + Send + Sync> =
        Arc::new(move |phase, message| {
            let _ = progress_app.emit(
                "twofa://progress",
                serde_json::json!({
                    "email": progress_email,
                    "phase": phase,
                    "message": message,
                }),
            );
        });
    // 遇到邮箱验证码立即取消：2FA 更换只支持 2FA 登录的账号。
    let request_email_code: Arc<
        dyn Fn(
                browser::EmailCodePrompt,
            ) -> Pin<Box<dyn Future<Output = Result<browser::EmailCodeAnswer, String>> + Send>>
            + Send
            + Sync,
    > = Arc::new(|_prompt| {
        Box::pin(async { Err("更换 2FA 暂不支持邮箱验证码，已取消".to_string()) })
    });
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let request = twofa_rotation::TwofaRotateRequest {
        email: parsed.email.clone(),
        password: parsed.password.clone(),
        current_totp: parsed.totp_secret.clone(),
        pickup_url: parsed.pickup_url.clone(),
        proxy,
        http_client,
        window_slot: 0,
        callbacks: browser::BrowserRunCallbacks {
            on_progress,
            request_email_code,
            on_pickup_url_update: Arc::new(|_| {}),
        },
        cancel_rx,
    };
    let outcome = twofa_rotation::run_window(app.clone(), request)
        .await
        .map_err(|error| error.message)?;
    let next = core::compose_credential(
        &parsed.email,
        &parsed.password,
        &outcome.new_totp,
        &parsed.pickup_url,
    );
    store.upsert(&next, chrono::Utc::now().timestamp_millis())?;
    let stored = store.get(&parsed.email)?;
    let verified = core::parse_credential(&stored)?;
    if verified.totp_secret != outcome.new_totp {
        return Err("新密钥回存后校验不一致".to_string());
    }
    let _ = app.emit(
        "twofa://done",
        serde_json::json!({
            "email": parsed.email,
            "backupCodeCount": outcome.backup_code_count,
            "backupDownloaded": outcome.backup_downloaded,
        }),
    );
    Ok(parsed.email)
}

pub(crate) fn cmd_provide_code(
    app: &AppHandle,
    email: String,
    url: Option<String>,
    code: Option<String>,
) -> Result<AutoLoginState, String> {
ensure_manager(app)?.provide_email_code(&email, url.as_deref(), code.as_deref())
}

pub(crate) fn cmd_cancel(app: &AppHandle) -> Result<AutoLoginState, String> {
    Ok(ensure_manager(app)?.cancel_all())
}

pub(crate) fn cmd_remove(app: &AppHandle, email: String) -> Result<Vec<SavedLoginRow>, String> {
    ensure_manager(app)?.remove_saved(&email)
}

pub(crate) fn cmd_set_enabled(
    app: &AppHandle,
    email: String,
    enabled: bool,
) -> Result<Vec<SavedLoginRow>, String> {
    ensure_manager(app)?.set_saved_enabled(&email, enabled)
}

pub(crate) fn cmd_save_settings(
    app: &AppHandle,
    settings: AutoLoginSettingsPatch,
) -> Result<AutoLoginState, String> {
    ensure_manager(app)?.save_settings(settings)
}

pub(crate) fn cmd_read_screenshot(app: &AppHandle, path: String) -> Result<String, String> {
    diagnostics::read_screenshot_data_url(app, &path)
}

pub(crate) fn cmd_open_screenshot(
    app: &AppHandle,
    path: String,
    reveal: Option<bool>,
) -> Result<(), String> {
    diagnostics::open_screenshot(app, &path, reveal.unwrap_or(false))
}

pub(crate) fn cmd_open_screenshots_dir(app: &AppHandle) -> Result<(), String> {
    diagnostics::open_screenshots_dir(app)
}
