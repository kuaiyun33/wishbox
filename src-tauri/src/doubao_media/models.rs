//! 豆包媒体网关数据模型与前后端 IPC 契约。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 本地 HTTP 媒体网关默认兜底端口（冷门高位端口，避开 8787 等常用端口；首次运行还会自动分配空闲随机端口并持久化）。
pub(crate) const DEFAULT_GATEWAY_PORT: u16 = 27613;
/// 默认主账号固定 ID（零迁移复用既有 `doubao-media` 内置浏览器分舱与 `chrome-profile`）。
pub(crate) const DEFAULT_ACCOUNT_ID: &str = "default";
/// 默认主账号内置浏览器逻辑会话 ID。
pub(crate) const DEFAULT_EMBEDDED_SESSION_ID: &str = "doubao-media";
/// 默认主账号外部浏览器 Profile 子目录名。
pub(crate) const DEFAULT_PROFILE_DIR_NAME: &str = "chrome-profile";

/// 持久化配置（存放在 app_data_dir()/doubao-media/config.json）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoMediaConfig {
    /// 本地 HTTP 媒体网关监听端口（默认自动分配冷门高位空闲端口，兜底 27613）。
    pub gateway_port: u16,
    /// 隔离豆包浏览器工位 CDP 调试端口（默认 9226）。
    pub cdp_port: u16,
    /// 是否随随心百宝启动自动拉起上次启用的服务。
    pub enabled: bool,
    /// 应用退出时是否自动停止网关与隔离工位（开启开机自启或外部常驻时可关闭）。
    pub stop_on_exit: bool,
    /// 自定义 Chromium 浏览器路径（为空时自动探测 Chrome / Edge / Brave）。
    pub browser_bin: String,
    /// 自定义 Node.js 可执行文件路径（为空时自动探测）。
    pub node_bin: String,
    /// 自定义 Python 3 可执行文件路径（为空时自动探测）。
    pub python_bin: String,
    /// 自定义 FFmpeg 可执行文件路径（为空时自动探测）。
    pub ffmpeg_bin: String,
    /// 跨工程默认工作区根目录（对应 .env.local 中的 DEFAULT_PROJECT_ROOT）。
    pub default_project_root: String,
    /// 火山方舟 API Base URL。
    pub ark_base_url: String,
    /// 火山方舟音频模型 ID。
    pub ark_audio_model: String,
    /// 火山方舟云端生图模型 ID。
    pub ark_image_model: String,
    /// 是否显式允许火山方舟云端生图（默认 false，强制走免费隔离豆包工位）。
    pub ark_image_enabled: bool,
    /// 异常告警时是否循环播报 MCP 警告提示音（默认 true）。
    #[serde(default = "default_true")]
    pub alert_sound_enabled: bool,
}

impl Default for DoubaoMediaConfig {
    fn default() -> Self {
        Self {
            gateway_port: DEFAULT_GATEWAY_PORT,
            cdp_port: 9226,
            enabled: false,
            stop_on_exit: true,
            browser_bin: String::new(),
            node_bin: String::new(),
            python_bin: String::new(),
            ffmpeg_bin: String::new(),
            default_project_root: String::new(),
            ark_base_url: "https://ark.cn-beijing.volces.com/api/v3".to_string(),
            ark_audio_model: "doubao-seed-audio-1-5-261128".to_string(),
            ark_image_model: "doubao-seedream-5-5-261028".to_string(),
            ark_image_enabled: false,
            alert_sound_enabled: true,
        }
    }
}

/// 脱敏后的语音控制台凭据摘要（绝不向前端回传明文密钥）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VoiceCredentialsSummary {
    pub has_voice_api_key: bool,
    pub masked_voice_api_key: String,
    pub has_app_id: bool,
    pub masked_app_id: String,
    pub has_access_key: bool,
    pub masked_access_key: String,
    pub configured: bool,
}

/// 探测到的本机浏览器候选。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetectedBrowser {
    pub name: String,
    pub path: String,
}

/// 本机运行时依赖探测结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RuntimeEnvInfo {
    pub engine_dir: String,
    pub engine_ready: bool,
    pub data_dir: String,
    pub profile_dir: String,
    pub node_bin: String,
    pub node_version: String,
    pub node_ready: bool,
    pub browser_bin: String,
    pub browser_name: String,
    pub browser_ready: bool,
    #[serde(default)]
    pub browser_is_embedded: bool,
    pub detected_browsers: Vec<DetectedBrowser>,
    pub python_bin: String,
    pub python_pillow_ready: bool,
    pub ffmpeg_bin: String,
    pub ffmpeg_ready: bool,
}

/// 独立隔离豆包工位实时状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkerStatus {
    pub running: bool,
    pub cdp_alive: bool,
    pub logged_in: Option<bool>,
    /// `stopped` | `headless` | `visible` | `logging_in`
    pub mode: String,
    pub port: u16,
    pub cdp_url: String,
    pub href: String,
    pub worker_process_count: usize,
    pub visible_window_count: usize,
    pub personal_doubao_count: usize,
    pub error: Option<String>,
}

