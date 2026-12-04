use super::*;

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
    let mut store = load_store(&app)?;
    let key = load_master_key(&app)?;
    let idx = store
        .profiles
        .iter()
        .position(|p| p.id == profile_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    store.profiles[idx].usage.reset_lowest_remaining_percent = None;
    let mut auth_json = String::from_utf8(decrypt_secret(
        &store.profiles[idx].encrypted_auth_json,
        &key,
    )?)
    .map_err(|e| e.to_string())?;
    let client = build_probe_client(&store.settings.probe_proxy)?;
    if let Some(api_config) = store.profiles[idx].api_config.clone() {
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
                let body = response.json::<Value>().await.ok();
                store.profiles[idx].usage.last_probe_at = Some(now);
                store.profiles[idx].usage.last_probe_status = Some(status.to_string());
                store.profiles[idx].usage.last_error =
                    (status >= 400).then(|| format!("API HTTP {status}"));
                save_store(&app, &store)?;
                Ok(UsageProbeResult {
                    profile_id,
                    status: if status < 400 { "ok" } else { "http_error" }.to_string(),
                    http_status: Some(status),
                    raw_json: body,
                    message: if status < 400 {
                        "API Provider 连接正常".to_string()
                    } else {
                        "API Provider 连接失败".to_string()
                    },
                })
            }
            Err(error) => {
                store.profiles[idx].usage.last_probe_at = Some(now);
                store.profiles[idx].usage.last_probe_status = Some("network_error".to_string());
                store.profiles[idx].usage.last_error = Some(error.to_string());
                save_store(&app, &store)?;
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
    if should_refresh_access_token(store.profiles[idx].summary.access_token_exp, 0) {
        let is_current_profile =
            store.settings.current_profile_id.as_deref() == Some(profile_id.as_str());
        if is_current_profile {
            if let Some(current_auth_json) =
                sync_current_auth_into_profile(&app, &mut store, idx, &key)?
            {
                auth_json = current_auth_json;
            }

            if should_refresh_access_token(store.profiles[idx].summary.access_token_exp, 0) {
                let message = "当前全局账号 access token 已过期；切换器不会自动刷新当前正在使用的账号 token，请让 Codex 自行刷新或重新登录后重新导入当前 auth.json";
                store.profiles[idx].usage.last_token_refresh_at = Some(now_string());
                store.profiles[idx].usage.last_token_refresh_status =
                    Some("skipped_current".to_string());
                store.profiles[idx].usage.last_token_refresh_error = Some(message.to_string());
                push_event(&mut store, "warn", message);
                save_store(&app, &store)?;
                return Err(message.to_string());
            }
        } else {
            auth_json = match refresh_auth_json_with_client(&client, &auth_json).await {
                Ok(updated) => updated,
                Err(error) => {
                    let message = format!("账号 token 已过期且刷新失败：{error}");
                    store.profiles[idx].usage.last_token_refresh_at = Some(now_string());
                    store.profiles[idx].usage.last_token_refresh_status = Some(
                        if refresh_error_requires_relogin(&error) {
                            "relogin_required"
                        } else {
                            "error"
                        }
                        .to_string(),
                    );
                    store.profiles[idx].usage.last_token_refresh_error = Some(error);
                    store.profiles[idx].usage.last_error = Some(message.clone());
                    push_event(&mut store, "warn", &message);
                    save_store(&app, &store)?;
                    return Err(message);
                }
            };
            store.profiles[idx].summary = summarize_auth(&auth_json)?;
            store.profiles[idx].encrypted_auth_json = encrypt_secret(auth_json.as_bytes(), &key)?;
            store.profiles[idx].usage.last_token_refresh_at = Some(now_string());
            store.profiles[idx].usage.last_token_refresh_status = Some("ok".to_string());
            store.profiles[idx].usage.last_token_refresh_error = None;
        }
    }
    let auth: Value = serde_json::from_str(&auth_json).map_err(display_err)?;
    let access_token = auth
        .pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "auth.json 中没有 access_token，无法探测 usage".to_string())?;

    let response = codex_usage_request(&client, access_token).send().await;

    let now = now_string();
    match response {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let json_body = resp.json::<Value>().await.ok();
            store.profiles[idx].usage.last_probe_at = Some(now);
            store.profiles[idx].usage.last_probe_status = Some(status.to_string());
            store.profiles[idx].usage.last_error = None;
            if let Some(body) = &json_body {
                apply_usage_probe_body(&mut store.profiles[idx], body);
            }
            if !(200..300).contains(&status) {
                store.profiles[idx].usage.reset_lowest_remaining_percent = None;
            }
            if status == 429 {
                let cooldown = Utc::now()
                    + chrono::Duration::minutes(
                        store.profiles[idx].quota_rule.cooldown_minutes as i64,
                    );
                store.profiles[idx].cooldown_until = Some(cooldown.to_rfc3339());
                store.profiles[idx].usage.estimated_reset_at = Some(cooldown.to_rfc3339());
            }
            push_event(
                &mut store,
                "info",
                &format!("额度探测完成，HTTP {}", status),
            );
            save_store(&app, &store)?;
            Ok(UsageProbeResult {
                profile_id,
                status: if status < 400 { "ok" } else { "http_error" }.to_string(),
                http_status: Some(status),
                raw_json: json_body,
                message: "已完成 usage 探测；若返回结构为空，将继续使用本地估算".to_string(),
            })
        }
        Err(err) => {
            store.profiles[idx].usage.last_probe_at = Some(now);
            store.profiles[idx].usage.last_probe_status = Some("network_error".to_string());
            store.profiles[idx].usage.last_error = Some(err.to_string());
            push_event(&mut store, "warn", "额度探测失败，已回退到本地估算");
            save_store(&app, &store)?;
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
            save_store(&app, &store)?;
            return Err(format!("无法实时确认剩余额度，未使用重置券：{error}"));
        }
    };
    apply_usage_probe_body(&mut store.profiles[idx], &live_usage);
    store.profiles[idx].usage.last_probe_at = Some(now_string());
    if let Some(reason) = usage_reset_safety(&store.profiles[idx].usage).blocked_reason {
        save_store(&app, &store)?;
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
            save_store(&app, &store)?;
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
    store.profiles[idx].updated_at = now_string();
    let available_reset_count = store.profiles[idx].usage.available_reset_count;
    push_event(&mut store, "info", "已使用一次 Codex 用量重置并刷新额度");
    save_store(&app, &store)?;

    Ok(UsageResetResult {
        profile_id,
        outcome,
        available_reset_count,
        message: "用量已重置".to_string(),
    })
}
