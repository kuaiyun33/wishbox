use super::*;

pub(crate) fn store_view(store: AppStore) -> StoreView {
    StoreView {
        settings: store.settings,
        profiles: store
            .profiles
            .into_iter()
            .map(|p| AccountProfileView {
                id: p.id,
                alias: p.alias,
                note: p.note,
                enabled: p.enabled,
                priority: p.priority,
                cooldown_until: p.cooldown_until,
                quota_rule: p.quota_rule,
                summary: p.summary,
                api_config: p.api_config,
                usage_reset_safety: usage_reset_safety(&p.usage),
                usage: p.usage,
                route_health: p.route_health,
                created_at: p.created_at,
                updated_at: p.updated_at,
            })
            .collect(),
        events: store.events,
    }
}

pub(crate) fn delete_profile_from_store(
    store: &mut AppStore,
    profile_id: &str,
) -> Result<String, String> {
    let idx = store
        .profiles
        .iter()
        .position(|p| p.id == profile_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    let alias = store.profiles[idx].alias.clone();
    store.profiles.remove(idx);
    if store.settings.current_profile_id.as_deref() == Some(profile_id) {
        store.settings.current_profile_id = None;
    }
    Ok(alias)
}

pub(crate) fn load_store(app: &AppHandle) -> Result<AppStore, String> {
    let _guard = STORE_IO_MUTEX.lock().map_err(display_err)?;
    read_store_unlocked(app)
}

pub(crate) fn save_store(app: &AppHandle, store: &AppStore) -> Result<(), String> {
    let _guard = STORE_IO_MUTEX.lock().map_err(display_err)?;
    let result = write_store_unlocked(app, store);
    if result.is_ok() {
        runtime::SETTINGS_CHANGED.notify_one();
        if let Some(event) = store.events.first() {
            append_app_log(app, &event.level, &event.message);
        }
    }
    result
}

pub(crate) fn mutate_store<T>(
    app: &AppHandle,
    update: impl FnOnce(&mut AppStore) -> Result<T, String>,
) -> Result<T, String> {
    let _guard = STORE_IO_MUTEX.lock().map_err(display_err)?;
    let mut store = read_store_unlocked(app)?;
    let result = update(&mut store)?;
    write_store_unlocked(app, &store)?;
    Ok(result)
}

pub(crate) fn read_store_unlocked(app: &AppHandle) -> Result<AppStore, String> {
    let path = app_data_dir(app)?.join(STORE_FILE);
    if !path.exists() {
        let recovery_path = path.with_file_name(STORE_RECOVERY_FILE);
        if recovery_path.exists() {
            let recovery_summary = fs::read_to_string(&recovery_path)
                .ok()
                .and_then(|text| serde_json::from_str::<AppStore>(&text).ok())
                .map(|store| store_snapshot_summary(&store))
                .unwrap_or_else(|| "unparseable_or_unavailable".to_string());
            append_app_log(
                app,
                "warn",
                &format!(
                    "store_recovery_start reason=primary_store_missing source={} target={} source_metadata={} recovery_candidate={recovery_summary}",
                    recovery_path.display(),
                    path.display(),
                    file_metadata_summary(&recovery_path)
                ),
            );
            if let Err(error) = fs::copy(&recovery_path, &path) {
                append_app_log(
                    app,
                    "error",
                    &format!(
                        "store_recovery_failed source={} target={} error={error}",
                        recovery_path.display(),
                        path.display()
                    ),
                );
                return Err(display_err(error));
            }
            append_app_log(
                app,
                "warn",
                &format!(
                    "store_recovery_complete reason=primary_store_missing restored={recovery_summary}"
                ),
            );
        } else {
            let store = AppStore::default();
            append_app_log(
                app,
                "info",
                &format!(
                    "store_initialize_first_run primary={} recovery={} action=persist_default_store",
                    path.display(),
                    recovery_path.display()
                ),
            );
            initialize_default_store_files(&path, &store)?;
            append_app_log(
                app,
                "info",
                &format!(
                    "store_initialized summary={} primary_metadata={} recovery_metadata={}",
                    store_snapshot_summary(&store),
                    file_metadata_summary(&path),
                    file_metadata_summary(&recovery_path)
                ),
            );
            return Ok(store);
        }
    }
    let text = fs::read_to_string(&path).map_err(|error| {
        append_app_log(
            app,
            "error",
            &format!("store_read_failed path={} error={error}", path.display()),
        );
        display_err(error)
    })?;
    let store: AppStore = serde_json::from_str(&text).map_err(|error| {
        append_app_log(
            app,
            "error",
            &format!(
                "store_parse_failed path={} bytes={} error={error}",
                path.display(),
                text.len()
            ),
        );
        display_err(error)
    })?;
    Ok(store)
}

pub(crate) fn initialize_default_store_files(path: &Path, store: &AppStore) -> Result<(), String> {
    let recovery_path = path.with_file_name(STORE_RECOVERY_FILE);
    if path.exists() || recovery_path.exists() {
        return Err(
            "refusing to initialize store when primary or recovery file already exists".to_string(),
        );
    }
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(store).map_err(display_err)?;
    write_private_file(&tmp, text.as_bytes()).map_err(display_err)?;
    fs::rename(&tmp, path).map_err(display_err)?;
    fs::copy(path, &recovery_path).map_err(display_err)?;
    Ok(())
}

pub(crate) fn write_store_unlocked(app: &AppHandle, store: &AppStore) -> Result<(), String> {
    let path = app_data_dir(app)?.join(STORE_FILE);
    let candidate_summary = store_snapshot_summary(store);
    let mut committed_delta = "initial_store".to_string();
    append_app_log(
        app,
        "debug",
        &format!("store_write_prepare candidate={candidate_summary}"),
    );
    if path.exists() {
        let current_text = fs::read_to_string(&path).map_err(display_err)?;
        let current: AppStore = serde_json::from_str(&current_text).map_err(display_err)?;
        committed_delta = store_profile_delta(&current, store);
        append_app_log(
            app,
            "debug",
            &format!(
                "store_write_compare trigger={} profile_delta={} current={} candidate={}",
                store_trigger_summary(store),
                store_profile_delta(&current, store),
                store_snapshot_summary(&current),
                candidate_summary
            ),
        );
        if is_dangerous_store_regression(&current, store) {
            append_app_log(
                app,
                "error",
                &format!(
                    "store_write_blocked reason=dangerous_regression current={} candidate={}",
                    store_snapshot_summary(&current),
                    candidate_summary
                ),
            );
            append_app_log(
                app,
                "error",
                "已阻止疑似空状态覆盖：保留现有账号、代理和多设备共享设置",
            );
            return Err(
                "检测到异常状态回退，已阻止覆盖本地账号库；请重新打开 Switcher 后重试".to_string(),
            );
        }
    }
    let tmp = path.with_extension("json.tmp");
    let store = store.clone();
    let text = serde_json::to_string_pretty(&store).map_err(display_err)?;
    write_private_file(&tmp, text.as_bytes()).map_err(|error| {
        append_app_log(
            app,
            "error",
            &format!(
                "store_write_temp_failed path={} error={error}",
                tmp.display()
            ),
        );
        display_err(error)
    })?;
    #[cfg(windows)]
    if path.exists() {
        if let Err(error) = fs::remove_file(&path) {
            append_app_log(
                app,
                "error",
                &format!(
                    "store_write_primary_remove_failed path={} temp={} error={error}",
                    path.display(),
                    tmp.display()
                ),
            );
            return Err(display_err(error));
        }
    }
    fs::rename(&tmp, &path).map_err(|error| {
        append_app_log(
            app,
            "error",
            &format!(
                "store_write_primary_rename_failed temp={} target={} error={error}",
                tmp.display(),
                path.display()
            ),
        );
        display_err(error)
    })?;
    let recovery_path = path.with_file_name(STORE_RECOVERY_FILE);
    fs::copy(&path, &recovery_path).map_err(|error| {
        append_app_log(
            app,
            "error",
            &format!(
                "store_write_recovery_snapshot_failed primary={} recovery={} error={error}",
                path.display(),
                recovery_path.display()
            ),
        );
        display_err(error)
    })?;
    append_app_log(
        app,
        "info",
        &format!(
            "store_write_committed trigger={} profile_delta={} summary={candidate_summary}",
            store_trigger_summary(&store),
            committed_delta
        ),
    );
    Ok(())
}

pub(crate) fn store_trigger_summary(store: &AppStore) -> String {
    store
        .events
        .first()
        .map(|event| format!("{}:{}", event.level, event.message))
        .unwrap_or_else(|| "no_store_event".to_string())
}

pub(crate) fn store_profile_delta(current: &AppStore, candidate: &AppStore) -> String {
    let old = current
        .profiles
        .iter()
        .map(|profile| profile.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    let new = candidate
        .profiles
        .iter()
        .map(|profile| profile.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    let added = candidate
        .profiles
        .iter()
        .filter(|profile| !old.contains(profile.id.as_str()))
        .map(|profile| profile.alias.as_str())
        .take(20)
        .collect::<Vec<_>>();
    let removed = current
        .profiles
        .iter()
        .filter(|profile| !new.contains(profile.id.as_str()))
        .map(|profile| profile.alias.as_str())
        .take(20)
        .collect::<Vec<_>>();
    format!("added={added:?} removed={removed:?}")
}

pub(crate) fn file_metadata_summary(path: &Path) -> String {
    fs::metadata(path)
        .map(|metadata| {
            format!(
                "exists=true bytes={} modified={:?}",
                metadata.len(),
                metadata.modified().ok()
            )
        })
        .unwrap_or_else(|_| "exists=false".to_string())
}

/// A normal account deletion only changes the profile list.  A stale/default
/// snapshot, on the other hand, clears profiles and every credential-bearing
/// setting together.  Do not let a background worker overwrite real data with
/// that shape of state.
pub(crate) fn load_master_key(app: &AppHandle) -> Result<[u8; 32], String> {
    let data_dir = app_data_dir(app)?;
    let key_path = data_dir.join(LOCAL_KEY_FILE);
    let keyring_entry =
        if cfg!(debug_assertions) && std::env::var_os("WISHBOX_ACCOUNTS_TEST_DIR").is_some() {
            None
        } else {
            keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).ok()
        };

    if let Some(entry) = keyring_entry.as_ref() {
        if let Ok(secret) = entry.get_password() {
            if let Some(key) = decode_master_key(&secret) {
                return Ok(key);
            }
        }
    }

    // Older installations may have fallen back to a local key file when the
    // system credential store was temporarily unavailable. Always try it
    // before creating a new key, and promote it back into the keyring when
    // possible.
    if key_path.exists() {
        let bytes = fs::read(&key_path).map_err(display_err)?;
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            if let Some(entry) = keyring_entry.as_ref() {
                let _ = entry.set_password(&STANDARD.encode(key));
            }
            return Ok(key);
        }
    }

    // Never silently replace a missing/inaccessible key when encrypted data
    // already exists. Doing so makes every later decrypt fail with the opaque
    // `aead::Error` and hides the real Keychain permission/recovery problem.
    if store_contains_encrypted_data(&data_dir.join(STORE_FILE)) {
        return Err(local_key_unavailable_message().to_string());
    }

    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    if let Some(entry) = keyring_entry.as_ref() {
        if entry.set_password(&STANDARD.encode(key)).is_ok() {
            return Ok(key);
        }
    }
    write_private_file(&key_path, &key).map_err(display_err)?;
    Ok(key)
}

pub(crate) fn decode_master_key(secret: &str) -> Option<[u8; 32]> {
    let bytes = STANDARD.decode(secret).ok()?;
    let mut key = [0u8; 32];
    (bytes.len() == key.len()).then(|| {
        key.copy_from_slice(&bytes);
        key
    })
}

/// 写入仅当前系统用户可读写的敏感文件
pub(crate) fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.sync_all()
}

