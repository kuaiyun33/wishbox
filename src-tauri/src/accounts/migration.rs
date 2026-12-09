use super::*;

pub(crate) fn export_all_accounts_bundle(
    app: AppHandle,
    output_path: String,
    password: String,
    include_conversations: bool,
    profile_ids: Option<Vec<String>>,
) -> Result<BundleManifest, String> {
    if !password.is_empty() && password.len() < 8 {
        return Err("导出口令至少需要 8 位；如需明文导出请留空".to_string());
    }
    let store = load_store(&app)?;
    let key = load_master_key(&app)?;
    let codex_home = resolve_codex_home(&app, store.settings.codex_home.clone())?;
    let profiles = select_profiles_for_export(&store.profiles, profile_ids.as_deref(), false)?;
    let (source_device_name, source_device_ip) = (String::new(), None::<String>);
    let export_profiles = profiles
        .into_iter()
        .map(|p| {
            let auth_json = String::from_utf8(decrypt_secret(&p.encrypted_auth_json, &key)?)
                .map_err(|e| e.to_string())?;
            Ok(ExportProfile {
                id: p.id.clone(),
                alias: p.alias.clone(),
                note: p.note.clone(),
                enabled: p.enabled,
                priority: p.priority,
                cooldown_until: p.cooldown_until.clone(),
                quota_rule: p.quota_rule.clone(),
                summary: p.summary.clone(),
                auth_json,
                api_config: p.api_config.clone(),
                usage: p.usage.clone(),
                source_device_name: Some(source_device_name.clone()),
                source_device_ip: source_device_ip.clone(),
                created_at: p.created_at.clone(),
                updated_at: p.updated_at.clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    let files = collect_bundle_files(&codex_home, include_conversations)?;
    let metas = files
        .iter()
        .map(|f| BundleFileMeta {
            path: f.path.clone(),
            sha256: f.sha256.clone(),
            bytes: STANDARD
                .decode(&f.bytes_base64)
                .map(|b| b.len() as u64)
                .unwrap_or(0),
        })
        .collect::<Vec<_>>();

    let manifest = BundleManifest {
        format: EXPORT_FORMAT.to_string(),
        version: EXPORT_VERSION,
        exported_at: now_string(),
        platform: std::env::consts::OS.to_string(),
        profile_count: export_profiles.len(),
        include_conversations,
        files: metas,
    };
    let mut export_settings = store.settings.clone();
    export_settings.routing.enabled = false;
    export_settings.routing.applied_to_codex = false;
    export_settings.routing.encrypted_access_key = None;

    let payload = BundlePayload {
        manifest,
        settings: export_settings,
        profiles: export_profiles,
        files,
    };

    let zip_bytes = zip_payload(&payload)?;
    if password.is_empty() {
        fs::write(&output_path, zip_bytes).map_err(display_err)?;
    } else {
        let encrypted = encrypt_export(&zip_bytes, &password)?;
        let bytes = serde_json::to_vec_pretty(&encrypted).map_err(display_err)?;
        fs::write(&output_path, bytes).map_err(display_err)?;
    }

    Ok(payload.manifest)
}

pub(crate) fn select_profiles_for_export<'a>(
    profiles: &'a [AccountProfile],
    profile_ids: Option<&[String]>,
    allow_empty: bool,
) -> Result<Vec<&'a AccountProfile>, String> {
    let Some(profile_ids) = profile_ids else {
        if profiles.is_empty() && !allow_empty {
            return Err("请选择至少一个账号导出".to_string());
        }
        return Ok(profiles.iter().collect());
    };
    let requested = profile_ids
        .iter()
        .map(|id| id.trim())
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();
    if requested.is_empty() && !allow_empty {
        return Err("请选择至少一个账号导出".to_string());
    }
    if let Some(missing_id) = requested
        .iter()
        .find(|id| !profiles.iter().any(|profile| profile.id.as_str() == **id))
    {
        return Err(format!("导出账号不存在: {}", missing_id));
    }
    Ok(profiles
        .iter()
        .filter(|profile| requested.iter().any(|id| profile.id.as_str() == *id))
        .collect())
}

pub(crate) fn preview_bundle(
    bundle_path: String,
    password: String,
) -> Result<BundleManifest, String> {
    let payload = read_bundle(&bundle_path, &password)?;
    Ok(payload.manifest)
}

pub(crate) fn import_accounts_bundle(
    app: AppHandle,
    bundle_path: String,
    password: String,
    restore_conversations: bool,
    codex_home: Option<String>,
) -> Result<ImportResult, String> {
    let payload = read_bundle(&bundle_path, &password)?;
    let key = load_master_key(&app)?;
    let mut store = load_store(&app)?;
    append_app_log(
        &app,
        "info",
        &format!(
            "migration_import_start source={} payload_profiles={} payload_files={} before={}",
            bundle_path,
            payload.profiles.len(),
            payload.files.len(),
            store_snapshot_summary(&store)
        ),
    );
    let target_codex_home = resolve_codex_home(&app, codex_home)?;
    fs::create_dir_all(&target_codex_home).map_err(|error| {
        format!(
            "无法创建导入目录 {}：{}",
            target_codex_home.display(),
            error
        )
    })?;

    let mut imported = 0usize;
    let mut skipped_expired_profiles = 0usize;
    let mut source_devices = Vec::<String>::new();
    for profile in &payload.profiles {
        let label = match (
            profile.source_device_name.as_deref(),
            profile.source_device_ip.as_deref(),
        ) {
            (Some(name), Some(ip)) => format!("{name} ({ip})"),
            (Some(name), None) => name.to_string(),
            (None, Some(ip)) => ip.to_string(),
            (None, None) => String::new(),
        };
        if !label.is_empty() && !source_devices.contains(&label) {
            source_devices.push(label);
        }
    }
    for profile in payload.profiles {
        let existing_index = store.profiles.iter().position(|p| {
            p.id == profile.id
                || (p.summary.account_id.is_some()
                    && p.summary.account_id == profile.summary.account_id)
        });
        if profile_auth_is_expired_or_invalid(
            &profile.summary,
            &profile.usage,
            profile.api_config.as_ref(),
        ) && existing_index
            .map(|idx| {
                !profile_auth_is_expired_or_invalid(
                    &store.profiles[idx].summary,
                    &store.profiles[idx].usage,
                    store.profiles[idx].api_config.as_ref(),
                )
            })
            .unwrap_or(false)
        {
            skipped_expired_profiles += 1;
            continue;
        }
        let encrypted_auth_json = encrypt_secret(profile.auth_json.as_bytes(), &key)?;
        let local_profile = AccountProfile {
            id: profile.id,
            alias: profile.alias,
            note: profile.note,
            enabled: profile.enabled,
            priority: profile.priority,
            cooldown_until: profile.cooldown_until,
            quota_rule: profile.quota_rule,
            summary: profile.summary,
            encrypted_auth_json,
            api_config: profile.api_config,
            usage: profile.usage,
            route_health: RouteHealth::default(),
            source_device_name: profile.source_device_name,
            source_device_ip: profile.source_device_ip,
            created_at: profile.created_at,
            updated_at: now_string(),
        };
        if let Some(idx) = store.profiles.iter().position(|p| {
            p.id == local_profile.id
                || (p.summary.account_id.is_some()
                    && p.summary.account_id == local_profile.summary.account_id)
        }) {
            store.profiles[idx] = local_profile;
        } else {
            store.profiles.push(local_profile);
        }
        imported += 1;
    }

    let mut restored = 0usize;
    let mut skipped_conversations = 0usize;
    let mut skipped_cross_platform_config = false;
    for file in payload.files {
        if is_conversation_path(&file.path) && !restore_conversations {
            skipped_conversations += 1;
            continue;
        }
        if is_excluded_path(&file.path) {
            continue;
        }
        let bytes = STANDARD.decode(&file.bytes_base64).map_err(display_err)?;
        let sha = hex_sha256(&bytes);
        if sha != file.sha256 {
            return Err(format!("迁移包文件校验失败: {}", file.path));
        }
        let rel = safe_relative_path(&file.path)?;
        let out = target_codex_home.join(&rel);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建导入目录 {}：{}", parent.display(), error))?;
        }
        let is_root_config = rel == Path::new("config.toml");
        if is_root_config {
            if let Ok(incoming_text) = std::str::from_utf8(&bytes)
                && is_cross_platform_codex_config(incoming_text, cfg!(target_os = "windows"))
            {
                let sidecar = target_codex_home.join("config.toml.imported-cross-platform.backup");
                if fs::write(&sidecar, &bytes).is_ok() {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(&sidecar, fs::Permissions::from_mode(0o600));
                    }
                }
                skipped_cross_platform_config = true;
                append_app_log(
                    &app,
                    "warn",
                    &format!(
                        "migration_import_skip_cross_platform_config saved_to={}",
                        sidecar.display()
                    ),
                );
                continue;
            }
            if out.exists() {
                let backup_dir = target_codex_home.join(".account-switcher-backups");
                let _ = fs::create_dir_all(&backup_dir);
                let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S");
                let backup_path = backup_dir.join(format!("config-before-import-{stamp}.toml"));
                let _ = fs::copy(&out, &backup_path);
            }
        }
        fs::write(&out, bytes)
            .map_err(|error| format!("无法写入导入文件 {}：{}", out.display(), error))?;
        restored += 1;
    }

    store.settings.codex_home = Some(target_codex_home.to_string_lossy().to_string());
    if store.settings.current_profile_id.is_none() {
        store.settings.current_profile_id = store.profiles.first().map(|p| p.id.clone());
    }
    push_event(
        &mut store,
        "info",
        &format!("已导入迁移包，恢复 {} 个账号", imported),
    );
    if !source_devices.is_empty() {
        push_event(
            &mut store,
            "info",
            &format!("导入设备来源：{}", source_devices.join("、")),
        );
    }
    if skipped_expired_profiles > 0 {
        push_event(
            &mut store,
            "warn",
            &format!(
                "同步跳过 {} 个已过期或无效账号，保留本机有效账号",
                skipped_expired_profiles
            ),
        );
    }
    if skipped_cross_platform_config {
        push_event(
            &mut store,
            "warn",
            "检测到迁移包中的 config.toml 来自其他操作系统，已跳过覆盖本机配置并另存为 config.toml.imported-cross-platform.backup",
        );
    }
    save_store(&app, &store)?;
    append_app_log(
        &app,
        "info",
        &format!(
            "migration_import_complete imported_profiles={} skipped_expired={} restored_files={} skipped_cross_platform_config={} after={}",
            imported,
            skipped_expired_profiles,
            restored,
            skipped_cross_platform_config,
            store_snapshot_summary(&store)
        ),
    );

    let message = if skipped_cross_platform_config {
        "迁移包已导入（已跳过跨平台 config.toml 覆盖并保留备份）；选择账号后可写入当前机器的 auth.json"
            .to_string()
    } else {
        "迁移包已导入；选择账号后可写入当前机器的 auth.json".to_string()
    };

    Ok(ImportResult {
        imported_profiles: imported,
        restored_files: restored,
        skipped_conversation_files: skipped_conversations,
        skipped_expired_profiles,
        message,
    })
}

