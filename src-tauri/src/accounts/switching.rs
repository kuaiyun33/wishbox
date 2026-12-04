use super::*;

pub(crate) fn is_codex_process_running() -> bool {
    is_codex_running()
}

pub(crate) async fn switch_profile(
    app: AppHandle,
    profile_id: String,
    codex_home: Option<String>,
    force: bool,
) -> Result<SwitchResult, String> {
    let switch_id = Uuid::new_v4().to_string();
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "start",
        format!("force={force}, codex_home={codex_home:?}"),
    );
    let mut store = load_store(&app)?;
    append_switch_diagnostic(&app, &switch_id, &profile_id, "store_loaded", "");
    let path = resolve_codex_home(&app, codex_home)?;
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "home_resolved",
        path.to_string_lossy(),
    );
    let key = load_master_key(&app)?;
    append_switch_diagnostic(&app, &switch_id, &profile_id, "master_key_loaded", "");
    let mut idx = store
        .profiles
        .iter()
        .position(|p| p.id == profile_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    let mut profile = store.profiles[idx].clone();
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "profile_selected",
        format!(
            "alias={}, api={}",
            profile.alias,
            profile.api_config.is_some()
        ),
    );
    if store.settings.routing.applied_to_codex {
        return Err(
            "路由 API 已接管本机 Codex 配置；请在路由页固定账号或先恢复配置后再切换全局账号"
                .to_string(),
        );
    }
    if let Some(config) = profile.api_config.as_ref() {
        let protocol = routing_protocol::WireProtocol::parse(&config.wire_api)?;
        if protocol != routing_protocol::WireProtocol::Responses {
            return Err(
                "Chat Completions 与 Anthropic Messages 账号不能直接写入 Codex 配置；请启动路由并在路由页固定该账号"
                    .to_string(),
            );
        }
    }
    if !profile.enabled && !force {
        return Err("账号已禁用，不能自动切换；可先启用账号后再切换".to_string());
    }
    if let Some(cooldown) = &profile.cooldown_until {
        if parse_time(cooldown)
            .map(|t| t > Utc::now())
            .unwrap_or(false)
            && !force
        {
            return Err("账号仍在冷却中；如需强制切换请勾选强制切换".to_string());
        }
    }
    let codex_runtime = collect_codex_process_snapshot();
    let codex_running = codex_runtime.is_running();
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "codex_snapshot",
        format!(
            "running={codex_running}, processes={}",
            codex_runtime.processes.len()
        ),
    );
    if codex_running && !force {
        return Err("检测到 Codex 正在运行。为避免当前会话账号不匹配，请先关闭 Codex，或勾选强制切换后再继续。".to_string());
    }

    fs::create_dir_all(&path).map_err(display_err)?;
    let lock_path = path.join(".account-switcher.lock");
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "lock_open_start",
        lock_path.to_string_lossy(),
    );
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .open(&lock_path)
        .map_err(display_err)?;
    append_switch_diagnostic(&app, &switch_id, &profile_id, "lock_open_done", "");
    if let Err(error) = lock.try_lock_exclusive() {
        append_switch_diagnostic(
            &app,
            &switch_id,
            &profile_id,
            "lock_busy",
            error.to_string(),
        );
        return Err("已有账号切换任务仍在执行，请关闭并重开随心百宝后再试".to_string());
    }
    append_switch_diagnostic(&app, &switch_id, &profile_id, "lock_acquired", "");

    let auth_path = path.join("auth.json");
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "current_auth_sync_start",
        auth_path.to_string_lossy(),
    );
    if auth_path.exists() {
        let current_auth_json =
            fs::read_to_string(&auth_path).map_err(|e| format!("无法读取当前 auth.json: {e}"))?;
        if let Some(synced_profile_id) =
            sync_auth_json_into_matching_profile(&mut store, &current_auth_json, &key)?
        {
            push_event(
                &mut store,
                "info",
                "切换前已保存当前 Codex 刷新后的 token 快照",
            );
            save_store(&app, &store)?;
            if synced_profile_id == profile_id {
                idx = store
                    .profiles
                    .iter()
                    .position(|p| p.id == profile_id)
                    .ok_or_else(|| "账号不存在".to_string())?;
                profile = store.profiles[idx].clone();
            }
        }
    }
    append_switch_diagnostic(&app, &switch_id, &profile_id, "current_auth_sync_done", "");

    append_switch_diagnostic(&app, &switch_id, &profile_id, "decrypt_profile_start", "");
    let mut auth_json = String::from_utf8(decrypt_secret(&profile.encrypted_auth_json, &key)?)
        .map_err(|e| e.to_string())?;
    append_switch_diagnostic(&app, &switch_id, &profile_id, "decrypt_profile_done", "");
    if profile.api_config.is_none()
        && should_refresh_access_token(profile.summary.access_token_exp, 0)
    {
        append_switch_diagnostic(&app, &switch_id, &profile_id, "token_refresh_start", "");
        let client = build_probe_client(&store.settings.probe_proxy)?;
        auth_json = match refresh_auth_json_with_client(&client, &auth_json).await {
            Ok(updated) => updated,
            Err(error) => {
                append_switch_diagnostic(
                    &app,
                    &switch_id,
                    &profile_id,
                    "token_refresh_failed",
                    &error,
                );
                store.profiles[idx].usage.last_token_refresh_at = Some(now_string());
                store.profiles[idx].usage.last_token_refresh_status = Some(
                    if refresh_error_requires_relogin(&error) {
                        "relogin_required"
                    } else {
                        "error"
                    }
                    .to_string(),
                );
                store.profiles[idx].usage.last_token_refresh_error = Some(error.clone());
                save_store(&app, &store)?;
                return Err(format!("账号 token 已过期且刷新失败：{error}"));
            }
        };
        store.profiles[idx].summary = summarize_auth(&auth_json)?;
        store.profiles[idx].encrypted_auth_json = encrypt_secret(auth_json.as_bytes(), &key)?;
        store.profiles[idx].usage.last_token_refresh_at = Some(now_string());
        store.profiles[idx].usage.last_token_refresh_status = Some("ok".to_string());
        store.profiles[idx].usage.last_token_refresh_error = None;
        append_switch_diagnostic(&app, &switch_id, &profile_id, "token_refresh_done", "");
    }

    let config_path = path.join("config.toml");
    let config_backup_path = path.join("config.toml.account-switcher.backup");
    sync_codex_proxy_env_file(&path, &store.settings.probe_proxy)?;
    append_switch_diagnostic(&app, &switch_id, &profile_id, "proxy_env_synced", ".env");
    append_switch_diagnostic(&app, &switch_id, &profile_id, "auth_write_start", "");
    let backup_path = if let Some(api_config) = profile.api_config.as_ref() {
        if !config_backup_path.exists() {
            if config_path.exists() {
                fs::copy(&config_path, &config_backup_path).map_err(display_err)?;
            } else {
                fs::write(&config_backup_path, []).map_err(display_err)?;
            }
        }
        let _api_key = serde_json::from_str::<Value>(&auth_json)
            .map_err(display_err)?
            .get("OPENAI_API_KEY")
            .and_then(Value::as_str)
            .ok_or_else(|| "API Provider 缺少 OPENAI_API_KEY".to_string())?
            .to_string();
        let auth_backup_path = backup_auth_file(&auth_path)?;
        replace_file_with_rollback(
            &auth_path,
            auth_json.as_bytes(),
            auth_backup_path.as_deref(),
        )?;
        let managed_provider_ids = store
            .profiles
            .iter()
            .filter_map(|profile| {
                profile
                    .api_config
                    .as_ref()
                    .map(|config| config.provider_id.clone())
            })
            .collect::<Vec<_>>();
        write_api_provider_config(
            &config_path,
            api_config,
            &profile.alias,
            &managed_provider_ids,
        )?;
        auth_backup_path
    } else {
        let backup_path = backup_auth_file(&auth_path)?;
        replace_file_with_rollback(&auth_path, auth_json.as_bytes(), backup_path.as_deref())?;
        backup_path
    };
    verify_auth_json_written(&auth_path, &auth_json)?;
    append_switch_diagnostic(&app, &switch_id, &profile_id, "auth_write_done", "");
    let config_cleanup_warning = if profile.api_config.is_none() {
        cleanup_non_api_config_with_timeout(
            app.clone(),
            switch_id.clone(),
            profile_id.clone(),
            path.clone(),
            config_path.clone(),
        )
    } else {
        None
    };

    store.settings.codex_home = Some(path.to_string_lossy().to_string());
    store.settings.current_profile_id = Some(profile_id.clone());
    store.profiles[idx].usage.last_used_at = Some(now_string());
    store.profiles[idx].updated_at = now_string();
    push_event(
        &mut store,
        "info",
        &format!("已写入 Codex auth.json：{}", profile.alias),
    );
    if let Some(warning) = config_cleanup_warning {
        push_event(&mut store, "warn", &warning);
    }
    if !codex_running {
        repair_codex_session_visibility_after_switch(
            &app,
            &mut store,
            &switch_id,
            &profile_id,
            &path,
        );
        carry_codex_local_projects_after_switch(
            &app,
            &mut store,
            &switch_id,
            &profile_id,
            &path,
            &auth_json,
        );
    }
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "store_save_after_write_start",
        "",
    );
    save_store(&app, &store)?;
    append_switch_diagnostic(
        &app,
        &switch_id,
        &profile_id,
        "store_save_after_write_done",
        "",
    );

    let mut restart_message = None;
    if codex_running && force {
        let mut relaunch_guard = CodexRelaunchGuard::default();
        append_switch_diagnostic(&app, &switch_id, &profile_id, "codex_terminate_start", "");
        match terminate_codex_processes(&codex_runtime) {
            Ok(()) => {
                append_switch_diagnostic(&app, &switch_id, &profile_id, "codex_terminate_done", "");
                repair_codex_session_visibility_after_switch(
                    &app,
                    &mut store,
                    &switch_id,
                    &profile_id,
                    &path,
                );
                carry_codex_local_projects_after_switch(
                    &app,
                    &mut store,
                    &switch_id,
                    &profile_id,
                    &path,
                    &auth_json,
                );
                relaunch_guard.arm(
                    codex_runtime.clone(),
                    Some(store.settings.probe_proxy.clone()),
                );
                append_switch_diagnostic(&app, &switch_id, &profile_id, "codex_relaunch_start", "");
                match relaunch_guard.relaunch() {
                    Ok(()) => {
                        append_switch_diagnostic(
                            &app,
                            &switch_id,
                            &profile_id,
                            "codex_relaunch_done",
                            "",
                        );
                        thread::sleep(Duration::from_millis(800));
                        if let Err(error) = verify_auth_json_written(&auth_path, &auth_json) {
                            push_event(
                                &mut store,
                                "warn",
                                &format!("切换后 auth.json 校验失败：{error}"),
                            );
                            save_store(&app, &store)?;
                            return Err(error);
                        }
                        restart_message = Some("已强制切换并重启 Codex".to_string());
                        push_event(
                            &mut store,
                            "info",
                            &format!("已切换到账号 {}，并重启 Codex", profile.alias),
                        );
                    }
                    Err(error) => {
                        append_switch_diagnostic(
                            &app,
                            &switch_id,
                            &profile_id,
                            "codex_relaunch_failed",
                            &error,
                        );
                        restart_message = Some(format!("已切换账号，但重启 Codex 失败：{error}"));
                        push_event(
                            &mut store,
                            "warn",
                            &format!("已切换到账号 {}，但重启 Codex 失败：{error}", profile.alias),
                        );
                    }
                }
            }
            Err(error) => {
                append_switch_diagnostic(
                    &app,
                    &switch_id,
                    &profile_id,
                    "codex_terminate_failed",
                    &error,
                );
                restart_message = Some(format!(
                    "已写入账号，但关闭 Codex 失败；请手动重启 Codex：{error}"
                ));
                push_event(
                    &mut store,
                    "warn",
                    &format!("已写入账号 {}，但关闭 Codex 失败：{error}", profile.alias),
                );
                if let Err(error) = verify_auth_json_written(&auth_path, &auth_json) {
                    push_event(
                        &mut store,
                        "warn",
                        &format!("切换后 auth.json 校验失败：{error}"),
                    );
                    save_store(&app, &store)?;
                    return Err(error);
                }
            }
        }
    }
    if restart_message.is_none() {
        push_event(
            &mut store,
            "info",
            &format!("已切换到账号 {}", profile.alias),
        );
    }
    append_switch_diagnostic(&app, &switch_id, &profile_id, "final_store_save_start", "");
    save_store(&app, &store)?;
    if !codex_running {
        append_switch_diagnostic(
            &app,
            &switch_id,
            &profile_id,
            "codex_launch_after_switch_start",
            "client was not running before switch",
        );
        let launch_snapshot = detect_codex_launch_target(&path);
        match relaunch_codex_processes(&launch_snapshot, Some(&store.settings.probe_proxy)) {
            Ok(()) => {
                append_switch_diagnostic(
                    &app,
                    &switch_id,
                    &profile_id,
                    "codex_launch_after_switch_done",
                    format!("launch_kind={:?}", launch_snapshot.launch_kind()),
                );
                restart_message = Some("账号已切换并打开 Codex/ChatGPT".to_string());
            }
            Err(error) => {
                append_switch_diagnostic(
                    &app,
                    &switch_id,
                    &profile_id,
                    "codex_launch_after_switch_failed",
                    &error,
                );
                restart_message = Some(format!(
                    "账号已切换，但无法自动打开 Codex/ChatGPT：{error}。请手动启动应用。"
                ));
            }
        }
    }
    append_switch_diagnostic(&app, &switch_id, &profile_id, "done", "");

    Ok(SwitchResult {
        profile_id,
        backup_path: backup_path.map(|p| p.to_string_lossy().to_string()),
        codex_running,
        message: if let Some(message) = restart_message {
            message
        } else if codex_running {
            "已切换，但检测到 Codex 进程正在运行，当前会话可能仍使用旧账号".to_string()
        } else {
            "已切换当前 Codex 账号".to_string()
        },
    })
}

