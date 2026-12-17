use super::*;

/// 显式读取原软件账号库，逐份解密验证后重新加密保存
pub(crate) fn import_existing_profiles(app: AppHandle) -> Result<StoreView, String> {
    let current_data = app.path().app_data_dir().map_err(display_err)?;
    let source = current_data
        .parent()
        .ok_or("无法定位应用数据目录")?
        .join("local.codex.account-switcher");
    let text = fs::read_to_string(source.join(STORE_FILE))
        .map_err(|_| "未找到 CodexSwitcher 账号库，请使用账号包导入")?;
    let original: AppStore = serde_json::from_str(&text).map_err(|_| "原账号库无法解析")?;
    if original.profiles.is_empty() {
        return Err("原账号库没有已保存账号".into());
    }
    // 优先使用原软件本地密钥文件，仅在缺失或无法解密时才回退读取旧系统钥匙串
    let local_key = read_local_master_key_file(&source.join(LOCAL_KEY_FILE))
        .ok()
        .flatten();
    let mut legacy_keychain_key: Option<Option<[u8; 32]>> = None;
    let mut decoded = Vec::new();
    for profile in &original.profiles {
        let plaintext = local_key
            .as_ref()
            .and_then(|key| decrypt_secret(&profile.encrypted_auth_json, key).ok())
            .or_else(|| {
                let keychain_key = legacy_keychain_key.get_or_insert_with(|| {
                    keyring::Entry::new("codex-account-switcher", KEYRING_USER)
                        .ok()
                        .and_then(|entry| entry.get_password().ok())
                        .and_then(|secret| decode_master_key(&secret))
                });
                keychain_key
                    .as_ref()
                    .and_then(|key| decrypt_secret(&profile.encrypted_auth_json, key).ok())
            })
            .ok_or("无法解密原账号库，请确认原软件本地密钥可用、允许读取原软件钥匙串，或从原软件导出账号包")?;
        let json = std::str::from_utf8(&plaintext).map_err(|_| "原账号凭据编码无效")?;
        summarize_auth(json)?;
        decoded.push(plaintext);
    }
    let key = load_master_key(&app)?;
    let mut store = load_store(&app)?;
    let was_empty = store.profiles.is_empty();
    for (mut profile, plaintext) in original.profiles.into_iter().zip(decoded) {
        profile.encrypted_auth_json = encrypt_secret(&plaintext, &key)?;
        let existing = store.profiles.iter().position(|saved| {
            saved.id == profile.id
                || (saved.summary.account_id.is_some()
                    && saved.summary.account_id == profile.summary.account_id)
        });
        if let Some(index) = existing {
            store.profiles[index] = profile;
        } else {
            store.profiles.push(profile);
        }
    }
    if was_empty {
        store.settings.codex_home = original.settings.codex_home;
        store.settings.current_profile_id = original.settings.current_profile_id;
        store.settings.probe_proxy = original.settings.probe_proxy;
    }
    push_event(
        &mut store,
        "info",
        "已导入 CodexSwitcher 账号，原软件数据保持不变",
    );
    save_store(&app, &store)?;
    Ok(store_view(store))
}

pub(crate) fn get_store(app: AppHandle) -> Result<StoreView, String> {
    let mut store = load_store(&app)?;
    if !store.profiles.is_empty() {
        let key = load_master_key(&app)?;
        let mut changed = false;
        for profile in &mut store.profiles {
            if repair_successfully_reauthorized_profile(profile) {
                changed = true;
            }
            if profile.api_config.is_some() {
                continue;
            }
            let Ok(bytes) = decrypt_secret(&profile.encrypted_auth_json, &key) else {
                continue;
            };
            let Ok(auth_json) = String::from_utf8(bytes) else {
                continue;
            };
            let Ok(summary) = summarize_auth(&auth_json) else {
                continue;
            };
            if summary != profile.summary {
                profile.summary = summary;
                changed = true;
            }
        }
        if changed {
            save_store_with_trigger(&app, &store, "get_store_repair", None)?;
        }
    }
    Ok(store_view(store))
}

pub(crate) fn scan_codex_home(
    app: AppHandle,
    codex_home: Option<String>,
) -> Result<CodexHomeScan, String> {
    let path = resolve_codex_home(&app, codex_home)?;
    scan_codex_home_path(&path)
}

