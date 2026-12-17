//! 近传主窗口 IPC 接口。

use std::path::PathBuf;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{
    discovery::{self, Computer},
    files::{self, Preview},
    link_preview,
    session::{self, ConnectionView, Nearby},
    store::{Store, Transfer, display},
    wire::{Events, Kind, Message, Offer, Page, Profile, Sync},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    profile: Option<Profile>,
    receive_folder: PathBuf,
}

#[tauri::command]
pub async fn nearby_settings(app: AppHandle) -> Result<Settings, String> {
    let store = Store::open(&app)?;
    Ok(Settings {
        profile: store.profile()?,
        receive_folder: store.receive_folder()?,
    })
}

#[tauri::command]
pub async fn nearby_join(
    app: AppHandle,
    state: State<'_, Nearby>,
    code: Option<String>,
    name: Option<String>,
) -> Result<ConnectionView, String> {
    state.join(&app, code, name).await
}

#[tauri::command]
pub async fn nearby_cancel_join(state: State<'_, Nearby>) -> Result<(), String> {
    state.cancel_join().await;
    Ok(())
}

#[tauri::command]
pub async fn nearby_discover() -> Result<Vec<Computer>, String> {
    discovery::discover().await.map_err(display)
}

#[tauri::command]
pub async fn nearby_rediscover(
    app: AppHandle,
    state: State<'_, Nearby>,
) -> Result<Option<ConnectionView>, String> {
    state.rediscover(&app).await
}

#[tauri::command]
pub async fn nearby_disconnect(app: AppHandle, state: State<'_, Nearby>) -> Result<(), String> {
    state.disconnect(&app).await
}

#[tauri::command]
pub async fn nearby_sync(app: AppHandle, state: State<'_, Nearby>) -> Result<Sync, String> {
    session::full_sync(&state.session(&app).await?.api).await
}

#[tauri::command]
pub async fn nearby_events(
    app: AppHandle,
    state: State<'_, Nearby>,
    after: u64,
    presence: u64,
    wait_ms: u32,
) -> Result<Events, String> {
    session::events(&state.session(&app).await?.api, after, presence, wait_ms).await
}

#[tauri::command]
pub async fn nearby_history(
    app: AppHandle,
    state: State<'_, Nearby>,
    before: Option<u64>,
) -> Result<Page, String> {
    session::page(&state.session(&app).await?.api, before).await
}

#[tauri::command]
pub async fn nearby_send_text(
    app: AppHandle,
    state: State<'_, Nearby>,
    id: Uuid,
    text: String,
    reply_to_id: Option<Uuid>,
) -> Result<Message, String> {
    let text = text.trim();
    if id.is_nil() || text.is_empty() || text.len() > 64 * 1024 {
        return Err("请输入 1 至 65536 字节的消息".into());
    }
    let offer = Offer {
        id,
        kind: Kind::Text,
        text: Some(text.into()),
        name: None,
        size: 0,
        sha256: None,
        created_at: chrono::Utc::now().to_rfc3339(),
        reply_to_id,
    };
    state
        .session(&app)
        .await?
        .api
        .post("/v1/group/messages", &offer)
        .await
        .map_err(display)
}

#[tauri::command]
pub async fn nearby_delete(
    app: AppHandle,
    state: State<'_, Nearby>,
    id: Uuid,
) -> Result<(), String> {
    let _: Value = state
        .session(&app)
        .await?
        .api
        .post(&format!("/v1/group/messages/{id}/delete"), json!({}))
        .await
        .map_err(display)?;
    Ok(())
}

#[tauri::command]
pub async fn nearby_clear(app: AppHandle, state: State<'_, Nearby>) -> Result<(), String> {
    let _: Value = state
        .session(&app)
        .await?
        .api
        .post("/v1/group/clear", json!({}))
        .await
        .map_err(display)?;
    Ok(())
}

