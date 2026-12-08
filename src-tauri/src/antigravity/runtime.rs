//! Antigravity 后台定时自动刷新守护协程。
//!
//! 行为对齐 `accounts::runtime`：空账号库时不触发网络请求；启用自动刷新时按用户设置的分钟数
//! （默认 15 分钟）后台并发刷新配额，可选同步本地会话 Token 用量，并向前端广播
//! `antigravity://accounts-updated`。

use chrono::Utc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::sync::Notify;

use super::{quota, store, token_usage};

pub const EVENT_ACCOUNTS_UPDATED: &str = "antigravity://accounts-updated";

static STARTED: AtomicBool = AtomicBool::new(false);
static SETTINGS_CHANGED: Notify = Notify::const_new();
static LAST_AUTO_REFRESH_AT: AtomicI64 = AtomicI64::new(0);
static NEXT_AUTO_REFRESH_AT: AtomicI64 = AtomicI64::new(0);

/// 通知后台守护协程设置或账号库已发生变化，立即重新计算下次唤醒时间
pub fn notify_settings_changed() {
    SETTINGS_CHANGED.notify_one();
}

/// 读取最近一次后台自动刷新时间戳（Unix 秒）
pub fn last_auto_refresh_at() -> Option<i64> {
    let ts = LAST_AUTO_REFRESH_AT.load(Ordering::Acquire);
    (ts > 0).then_some(ts)
}

/// 读取计划中的下一次后台自动刷新时间戳（Unix 秒）
pub fn next_auto_refresh_at() -> Option<i64> {
    let ts = NEXT_AUTO_REFRESH_AT.load(Ordering::Acquire);
    (ts > 0).then_some(ts)
}

/// 启动后台自动刷新守护任务（幂等，只启动一次）
pub fn start(app: AppHandle) {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }

    tauri::async_runtime::spawn(async move {
        let mut last_run = Instant::now();

        loop {
            let settings = tokio::task::spawn_blocking(store::load_settings)
                .await
                .unwrap_or_default();
            let account_count = tokio::task::spawn_blocking(|| {
                store::list_accounts_and_current()
                    .map(|(list, _)| list.len())
                    .unwrap_or(0)
            })
            .await
            .unwrap_or(0);

            if !settings.auto_refresh_enabled || account_count == 0 {
                NEXT_AUTO_REFRESH_AT.store(0, Ordering::Release);
                SETTINGS_CHANGED.notified().await;
                last_run = Instant::now();
                continue;
            }

            let interval = Duration::from_secs(settings.auto_refresh_interval_mins.max(1) * 60);
            let elapsed = last_run.elapsed();
            if elapsed < interval {
                let remaining = interval.saturating_sub(elapsed);
                let planned = Utc::now().timestamp() + remaining.as_secs() as i64;
                NEXT_AUTO_REFRESH_AT.store(planned, Ordering::Release);
                tokio::select! {
                    _ = tokio::time::sleep(remaining) => {},
                    _ = SETTINGS_CHANGED.notified() => {
                        continue;
                    }
                }
            }

            // 再次核对设置与账号数，防止等待期间被关闭或清空
            let latest_settings = tokio::task::spawn_blocking(store::load_settings)
                .await
                .unwrap_or_default();
            if !latest_settings.auto_refresh_enabled {
                NEXT_AUTO_REFRESH_AT.store(0, Ordering::Release);
                continue;
            }

            last_run = Instant::now();
            NEXT_AUTO_REFRESH_AT.store(0, Ordering::Release);

            match quota::refresh_all_accounts_background().await {
                Ok(outcome) => {
                    let now_ts = Utc::now().timestamp();
                    LAST_AUTO_REFRESH_AT.store(now_ts, Ordering::Release);
                    let stats = outcome.stats;
                    // 仅在存在失败或至少 1 个账号发生实质配额/状态变化时写入操作记录，避免刷空历史手动记录
                    if stats.failed > 0 || outcome.changed > 0 {
                        let level = if stats.failed == 0 {
                            "success"
                        } else {
                            "warning"
                        };
                        let summary = if stats.failed == 0 {
                            format!(
                                "后台自动刷新完成：检测 {} 个账号，{} 个配额/状态有更新",
                                stats.success, outcome.changed
                            )
                        } else if outcome.changed > 0 {
                            format!(
                                "后台自动刷新完成：成功 {} 个（{} 个有更新），失败 {} 个",
                                stats.success, outcome.changed, stats.failed
                            )
                        } else {
                            format!(
                                "后台自动刷新完成：成功 {} 个，失败 {} 个",
                                stats.success, stats.failed
                            )
                        };
                        let _ = tokio::task::spawn_blocking(move || {
                            store::append_event("自动刷新", summary, level);
                        })
                        .await;
                    }
                }
                Err(err) => {
                    let _ = tokio::task::spawn_blocking(move || {
                        store::append_event(
                            "自动刷新",
                            format!("后台自动刷新失败：{err}"),
                            "error",
                        );
                    })
                    .await;
                }
            }

            if latest_settings.auto_sync_usage {
                let _ = tokio::task::spawn_blocking(|| token_usage::sync_token_usage(false, None))
                    .await;
            }

            let _ = app.emit(EVENT_ACCOUNTS_UPDATED, ());
        }
    });
}
