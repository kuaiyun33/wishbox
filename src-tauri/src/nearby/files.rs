//! 近传附件的上传、断点接收与本机副本

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tauri::AppHandle;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use uuid::Uuid;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::{
    session::{Nearby, Session},
    store::{Store, Transfer, TransferStatus, display},
    wire::{CHUNK, Kind, Message, Offer, Status, valid_hash},
};

fn status_route(id: Uuid) -> String {
    format!("/v1/group/files/{id}/status")
}

async fn checksum(path: &Path) -> Result<String, String> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut input = File::open(path).map_err(display)?;
        let mut hash = Sha256::new();
        std::io::copy(&mut input, &mut hash).map_err(display)?;
        Ok(format!("{:x}", hash.finalize()))
    })
    .await
    .map_err(display)?
}

/// 清理文件名并限制长度，截短长文件名时保留完整后缀。
fn safe_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if name.is_empty() {
        return "附件".into();
    }
    let (stem, suffix) = name
        .rfind('.')
        .filter(|&at| name.len() - at <= 17)
        .map_or((name, ""), |at| name.split_at(at));
    let mut short: String = stem.chars().take(80 - suffix.chars().count()).collect();
    short.truncate(short.floor_char_boundary(255 - suffix.len()));
    format!("{}{suffix}", short.trim_end_matches(['.', ' ']))
}

async fn send_files(
    app: &AppHandle,
    session: &Session,
    item: &mut Transfer,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let offer = item.offer.clone().ok_or("找不到待发送文件的信息")?;
    let mut file = tokio::fs::File::open(&item.path).await.map_err(display)?;
    let metadata = file.metadata().await.map_err(display)?;
    if !metadata.is_file()
        || metadata.len() != offer.size
        || Some(checksum(&item.path).await?) != offer.sha256
    {
        return Err("原文件已修改，请重新选择后发送".into());
    }
    let mut remote: Message = session
        .api
        .post("/v1/group/messages", &offer)
        .await
        .map_err(display)?;
    while !cancel.load(Ordering::Relaxed) {
        item.offset = remote.offset;
        item.status = match remote.status {
            Status::Offered => TransferStatus::Waiting,
            Status::Accepted => TransferStatus::Running,
            Status::Paused => TransferStatus::Paused,
            Status::Complete => TransferStatus::Complete,
            Status::Cancelled | Status::Rejected => TransferStatus::Cancelled,
            Status::Failed | Status::Delivered => return Err("电脑未能接收文件，可重试".into()),
        };
        Store::open(app)?.save_transfer(session.profile.server_id, item)?;
        match remote.status {
            Status::Offered => {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                remote = session
                    .api
                    .get(&status_route(item.id))
                    .await
                    .map_err(display)?;
            }
            Status::Accepted => {
                let remaining = item
                    .size
                    .checked_sub(remote.offset)
                    .ok_or("电脑返回了无效的上传偏移")?;
                let length = remaining.min(CHUNK as u64) as usize;
                file.seek(std::io::SeekFrom::Start(remote.offset))
                    .await
                    .map_err(display)?;
                let mut bytes = vec![0; length];
                file.read_exact(&mut bytes).await.map_err(display)?;
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                remote = session
                    .api
                    .upload(item.id, remote.offset, bytes)
                    .await
                    .map_err(display)?;
                if length == 0 && remote.status == Status::Accepted {
                    return Err("电脑未确认文件完成，请重试".into());
                }
            }
            _ => return Ok(()),
        }
    }
    item.status = TransferStatus::Paused;
    Ok(())
}

async fn receive_file(
    app: &AppHandle,
    session: &Session,
    item: &mut Transfer,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let remote: Message = session
        .api
        .get(&status_route(item.id))
        .await
        .map_err(display)?;
    if remote.kind != Kind::File || remote.status != Status::Complete || remote.size != item.size {
        return Err("电脑上的附件尚未准备好".into());
    }
    let hash = remote
        .sha256
        .as_deref()
        .filter(|hash| valid_hash(hash))
        .ok_or("附件校验值无效")?;
    let root = item.path.parent().ok_or("接收目录无效")?;
    tokio::fs::create_dir_all(root).await.map_err(display)?;
    let part = root.join(".download.part");
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&part)
        .await
        .map_err(display)?;
    item.offset = file.metadata().await.map_err(display)?.len().min(item.size);
    file.set_len(item.offset).await.map_err(display)?;
    file.seek(std::io::SeekFrom::Start(item.offset))
        .await
        .map_err(display)?;
    while item.offset < item.size && !cancel.load(Ordering::Relaxed) {
        let length = (item.size - item.offset).min(CHUNK as u64) as usize;
        let bytes = session
            .api
            .download(item.id, item.offset, length)
            .await
            .map_err(display)?;
        file.write_all(&bytes).await.map_err(display)?;
        file.sync_data().await.map_err(display)?;
        item.offset += bytes.len() as u64;
        Store::open(app)?.save_transfer(session.profile.server_id, item)?;
    }
    drop(file);
    if cancel.load(Ordering::Relaxed) {
        item.status = TransferStatus::Paused;
        return Ok(());
    }
    if checksum(&part).await? != hash {
        tokio::fs::remove_file(&part).await.map_err(display)?;
        item.offset = 0;
        return Err("附件 SHA-256 校验失败，请重新下载".into());
    }
    tokio::fs::rename(part, &item.path).await.map_err(display)?;
    item.status = TransferStatus::Complete;
    Ok(())
}