#[tauri::command]
pub async fn nearby_rename(
    app: AppHandle,
    state: State<'_, Nearby>,
    name: String,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.encode_utf16().count() > 64 || name.chars().any(char::is_control) {
        return Err("请输入 1 至 64 个字符的设备名称".into());
    }
    let _: Value = state
        .session(&app)
        .await?
        .api
        .post("/v1/group/rename", json!({ "name": name }))
        .await
        .map_err(display)?;
    Ok(())
}

#[tauri::command]
pub async fn nearby_choose_files(
    window: WebviewWindow,
    folder: bool,
) -> Result<Vec<PathBuf>, String> {
    let (send, receive) = oneshot::channel();
    let picker = window.dialog().file().set_parent(&window);
    if folder {
        picker
            .set_title("选择要发送的文件夹")
            .pick_folder(move |path| {
                let _ = send.send(path.map(|path| vec![path]));
            });
    } else {
        picker
            .set_title("选择要发送的文件")
            .pick_files(move |paths| {
                let _ = send.send(paths);
            });
    }
    receive
        .await
        .map_err(display)?
        .unwrap_or_default()
        .into_iter()
        .map(|path| path.into_path().map_err(display))
        .collect()
}

#[tauri::command]
pub async fn nearby_send_file(
    app: AppHandle,
    state: State<'_, Nearby>,
    id: Uuid,
    path: PathBuf,
    reply_to_id: Option<Uuid>,
) -> Result<(), String> {
    if id.is_nil() {
        return Err("文件标识无效".into());
    }
    let session = state.session(&app).await?;
    files::enqueue(&app, &state, session, id, path, reply_to_id).await
}

#[tauri::command]
pub async fn nearby_send_image(
    app: AppHandle,
    state: State<'_, Nearby>,
    id: Uuid,
    name: String,
    png_base64: String,
    reply_to_id: Option<Uuid>,
) -> Result<(), String> {
    let session = state.session(&app).await?;
    files::enqueue_image(&app, &state, session, id, &name, &png_base64, reply_to_id).await
}

#[tauri::command]
pub async fn nearby_transfers(
    app: AppHandle,
    state: State<'_, Nearby>,
) -> Result<Vec<Transfer>, String> {
    files::transfers(&app, &state)
}

#[tauri::command]
pub async fn nearby_file_action(
    app: AppHandle,
    state: State<'_, Nearby>,
    id: Uuid,
    action: String,
) -> Result<(), String> {
    let session = state.session(&app).await?;
    files::action(&app, &state, session, id, &action).await
}

#[tauri::command]
pub async fn nearby_choose_receive_folder(window: WebviewWindow) -> Result<PathBuf, String> {
    let (send, receive) = oneshot::channel::<Option<FilePath>>();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("选择局域网传输接收目录")
        .pick_folder(move |path| {
            let _ = send.send(path);
        });
    let store = Store::open(window.app_handle())?;
    if let Some(path) = receive.await.map_err(display)? {
        let path = path.into_path().map_err(display)?;
        store.set_receive_folder(&path)?;
    }
    store.receive_folder()
}

#[tauri::command]
pub async fn nearby_open_receive_folder(app: AppHandle) -> Result<(), String> {
    let folder = Store::open(&app)?.receive_folder()?;
    tokio::fs::create_dir_all(&folder).await.map_err(display)?;
    crate::accounts::open_path_in_file_manager(&folder)
}

/// 恢复默认接收位置，已下载的文件仍使用原路径。
#[tauri::command]
pub async fn nearby_reset_receive_folder(app: AppHandle) -> Result<PathBuf, String> {
    Store::open(&app)?.reset_receive_folder()
}

