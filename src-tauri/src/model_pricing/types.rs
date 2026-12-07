//! 全系统模型定价数据结构（前后端 IPC 与内存查价共用）。

use serde::{Deserialize, Serialize};

/// 单条模型定价记录（返回给前端与持久化的标准形态）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingItem {
    pub model_id: String,
    pub display_name: String,
    pub input_cost_per_million: String,
    pub output_cost_per_million: String,
    pub cache_read_cost_per_million: String,
    pub cache_creation_cost_per_million: String,
    /// `true` 表示来自内置种子或远程官方同步；`false` 表示用户手动新增或修改过的自定义单价。
    pub builtin: bool,
    pub updated_at_ms: i64,
}

/// 内存查价使用的浮点费率（单位：美元 / 每百万 Token）。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPricingRates {
    pub model_id: String,
    pub display_name: String,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_creation: f64,
    pub builtin: bool,
}

/// 新增或编辑定价时的输入参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingSaveInput {
    pub model_id: String,
    #[serde(default)]
    pub display_name: String,
    pub input_cost_per_million: String,
    pub output_cost_per_million: String,
    #[serde(default = "default_zero_price")]
    pub cache_read_cost_per_million: String,
    #[serde(default = "default_zero_price")]
    pub cache_creation_cost_per_million: String,
}

fn default_zero_price() -> String {
    "0".to_string()
}

/// 分页与关键词查询参数。
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingListQuery {
    pub search: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

/// 列表查询结果（附带自动刷新与上次同步元信息）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingListResult {
    pub items: Vec<ModelPricingItem>,
    pub total: usize,
    pub refresh_interval_minutes: u32,
    pub last_synced_at_ms: Option<i64>,
    pub last_sync_source: Option<String>,
}

/// 一键联网拉价同步结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingSyncResult {
    pub source: String,
    pub updated: usize,
    pub added: usize,
    pub skipped_custom: usize,
    pub unchanged: usize,
    pub total: usize,
    pub synced_at_ms: i64,
    pub codex_logs_repriced: u64,
}

/// 修改自动刷新间隔的返回结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingRefreshIntervalResult {
    pub refresh_interval_minutes: u32,
    pub message: String,
}

/// 从远程价目接口解析出的单条原始模型单价。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPricingRow {
    pub model_id: String,
    pub display_name: String,
    pub input_cost_per_million: String,
    pub output_cost_per_million: String,
    pub cache_read_cost_per_million: String,
    pub cache_creation_cost_per_million: String,
}

/// 远程价目拉取结果。
#[derive(Debug, Clone)]
pub struct FetchedCatalog {
    pub source: String,
    pub rows: Vec<CatalogPricingRow>,
}

/// 单次调用或聚合切片的成本明细（美元）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CostBreakdown {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_creation: f64,
    pub total: f64,
    pub cache_savings: f64,
    pub priced: bool,
}