pub async fn enqueue(
    app: &AppHandle,
    state: &Nearby,
    session: Session,
    id: Uuid,
    path: PathBuf,
    reply_to_id: Option<Uuid>,
) -> Result<(), String> {
    let store = Store::open(app)?;
    if let Some(item) = store.transfer(session.profile.server_id, id)? {
        if item.status != TransferStatus::Complete {
            start(app, state, session, item)?;
        }
        return Ok(());
    }
    let mut path = tokio::fs::canonicalize(path).await.map_err(display)?;
    if path.is_dir() {
        let name = safe_name(
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("文件夹"),
        );
        let archive = store
            .root
            .join("outgoing")
            .join(id.to_string())
            .join(format!("{name}.zip"));
        let destination = archive.clone();
        tokio::task::spawn_blocking(move || pack_folder(&path, &destination))
            .await
            .map_err(display)??;
        path = archive;
    }
    let metadata = tokio::fs::metadata(&path).await.map_err(display)?;
    if !metadata.is_file() {
        return Err("请选择要发送的文件".into());
    }
    let name = safe_name(
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("附件"),
    );
    let offer = Offer {
        id,
        kind: Kind::File,
        text: None,
        name: Some(name.clone()),
        size: metadata.len(),
        sha256: Some(checksum(&path).await?),
        created_at: chrono::Utc::now().to_rfc3339(),
        reply_to_id,
    };
    start(
        app,
        state,
        session,
        Transfer {
            id,
            name,
            size: offer.size,
            offset: 0,
            upload: true,
            status: TransferStatus::Running,
            error: None,
            offer: Some(offer),
            path,
        },
    )
}

/// 文件夹以 ZIP 发送，符号链接和特殊文件不纳入归档。
fn pack_folder(source: &Path, output: &Path) -> Result<(), String> {
    let parent = output.parent().ok_or("压缩目录无效")?;
    if parent.starts_with(source) {
        return Err("请选择近传暂存目录之外的文件夹".into());
    }
    std::fs::create_dir_all(parent).map_err(display)?;
    let temporary = parent.join(".archive.part");
    let result = (|| {
        let mut writer = ZipWriter::new(File::create(&temporary).map_err(display)?);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .large_file(true);
        for entry in walkdir::WalkDir::new(source)
            .follow_links(false)
            .min_depth(1)
        {
            let entry = entry.map_err(display)?;
            let relative = entry.path().strip_prefix(source).map_err(display)?;
            let name = relative.to_str().ok_or("文件夹包含无法编码的名称")?;
            if name.contains('\\') {
                return Err("文件夹包含不支持的反斜杠文件名".into());
            }
            if entry.file_type().is_dir() {
                writer.add_directory(name, options).map_err(display)?;
            } else if entry.file_type().is_file() {
                writer.start_file(name, options).map_err(display)?;
                std::io::copy(&mut File::open(entry.path()).map_err(display)?, &mut writer)
                    .map_err(display)?;
            }
        }
        writer.finish().map_err(display)?;
        std::fs::rename(&temporary, output).map_err(display)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// 暂存剪贴板 PNG，让上传和重试复用普通附件路径。
pub async fn enqueue_image(
    app: &AppHandle,
    state: &Nearby,
    session: Session,
    id: Uuid,
    name: &str,
    png_base64: &str,
    reply_to_id: Option<Uuid>,
) -> Result<(), String> {
    if id.is_nil() || png_base64.len() > 24 * 1024 * 1024 {
        return Err("截图超出大小限制，请选取文件发送".into());
    }
    let store = Store::open(app)?;
    if let Some(item) = store.transfer(session.profile.server_id, id)? {
        if item.status != TransferStatus::Complete {
            start(app, state, session, item)?;
        }
        return Ok(());
    }
    let data = STANDARD.decode(png_base64).map_err(display)?;
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("截图不是有效的 PNG 文件".into());
    }
    let directory = store.root.join("outgoing").join(id.to_string());
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(display)?;
    let path = directory.join(format!("{}.png", safe_name(name.trim_end_matches(".png"))));
    tokio::fs::write(&path, data).await.map_err(display)?;
    enqueue(app, state, session, id, path, reply_to_id).await
}

/// 某一附件同时仅运行一个任务，暂停时保留已确认的偏移。
fn start(
    app: &AppHandle,
    state: &Nearby,
    session: Session,
    mut item: Transfer,
) -> Result<(), String> {
    let running = state.running.clone();
    let mut jobs = running.lock().map_err(display)?;
    if jobs.contains_key(&item.id) {
        return Ok(());
    }
    item.status = TransferStatus::Running;
    item.error = None;
    Store::open(app)?.save_transfer(session.profile.server_id, &item)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    jobs.insert(item.id, cancelled.clone());
    drop(jobs);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = if item.upload {
            send_files(&app, &session, &mut item, &cancelled).await
        } else {
            receive_file(&app, &session, &mut item, &cancelled).await
        };
        if let Err(error) = result {
            if cancelled.load(Ordering::Relaxed) {
                item.status = TransferStatus::Paused;
            } else {
                item.status = TransferStatus::Failed;
                item.error = Some(error);
            }
        }
        let _ = Store::open(&app).and_then(|db| db.save_transfer(session.profile.server_id, &item));
        if let Ok(mut jobs) = running.lock() {
            jobs.remove(&item.id);
        }
    });
    Ok(())
}