/// 使用现有通知插件和系统提示音，后台时允许显示消息摘要。
#[tauri::command]
pub async fn nearby_alert(
    app: AppHandle,
    title: String,
    body: String,
    sound: bool,
    notification: bool,
) -> Result<(), String> {
    if notification {
        app.notification()
            .builder()
            .title(title)
            .body(body)
            .show()
            .map_err(display)?;
    }
    if sound {
        tokio::task::spawn_blocking(|| {
            std::process::Command::new("/usr/bin/afplay")
                .arg("/System/Library/Sounds/Pop.aiff")
                .status()
        })
        .await
        .map_err(display)?
        .map_err(display)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn nearby_open_file(app: AppHandle, id: Uuid, reveal: bool) -> Result<(), String> {
    let file = files::local_copy(&app, id)?;
    if reveal {
        std::process::Command::new("open")
            .arg("-R")
            .arg(file.path)
            .spawn()
            .map_err(display)?;
        return Ok(());
    }
    crate::accounts::open_path_in_file_manager(&file.path)
}

#[tauri::command]
pub async fn nearby_save_file(window: WebviewWindow, id: Uuid) -> Result<bool, String> {
    let file = files::local_copy(window.app_handle(), id)?;
    let (send, receive) = oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_file_name(&file.name)
        .set_title("附件另存为")
        .save_file(move |path| {
            let _ = send.send(path);
        });
    let Some(path) = receive.await.map_err(display)? else {
        return Ok(false);
    };
    let path = path.into_path().map_err(display)?;
    if let Ok(target) = std::fs::canonicalize(&path)
        && target == std::fs::canonicalize(&file.path).map_err(display)?
    {
        return Ok(true);
    }
    tokio::fs::copy(&file.path, &path).await.map_err(display)?;
    Ok(true)
}

#[tauri::command]
pub async fn nearby_preview(app: AppHandle, id: Uuid) -> Result<Option<Preview>, String> {
    files::preview(&app, id).await
}

/// 缩略图只读取经过本机传输记录校验的副本。
#[tauri::command]
pub async fn nearby_thumbnail(
    app: AppHandle,
    id: Uuid,
    name: String,
) -> Result<Option<super::thumbnail::Thumbnail>, String> {
    let Ok(file) = files::local_copy(&app, id) else {
        return Ok(None);
    };
    Ok(super::thumbnail::generate(&file.path, &name).await)
}

/// 复制路径时按当前群组和附件标识查找本机副本。
#[tauri::command]
pub async fn nearby_file_path(app: AppHandle, id: Uuid) -> Result<PathBuf, String> {
    Ok(files::local_copy(&app, id)?.path)
}

/// 大文件及系统能识别的文档交给 macOS 快速查看。
#[tauri::command]
pub async fn nearby_quick_look(app: AppHandle, id: Uuid) -> Result<(), String> {
    let file = files::local_copy(&app, id)?;
    let mut command = std::process::Command::new("/usr/bin/qlmanage");
    command.arg("-p");
    #[cfg(target_os = "macos")]
    if let Some(format) = files::PreviewFormat::detect(&file.path, &file.name).await
        && let Some(content_type) =
            objc2_uniform_type_identifiers::UTType::typeWithFilenameExtension(
                &objc2_foundation::NSString::from_str(&format.extension),
            )
    {
        command.arg("-c").arg(content_type.identifier().to_string());
    }
    command
        .arg(file.path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(display)?;
    Ok(())
}

/// 只为聊天中的首个网页请求公开预览，站点不支持时由气泡展示原链接。
#[tauri::command]
pub async fn nearby_link_preview(
    app: AppHandle,
    state: State<'_, Nearby>,
    link: String,
) -> Result<Option<link_preview::LinkPreview>, String> {
    let url = url::Url::parse(&link).map_err(display)?;
    Ok(link_preview::load(url, &state.previews, app.path().app_cache_dir().ok()).await)
}

#[tauri::command]
pub async fn nearby_open_link(link: String) -> Result<(), String> {
    let url = url::Url::parse(&link).map_err(display)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("仅支持 HTTP 和 HTTPS 链接".into());
    }
    std::process::Command::new("open")
        .arg(url.as_str())
        .spawn()
        .map_err(display)?;
    Ok(())
}
