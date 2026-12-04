//! Antigravity 账号总览与会话 Token 用量 Tauri 命令入口。

use serde::Deserialize;
use tauri::{AppHandle, Emitter};

use super::models::{
    AntigravityAccountView, AntigravityAccountsSnapshot, AntigravityImportResult,
    AntigravityOAuthSession, AntigravityRefreshStats, AntigravitySettings, AntigravitySwitchResult,
    AntigravityTokenData,
};
use super::token_usage::types::{
    AntigravityRehydrateStatus, AntigravityTokenUsageSettings, ConversationDetailResponse,
    DashboardBundleResponse, DashboardQueryRequest,
};
use super::{oauth, quota, runtime, store, switch, token_usage};

/// 返回 Google 登录的配置来源，不读回任何凭据到页面
#[tauri::command]
pub async fn antigravity_oauth_status() -> Result<super::oauth_client::GoogleOAuthStatus, String> {
    tokio::task::spawn_blocking(super::oauth_client::GoogleOAuthClient::status)
        .await
        .map_err(|_| "读取 Google OAuth 设置失败".to_string())?
}

/// 保存用户自己的 Google OAuth 客户端到本机钥匙串。
#[tauri::command]
pub async fn antigravity_set_oauth_client(
    client_id: String,
    client_secret: String,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        super::oauth_client::GoogleOAuthClient::save(&client_id, &client_secret)
    })
    .await
    .map_err(|_| "保存 Google OAuth 设置失败".to_string())?
}

/// 移除本应用保存的客户端配置，不删除 Google 账号。
#[tauri::command]
pub async fn antigravity_clear_oauth_client() -> Result<(), String> {
    tokio::task::spawn_blocking(super::oauth_client::GoogleOAuthClient::clear)
        .await
        .map_err(|_| "移除 Google OAuth 设置失败".to_string())?
}

// ==================== 账号总览命令 ====================

/// 加载 Antigravity 账号列表、当前激活 ID、设置、操作记录及可导入来源
#[tauri::command]
pub async fn antigravity_accounts_snapshot() -> Result<AntigravityAccountsSnapshot, String> {
    tokio::task::spawn_blocking(|| {
        let (accounts, current_account_id) = store::list_accounts_and_current()?;
        let import_sources = switch::detect_import_sources();
        let settings = store::load_settings();
        let events = store::list_events();
        let data_dir = super::data_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Ok(AntigravityAccountsSnapshot {
            accounts: accounts.into_iter().map(|a| a.to_view()).collect(),
            current_account_id,
            import_sources,
            settings,
            events,
            last_auto_refresh_at: runtime::last_auto_refresh_at(),
            next_auto_refresh_at: runtime::next_auto_refresh_at(),
            data_dir,
        })
    })
    .await
    .map_err(|e| format!("读取 Antigravity 账号列表失败: {e}"))?
}

/// 读取 Antigravity 账号管理设置
#[tauri::command]
pub async fn antigravity_get_settings() -> Result<AntigravitySettings, String> {
    tokio::task::spawn_blocking(store::load_settings)
        .await
        .map_err(|e| format!("读取 Antigravity 设置失败: {e}"))
}

/// 保存 Antigravity 账号管理设置并立即唤醒后台自动刷新调度器
#[tauri::command]
pub async fn antigravity_save_settings(
    app: AppHandle,
    settings: AntigravitySettings,
) -> Result<AntigravitySettings, String> {
    let saved = tokio::task::spawn_blocking(move || {
        let saved = store::save_settings(settings)?;
        let summary = if saved.auto_refresh_enabled {
            format!(
                "已保存设置：自动刷新开启（每 {} 分钟），低配额预警 {}%",
                saved.auto_refresh_interval_mins, saved.low_quota_threshold
            )
        } else {
            "已保存设置：已关闭后台自动刷新".to_string()
        };
        store::append_event("更新设置", summary, "info");
        Ok::<_, String>(saved)
    })
    .await
    .map_err(|e| format!("保存 Antigravity 设置失败: {e}"))??;

    runtime::notify_settings_changed();
    let _ = app.emit(runtime::EVENT_ACCOUNTS_UPDATED, ());
    Ok(saved)
}