pub async fn action(
    app: &AppHandle,
    state: &Nearby,
    session: Session,
    id: Uuid,
    action: &str,
) -> Result<(), String> {
    let store = Store::open(app)?;
    let server = session.profile.server_id;
    let local = store.transfer(server, id)?;
    if matches!(action, "pause" | "cancel") {
        // 等待当前数据块落盘，再更改任务状态或删除部分下载。
        let active = state.running.lock().map_err(display)?.get(&id).cloned();
        if let Some(cancelled) = active {
            cancelled.store(true, Ordering::Relaxed);
            tokio::time::timeout(std::time::Duration::from_secs(37), async {
                loop {
                    if !state.running.lock().map_err(display)?.contains_key(&id) {
                        return Ok::<_, String>(());
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                }
            })
            .await
            .map_err(|_| "等待当前传输块结束超时")??;
        }
        if let Some(mut item) = store.transfer(server, id)? {
            if item.status == TransferStatus::Complete {
                return Ok(());
            }
            if item.upload {
                let _: Message = session
                    .api
                    .post(
                        &format!("/v1/group/files/{id}/decision"),
                        json!({ "action": action }),
                    )
                    .await
                    .map_err(display)?;
            } else if action == "cancel" {
                if let Some(directory) = item.path.parent() {
                    match tokio::fs::remove_file(directory.join(".download.part")).await {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(display(error)),
                    }
                }
                item.offset = 0;
            }
            item.status = if action == "cancel" {
                TransferStatus::Cancelled
            } else {
                TransferStatus::Paused
            };
            item.error = None;
            return store.save_transfer(server, &item);
        }
        return Err("找不到本机传输任务".into());
    }
    if !matches!(action, "accept" | "resume" | "retry") {
        return Err("无效的文件操作".into());
    }
    if let Some(mut item) = local {
        if item.status == TransferStatus::Complete && item.path.is_file() {
            return Ok(());
        }
        if item.upload {
            let remote: Result<Message, _> = session.api.get(&status_route(id)).await;
            if let Ok(remote) = remote {
                let decision = match remote.status {
                    Status::Paused => Some("resume"),
                    Status::Failed | Status::Cancelled | Status::Rejected => Some("retry"),
                    _ => None,
                };
                if let Some(decision) = decision {
                    let _: Message = session
                        .api
                        .post(
                            &format!("/v1/group/files/{id}/decision"),
                            json!({ "action": decision }),
                        )
                        .await
                        .map_err(display)?;
                }
            }
        } else if item.status == TransferStatus::Complete {
            item.offset = 0;
        }
        return start(app, state, session, item);
    }
    let remote: Message = session.api.get(&status_route(id)).await.map_err(display)?;
    if remote.status != Status::Complete || remote.kind != Kind::File {
        return Err("附件上传完成后即可下载".into());
    }
    let name = safe_name(remote.name.as_deref().unwrap_or("附件"));
    let dir = store.receive_folder()?.join(id.to_string());
    let path = dir.join(&name);
    start(
        app,
        state,
        session,
        Transfer {
            id,
            name,
            size: remote.size,
            offset: 0,
            upload: false,
            status: TransferStatus::Running,
            error: None,
            offer: None,
            path,
        },
    )
}

pub fn transfers(app: &AppHandle, state: &Nearby) -> Result<Vec<Transfer>, String> {
    let store = Store::open(app)?;
    let Some(profile) = store.profile()? else {
        return Ok(Vec::new());
    };
    let mut items = store.transfers(profile.server_id)?;
    let running = state.running.lock().map_err(display)?;
    for item in &mut items {
        // 进程重启后保留部分文件，并允许用户继续。
        if matches!(
            item.status,
            TransferStatus::Running | TransferStatus::Waiting
        ) && !running.contains_key(&item.id)
        {
            item.status = TransferStatus::Paused;
        }
        item.offer = None;
        item.path.clear();
    }
    Ok(items)
}

pub fn local_copy(app: &AppHandle, id: Uuid) -> Result<Transfer, String> {
    let store = Store::open(app)?;
    let profile = store.profile()?.ok_or("请先加入共享群组")?;
    store
        .transfer(profile.server_id, id)?
        .filter(|item| item.status == TransferStatus::Complete && item.path.is_file())
        .ok_or_else(|| "请先下载附件到本机".into())
}

#[derive(Serialize)]
pub struct Preview {
    pub mime: String,
    pub data: String,
}

/// 系统缩略图和聊天原图共用的附件格式。
pub(super) struct PreviewFormat {
    pub extension: String,
    pub kind: &'static str,
    mime: Option<&'static str>,
}

impl PreviewFormat {
    /// 只允许预览已支持的文件类型，内嵌显示另受 WebView 解码能力限制。
    fn from_extension(extension: &str) -> Option<Self> {
        let extension = extension.to_ascii_lowercase();
        let (kind, mime) = match extension.as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => ("image", Some("image/jpeg")),
            "png" => ("image", Some("image/png")),
            "gif" => ("image", Some("image/gif")),
            "webp" => ("image", Some("image/webp")),
            "bmp" => ("image", Some("image/bmp")),
            "avif" => ("image", Some("image/avif")),
            "heic" | "heif" | "tif" | "tiff" | "jp2" | "jxl" => ("image", None),
            "mp4" | "m4v" => ("video", Some("video/mp4")),
            "mov" => ("video", Some("video/quicktime")),
            "webm" => ("video", Some("video/webm")),
            "mkv" | "avi" => ("video", None),
            "pdf" => ("pdf", None),
            "mp3" | "wav" | "aac" | "m4a" | "flac" | "aiff" | "ogg" => ("audio", None),
            "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "txt"
            | "md" | "csv" | "rtf" | "pages" | "numbers" | "key" => ("document", None),
            _ => return None,
        };
        Some(Self {
            extension,
            kind,
            mime,
        })
    }

    /// 优先使用原始后缀，后缀缺失或不认识时只读取文件头，不改动本机副本。
    pub async fn detect(path: &Path, name: &str) -> Option<Self> {
        if let Some(format) = Path::new(name)
            .extension()
            .and_then(|ext| ext.to_str())
            .and_then(Self::from_extension)
        {
            return Some(format);
        }
        let path = path.to_owned();
        let detected = tokio::task::spawn_blocking(move || infer::get_from_path(path))
            .await
            .ok()?
            .ok()??;
        Self::from_extension(detected.extension())
    }
}

