//! Codex 服务数据模型：完整对齐 cockpit-tools 的 codexapi 能力边界。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 默认本地服务端口（避开旧协议转换服务默认端口 15722，与 cockpit-tools 风格一致）。
pub(crate) const DEFAULT_SERVICE_PORT: u16 = 1455;
pub(crate) const SERVICE_PROVIDER_ID: &str = "wishbox-codex-service";
pub(crate) const SERVICE_PROVIDER_MARKER: &str = "wishbox_codex_service";
pub(crate) const MODEL_PRICING_VERSION: u32 = 1;

/// 监听范围：仅本机或局域网。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AccessScope {
    #[default]
    Localhost,
    Lan,
}

impl AccessScope {
    pub(crate) fn bind_host(self) -> &'static str {
        match self {
            Self::Localhost => "127.0.0.1",
            Self::Lan => "0.0.0.0",
        }
    }
}

/// 客户端 Base URL 使用的主机名。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub(crate) enum ClientBaseUrlHost {
    #[serde(rename = "127.0.0.1")]
    #[default]
    Loopback,
    #[serde(rename = "localhost")]
    Localhost,
}

impl ClientBaseUrlHost {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Loopback => "127.0.0.1",
            Self::Localhost => "localhost",
        }
    }
}

/// 账号调度策略（完整对标 cockpit-tools 10 种策略）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoutingStrategy {
    #[default]
    Auto,
    Random,
    SingleAccount,
    QuotaHighFirst,
    QuotaLowFirst,
    PlanHighFirst,
    PlanLowFirst,
    ExpirySoonFirst,
    FiveHourResetSoonFirst,
    Custom,
}

/// 账号速度档位偏好。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AccountSpeedTier {
    #[default]
    Standard,
    Fast,
    Ultrafast,
}

impl AccountSpeedTier {
    pub(crate) fn service_tier_wire(self) -> Option<&'static str> {
        match self {
            Self::Standard => None,
            Self::Fast => Some("priority"),
            Self::Ultrafast => Some("priority"),
        }
    }
}

/// 请求类型分类。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestKind {
    #[default]
    Text,
    ImageGeneration,
    ImageEdit,
    Other,
}

impl RequestKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::ImageGeneration => "image_generation",
            Self::ImageEdit => "image_edit",
            Self::Other => "other",
        }
    }

    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "image_generation" => Self::ImageGeneration,
            "image_edit" => Self::ImageEdit,
            "other" => Self::Other,
            _ => Self::Text,
        }
    }
}

/// 单个账号自定义路由规则。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CustomRoutingRule {
    pub(crate) account_id: String,
    #[serde(default = "default_rule_priority")]
    pub(crate) priority: i32,
    #[serde(default = "default_rule_weight")]
    pub(crate) weight: u32,
    #[serde(default)]
    pub(crate) is_backup: bool,
    #[serde(default)]
    pub(crate) is_preferred: bool,
}

fn default_rule_priority() -> i32 {
    100
}
fn default_rule_weight() -> u32 {
    100
}

/// 单个账号的禁用模型规则。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountModelRule {
    pub(crate) account_id: String,
    #[serde(default)]
    pub(crate) excluded_models: Vec<String>,
}

/// 单个账号的额度保护下限。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountQuotaFloors {
    pub(crate) hourly_percent: Option<u32>,
    pub(crate) weekly_percent: Option<u32>,
}

/// 模型别名规则（source => alias，fork 为 true 时同时保留原模型）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelAliasRule {
    pub(crate) source_model: String,
    pub(crate) alias: String,
    #[serde(default)]
    pub(crate) fork: bool,
}

/// 模型单价（每百万 Token 美元）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelPricing {
    pub(crate) model_id: String,
    pub(crate) input_usd_per_million: f64,
    pub(crate) output_usd_per_million: f64,
    #[serde(default)]
    pub(crate) cached_input_usd_per_million: Option<f64>,
}