/// 清空 Antigravity 操作记录
#[tauri::command]
pub async fn antigravity_clear_events() -> Result<(), String> {
    tokio::task::spawn_blocking(store::clear_events)
        .await
        .map_err(|e| format!("清空操作记录失败: {e}"))?
}

/// 在系统文件管理器中打开数据目录（`target = "usage"` 打开会话数据目录，其余打开账号数据目录）
#[tauri::command]
pub async fn antigravity_open_data_dir(target: Option<String>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let path = if target.as_deref() == Some("usage") {
            let settings = token_usage::get_token_usage_settings()?;
            std::path::PathBuf::from(settings.effective_data_dir)
        } else {
            super::data_dir()?
        };
        store::open_directory(&path)
    })
    .await
    .map_err(|e| format!("打开目录失败: {e}"))?
}

/// 发起 Google OAuth 授权登录
#[tauri::command]
pub async fn antigravity_oauth_start(
    app: AppHandle,
    open_browser: Option<bool>,
) -> Result<AntigravityOAuthSession, String> {
    oauth::start_oauth_session(app, open_browser.unwrap_or(true)).await
}

/// 手动提交 OAuth 回调地址
#[tauri::command]
pub async fn antigravity_oauth_submit_callback(
    app: AppHandle,
    login_id: String,
    callback_url: String,
) -> Result<(), String> {
    oauth::submit_oauth_callback(app, &login_id, &callback_url).await
}

/// 完成 Google OAuth 授权并保存账号（同时自动拉取一次配额）
#[tauri::command]
pub async fn antigravity_oauth_complete(
    login_id: String,
) -> Result<AntigravityAccountView, String> {
    let token_res = oauth::complete_oauth_session(&login_id).await?;
    let refresh_token = token_res
        .refresh_token
        .clone()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| {
            "Google 未返回 refresh_token，请在 Google 账号权限页撤销旧授权后重试".to_string()
        })?;
    let user_info = oauth::get_user_info(&token_res.access_token).await?;
    let token = AntigravityTokenData::new(
        token_res.access_token,
        refresh_token,
        token_res.expires_in,
        Some(user_info.email.clone()),
        None,
        None,
    )
    .with_oauth_metadata(token_res.oauth_client_key, token_res.id_token);

    let email = user_info.email.clone();
    let display_name = user_info.display_name();
    let saved = tokio::task::spawn_blocking(move || {
        let acc = store::upsert_account(email.clone(), display_name, token)?;
        store::append_event(
            "OAuth 添加",
            format!("已通过 Google OAuth 添加账号 {email}"),
            "success",
        );
        Ok::<_, String>(acc)
    })
    .await
    .map_err(|e| format!("保存账号失败: {e}"))??;

    runtime::notify_settings_changed();

    // 最佳努力自动拉取一次最新配额
    let final_account = quota::refresh_single_account(&saved.id, true)
        .await
        .unwrap_or(saved);
    Ok(final_account.to_view())
}

/// 取消当前进行中的 OAuth 授权
#[tauri::command]
pub async fn antigravity_oauth_cancel() -> Result<(), String> {
    oauth::cancel_oauth_session();
    Ok(())
}

/// 使用外部默认浏览器打开指定 http/https 链接（如授权链接或网页验证链接）
#[tauri::command]
pub async fn antigravity_open_url(url: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || oauth::open_external_url(&url))
        .await
        .map_err(|e| format!("打开外部链接失败: {e}"))?
}