pub(crate) fn store_contains_encrypted_data(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    value_contains_encrypted_data(&value)
}

pub(crate) fn value_contains_encrypted_data(value: &Value) -> bool {
    match value {
        Value::Object(object) => {
            let is_envelope = object.get("alg").and_then(Value::as_str) == Some("AES-256-GCM")
                && object.get("nonce").and_then(Value::as_str).is_some()
                && object.get("ciphertext").and_then(Value::as_str).is_some();
            is_envelope || object.values().any(value_contains_encrypted_data)
        }
        Value::Array(values) => values.iter().any(value_contains_encrypted_data),
        _ => false,
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn local_key_unavailable_message() -> &'static str {
    "无法读取本地存储密钥。请在 macOS 钥匙串中允许随心百宝访问“app.wishbox.desktop.codex-accounts / profiles”，然后重试；若该项已丢失，请使用迁移包恢复或重新登录账号。"
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn local_key_unavailable_message() -> &'static str {
    "无法读取本地存储密钥。请检查系统凭据存储权限后重试；若密钥已丢失，请使用迁移包恢复或重置本机数据。"
}

#[cfg(target_os = "macos")]
pub(crate) fn local_key_mismatch_message() -> &'static str {
    "本地存储密钥与加密数据不匹配。请检查 macOS 钥匙串访问权限；若密钥已丢失，请重新登录账号或使用迁移包恢复。"
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn local_key_mismatch_message() -> &'static str {
    "本地存储密钥与加密数据不匹配。请检查系统凭据存储权限；若密钥已丢失，请重新登录账号或使用迁移包恢复。"
}