/// 命名账号池。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NamedAccountPool {
    pub(crate) id: String,
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) account_ids: Vec<String>,
}

/// 客户端 API Key 配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceApiKey {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) key: String,
    #[serde(default = "default_true")]
    pub(crate) inherit_account_pool: bool,
    #[serde(default)]
    pub(crate) account_pool_id: Option<String>,
    #[serde(default)]
    pub(crate) account_ids: Vec<String>,
    #[serde(default)]
    pub(crate) priority_account_ids: Vec<String>,
    #[serde(default)]
    pub(crate) model_prefix: Option<String>,
    #[serde(default)]
    pub(crate) allowed_models: Vec<String>,
    #[serde(default)]
    pub(crate) excluded_models: Vec<String>,
    #[serde(default)]
    pub(crate) max_reasoning_effort: Option<String>,
    #[serde(default)]
    pub(crate) token_limit: Option<u64>,
    #[serde(default)]
    pub(crate) token_used: u64,
    #[serde(default = "default_true")]
    pub(crate) enabled: bool,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    #[serde(default)]
    pub(crate) last_used_at: Option<i64>,
}

/// 超时配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceTimeouts {
    #[serde(default = "default_connect_timeout_ms")]
    pub(crate) upstream_connect_timeout_ms: u64,
    #[serde(default = "default_stream_open_timeout_ms")]
    pub(crate) stream_open_timeout_ms: u64,
    #[serde(default = "default_stream_idle_timeout_ms")]
    pub(crate) stream_idle_timeout_ms: u64,
    #[serde(default = "default_request_timeout_ms")]
    pub(crate) request_timeout_ms: u64,
}

impl Default for ServiceTimeouts {
    fn default() -> Self {
        Self::long_wait()
    }
}