/// 从本机 Cockpit Tools (~/.cockpit_tools) 一键只读导入已有 Antigravity 账号
#[tauri::command]
pub async fn antigravity_import_from_cockpit_tools() -> Result<AntigravityImportResult, String> {
    let result = tokio::task::spawn_blocking(|| {
        let (imported, failed) = store::import_accounts_from_cockpit_tools()?;
        store::append_event(
            "Cockpit 同步",
            format!(
                "从 Cockpit Tools 导入 {} 个账号（跳过 {} 条）",
                imported.len(),
                failed.len()
            ),
            if failed.is_empty() {
                "success"
            } else {
                "warning"
            },
        );
        Ok::<_, String>(AntigravityImportResult {
            imported: imported.into_iter().map(|a| a.to_view()).collect(),
            failed,
        })
    })
    .await
    .map_err(|e| format!("从 Cockpit Tools 导入失败: {e}"))??;

    runtime::notify_settings_changed();
    Ok(result)
}

/// 导入本机 Antigravity 客户端当前登录账号
#[tauri::command]
pub async fn antigravity_import_local_client() -> Result<AntigravityAccountView, String> {
    let refresh_token = tokio::task::spawn_blocking(switch::read_local_antigravity_refresh_token)
        .await
        .map_err(|e| format!("读取本机 Antigravity 凭据失败: {e}"))??;
    let view = add_account_by_refresh_token(refresh_token, None, Vec::new(), None).await?;
    let email = view.email.clone();
    let _ = tokio::task::spawn_blocking(move || {
        store::append_event(
            "导入本机账号",
            format!("已导入本机客户端当前账号 {email}"),
            "success",
        );
    })
    .await;
    runtime::notify_settings_changed();
    Ok(view)
}

#[derive(Debug, Deserialize)]
struct ImportJsonEntry {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, alias = "refreshToken")]
    refresh_token: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default, alias = "note", alias = "remark")]
    notes: Option<String>,
}

async fn add_account_by_refresh_token(
    refresh_token: String,
    fallback_name: Option<String>,
    tags: Vec<String>,
    notes: Option<String>,
) -> Result<AntigravityAccountView, String> {
    let token_res = oauth::refresh_access_token(&refresh_token).await?;
    let user_info = oauth::get_user_info(&token_res.access_token).await?;
    let token = AntigravityTokenData::new(
        token_res.access_token,
        token_res
            .refresh_token
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(refresh_token),
        token_res.expires_in,
        Some(user_info.email.clone()),
        None,
        None,
    )
    .with_oauth_metadata(token_res.oauth_client_key, token_res.id_token);

    let email = user_info.email.clone();
    let name = user_info.display_name().or(fallback_name);
    let saved = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let acc = store::upsert_account(email, name, token)?;
        if !tags.is_empty() || notes.is_some() {
            store::update_account_meta(&acc.id, None, notes, (!tags.is_empty()).then_some(tags))
        } else {
            Ok(acc)
        }
    })
    .await
    .map_err(|e| format!("保存账号失败: {e}"))??;

    let final_acc = quota::refresh_single_account(&saved.id, true)
        .await
        .unwrap_or(saved);
    Ok(final_acc.to_view())
}

