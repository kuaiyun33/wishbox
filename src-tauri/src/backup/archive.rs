//! 将应用的个人数据和设置打成 ZIP。数据库先取 SQLite 快照，归档完成后再发布到目标目录。

use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use chrono::{DateTime, Local};
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use tauri::{AppHandle, Manager};
use walkdir::{DirEntry, WalkDir};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

/// 各模块持久化的个人数据。新增存储时按其用途加入此清单。
const PERSONAL_DATA_FILES: &[&str] = &[
    ".window-state.json",
    "backup.json",
    "settings.json",
    "snaptrans.json",
    "memos/memos.sqlite",
    "model-pricing/model_pricing.sqlite",
    "nearby/nearby.sqlite",
    "antigravity/accounts.json",
    "antigravity/settings.json",
    "antigravity/antigravity_token_usage/settings.json",
    "codex-accounts/store.json",
    "codex-accounts/store.json.recovery",
    "codex-accounts/local-profile.key",
    "codex-accounts/auto-login.sqlite3",
    "codex-service/codex_service.json",
    "doubao-media/.env.local",
    "doubao-media/config.json",
    "doubao-media/ark_keys.json",
    "doubao-media/doubao_accounts.json",
    "doubao-media/doubao_sessions.json",
    "doubao-media/silent_worker_mode.txt",
];

/// 归档内的顶层目录，以及对应的应用自有存储位置。
pub(super) struct Source {
    name: &'static str,
    path: PathBuf,
}

/// 同一物理目录只归档一次。macOS 的数据和设置目录通常重合。
pub(super) fn sources(app: &AppHandle) -> Result<Vec<Source>> {
    let paths = app.path();
    let mut candidates = vec![
        ("app-data", paths.app_data_dir()?),
        ("app-config", paths.app_config_dir()?),
        ("app-local-data", paths.app_local_data_dir()?),
    ];
    #[cfg(target_os = "macos")]
    candidates.push((
        "webkit",
        paths
            .home_dir()?
            .join("Library/WebKit")
            .join(&app.config().identifier),
    ));

    let mut sources: Vec<Source> = Vec::new();
    for (name, path) in candidates {
        match path.canonicalize() {
            Ok(path) if sources.iter().all(|source| source.path != path) => {
                ensure!(path.is_dir(), "应用存储位置不是目录：{}", path.display());
                sources.push(Source { name, path });
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("无法读取 {}", path.display()));
            }
        }
    }
    Ok(sources)
}

/// 验证目录可访问，且物理位置位于应用数据之外。外置卷断开时返回错误。
pub(super) fn validate_destination(directory: &Path, sources: &[Source]) -> Result<PathBuf> {
    ensure!(directory.is_absolute(), "请选择一个绝对路径的备份目录");
    let directory = directory
        .canonicalize()
        .with_context(|| format!("无法访问备份目录 {}，请确认磁盘已连接", directory.display()))?;
    ensure!(
        directory.is_dir(),
        "备份位置不是文件夹：{}",
        directory.display()
    );

    let source_dirs = sources
        .iter()
        .map(|source| fs::metadata(&source.path))
        .collect::<io::Result<Vec<_>>>()?;
    for ancestor in directory.ancestors() {
        let metadata = fs::metadata(ancestor)?;
        ensure!(
            sources
                .iter()
                .zip(&source_dirs)
                .all(|(source, source_meta)| {
                    ancestor != source.path && !same_directory(&metadata, source_meta)
                }),
            "备份目录不能位于应用数据目录内"
        );
    }
    Ok(directory)
}

#[cfg(unix)]
fn same_directory(left: &Metadata, right: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(not(unix))]
fn same_directory(_left: &Metadata, _right: &Metadata) -> bool {
    false
}

/// 从已打开的普通文件读取 SQLite 文件头，识别扩展名各异的 WebKit 数据库。
fn is_sqlite(file: &mut BufReader<File>) -> io::Result<bool> {
    Ok(file.fill_buf()?.starts_with(b"SQLite format 3\0"))
}

