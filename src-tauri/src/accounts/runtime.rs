use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// 页面命令与后台账号任务共享的串行边界
pub(crate) static OPERATIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
pub(crate) static SETTINGS_CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
static STARTED: AtomicBool = AtomicBool::new(false);

static REFRESHING: AtomicBool = AtomicBool::new(false);

pub(crate) struct ProfileRefreshGuard;

impl Drop for ProfileRefreshGuard {
    fn drop(&mut self) {
        REFRESHING.store(false, Ordering::Release);
    }
}

/// 同一时间只允许一轮账号凭据刷新
pub(crate) fn begin_profile_refresh() -> Option<ProfileRefreshGuard> {
    REFRESHING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()
        .map(|_| ProfileRefreshGuard)
}

/// 启动账号后台维护，空账号库不触发网络请求
pub(crate) fn start(app: AppHandle) {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let directory = match app_data_root(&app) {
            Ok(path) => path,
            Err(_) => return,
        };
        if directory.join("oauth-pending.json").exists() {
            oauth::restore_listener(app.clone(), directory.clone());
        }
        if directory.join(STORE_FILE).exists() {
            let handle = app.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || routing::restore_enabled(handle))
                .await;
        }
        let mut last_probe = Instant::now();
        let mut last_refresh = Instant::now();
        let mut last_reauth_scan = Instant::now() - Duration::from_secs(30);
        loop {
            if !directory.join(STORE_FILE).exists() {
                SETTINGS_CHANGED.notified().await;
                continue;
            }
            let store = match commands::accounts_get_store(app.clone()).await {
                Ok(store) => store,
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    continue;
                }
            };
            if store.profiles.is_empty() {
                SETTINGS_CHANGED.notified().await;
                continue;
            }
            if store.settings.auto_probe_enabled
                && last_probe.elapsed().as_secs() >= store.settings.auto_probe_interval_secs.max(30)
            {
                last_probe = Instant::now();
                for profile in &store.profiles {
                    let cooling = profile
                        .cooldown_until
                        .as_deref()
                        .and_then(parse_time)
                        .is_some_and(|time| time > Utc::now());
                    let invalid = has_invalidated_tokens(profile);
                    if profile.enabled && profile.api_config.is_none() && !cooling && !invalid {
                        let _ =
                            commands::accounts_probe_usage(app.clone(), profile.id.clone()).await;
                    }
                }
                let _ = app.emit("accounts-updated", ());
            }
            if store.settings.background_token_refresh_enabled
                && last_refresh.elapsed().as_secs()
                    >= store
                        .settings
                        .background_token_refresh_interval_secs
                        .max(3600)
            {
                last_refresh = Instant::now();
                let _ = commands::accounts_refresh_all_profile_tokens(
                    app.clone(),
                    false,
                    Some(store.settings.token_refresh_threshold_secs),
                )
                .await;
                let _ = app.emit("accounts-updated", ());
            }
            if last_reauth_scan.elapsed().as_secs() >= 30 {
                last_reauth_scan = Instant::now();
                if let Ok(latest) = commands::accounts_get_store(app.clone()).await {
                    auto_login::scan_expired_profiles(&app, &latest.profiles);
                }
            }
            let mut wait = Duration::from_secs(86400);
            if directory.join("auto-login.sqlite3").exists() {
                wait = wait.min(Duration::from_secs(30).saturating_sub(last_reauth_scan.elapsed()));
            }
            if store.settings.auto_probe_enabled {
                wait = wait.min(
                    Duration::from_secs(store.settings.auto_probe_interval_secs.max(30))
                        .saturating_sub(last_probe.elapsed()),
                );
            }
            if store.settings.background_token_refresh_enabled {
                wait = wait.min(
                    Duration::from_secs(
                        store
                            .settings
                            .background_token_refresh_interval_secs
                            .max(3600),
                    )
                    .saturating_sub(last_refresh.elapsed()),
                );
            }
            tokio::select! {
                _ = tokio::time::sleep(wait.max(Duration::from_millis(100))) => {},
                _ = SETTINGS_CHANGED.notified() => {},
            }
        }
    });
}

/// 沿用原版自动探测的 Token 状态判据，暂时的探测失败允许下一轮重试
fn has_invalidated_tokens(profile: &AccountProfileView) -> bool {
    let error = profile
        .usage
        .last_token_refresh_error
        .as_deref()
        .filter(|error| !error.is_empty())
        .or(profile.usage.last_error.as_deref())
        .unwrap_or("")
        .to_lowercase();
    profile.usage.last_token_refresh_status.as_deref() == Some("relogin_required")
        || refresh_error_requires_relogin(&error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> AccountProfileView {
        AccountProfileView {
            id: "test-only".into(),
            alias: "synthetic".into(),
            note: String::new(),
            enabled: true,
            priority: 100,
            cooldown_until: None,
            quota_rule: QuotaRule::default(),
            summary: AuthSummary::default(),
            api_config: None,
            usage: UsageStats::default(),
            usage_reset_safety: usage_reset_safety(&UsageStats::default()),
            route_health: RouteHealth::default(),
            created_at: now_string(),
            updated_at: now_string(),
        }
    }

    #[test]
    fn automatic_probe_retries_transient_auth_failures() {
        let mut profile = profile();
        profile.usage.last_probe_status = Some("401".into());
        profile.usage.last_error = Some("HTTP 401 Unauthorized".into());
        assert!(!has_invalidated_tokens(&profile));
    }

    #[test]
    fn automatic_probe_skips_invalidated_token_from_either_error_field() {
        let mut profile = profile();
        profile.usage.last_error = Some("refresh_token_invalidated".into());
        profile.usage.last_token_refresh_error = Some(String::new());
        assert!(has_invalidated_tokens(&profile));
        profile.usage.last_error = None;
        profile.usage.last_token_refresh_error = Some("invalid_grant".into());
        assert!(has_invalidated_tokens(&profile));
    }
}
