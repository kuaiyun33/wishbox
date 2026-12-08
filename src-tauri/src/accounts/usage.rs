use super::*;

/// 后台自动探测整轮无实质变化时，允许落盘刷新 `last_probe_at` 的心跳间隔（秒）
pub(crate) const AUTO_PROBE_HEARTBEAT_SECS: u64 = 600;

/// 后台自动批量探测结果摘要
#[derive(Debug, Default)]
pub(crate) struct AutoProbeBatchOutcome {
    /// 本轮是否实际执行了 `store.json` 写盘
    pub(crate) persisted: bool,
    /// 本轮是否有账号发生实质额度或状态变化
    pub(crate) changed: bool,
    /// 是否清除了内存态运行时冷却
    pub(crate) runtime_cooldown_cleared: bool,
    /// 实际参与探测的账号结果：`(profile_id, succeeded_2xx)`
    pub(crate) outcomes: Vec<(String, bool)>,
}

struct AuthSnapshotUpdate {
    summary: AuthSummary,
    encrypted_auth_json: SecretEnvelope,
    updated_at: Option<String>,
    from_current_auth: bool,
    refreshed_at: Option<String>,
}

enum OAuthProbePayload {
    SkippedCurrentExpired {
        now: String,
        message: String,
    },
    TokenRefreshFailed {
        now: String,
        error: String,
        message: String,
        relogin_required: bool,
    },
    Http {
        status: u16,
        retry_after_hdr: Option<String>,
        raw_bytes: Option<Vec<u8>>,
        json_body: Option<Value>,
        now: String,
        now_epoch_ms: i64,
        query_started_ms: i64,
    },
    NetworkError {
        now: String,
        error: String,
    },
}

struct PendingAutoProbe {
    profile_id: String,
    snapshot_encrypted_auth_json: SecretEnvelope,
    auth_update: Option<AuthSnapshotUpdate>,
    payload: OAuthProbePayload,
}

/// 判断 HTTP 探测状态码是否成功（仅 2xx 视为成功）
pub(crate) fn is_probe_http_success(status: u16) -> bool {
    (200..300).contains(&status)
}

/// 根据 HTTP 探测状态码返回事件级别（2xx 为 `info`，非 2xx 为 `warn`）
pub(crate) fn probe_http_event_level(status: u16) -> &'static str {
    if is_probe_http_success(status) {
        "info"
    } else {
        "warn"
    }
}

/// 构造带账号别名或脱敏标识的日志前缀标签
pub(crate) fn format_profile_tag(profile: &AccountProfile) -> String {
    let alias = profile.alias.trim();
    if !alias.is_empty() {
        return alias.to_string();
    }
    if let Some(email) = profile
        .summary
        .email
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if let Some((local, domain)) = email.split_once('@') {
            let prefix: String = local.chars().take(2).collect();
            return format!("{prefix}***@{domain}");
        }
        return email.to_string();
    }
    profile.id.chars().take(8).collect()
}

/// 对比探测前后的 `UsageStats` 实质字段（排除纯时间戳 `last_probe_at`）
pub(crate) fn usage_materially_changed(before: &UsageStats, after: &UsageStats) -> bool {
    let mut left = before.clone();
    let mut right = after.clone();
    left.last_probe_at = None;
    right.last_probe_at = None;
    left != right
}

/// 对比探测前后的账号实质状态（排除 `last_probe_at` 与 `updated_at`）
pub(crate) fn profile_probe_materially_changed(
    before: &AccountProfile,
    after: &AccountProfile,
) -> bool {
    usage_materially_changed(&before.usage, &after.usage)
        || before.summary != after.summary
        || before.quota_rule != after.quota_rule
        || before.cooldown_until != after.cooldown_until
        || before.route_health != after.route_health
        || before.encrypted_auth_json != after.encrypted_auth_json
}

fn was_probe_unhealthy(usage: &UsageStats) -> bool {
    if usage
        .last_error
        .as_deref()
        .is_some_and(|err| !err.trim().is_empty())
    {
        return true;
    }
    match usage.last_probe_status.as_deref() {
        None => false,
        Some(status) => status
            .parse::<u16>()
            .map(|code| !is_probe_http_success(code))
            .unwrap_or(true),
    }
}