/// 打开普通文件，防止遍历以后的替换意外跟随符号链接或阻塞在管道上。
fn open_regular_file(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "不是普通文件"));
    }
    Ok(file)
}

/// 通过 SQLite 的在线备份 API 复制已提交数据，保留行号及 WAL 内的事务。
fn snapshot_database(source: &Path, temporary_dir: &Path) -> Result<tempfile::NamedTempFile> {
    let snapshot = tempfile::NamedTempFile::new_in(temporary_dir)?;
    let connection = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    connection.busy_timeout(Duration::from_secs(3))?;
    let mut target = Connection::open(snapshot.path())?;
    let step = Backup::new(&connection, &mut target)?.step(-1)?;
    ensure!(step == StepResult::Done, "数据库繁忙，请稍后再试");
    Ok(snapshot)
}

/// 仅遍历存放个人数据的目录，配对令牌和豆包账号的静默模式开关按账号生成。
fn include_personal_data(relative: &Path, is_dir: bool) -> bool {
    if is_dir {
        return PERSONAL_DATA_FILES
            .iter()
            .any(|path| Path::new(path).starts_with(relative));
    }
    if PERSONAL_DATA_FILES
        .iter()
        .any(|path| relative == Path::new(path))
    {
        return true;
    }
    let name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    match relative.parent().and_then(Path::to_str) {
        Some("nearby") => name.starts_with("token-") && name.ends_with(".key"),
        Some("doubao-media") => name.starts_with("silent_worker_mode_") && name.ends_with(".txt"),
        _ => false,
    }
}

/// 只保留主界面 tauri://localhost 的主题、侧栏等前端偏好，以及 WebKit 定位它们所需的元数据。
fn include_frontend_preferences(relative: &Path, entry: &DirEntry) -> bool {
    let Some(path) = relative.to_str() else {
        return false;
    };
    let parts: Vec<_> = path.split('/').collect();
    match (entry.file_type().is_dir(), parts.as_slice()) {
        (
            true,
            ["WebsiteData"]
            | ["WebsiteData", "Default" | "LocalStorage"]
            | ["WebsiteData", "Default", _],
        ) => true,
        (true, ["WebsiteData", "Default", top, origin]) if top == origin => {
            // WebKit 依次写入顶层来源和客户端来源，字节串包含字符串长度、编码和端口标记。
            const APP_ORIGIN: &[u8] = b"\x05\0\0\0\x01tauri\x09\0\0\0\x01localhost\0";
            let mut encoded = [0; 2 * APP_ORIGIN.len()];
            open_regular_file(&entry.path().join("origin"))
                .and_then(|mut file| file.read_exact(&mut encoded))
                .is_ok()
                && encoded[..APP_ORIGIN.len()] == *APP_ORIGIN
                && encoded[APP_ORIGIN.len()..] == *APP_ORIGIN
        }
        (true, ["WebsiteData", "Default", _, _, "LocalStorage"]) => true,
        (
            false,
            ["WebsiteData", "Default", "salt"]
            | ["WebsiteData", "Default", _, _, "origin"]
            | [
                "WebsiteData",
                "Default",
                _,
                _,
                "LocalStorage",
                "localstorage.sqlite3",
            ]
            | [
                "WebsiteData",
                "LocalStorage",
                "tauri_localhost_0.localstorage",
            ],
        ) => true,
        _ => false,
    }
}

/// SQLite 侧文件已经合并进快照，日志、缓存及工具生成的文件不属于入选路径。
fn include_entry(source: &Source, entry: &DirEntry) -> bool {
    if entry.depth() == 0 {
        return true;
    }
    let file_type = entry.file_type();
    if !file_type.is_dir() && !file_type.is_file() {
        return false;
    }
    let relative = entry
        .path()
        .strip_prefix(&source.path)
        .expect("遍历路径位于来源目录内");
    if source.name == "webkit" {
        include_frontend_preferences(relative, entry)
    } else {
        include_personal_data(relative, file_type.is_dir())
    }
}