/// 批量导入 Refresh Token、JSON 对象/数组或 `----` 分隔文本
#[tauri::command]
pub async fn antigravity_import_tokens_or_json(
    input: String,
) -> Result<AntigravityImportResult, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("请输入 Refresh Token 或 JSON 内容".to_string());
    }

    let mut entries: Vec<ImportJsonEntry> = Vec::new();
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(arr) = serde_json::from_str::<Vec<ImportJsonEntry>>(trimmed) {
            entries = arr;
        } else if let Ok(single) = serde_json::from_str::<ImportJsonEntry>(trimmed) {
            entries.push(single);
        } else {
            return Err("JSON 格式无法识别，请提供包含 refresh_token 的对象或数组".to_string());
        }
    } else {
        for raw_line in trimmed.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if line.contains("----") {
                let parts: Vec<&str> = line.split("----").map(str::trim).collect();
                let rt = parts
                    .iter()
                    .rev()
                    .find(|p| p.starts_with("1//"))
                    .map(|s| (*s).to_string());
                entries.push(ImportJsonEntry {
                    email: parts.first().map(|s| (*s).to_string()),
                    name: None,
                    refresh_token: rt,
                    tags: Vec::new(),
                    notes: None,
                });
            } else {
                entries.push(ImportJsonEntry {
                    email: None,
                    name: None,
                    refresh_token: Some(line.to_string()),
                    tags: Vec::new(),
                    notes: None,
                });
            }
        }
    }

    let mut imported = Vec::new();
    let mut failed = Vec::new();
    for (idx, entry) in entries.into_iter().enumerate() {
        let label = entry
            .email
            .clone()
            .unwrap_or_else(|| format!("第 {} 条", idx + 1));
        let Some(rt) = entry
            .refresh_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            failed.push(format!("{label}: 缺少 refresh_token"));
            continue;
        };
        match add_account_by_refresh_token(rt, entry.name, entry.tags, entry.notes).await {
            Ok(view) => imported.push(view),
            Err(err) => failed.push(format!("{label}: {err}")),
        }
    }

    if imported.is_empty() && !failed.is_empty() {
        return Err(failed.join("；"));
    }

    let ok_count = imported.len();
    let fail_count = failed.len();
    let _ = tokio::task::spawn_blocking(move || {
        store::append_event(
            "批量导入",
            format!("Token/JSON 导入完成：成功 {ok_count} 个，失败 {fail_count} 条"),
            if fail_count == 0 {
                "success"
            } else {
                "warning"
            },
        );
    })
    .await;
    runtime::notify_settings_changed();

    Ok(AntigravityImportResult { imported, failed })
}

/// 刷新单个账号配额
#[tauri::command]
pub async fn antigravity_refresh_account_quota(
    account_id: String,
) -> Result<AntigravityAccountView, String> {
    let updated = quota::refresh_single_account(&account_id, true).await?;
    let email = updated.email.clone();
    let _ = tokio::task::spawn_blocking(move || {
        store::append_event("探测配额", format!("已刷新账号 {email} 配额"), "info");
    })
    .await;
    Ok(updated.to_view())
}

/// 并发刷新全部账号配额
#[tauri::command]
pub async fn antigravity_refresh_all_quotas() -> Result<AntigravityRefreshStats, String> {
    let stats = quota::refresh_all_accounts().await?;
    let ok_count = stats.success;
    let fail_count = stats.failed;
    let _ = tokio::task::spawn_blocking(move || {
        store::append_event(
            "全量探测",
            format!("手动刷新全部配额：成功 {ok_count} 个，失败 {fail_count} 个"),
            if fail_count == 0 {
                "success"
            } else {
                "warning"
            },
        );
    })
    .await;
    Ok(stats)
}

/// 一键切号（可选重启 Antigravity 客户端）
#[tauri::command]
pub async fn antigravity_switch_account(
    account_id: String,
    restart_app: Option<bool>,
) -> Result<AntigravitySwitchResult, String> {
    let restart = match restart_app {
        Some(v) => v,
        None => tokio::task::spawn_blocking(|| store::load_settings().restart_app_on_switch)
            .await
            .unwrap_or(true),
    };
    let result = switch::switch_account(account_id, restart).await?;
    let email = result.account.email.clone();
    let restarted = result.restarted;
    let _ = tokio::task::spawn_blocking(move || {
        store::append_event(
            "切换账号",
            if restarted {
                format!("已切换至 {email} 并重启 Antigravity")
            } else {
                format!("已将 {email} 凭据写入本机客户端")
            },
            "success",
        );
    })
    .await;
    Ok(result)
}

/// 启动本机 Antigravity 客户端
#[tauri::command]
pub async fn antigravity_launch_app() -> Result<(), String> {
    tokio::task::spawn_blocking(switch::launch_antigravity_app)
        .await
        .map_err(|e| format!("启动 Antigravity 失败: {e}"))?
}

/// 更新账号名称、备注或标签
#[tauri::command]
pub async fn antigravity_update_account_meta(
    account_id: String,
    name: Option<String>,
    notes: Option<String>,
    tags: Option<Vec<String>>,
) -> Result<AntigravityAccountView, String> {
    tokio::task::spawn_blocking(move || {
        let updated = store::update_account_meta(&account_id, name, notes, tags)?;
        store::append_event(
            "编辑账号",
            format!("已更新账号 {} 资料", updated.email),
            "info",
        );
        Ok(updated.to_view())
    })
    .await
    .map_err(|e| format!("更新账号信息失败: {e}"))?
}

