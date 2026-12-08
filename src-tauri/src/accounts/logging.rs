use super::*;

pub(crate) const APP_LOG_RETENTION_DAYS: i64 = 7;
const SWITCH_DIAGNOSTICS_MAX_BYTES: u64 = 2 * 1024 * 1024;
static LAST_APP_LOG_CLEANUP_DATE: Mutex<Option<String>> = Mutex::new(None);
static SWITCH_DIAGNOSTICS_MUTEX: Mutex<()> = Mutex::new(());

pub(crate) fn push_event(store: &mut AppStore, level: &str, message: &str) {
    store.events.insert(
        0,
        AppEvent {
            ts: now_string(),
            level: level.to_string(),
            message: message.to_string(),
        },
    );
    store.events.truncate(100);
}

pub(crate) fn app_log_path(data_dir: &Path, now: DateTime<Local>) -> PathBuf {
    data_dir
        .join(APP_LOG_DIR)
        .join(format!("app-{}.jsonl", now.format("%Y-%m-%d")))
}

pub(crate) fn redact_log_message(message: &str) -> String {
    let mut value = message.replace(['\r', '\n'], " ");
    let lower = value.to_ascii_lowercase();
    for marker in [
        // 仅隐藏密钥值，保留普通错误描述以便诊断。
        "api key",
        "api_key",
        "access_token",
        "refresh_token",
        "id_token",
        "client_secret",
        "password",
        "cookie:",
        "set-cookie:",
        "authorization:",
        "bearer ",
    ] {
        if let Some(index) = lower.find(marker) {
            value.truncate(index);
            value.push_str("[redacted]");
            break;
        }
    }
    value.chars().take(1000).collect()
}

/// 清理早于保留天数的 `app-YYYY-MM-DD.jsonl` 日志文件，返回已删除数量
pub(crate) fn cleanup_expired_app_logs_in_dir(
    log_dir: &Path,
    today: chrono::NaiveDate,
    retention_days: i64,
) -> usize {
    let keep_days = retention_days.clamp(1, 3650);
    let cutoff = today - chrono::Duration::days(keep_days);
    let Ok(entries) = fs::read_dir(log_dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(date_str) = name
            .strip_prefix("app-")
            .and_then(|rest| rest.strip_suffix(".jsonl"))
        else {
            continue;
        };
        let Ok(file_date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else {
            continue;
        };
        if file_date < cutoff && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 每个进程每天最多扫描一次日志目录，避免每次写日志都扫盘
fn maybe_cleanup_expired_app_logs(log_dir: &Path, now: DateTime<Local>) {
    let today_key = now.format("%Y-%m-%d").to_string();
    let should_run = {
        let mut guard = LAST_APP_LOG_CLEANUP_DATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.as_deref() == Some(today_key.as_str()) {
            false
        } else {
            *guard = Some(today_key);
            true
        }
    };
    if should_run {
        let _ = cleanup_expired_app_logs_in_dir(log_dir, now.date_naive(), APP_LOG_RETENTION_DAYS);
    }
}

pub(crate) fn append_app_log_in_dir(data_dir: &Path, level: &str, message: &str) {
    let now = Local::now();
    let path = app_log_path(data_dir, now);
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    maybe_cleanup_expired_app_logs(parent, now);
    let line = serde_json::json!({
        "ts": now_string(),
        "level": level,
        "message": redact_log_message(message),
    });
    let _ = append_json_log_line(&path, &line);
}

pub(crate) fn append_app_log(app: &AppHandle, level: &str, message: &str) {
    let Ok(data_dir) = app_data_root(app) else {
        return;
    };
    append_app_log_in_dir(&data_dir, level, message);
}

pub(crate) fn append_json_log_line(path: &Path, line: &Value) -> std::io::Result<()> {
    let _guard = APP_LOG_WRITE_MUTEX
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}

fn rotated_backup_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

/// 串行追加切号诊断日志，并在超过上限时轮转保留单份 `.1` 旧文件
pub(crate) fn append_switch_diagnostic_line(
    path: &Path,
    line: &Value,
    max_bytes: u64,
) -> std::io::Result<()> {
    let _guard = SWITCH_DIAGNOSTICS_MUTEX
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if max_bytes > 0
        && fs::metadata(path)
            .map(|meta| meta.len() >= max_bytes)
            .unwrap_or(false)
    {
        let backup = rotated_backup_path(path);
        let _ = fs::remove_file(&backup);
        if fs::rename(path, &backup).is_err() {
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)?;
            return writeln!(file, "{line}");
        }
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}

pub(crate) fn append_switch_diagnostic(
    app: &AppHandle,
    switch_id: &str,
    profile_id: &str,
    stage: &str,
    detail: impl AsRef<str>,
) {
    append_app_log(app, "debug", &format!("switch stage: {stage}"));
    let Ok(dir) = app_data_root(app) else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let line = serde_json::json!({
        "ts": now_string(),
        "switchId": switch_id,
        "profileId": profile_id,
        "stage": stage,
        "detail": detail.as_ref(),
    });
    let _ = append_switch_diagnostic_line(
        &dir.join(SWITCH_DIAGNOSTICS_FILE),
        &line,
        SWITCH_DIAGNOSTICS_MAX_BYTES,
    );
}

pub(crate) fn now_string() -> String {
    Utc::now().to_rfc3339()
}

pub(crate) fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

pub(crate) fn display_err<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}
