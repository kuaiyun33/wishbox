use super::*;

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

pub(crate) fn append_app_log(app: &AppHandle, level: &str, message: &str) {
    let Ok(data_dir) = app_data_root(app) else {
        return;
    };
    let path = app_log_path(&data_dir, Local::now());
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let line = serde_json::json!({
        "ts": now_string(),
        "level": level,
        "message": redact_log_message(message),
    });
    let _ = append_json_log_line(&path, &line);
}

pub(crate) fn append_json_log_line(path: &Path, line: &Value) -> std::io::Result<()> {
    let _guard = APP_LOG_WRITE_MUTEX
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(SWITCH_DIAGNOSTICS_FILE))
    {
        let _ = writeln!(file, "{line}");
    }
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