pub(crate) fn import_current_auth_as_profile(
    app: AppHandle,
    codex_home: Option<String>,
    alias: Option<String>,
) -> Result<StoreView, String> {
    let path = resolve_codex_home(&app, codex_home)?;
    let auth_path = path.join("auth.json");
    let auth_json =
        fs::read_to_string(&auth_path).map_err(|e| format!("无法读取当前 auth.json: {}", e))?;
    upsert_auth_profile(
        &app,
        auth_json,
        alias,
        Some(path),
        "已导入当前 auth.json 为账号 profile",
    )
}

/// 先校验整批凭据，再一次保存；任何条目无效都不会导入半份账号。
pub(crate) fn add_auth_json_profile(
    app: AppHandle,
    alias: Option<String>,
    documents: Vec<String>,
) -> Result<AuthImportResult, String> {
    let entries = auth_import::parse_auth_import(&documents, alias)?;
    let key = load_master_key(&app)?;
    let mut store = load_store(&app)?;
    let mut result = AuthImportResult {
        added: 0,
        updated: 0,
    };
    for entry in entries {
        if upsert_auth_profile_in_store(&mut store, entry.auth_json, entry.alias, &key)? {
            result.updated += 1;
        } else {
            result.added += 1;
        }
    }
    push_event(
        &mut store,
        "info",
        &format!(
            "JSON 账号导入完成：新增 {} 个，更新 {} 个",
            result.added, result.updated
        ),
    );
    save_store(&app, &store)?;
    Ok(result)
}

pub(crate) fn start_codex_oauth_login() -> Result<String, String> {
    start_official_cli_login()?;
    Ok("已启动 Codex/ChatGPT 登录，请在浏览器完成授权后返回导入当前账号".to_string())
}

pub(crate) fn codex_oauth_login_start(
    app: AppHandle,
    open_browser: Option<bool>,
) -> Result<oauth::OAuthLoginStartResponse, String> {
    let response = oauth::start(app.clone(), app_data_dir(&app)?)?;
    if open_browser.unwrap_or(true) {
        let _ = open_external_url(&response.auth_url);
    }
    Ok(response)
}

pub(crate) fn codex_oauth_open_auth_url(login_id: String) -> Result<(), String> {
    let url = oauth::current_auth_url(&login_id)?;
    open_external_url(&url)
}

pub(crate) fn codex_oauth_submit_callback_url(
    app: AppHandle,
    login_id: String,
    callback_url: String,
) -> Result<(), String> {
    oauth::accept_callback(&app_data_dir(&app)?, &login_id, &callback_url)?;
    app.emit(
        "codex-oauth-login-completed",
        serde_json::json!({ "loginId": login_id }),
    )
    .map_err(display_err)
}

pub(crate) async fn codex_oauth_login_complete(
    app: AppHandle,
    login_id: String,
    alias: Option<String>,
) -> Result<StoreView, String> {
    let store = load_store(&app)?;
    let client = build_probe_client(&store.settings.probe_proxy)?;
    let tokens = oauth::complete_with_client(&app_data_dir(&app)?, &login_id, &client).await?;
    let access_claims = decode_jwt_claims(&tokens.access_token);
    let account_id = access_claims
        .as_ref()
        .and_then(extract_account_id_from_claims);
    let auth_json = serde_json::to_string_pretty(&serde_json::json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": tokens.id_token,
            "access_token": tokens.access_token,
            "refresh_token": tokens.refresh_token,
            "account_id": account_id
        },
        "last_refresh": now_string()
    }))
    .map_err(display_err)?;
    upsert_auth_profile(
        &app,
        auth_json,
        alias,
        None,
        "已通过原生 OAuth 添加 Codex 账号 profile",
    )
}

pub(crate) fn codex_oauth_login_cancel(
    app: AppHandle,
    login_id: Option<String>,
) -> Result<(), String> {
    oauth::cancel(&app_data_dir(&app)?, login_id.as_deref())
}

