use super::*;

pub(crate) fn refresh_profile_tokens_from_codex_home(
    app: AppHandle,
    codex_home: Option<String>,
    profile_id: Option<String>,
) -> Result<StoreView, String> {
    let _refresh_guard = runtime::begin_profile_refresh()
        .ok_or_else(|| "账号同步进行中，请稍后再刷新 token".to_string())?;
    let path = resolve_codex_home(&app, codex_home)?;
    let auth_json = fs::read_to_string(path.join("auth.json"))
        .map_err(|e| format!("无法读取当前 auth.json: {}", e))?;
    let summary = summarize_auth(&auth_json)?;
    let key = load_master_key(&app)?;
    let mut store = load_store(&app)?;
    let target_id = profile_id.or_else(|| store.settings.current_profile_id.clone());
    let idx = if let Some(target_id) = target_id {
        let idx = store
            .profiles
            .iter()
            .position(|p| p.id == target_id)
            .ok_or_else(|| "没有找到要同步的账号 profile".to_string())?;
        if store.profiles[idx].summary.account_id.is_some()
            && summary.account_id.is_some()
            && store.profiles[idx].summary.account_id != summary.account_id
        {
            return Err("当前 auth.json 与所选账号不匹配，已跳过 token 同步".to_string());
        }
        idx
    } else {
        store
            .profiles
            .iter()
            .position(|p| {
                summary.account_id.is_some() && p.summary.account_id == summary.account_id
            })
            .ok_or_else(|| "没有找到与当前 auth.json 匹配的账号 profile".to_string())?
    };

    let synced_id = store.profiles[idx].id.clone();
    store.profiles[idx].summary = summary;
    store.profiles[idx].encrypted_auth_json = encrypt_secret(auth_json.as_bytes(), &key)?;
    store.profiles[idx].updated_at = now_string();
    push_event(
        &mut store,
        "info",
        "已同步当前 auth.json token 到账号 profile",
    );
    save_store(&app, &store)?;
    if crate::codex_service::routing::clear_auth_cooldown(&synced_id) {
        let _ = app.emit("codex-service://updated", ());
    }
    Ok(store_view(store))
}

pub(crate) fn sync_current_auth_into_profile(
    app: &AppHandle,
    store: &mut AppStore,
    idx: usize,
    key: &[u8; 32],
) -> Result<Option<String>, String> {
    let path = resolve_codex_home(app, store.settings.codex_home.clone())?;
    let auth_path = path.join("auth.json");
    if !auth_path.exists() {
        return Ok(None);
    }

    let auth_json =
        fs::read_to_string(&auth_path).map_err(|e| format!("无法读取当前 auth.json: {}", e))?;
    let summary = summarize_auth(&auth_json)?;
    let profile_summary = store.profiles[idx].summary.clone();

    if profile_summary.account_id.is_some()
        && summary.account_id.is_some()
        && profile_summary.account_id != summary.account_id
    {
        return Ok(None);
    }

    if let (Some(profile_email), Some(current_email)) =
        (profile_summary.email.as_deref(), summary.email.as_deref())
    {
        if !profile_email.eq_ignore_ascii_case(current_email) {
            return Ok(None);
        }
    }

    store.profiles[idx].summary = summary;
    store.profiles[idx].encrypted_auth_json = encrypt_secret(auth_json.as_bytes(), key)?;
    store.profiles[idx].updated_at = now_string();
    push_event(
        store,
        "info",
        "已从当前 Codex auth.json 同步账号 token 快照",
    );
    Ok(Some(auth_json))
}

pub(crate) fn auth_summaries_match(profile: &AuthSummary, current: &AuthSummary) -> bool {
    if let (Some(profile_account_id), Some(current_account_id)) =
        (profile.account_id.as_deref(), current.account_id.as_deref())
    {
        return profile_account_id == current_account_id;
    }

    if let (Some(profile_email), Some(current_email)) =
        (profile.email.as_deref(), current.email.as_deref())
    {
        return profile_email.eq_ignore_ascii_case(current_email);
    }

    false
}

pub(crate) fn sync_auth_json_into_matching_profile(
    store: &mut AppStore,
    auth_json: &str,
    key: &[u8; 32],
) -> Result<Option<String>, String> {
    let summary = summarize_auth(auth_json)?;
    let Some(idx) = store.profiles.iter().position(|profile| {
        profile.api_config.is_none() && auth_summaries_match(&profile.summary, &summary)
    }) else {
        return Ok(None);
    };

    let profile_id = store.profiles[idx].id.clone();
    store.profiles[idx].summary = summary;
    store.profiles[idx].encrypted_auth_json = encrypt_secret(auth_json.as_bytes(), key)?;
    store.profiles[idx].updated_at = now_string();
    Ok(Some(profile_id))
}

