//! 全系统模型定价模块入口。
//!
//! 统一维护一份 SQLite 价目表 + 进程内零 I/O 查价缓存，
//! 支持从 `models.dev`（失败回落 `LiteLLM`）一键及定时拉取官方单价，
//! 支持用户自定义新增、修改、删除，并自动联动 Codex 服务、Codex 账号统计与 Antigravity 会话用量。

pub(crate) mod catalog;
pub(crate) mod commands;
pub(crate) mod constants;
pub(crate) mod lookup;
pub(crate) mod seed;
pub(crate) mod store;
pub(crate) mod types;

#[cfg(test)]
mod tests;

use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use tauri::{AppHandle, Emitter};

use crate::applog::log_line;

use self::constants::{CATALOG_AUTO_FIRST_DELAY_SECS, CATALOG_REFRESH_INTERVAL_DEFAULT};
use self::lookup::calculate_cost;
use self::types::{
    CostBreakdown, ModelPricingItem, ModelPricingListQuery, ModelPricingListResult,
    ModelPricingRates, ModelPricingRefreshIntervalResult, ModelPricingSaveInput,
    ModelPricingSyncResult,
};

static SYNC_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();
static AUTO_REFRESH_SIGNAL: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();
static AUTO_REFRESH_STARTED: OnceLock<Mutex<bool>> = OnceLock::new();

fn sync_mutex() -> &'static Mutex<()> {
    SYNC_MUTEX.get_or_init(|| Mutex::new(()))
}

fn auto_refresh_signal() -> &'static (Mutex<u64>, Condvar) {
    AUTO_REFRESH_SIGNAL.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

fn wake_auto_refresh() {
    let (lock, cvar) = auto_refresh_signal();
    if let Ok(mut generation) = lock.lock() {
        *generation = generation.wrapping_add(1);
        cvar.notify_all();
    }
}

/// 尝试读取用户已配置的上游代理地址（优先 Codex 服务上游代理，其次 Codex 账号探测代理）。
fn resolve_preferred_proxy_url(app: &AppHandle) -> Option<String> {
    if let Ok(col) = crate::codex_service::store::load_collection(app) {
        if let Some(proxy) = col
            .upstream_proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(proxy.to_string());
        }
    }
    if let Ok(store) = crate::accounts::load_store(app) {
        if store.settings.probe_proxy.enabled {
            let proxy = store.settings.probe_proxy.url.trim();
            if !proxy.is_empty() {
                return Some(proxy.to_string());
            }
        }
    }
    None
}

/// 定价表变化后重算 Codex 服务历史日志并通知前端各模块实时刷新。
fn notify_pricing_changed(app: &AppHandle) -> u64 {
    let repriced = match crate::codex_service::store::reprice_request_logs(app) {
        Ok(count) => count,
        Err(err) => {
            log_line!("[model-pricing] 自动重算 Codex 历史日志费用失败：{err}");
            0
        }
    };
    let _ = app.emit("model-pricing://updated", ());
    let _ = app.emit("codex-service://updated", ());
    repriced
}

/// 查询定价列表。
pub(crate) fn list(
    app: &AppHandle,
    query: Option<&ModelPricingListQuery>,
) -> Result<ModelPricingListResult, String> {
    let path = store::resolve_db_path(app)?;
    store::list_at(&path, query)
}

/// 新增或修改单条定价。
pub(crate) fn save(
    app: &AppHandle,
    input: &ModelPricingSaveInput,
) -> Result<ModelPricingItem, String> {
    let path = store::resolve_db_path(app)?;
    let saved = store::save_at(&path, input)?;
    let _ = notify_pricing_changed(app);
    Ok(saved)
}

/// 删除单条定价。
pub(crate) fn delete(app: &AppHandle, model_id: &str) -> Result<bool, String> {
    let path = store::resolve_db_path(app)?;
    let deleted = store::delete_at(&path, model_id)?;
    let _ = notify_pricing_changed(app);
    Ok(deleted)
}

/// 修改自动刷新间隔并通知后台调度线程重新计时。
pub(crate) fn set_refresh_interval_minutes(
    app: &AppHandle,
    minutes: u32,
) -> Result<ModelPricingRefreshIntervalResult, String> {
    let path = store::resolve_db_path(app)?;
    let result = store::set_refresh_interval_minutes_at(&path, minutes)?;
    wake_auto_refresh();
    let _ = app.emit("model-pricing://updated", ());
    Ok(result)
}

/// 从远程开源价目拉取官方单价并同步到本地表（内置更新/补新，自定义跳过）。
pub(crate) fn sync_from_catalog(app: &AppHandle) -> Result<ModelPricingSyncResult, String> {
    let _sync_guard = sync_mutex().lock().map_err(|e| e.to_string())?;
    let proxy = resolve_preferred_proxy_url(app);
    let pulled = catalog::fetch_catalog(proxy.as_deref())?;
    let path = store::resolve_db_path(app)?;
    let mut result = store::apply_fetched_catalog_at(&path, &pulled)?;
    if result.updated > 0 || result.added > 0 {
        result.codex_logs_repriced = notify_pricing_changed(app);
    } else {
        let _ = app.emit("model-pricing://updated", ());
    }
    wake_auto_refresh();
    Ok(result)
}