/// 本地 HTTP 媒体网关统计计数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GatewayStats {
    pub started_at: String,
    pub images_ok: u64,
    #[serde(default)]
    pub videos_ok: u64,
    pub audio_ok: u64,
    pub speech_ok: u64,
    pub errors: u64,
}

/// 本地 HTTP 媒体网关实时状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GatewayStatus {
    pub running: bool,
    pub port: u16,
    pub base_url: String,
    pub doubao_pending: u64,
    pub image_ready: bool,
    pub image_recovery_hint: Option<String>,
    pub default_image_provider: String,
    pub default_audio_provider: String,
    pub default_speech_provider: String,
    pub voice_preset_count: usize,
    pub sfx_preset_count: usize,
    pub stats: GatewayStats,
}

/// 单条脱敏火山方舟密钥（绝不包含明文 API Key / SK）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArkKeyEntry {
    pub id: String,
    pub label: String,
    pub masked_key: String,
    pub has_billing_creds: bool,
    pub masked_access_key: String,
    pub volc_region: String,
    pub enabled: bool,
    pub auto_paused: bool,
    pub auto_pause_reason: String,
    pub status: String,
    pub healthy_now: bool,
    pub cooldown_remaining_sec: u64,
    pub success_count: u64,
    pub fail_count: u64,
    pub consecutive_fails: u64,
    pub last_used_at: String,
    pub last_error: String,
    pub last_http_status: u64,
    pub manual_limits: Value,
    pub model_quotas: Value,
    pub quota_snapshot: Value,
    pub created_at: String,
}

/// 火山方舟密钥池统计摘要。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArkPoolSummary {
    pub total: usize,
    pub enabled: usize,
    pub manual_disabled: usize,
    pub auto_paused: usize,
    pub healthy: usize,
    pub cooling_down: usize,
    pub exhausted: usize,
    pub invalid: usize,
}

/// 火山方舟密钥池公开状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArkPoolState {
    pub strategy: String,
    pub auto_refresh_interval_sec: u64,
    pub last_quota_refresh_at: String,
    pub summary: ArkPoolSummary,
    pub keys: Vec<ArkKeyEntry>,
}

/// MCP 客户端接入状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpClientStatus {
    pub id: String,
    pub name: String,
    pub server_name: String,
    pub config_path: String,
    pub config_exists: bool,
    pub installed: bool,
    pub points_to_current: bool,
    pub has_backup: bool,
}

/// 隔离与进程树自检结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IsolationReport {
    pub worker_mode: String,
    pub worker_process_count: usize,
    pub visible_window_count: usize,
    pub personal_doubao_count: usize,
    pub personal_browser_count: usize,
    pub profile_dir: String,
    pub cdp_port: u16,
    pub gateway_running: bool,
    pub summary: String,
}

/// 单条活动/请求/启动日志。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LogEntry {
    pub ts: String,
    pub level: String,
    pub source: String,
    pub message: String,
    pub detail: Option<Value>,
}

/// 日志查询返回结构。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LogsResponse {
    pub activity: Vec<LogEntry>,
    pub requests: Vec<LogEntry>,
    pub boot: Vec<String>,
}

/// `doubao_accounts.json` 单条持久化账号记录（与 Node `doubao_account_pool.mjs` 共享同一文件）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoAccountRecord {
    pub id: String,
    pub label: String,
    pub cdp_port: u16,
    pub session_id: String,
    pub profile_dir_name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub auto_paused: bool,
    #[serde(default)]
    pub auto_pause_reason: String,
    #[serde(default = "default_healthy")]
    pub status: String,
    #[serde(default)]
    pub cooldown_until: i64,
    #[serde(default)]
    pub daily_quota_limit: Option<u64>,
    #[serde(default)]
    pub daily_used_today: u64,
    #[serde(default)]
    pub daily_used_date: String,
    #[serde(default)]
    pub last_quota_checked_at: String,
    #[serde(default)]
    pub success_count: u64,
    #[serde(default)]
    pub fail_count: u64,
    #[serde(default)]
    pub consecutive_fails: u64,
    #[serde(default)]
    pub last_used_at: String,
    #[serde(default)]
    pub last_error: String,
    #[serde(default)]
    pub last_error_code: String,
    #[serde(default)]
    pub account_hint: String,
    #[serde(default)]
    pub created_at: String,
}

fn default_true() -> bool {
    true
}

fn default_healthy() -> String {
    "healthy".to_string()
}

fn default_pool_version() -> u32 {
    1
}

fn default_account_strategy() -> String {
    "round-robin".to_string()
}

fn default_refresh_interval_sec() -> u64 {
    600
}

