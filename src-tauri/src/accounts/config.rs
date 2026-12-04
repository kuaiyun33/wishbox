use super::*;

pub(crate) fn restore_backup(
    app: AppHandle,
    codex_home: Option<String>,
    backup_path: Option<String>,
) -> Result<String, String> {
    let home = resolve_codex_home(&app, codex_home)?;
    let backup = if let Some(path) = backup_path {
        PathBuf::from(path)
    } else {
        latest_backup(&home).ok_or_else(|| "没有找到 auth.json 备份".to_string())?
    };
    let target = home.join("auth.json");
    append_app_log(
        &app,
        "warn",
        &format!(
            "backup_restore_start scope=codex_auth_json_only profiles_unchanged=true source={} target={} source_metadata={} target_existed={}",
            backup.display(),
            target.display(),
            file_metadata_summary(&backup),
            target.exists()
        ),
    );
    if let Err(error) = fs::copy(&backup, &target) {
        append_app_log(
            &app,
            "error",
            &format!(
                "backup_restore_failed scope=codex_auth_json_only source={} target={} error={error}",
                backup.display(),
                target.display()
            ),
        );
        return Err(display_err(error));
    }
    append_app_log(
        &app,
        "info",
        &format!(
            "backup_restore_complete scope=codex_auth_json_only profiles_unchanged=true target_metadata={}",
            file_metadata_summary(&target)
        ),
    );
    Ok(format!("已恢复备份 {}", backup.to_string_lossy()))
}

pub(crate) fn load_codex_config_files(
    app: AppHandle,
    codex_home: Option<String>,
) -> Result<CodexConfigFiles, String> {
    let home = resolve_codex_home(&app, codex_home)?;
    fs::create_dir_all(&home).map_err(display_err)?;
    let auth_path = home.join("auth.json");
    let config_path = home.join("config.toml");
    Ok(CodexConfigFiles {
        codex_home: home.to_string_lossy().to_string(),
        auth_json: read_config_file_view(&auth_path)?,
        config_toml: read_config_file_view(&config_path)?,
    })
}

pub(crate) fn save_codex_config_file(
    app: AppHandle,
    codex_home: Option<String>,
    file_name: String,
    content: String,
) -> Result<CodexConfigFiles, String> {
    let home = resolve_codex_home(&app, codex_home)?;
    fs::create_dir_all(&home).map_err(display_err)?;
    let formatted = format_codex_config_content(&file_name, &content)?;
    let target = home.join(&file_name);
    let backup = backup_codex_config_file(&target)?;
    replace_file_with_rollback(&target, formatted.as_bytes(), backup.as_deref())?;
    load_codex_config_files(app, Some(home.to_string_lossy().to_string()))
}

pub(crate) fn scan_codex_home_path(path: &Path) -> Result<CodexHomeScan, String> {
    let auth_path = path.join("auth.json");
    let current_auth = if auth_path.exists() {
        Some(summarize_auth(
            &fs::read_to_string(&auth_path).map_err(display_err)?,
        )?)
    } else {
        None
    };

    Ok(CodexHomeScan {
        codex_home: path.to_string_lossy().to_string(),
        exists: path.exists(),
        has_auth: auth_path.exists(),
        current_auth,
        migratable: migratable_roots(false)
            .into_iter()
            .map(String::from)
            .collect(),
        excluded: excluded_roots().into_iter().map(String::from).collect(),
    })
}

pub(crate) fn normalize_provider_id(value: &str) -> Result<String, String> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty()
        || !normalized
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err("Provider ID 仅支持字母、数字、- 和 _".to_string());
    }
    Ok(normalized)
}

pub(crate) fn normalize_api_base_url(value: &str) -> Result<String, String> {
    let normalized = if value.trim().is_empty() {
        DEFAULT_API_BASE_URL.to_string()
    } else {
        value.trim().trim_end_matches('/').to_string()
    };
    let lower = normalized.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err("API Base URL 必须以 http:// 或 https:// 开头".to_string());
    }
    Ok(normalized)
}