fn apply_auth_update(
    profile: &mut AccountProfile,
    update: AuthSnapshotUpdate,
    tag: &str,
    events: &mut Vec<(&'static str, String)>,
    auth_cooldown_clears: &mut Vec<String>,
) {
    profile.summary = update.summary;
    profile.encrypted_auth_json = update.encrypted_auth_json;
    if let Some(updated_at) = update.updated_at {
        profile.updated_at = updated_at;
    }
    if update.from_current_auth {
        events.push((
            "info",
            format!("[{tag}] 已从当前 Codex auth.json 同步账号 token 快照"),
        ));
    } else {
        profile.usage.last_token_refresh_at = update.refreshed_at;
        profile.usage.last_token_refresh_status = Some("ok".to_string());
        profile.usage.last_token_refresh_error = None;
        auth_cooldown_clears.push(profile.id.clone());
    }
}

/// 将单次 OAuth HTTP 探测结果应用到账号模型，返回是否确认额度可用（仅 2xx 有效）
pub(crate) fn apply_oauth_http_probe_to_profile(
    profile: &mut AccountProfile,
    status: u16,
    retry_after_hdr: Option<&str>,
    raw_bytes: Option<&[u8]>,
    json_body: Option<&Value>,
    now: String,
    now_epoch_ms: i64,
) -> bool {
    profile.usage.last_probe_at = Some(now);
    profile.usage.last_probe_status = Some(status.to_string());
    if is_probe_http_success(status) {
        profile.usage.last_error = None;
        if let Some(body) = json_body {
            apply_usage_probe_body(profile, body);
        } else {
            profile.usage.reset_lowest_remaining_percent = None;
        }
        let included_usable =
            crate::codex_service::routing::profile_quota_confirms_usable(profile, now_epoch_ms);
        let cooldown_expired = profile
            .cooldown_until
            .as_deref()
            .and_then(parse_time)
            .is_some_and(|dt| dt <= Utc::now());
        let is_temp_network_cooldown =
            profile.route_health.cooldown_reason.as_deref() == Some("temporary_network");
        // 对齐 cockpit-tools `clear_native_quota_cooldown_after_refresh`：
        // 额度探测确认可用时自动解除持久化与运行时冷却；到期或临时网络冷却也顺带清理。
        if included_usable || cooldown_expired || is_temp_network_cooldown {
            profile.cooldown_until = None;
            profile.route_health.cooldown_reason = None;
            profile.route_health.consecutive_failures = 0;
            profile.route_health.last_error = None;
        }
        return included_usable;
    }

    // 非 2xx 响应必须保留明确错误，避免清空 last_error 掩盖 401/403/5xx 故障
    profile.usage.last_error = Some(format!("HTTP {status}"));
    if let Some(body) = json_body {
        // 仅当 429 等响应包含明确窗口信息时才解析，避免用错误 JSON 覆写已有额度摘要
        if !detect_usage_limits(body).is_empty() {
            apply_usage_probe_body(profile, body);
        }
    }
    profile.usage.reset_lowest_remaining_percent = None;
    if status == 429 {
        // 优先尊重上游 Retry-After / resets_at / resets_in_seconds；
        // 避免探测接口偶发 429 直接把账号硬锁 180 分钟且跳过后续自动探测。
        let opts = crate::codex_service::gateway::classify_upstream_failure_cooldown(
            status,
            retry_after_hdr,
            raw_bytes.unwrap_or(&[]),
            now_epoch_ms,
        );
        let default_probe_cooldown_ms =
            i64::from(profile.quota_rule.cooldown_minutes.min(5).max(1)) * 60_000;
        let wait_ms = opts
            .retry_after_ms
            .unwrap_or(default_probe_cooldown_ms)
            .max(10_000);
        let cooldown = Utc::now() + chrono::Duration::milliseconds(wait_ms);
        profile.cooldown_until = Some(cooldown.to_rfc3339());
        profile.route_health.cooldown_reason = Some("rate_limited".to_string());
        profile.usage.estimated_reset_at = Some(cooldown.to_rfc3339());
    }
    false
}

/// 在不持有 `STORE_IO_MUTEX` 的前提下完成 token 预检与远端 usage HTTP 请求
async fn fetch_oauth_probe(
    app: &AppHandle,
    client: &reqwest::Client,
    snapshot_store: &mut AppStore,
    idx: usize,
    key: &[u8; 32],
    initial_auth_json: String,
    propagate_sync_error: bool,
) -> Result<(Option<AuthSnapshotUpdate>, OAuthProbePayload), String> {
    let mut auth_json = initial_auth_json;
    let mut auth_update: Option<AuthSnapshotUpdate> = None;
    let profile_id = snapshot_store.profiles[idx].id.clone();

    if should_refresh_access_token(snapshot_store.profiles[idx].summary.access_token_exp, 0) {
        let is_current_profile =
            snapshot_store.settings.current_profile_id.as_deref() == Some(profile_id.as_str());
        if is_current_profile {
            let before_auth_json = auth_json.clone();
            let synced = sync_current_auth_into_profile(app, snapshot_store, idx, key);
            match synced {
                Ok(Some(current_auth_json)) => {
                    if current_auth_json != before_auth_json {
                        auth_update = Some(AuthSnapshotUpdate {
                            summary: snapshot_store.profiles[idx].summary.clone(),
                            encrypted_auth_json: snapshot_store.profiles[idx]
                                .encrypted_auth_json
                                .clone(),
                            updated_at: Some(snapshot_store.profiles[idx].updated_at.clone()),
                            from_current_auth: true,
                            refreshed_at: None,
                        });
                    }
                    auth_json = current_auth_json;
                }
                Ok(None) => {}
                Err(error) if propagate_sync_error => return Err(error),
                Err(_) => {}
            }

            if should_refresh_access_token(snapshot_store.profiles[idx].summary.access_token_exp, 0)
            {
                let message = "当前全局账号 access token 已过期；切换器不会自动刷新当前正在使用的账号 token，请让 Codex 自行刷新或重新登录后重新导入当前 auth.json".to_string();
                return Ok((
                    auth_update,
                    OAuthProbePayload::SkippedCurrentExpired {
                        now: now_string(),
                        message,
                    },
                ));
            }
        } else {
            auth_json = match refresh_auth_json_with_client(client, &auth_json).await {
                Ok(updated) => updated,
                Err(error) => {
                    let message = format!("账号 token 已过期且刷新失败：{error}");
                    let relogin_required = refresh_error_requires_relogin(&error);
                    return Ok((
                        auth_update,
                        OAuthProbePayload::TokenRefreshFailed {
                            now: now_string(),
                            error,
                            message,
                            relogin_required,
                        },
                    ));
                }
            };
            let summary = summarize_auth(&auth_json)?;
            let encrypted_auth_json = encrypt_secret(auth_json.as_bytes(), key)?;
            auth_update = Some(AuthSnapshotUpdate {
                summary,
                encrypted_auth_json,
                updated_at: None,
                from_current_auth: false,
                refreshed_at: Some(now_string()),
            });
        }
    }

    let auth: Value = serde_json::from_str(&auth_json).map_err(display_err)?;
    let access_token = auth
        .pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "auth.json 中没有 access_token，无法探测 usage".to_string())?;

    let query_started_ms = crate::codex_service::store::now_ms();
    let response = codex_usage_request(client, access_token).send().await;
    let now = now_string();
    let now_epoch_ms = crate::codex_service::store::now_ms();

    let payload = match response {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let retry_after_hdr = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let raw_bytes = resp.bytes().await.ok().map(|bytes| bytes.to_vec());
            let json_body = raw_bytes
                .as_deref()
                .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok());
            OAuthProbePayload::Http {
                status,
                retry_after_hdr,
                raw_bytes,
                json_body,
                now,
                now_epoch_ms,
                query_started_ms,
            }
        }
        Err(err) => OAuthProbePayload::NetworkError {
            now,
            error: err.to_string(),
        },
    };
    Ok((auth_update, payload))
}