pub(crate) fn encrypt_secret(plaintext: &[u8], key: &[u8; 32]) -> Result<SecretEnvelope, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(display_err)?;
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), plaintext)
        .map_err(display_err)?;
    Ok(SecretEnvelope {
        v: 1,
        alg: "AES-256-GCM".to_string(),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(ciphertext),
    })
}

pub(crate) fn decrypt_secret(envelope: &SecretEnvelope, key: &[u8; 32]) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(display_err)?;
    let nonce = STANDARD.decode(&envelope.nonce).map_err(display_err)?;
    if nonce.len() != 12 {
        return Err("加密数据随机数长度无效，迁移包或账号库可能已损坏".to_string());
    }
    let ciphertext = STANDARD.decode(&envelope.ciphertext).map_err(display_err)?;
    cipher
        .decrypt(Nonce::from_slice(&nonce), ciphertext.as_ref())
        .map_err(|_| local_key_mismatch_message().to_string())
}

pub(crate) fn encrypt_export(plaintext: &[u8], password: &str) -> Result<ExportEnvelope, String> {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), &salt, &mut key)
        .map_err(display_err)?;
    let secret = encrypt_secret(plaintext, &key)?;
    Ok(ExportEnvelope {
        format: EXPORT_FORMAT.to_string(),
        version: EXPORT_VERSION,
        kdf: "argon2id-default".to_string(),
        salt: STANDARD.encode(salt),
        nonce: secret.nonce,
        ciphertext: secret.ciphertext,
    })
}

