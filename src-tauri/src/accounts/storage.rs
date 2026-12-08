use super::*;

const STORE_LOCK_FILE: &str = "store.json.lock";

struct StoreFileLock(fs::File);

impl Drop for StoreFileLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

/// 单次写盘提交结果，用于决定是否唤醒后台循环及测试校验日志行为
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoreWriteOutcome {
    pub(crate) should_notify_runtime: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) logged_events: Vec<(String, String)>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) trigger: String,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) has_profile_delta: bool,
}

fn debug_store_log_enabled() -> bool {
    std::env::var("WISHBOX_DEBUG_STORE_LOG")
        .ok()
        .is_some_and(|value| value.trim() == "1")
}

/// 在获取进程内 `STORE_IO_MUTEX` 之后加跨进程排他文件锁，防止双开并发写盘互相覆盖
fn lock_store_file(data_dir: &Path) -> Result<StoreFileLock, String> {
    let lock_path = data_dir.join(STORE_LOCK_FILE);
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(display_err)?;
    fs2::FileExt::lock_exclusive(&file).map_err(display_err)?;
    Ok(StoreFileLock(file))
}

fn unique_store_temp_path(data_dir: &Path) -> PathBuf {
    data_dir.join(format!(
        "store.json.tmp.{}.{}",
        std::process::id(),
        Uuid::new_v4()
    ))
}

/// 提取本次写盘相较磁盘旧快照新增的前缀事件（按 `store.events` 从新到旧顺序返回）
pub(crate) fn detect_new_events<'a>(
    current: Option<&AppStore>,
    candidate: &'a AppStore,
) -> Vec<&'a AppEvent> {
    let Some(prev) = current else {
        return candidate.events.iter().collect();
    };
    let Some(prev_head) = prev.events.first() else {
        return candidate.events.iter().collect();
    };
    if candidate.events.first() == Some(prev_head) {
        return Vec::new();
    }
    candidate
        .events
        .iter()
        .take_while(|event| *event != prev_head)
        .filter(|event| !prev.events.contains(*event))
        .collect()
}

/// 仅当 settings 实质变化或 profiles 集合/启用状态变化时唤醒后台维护循环
pub(crate) fn should_notify_runtime_on_write(
    current: Option<&AppStore>,
    candidate: &AppStore,
) -> bool {
    let Some(prev) = current else {
        return true;
    };
    if prev.settings != candidate.settings {
        return true;
    }
    if prev.profiles.len() != candidate.profiles.len() {
        return true;
    }
    let prev_states: std::collections::HashMap<&str, bool> = prev
        .profiles
        .iter()
        .map(|profile| (profile.id.as_str(), profile.enabled))
        .collect();
    candidate
        .profiles
        .iter()
        .any(|profile| prev_states.get(profile.id.as_str()) != Some(&profile.enabled))
}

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
    save_store_internal(app, store, None, None)
}

/// 带显式触发语义写盘；仅当传入 `new_event` 或 `store.events` 相对磁盘快照确有新增事件时才记录事件日志
pub(crate) fn save_store_with_trigger(
    app: &AppHandle,
    store: &AppStore,
    trigger: &str,
    new_event: Option<(&str, &str)>,
) -> Result<(), String> {
    save_store_internal(app, store, Some(trigger), new_event)
}

fn save_store_internal(
    app: &AppHandle,
    store: &AppStore,
    explicit_trigger: Option<&str>,
    new_event: Option<(&str, &str)>,
) -> Result<(), String> {
    let _guard = STORE_IO_MUTEX.lock().map_err(display_err)?;
    let data_dir = app_data_dir(app)?;
    let _file_lock = lock_store_file(&data_dir)?;
    let outcome = write_store_in_dir(&data_dir, store, explicit_trigger, new_event)?;
    if outcome.should_notify_runtime {
        runtime::SETTINGS_CHANGED.notify_one();
    }
    Ok(())
}

pub(crate) fn mutate_store<T>(
    app: &AppHandle,
    update: impl FnOnce(&mut AppStore) -> Result<T, String>,
) -> Result<T, String> {
    mutate_store_internal(app, None, |store| update(store).map(|value| (value, true)))
}

/// 带显式触发语义的原子读-改-写
pub(crate) fn mutate_store_with_trigger<T>(
    app: &AppHandle,
    trigger: &str,
    update: impl FnOnce(&mut AppStore) -> Result<T, String>,
) -> Result<T, String> {
    mutate_store_internal(app, Some(trigger), |store| {
        update(store).map(|value| (value, true))
    })
}