impl ServiceTimeouts {
    pub(crate) fn long_wait() -> Self {
        Self {
            upstream_connect_timeout_ms: 20_000,
            stream_open_timeout_ms: 180_000,
            stream_idle_timeout_ms: 180_000,
            request_timeout_ms: 600_000,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn short_wait() -> Self {
        Self {
            upstream_connect_timeout_ms: 10_000,
            stream_open_timeout_ms: 45_000,
            stream_idle_timeout_ms: 60_000,
            request_timeout_ms: 180_000,
        }
    }
}

fn default_connect_timeout_ms() -> u64 {
    20_000
}
fn default_stream_open_timeout_ms() -> u64 {
    180_000
}
fn default_stream_idle_timeout_ms() -> u64 {
    180_000
}
fn default_request_timeout_ms() -> u64 {
    600_000
}
fn default_true() -> bool {
    true
}
fn default_port() -> u16 {
    DEFAULT_SERVICE_PORT
}
fn default_session_affinity_ttl_ms() -> u64 {
    3_600_000
}
fn default_max_retry_credentials() -> u32 {
    3
}
fn default_max_retry_interval_ms() -> u64 {
    500
}
fn default_max_concurrent_image_requests() -> u32 {
    1
}
fn default_log_retention_days() -> u32 {
    30
}
fn default_timeout_preset_id() -> String {
    "long_wait".to_string()
}

/// 持久化核心配置集合。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexServiceCollection {
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default = "default_port")]
    pub(crate) port: u16,
    #[serde(default)]
    pub(crate) api_key: String,
    #[serde(default)]
    pub(crate) api_keys: Vec<ServiceApiKey>,
    #[serde(default)]
    pub(crate) account_pools: Vec<NamedAccountPool>,
    #[serde(default)]
    pub(crate) access_scope: AccessScope,
    #[serde(default)]
    pub(crate) client_base_url_host: ClientBaseUrlHost,
    #[serde(default)]
    pub(crate) upstream_proxy_url: Option<String>,
    #[serde(default)]
    pub(crate) routing_strategy: RoutingStrategy,
    #[serde(default)]
    pub(crate) custom_routing_rules: Vec<CustomRoutingRule>,
    #[serde(default)]
    pub(crate) account_model_rules: Vec<AccountModelRule>,
    #[serde(default)]
    pub(crate) account_quota_floors: HashMap<String, AccountQuotaFloors>,
    #[serde(default)]
    pub(crate) account_speeds: HashMap<String, AccountSpeedTier>,
    /// API 服务全局默认速度档位（单账号未单独指定时生效）。
    #[serde(default)]
    pub(crate) default_speed_tier: AccountSpeedTier,
    #[serde(default)]
    pub(crate) account_concurrency_limits: HashMap<String, u32>,
    #[serde(default)]
    pub(crate) model_aliases: Vec<ModelAliasRule>,
    #[serde(default)]
    pub(crate) excluded_models: Vec<String>,
    #[serde(default)]
    pub(crate) model_pricing_version: u32,
    #[serde(default)]
    pub(crate) model_pricings: Vec<ModelPricing>,
    #[serde(default)]
    pub(crate) debug_logs: bool,
    #[serde(default)]
    pub(crate) request_payload_logging: bool,
    #[serde(default)]
    pub(crate) immediate_sse_response: bool,
    #[serde(default = "default_max_concurrent_image_requests")]
    pub(crate) max_concurrent_image_requests: u32,
    #[serde(default)]
    pub(crate) max_account_concurrency: u32,
    #[serde(default)]
    pub(crate) account_concurrency_wait_ms: u64,
    #[serde(default = "default_true")]
    pub(crate) session_affinity: bool,
    #[serde(default = "default_session_affinity_ttl_ms")]
    pub(crate) session_affinity_ttl_ms: u64,
    #[serde(default = "default_max_retry_credentials")]
    pub(crate) max_retry_credentials: u32,
    #[serde(default = "default_max_retry_interval_ms")]
    pub(crate) max_retry_interval_ms: u64,
    #[serde(default)]
    pub(crate) timeouts: ServiceTimeouts,
    #[serde(default = "default_timeout_preset_id")]
    pub(crate) active_timeout_preset_id: String,
    #[serde(default)]
    pub(crate) disable_cooling: bool,
    #[serde(default)]
    pub(crate) restrict_free_accounts: bool,
    #[serde(default)]
    pub(crate) account_ids: Vec<String>,
    #[serde(default)]
    pub(crate) paused_account_ids: Vec<String>,
    /// Codex 桌面端底栏状态胶囊开关（默认开启，API 启动时自动注入并持续更新）。
    #[serde(default = "default_true")]
    pub(crate) desktop_capsule_enabled: bool,
    #[serde(default = "default_log_retention_days")]
    pub(crate) log_retention_days: u32,
    #[serde(default)]
    pub(crate) created_at: i64,
    #[serde(default)]
    pub(crate) updated_at: i64,
}