/// 检测待导入的 `config.toml` 是否明显来自另一操作系统，避免跨平台导入污染本机路径与 MCP 配置。
pub(crate) fn is_cross_platform_codex_config(raw: &str, target_is_windows: bool) -> bool {
    if target_is_windows {
        let lower_hits = [
            "\"/Users/",
            "'/Users/",
            "\"/Applications/",
            "'/Applications/",
            "\"/Volumes/",
            "'/Volumes/",
            "\"/Library/",
            "'/Library/",
        ];
        return lower_hits.iter().any(|needle| raw.contains(needle));
    }
    if raw.lines().any(|line| line.trim() == "[windows]")
        || raw.contains("\\\\?\\")
        || raw.contains("\\\\.\\pipe\\")
        || raw.contains(".exe\"")
        || raw.contains(".exe'")
    {
        return true;
    }
    // 匹配常见 Windows 盘符路径（例如 'C:\...'、"C:\\..."、[projects.'H:\...']、'C:/...'）
    let bytes = raw.as_bytes();
    for i in 1..bytes.len().saturating_sub(1) {
        if bytes[i] == b':' && bytes[i - 1].is_ascii_alphabetic() {
            let prev_is_delim = i == 1
                || matches!(
                    bytes[i - 2],
                    b'"' | b'\'' | b' ' | b'\t' | b'=' | b'[' | b',' | b';'
                );
            let next_is_sep = bytes[i + 1] == b'\\' || bytes[i + 1] == b'/';
            if prev_is_delim && next_is_sep {
                return true;
            }
        }
    }
    false
}