pub(crate) fn write_api_provider_config(
    config_path: &Path,
    api_config: &ApiProviderConfig,
    display_name: &str,
    managed_provider_ids: &[String],
) -> Result<(), String> {
    let current = fs::read_to_string(config_path).unwrap_or_default();
    let mut document = if current.trim().is_empty() {
        toml_edit::DocumentMut::new()
    } else {
        current
            .parse::<toml_edit::DocumentMut>()
            .map_err(|error| format!("config.toml 解析失败: {error}"))?
    };
    document["model"] = toml_edit::value(&api_config.model);
    document["model_provider"] = toml_edit::value(&api_config.provider_id);
    provider_compat::provider_adapter(
        &api_config.provider_id,
        &api_config.base_url,
        &api_config.model,
    )
    .apply_codex_options(&mut document);
    if !document.as_table().contains_key("model_providers")
        || !document["model_providers"].is_table()
    {
        document["model_providers"] = toml_edit::table();
    }
    let providers = document["model_providers"]
        .as_table_mut()
        .ok_or_else(|| "model_providers 不是有效表".to_string())?;
    for provider_id in managed_provider_ids {
        if provider_id != &api_config.provider_id {
            providers.remove(provider_id);
        }
    }
    if !providers.contains_key(&api_config.provider_id) {
        providers.insert(&api_config.provider_id, toml_edit::table());
    }
    let provider = providers
        .get_mut(&api_config.provider_id)
        .and_then(toml_edit::Item::as_table_mut)
        .ok_or_else(|| "Provider 配置不是有效表".to_string())?;
    provider["name"] = toml_edit::value(display_name);
    provider["base_url"] = toml_edit::value(&api_config.base_url);
    provider["wire_api"] = toml_edit::value(&api_config.wire_api);
    provider["requires_openai_auth"] = toml_edit::value(true);
    provider.remove("experimental_bearer_token");
    replace_file_with_rollback(config_path, document.to_string().as_bytes(), None)
}

pub(crate) fn document_uses_longcat_api(document: &toml_edit::DocumentMut) -> bool {
    // 官方账号可省略模型和 provider；只读索引会在这些可选键缺失时 panic。
    if document
        .get("model")
        .and_then(toml_edit::Item::as_str)
        .is_some_and(is_longcat_model)
    {
        return true;
    }
    let Some(provider_id) = document
        .get("model_provider")
        .and_then(toml_edit::Item::as_str)
    else {
        return false;
    };
    document
        .get("model_providers")
        .and_then(|providers| providers.get(provider_id))
        .and_then(|provider| provider.get("base_url"))
        .and_then(toml_edit::Item::as_str)
        .is_some_and(is_longcat_base_url)
}

pub(crate) fn remove_longcat_config_for_non_api_account(config_path: &Path) -> Result<(), String> {
    let current = fs::read_to_string(config_path).unwrap_or_default();
    if current.trim().is_empty() {
        return Ok(());
    }
    let mut document = current
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("config.toml 解析失败: {error}"))?;
    if !document_uses_longcat_api(&document) {
        return Ok(());
    }

    if document
        .get("model")
        .and_then(toml_edit::Item::as_str)
        .is_some_and(is_longcat_model)
    {
        document.as_table_mut().remove("model");
    }
    if let Some(provider_id) = document
        .get("model_provider")
        .and_then(toml_edit::Item::as_str)
        .map(str::to_string)
    {
        if document
            .get("model_providers")
            .and_then(|providers| providers.get(provider_id.as_str()))
            .and_then(|provider| provider.get("base_url"))
            .and_then(toml_edit::Item::as_str)
            .is_some_and(is_longcat_base_url)
        {
            document.as_table_mut().remove("model_provider");
            if let Some(providers) = document
                .get_mut("model_providers")
                .and_then(toml_edit::Item::as_table_like_mut)
            {
                providers.remove(&provider_id);
            }
        }
    }
    provider_compat::provider_adapter("generic", "", "").apply_codex_options(&mut document);
    replace_file_with_rollback(config_path, document.to_string().as_bytes(), None)
}