/// 聚合用量统计。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageStatsSummary {
    pub(crate) request_count: u64,
    pub(crate) success_count: u64,
    pub(crate) failure_count: u64,
    pub(crate) total_latency_ms: u64,
    pub(crate) total_first_response_ms: u64,
    pub(crate) first_response_samples: u64,
    pub(crate) total_output_generation_ms: u64,
    pub(crate) speed_output_tokens: u64,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) total_tokens: u64,
    pub(crate) cached_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) estimated_cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountUsageStat {
    pub(crate) account_id: String,
    pub(crate) alias: String,
    pub(crate) email: String,
    pub(crate) usage: UsageStatsSummary,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelUsageStat {
    pub(crate) model_id: String,
    pub(crate) usage: UsageStatsSummary,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiKeyUsageStat {
    pub(crate) api_key_id: String,
    pub(crate) label: String,
    pub(crate) usage: UsageStatsSummary,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageTrendPoint {
    pub(crate) bucket_start: i64,
    pub(crate) usage: UsageStatsSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceStatsWindow {
    pub(crate) since: i64,
    pub(crate) until: i64,
    pub(crate) updated_at: i64,
    pub(crate) totals: UsageStatsSummary,
    pub(crate) accounts: Vec<AccountUsageStat>,
    pub(crate) models: Vec<ModelUsageStat>,
    pub(crate) api_keys: Vec<ApiKeyUsageStat>,
    pub(crate) trend: Vec<UsageTrendPoint>,
    pub(crate) trend_hourly: bool,
}

/// 单条请求日志。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceRequestLog {
    pub(crate) id: i64,
    pub(crate) timestamp: i64,
    pub(crate) request_id: String,
    /// 客户端原始 `x-client-request-id` 请求头（仅作排障关联；部分客户端会在整个会话内复用同一值）。
    pub(crate) client_request_id: Option<String>,
    pub(crate) account_id: String,
    pub(crate) account_alias: String,
    pub(crate) account_email: String,
    pub(crate) api_key_id: String,
    pub(crate) api_key_label: String,
    pub(crate) client_protocol: String,
    pub(crate) upstream_protocol: String,
    pub(crate) model_id: String,
    pub(crate) requested_model: String,
    pub(crate) upstream_model: String,
    pub(crate) request_kind: RequestKind,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) success: bool,
    pub(crate) http_status: Option<u16>,
    pub(crate) error_category: String,
    pub(crate) error_message: String,
    pub(crate) latency_ms: u64,
    pub(crate) first_response_ms: Option<u64>,
    pub(crate) output_generation_ms: Option<u64>,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) total_tokens: u64,
    pub(crate) cached_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) estimated_cost_usd: f64,
    pub(crate) session_id: Option<String>,
    pub(crate) thread_id: Option<String>,
    pub(crate) peer_ip: String,
    pub(crate) fallback_note: Option<String>,
}

/// 单条请求详情（含尝试轨迹与可选载荷）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceRequestDetail {
    pub(crate) log: ServiceRequestLog,
    pub(crate) request_payload: Option<String>,
    pub(crate) response_payload: Option<String>,
    pub(crate) attempts_json: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestLogQuery {
    #[serde(default = "default_page")]
    pub(crate) page: u32,
    #[serde(default = "default_page_size")]
    pub(crate) page_size: u32,
    pub(crate) start_at: Option<i64>,
    pub(crate) end_at: Option<i64>,
    pub(crate) account_id: Option<String>,
    pub(crate) api_key_id: Option<String>,
    pub(crate) model_query: Option<String>,
    pub(crate) search: Option<String>,
    pub(crate) success: Option<bool>,
    pub(crate) protocol: Option<String>,
}

fn default_page() -> u32 {
    1
}
fn default_page_size() -> u32 {
    20
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestLogPage {
    pub(crate) items: Vec<ServiceRequestLog>,
    pub(crate) total: u64,
    pub(crate) page: u32,
    pub(crate) page_size: u32,
    pub(crate) total_pages: u32,
}

/// 单账号冷却与健康状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountHealthState {
    pub(crate) account_id: String,
    pub(crate) alias: String,
    pub(crate) email: String,
    pub(crate) available: bool,
    pub(crate) paused: bool,
    pub(crate) active_connections: u32,
    pub(crate) consecutive_failures: u32,
    pub(crate) last_success_at: Option<i64>,
    pub(crate) last_failure_at: Option<i64>,
    pub(crate) last_failure_status: Option<u16>,
    pub(crate) last_failure_category: Option<String>,
    pub(crate) last_failure_message: Option<String>,
    pub(crate) cooldown_until: Option<i64>,
    pub(crate) cooldown_remaining_ms: u64,
    pub(crate) scheduler_reason: Option<String>,
    pub(crate) five_hour_remaining_percent: Option<u32>,
    pub(crate) weekly_remaining_percent: Option<u32>,
}