pub(crate) fn collect_bundle_files(
    codex_home: &Path,
    include_conversations: bool,
) -> Result<Vec<BundleFile>, String> {
    let mut files = Vec::new();
    let roots = migratable_roots(include_conversations);
    for root in roots {
        let path = codex_home.join(root);
        if !path.exists() {
            continue;
        }
        if path.is_file() {
            push_bundle_file(codex_home, &path, &mut files)?;
        } else {
            for entry in WalkDir::new(&path).into_iter().filter_map(Result::ok) {
                let p = entry.path();
                if p.is_file() {
                    push_bundle_file(codex_home, p, &mut files)?;
                }
            }
        }
    }
    Ok(files)
}

pub(crate) fn push_bundle_file(
    codex_home: &Path,
    path: &Path,
    files: &mut Vec<BundleFile>,
) -> Result<(), String> {
    let rel = path.strip_prefix(codex_home).map_err(display_err)?;
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if is_excluded_path(&rel_str) {
        return Ok(());
    }
    let bytes = fs::read(path).map_err(display_err)?;
    files.push(BundleFile {
        path: rel_str,
        sha256: hex_sha256(&bytes),
        bytes_base64: STANDARD.encode(bytes),
    });
    Ok(())
}

pub(crate) fn migratable_roots(include_conversations: bool) -> Vec<&'static str> {
    let mut roots = vec!["config.toml", "rules", "memories"];
    if include_conversations {
        roots.extend([
            "sessions",
            "archived_sessions",
            "session_index.jsonl",
            "sqlite",
            "logs_2.sqlite",
            "logs_2.sqlite-shm",
            "logs_2.sqlite-wal",
            "state_5.sqlite",
            "state_5.sqlite-shm",
            "state_5.sqlite-wal",
        ]);
    }
    roots
}