pub(crate) fn sync_codex_auth_into_matching_profile(
    app: &AppHandle,
    store: &mut AppStore,
    key: &[u8; 32],
) -> Result<Option<String>, String> {
    let path = resolve_codex_home(app, store.settings.codex_home.clone())?;
    let auth_path = path.join("auth.json");
    if !auth_path.exists() {
        return Ok(None);
    }

    let auth_json =
        fs::read_to_string(&auth_path).map_err(|e| format!("无法读取当前 auth.json: {e}"))?;
    sync_auth_json_into_matching_profile(store, &auth_json, key)
}

pub(crate) fn should_skip_profile_token_keepalive(
    profile: &AccountProfile,
    current_id: Option<&str>,
    include_current: bool,
) -> bool {
    !profile.enabled
        || (!include_current && current_id == Some(profile.id.as_str()))
        || profile.api_config.is_some()
        || profile.usage.last_token_refresh_status.as_deref() == Some("relogin_required")
}

pub(crate) async fn refresh_all_profile_tokens(
    app: AppHandle,
    include_current: bool,
    threshold_secs: Option<u64>,
) -> Result<TokenRefreshBatchResult, String> {
    let Some(_refresh_guard) = runtime::begin_profile_refresh() else {
        return Ok(TokenRefreshBatchResult {
            refreshed: 0,
            skipped: 0,
            failed: 0,
            message: "账号同步进行中，已跳过本轮 token 保活".to_string(),
        });
    };
    let key = load_master_key(&app)?;
    let mut store = load_store(&app)?;
    let client = build_probe_client(&store.settings.probe_proxy)?;
    let current_id = match sync_codex_auth_into_matching_profile(&app, &mut store, &key) {
        Ok(Some(profile_id)) => {
            store.settings.current_profile_id = Some(profile_id.clone());
            push_event(
                &mut store,
                "info",
                "已从当前 Codex auth.json 同步账号 token 快照",
            );
            Some(profile_id)
        }
        Ok(None) => store.settings.current_profile_id.clone(),
        Err(error) => {
            push_event(
                &mut store,
                "warn",
                &format!("同步当前 Codex auth.json 失败：{error}"),
            );
            store.settings.current_profile_id.clone()
        }
    };
    let threshold = clamp_token_refresh_threshold(
        threshold_secs.unwrap_or(store.settings.token_refresh_threshold_secs),
    );
    let mut refreshed = 0;
    let mut skipped = 0;
    let mut failed = 0;

    for idx in 0..store.profiles.len() {
        if should_skip_profile_token_keepalive(
            &store.profiles[idx],
            current_id.as_deref(),
            include_current,
        ) {
            skipped += 1;
            continue;
        }
        if !should_refresh_access_token(store.profiles[idx].summary.access_token_exp, threshold) {
            skipped += 1;
            continue;
        }

        let now = now_string();
        let auth_json = match String::from_utf8(decrypt_secret(
            &store.profiles[idx].encrypted_auth_json,
            &key,
        )?) {
            Ok(value) => value,
            Err(err) => {
                failed += 1;
                store.profiles[idx].usage.last_token_refresh_at = Some(now);
                store.profiles[idx].usage.last_token_refresh_status =
                    Some("decode_error".to_string());
                store.profiles[idx].usage.last_token_refresh_error = Some(err.to_string());
                continue;
            }
        };

        match refresh_auth_json_with_client(&client, &auth_json).await {
            Ok(updated_auth_json) => {
                let refreshed_id = store.profiles[idx].id.clone();
                store.profiles[idx].summary = summarize_auth(&updated_auth_json)?;
                store.profiles[idx].encrypted_auth_json =
                    encrypt_secret(updated_auth_json.as_bytes(), &key)?;
                store.profiles[idx].usage.last_token_refresh_at = Some(now);
                store.profiles[idx].usage.last_token_refresh_status = Some("ok".to_string());
                store.profiles[idx].usage.last_token_refresh_error = None;
                store.profiles[idx].updated_at = now_string();
                crate::codex_service::routing::clear_auth_cooldown(&refreshed_id);
                refreshed += 1;
            }
            Err(err) => {
                failed += 1;
                store.profiles[idx].usage.last_token_refresh_at = Some(now);
                store.profiles[idx].usage.last_token_refresh_status = Some(
                    if refresh_error_requires_relogin(&err) {
                        "relogin_required"
                    } else {
                        "error"
                    }
                    .to_string(),
                );
                store.profiles[idx].usage.last_token_refresh_error = Some(err);
            }
        }
    }

    push_event(
        &mut store,
        "info",
        &format!(
            "token保活完成：刷新 {} 个，跳过 {} 个，失败 {} 个",
            refreshed, skipped, failed
        ),
    );
    save_store(&app, &store)?;
    if refreshed > 0 {
        let _ = app.emit("codex-service://updated", ());
    }
    Ok(TokenRefreshBatchResult {
        refreshed,
        skipped,
        failed,
        message: "已完成其他账号 token 保活检查".to_string(),
    })
}
