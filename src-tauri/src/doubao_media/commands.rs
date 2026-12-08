//! 豆包媒体网关全部 Tauri IPC 命令（统一使用 `spawn_blocking` 卸载，仅允许主窗口调用）。

use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};
use tauri::AppHandle;

use super::alerts;
use super::build_state;
use super::mcp_setup;
use super::models::*;
use super::runtime;
use super::store;

async fn blocking<F, T>(task: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| format!("后台任务执行中断：{e}"))?
}

#[tauri::command]
pub(crate) async fn doubao_media_get_state(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || build_state(&app)).await
}

#[tauri::command]
pub(crate) async fn doubao_media_start_all(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        alerts::mark_boot_grace();
        alerts::set_gateway_manually_stopped(false);
        runtime::set_last_error(None);
        store::set_enabled_flag(&app, true)?;
        if let Err(e) = runtime::start_worker(&app, false) {
            runtime::set_last_error(Some(e.clone()));
            runtime::push_activity("error", "worker", e.clone(), None);
            // 即使浏览器工位失败，仍尽力启动 HTTP 网关以保障音频/SFX 可用
            let _ = runtime::start_gateway(&app);
            return Err(e);
        }
        runtime::start_gateway(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_stop_all(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        alerts::set_gateway_manually_stopped(true);
        store::set_enabled_flag(&app, false)?;
        let _ = runtime::stop_gateway(&app);
        let _ = runtime::stop_worker(&app);
        runtime::set_last_error(None);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_start_worker(
    app: AppHandle,
    account_id: Option<String>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        alerts::mark_boot_grace();
        match account_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => runtime::start_account_worker(&app, Some(id), false)?,
            None => runtime::start_worker(&app, false)?,
        }
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_stop_worker(
    app: AppHandle,
    account_id: Option<String>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        match account_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => {
                runtime::stop_account_worker(&app, id)?;
            }
            None => {
                runtime::stop_worker(&app)?;
            }
        }
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_restart_worker(
    app: AppHandle,
    account_id: Option<String>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        alerts::mark_boot_grace();
        match account_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => {
                let _ = runtime::stop_account_worker(&app, id);
                runtime::start_account_worker(&app, Some(id), false)?;
            }
            None => {
                let _ = runtime::stop_worker(&app);
                runtime::start_worker(&app, false)?;
            }
        }
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_login_worker(
    app: AppHandle,
    account_id: Option<String>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::start_account_login_flow(
            &app,
            account_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        )?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_show_worker(
    app: AppHandle,
    account_id: Option<String>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::start_account_worker(
            &app,
            account_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            true,
        )?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_hide_worker(
    app: AppHandle,
    account_id: Option<String>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        match account_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => runtime::hide_account_worker(&app, Some(id))?,
            None => {
                let cfg = store::load_config(&app)?;
                let data_dir = store::data_dir(&app)?;
                let pool = store::load_accounts_pool_file_in(&data_dir, &cfg);
                for rec in &pool.accounts {
                    if crate::embedded_browser::is_session_visible(&app, &rec.session_id)
                        || store::read_account_worker_mode_in(&data_dir, &rec.id) == "visible"
                        || store::read_account_worker_mode_in(&data_dir, &rec.id) == "logging_in"
                    {
                        let _ = runtime::hide_account_worker(&app, Some(&rec.id));
                    }
                }
            }
        }
        build_state(&app)
    })
    .await
}

// ---------------- 豆包多账号工位池管理（独立持久化分舱 + 轮询调度） ----------------

#[tauri::command]
pub(crate) async fn doubao_media_accounts_add(
    app: AppHandle,
    label: String,
    cdp_port: Option<u16>,
    auto_login: Option<bool>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let data_dir = store::data_dir(&app)?;
        let rec = store::add_doubao_account_in(&data_dir, &label, cdp_port, true)?;
        runtime::push_activity(
            "success",
            "account-pool",
            format!("已新增豆包账号「{}」（独立 CDP {}）", rec.label, rec.cdp_port),
            None,
        );
        if auto_login.unwrap_or(false) {
            runtime::start_account_login_flow(&app, Some(&rec.id))?;
        }
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_accounts_update(
    app: AppHandle,
    id: String,
    label: Option<String>,
    enabled: Option<bool>,
    cdp_port: Option<u16>,
    daily_quota_limit: Option<i64>,
    reset_daily_used: Option<bool>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let data_dir = store::data_dir(&app)?;
        let (prev, next) = store::update_doubao_account_in(&data_dir, &id, label, enabled, cdp_port)?;
        if daily_quota_limit.is_some() || reset_daily_used.unwrap_or(false) {
            store::update_doubao_account_quota_in(
                &data_dir,
                &id,
                daily_quota_limit,
                reset_daily_used.unwrap_or(false),
            )?;
        }
        if prev.cdp_port != next.cdp_port {
            let was_running = crate::embedded_browser::has_session(&app, &prev.session_id)
                || !runtime::inspect_process_tree(
                    &store::account_profile_dir_in(&data_dir, &prev),
                    prev.cdp_port,
                )
                .worker_pids
                .is_empty();
            if was_running {
                let _ = runtime::stop_account_worker_record(&app, &data_dir, &prev, true);
                let cfg = store::load_config(&app)?;
                let _ = runtime::start_account_worker_record(&app, &cfg, &data_dir, &next, false);
            }
            if next.id == DEFAULT_ACCOUNT_ID {
                runtime::sync_autostart_if_enabled(&app);
            }
        }
        runtime::push_activity(
            "info",
            "account-pool",
            format!(
                "已更新豆包账号「{}」(CDP {}，{})",
                next.label,
                next.cdp_port,
                if next.enabled { "已启用" } else { "已停用" }
            ),
            None,
        );
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_accounts_delete(
    app: AppHandle,
    id: String,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let data_dir = store::data_dir(&app)?;
        let cfg = store::load_config(&app)?;
        let rec = store::find_account_record(&data_dir, &cfg, Some(&id))?;
        let _ = runtime::stop_account_worker_record(&app, &data_dir, &rec, true);
        let removed = store::delete_doubao_account_in(&data_dir, &id)?;
        runtime::push_activity(
            "warn",
            "account-pool",
            format!("已移除豆包账号「{}」(CDP {})", removed.label, removed.cdp_port),
            None,
        );
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_accounts_strategy(
    app: AppHandle,
    strategy: String,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let data_dir = store::data_dir(&app)?;
        let next = store::set_doubao_account_strategy_in(&data_dir, &strategy)?;
        runtime::push_activity(
            "info",
            "account-pool",
            format!("豆包多账号调度策略已切换为 {next}（实时热生效）"),
            None,
        );
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_accounts_reset(
    app: AppHandle,
    id: Option<String>,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let data_dir = store::data_dir(&app)?;
        let target = id.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let cnt = store::reset_doubao_account_in(&data_dir, target)?;
        runtime::push_activity(
            "success",
            "account-pool",
            if let Some(aid) = target {
                format!("已恢复豆包账号 {aid} 为可用状态（已清除冷却/验证暂停标记）")
            } else {
                format!("已重置全部 {cnt} 个豆包账号为可用状态")
            },
            None,
        );
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_accounts_set_refresh(
    app: AppHandle,
    interval_sec: u64,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let data_dir = store::data_dir(&app)?;
        let next = store::set_doubao_account_refresh_interval_in(&data_dir, interval_sec)?;
        runtime::push_activity(
            "info",
            "account-pool",
            if next == 0 {
                "已关闭豆包账号池定时自动刷新".to_string()
            } else {
                format!("豆包账号池定时自动刷新已设为每 {next} 秒（仅检查已启用账号）")
            },
            None,
        );
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_accounts_refresh(
    app: AppHandle,
    id: Option<String>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let target = id.clone().unwrap_or_default();
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(
                cfg.gateway_port,
                "/v1/doubao/accounts/refresh",
                &json!({ "id": target }),
                30,
            )?
        } else {
            // 网关离线时直接在 Rust 刷新已到期冷却与时间戳（绝不修改手动关闭的 enabled=false）
            let data_dir = store::data_dir(&app)?;
            let mut pool = store::load_accounts_pool_file_in(&data_dir, &cfg);
            let now_ms = chrono::Utc::now().timestamp_millis();
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            let mut recovered = 0usize;
            for acc in &mut pool.accounts {
                if !target.is_empty() && acc.id != target {
                    continue;
                }
                if target.is_empty() && !acc.enabled {
                    continue;
                }
                let was_paused = acc.auto_paused || acc.status == "exhausted";
                if acc.daily_used_date != today {
                    acc.daily_used_date = today.clone();
                    acc.daily_used_today = 0;
                    if acc.status == "exhausted" {
                        acc.status = "healthy".to_string();
                        acc.auto_paused = false;
                        acc.auto_pause_reason.clear();
                        acc.cooldown_until = 0;
                    }
                }
                if acc.cooldown_until > 0 && acc.cooldown_until <= now_ms {
                    acc.cooldown_until = 0;
                    if !matches!(acc.status.as_str(), "needs_verify" | "login_required" | "healthy") {
                        acc.status = "healthy".to_string();
                        acc.auto_paused = false;
                        acc.auto_pause_reason.clear();
                    }
                }
                if acc.enabled {
                    let probe = runtime::probe_cdp_worker_detail(acc.cdp_port);
                    if probe.cdp_alive && probe.has_verification && acc.status != "needs_verify" {
                        acc.status = "needs_verify".to_string();
                        acc.auto_paused = true;
                        acc.auto_pause_reason = "探活检测到人机/安全验证，待手动前台完成".to_string();
                    } else if probe.cdp_alive && probe.logged_in == Some(true) && !probe.has_verification {
                        if matches!(acc.status.as_str(), "login_required" | "offline") {
                            acc.status = "healthy".to_string();
                            acc.auto_paused = false;
                            acc.auto_pause_reason.clear();
                        }
                    }
                    acc.last_quota_checked_at = chrono::Utc::now().to_rfc3339();
                    if was_paused && !acc.auto_paused && acc.status == "healthy" {
                        recovered += 1;
                    }
                }
            }
            pool.last_quota_refresh_at = chrono::Utc::now().to_rfc3339();
            store::save_accounts_pool_file_in(&data_dir, &pool)?;
            json!({ "ok": true, "recoveredCount": recovered, "autoPausedCount": 0 })
        };
        runtime::push_activity("info", "account-pool", "已完成豆包账号池状态与额度刷新", None);
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_start_gateway(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        alerts::mark_boot_grace();
        alerts::set_gateway_manually_stopped(false);
        runtime::start_gateway(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_stop_gateway(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        alerts::set_gateway_manually_stopped(true);
        runtime::stop_gateway(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_restart_gateway(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        alerts::mark_boot_grace();
        alerts::set_gateway_manually_stopped(false);
        let _ = runtime::stop_gateway(&app);
        runtime::start_gateway(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_kill_port(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let killed = runtime::kill_port_listeners(cfg.gateway_port)?;
        runtime::push_activity(
            "warn",
            "gateway",
            format!("已释放端口 {} 上的 {} 个监听进程并重启网关", cfg.gateway_port, killed),
            None,
        );
        runtime::start_gateway(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_change_random_port(
    app: AppHandle,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let port = runtime::allocate_free_port()?;
        let _ = runtime::stop_gateway(&app);
        store::update_config(
            &app,
            UpdateConfigInput {
                gateway_port: Some(port),
                cdp_port: None,
                stop_on_exit: None,
                browser_bin: None,
                node_bin: None,
                python_bin: None,
                ffmpeg_bin: None,
                default_project_root: None,
                ark_base_url: None,
                ark_audio_model: None,
                ark_image_model: None,
                ark_image_enabled: None,
                alert_sound_enabled: None,
            },
        )?;
        alerts::mark_boot_grace();
        alerts::set_gateway_manually_stopped(false);
        runtime::start_gateway(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_update_config(
    app: AppHandle,
    input: UpdateConfigInput,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let prev = store::load_config(&app)?;
        let next = store::update_config(&app, input)?;
        runtime::invalidate_probe_cache();
        if prev.alert_sound_enabled != next.alert_sound_enabled {
            alerts::sync_sound_enabled(&app, next.alert_sound_enabled);
        }

        if prev.gateway_port != next.gateway_port && runtime::probe_gateway_health_fast(prev.gateway_port).is_some() {
            let _ = runtime::stop_gateway(&app);
            let _ = runtime::start_gateway(&app);
        }
        if prev.cdp_port != next.cdp_port || prev.browser_bin != next.browser_bin {
            let data_dir = store::data_dir(&app)?;
            if prev.browser_bin != next.browser_bin {
                let pool = store::load_accounts_pool_file_in(&data_dir, &prev);
                let any_running = pool.accounts.iter().any(|rec| {
                    crate::embedded_browser::has_session(&app, &rec.session_id)
                        || !runtime::inspect_process_tree(
                            &store::account_profile_dir_in(&data_dir, rec),
                            rec.cdp_port,
                        )
                        .worker_pids
                        .is_empty()
                });
                if any_running {
                    let _ = runtime::stop_worker(&app);
                    let _ = runtime::start_worker(&app, false);
                }
            } else {
                let was_embedded = crate::embedded_browser::has_session(&app, runtime::EMBEDDED_SESSION_ID);
                let snap = runtime::inspect_process_tree(&store::profile_dir_in(&data_dir), prev.cdp_port);
                if was_embedded || !snap.worker_pids.is_empty() {
                    let _ = crate::embedded_browser::close_session(&app, runtime::EMBEDDED_SESSION_ID);
                    for pid in snap.worker_pids {
                        unsafe { libc::kill(pid, libc::SIGTERM); }
                    }
                    let _ = runtime::start_account_worker(&app, Some(DEFAULT_ACCOUNT_ID), false);
                }
            }
        }
        if prev.gateway_port != next.gateway_port
            || prev.cdp_port != next.cdp_port
            || prev.browser_bin != next.browser_bin
        {
            runtime::sync_autostart_if_enabled(&app);
        }
        runtime::push_activity("info", "config", "已保存网关与环境配置", None);
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_update_credentials(
    app: AppHandle,
    input: UpdateCredentialsInput,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        store::update_credentials(&app, input)?;
        runtime::push_activity("success", "credentials", "已更新模型与语音控制台凭据（热生效）", None);
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_import_legacy(
    app: AppHandle,
    source_dir: String,
) -> Result<LegacyImportResult, String> {
    blocking(move || {
        let target = store::data_dir(&app)?;
        let res = store::import_legacy_from_dir(&target, PathBuf::from(&source_dir).as_path())?;
        runtime::push_activity(
            "success",
            "import",
            format!(
                "已从 {} 导入 {} 把方舟密钥（跳过重复 {} 把）与 {} 项环境配置",
                res.source_dir,
                res.imported_keys,
                res.skipped_keys,
                res.imported_env_fields.len()
            ),
            None,
        );
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_set_autostart(
    app: AppHandle,
    enabled: bool,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::set_autostart_enabled(&app, enabled)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_check_isolation(
    app: AppHandle,
) -> Result<IsolationReport, String> {
    blocking(move || runtime::check_isolation(&app)).await
}

#[tauri::command]
pub(crate) async fn doubao_media_run_health_check(app: AppHandle) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let val = if let Some(health) = runtime::probe_gateway_health(cfg.gateway_port) {
            health
        } else {
            runtime::run_node_engine_json(&app, "media_cli.mjs", &["health".to_string()])?
        };
        runtime::push_activity("info", "health", "已完成全通道健康自检", Some(val.clone()));
        Ok(val)
    })
    .await
}

// ---------------- 火山方舟多密钥池管理（优先走本地网关，离线自动直连 ark_key_pool.mjs） ----------------

#[tauri::command]
pub(crate) async fn doubao_media_ark_keys_add(
    app: AppHandle,
    items: Vec<AddArkKeyItem>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(cfg.gateway_port, "/v1/ark/keys", &json!({ "items": items }), 15)?
        } else {
            let mut added = 0usize;
            let mut skipped = 0usize;
            for item in &items {
                let mut args = vec!["add".to_string(), "--key".to_string(), item.api_key.clone()];
                if !item.label.trim().is_empty() {
                    args.push("--label".to_string());
                    args.push(item.label.trim().to_string());
                }
                let r = runtime::run_node_engine_json(&app, "ark_key_pool.mjs", &args)?;
                added += r.get("added").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                skipped += r.get("skipped").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
            }
            json!({ "ok": true, "addedCount": added, "skippedCount": skipped })
        };
        runtime::push_activity("success", "ark-pool", format!("方舟密钥池新增密钥请求完成（提交 {} 条）", items.len()), None);
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_ark_keys_update(
    app: AppHandle,
    id: String,
    label: Option<String>,
    enabled: Option<bool>,
    volc_access_key: Option<String>,
    volc_secret_key: Option<String>,
    volc_region: Option<String>,
    clear_billing_creds: Option<bool>,
    manual_limits: Option<Value>,
    reset_local_usage: Option<bool>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let payload = json!({
            "id": id,
            "label": label,
            "enabled": enabled,
            "volcAccessKey": volc_access_key,
            "volcSecretKey": volc_secret_key,
            "volcRegion": volc_region,
            "clearBillingCreds": clear_billing_creds.unwrap_or(false),
            "manualLimits": manual_limits,
            "resetLocalUsage": reset_local_usage.unwrap_or(false),
        });
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(cfg.gateway_port, "/v1/ark/keys/update", &payload, 15)?
        } else {
            // 通过 stdin JSON 传入，防止 AK/SK 出现在进程命令行参数中
            runtime::run_node_engine_json_stdin(
                &app,
                "ark_key_pool.mjs",
                &["update".to_string(), "--stdin-json".to_string()],
                &payload,
            )?
        };
        runtime::push_activity("info", "ark-pool", format!("已更新方舟密钥 {id}（热生效）"), None);
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_ark_keys_delete(
    app: AppHandle,
    id: String,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(cfg.gateway_port, "/v1/ark/keys/delete", &json!({ "id": id }), 15)?
        } else {
            runtime::run_node_engine_json(&app, "ark_key_pool.mjs", &["delete".to_string(), "--id".to_string(), id.clone()])?
        };
        runtime::push_activity("warn", "ark-pool", format!("已删除方舟密钥 {id}"), None);
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_ark_keys_strategy(
    app: AppHandle,
    strategy: String,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(cfg.gateway_port, "/v1/ark/keys/strategy", &json!({ "strategy": strategy }), 15)?
        } else {
            runtime::run_node_engine_json(&app, "ark_key_pool.mjs", &["strategy".to_string(), strategy.clone()])?
        };
        runtime::push_activity("info", "ark-pool", format!("方舟密钥池调度策略已切换为 {strategy}"), None);
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_ark_keys_reset(
    app: AppHandle,
    id: Option<String>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let is_all = id.as_deref().unwrap_or("").is_empty();
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(
                cfg.gateway_port,
                "/v1/ark/keys/reset",
                &json!({ "id": id.clone().unwrap_or_default(), "all": is_all }),
                15,
            )?
        } else {
            let mut args = vec!["reset".to_string()];
            if let Some(ref k) = id {
                if !k.is_empty() {
                    args.push("--id".to_string());
                    args.push(k.clone());
                }
            }
            runtime::run_node_engine_json(&app, "ark_key_pool.mjs", &args)?
        };
        runtime::push_activity("info", "ark-pool", "已清除方舟密钥冷却熔断状态", None);
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_ark_keys_test(
    app: AppHandle,
    id: Option<String>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let is_all = id.as_deref().unwrap_or("").is_empty();
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(
                cfg.gateway_port,
                "/v1/ark/keys/test",
                &json!({ "id": id.clone().unwrap_or_default(), "all": is_all }),
                35,
            )?
        } else {
            let mut args = vec!["test".to_string()];
            if let Some(ref k) = id {
                if !k.is_empty() {
                    args.push("--id".to_string());
                    args.push(k.clone());
                }
            }
            runtime::run_node_engine_json(&app, "ark_key_pool.mjs", &args)?
        };
        runtime::push_activity("info", "ark-pool", "已完成方舟密钥零扣费测活", Some(res.clone()));
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_ark_keys_query_quota(
    app: AppHandle,
    id: Option<String>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let is_all = id.as_deref().unwrap_or("").is_empty();
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(
                cfg.gateway_port,
                "/v1/ark/keys/quota",
                &json!({ "id": id.clone().unwrap_or_default(), "all": is_all }),
                45,
            )?
        } else {
            let mut args = vec!["quota".to_string()];
            if let Some(ref k) = id {
                if !k.is_empty() {
                    args.push("--id".to_string());
                    args.push(k.clone());
                }
            }
            runtime::run_node_engine_json(&app, "ark_key_pool.mjs", &args)?
        };
        let recovered = res.get("recoveredCount").and_then(Value::as_u64).unwrap_or(0);
        let paused = res.get("autoPausedCount").and_then(Value::as_u64).unwrap_or(0);
        let target_desc = match id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(key_id) => format!("密钥 {key_id}"),
            None => "全部密钥".to_string(),
        };
        let note = if recovered > 0 || paused > 0 {
            format!("已完成方舟密钥额度查询（{target_desc}：自动恢复 {recovered} 把，无额度暂停 {paused} 把）")
        } else {
            format!("已完成方舟密钥额度与模型状态查询（{target_desc}）")
        };
        runtime::push_activity("info", "ark-pool", note, None);
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_ark_keys_set_refresh(
    app: AppHandle,
    interval_sec: u64,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let clamped = store::clamp_refresh_interval_sec(interval_sec);
        let res = if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(
                cfg.gateway_port,
                "/v1/ark/keys/refresh-config",
                &json!({ "intervalSec": clamped }),
                15,
            )?
        } else {
            runtime::run_node_engine_json(
                &app,
                "ark_key_pool.mjs",
                &["refresh-config".to_string(), "--interval".to_string(), clamped.to_string()],
            )?
        };
        runtime::push_activity(
            "info",
            "ark-pool",
            if clamped == 0 {
                "已关闭方舟密钥池定时自动刷新额度".to_string()
            } else {
                format!("方舟密钥池定时自动刷新已设为每 {clamped} 秒（仅刷新已启用密钥）")
            },
            None,
        );
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

// ---------------- 会话、预设库与创作测试台 ----------------

#[tauri::command]
pub(crate) async fn doubao_media_list_conversations(
    app: AppHandle,
    limit: Option<usize>,
    live: Option<bool>,
    account_id: Option<String>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let lim = limit.unwrap_or(50).clamp(1, 120);
        let live_flag = if live.unwrap_or(true) { "1" } else { "0" };
        let filter_acc = account_id
            .as_deref()
            .map(store::sanitize_account_id)
            .unwrap_or_default();
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            let acc_qs = if filter_acc.is_empty() {
                String::new()
            } else {
                format!("&account_id={}", urlencoding::encode(&filter_acc))
            };
            return runtime::gateway_get_json(
                cfg.gateway_port,
                &format!("/v1/doubao/conversations?limit={lim}&live={live_flag}{acc_qs}"),
                30,
            );
        }
        // 离线时直接读本地会话账本
        let data_dir = store::data_dir(&app)?;
        let pool = store::load_accounts_pool_file_in(&data_dir, &cfg);
        let ledger_path = store::sessions_ledger_path_in(&data_dir);
        let sessions: Value = std::fs::read_to_string(&ledger_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!([]));
        let arr = sessions.as_array().cloned().unwrap_or_default();
        let trimmed: Vec<Value> = arr
            .into_iter()
            .filter(|item| {
                if filter_acc.is_empty() {
                    return true;
                }
                let aid = item
                    .get("accountId")
                    .and_then(Value::as_str)
                    .map(store::sanitize_account_id)
                    .unwrap_or_default();
                let effective = if aid.is_empty() {
                    DEFAULT_ACCOUNT_ID.to_string()
                } else {
                    aid
                };
                effective == filter_acc
            })
            .map(|mut item| {
                if let Some(obj) = item.as_object_mut() {
                    let aid = obj
                        .get("accountId")
                        .and_then(Value::as_str)
                        .map(store::sanitize_account_id)
                        .unwrap_or_default();
                    let resolved_id = if aid.is_empty() && pool.accounts.len() == 1 {
                        pool.accounts[0].id.clone()
                    } else {
                        aid
                    };
                    if let Some(acc) = pool.accounts.iter().find(|a| a.id == resolved_id) {
                        obj.insert("accountId".to_string(), json!(acc.id));
                        obj.insert("accountLabel".to_string(), json!(acc.label));
                        obj.insert("cdpPort".to_string(), json!(acc.cdp_port));
                    }
                }
                item
            })
            .take(lim)
            .collect();
        Ok(json!({
            "ok": true,
            "count": trimmed.len(),
            "liveSidebarIncluded": false,
            "liveNote": "网关未运行，当前展示本地会话账本快照",
            "conversations": trimmed
        }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_read_conversation(
    app: AppHandle,
    conversation_id: String,
    turns: Option<usize>,
    account_id: Option<String>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let t = turns.unwrap_or(8).clamp(1, 30);
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let encoded = urlencoding::encode(conversation_id.trim());
        let acc_qs = account_id
            .as_deref()
            .map(store::sanitize_account_id)
            .filter(|s| !s.is_empty())
            .map(|id| format!("&account_id={}", urlencoding::encode(&id)))
            .unwrap_or_default();
        runtime::gateway_get_json(
            cfg.gateway_port,
            &format!("/v1/doubao/conversation?id={encoded}&turns={t}{acc_qs}"),
            45,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_list_voices(app: AppHandle) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            return runtime::gateway_get_json(cfg.gateway_port, "/v1/audio/voices", 10);
        }
        runtime::run_node_engine_json(&app, "media_cli.mjs", &["voices".to_string()])
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_list_sfx_presets(app: AppHandle) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_some() {
            return runtime::gateway_get_json(cfg.gateway_port, "/v1/sfx/presets", 10);
        }
        let raw = runtime::run_node_engine_json(&app, "sfx_synth.mjs", &["--list-presets".to_string()])?;
        let mut presets = Vec::new();
        if let Some(map) = raw.get("presets").and_then(Value::as_object) {
            for (id, desc) in map {
                presets.push(json!({ "id": id, "description": desc.as_str().unwrap_or("") }));
            }
        }
        Ok(json!({ "ok": true, "presets": presets }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_generate_image(
    app: AppHandle,
    payload: Value,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let res = runtime::gateway_post_json(cfg.gateway_port, "/v1/images/generations", &payload, 210)?;
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_generate_video(
    app: AppHandle,
    payload: Value,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let timeout_sec = payload
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .map(|ms| (ms / 1000).saturating_add(45).clamp(60, 900))
            .unwrap_or(420);
        let res = runtime::gateway_post_json(cfg.gateway_port, "/v1/videos/generations", &payload, timeout_sec)?;
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_continue_conversation(
    app: AppHandle,
    payload: Value,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let is_video = payload.get("expect_video").and_then(Value::as_bool).unwrap_or(false);
        let timeout_sec = if is_video {
            payload
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .map(|ms| (ms / 1000).saturating_add(45).clamp(60, 900))
                .unwrap_or(420)
        } else {
            210
        };
        let res = runtime::gateway_post_json(cfg.gateway_port, "/v1/doubao/continue", &payload, timeout_sec)?;
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_generate_audio(
    app: AppHandle,
    payload: Value,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let res = runtime::gateway_post_json(cfg.gateway_port, "/v1/audio/generations", &payload, 210)?;
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_generate_voice(
    app: AppHandle,
    payload: Value,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        if runtime::probe_gateway_health_fast(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let res = runtime::gateway_post_json(cfg.gateway_port, "/v1/audio/speech", &payload, 150)?;
        runtime::emit_updated(&app);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_read_preview_file(
    app: AppHandle,
    file_path: String,
) -> Result<PreviewFileResponse, String> {
    blocking(move || runtime::read_preview_file(&app, &file_path)).await
}

// ---------------- 日志与 MCP 接入 ----------------

#[tauri::command]
pub(crate) async fn doubao_media_read_logs(
    app: AppHandle,
    limit: Option<usize>,
) -> Result<LogsResponse, String> {
    blocking(move || {
        let data_dir = store::data_dir(&app)?;
        let lim = limit.unwrap_or(100).clamp(10, 500);
        let mut activity = runtime::list_activity_logs();
        activity.truncate(lim);
        Ok(LogsResponse {
            activity,
            requests: store::read_request_logs(&data_dir, lim),
            boot: store::read_boot_logs(&data_dir, lim),
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_clear_logs(
    app: AppHandle,
    scope: String,
) -> Result<(), String> {
    blocking(move || {
        let data_dir = store::data_dir(&app)?;
        match scope.as_str() {
            "activity" => runtime::clear_activity_logs(),
            "requests" => {
                let _ = std::fs::write(store::api_log_path_in(&data_dir), "");
            }
            "boot" => {
                let _ = std::fs::write(store::boot_log_path_in(&data_dir), "");
            }
            _ => {
                runtime::clear_activity_logs();
                let _ = std::fs::write(store::api_log_path_in(&data_dir), "");
                let _ = std::fs::write(store::boot_log_path_in(&data_dir), "");
            }
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_install_mcp(
    app: AppHandle,
    client_id: String,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let env = detect_env_for_mcp(&app, &cfg)?;
        let mcp_script = PathBuf::from(&env.engine_dir).join("mcp_server.mjs");
        let status = mcp_setup::install_mcp_client(
            &client_id,
            &env.node_bin,
            &mcp_script.display().to_string(),
            &env.data_dir,
        )?;
        runtime::push_activity(
            "success",
            "mcp",
            format!("已为 {} 安装豆包媒体 MCP（{}）", status.name, status.config_path),
            None,
        );
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_uninstall_mcp(
    app: AppHandle,
    client_id: String,
) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let env = runtime::detect_runtime_env(&app, &cfg)?;
        let mcp_script = PathBuf::from(&env.engine_dir).join("mcp_server.mjs");
        let status = mcp_setup::uninstall_mcp_client(&client_id, &mcp_script.display().to_string())?;
        runtime::push_activity(
            "warn",
            "mcp",
            format!("已从 {} 移除豆包媒体 MCP", status.name),
            None,
        );
        runtime::emit_updated(&app);
        build_state(&app)
    })
    .await
}

fn detect_env_for_mcp(app: &AppHandle, cfg: &DoubaoMediaConfig) -> Result<RuntimeEnvInfo, String> {
    let env = runtime::detect_runtime_env(app, cfg)?;
    if !env.node_ready {
        return Err("未检测到 Node.js，请先在配置中指定 Node 路径".to_string());
    }
    if !env.engine_ready {
        return Err("未找到内置 MCP 服务脚本".to_string());
    }
    Ok(env)
}

#[tauri::command]
pub(crate) async fn doubao_media_open_target(
    app: AppHandle,
    kind: String,
    path_override: Option<String>,
) -> Result<(), String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let data_dir = store::data_dir(&app)?;
        let target = match kind.as_str() {
            "data" => data_dir.display().to_string(),
            "profile" => {
                let p = if let Some(aid) = path_override
                    .as_deref()
                    .map(store::sanitize_account_id)
                    .filter(|s| !s.is_empty())
                {
                    let rec = store::find_account_record(&data_dir, &cfg, Some(&aid))?;
                    store::account_profile_dir_in(&data_dir, &rec)
                } else {
                    store::profile_dir_in(&data_dir)
                };
                store::ensure_private_dir(&p)?;
                p.display().to_string()
            }
            "outputs" => {
                let out_dir = data_dir.join("api_out");
                store::ensure_private_dir(&out_dir)?;
                out_dir.display().to_string()
            }
            "dashboard" => format!("http://127.0.0.1:{}/", cfg.gateway_port),
            "reveal" => {
                let raw = path_override.unwrap_or_default();
                if raw.trim().is_empty() {
                    return Err("文件路径为空".to_string());
                }
                Command::new("/usr/bin/open")
                    .args(["-R", raw.trim()])
                    .spawn()
                    .map_err(|e| format!("在 Finder 中显示文件失败：{e}"))?;
                return Ok(());
            }
            _ => return Err(format!("未知打开目标：{kind}")),
        };
        Command::new("/usr/bin/open")
            .arg(&target)
            .spawn()
            .map_err(|e| format!("打开目标失败（{target}）：{e}"))?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_get_alert() -> Result<alerts::DoubaoAlertState, String> {
    Ok(alerts::current_state())
}

#[tauri::command]
pub(crate) async fn doubao_media_dismiss_alert(
    app: AppHandle,
    reason: Option<String>,
) -> Result<alerts::DoubaoAlertState, String> {
    let why = reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("manual")
        .to_string();
    Ok(alerts::dismiss_active(&app, &why))
}

#[tauri::command]
pub(crate) async fn doubao_media_preview_alert_sound(
    app: AppHandle,
    alert_type: String,
) -> Result<String, String> {
    blocking(move || alerts::preview_sound(&app, &alert_type)).await
}

#[tauri::command]
pub(crate) async fn doubao_media_stop_alert_sound(app: AppHandle) -> Result<(), String> {
    alerts::stop_sound(&app);
    Ok(())
}