pub(crate) fn excluded_roots() -> Vec<&'static str> {
    vec![
        "installation_id",
        "cap_sid",
        ".sandbox",
        ".sandbox-bin",
        ".sandbox-secrets",
        ".tmp",
        "tmp",
        "sandbox.log",
        "log",
    ]
}

pub(crate) fn is_excluded_path(path: &str) -> bool {
    if path
        .split('/')
        .any(|component| component.eq_ignore_ascii_case(".git"))
    {
        return true;
    }
    let first = path.split('/').next().unwrap_or(path);
    excluded_roots().contains(&first)
}

pub(crate) fn is_conversation_path(path: &str) -> bool {
    codex_sessions::is_conversation_metadata_path(path)
}

pub(crate) fn safe_relative_path(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path);
    if p.is_absolute() || path.contains("..") {
        return Err(format!("迁移包包含不安全路径: {}", path));
    }
    Ok(p)
}

pub(crate) fn zip_payload(payload: &BundlePayload) -> Result<Vec<u8>, String> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    writer
        .start_file("bundle.json", options)
        .map_err(display_err)?;
    let json = serde_json::to_vec(payload).map_err(display_err)?;
    writer.write_all(&json).map_err(display_err)?;
    let cursor = writer.finish().map_err(display_err)?;
    Ok(cursor.into_inner())
}

pub(crate) fn read_bundle(path: &str, password: &str) -> Result<BundlePayload, String> {
    let bytes = fs::read(path).map_err(|error| format!("无法读取迁移包 {}：{}", path, error))?;
    if let Ok(payload) = read_payload_zip(&bytes) {
        return Ok(payload);
    }

    let envelope: ExportEnvelope = serde_json::from_slice(&bytes)
        .map_err(|_| "迁移包格式不正确，既不是明文 zip，也不是加密迁移包".to_string())?;
    if password.is_empty() {
        return Err("该迁移包已加密，请输入迁移包口令".to_string());
    }
    let zip_bytes = decrypt_export(envelope, password)?;
    read_payload_zip(&zip_bytes)
}

pub(crate) fn read_payload_zip(zip_bytes: &[u8]) -> Result<BundlePayload, String> {
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes.to_vec())).map_err(display_err)?;
    let mut file = archive.by_name("bundle.json").map_err(display_err)?;
    let mut json = Vec::new();
    file.read_to_end(&mut json).map_err(display_err)?;
    let payload: BundlePayload = serde_json::from_slice(&json).map_err(display_err)?;
    if payload.manifest.format != EXPORT_FORMAT || payload.manifest.version != EXPORT_VERSION {
        return Err("迁移包版本不兼容".to_string());
    }
    Ok(payload)
}

pub(crate) fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}