pub(crate) fn decrypt_export(envelope: ExportEnvelope, password: &str) -> Result<Vec<u8>, String> {
    if envelope.format != EXPORT_FORMAT {
        return Err("不是 Codex Switcher 迁移包".to_string());
    }
    let salt = STANDARD.decode(envelope.salt).map_err(display_err)?;
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), &salt, &mut key)
        .map_err(display_err)?;
    decrypt_secret(
        &SecretEnvelope {
            v: envelope.version,
            alg: "AES-256-GCM".to_string(),
            nonce: envelope.nonce,
            ciphertext: envelope.ciphertext,
        },
        &key,
    )
}

pub(crate) fn app_data_root(app: &AppHandle) -> Result<PathBuf, String> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("WISHBOX_ACCOUNTS_TEST_DIR") {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err("Test data directory must be absolute".into());
        }
        return Ok(path);
    }
    Ok(app
        .path()
        .app_data_dir()
        .map_err(display_err)?
        .join("codex-accounts"))
}
pub(crate) fn app_data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let path = app_data_root(app)?;
    fs::create_dir_all(&path).map_err(display_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).map_err(display_err)?;
    }
    Ok(path)
}
pub(crate) fn store_snapshot_summary(store: &AppStore) -> String {
    format!(
        "profiles={} proxy_enabled={} current_profile={}",
        store.profiles.len(),
        store.settings.probe_proxy.enabled,
        store.settings.current_profile_id.is_some()
    )
}
pub(crate) fn is_dangerous_store_regression(current: &AppStore, candidate: &AppStore) -> bool {
    current.profiles.len() >= 2
        && candidate.profiles.len() <= 1
        && current.settings.probe_proxy.enabled
        && !candidate.settings.probe_proxy.enabled
        && candidate.settings.probe_proxy.url.is_empty()
}
