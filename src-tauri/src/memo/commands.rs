//! 备忘录主窗口命令

use tauri::AppHandle;

use super::store::{
    self, MemoExportResult, MemoImportResult, MemoSnapshot, SaveCategoryInput, SaveMemoInput,
    SaveMemoResult,
};

#[tauri::command]
pub async fn memo_snapshot(app: AppHandle) -> Result<MemoSnapshot, String> {
    store::memo_snapshot(app).await
}

#[tauri::command]
pub async fn memo_save_category(
    app: AppHandle,
    input: SaveCategoryInput,
) -> Result<MemoSnapshot, String> {
    store::memo_save_category(app, input).await
}

#[tauri::command]
pub async fn memo_reorder_categories(
    app: AppHandle,
    ids: Vec<String>,
) -> Result<MemoSnapshot, String> {
    store::memo_reorder_categories(app, ids).await
}

#[tauri::command]
pub async fn memo_delete_category(
    app: AppHandle,
    id: String,
    move_to_category_id: Option<String>,
) -> Result<MemoSnapshot, String> {
    store::memo_delete_category(app, id, move_to_category_id).await
}

#[tauri::command]
pub async fn memo_save_item(
    app: AppHandle,
    input: SaveMemoInput,
) -> Result<SaveMemoResult, String> {
    store::memo_save_item(app, input).await
}

#[tauri::command]
pub async fn memo_toggle_pin(
    app: AppHandle,
    id: String,
    pinned: bool,
) -> Result<MemoSnapshot, String> {
    store::memo_toggle_pin(app, id, pinned).await
}

#[tauri::command]
pub async fn memo_move_category(
    app: AppHandle,
    ids: Vec<String>,
    category_id: Option<String>,
) -> Result<MemoSnapshot, String> {
    store::memo_move_category(app, ids, category_id).await
}

#[tauri::command]
pub async fn memo_trash_items(app: AppHandle, ids: Vec<String>) -> Result<MemoSnapshot, String> {
    store::memo_trash_items(app, ids).await
}

#[tauri::command]
pub async fn memo_restore_items(app: AppHandle, ids: Vec<String>) -> Result<MemoSnapshot, String> {
    store::memo_restore_items(app, ids).await
}

#[tauri::command]
pub async fn memo_delete_permanently(
    app: AppHandle,
    ids: Vec<String>,
) -> Result<MemoSnapshot, String> {
    store::memo_delete_permanently(app, ids).await
}

#[tauri::command]
pub async fn memo_empty_trash(app: AppHandle) -> Result<MemoSnapshot, String> {
    store::memo_empty_trash(app).await
}

#[tauri::command]
pub async fn memo_export_json(app: AppHandle, path: String) -> Result<MemoExportResult, String> {
    store::memo_export_json(app, path).await
}

#[tauri::command]
pub async fn memo_import_json(
    app: AppHandle,
    path: String,
    merge: Option<bool>,
) -> Result<MemoImportResult, String> {
    store::memo_import_json(app, path, merge).await
}

#[tauri::command]
pub async fn memo_export_markdown(path: String, content: String) -> Result<String, String> {
    store::memo_export_markdown(path, content).await
}

#[tauri::command]
pub async fn memo_open_data_dir(app: AppHandle) -> Result<(), String> {
    store::memo_open_data_dir(app).await
}
