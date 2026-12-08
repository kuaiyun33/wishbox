use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// 页面命令与后台账号任务共享的串行边界
pub(crate) static OPERATIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
pub(crate) static SETTINGS_CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
static STARTED: AtomicBool = AtomicBool::new(false);

static REFRESHING: AtomicBool = AtomicBool::new(false);
static PROBE_BACKOFF: OnceLock<Mutex<ProbeBackoffTracker>> = OnceLock::new();

const PROBE_BACKOFF_BASE_SECS: u64 = 120; // 2m
const PROBE_BACKOFF_MAX_SECS: u64 = 900; // 15m

#[derive(Debug, Default)]
struct ProbeBackoffEntry {
    consecutive_failures: u32,
    next_allowed_at: Option<Instant>,
}

/// 按账号维护的后台自动探测指数退避状态（2m -> 4m -> 8m -> 上限 15m，成功后清零）
#[derive(Debug, Default)]
struct ProbeBackoffTracker {
    entries: HashMap<String, ProbeBackoffEntry>,
}

fn probe_backoff_duration(consecutive_failures: u32) -> Duration {
    if consecutive_failures == 0 {
        return Duration::ZERO;
    }
    let shift = consecutive_failures.saturating_sub(1).min(4);
    let secs = PROBE_BACKOFF_BASE_SECS
        .saturating_mul(1u64 << shift)
        .min(PROBE_BACKOFF_MAX_SECS);
    Duration::from_secs(secs)
}

impl ProbeBackoffTracker {
    fn should_skip(&self, profile_id: &str, now: Instant) -> bool {
        self.entries
            .get(profile_id)
            .and_then(|entry| entry.next_allowed_at)
            .is_some_and(|next| now < next)
    }

    fn record_success(&mut self, profile_id: &str) {
        self.entries.remove(profile_id);
    }

    fn record_failure(&mut self, profile_id: &str, now: Instant) -> Duration {
        let entry = self.entries.entry(profile_id.to_string()).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        let wait = probe_backoff_duration(entry.consecutive_failures);
        entry.next_allowed_at = Some(now + wait);
        wait
    }

    fn retain_ids(&mut self, valid_ids: &HashSet<&str>) {
        self.entries.retain(|id, _| valid_ids.contains(id.as_str()));
    }
}

fn probe_backoff_tracker() -> &'static Mutex<ProbeBackoffTracker> {
    PROBE_BACKOFF.get_or_init(|| Mutex::new(ProbeBackoffTracker::default()))
}

/// 手动探测成功后清零该账号的后台探测退避状态
pub(crate) fn clear_probe_backoff(profile_id: &str) {
    let mut guard = probe_backoff_tracker()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.record_success(profile_id);
}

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
        let mut last_probe_persisted = Instant::now();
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
            let mut did_mutate_store = false;
            if store.settings.auto_probe_enabled
                && last_probe.elapsed().as_secs() >= store.settings.auto_probe_interval_secs.max(30)
            {
                last_probe = Instant::now();
                let now_utc = Utc::now();
                let now_inst = Instant::now();
                let target_ids: Vec<String> = {
                    let valid_ids: HashSet<&str> = store
                        .profiles
                        .iter()
                        .map(|profile| profile.id.as_str())
                        .collect();
                    let mut backoff = probe_backoff_tracker()
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    backoff.retain_ids(&valid_ids);
                    store
                        .profiles
                        .iter()
                        .filter(|profile| {
                            let cooling = profile
                                .cooldown_until
                                .as_deref()
                                .and_then(parse_time)
                                .is_some_and(|time| time > now_utc);
                            let invalid = has_invalidated_tokens(profile);
                            profile.enabled
                                && profile.api_config.is_none()
                                && !cooling
                                && !invalid
                                && !backoff.should_skip(&profile.id, now_inst)
                        })
                        .map(|profile| profile.id.clone())
                        .collect()
                };
                if !target_ids.is_empty() {
                    let heartbeat_due = last_probe_persisted.elapsed().as_secs()
                        >= usage::AUTO_PROBE_HEARTBEAT_SECS;
                    if let Ok(batch) =
                        usage::probe_usage_batch_auto(app.clone(), target_ids, heartbeat_due).await
                    {
                        let finished_at = Instant::now();
                        {
                            let mut backoff = probe_backoff_tracker()
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            for (profile_id, succeeded) in &batch.outcomes {
                                if *succeeded {
                                    backoff.record_success(profile_id);
                                } else {
                                    backoff.record_failure(profile_id, finished_at);
                                }
                            }
                        }
                        if batch.persisted {
                            last_probe_persisted = finished_at;
                            did_mutate_store = true;
                        }
                        if batch.persisted || batch.changed {
                            let _ = app.emit("accounts-updated", ());
                            let _ = app.emit("codex-service://updated", ());
                        } else if batch.runtime_cooldown_cleared {
                            let _ = app.emit("codex-service://updated", ());
                        }
                    }
                }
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
                did_mutate_store = true;
                let _ = app.emit("accounts-updated", ());
                let _ = app.emit("codex-service://updated", ());
            }
            if last_reauth_scan.elapsed().as_secs() >= 30 {
                last_reauth_scan = Instant::now();
                if did_mutate_store {
                    if let Ok(latest) = commands::accounts_get_store(app.clone()).await {
                        auto_login::scan_expired_profiles(&app, &latest.profiles);
                    }
                } else {
                    auto_login::scan_expired_profiles(&app, &store.profiles);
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

    #[test]
    fn probe_backoff_grows_exponentially_caps_at_15m_and_resets_on_success() {
        let base = Instant::now();
        let mut tracker = ProbeBackoffTracker::default();
        assert!(!tracker.should_skip("p1", base));

        assert_eq!(tracker.record_failure("p1", base), Duration::from_secs(120));
        assert!(tracker.should_skip("p1", base + Duration::from_secs(119)));
        assert!(!tracker.should_skip("p1", base + Duration::from_secs(120)));

        let t2 = base + Duration::from_secs(120);
        assert_eq!(tracker.record_failure("p1", t2), Duration::from_secs(240));
        let t3 = t2 + Duration::from_secs(240);
        assert_eq!(tracker.record_failure("p1", t3), Duration::from_secs(480));
        let t4 = t3 + Duration::from_secs(480);
        assert_eq!(tracker.record_failure("p1", t4), Duration::from_secs(900));
        let t5 = t4 + Duration::from_secs(900);
        assert_eq!(tracker.record_failure("p1", t5), Duration::from_secs(900));

        tracker.record_success("p1");
        assert!(!tracker.should_skip("p1", t5));
        assert_eq!(tracker.record_failure("p1", t5), Duration::from_secs(120));
    }
}