fn codex_usage_request(client: &reqwest::Client, access_token: &str) -> reqwest::RequestBuilder {
    client
        .get(CHATGPT_USAGE_URL)
        .bearer_auth(access_token)
        .header("x-openai-codex-luna-reserve", "1")
}

/// 重置前只接受成功且可解析的实时额度读取
async fn read_reset_usage(client: &reqwest::Client, access_token: &str) -> Result<Value, String> {
    let response = codex_usage_request(client, access_token)
        .send()
        .await
        .map_err(display_err)?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    response.json().await.map_err(display_err)
}

/// 后台自动探测批量路径：先不持锁逐个拉取远端额度，整轮结束后最多合并写盘 1 次
pub(crate) async fn probe_usage_batch_auto(
    app: AppHandle,
    profile_ids: Vec<String>,
    heartbeat_due: bool,
) -> Result<AutoProbeBatchOutcome, String> {
    if profile_ids.is_empty() {
        return Ok(AutoProbeBatchOutcome::default());
    }
    let Some(_refresh_guard) = runtime::begin_profile_refresh() else {
        return Ok(AutoProbeBatchOutcome::default());
    };
    let mut snapshot = load_store(&app)?;
    let key = load_master_key(&app)?;
    let client = build_probe_client(&snapshot.settings.probe_proxy)?;

    let mut pending = Vec::new();
    let mut outcomes = Vec::new();

    for profile_id in profile_ids {
        let Some(idx) = snapshot
            .profiles
            .iter()
            .position(|profile| profile.id == profile_id)
        else {
            continue;
        };
        if !snapshot.profiles[idx].enabled || snapshot.profiles[idx].api_config.is_some() {
            continue;
        }
        let snapshot_encrypted_auth_json = snapshot.profiles[idx].encrypted_auth_json.clone();
        let auth_json = match decrypt_secret(&snapshot_encrypted_auth_json, &key)
            .and_then(|bytes| String::from_utf8(bytes).map_err(|err| err.to_string()))
        {
            Ok(text) => text,
            Err(_) => {
                outcomes.push((profile_id, false));
                continue;
            }
        };
        match fetch_oauth_probe(&app, &client, &mut snapshot, idx, &key, auth_json, false).await {
            Ok((auth_update, payload)) => {
                let succeeded = matches!(
                    &payload,
                    OAuthProbePayload::Http { status, .. } if is_probe_http_success(*status)
                );
                outcomes.push((profile_id.clone(), succeeded));
                pending.push(PendingAutoProbe {
                    profile_id,
                    snapshot_encrypted_auth_json,
                    auth_update,
                    payload,
                });
            }
            Err(_) => {
                outcomes.push((profile_id, false));
            }
        }
    }

    if pending.is_empty() {
        return Ok(AutoProbeBatchOutcome {
            persisted: false,
            changed: false,
            runtime_cooldown_cleared: false,
            outcomes,
        });
    }

    let (persisted, changed, cooldown_clears, auth_cooldown_clears) =
        mutate_store_if_changed_with_trigger(&app, "auto_probe_batch", |store| {
            let mut any_material_change = false;
            let mut applied_any = false;
            let mut events_to_push: Vec<(&'static str, String)> = Vec::new();
            let mut cooldown_clears: Vec<(String, i64, bool)> = Vec::new();
            let mut auth_cooldown_clears: Vec<String> = Vec::new();

            for item in pending {
                let Some(profile) = store
                    .profiles
                    .iter_mut()
                    .find(|profile| profile.id == item.profile_id)
                else {
                    continue;
                };
                // 探测期间若账号凭据已被重新授权或替换，跳过旧快照结果避免覆盖新凭据
                if profile.encrypted_auth_json != item.snapshot_encrypted_auth_json {
                    continue;
                }
                applied_any = true;
                let before = profile.clone();
                let was_unhealthy = was_probe_unhealthy(&before.usage);
                let tag = format_profile_tag(profile);

                if let Some(auth_update) = item.auth_update {
                    apply_auth_update(
                        profile,
                        auth_update,
                        &tag,
                        &mut events_to_push,
                        &mut auth_cooldown_clears,
                    );
                }

                match item.payload {
                    OAuthProbePayload::SkippedCurrentExpired { now, message } => {
                        profile.usage.last_token_refresh_at = Some(now);
                        profile.usage.last_token_refresh_status =
                            Some("skipped_current".to_string());
                        profile.usage.last_token_refresh_error = Some(message.clone());
                        events_to_push.push(("warn", format!("[{tag}] {message}")));
                    }
                    OAuthProbePayload::TokenRefreshFailed {
                        now,
                        error,
                        message,
                        relogin_required,
                    } => {
                        profile.usage.last_token_refresh_at = Some(now);
                        profile.usage.last_token_refresh_status = Some(
                            if relogin_required {
                                "relogin_required"
                            } else {
                                "error"
                            }
                            .to_string(),
                        );
                        profile.usage.last_token_refresh_error = Some(error);
                        profile.usage.last_error = Some(message.clone());
                        events_to_push.push(("warn", format!("[{tag}] {message}")));
                    }
                    OAuthProbePayload::Http {
                        status,
                        retry_after_hdr,
                        raw_bytes,
                        json_body,
                        now,
                        now_epoch_ms,
                        query_started_ms,
                    } => {
                        let included_usable = apply_oauth_http_probe_to_profile(
                            profile,
                            status,
                            retry_after_hdr.as_deref(),
                            raw_bytes.as_deref(),
                            json_body.as_ref(),
                            now,
                            now_epoch_ms,
                        );
                        if is_probe_http_success(status) {
                            cooldown_clears.push((
                                profile.id.clone(),
                                query_started_ms,
                                included_usable,
                            ));
                            // 常规 2xx 不写入 store.events；仅在从异常恢复时记录一条 info
                            if was_unhealthy {
                                events_to_push.push((
                                    "info",
                                    format!("[{tag}] 额度探测已恢复，HTTP {status}"),
                                ));
                            }
                        } else {
                            events_to_push.push((
                                probe_http_event_level(status),
                                format!("[{tag}] 额度探测失败，HTTP {status}"),
                            ));
                        }
                    }
                    OAuthProbePayload::NetworkError { now, error } => {
                        profile.usage.last_probe_at = Some(now);
                        profile.usage.last_probe_status = Some("network_error".to_string());
                        profile.usage.last_error = Some(error);
                        profile.usage.reset_lowest_remaining_percent = None;
                        events_to_push
                            .push(("warn", format!("[{tag}] 额度探测失败，已回退到本地估算")));
                    }
                }

                if profile_probe_materially_changed(&before, profile) {
                    any_material_change = true;
                }
            }

            let has_events = !events_to_push.is_empty();
            for (level, message) in events_to_push {
                push_event(store, level, &message);
            }
            let should_write = any_material_change || has_events || (heartbeat_due && applied_any);
            Ok((
                (
                    should_write,
                    any_material_change,
                    cooldown_clears,
                    auth_cooldown_clears,
                ),
                should_write,
            ))
        })?;

    let mut runtime_cooldown_cleared = false;
    for id in auth_cooldown_clears {
        if crate::codex_service::routing::clear_auth_cooldown(&id) {
            runtime_cooldown_cleared = true;
        }
    }
    for (id, query_started_ms, included_usable) in cooldown_clears {
        if crate::codex_service::routing::clear_cooldown_after_quota_refresh(
            &id,
            query_started_ms,
            included_usable,
        ) {
            runtime_cooldown_cleared = true;
        }
    }

    Ok(AutoProbeBatchOutcome {
        persisted,
        changed,
        runtime_cooldown_cleared,
        outcomes,
    })
}

pub(crate) async fn probe_usage(
    app: AppHandle,
    profile_id: String,
) -> Result<UsageProbeResult, String> {
    let Some(_refresh_guard) = runtime::begin_profile_refresh() else {
        return Ok(UsageProbeResult {
            profile_id,
            status: "skipped_sync".to_string(),
            http_status: None,
            raw_json: None,
            message: "账号同步进行中，已跳过本次额度探测".to_string(),
        });
    };
    let mut snapshot = load_store(&app)?;
    let key = load_master_key(&app)?;
    let idx = snapshot
        .profiles
        .iter()
        .position(|p| p.id == profile_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    let snapshot_encrypted_auth_json = snapshot.profiles[idx].encrypted_auth_json.clone();
    let tag = format_profile_tag(&snapshot.profiles[idx]);
    let auth_json = String::from_utf8(decrypt_secret(&snapshot_encrypted_auth_json, &key)?)
        .map_err(|e| e.to_string())?;
    let client = build_probe_client(&snapshot.settings.probe_proxy)?;

    if let Some(api_config) = snapshot.profiles[idx].api_config.clone() {
        let auth: Value = serde_json::from_str(&auth_json).map_err(display_err)?;
        let api_key = auth
            .get("OPENAI_API_KEY")
            .and_then(Value::as_str)
            .ok_or_else(|| "API Provider 缺少 OPENAI_API_KEY".to_string())?;
        let response = client
            .get(format!("{}/models", api_config.base_url))
            .bearer_auth(api_key)
            .send()
            .await;
        let now = now_string();
        return match response {
            Ok(response) => {
                let status = response.status().as_u16();
                let ok = is_probe_http_success(status);
                let body = response.json::<Value>().await.ok();
                mutate_store_with_trigger(&app, "api_probe_usage", |store| {
                    if let Some(profile) = store.profiles.iter_mut().find(|p| p.id == profile_id) {
                        profile.usage.reset_lowest_remaining_percent = None;
                        profile.usage.last_probe_at = Some(now);
                        profile.usage.last_probe_status = Some(status.to_string());
                        profile.usage.last_error = (!ok).then(|| format!("API HTTP {status}"));
                        if ok {
                            profile.cooldown_until = None;
                            profile.route_health.cooldown_reason = None;
                            profile.route_health.consecutive_failures = 0;
                            profile.route_health.last_error = None;
                        }
                    }
                    Ok(())
                })?;
                if ok {
                    crate::codex_service::routing::clear_auth_cooldown(&profile_id);
                }
                let _ = app.emit("codex-service://updated", ());
                Ok(UsageProbeResult {
                    profile_id,
                    status: if ok { "ok" } else { "http_error" }.to_string(),
                    http_status: Some(status),
                    raw_json: body,
                    message: if ok {
                        "API Provider 连接正常".to_string()
                    } else {
                        "API Provider 连接失败".to_string()
                    },
                })
            }
            Err(error) => {
                let err_text = error.to_string();
                mutate_store_with_trigger(&app, "api_probe_usage", |store| {
                    if let Some(profile) = store.profiles.iter_mut().find(|p| p.id == profile_id) {
                        profile.usage.reset_lowest_remaining_percent = None;
                        profile.usage.last_probe_at = Some(now);
                        profile.usage.last_probe_status = Some("network_error".to_string());
                        profile.usage.last_error = Some(err_text.clone());
                    }
                    Ok(())
                })?;
                Ok(UsageProbeResult {
                    profile_id,
                    status: "network_error".to_string(),
                    http_status: None,
                    raw_json: None,
                    message: format!("API Provider 连接失败: {error}"),
                })
            }
        };
    }

    let (auth_update, payload) =
        fetch_oauth_probe(&app, &client, &mut snapshot, idx, &key, auth_json, true).await?;

    match payload {
        OAuthProbePayload::SkippedCurrentExpired { now, message } => {
            mutate_store_with_trigger(&app, "manual_probe_token_expired", |store| {
                let mut events = Vec::new();
                let mut auth_clears = Vec::new();
                if let Some(profile) = store.profiles.iter_mut().find(|p| p.id == profile_id) {
                    if profile.encrypted_auth_json == snapshot_encrypted_auth_json {
                        if let Some(update) = auth_update {
                            apply_auth_update(profile, update, &tag, &mut events, &mut auth_clears);
                        }
                        profile.usage.last_token_refresh_at = Some(now);
                        profile.usage.last_token_refresh_status =
                            Some("skipped_current".to_string());
                        profile.usage.last_token_refresh_error = Some(message.clone());
                    }
                }
                for (level, text) in events {
                    push_event(store, level, &text);
                }
                push_event(store, "warn", &format!("[{tag}] {message}"));
                Ok(())
            })?;
            Err(message)
        }
        OAuthProbePayload::TokenRefreshFailed {
            now,
            error,
            message,
            relogin_required,
        } => {
            mutate_store_with_trigger(&app, "manual_probe_token_refresh_failed", |store| {
                if let Some(profile) = store.profiles.iter_mut().find(|p| p.id == profile_id) {
                    if profile.encrypted_auth_json == snapshot_encrypted_auth_json {
                        profile.usage.last_token_refresh_at = Some(now);
                        profile.usage.last_token_refresh_status = Some(
                            if relogin_required {
                                "relogin_required"
                            } else {
                                "error"
                            }
                            .to_string(),
                        );
                        profile.usage.last_token_refresh_error = Some(error);
                        profile.usage.last_error = Some(message.clone());
                    }
                }
                push_event(store, "warn", &format!("[{tag}] {message}"));
                Ok(())
            })?;
            Err(message)
        }
        OAuthProbePayload::Http {
            status,
            retry_after_hdr,
            raw_bytes,
            json_body,
            now,
            now_epoch_ms,
            query_started_ms,
        } => {
            let is_success = is_probe_http_success(status);
            let (included_usable, auth_clears) =
                mutate_store_with_trigger(&app, "manual_probe_usage", |store| {
                    let mut included_usable = false;
                    let mut events = Vec::new();
                    let mut auth_clears = Vec::new();
                    if let Some(profile) = store.profiles.iter_mut().find(|p| p.id == profile_id) {
                        if profile.encrypted_auth_json == snapshot_encrypted_auth_json {
                            if let Some(update) = auth_update {
                                apply_auth_update(
                                    profile,
                                    update,
                                    &tag,
                                    &mut events,
                                    &mut auth_clears,
                                );
                            }
                            included_usable = apply_oauth_http_probe_to_profile(
                                profile,
                                status,
                                retry_after_hdr.as_deref(),
                                raw_bytes.as_deref(),
                                json_body.as_ref(),
                                now,
                                now_epoch_ms,
                            );
                        }
                    }
                    for (level, text) in events {
                        push_event(store, level, &text);
                    }
                    let event_message = if is_success {
                        format!("[{tag}] 额度探测完成，HTTP {status}")
                    } else {
                        format!("[{tag}] 额度探测失败，HTTP {status}")
                    };
                    push_event(store, probe_http_event_level(status), &event_message);
                    Ok((included_usable, auth_clears))
                })?;
            for id in auth_clears {
                crate::codex_service::routing::clear_auth_cooldown(&id);
            }
            if is_success {
                runtime::clear_probe_backoff(&profile_id);
                crate::codex_service::routing::clear_cooldown_after_quota_refresh(
                    &profile_id,
                    query_started_ms,
                    included_usable,
                );
            }
            let _ = app.emit("codex-service://updated", ());
            Ok(UsageProbeResult {
                profile_id,
                status: if is_success { "ok" } else { "http_error" }.to_string(),
                http_status: Some(status),
                raw_json: json_body,
                message: if is_success {
                    "已完成 usage 探测；若返回结构为空，将继续使用本地估算".to_string()
                } else {
                    format!("usage 探测失败，HTTP {status}")
                },
            })
        }
        OAuthProbePayload::NetworkError { now, error } => {
            let auth_clears = mutate_store_with_trigger(&app, "manual_probe_usage", |store| {
                let mut events = Vec::new();
                let mut auth_clears = Vec::new();
                if let Some(profile) = store.profiles.iter_mut().find(|p| p.id == profile_id) {
                    if profile.encrypted_auth_json == snapshot_encrypted_auth_json {
                        if let Some(update) = auth_update {
                            apply_auth_update(profile, update, &tag, &mut events, &mut auth_clears);
                        }
                        profile.usage.last_probe_at = Some(now);
                        profile.usage.last_probe_status = Some("network_error".to_string());
                        profile.usage.last_error = Some(error);
                        profile.usage.reset_lowest_remaining_percent = None;
                    }
                }
                for (level, text) in events {
                    push_event(store, level, &text);
                }
                push_event(
                    store,
                    "warn",
                    &format!("[{tag}] 额度探测失败，已回退到本地估算"),
                );
                Ok(auth_clears)
            })?;
            for id in auth_clears {
                crate::codex_service::routing::clear_auth_cooldown(&id);
            }
            Ok(UsageProbeResult {
                profile_id,
                status: "network_error".to_string(),
                http_status: None,
                raw_json: None,
                message: "usage 接口探测失败，已记录为本地估算状态".to_string(),
            })
        }
    }
}

/// 实时校验重置券和剩余额度；预检未通过绝不发出消耗请求
pub(crate) async fn consume_usage_reset(
    app: AppHandle,
    profile_id: String,
) -> Result<UsageResetResult, String> {
    let mut store = load_store(&app)?;
    let key = load_master_key(&app)?;
    let idx = store
        .profiles
        .iter()
        .position(|profile| profile.id == profile_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    if store.profiles[idx].api_config.is_some() {
        return Err("API 账号不使用 Codex 额度重置券".to_string());
    }

    let auth_json = String::from_utf8(decrypt_secret(
        &store.profiles[idx].encrypted_auth_json,
        &key,
    )?)
    .map_err(|error| error.to_string())?;
    let auth: Value = serde_json::from_str(&auth_json).map_err(display_err)?;
    let access_token = auth
        .pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "账号凭据中没有 access_token，无法重置用量".to_string())?;
    let client = build_probe_client(&store.settings.probe_proxy)?;
    let live_usage = match read_reset_usage(&client, access_token).await {
        Ok(body) => body,
        Err(error) => {
            store.profiles[idx].usage.reset_lowest_remaining_percent = None;
            save_store_with_trigger(&app, &store, "consume_usage_reset_preflight_failed", None)?;
            return Err(format!("无法实时确认剩余额度，未使用重置券：{error}"));
        }
    };
    apply_usage_probe_body(&mut store.profiles[idx], &live_usage);
    store.profiles[idx].usage.last_probe_at = Some(now_string());
    if let Some(reason) = usage_reset_safety(&store.profiles[idx].usage).blocked_reason {
        save_store_with_trigger(&app, &store, "consume_usage_reset_blocked", None)?;
        return Err(reason);
    }

    let idempotency_key = Uuid::new_v4().to_string();
    let response = client
        .post("https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume")
        .bearer_auth(access_token)
        .json(&serde_json::json!({ "redeem_request_id": idempotency_key }))
        .send()
        .await
        .map_err(|error| format!("用量重置请求失败: {error}"))?;
    let status = response.status();
    let body = response
        .json::<Value>()
        .await
        .map_err(|error| format!("无法解析用量重置响应: {error}"))?;
    if !status.is_success() {
        return Err(format!(
            "用量重置失败（HTTP {}）: {}",
            status.as_u16(),
            body
        ));
    }

    let outcome = body
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    match outcome.as_str() {
        "reset" | "already_redeemed" => {}
        "nothing_to_reset" => return Err("当前用量窗口尚不需要重置".to_string()),
        "no_credit" => {
            store.profiles[idx].usage.available_reset_count = Some(0);
            save_store_with_trigger(&app, &store, "consume_usage_reset_no_credit", None)?;
            return Err("没有可用的用量重置次数".to_string());
        }
        _ => return Err(format!("服务端返回未知的重置结果: {outcome}")),
    }

    match read_reset_usage(&client, access_token).await {
        Ok(usage_body) => {
            apply_usage_probe_body(&mut store.profiles[idx], &usage_body);
            store.profiles[idx].usage.last_probe_at = Some(now_string());
        }
        Err(_) => {
            let usage = &mut store.profiles[idx].usage;
            usage.available_reset_count = None;
            usage.reset_lowest_remaining_percent = None;
        }
    }
    store.profiles[idx].cooldown_until = None;
    store.profiles[idx].route_health.cooldown_reason = None;
    store.profiles[idx].route_health.consecutive_failures = 0;
    store.profiles[idx].route_health.last_error = None;
    store.profiles[idx].updated_at = now_string();
    let available_reset_count = store.profiles[idx].usage.available_reset_count;
    push_event(&mut store, "info", "已使用一次 Codex 用量重置并刷新额度");
    save_store_with_trigger(&app, &store, "consume_usage_reset", None)?;
    crate::codex_service::routing::recover_accounts(std::slice::from_ref(&profile_id));
    let _ = app.emit("codex-service://updated", ());

    Ok(UsageResetResult {
        profile_id,
        outcome,
        available_reset_count,
        message: "用量已重置".to_string(),
    })
}
