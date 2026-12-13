//! 主窗口读取备份状态、保存设置与启动手动备份的命令入口。

use tauri::AppHandle;

use crate::backup::{self, BackupChange, BackupSnapshot};

/// 返回当前备份偏好和运行结果。
#[tauri::command]
pub(crate) async fn backup_status(app: AppHandle) -> Result<BackupSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || backup::snapshot(&app))
        .await
        .map_err(|error| format!("读取备份状态失败：{error}"))?
}

/// 保存一项备份偏好。
#[tauri::command]
pub(crate) async fn backup_update(app: AppHandle, change: BackupChange) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || backup::update(&app, change))
        .await
        .map_err(|error| format!("更新备份设置失败：{error}"))?
}

/// 在后台生成一个备份文件，直到完成或失败才返回。
#[tauri::command]
pub(crate) async fn backup_now(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || backup::run(&app, false))
        .await
        .map_err(|error| format!("备份任务异常：{error}"))?
}