pub(crate) fn upsert_auth_profile(
    app: &AppHandle,
    auth_json: String,
    alias: Option<String>,
    codex_home: Option<PathBuf>,
    event_message: &str,
) -> Result<StoreView, String> {
    let summary = summarize_auth(&auth_json)?;
    if summary.auth_mode.as_deref() != Some("chatgpt")
        && summary.access_token_exp.is_none()
        && summary.id_token_exp.is_none()
    {
        return Err("auth.json 未包含有效的 Codex ChatGPT Token".to_string());
    }
    let key = load_master_key(app)?;
    let mut store = load_store(app)?;
    if let Some(path) = codex_home {
        store.settings.codex_home = Some(path.to_string_lossy().to_string());
    }
    upsert_auth_profile_in_store(&mut store, auth_json, alias, &key)?;
    push_event(&mut store, "info", event_message);
    save_store(app, &store)?;
    Ok(store_view(store))
}

/// 共用账号身份去重与加密写入；返回是否更新已有账号，保留别名和使用规则。
pub(crate) fn upsert_auth_profile_in_store(
    store: &mut AppStore,
    auth_json: String,
    alias: Option<String>,
    key: &[u8; 32],
) -> Result<bool, String> {
    let summary = summarize_auth(&auth_json)?;
    let now = now_string();
    let account_label = summary
        .email
        .clone()
        .or_else(|| summary.account_id.clone())
        .unwrap_or_else(|| "Codex Account".to_string());
    let existing_index = store.profiles.iter().position(|p| {
        p.summary.account_id.is_some()
            && p.summary.account_id == summary.account_id
            && summary.account_id.is_some()
    });
    let usage =
        usage_after_auth_replacement(existing_index.map(|idx| store.profiles[idx].usage.clone()));

    let profile = AccountProfile {
        id: existing_index
            .map(|idx| store.profiles[idx].id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
        alias: alias
            .filter(|value| !value.trim().is_empty())
            .or_else(|| existing_index.map(|idx| store.profiles[idx].alias.clone()))
            .unwrap_or(account_label),
        note: existing_index
            .map(|idx| store.profiles[idx].note.clone())
            .unwrap_or_default(),
        enabled: true,
        priority: existing_index
            .map(|idx| store.profiles[idx].priority)
            .unwrap_or(100),
        cooldown_until: None,
        quota_rule: existing_index
            .map(|idx| store.profiles[idx].quota_rule.clone())
            .unwrap_or_default(),
        summary,
        encrypted_auth_json: encrypt_secret(auth_json.as_bytes(), key)?,
        api_config: None,
        usage,
        route_health: RouteHealth::default(),
        source_device_name: existing_index
            .and_then(|idx| store.profiles[idx].source_device_name.clone()),
        source_device_ip: existing_index
            .and_then(|idx| store.profiles[idx].source_device_ip.clone()),
        created_at: existing_index
            .map(|idx| store.profiles[idx].created_at.clone())
            .unwrap_or_else(|| now.clone()),
        updated_at: now,
    };

    let saved_id = profile.id.clone();
    if let Some(idx) = existing_index {
        store.profiles[idx] = profile;
        // 账号重新授权/覆盖导入凭据后立即解除 Codex 服务的旧冷却与鉴权失败残留
        crate::codex_service::routing::recover_accounts(std::slice::from_ref(&saved_id));
    } else {
        store.profiles.push(profile);
    }
    Ok(existing_index.is_some())
}

pub(crate) fn usage_after_auth_replacement(existing: Option<UsageStats>) -> UsageStats {
    let mut usage = existing.unwrap_or_default();
    clear_stale_auth_failure(&mut usage);
    usage
}

pub(crate) fn clear_stale_auth_failure(usage: &mut UsageStats) {
    usage.last_token_refresh_at = None;
    usage.last_token_refresh_status = None;
    usage.last_token_refresh_error = None;
    if usage
        .last_error
        .as_deref()
        .is_some_and(token_error_is_invalid)
    {
        usage.last_error = None;
    }
    if is_unauthorized_probe_status(usage.last_probe_status.as_deref()) {
        usage.last_probe_status = None;
        usage.last_error = None;
    }
}

pub(crate) fn repair_successfully_reauthorized_profile(profile: &mut AccountProfile) -> bool {
    if profile.usage.last_token_refresh_status.as_deref() != Some("relogin_required") {
        return false;
    }
    if !profile
        .summary
        .access_token_exp
        .is_some_and(|expires_at| expires_at > Utc::now().timestamp())
    {
        return false;
    }
    let Some(updated_at) = parse_time(&profile.updated_at) else {
        return false;
    };
    let Some(refresh_failed_at) = profile
        .usage
        .last_token_refresh_at
        .as_deref()
        .and_then(parse_time)
    else {
        return false;
    };
    let Some(probed_at) = profile.usage.last_probe_at.as_deref().and_then(parse_time) else {
        return false;
    };
    let probe_succeeded = profile
        .usage
        .last_probe_status
        .as_deref()
        .and_then(|status| status.parse::<u16>().ok())
        .is_some_and(|status| (200..300).contains(&status));
    if updated_at <= refresh_failed_at || probed_at < updated_at || !probe_succeeded {
        return false;
    }
    clear_stale_auth_failure(&mut profile.usage);
    true
}

pub(crate) fn add_api_profile(
    app: AppHandle,
    alias: String,
    provider_id: String,
    base_url: String,
    model: String,
    wire_api: String,
    api_key: String,
) -> Result<StoreView, String> {
    let base_url = normalize_api_base_url(&base_url)?;
    let wire_api = routing_protocol::normalize_wire_api(&wire_api)?;
    let model = model.trim();
    let api_key = api_key.trim();
    if model.is_empty() || api_key.is_empty() {
        return Err("模型和 API Key 不能为空".to_string());
    }
    let provider_id = if provider_id.trim().is_empty() {
        normalize_provider_id(&format!("api-{}", Uuid::new_v4().simple()))?
    } else {
        normalize_provider_id(&provider_id)?
    };

    let auth_json = serde_json::to_string_pretty(&serde_json::json!({
        "auth_mode": "apikey",
        "OPENAI_API_KEY": api_key,
    }))
    .map_err(display_err)?;
    let alias = if alias.trim().is_empty() {
        format!("{provider_id} / {model}")
    } else {
        alias.trim().to_string()
    };
    let key = load_master_key(&app)?;
    let mut store = load_store(&app)?;
    if store.profiles.iter().any(|profile| {
        profile
            .api_config
            .as_ref()
            .is_some_and(|config| config.provider_id == provider_id)
    }) {
        return Err(format!("Provider ID {provider_id} 已存在"));
    }
    let now = now_string();
    store.profiles.push(AccountProfile {
        id: Uuid::new_v4().to_string(),
        alias,
        note: String::new(),
        enabled: true,
        priority: 100,
        cooldown_until: None,
        quota_rule: QuotaRule::default(),
        summary: AuthSummary {
            email: None,
            plan: Some("api_key".to_string()),
            subscription_active_start: None,
            subscription_active_until: None,
            subscription_last_checked: None,
            account_id: None,
            user_id: None,
            organization_id: None,
            access_token_exp: None,
            id_token_exp: None,
            auth_mode: Some("apikey".to_string()),
        },
        encrypted_auth_json: encrypt_secret(auth_json.as_bytes(), &key)?,
        api_config: Some(ApiProviderConfig {
            provider_id,
            base_url,
            model: model.to_string(),
            wire_api,
        }),
        usage: UsageStats::default(),
        route_health: RouteHealth::default(),
        source_device_name: None,
        source_device_ip: None,
        created_at: now.clone(),
        updated_at: now,
    });
    push_event(&mut store, "info", "已添加 Codex API Provider");
    save_store(&app, &store)?;
    Ok(store_view(store))
}

pub(crate) fn save_quota_rule(
    app: AppHandle,
    profile_id: String,
    alias: String,
    hourly_limit: Option<u32>,
    daily_limit: Option<u32>,
    cooldown_minutes: u32,
    enabled: bool,
    priority: i32,
) -> Result<StoreView, String> {
    let mut store = load_store(&app)?;
    let profile = store
        .profiles
        .iter_mut()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    let alias = alias.trim();
    if alias.is_empty() {
        return Err("账号备注不能为空".to_string());
    }
    profile.alias = alias.to_string();
    profile.quota_rule = QuotaRule {
        hourly_limit,
        daily_limit,
        cooldown_minutes,
    };
    profile.enabled = enabled;
    profile.priority = priority;
    profile.updated_at = now_string();
    push_event(&mut store, "info", "已保存账号额度规则");
    save_store(&app, &store)?;
    Ok(store_view(store))
}

pub(crate) fn update_profile_details(
    app: AppHandle,
    profile_id: String,
    alias: String,
    note: String,
    hourly_limit: Option<u32>,
    daily_limit: Option<u32>,
    cooldown_minutes: u32,
    enabled: bool,
    priority: i32,
    provider_id: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    wire_api: Option<String>,
    api_key: Option<String>,
) -> Result<StoreView, String> {
    let mut store = load_store(&app)?;
    let provider_id = provider_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize_provider_id)
        .transpose()?;
    if let Some(ref provider_id) = provider_id {
        if store.profiles.iter().any(|profile| {
            profile.id != profile_id
                && profile
                    .api_config
                    .as_ref()
                    .is_some_and(|config| config.provider_id == *provider_id)
        }) {
            return Err(format!("Provider ID {provider_id} 已存在"));
        }
    }
    let base_url = base_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize_api_base_url)
        .transpose()?;
    let model = model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(String::from);
    let wire_api = wire_api
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(routing_protocol::normalize_wire_api)
        .transpose()?;
    let api_key = api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(String::from);
    let encrypted_api_auth = if let Some(api_key) = api_key {
        let key = load_master_key(&app)?;
        let auth_json = serde_json::to_string_pretty(&serde_json::json!({
            "auth_mode": "apikey",
            "OPENAI_API_KEY": api_key,
        }))
        .map_err(display_err)?;
        Some(encrypt_secret(auth_json.as_bytes(), &key)?)
    } else {
        None
    };
    let profile = store
        .profiles
        .iter_mut()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    let alias = alias.trim();
    if alias.is_empty() {
        return Err("账号备注不能为空".to_string());
    }
    let api_config_changed = profile.api_config.as_ref().is_some_and(|config| {
        provider_id
            .as_deref()
            .is_some_and(|value| value != config.provider_id)
            || base_url
                .as_deref()
                .is_some_and(|value| value != config.base_url)
            || model.as_deref().is_some_and(|value| value != config.model)
            || wire_api
                .as_deref()
                .is_some_and(|value| value != config.wire_api)
            || encrypted_api_auth.is_some()
    });
    profile.alias = alias.to_string();
    profile.note = note.trim().to_string();
    profile.quota_rule = QuotaRule {
        hourly_limit,
        daily_limit,
        cooldown_minutes,
    };
    profile.enabled = enabled;
    profile.priority = priority;
    if let Some(config) = profile.api_config.as_mut() {
        if let Some(provider_id) = provider_id {
            config.provider_id = provider_id;
        }
        if let Some(base_url) = base_url {
            config.base_url = base_url;
        }
        if let Some(model) = model {
            config.model = model;
        }
        if let Some(wire_api) = wire_api {
            config.wire_api = wire_api;
        }
        if let Some(encrypted_api_auth) = encrypted_api_auth {
            profile.encrypted_auth_json = encrypted_api_auth;
        }
        if api_config_changed {
            // A model/provider change starts a new upstream identity. Do not
            // carry a previous provider's 429/network cooldown into it.
            profile.cooldown_until = None;
            profile.route_health = RouteHealth::default();
            crate::codex_service::routing::recover_accounts(std::slice::from_ref(&profile.id));
        }
    }
    profile.updated_at = now_string();
    push_event(&mut store, "info", "已更新账号信息");
    save_store(&app, &store)?;
    let _ = app.emit("codex-service://updated", ());
    Ok(store_view(store))
}

pub(crate) fn delete_profile(app: AppHandle, profile_id: String) -> Result<StoreView, String> {
    let mut store = load_store(&app)?;
    let deleting_active_api = store.settings.current_profile_id.as_deref() == Some(&profile_id)
        && store
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .and_then(|profile| profile.api_config.as_ref())
            .is_some();
    let codex_home = store.settings.codex_home.clone();
    let alias = delete_profile_from_store(&mut store, &profile_id)?;
    if deleting_active_api {
        let path = resolve_codex_home(&app, codex_home)?;
        restore_api_config_backup(&path)?;
    }
    push_event(&mut store, "info", &format!("已删除账号 profile {}", alias));
    save_store(&app, &store)?;
    Ok(store_view(store))
}