/// 流式写入一个来源目录。遍历时消失的文件是运行中被轮转或删除的旧数据。
fn append_source(zip: &mut ZipWriter<File>, source: &Source, temporary_dir: &Path) -> Result<()> {
    for entry in WalkDir::new(&source.path)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| include_entry(source, entry))
    {
        let entry = match entry {
            Err(error)
                if error
                    .io_error()
                    .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                continue;
            }
            result => result?,
        };
        let path = entry.path();
        let relative = path.strip_prefix(&source.path)?;
        let name = if relative.as_os_str().is_empty() {
            source.name.to_string()
        } else {
            format!(
                "{}/{}",
                source.name,
                relative.to_str().context("无法编码归档文件名")?
            )
        };
        let options = SimpleFileOptions::default();
        if entry.file_type().is_dir() {
            zip.add_directory(name, options.unix_permissions(0o700))?;
        } else if entry.file_type().is_file() {
            let file = match open_regular_file(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                result => result.with_context(|| format!("无法读取 {}", path.display()))?,
            };
            let mut reader = BufReader::new(file);
            let snapshot = if is_sqlite(&mut reader)? {
                let snapshot = snapshot_database(path, temporary_dir)
                    .with_context(|| format!("生成数据库快照失败：{}", path.display()))?;
                reader = BufReader::new(snapshot.reopen()?);
                Some(snapshot)
            } else {
                None
            };
            let size = reader.get_ref().metadata()?.len();
            zip.start_file(
                name,
                options
                    .unix_permissions(0o600)
                    .compression_method(CompressionMethod::Deflated)
                    .large_file(size >= u64::from(u32::MAX)),
            )?;
            io::copy(&mut reader.take(size), zip)?;
            drop(snapshot);
        }
    }
    Ok(())
}