/// 带脏检查的原子读-改-写：回调返回 `(value, false)` 时跳过落盘
pub(crate) fn mutate_store_if_changed_with_trigger<T>(
    app: &AppHandle,
    trigger: &str,
    update: impl FnOnce(&mut AppStore) -> Result<(T, bool), String>,
) -> Result<T, String> {
    mutate_store_internal(app, Some(trigger), update)
}

fn mutate_store_internal<T>(
    app: &AppHandle,
    explicit_trigger: Option<&str>,
    update: impl FnOnce(&mut AppStore) -> Result<(T, bool), String>,
) -> Result<T, String> {
    let _guard = STORE_IO_MUTEX.lock().map_err(display_err)?;
    let data_dir = app_data_dir(app)?;
    let _file_lock = lock_store_file(&data_dir)?;
    let mut store = read_store_unlocked(app)?;
    let (result, should_write) = update(&mut store)?;
    if should_write {
        let outcome = write_store_in_dir(&data_dir, &store, explicit_trigger, None)?;
        if outcome.should_notify_runtime {
            runtime::SETTINGS_CHANGED.notify_one();
        }
    }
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
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = unique_store_temp_path(parent);
    let text = serde_json::to_string_pretty(store).map_err(display_err)?;
    if let Err(error) = write_private_file(&tmp, text.as_bytes()) {
        let _ = fs::remove_file(&tmp);
        return Err(display_err(error));
    }
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(display_err(error));
    }
    fs::copy(path, &recovery_path).map_err(display_err)?;
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn write_store_unlocked(app: &AppHandle, store: &AppStore) -> Result<(), String> {
    let data_dir = app_data_dir(app)?;
    let _file_lock = lock_store_file(&data_dir)?;
    write_store_in_dir(&data_dir, store, None, None).map(|_| ())
}