/// 账号池按套餐分组的额度汇总（5h / 周均为该套餐成员剩余百分比累加值，可超过 100%）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlanQuotaSummary {
    pub(crate) plan: String,
    pub(crate) count: usize,
    pub(crate) available_count: usize,
    pub(crate) five_hour_remaining_percent: Option<f64>,
    pub(crate) weekly_remaining_percent: Option<f64>,
}

/// 账号池实时额度与健康概览（5h / 周为池内成员剩余百分比累加值，同时供底栏状态胶囊使用）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PoolQuotaOverview {
    pub(crate) total_accounts: usize,
    pub(crate) available_accounts: usize,
    pub(crate) paused_accounts: usize,
    pub(crate) cooling_accounts: usize,
    pub(crate) abnormal_accounts: usize,
    pub(crate) five_hour_remaining_percent: Option<f64>,
    pub(crate) weekly_remaining_percent: Option<f64>,
    pub(crate) plans: Vec<PlanQuotaSummary>,
}

/// Codex 桌面端本机配置接管状态。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProfileAttachmentState {
    pub(crate) codex_home: String,
    pub(crate) attached: bool,
    pub(crate) config_attached: bool,
    pub(crate) auth_attached: bool,
    pub(crate) model_provider: Option<String>,
    pub(crate) base_url: Option<String>,
    pub(crate) expected_base_url: String,
    pub(crate) has_backup: bool,
    pub(crate) diagnostics: Vec<String>,
}

/// Codex 桌面端底栏状态胶囊实时连接与指标状态。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DesktopCapsuleStatus {
    pub(crate) enabled: bool,
    pub(crate) service_running: bool,
    pub(crate) active: bool,
    pub(crate) desktop_installed: bool,
    pub(crate) desktop_app_path: Option<String>,
    pub(crate) desktop_running: bool,
    pub(crate) cdp_port: Option<u16>,
    pub(crate) connected_targets: usize,
    pub(crate) injected: bool,
    pub(crate) needs_cdp_relaunch: bool,
    pub(crate) last_pushed_at: Option<i64>,
    pub(crate) last_error: Option<String>,
    pub(crate) five_hour_percent: Option<f64>,
    pub(crate) weekly_percent: Option<f64>,
    pub(crate) tokens_per_second: Option<f64>,
    pub(crate) cache_hit_rate: Option<f64>,
    pub(crate) sample_requests: u64,
    pub(crate) current_thread_id: Option<String>,
}

/// 返回给前端的完整 Codex 服务状态快照。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexServiceState {
    pub(crate) collection: CodexServiceCollection,
    pub(crate) running: bool,
    pub(crate) active_connections: u32,
    pub(crate) base_url: String,
    pub(crate) lan_base_url: Option<String>,
    pub(crate) model_ids: Vec<String>,
    pub(crate) model_pricing_presets: Vec<ModelPricing>,
    pub(crate) last_error: Option<String>,
    pub(crate) default_profile: ProfileAttachmentState,
    pub(crate) quota_overview: PoolQuotaOverview,
    pub(crate) account_health: Vec<AccountHealthState>,
    pub(crate) desktop_capsule: DesktopCapsuleStatus,
    pub(crate) daily_stats: ServiceStatsWindow,
}

/// 单账号在 Codex 服务中的聚合详情（供账号卡「API 详情」抽屉使用）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountApiDetail {
    pub(crate) account_id: String,
    pub(crate) in_pool: bool,
    pub(crate) paused: bool,
    pub(crate) service_running: bool,
    pub(crate) service_base_url: String,
    pub(crate) health: Option<AccountHealthState>,
    pub(crate) quota_floors: AccountQuotaFloors,
    pub(crate) concurrency_limit: Option<u32>,
    pub(crate) speed_tier: Option<AccountSpeedTier>,
    pub(crate) excluded_models: Vec<String>,
    pub(crate) custom_rule: CustomRoutingRule,
    pub(crate) named_pool_labels: Vec<String>,
    pub(crate) scoped_api_key_labels: Vec<String>,
    pub(crate) stats_today: UsageStatsSummary,
    pub(crate) stats_all: UsageStatsSummary,
    pub(crate) recent_logs: Vec<ServiceRequestLog>,
}