/// 限制内嵌预览数据量，大文件由系统应用打开。
pub async fn preview(app: &AppHandle, id: Uuid) -> Result<Option<Preview>, String> {
    let Ok(item) = local_copy(app, id) else {
        return Ok(None);
    };
    let Some(mime) = PreviewFormat::detect(&item.path, &item.name)
        .await
        .and_then(|format| format.mime)
    else {
        return Ok(None);
    };
    let file = tokio::fs::File::open(&item.path).await.map_err(display)?;
    let max_bytes = 12 * 1024 * 1024;
    if file.metadata().await.map_err(display)?.len() > max_bytes {
        return Ok(None);
    }
    let mut data = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut data)
        .await
        .map_err(display)?;
    if data.len() as u64 > max_bytes {
        return Ok(None);
    }
    Ok(Some(Preview {
        mime: mime.into(),
        data: STANDARD.encode(data),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names_keep_extensions_within_limits() {
        for stem in ["x".repeat(79), "🌄".repeat(100)] {
            let name = safe_name(&format!("{stem}.JPG"));
            assert!(name.ends_with(".JPG"));
            assert!(name.chars().count() <= 80 && name.len() <= 255);
        }
        assert_eq!(safe_name("旅行 照片.jpg"), "旅行 照片.jpg");
        assert_eq!(safe_name("..."), "附件");
        assert_eq!(safe_name("../ab:c.png"), "_ab_c.png");
    }

    #[tokio::test]
    async fn missing_extension_uses_media_signature() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.");
        std::fs::write(&path, [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]).unwrap();
        let format = PreviewFormat::detect(&path, "photo.").await.unwrap();
        assert_eq!(format.extension, "jpg");
        assert_eq!(format.mime, Some("image/jpeg"));
        std::fs::write(&path, b"not an image").unwrap();
        assert!(PreviewFormat::detect(&path, "photo.").await.is_none());
    }
}
