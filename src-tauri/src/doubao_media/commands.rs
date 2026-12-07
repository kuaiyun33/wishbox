//! 豆包媒体网关全部 Tauri IPC 命令（统一使用 `spawn_blocking` 卸载，仅允许主窗口调用）。

use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};
use tauri::AppHandle;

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
        store::set_enabled_flag(&app, false)?;
        let _ = runtime::stop_gateway(&app);
        let _ = runtime::stop_worker(&app);
        runtime::set_last_error(None);
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_start_worker(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::start_worker(&app, false)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_stop_worker(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::stop_worker(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_restart_worker(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        let _ = runtime::stop_worker(&app);
        runtime::start_worker(&app, false)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_login_worker(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::start_login_flow(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_show_worker(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::start_worker(&app, true)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_start_gateway(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::start_gateway(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_stop_gateway(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
        runtime::stop_gateway(&app)?;
        build_state(&app)
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_restart_gateway(app: AppHandle) -> Result<DoubaoMediaState, String> {
    blocking(move || {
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
            },
        )?;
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

        if prev.gateway_port != next.gateway_port && runtime::probe_gateway_health(prev.gateway_port).is_some() {
            let _ = runtime::stop_gateway(&app);
            let _ = runtime::start_gateway(&app);
        }
        if prev.cdp_port != next.cdp_port || prev.browser_bin != next.browser_bin {
            let data_dir = store::data_dir(&app)?;
            let was_embedded = crate::embedded_browser::has_session(&app, runtime::EMBEDDED_SESSION_ID);
            let snap = runtime::inspect_process_tree(&store::profile_dir_in(&data_dir), prev.cdp_port);
            if was_embedded || !snap.worker_pids.is_empty() {
                let _ = crate::embedded_browser::close_session(&app, runtime::EMBEDDED_SESSION_ID);
                for pid in snap.worker_pids {
                    unsafe { libc::kill(pid, libc::SIGTERM); }
                }
                let _ = runtime::start_worker(&app, false);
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
        let res = if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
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
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let res = if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
            runtime::gateway_post_json(
                cfg.gateway_port,
                "/v1/ark/keys/update",
                &json!({ "id": id, "label": label, "enabled": enabled }),
                15,
            )?
        } else {
            let mut args = vec!["update".to_string(), "--id".to_string(), id.clone()];
            if let Some(ref l) = label {
                args.push("--label".to_string());
                args.push(l.clone());
            }
            if let Some(en) = enabled {
                args.push("--enabled".to_string());
                args.push(if en { "true" } else { "false" }.to_string());
            }
            runtime::run_node_engine_json(&app, "ark_key_pool.mjs", &args)?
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
        let res = if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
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
        let res = if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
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
        let res = if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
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
        let res = if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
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

// ---------------- 会话、预设库与创作测试台 ----------------

#[tauri::command]
pub(crate) async fn doubao_media_list_conversations(
    app: AppHandle,
    limit: Option<usize>,
    live: Option<bool>,
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let lim = limit.unwrap_or(30).clamp(1, 60);
        let live_flag = if live.unwrap_or(true) { "1" } else { "0" };
        if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
            return runtime::gateway_get_json(
                cfg.gateway_port,
                &format!("/v1/doubao/conversations?limit={lim}&live={live_flag}"),
                30,
            );
        }
        // 离线时直接读本地会话账本
        let data_dir = store::data_dir(&app)?;
        let ledger_path = data_dir.join("doubao_sessions.json");
        let sessions: Value = std::fs::read_to_string(&ledger_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!([]));
        let arr = sessions.as_array().cloned().unwrap_or_default();
        let trimmed: Vec<Value> = arr.into_iter().take(lim).collect();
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
) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        let t = turns.unwrap_or(8).clamp(1, 30);
        if runtime::probe_gateway_health(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let encoded = urlencoding::encode(conversation_id.trim());
        runtime::gateway_get_json(
            cfg.gateway_port,
            &format!("/v1/doubao/conversation?id={encoded}&turns={t}"),
            45,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn doubao_media_list_voices(app: AppHandle) -> Result<Value, String> {
    blocking(move || {
        let cfg = store::load_config(&app)?;
        if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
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
        if runtime::probe_gateway_health(cfg.gateway_port).is_some() {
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
        if runtime::probe_gateway_health(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let res = runtime::gateway_post_json(cfg.gateway_port, "/v1/images/generations", &payload, 210)?;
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
        if runtime::probe_gateway_health(cfg.gateway_port).is_none() {
            runtime::start_gateway(&app)?;
        }
        let res = runtime::gateway_post_json(cfg.gateway_port, "/v1/doubao/continue", &payload, 210)?;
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
        if runtime::probe_gateway_health(cfg.gateway_port).is_none() {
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
        if runtime::probe_gateway_health(cfg.gateway_port).is_none() {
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
        Ok(LogsResponse {
            activity: runtime::list_activity_logs(),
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
            "profile" => store::profile_dir_in(&data_dir).display().to_string(),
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