/// 批量加入账号结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppendMembersResult {
    pub(crate) state: CodexServiceState,
    pub(crate) added_account_ids: Vec<String>,
    pub(crate) skipped_account_ids: Vec<String>,
    pub(crate) message: String,
}

/// 在线测试请求输入与结果。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceTestRequest {
    pub(crate) model: Option<String>,
    pub(crate) api_key_id: Option<String>,
    /// "responses" | "chat_completions" | "anthropic_messages"
    pub(crate) protocol: Option<String>,
    pub(crate) prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceTestResult {
    pub(crate) ok: bool,
    pub(crate) protocol: String,
    pub(crate) model_id: String,
    pub(crate) http_status: Option<u16>,
    pub(crate) latency_ms: u64,
    pub(crate) account_id: Option<String>,
    pub(crate) account_alias: Option<String>,
    pub(crate) output: Option<String>,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cached_tokens: u64,
    pub(crate) error: Option<String>,
}

/// Claude Code settings.json 接管预览。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClaudeCodeSettingsPreview {
    pub(crate) path: String,
    pub(crate) applied: bool,
    pub(crate) has_backup: bool,
    pub(crate) base_url: String,
    pub(crate) api_key_label: String,
    pub(crate) changes: HashMap<String, String>,
}

/// 默认模型单价预设（美元 / 1M tokens）。
pub(crate) fn default_model_pricing_presets() -> Vec<ModelPricing> {
    vec![
        ModelPricing {
            model_id: "gpt-5.4".to_string(),
            input_usd_per_million: 2.50,
            output_usd_per_million: 15.00,
            cached_input_usd_per_million: Some(0.25),
        },
        ModelPricing {
            model_id: "gpt-5.4-mini".to_string(),
            input_usd_per_million: 0.75,
            output_usd_per_million: 4.50,
            cached_input_usd_per_million: Some(0.075),
        },
        ModelPricing {
            model_id: "gpt-5.3-codex".to_string(),
            input_usd_per_million: 1.75,
            output_usd_per_million: 14.00,
            cached_input_usd_per_million: Some(0.175),
        },
        ModelPricing {
            model_id: "gpt-5.2-codex".to_string(),
            input_usd_per_million: 1.75,
            output_usd_per_million: 14.00,
            cached_input_usd_per_million: Some(0.175),
        },
        ModelPricing {
            model_id: "gpt-5.2".to_string(),
            input_usd_per_million: 1.75,
            output_usd_per_million: 14.00,
            cached_input_usd_per_million: Some(0.175),
        },
        ModelPricing {
            model_id: "gpt-5.1-codex".to_string(),
            input_usd_per_million: 1.25,
            output_usd_per_million: 10.00,
            cached_input_usd_per_million: Some(0.125),
        },
        ModelPricing {
            model_id: "gpt-5.1-codex-mini".to_string(),
            input_usd_per_million: 0.25,
            output_usd_per_million: 2.00,
            cached_input_usd_per_million: Some(0.025),
        },
        ModelPricing {
            model_id: "gpt-5-codex".to_string(),
            input_usd_per_million: 1.25,
            output_usd_per_million: 10.00,
            cached_input_usd_per_million: Some(0.125),
        },
        ModelPricing {
            model_id: "gpt-5".to_string(),
            input_usd_per_million: 1.25,
            output_usd_per_million: 10.00,
            cached_input_usd_per_million: Some(0.125),
        },
        ModelPricing {
            model_id: "gpt-6.2-sol".to_string(),
            input_usd_per_million: 2.50,
            output_usd_per_million: 15.00,
            cached_input_usd_per_million: Some(0.25),
        },
        ModelPricing {
            model_id: "gpt-6.2-astra".to_string(),
            input_usd_per_million: 5.00,
            output_usd_per_million: 25.00,
            cached_input_usd_per_million: Some(0.50),
        },
        ModelPricing {
            model_id: "gpt-6.1-terra".to_string(),
            input_usd_per_million: 1.75,
            output_usd_per_million: 14.00,
            cached_input_usd_per_million: Some(0.175),
        },
        ModelPricing {
            model_id: "gpt-6.1-sol".to_string(),
            input_usd_per_million: 2.00,
            output_usd_per_million: 12.00,
            cached_input_usd_per_million: Some(0.20),
        },
        ModelPricing {
            model_id: "gpt-6-astra".to_string(),
            input_usd_per_million: 4.00,
            output_usd_per_million: 20.00,
            cached_input_usd_per_million: Some(0.40),
        },
        ModelPricing {
            model_id: "gpt-6-sol".to_string(),
            input_usd_per_million: 1.75,
            output_usd_per_million: 12.00,
            cached_input_usd_per_million: Some(0.175),
        },
        ModelPricing {
            model_id: "gpt-6-luna".to_string(),
            input_usd_per_million: 0.75,
            output_usd_per_million: 4.50,
            cached_input_usd_per_million: Some(0.075),
        },
        ModelPricing {
            model_id: "gpt-5.6-luna".to_string(),
            input_usd_per_million: 0.60,
            output_usd_per_million: 3.60,
            cached_input_usd_per_million: Some(0.06),
        },
        ModelPricing {
            model_id: "o3".to_string(),
            input_usd_per_million: 2.00,
            output_usd_per_million: 8.00,
            cached_input_usd_per_million: Some(0.50),
        },
        ModelPricing {
            model_id: "o4-mini".to_string(),
            input_usd_per_million: 1.10,
            output_usd_per_million: 4.40,
            cached_input_usd_per_million: Some(0.275),
        },
    ]
}