/// `doubao_accounts.json` 持久化根结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoAccountPoolFile {
    #[serde(default = "default_pool_version")]
    pub version: u32,
    #[serde(default = "default_account_strategy")]
    pub strategy: String,
    #[serde(default)]
    pub rr_cursor: usize,
    #[serde(default)]
    pub last_rr_account_id: String,
    #[serde(default)]
    pub last_account_id: String,
    #[serde(default = "default_refresh_interval_sec")]
    pub auto_refresh_interval_sec: u64,
    #[serde(default)]
    pub last_quota_refresh_at: String,
    #[serde(default)]
    pub accounts: Vec<DoubaoAccountRecord>,
}

/// 豆包单账号每日参考生图额度快照。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoDailyQuota {
    pub limit: Option<u64>,
    pub used_today: u64,
    pub remaining: Option<u64>,
    pub date: String,
}

/// 暴露给前端的单条豆包账号实时状态快照。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoAccountEntry {
    pub id: String,
    pub label: String,
    pub cdp_port: u16,
    pub cdp_url: String,
    pub session_id: String,
    pub profile_dir: String,
    pub is_default: bool,
    pub enabled: bool,
    pub auto_paused: bool,
    pub auto_pause_reason: String,
    /// `healthy` | `rate_limited` | `exhausted` | `needs_verify` | `login_required` | `offline` | `error` | `disabled`
    pub status: String,
    pub healthy_now: bool,
    pub cooldown_remaining_sec: u64,
    pub daily_quota: DoubaoDailyQuota,
    pub last_quota_checked_at: String,
    pub running: bool,
    pub cdp_alive: bool,
    pub logged_in: Option<bool>,
    /// 只在网页已成功读取时确认验证状态。
    pub has_verification: Option<bool>,
    /// `stopped` | `headless` | `visible` | `logging_in`
    pub mode: String,
    pub href: String,
    pub pending: u64,
    pub worker_process_count: usize,
    pub visible_window_count: usize,
    pub session_count: usize,
    pub success_count: u64,
    pub fail_count: u64,
    pub consecutive_fails: u64,
    pub last_used_at: String,
    pub last_error: String,
    pub last_error_code: String,
    pub account_hint: String,
    pub created_at: String,
}

/// 豆包多账号工位池统计摘要。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoAccountPoolSummary {
    pub total: usize,
    pub enabled: usize,
    pub manual_disabled: usize,
    pub auto_paused: usize,
    pub online: usize,
    pub logged_in: usize,
    pub healthy: usize,
    pub cooling_down: usize,
    pub exhausted: usize,
    pub needs_verify: usize,
    pub login_required: usize,
    pub total_pending: u64,
}

/// 豆包多账号工位池公开状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoAccountPoolState {
    pub strategy: String,
    pub last_account_id: String,
    pub auto_refresh_interval_sec: u64,
    pub last_quota_refresh_at: String,
    pub summary: DoubaoAccountPoolSummary,
    pub accounts: Vec<DoubaoAccountEntry>,
}

/// 完整豆包媒体网关前端快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoMediaState {
    pub config: DoubaoMediaConfig,
    pub voice_credentials: VoiceCredentialsSummary,
    pub env: RuntimeEnvInfo,
    pub worker: WorkerStatus,
    pub account_pool: DoubaoAccountPoolState,
    pub gateway: GatewayStatus,
    pub ark_pool: ArkPoolState,
    pub autostart_enabled: bool,
    pub autostart_plist_path: String,
    pub mcp_clients: Vec<McpClientStatus>,
    pub mcp_command: String,
    pub mcp_script_path: String,
    pub cli_script_path: String,
    pub last_error: Option<String>,
    pub updated_at: String,
}

/// 更新基础与环境配置请求。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateConfigInput {
    pub gateway_port: Option<u16>,
    pub cdp_port: Option<u16>,
    pub stop_on_exit: Option<bool>,
    pub browser_bin: Option<String>,
    pub node_bin: Option<String>,
    pub python_bin: Option<String>,
    pub ffmpeg_bin: Option<String>,
    pub default_project_root: Option<String>,
    pub ark_base_url: Option<String>,
    pub ark_audio_model: Option<String>,
    pub ark_image_model: Option<String>,
    pub ark_image_enabled: Option<bool>,
    pub alert_sound_enabled: Option<bool>,
}

/// 更新语音控制台凭据请求（`None` 保持原值，空字符串清除）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateCredentialsInput {
    pub voice_api_key: Option<String>,
    pub openspeech_app_id: Option<String>,
    pub openspeech_access_key: Option<String>,
    pub ark_base_url: Option<String>,
    pub ark_audio_model: Option<String>,
    pub ark_image_model: Option<String>,
    pub ark_image_enabled: Option<bool>,
}

/// 批量添加 Ark Key 条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AddArkKeyItem {
    pub label: String,
    pub api_key: String,
}

/// 产物文件预览响应（Data URL）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreviewFileResponse {
    pub file: String,
    pub mime: String,
    pub bytes: u64,
    pub data_url: String,
}

/// 从旧目录导入结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LegacyImportResult {
    pub imported_keys: usize,
    pub skipped_keys: usize,
    pub imported_env_fields: Vec<String>,
    pub source_dir: String,
}