pub(crate) fn cleanup_non_api_config_with_timeout(
    app: AppHandle,
    switch_id: String,
    profile_id: String,
    codex_home: PathBuf,
    config_path: PathBuf,
) -> Option<String> {
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "config_cleanup_start",
        config_path.to_string_lossy(),
    );
    let (sender, receiver) = mpsc::channel();
    let worker_app = app.clone();
    let worker_switch_id = switch_id.clone();
    let worker_profile_id = profile_id.clone();
    thread::spawn(move || {
        let backup_path = codex_home.join("config.toml.account-switcher.backup");
        append_switch_diagnostic(
            &worker_app,
            &worker_switch_id,
            &worker_profile_id,
            "config_restore_backup_start",
            format!(
                "scope=codex_config_only profiles_unchanged=true codex_home={} backup={} backup_metadata={}",
                codex_home.display(),
                backup_path.display(),
                file_metadata_summary(&backup_path)
            ),
        );
        let result = restore_api_config_backup(&codex_home)
            .and_then(|_| {
                append_switch_diagnostic(
                    &worker_app,
                    &worker_switch_id,
                    &worker_profile_id,
                    "config_restore_backup_complete",
                    format!(
                        "scope=codex_config_only profiles_unchanged=true backup_exists_after={}",
                        backup_path.exists()
                    ),
                );
                append_switch_diagnostic(
                    &worker_app,
                    &worker_switch_id,
                    &worker_profile_id,
                    "config_remove_longcat_start",
                    config_path.to_string_lossy(),
                );
                remove_longcat_config_for_non_api_account(&config_path)
            })
            .map(|_| {
                append_switch_diagnostic(
                    &worker_app,
                    &worker_switch_id,
                    &worker_profile_id,
                    "config_cleanup_done",
                    "",
                );
            });
        if let Err(error) = &result {
            append_switch_diagnostic(
                &worker_app,
                &worker_switch_id,
                &worker_profile_id,
                "config_restore_backup_failed",
                format!("scope=codex_config_only profiles_unchanged=true error={error}"),
            );
            append_switch_diagnostic(
                &worker_app,
                &worker_switch_id,
                &worker_profile_id,
                "config_cleanup_failed",
                error,
            );
        }
        let _ = sender.send(result);
    });

    match receiver.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!("config.toml 清理失败，auth.json 已写入：{error}")),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            append_switch_diagnostic(
                &app,
                &switch_id,
                &profile_id,
                "config_cleanup_timeout",
                "background cleanup exceeded 2s; switch continues",
            );
            Some("config.toml 清理超过 2 秒，已转后台继续；auth.json 已写入".to_string())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            append_switch_diagnostic(
                &app,
                &switch_id,
                &profile_id,
                "config_cleanup_disconnected",
                "background cleanup worker disconnected",
            );
            Some("config.toml 清理线程异常退出，auth.json 已写入".to_string())
        }
    }
}

pub(crate) fn restore_api_config_backup(codex_home: &Path) -> Result<bool, String> {
    let config_path = codex_home.join("config.toml");
    let backup_path = codex_home.join("config.toml.account-switcher.backup");
    if !backup_path.exists() {
        return Ok(false);
    }
    let backup = fs::read(&backup_path).map_err(display_err)?;
    if backup.is_empty() {
        if config_path.exists() {
            fs::remove_file(&config_path).map_err(display_err)?;
        }
    } else {
        replace_file_with_rollback(&config_path, &backup, None)?;
    }
    fs::remove_file(&backup_path).map_err(display_err)?;
    Ok(true)
}

pub(crate) fn clamp_interval(seconds: u64) -> u64 {
    seconds.clamp(30, 86_400)
}

pub(crate) fn clamp_background_token_refresh_interval(seconds: u64) -> u64 {
    seconds.clamp(3_600, 604_800)
}