/// 热路径：按模型名查找定价费率。
#[allow(dead_code)]
pub(crate) fn find_model_pricing(model_id: &str) -> Option<ModelPricingRates> {
    store::find_model_pricing(model_id)
}

/// 热路径：Codex 服务 / OpenAI 口径成本估算（`input_tokens` 已包含 `cached_tokens`）。
pub(crate) fn estimate_codex_cost_usd(
    model_id: &str,
    input_tokens: u64,
    cached_tokens: u64,
    output_tokens: u64,
) -> f64 {
    let pricing = store::find_model_pricing(model_id);
    calculate_cost(true, input_tokens, output_tokens, cached_tokens, 0, pricing.as_ref()).total
}

/// 热路径：Antigravity 口径成本与缓存节省估算（`output_tokens` 与 `thinking_tokens` 合并按输出单价计费，且不含重复计算）。
pub(crate) fn estimate_antigravity_cost(
    model_id: &str,
    input_tokens: u64,
    output_tokens: u64,
    thinking_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
) -> CostBreakdown {
    let pricing = store::find_model_pricing(model_id);
    let combined_output = output_tokens.saturating_add(thinking_tokens);
    calculate_cost(
        false,
        input_tokens,
        combined_output,
        cache_read_tokens,
        cache_write_tokens,
        pricing.as_ref(),
    )
}

/// 返回全量内存定价列表（用于兼容 CodexServiceState 快照字段）。
pub(crate) fn list_all_rates_cached() -> Vec<ModelPricingRates> {
    store::list_all_rates_cached()
}

fn delay_until_due(app: &AppHandle) -> Duration {
    let Ok(path) = store::resolve_db_path(app) else {
        return Duration::from_secs(CATALOG_REFRESH_INTERVAL_DEFAULT as u64 * 60);
    };
    let interval_mins = store::get_refresh_interval_minutes_at(&path)
        .unwrap_or(CATALOG_REFRESH_INTERVAL_DEFAULT);
    let interval_ms = (interval_mins as i64) * 60_000;
    let last = store::get_last_synced_at_ms_at(&path).ok().flatten();
    let Some(last_ms) = last else {
        return Duration::from_secs(CATALOG_AUTO_FIRST_DELAY_SECS);
    };
    let remaining_ms = last_ms + interval_ms - store::now_ms();
    if remaining_ms <= 0 {
        Duration::from_secs(CATALOG_AUTO_FIRST_DELAY_SECS)
    } else {
        Duration::from_millis(remaining_ms as u64)
    }
}

/// 应用启动时初始化全系统模型定价数据库与后台定时自动拉价循环。
pub(crate) fn init(app: AppHandle) {
    if let Err(err) = store::init_storage(&app) {
        log_line!("[model-pricing] 初始化模型定价库失败：{err}");
    }

    let started = AUTO_REFRESH_STARTED.get_or_init(|| Mutex::new(false));
    let Ok(mut flag) = started.lock() else {
        return;
    };
    if *flag {
        return;
    }
    *flag = true;
    drop(flag);

    std::thread::Builder::new()
        .name("model-pricing-auto-refresh".to_string())
        .spawn(move || {
            loop {
                let wait_dur = delay_until_due(&app);
                let (lock, cvar) = auto_refresh_signal();
                let Ok(guard) = lock.lock() else {
                    std::thread::sleep(Duration::from_secs(60));
                    continue;
                };
                let start_gen = *guard;
                let Ok((guard_after, _timeout)) = cvar.wait_timeout(guard, wait_dur) else {
                    continue;
                };
                // 若等待期间收到配置变更或手动同步信号，则按新状态重新计算下次唤醒时间
                if *guard_after != start_gen {
                    continue;
                }
                drop(guard_after);

                match sync_from_catalog(&app) {
                    Ok(res) => {
                        if res.updated > 0 || res.added > 0 {
                            log_line!(
                                "[model-pricing] 自动同步完成（{}）：更新 {}，新增 {}，自定义跳过 {}",
                                res.source,
                                res.updated,
                                res.added,
                                res.skipped_custom
                            );
                        }
                    }
                    Err(err) => {
                        log_line!("[model-pricing] 自动同步失败（将在下个周期重试）：{err}");
                        // 拉取失败时按当前间隔等待下个周期，避免死循环高频重试
                        let retry_mins = store::resolve_db_path(&app)
                            .ok()
                            .and_then(|p| store::get_refresh_interval_minutes_at(&p).ok())
                            .unwrap_or(CATALOG_REFRESH_INTERVAL_DEFAULT);
                        let retry_dur = Duration::from_secs(retry_mins as u64 * 60);
                        let (lock, cvar) = auto_refresh_signal();
                        if let Ok(g) = lock.lock() {
                            let _ = cvar.wait_timeout(g, retry_dur);
                        }
                    }
                }
            }
        })
        .ok();
}
