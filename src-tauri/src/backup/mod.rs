//! 每日自动备份与手动备份共用同一个后台任务，设置和上次结果保存在 backup.json。

mod archive;
pub(crate) mod commands;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::applog::log_line;
use crate::settings::store::{self, Versioned};

const BACKUP_FILE: &str = "backup.json";
const BACKUP_VERSION: u32 = 1;
const CHANGED_EVENT: &str = "backup://changed";
const TIME_FORMAT: &str = "%H:%M";
const CHECK_INTERVAL: Duration = Duration::from_secs(15);
const RETRY_INTERVAL: Duration = Duration::from_secs(300);

/// 最后一次成功备份的文件与完成时间。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupRecord {
    path: PathBuf,
    finished_at: DateTime<Utc>,
}

/// 本机偏好和持久化的运行结果。空目录表示使用当前用户的文稿目录。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct BackupFile {
    version: u32,
    enabled: bool,
    time: NaiveTime,
    directory: Option<PathBuf>,
    last_success: Option<BackupRecord>,
    last_error: Option<String>,
    last_scheduled_date: Option<NaiveDate>,
}

impl Default for BackupFile {
    fn default() -> Self {
        Self {
            version: BACKUP_VERSION,
            enabled: false,
            time: NaiveTime::from_hms_opt(3, 0, 0).expect("03:00 is a valid time"),
            directory: None,
            last_success: None,
            last_error: None,
            last_scheduled_date: None,
        }
    }
}

impl Versioned for BackupFile {
    const CURRENT: u32 = BACKUP_VERSION;

    fn version(&self) -> u32 {
        self.version
    }

    fn set_version(&mut self, version: u32) {
        self.version = version;
    }
}

/// 设置页使用的偏好和任务状态。时间按本地时钟显示为 HH:MM。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupSnapshot {
    enabled: bool,
    time: String,
    directory: PathBuf,
    uses_default_directory: bool,
    running: bool,
    last_success: Option<BackupRecord>,
    last_error: Option<String>,
}

/// 每次只更新一个偏好，保留其他设置及备份记录。
#[derive(Deserialize)]
#[serde(tag = "key", content = "value", rename_all = "camelCase")]
pub(crate) enum BackupChange {
    Enabled(bool),
    Time(String),
    Directory(Option<PathBuf>),
}

struct Inner {
    file: BackupFile,
    running: bool,
    retry_after: Option<Instant>,
}

struct BackupState {
    path: PathBuf,
    default_directory: PathBuf,
    read_only: bool,
    inner: Mutex<Inner>,
}

impl BackupState {
    fn lock(&self) -> Result<MutexGuard<'_, Inner>, String> {
        self.inner.lock().map_err(|_| "备份状态异常".to_string())
    }

    fn directory<'a>(&'a self, file: &'a BackupFile) -> &'a Path {
        file.directory.as_deref().unwrap_or(&self.default_directory)
    }

    fn snapshot(&self, inner: &Inner) -> BackupSnapshot {
        BackupSnapshot {
            enabled: inner.file.enabled,
            time: inner.file.time.format(TIME_FORMAT).to_string(),
            directory: self.directory(&inner.file).to_path_buf(),
            uses_default_directory: inner.file.directory.is_none(),
            running: inner.running,
            last_success: inner.file.last_success.clone(),
            last_error: inner.file.last_error.clone(),
        }
    }
}

fn state(app: &AppHandle) -> Result<tauri::State<'_, BackupState>, String> {
    app.try_state()
        .ok_or_else(|| "备份服务尚未初始化".to_string())
}

fn notify_changed(app: &AppHandle) {
    let _ = app.emit_to("main", CHANGED_EVENT, ());
}

/// 初始化文件设置并开始检查本地时间。关闭主窗口后，由应用进程继续调度。
pub(crate) fn init(app: AppHandle) {
    let path = app.path();
    let (Ok(config_dir), Ok(documents)) = (path.app_config_dir(), path.document_dir()) else {
        log_line!("[backup] 无法定位配置目录或文稿目录");
        return;
    };
    let path = config_dir.join(BACKUP_FILE);
    let loaded = store::load::<BackupFile>(&path);
    for warning in loaded.warnings {
        log_line!("[backup] {warning}");
    }
    app.manage(BackupState {
        path,
        default_directory: documents.join("随心百宝备份"),
        read_only: loaded.read_only,
        inner: Mutex::new(Inner {
            file: loaded.file,
            running: false,
            retry_after: None,
        }),
    });

    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(CHECK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let app = app.clone();
            if let Err(error) = tauri::async_runtime::spawn_blocking(move || run(&app, true)).await
            {
                log_line!("[backup] 调度线程异常：{error}");
            }
        }
    });
}

pub(super) fn snapshot(app: &AppHandle) -> Result<BackupSnapshot, String> {
    let state = state(app)?;
    let inner = state.lock()?;
    Ok(state.snapshot(&inner))
}

