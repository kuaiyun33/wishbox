use super::*;

pub(crate) fn summarize_auth(auth_json: &str) -> Result<AuthSummary, String> {
    let auth: Value = serde_json::from_str(auth_json).map_err(display_err)?;
    let id_claims = auth
        .pointer("/tokens/id_token")
        .and_then(Value::as_str)
        .and_then(decode_jwt_claims);
    let access_claims = auth
        .pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .and_then(decode_jwt_claims);

    Ok(AuthSummary {
        email: id_claims
            .as_ref()
            .and_then(|v| v.get("email"))
            .and_then(Value::as_str)
            .or_else(|| {
                access_claims
                    .as_ref()?
                    .get("https://api.openai.com/profile")?
                    .get("email")?
                    .as_str()
            })
            .map(String::from),
        plan: id_claims
            .as_ref()
            .and_then(extract_plan_type_from_claims)
            .or_else(|| {
                access_claims
                    .as_ref()
                    .and_then(extract_plan_type_from_claims)
            }),
        subscription_active_start: id_claims.as_ref().and_then(|claims| {
            extract_subscription_claim(claims, "chatgpt_subscription_active_start")
        }),
        subscription_active_until: id_claims.as_ref().and_then(|claims| {
            extract_subscription_claim(claims, "chatgpt_subscription_active_until")
        }),
        subscription_last_checked: id_claims.as_ref().and_then(|claims| {
            extract_subscription_claim(claims, "chatgpt_subscription_last_checked")
        }),
        account_id: auth
            .pointer("/tokens/account_id")
            .and_then(Value::as_str)
            .map(String::from)
            .or_else(|| {
                access_claims
                    .as_ref()
                    .and_then(extract_account_id_from_claims)
            }),
        user_id: id_claims
            .as_ref()
            .and_then(|v| v.get("chatgpt_user_id").or_else(|| v.get("sub")))
            .and_then(Value::as_str)
            .map(String::from),
        organization_id: id_claims
            .as_ref()
            .and_then(|v| v.get("organization_id"))
            .and_then(Value::as_str)
            .map(String::from),
        access_token_exp: access_claims
            .as_ref()
            .and_then(|v| v.get("exp"))
            .and_then(Value::as_i64),
        id_token_exp: id_claims
            .as_ref()
            .and_then(|v| v.get("exp"))
            .and_then(Value::as_i64),
        auth_mode: auth
            .get("auth_mode")
            .and_then(Value::as_str)
            .map(String::from),
    })
}

pub(crate) fn extract_plan_type_from_claims(claims: &Value) -> Option<String> {
    claims
        .get("chatgpt_plan_type")
        .or_else(|| claims.get("plan_type"))
        .or_else(|| {
            claims.get("https://api.openai.com/auth").and_then(|auth| {
                auth.get("chatgpt_plan_type")
                    .or_else(|| auth.get("plan_type"))
            })
        })
        .and_then(Value::as_str)
        .map(String::from)
}

pub(crate) fn extract_subscription_claim(claims: &Value, key: &str) -> Option<String> {
    claims
        .get(key)
        .or_else(|| {
            claims
                .get("https://api.openai.com/auth")
                .and_then(|auth| auth.get(key))
        })
        .and_then(Value::as_str)
        .map(String::from)
}

pub(crate) fn extract_account_id_from_claims(claims: &Value) -> Option<String> {
    claims
        .get("https://api.openai.com/auth")
        .and_then(|auth| {
            auth.get("chatgpt_account_id")
                .or_else(|| auth.get("account_id"))
        })
        .and_then(Value::as_str)
        .map(String::from)
}