/// 读取本机 Codex CLI 缓存的实时可见模型列表（若无缓存则返回空）。
#[cfg(not(test))]
fn discover_local_codex_cached_models() -> Vec<String> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let path = home.join(".codex").join("models_cache.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let arr = val
        .as_array()
        .or_else(|| val.get("models").and_then(|v| v.as_array()))
        .or_else(|| val.get("data").and_then(|v| v.as_array()));
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let visibility = item
            .get("visibility")
            .and_then(|v| v.as_str())
            .unwrap_or("list");
        if visibility.eq_ignore_ascii_case("hide") {
            continue;
        }
        if let Some(slug) = item
            .get("slug")
            .or_else(|| item.get("id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.push(slug.to_string());
        }
    }
    out
}

#[cfg(test)]
fn discover_local_codex_cached_models() -> Vec<String> {
    Vec::new()
}

/// Codex CLI 快速启动方案。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CliLaunchPlan {
    pub(crate) command: String,
    pub(crate) base_url: String,
    pub(crate) working_dir: String,
    pub(crate) key_label: String,
    pub(crate) launched: bool,
}

/// 内置 Codex OAuth 支持的默认模型列表（优先合并本机 ~/.codex/models_cache.json 实时可见模型）。
pub(crate) fn builtin_codex_model_ids() -> Vec<String> {
    let mut out = discover_local_codex_cached_models();
    let fallbacks = [
        "gpt-5.4",
        "gpt-5.4-mini",
        "gpt-5.3-codex",
        "gpt-5.2-codex",
        "gpt-5.2",
        "gpt-5.1-codex",
        "gpt-5.1-codex-max",
        "gpt-5.1-codex-mini",
        "gpt-5-codex",
        "gpt-5",
        "o3",
        "o4-mini",
    ];
    for id in fallbacks {
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(id)) {
            out.push(id.to_string());
        }
    }
    out
}