/// 在调用方已持有进程内锁与跨进程文件锁的前提下执行原子写盘与精简审计日志
pub(crate) fn write_store_in_dir(
    data_dir: &Path,
    store: &AppStore,
    explicit_trigger: Option<&str>,
    new_event: Option<(&str, &str)>,
) -> Result<StoreWriteOutcome, String> {
    let path = data_dir.join(STORE_FILE);
    let current = if path.exists() {
        let current_text = fs::read_to_string(&path).map_err(display_err)?;
        Some(serde_json::from_str::<AppStore>(&current_text).map_err(display_err)?)
    } else {
        None
    };
    let (committed_delta, has_profile_delta) = match current.as_ref() {
        Some(prev) => store_profile_delta(prev, store),
        None => ("initial_store".to_string(), !store.profiles.is_empty()),
    };
    let detected_events: Vec<(String, String)> = match new_event {
        Some((level, message)) => vec![(level.to_string(), message.to_string())],
        None => detect_new_events(current.as_ref(), store)
            .into_iter()
            .map(|event| (event.level.clone(), event.message.clone()))
            .collect(),
    };
    let trigger_event = detected_events
        .first()
        .map(|(level, message)| (level.as_str(), message.as_str()));
    let trigger = store_trigger_summary(explicit_trigger, trigger_event);
    let has_new_event = !detected_events.is_empty();
    let debug_log = debug_store_log_enabled();
    let should_notify_runtime = should_notify_runtime_on_write(current.as_ref(), store);
    let is_regression = current
        .as_ref()
        .is_some_and(|prev| is_dangerous_store_regression(prev, store));
    let candidate_summary = (debug_log || has_profile_delta || has_new_event || is_regression)
        .then(|| store_snapshot_summary(store));

    if debug_log || has_profile_delta {
        let summary = candidate_summary.as_deref().unwrap_or_default();
        append_app_log_in_dir(
            data_dir,
            "debug",
            &format!("store_write_prepare candidate={summary}"),
        );
    }
    if let Some(prev) = current.as_ref() {
        if debug_log || has_profile_delta {
            let summary = candidate_summary.as_deref().unwrap_or_default();
            append_app_log_in_dir(
                data_dir,
                "debug",
                &format!(
                    "store_write_compare trigger={trigger} profile_delta={committed_delta} current={} candidate={summary}",
                    store_snapshot_summary(prev),
                ),
            );
        }
        if is_regression {
            let summary = candidate_summary.as_deref().unwrap_or_default();
            append_app_log_in_dir(
                data_dir,
                "error",
                &format!(
                    "store_write_blocked reason=dangerous_regression current={} candidate={summary}",
                    store_snapshot_summary(prev),
                ),
            );
            append_app_log_in_dir(
                data_dir,
                "error",
                "已阻止疑似空状态覆盖：保留现有账号、代理和多设备共享设置",
            );
            return Err(
                "检测到异常状态回退，已阻止覆盖本地账号库；请重新打开 Switcher 后重试".to_string(),
            );
        }
    }

    let tmp = unique_store_temp_path(data_dir);
    let text = serde_json::to_string_pretty(store).map_err(display_err)?;
    if let Err(error) = write_private_file(&tmp, text.as_bytes()) {
        let _ = fs::remove_file(&tmp);
        append_app_log_in_dir(
            data_dir,
            "error",
            &format!(
                "store_write_temp_failed path={} error={error}",
                tmp.display()
            ),
        );
        return Err(display_err(error));
    }
    #[cfg(windows)]
    if path.exists() {
        if let Err(error) = fs::remove_file(&path) {
            let _ = fs::remove_file(&tmp);
            append_app_log_in_dir(
                data_dir,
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
    if let Err(error) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        append_app_log_in_dir(
            data_dir,
            "error",
            &format!(
                "store_write_primary_rename_failed temp={} target={} error={error}",
                tmp.display(),
                path.display()
            ),
        );
        return Err(display_err(error));
    }
    let recovery_path = path.with_file_name(STORE_RECOVERY_FILE);
    fs::copy(&path, &recovery_path).map_err(|error| {
        append_app_log_in_dir(
            data_dir,
            "error",
            &format!(
                "store_write_recovery_snapshot_failed primary={} recovery={} error={error}",
                path.display(),
                recovery_path.display()
            ),
        );
        display_err(error)
    })?;
    if debug_log || has_profile_delta || has_new_event {
        let summary = candidate_summary.as_deref().unwrap_or_default();
        append_app_log_in_dir(
            data_dir,
            "info",
            &format!(
                "store_write_committed trigger={trigger} profile_delta={committed_delta} summary={summary}"
            ),
        );
    }
    let mut logged_events = detected_events;
    // store.events 按从新到旧排列，写入 jsonl 时反转以保持时间先后顺序
    logged_events.reverse();
    for (level, message) in &logged_events {
        append_app_log_in_dir(data_dir, level, message);
    }
    Ok(StoreWriteOutcome {
        should_notify_runtime,
        logged_events,
        trigger,
        has_profile_delta,
    })
}

pub(crate) fn store_trigger_summary(
    explicit_trigger: Option<&str>,
    new_event: Option<(&str, &str)>,
) -> String {
    if let Some(trigger) = explicit_trigger.filter(|value| !value.trim().is_empty()) {
        return trigger.to_string();
    }
    new_event
        .map(|(level, message)| format!("{level}:{message}"))
        .unwrap_or_else(|| "state_update".to_string())
}

pub(crate) fn store_profile_delta(current: &AppStore, candidate: &AppStore) -> (String, bool) {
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
    let has_delta = !added.is_empty() || !removed.is_empty();
    (format!("added={added:?} removed={removed:?}"), has_delta)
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

/// 主密钥来源，用于记录首次建库或旧钥匙串迁移日志
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MasterKeyOrigin {
    LocalFile,
    MigratedFromLegacyKeychain,
    CreatedLocalFile,
}

/// 读取本地主密钥文件（优先识别 32 字节原始密钥，同时兼容 Base64 文本）
pub(crate) fn read_local_master_key_file(key_path: &Path) -> Result<Option<[u8; 32]>, String> {
    if !key_path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(key_path).map_err(display_err)?;
    if bytes.len() == 32 {
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        return Ok(Some(key));
    }
    if let Ok(text) = std::str::from_utf8(&bytes) {
        if let Some(key) = decode_master_key(text.trim()) {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

/// 优先从本机私有密钥文件读取主密钥；仅当存在历史加密数据且本地密钥文件缺失时，
/// 才从旧系统钥匙串一次性只读迁移并落盘，避免重新安装后反复弹出系统密码框。
pub(crate) fn load_or_create_master_key_in_dir<F>(
    data_dir: &Path,
    read_legacy_keychain: F,
) -> Result<([u8; 32], MasterKeyOrigin), String>
where
    F: FnOnce() -> Option<[u8; 32]>,
{
    let key_path = data_dir.join(LOCAL_KEY_FILE);
    if let Some(key) = read_local_master_key_file(&key_path)? {
        return Ok((key, MasterKeyOrigin::LocalFile));
    }

    // 已有历史加密数据但本地密钥文件缺失时，绝不静默生成新密钥覆盖，
    // 而是尝试从旧系统钥匙串一次性迁移并落盘到本地密钥文件。
    if data_dir_contains_encrypted_data(data_dir) {
        if let Some(legacy_key) = read_legacy_keychain() {
            write_private_file_atomic(&key_path, &legacy_key).map_err(display_err)?;
            return Ok((legacy_key, MasterKeyOrigin::MigratedFromLegacyKeychain));
        }
        return Err(local_key_unavailable_message().to_string());
    }

    // 全新安装或本地无历史加密数据时，直接生成并落盘本地密钥，不访问也不写入系统钥匙串。
    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    write_private_file_atomic(&key_path, &key).map_err(display_err)?;
    Ok((key, MasterKeyOrigin::CreatedLocalFile))
}

fn read_legacy_keychain_master_key() -> Option<[u8; 32]> {
    if cfg!(debug_assertions) && std::env::var_os("WISHBOX_ACCOUNTS_TEST_DIR").is_some() {
        return None;
    }
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .ok()
        .and_then(|entry| entry.get_password().ok())
        .and_then(|secret| decode_master_key(&secret))
}

pub(crate) fn load_master_key(app: &AppHandle) -> Result<[u8; 32], String> {
    let (data_dir, key, origin) = {
        let _guard = MASTER_KEY_MUTEX.lock().map_err(display_err)?;
        let data_dir = app_data_dir(app)?;
        let (key, origin) =
            load_or_create_master_key_in_dir(&data_dir, read_legacy_keychain_master_key)?;
        (data_dir, key, origin)
    };
    match origin {
        MasterKeyOrigin::LocalFile => {}
        MasterKeyOrigin::MigratedFromLegacyKeychain => {
            append_app_log(
                app,
                "info",
                &format!(
                    "已将历史主密钥从系统钥匙串迁移至本地密钥文件（{}），后续重启与重装不再依赖系统钥匙串",
                    data_dir.join(LOCAL_KEY_FILE).display()
                ),
            );
        }
        MasterKeyOrigin::CreatedLocalFile => {
            append_app_log(
                app,
                "info",
                &format!(
                    "已创建本地主密钥文件（{}），不使用系统钥匙串",
                    data_dir.join(LOCAL_KEY_FILE).display()
                ),
            );
        }
    }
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

/// 原子写入仅当前系统用户可读写的敏感文件，避免中断导致半截密钥文件
pub(crate) fn write_private_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("secret");
    let tmp = path.with_file_name(format!(".{file_name}.tmp-{}", Uuid::new_v4()));
    let result = (|| -> std::io::Result<()> {
        write_private_file(&tmp, bytes)?;
        #[cfg(windows)]
        if path.exists() {
            fs::remove_file(path)?;
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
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

/// 判断自动登录 SQLite 库中是否已保存加密凭据记录
pub(crate) fn auto_login_db_contains_encrypted_data(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return false;
    };
    conn.query_row("SELECT 1 FROM auto_login_accounts LIMIT 1", [], |row| {
        row.get::<_, i64>(0)
    })
    .is_ok()
}

/// 判断数据目录中是否已有需要旧主密钥解密的历史加密数据
pub(crate) fn data_dir_contains_encrypted_data(data_dir: &Path) -> bool {
    store_contains_encrypted_data(&data_dir.join(STORE_FILE))
        || store_contains_encrypted_data(&data_dir.join(STORE_RECOVERY_FILE))
        || auto_login_db_contains_encrypted_data(&data_dir.join(auto_login::SECRETS_DB_FILE))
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
    "无法读取本地存储密钥文件（local-profile.key）。若你是从旧版本升级，请最后一次在 macOS 钥匙串中允许随心百宝读取“app.wishbox.desktop.codex-accounts / profiles”以完成自动迁移；迁移完成后将不再使用系统钥匙串。若旧密钥已丢失，请使用迁移包恢复或重新登录账号。"
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn local_key_unavailable_message() -> &'static str {
    "无法读取本地存储密钥文件（local-profile.key）。若你是从旧版本升级，请检查原系统凭据权限以完成自动迁移；若密钥已丢失，请使用迁移包恢复或重置本机数据。"
}

#[cfg(target_os = "macos")]
pub(crate) fn local_key_mismatch_message() -> &'static str {
    "本地存储密钥（local-profile.key）与加密数据不匹配。若密钥文件被替换或丢失，请还原原 local-profile.key、使用迁移包恢复或重新登录账号。"
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn local_key_mismatch_message() -> &'static str {
    "本地存储密钥（local-profile.key）与加密数据不匹配。若密钥文件被替换或丢失，请还原原 local-profile.key、使用迁移包恢复或重新登录账号。"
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