pub(crate) fn decode_jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) async fn refresh_auth_json_with_client(
    client: &reqwest::Client,
    auth_json: &str,
) -> Result<String, String> {
    let auth: Value = serde_json::from_str(auth_json).map_err(display_err)?;
    let refresh_token = auth
        .pointer("/tokens/refresh_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "auth.json missing refresh_token".to_string())?;

    let response = client
        .post("https://auth.openai.com/oauth/token")
        .json(&serde_json::json!({
            "grant_type": "refresh_token",
            "client_id": CHATGPT_OAUTH_CLIENT_ID,
            "refresh_token": refresh_token,
        }))
        .send()
        .await
        .map_err(display_err)?;
    let status = response.status();
    let body = response.text().await.map_err(display_err)?;
    if !status.is_success() {
        return Err(format!(
            "token refresh HTTP {}: {}",
            status.as_u16(),
            compact_error_body(&body)
        ));
    }
    let token_response: Value = serde_json::from_str(&body).map_err(display_err)?;
    apply_token_refresh_response(auth_json, &token_response)
}

pub(crate) fn apply_token_refresh_response(
    auth_json: &str,
    token_response: &Value,
) -> Result<String, String> {
    let mut auth: Value = serde_json::from_str(auth_json).map_err(display_err)?;
    let tokens = auth
        .get_mut("tokens")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "auth.json missing tokens object".to_string())?;
    let access_token = token_response
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "refresh response missing access_token".to_string())?;
    tokens.insert(
        "access_token".to_string(),
        Value::String(access_token.to_string()),
    );
    if let Some(id_token) = token_response.get("id_token").and_then(Value::as_str) {
        tokens.insert("id_token".to_string(), Value::String(id_token.to_string()));
    }
    if let Some(refresh_token) = token_response.get("refresh_token").and_then(Value::as_str) {
        tokens.insert(
            "refresh_token".to_string(),
            Value::String(refresh_token.to_string()),
        );
    }
    auth["last_refresh"] = Value::String(now_string());
    serde_json::to_string_pretty(&auth).map_err(display_err)
}

pub(crate) fn should_refresh_access_token(
    access_token_exp: Option<i64>,
    threshold_secs: u64,
) -> bool {
    let Some(exp) = access_token_exp else {
        return true;
    };
    exp <= Utc::now().timestamp() + threshold_secs as i64
}

pub(crate) fn compact_error_body(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.chars().count() > 240 {
        format!("{}...", trimmed.chars().take(240).collect::<String>())
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn refresh_error_requires_relogin(error: &str) -> bool {
    let normalized = error.to_ascii_lowercase();
    normalized.contains("refresh_token_reused")
        || normalized.contains("token_invalidated")
        || normalized.contains("invalid_grant")
        || normalized.contains("invalid refresh token")
}

pub(crate) fn token_error_is_invalid(error: &str) -> bool {
    let normalized = error.to_ascii_lowercase();
    [
        "invalid_grant",
        "invalid_token",
        "token_invalidated",
        "refresh_token_invalidated",
        "refresh_token_reused",
        "invalid_refresh_token",
        "invalid refresh token",
        "unauthorized",
        "access denied",
        "token expired",
        "access token expired",
        "id token expired",
        "subscription expired",
    ]
    .iter()
    .any(|needle| normalized.contains(needle))
}

pub(crate) fn profile_auth_is_expired_or_invalid(
    summary: &AuthSummary,
    usage: &UsageStats,
    api_config: Option<&ApiProviderConfig>,
) -> bool {
    if api_config.is_some() {
        return false;
    }

    let now = Utc::now();
    let subscription_expired = summary
        .subscription_active_until
        .as_deref()
        .and_then(parse_time)
        .is_some_and(|until| until <= now);
    let access_token_expired = summary
        .access_token_exp
        .is_some_and(|exp| exp <= now.timestamp());
    let id_token_expired = summary
        .id_token_exp
        .is_some_and(|exp| exp <= now.timestamp());
    let relogin_required = usage.last_token_refresh_status.as_deref() == Some("relogin_required");
    let invalid_refresh_error = usage
        .last_token_refresh_error
        .as_deref()
        .is_some_and(token_error_is_invalid);
    let invalid_probe_error = usage
        .last_error
        .as_deref()
        .is_some_and(token_error_is_invalid);
    let unauthorized_probe = matches!(
        usage.last_probe_status.as_deref(),
        Some("401") | Some("403") | Some("unauthorized") | Some("forbidden")
    );

    subscription_expired
        || access_token_expired
        || id_token_expired
        || relogin_required
        || invalid_refresh_error
        || invalid_probe_error
        || unauthorized_probe
}
