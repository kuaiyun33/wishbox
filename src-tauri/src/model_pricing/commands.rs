//! 全系统模型定价 Tauri 命令边界。

use tauri::AppHandle;

use super::types::{
    ModelPricingItem, ModelPricingListQuery, ModelPricingListResult,
    ModelPricingRefreshIntervalResult, ModelPricingSaveInput, ModelPricingSyncResult,
};

async fn blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| format!("模型定价后台任务异常：{e}"))?
}

/// 查询全系统模型定价表与同步配置。
#[tauri::command]
pub(crate) async fn model_pricing_list(
    app: AppHandle,
    query: Option<ModelPricingListQuery>,
) -> Result<ModelPricingListResult, String> {
    blocking(move || super::list(&app, query.as_ref())).await
}

/// 新增或编辑一条自定义模型定价（自动重算 Codex 历史日志并通知前端刷新）。
#[tauri::command]
pub(crate) async fn model_pricing_save(
    app: AppHandle,
    input: ModelPricingSaveInput,
) -> Result<ModelPricingItem, String> {
    blocking(move || super::save(&app, &input)).await
}

/// 删除一条模型定价（自动重算 Codex 历史日志并通知前端刷新）。
#[tauri::command]
pub(crate) async fn model_pricing_delete(
    app: AppHandle,
    model_id: String,
) -> Result<bool, String> {
    blocking(move || super::delete(&app, &model_id)).await
}

/// 一键从 models.dev（失败自动回落 LiteLLM）拉取官方单价并同步内置行，保留自定义行。
#[tauri::command]
pub(crate) async fn model_pricing_sync_catalog(
    app: AppHandle,
) -> Result<ModelPricingSyncResult, String> {
    blocking(move || super::sync_from_catalog(&app)).await
}

/// 设置后台自动拉价间隔（分钟），并立即按新间隔重新调度。
#[tauri::command]
pub(crate) async fn model_pricing_set_refresh_interval(
    app: AppHandle,
    minutes: u32,
) -> Result<ModelPricingRefreshIntervalResult, String> {
    blocking(move || super::set_refresh_interval_minutes(&app, minutes)).await
}