pub(crate) fn clamp_token_refresh_threshold(seconds: u64) -> u64 {
    seconds.min(2_592_000)
}

pub(crate) fn open_path_in_file_manager(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        Command::new("explorer")
            .arg(path)
            .spawn()
            .map_err(display_err)?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(path)
            .spawn()
            .map_err(display_err)?;
        return Ok(());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(display_err)?;
        return Ok(());
    }
}

pub(crate) fn open_external_url(url: &str) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://localhost:")) {
        return Err("不允许打开该 URL".to_string());
    }
    #[cfg(windows)]
    {
        Command::new("rundll32.exe")
            .arg("url.dll,FileProtocolHandler")
            .arg(url)
            .spawn()
            .map_err(display_err)?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(url).spawn().map_err(display_err)?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(display_err)?;
    }
    Ok(())
}

pub(crate) fn start_official_cli_login() -> Result<(), String> {
    let mut last_error = None;
    for command in ["codex", "chatgpt"] {
        let mut launch = Command::new(command);
        apply_codex_launch_env(&mut launch, None);
        match launch.arg("login").spawn() {
            Ok(_) => return Ok(()),
            Err(error) => last_error = Some(format!("{command}: {error}")),
        }
    }
    Err(format!(
        "无法启动 codex/chatgpt login，请确认官方 CLI 已安装并在 PATH 中{}",
        last_error
            .map(|error| format!(": {error}"))
            .unwrap_or_default()
    ))
}

pub(crate) fn resolve_codex_home(
    app: &AppHandle,
    explicit: Option<String>,
) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        return Ok(compatible_official_home(PathBuf::from(path)));
    }
    if let Some(path) = load_store(app).ok().and_then(|s| s.settings.codex_home) {
        return Ok(compatible_official_home(PathBuf::from(path)));
    }
    default_codex_home().ok_or_else(|| "无法定位用户主目录".to_string())
}

pub(crate) fn default_codex_home() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("WISHBOX_ACCOUNTS_TEST_DIR") {
        return Some(PathBuf::from(path).join("codex"));
    }
    let home = user_home_dir()?;
    let codex = home.join(".codex");
    let chatgpt = home.join(".chatgpt");
    if let Some(preferred) = newer_official_home(&codex, &chatgpt) {
        return Some(preferred);
    }
    if codex.join("auth.json").exists() || codex.join("config.toml").exists() || codex.exists() {
        return Some(codex);
    }
    if chatgpt.exists() {
        return Some(chatgpt);
    }
    Some(codex)
}

pub(crate) fn compatible_official_home(path: PathBuf) -> PathBuf {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return path;
    };
    let Some(parent) = path.parent() else {
        return path;
    };
    let alternate = match name.to_ascii_lowercase().as_str() {
        ".codex" => parent.join(".chatgpt"),
        ".chatgpt" => parent.join(".codex"),
        _ => return path,
    };
    if let Some(preferred) = newer_official_home(&path, &alternate) {
        preferred
    } else if !(path.join("auth.json").exists() || path.join("config.toml").exists())
        && (alternate.join("auth.json").exists() || alternate.join("config.toml").exists())
    {
        alternate
    } else {
        path
    }
}

pub(crate) fn newer_official_home(left: &Path, right: &Path) -> Option<PathBuf> {
    let left_time = official_home_activity_time(left);
    let right_time = official_home_activity_time(right);
    match (left_time, right_time) {
        (Some(left_time), Some(right_time)) if right_time > left_time => Some(right.to_path_buf()),
        (Some(_), Some(_)) => Some(left.to_path_buf()),
        (Some(_), None) => Some(left.to_path_buf()),
        (None, Some(_)) => Some(right.to_path_buf()),
        (None, None) => None,
    }
}