/// 删除一个或多个账号
#[tauri::command]
pub async fn antigravity_delete_accounts(account_ids: Vec<String>) -> Result<(), String> {
    let count = account_ids.len();
    tokio::task::spawn_blocking(move || {
        store::delete_accounts(&account_ids)?;
        store::append_event(
            "移除账号",
            format!("已从本地列表移除 {count} 个账号"),
            "warning",
        );
        Ok::<_, String>(())
    })
    .await
    .map_err(|e| format!("删除账号失败: {e}"))??;
    runtime::notify_settings_changed();
    Ok(())
}

/// 导出指定账号（空数组导出全部）为 JSON 字符串
#[tauri::command]
pub async fn antigravity_export_accounts(account_ids: Vec<String>) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let json = store::export_accounts_json(&account_ids)?;
        store::append_event("导出账号", "已导出 Antigravity 账号 JSON 备份", "info");
        Ok(json)
    })
    .await
    .map_err(|e| format!("导出账号失败: {e}"))?
}

// ==================== 会话 Token 用量命令 ====================

/// 快速查询已扫描的内存快照（无锁读路径）
#[tauri::command]
pub async fn antigravity_query_token_usage(
    query: Option<DashboardQueryRequest>,
) -> Result<DashboardBundleResponse, String> {
    tokio::task::spawn_blocking(move || token_usage::query_token_usage(query))
        .await
        .map_err(|e| format!("查询 Antigravity 会话用量失败: {e}"))?
}

/// 增量 WAL 感知同步（rebuild=false）或全量重扫（rebuild=true）
#[tauri::command]
pub async fn antigravity_sync_token_usage(
    rebuild: Option<bool>,
    query: Option<DashboardQueryRequest>,
) -> Result<DashboardBundleResponse, String> {
    tokio::task::spawn_blocking(move || {
        token_usage::sync_token_usage(rebuild.unwrap_or(false), query)
    })
    .await
    .map_err(|e| format!("扫描 Antigravity 会话用量失败: {e}"))?
}

/// 按需读取单个会话的逐轮明细与上下文执行审计
#[tauri::command]
pub async fn antigravity_get_conversation_token_detail(
    conversation_id: String,
) -> Result<ConversationDetailResponse, String> {
    tokio::task::spawn_blocking(move || token_usage::get_conversation_detail(&conversation_id))
        .await
        .map_err(|e| format!("读取会话详情失败: {e}"))?
}

/// 获取会话用量数据目录与 Rehydration Hook 设置
#[tauri::command]
pub async fn antigravity_get_token_usage_settings() -> Result<AntigravityTokenUsageSettings, String>
{
    tokio::task::spawn_blocking(token_usage::get_token_usage_settings)
        .await
        .map_err(|e| format!("读取会话用量设置失败: {e}"))?
}

/// 切换自定义会话数据目录（null 恢复默认 ~/.gemini/antigravity）
#[tauri::command]
pub async fn antigravity_set_token_usage_data_dir(
    custom_dir: Option<String>,
    query: Option<DashboardQueryRequest>,
) -> Result<DashboardBundleResponse, String> {
    tokio::task::spawn_blocking(move || token_usage::set_custom_data_dir(custom_dir, query))
        .await
        .map_err(|e| format!("切换会话数据目录失败: {e}"))?
}

/// 启用或关闭压缩后上下文恢复钩子（PreInvocation Hook）
#[tauri::command]
pub async fn antigravity_set_rehydrate_enabled(
    enabled: bool,
) -> Result<AntigravityRehydrateStatus, String> {
    tokio::task::spawn_blocking(move || token_usage::toggle_rehydrate_hook(enabled))
        .await
        .map_err(|e| format!("切换上下文恢复钩子失败: {e}"))?
}