/// 目录仅在选择和执行时探测。修改定时时间或开关时，即使外置磁盘已拔出也能保存。
pub(super) fn update(app: &AppHandle, change: BackupChange) -> Result<(), String> {
    let state = state(app)?;
    let mut inner = state.lock()?;
    if state.read_only {
        return Err("备份设置来自更新版本，无法修改".to_string());
    }
    if inner.running {
        return Err("备份正在进行，请稍后修改设置".to_string());
    }
    let mut next = inner.file.clone();
    match change {
        BackupChange::Enabled(enabled) => next.enabled = enabled,
        BackupChange::Time(time) => {
            next.time = NaiveTime::parse_from_str(&time, TIME_FORMAT)
                .map_err(|_| "请选择有效的备份时间".to_string())?;
        }
        BackupChange::Directory(directory) => {
            if let Some(directory) = &directory {
                let sources = archive::sources(app).map_err(|error| format!("{error:#}"))?;
                archive::validate_destination(directory, &sources)
                    .map_err(|error| format!("{error:#}"))?;
            }
            if next.directory != directory {
                next.last_error = None;
                next.last_scheduled_date = None;
            }
            next.directory = directory;
        }
    }
    store::save(&state.path, &next)?;
    inner.file = next;
    inner.retry_after = None;
    drop(inner);
    notify_changed(app);
    Ok(())
}

/// 本地当天已过设置的时间即可执行，退出后于当天重新打开也会补做。
fn schedule_due(file: &BackupFile, now: DateTime<Local>) -> bool {
    file.enabled && now.time() >= file.time && file.last_scheduled_date != Some(now.date_naive())
}

/// 占用备份任务后释放设置锁。手动备份和后台调度不能同时写入归档。
pub(super) fn run(app: &AppHandle, automatic: bool) -> Result<(), String> {
    let state = state(app)?;
    let now = Local::now();
    let (directory, uses_default) = {
        let mut inner = state.lock()?;
        if automatic
            && (state.read_only
                || inner.running
                || inner
                    .retry_after
                    .is_some_and(|retry| Instant::now() < retry)
                || !schedule_due(&inner.file, now))
        {
            return Ok(());
        }
        if inner.running || state.read_only {
            return Err("备份正在进行，或设置来自更新版本".to_string());
        }
        inner.running = true;
        (
            state.directory(&inner.file).to_path_buf(),
            inner.file.directory.is_none(),
        )
    };
    notify_changed(app);

    let result = (|| {
        let sources = archive::sources(app)?;
        if uses_default && !directory.try_exists()? {
            let parent = directory.parent().expect("默认备份目录位于文稿内");
            archive::validate_destination(parent, &sources)?;
            fs::create_dir_all(&directory)?;
        }
        let directory = archive::validate_destination(&directory, &sources)?;
        archive::create(&directory, &sources, now)
    })();

    let mut inner = state.lock()?;
    inner.running = false;
    let outcome = match result {
        Ok(path) => {
            inner.file.last_success = Some(BackupRecord {
                path,
                finished_at: Utc::now(),
            });
            inner.file.last_error = None;
            inner.retry_after = None;
            if automatic || schedule_due(&inner.file, now) {
                inner.file.last_scheduled_date = Some(now.date_naive());
            }
            Ok(())
        }
        Err(error) => {
            let error = format!("备份失败：{error:#}");
            log_line!("[backup] {error}");
            inner.file.last_error = Some(error.clone());
            if automatic {
                inner.retry_after = Some(Instant::now() + RETRY_INTERVAL);
            }
            Err(error)
        }
    };
    let saved = store::save(&state.path, &inner.file);
    if let Err(error) = &saved {
        log_line!("[backup] 无法保存备份记录：{error}");
        if outcome.is_ok() {
            inner.file.last_error = Some(format!("备份已完成，保存备份记录失败：{error}"));
        }
    }
    drop(inner);
    notify_changed(app);
    outcome.and(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// 恢复运行时补当天的备份，并用已完成日期阻止重启后的重复写入。
    #[test]
    fn schedule_runs_once_after_the_selected_local_time() {
        let before = Local.with_ymd_and_hms(2026, 6, 15, 2, 59, 59).unwrap();
        let due = Local.with_ymd_and_hms(2026, 6, 15, 3, 0, 0).unwrap();
        let later = Local.with_ymd_and_hms(2026, 6, 15, 17, 0, 0).unwrap();
        let tomorrow = Local.with_ymd_and_hms(2026, 6, 16, 3, 0, 0).unwrap();
        let mut file = BackupFile::default();
        assert!(!schedule_due(&file, due));
        file.enabled = true;
        assert!(!schedule_due(&file, before));
        assert!(schedule_due(&file, due));
        assert!(schedule_due(&file, later));
        file.last_scheduled_date = Some(due.date_naive());
        assert!(!schedule_due(&file, later));
        assert!(schedule_due(&file, tomorrow));
    }
}