pub(crate) fn official_home_activity_time(path: &Path) -> Option<std::time::SystemTime> {
    ["auth.json", "config.toml"]
        .iter()
        .filter_map(|name| {
            fs::metadata(path.join(name))
                .ok()
                .and_then(|metadata| metadata.modified().ok())
        })
        .max()
}

pub(crate) fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

pub(crate) fn backup_auth_file(auth_path: &Path) -> Result<Option<PathBuf>, String> {
    if !auth_path.exists() {
        return Ok(None);
    }
    let backup_dir = auth_path
        .parent()
        .ok_or_else(|| "auth.json 路径无父目录".to_string())?
        .join(".account-switcher-backups");
    fs::create_dir_all(&backup_dir).map_err(display_err)?;
    let backup = backup_dir.join(format!("auth-{}.json", Utc::now().format("%Y%m%d%H%M%S")));
    fs::copy(auth_path, &backup).map_err(display_err)?;
    Ok(Some(backup))
}

pub(crate) fn backup_codex_config_file(path: &Path) -> Result<Option<PathBuf>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "配置文件名无效".to_string())?;
    let backup_dir = path
        .parent()
        .ok_or_else(|| "配置文件路径无父目录".to_string())?
        .join(".account-switcher-backups");
    fs::create_dir_all(&backup_dir).map_err(display_err)?;
    let backup = backup_dir.join(format!(
        "{}-{}-{}",
        name,
        Utc::now().format("%Y%m%d%H%M%S"),
        Uuid::new_v4()
    ));
    fs::copy(path, &backup).map_err(display_err)?;
    Ok(Some(backup))
}

pub(crate) fn read_config_file_view(path: &Path) -> Result<ConfigFileView, String> {
    let content = if path.exists() {
        fs::read_to_string(path).map_err(display_err)?
    } else {
        String::new()
    };
    Ok(ConfigFileView {
        path: path.to_string_lossy().to_string(),
        exists: path.exists(),
        content,
    })
}

pub(crate) fn format_codex_config_content(
    file_name: &str,
    content: &str,
) -> Result<String, String> {
    match file_name {
        "auth.json" => {
            let value: Value = serde_json::from_str(content)
                .map_err(|error| format!("auth.json JSON 解析失败: {error}"))?;
            let formatted = serde_json::to_string_pretty(&value).map_err(display_err)?;
            Ok(format!("{formatted}\n"))
        }
        "config.toml" => {
            let document = content
                .parse::<toml_edit::DocumentMut>()
                .map_err(|error| format!("config.toml TOML 解析失败: {error}"))?;
            Ok(document.to_string())
        }
        _ => Err("仅支持编辑 auth.json 和 config.toml".to_string()),
    }
}

pub(crate) fn replace_file_with_rollback(
    target: &Path,
    bytes: &[u8],
    backup_path: Option<&Path>,
) -> Result<(), String> {
    let tmp = target.with_extension(format!("json.tmp-{}", Uuid::new_v4()));
    write_private_file(&tmp, bytes).map_err(display_err)?;
    #[cfg(windows)]
    if target.exists() {
        fs::remove_file(target).map_err(display_err)?;
    }
    if let Err(err) = fs::rename(&tmp, target) {
        if let Some(backup) = backup_path {
            let _ = fs::copy(backup, target);
        }
        return Err(err.to_string());
    }
    Ok(())
}

pub(crate) fn verify_auth_json_written(
    auth_path: &Path,
    expected_auth_json: &str,
) -> Result<(), String> {
    let actual = fs::read(auth_path).map_err(|error| {
        format!(
            "无法读取切换后的 auth.json {}: {error}",
            auth_path.display()
        )
    })?;
    if actual != expected_auth_json.as_bytes() {
        return Err(format!(
            "auth.json 写入校验失败，目标文件未保持为所选账号：{}",
            auth_path.display()
        ));
    }
    Ok(())
}

pub(crate) fn latest_backup(codex_home: &Path) -> Option<PathBuf> {
    let dir = codex_home.join(".account-switcher-backups");
    let mut entries = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    entries.sort();
    entries.pop()
}