pub(crate) fn repair_codex_session_visibility_after_switch(
    app: &AppHandle,
    store: &mut AppStore,
    switch_id: &str,
    profile_id: &str,
    codex_home: &Path,
) {
    append_switch_diagnostic(
        app,
        switch_id,
        profile_id,
        "session_visibility_repair_start",
        codex_home.to_string_lossy(),
    );
    match codex_sessions::repair_session_visibility_for_current_provider(codex_home) {
        Ok(report) => {
            append_switch_diagnostic(
                app,
                switch_id,
                profile_id,
                "session_visibility_repair_done",
                format!(
                    "provider={}, checked={}, updated={}, skipped={}",
                    report.target_provider,
                    report.checked_databases,
                    report.updated_rows,
                    report.skipped_databases
                ),
            );
            if report.changed() {
                push_event(store, "info", &report.summary());
            } else if report.skipped_databases > 0 {
                push_event(store, "warn", &report.summary());
            }
        }
        Err(error) => {
            append_switch_diagnostic(
                app,
                switch_id,
                profile_id,
                "session_visibility_repair_failed",
                &error,
            );
            push_event(
                store,
                "warn",
                &format!("Codex 会话可见性修复失败，切换已继续: {error}"),
            );
        }
    }
}

/// 在 Codex 重新启动前同步目标账号的侧栏项目和 App Server 项目索引。
/// 只在 Codex 已退出时调用，失败不影响切换。
pub(crate) fn carry_codex_local_projects_after_switch(
    app: &AppHandle,
    store: &mut AppStore,
    switch_id: &str,
    profile_id: &str,
    codex_home: &Path,
    auth_json: &str,
) {
    append_switch_diagnostic(
        app,
        switch_id,
        profile_id,
        "local_projects_carry_start",
        codex_home.to_string_lossy(),
    );
    match codex_desktop_state::carry_local_projects_for_auth(codex_home, auth_json) {
        Ok(report) => {
            append_switch_diagnostic(
                app,
                switch_id,
                profile_id,
                "local_projects_carry_done",
                format!(
                    "outcome={:?}, added={}, removed={}, threads={}, indexed={}, total={}",
                    report.outcome,
                    report.projects_added,
                    report.projects_removed,
                    report.threads_regrouped,
                    report.threads_indexed,
                    report.total_projects
                ),
            );
            if report.changed() {
                push_event(store, "info", &report.summary());
            }
        }
        Err(error) => {
            append_switch_diagnostic(
                app,
                switch_id,
                profile_id,
                "local_projects_carry_failed",
                &error,
            );
            push_event(
                store,
                "warn",
                &format!("Codex 本地项目同步失败，切换已继续: {error}"),
            );
        }
    }
}