/// 在目标磁盘上暂存备份。同步 ZIP 后同卷重命名，失败的临时文件随目录清理。
pub(super) fn create(
    directory: &Path,
    sources: &[Source],
    started_at: DateTime<Local>,
) -> Result<PathBuf> {
    ensure!(!sources.is_empty(), "未找到可备份的应用数据");
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let scratch = builder.prefix(".wishbox-backup-").tempdir_in(directory)?;
    let output = scratch.path().join("backup.zip");
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut zip = ZipWriter::new(options.open(&output)?);
    for source in sources {
        append_source(&mut zip, source, scratch.path())
            .with_context(|| format!("归档 {} 失败", source.path.display()))?;
    }
    zip.finish()?.sync_all()?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let target = directory.join(format!(
        "随心百宝备份-{}-{id}.zip",
        started_at.format("%Y%m%d-%H%M%S")
    ));
    fs::rename(output, &target).map_err(|error| anyhow!("保存备份文件失败：{error}"))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 归档必须包含 WAL 中的已提交行，且原有行号能用于跨表引用。
    #[test]
    fn archive_preserves_settings_and_committed_wal_rows() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let data = root.join("data");
        let destination = root.join("backup");
        fs::create_dir(&data).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(data.join("settings.json"), "{}").unwrap();
        fs::create_dir(data.join("memos")).unwrap();
        let db = Connection::open(data.join("memos/memos.sqlite")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA wal_autocheckpoint=0;
             CREATE TABLE memos (content TEXT);
             INSERT INTO memos(rowid, content) VALUES (42, 'committed');
             BEGIN;
             INSERT INTO memos(content) VALUES ('uncommitted');",
        )
        .unwrap();
        assert!(data.join("memos/memos.sqlite-wal").is_file());

        let sources = [Source {
            name: "app-data",
            path: data,
        }];
        let archive_path = create(&destination, &sources, Local::now()).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&archive_path).unwrap()).unwrap();
        assert!(zip.by_name("app-data/settings.json").is_ok());
        assert!(zip.by_name("app-data/memos/memos.sqlite-wal").is_err());
        assert!(zip.by_name("app-data/memos/memos.sqlite-shm").is_err());
        let restored = temp.path().join("restored.sqlite");
        io::copy(
            &mut zip.by_name("app-data/memos/memos.sqlite").unwrap(),
            &mut File::create(&restored).unwrap(),
        )
        .unwrap();
        let restored = Connection::open(restored).unwrap();
        let result = restored
            .query_row("SELECT count(*), rowid, content FROM memos", [], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .unwrap();
        assert_eq!(result, (1, 42, "committed".to_string()));
        assert_eq!(fs::read_dir(destination).unwrap().count(), 1);
    }

    /// 归档保留个人记录、配对信息和主界面偏好，跳过日志、文件和独立网页会话。
    #[test]
    fn archive_only_includes_personal_data_and_preferences() {
        let temp = tempfile::tempdir().unwrap();
        let source = |name| Source {
            name,
            path: temp.path().join(name),
        };
        let sources = [source("app-data"), source("webkit")];
        let [data, webkit] = &sources;
        let preferences = "WebsiteData/Default/ui/ui";
        let kept = [
            (data, "backup.json"),
            (data, "nearby/nearby.sqlite"),
            (data, "nearby/token-test.key"),
            (data, "model-pricing/model_pricing.sqlite"),
            (data, "antigravity/antigravity_token_usage/settings.json"),
            (data, "codex-accounts/local-profile.key"),
            (data, "codex-accounts/auto-login.sqlite3"),
            (data, "doubao-media/silent_worker_mode_test.txt"),
            (webkit, "WebsiteData/Default/salt"),
            (
                webkit,
                "WebsiteData/Default/ui/ui/LocalStorage/localstorage.sqlite3",
            ),
        ];
        let ignored = [
            (data, "nearby/received/test/image.png"),
            (data, "antigravity/antigravity_token_usage/scan-cache.json"),
            (data, "codex-accounts/logs/app.jsonl"),
            (data, "codex-service/codex_service_logs.sqlite"),
            (data, "doubao-media/nightwatch/screenshot.png"),
            (data, "doubao-media/api_out/output.mp4"),
            (data, "doubao-media/doubao_refs/image.png"),
            (data, "doubao-media/chrome-profiles/Default/Cookies"),
            (
                webkit,
                "WebsiteDataStore/profile/Origins/localstorage.sqlite3",
            ),
            (webkit, "WebsiteData/Default/ui/ui/CacheStorage/data"),
            (
                webkit,
                "WebsiteData/Default/inspector/inspector/LocalStorage/localstorage.sqlite3",
            ),
            (webkit, "WebsiteData/Default/inspector/inspector/origin"),
        ];
        for (source, file) in kept.iter().chain(&ignored) {
            let path = source.path.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"fixture").unwrap();
        }
        fs::write(
            webkit.path.join(preferences).join("origin"),
            b"\x05\0\0\0\x01tauri\x09\0\0\0\x01localhost\0\x05\0\0\0\x01tauri\x09\0\0\0\x01localhost\0",
        ).unwrap();

        let archive = create(temp.path(), &sources, Local::now()).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(archive).unwrap()).unwrap();
        for (source, file) in kept {
            assert!(
                zip.by_name(&format!("{}/{file}", source.name)).is_ok(),
                "{file}"
            );
        }
        for (source, file) in ignored {
            assert!(
                zip.by_name(&format!("{}/{file}", source.name)).is_err(),
                "{file}"
            );
        }
        assert!(zip.by_name(&format!("webkit/{preferences}/origin")).is_ok());
    }

    /// 重叠目录或已断开的外置目录不能成为写入目标。
    #[test]
    fn destination_must_exist_outside_sources() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let data = root.join("data");
        fs::create_dir_all(data.join("nested")).unwrap();
        let sources = [Source {
            name: "app-data",
            path: data.clone(),
        }];
        assert!(validate_destination(&data, &sources).is_err());
        assert!(validate_destination(&data.join("nested"), &sources).is_err());
        assert!(validate_destination(&root.join("missing"), &sources).is_err());
        #[cfg(unix)]
        {
            let alias = root.join("alias");
            std::os::unix::fs::symlink(data, &alias).unwrap();
            assert!(validate_destination(&alias, &sources).is_err());
        }
        assert_eq!(validate_destination(&root, &sources).unwrap(), root);
    }
}
