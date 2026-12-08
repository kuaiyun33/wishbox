use super::*;

/// JSON 批量导入的去重统计，不向前端返回登录凭据。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AuthImportResult {
    pub(crate) added: usize,
    pub(crate) updated: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppStore {
    #[serde(default)]
    pub(crate) settings: AppSettings,
    #[serde(default)]
    pub(crate) profiles: Vec<AccountProfile>,
    #[serde(default)]
    pub(crate) events: Vec<AppEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppSettings {
    pub(crate) codex_home: Option<String>,
    pub(crate) current_profile_id: Option<String>,
    pub(crate) auto_switch_enabled: bool,
    #[serde(default)]
    pub(crate) probe_proxy: ProxySettings,
    #[serde(default)]
    pub(crate) auto_token_refresh_enabled: bool,
    #[serde(default = "default_auto_refresh_interval_secs")]
    pub(crate) auto_refresh_interval_secs: u64,
    #[serde(default)]
    pub(crate) background_token_refresh_enabled: bool,
    #[serde(default = "default_background_token_refresh_interval_secs")]
    pub(crate) background_token_refresh_interval_secs: u64,
    #[serde(default = "default_token_refresh_threshold_secs")]
    pub(crate) token_refresh_threshold_secs: u64,
    #[serde(default = "default_true")]
    pub(crate) auto_probe_enabled: bool,
    #[serde(default = "default_auto_probe_interval_secs")]
    pub(crate) auto_probe_interval_secs: u64,
    #[serde(default)]
    pub(crate) routing: RoutingSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            codex_home: default_codex_home().map(|p| p.to_string_lossy().to_string()),
            current_profile_id: None,
            auto_switch_enabled: true,
            probe_proxy: ProxySettings::default(),
            auto_token_refresh_enabled: false,
            auto_refresh_interval_secs: default_auto_refresh_interval_secs(),
            background_token_refresh_enabled: false,
            background_token_refresh_interval_secs: default_background_token_refresh_interval_secs(
            ),
            token_refresh_threshold_secs: default_token_refresh_threshold_secs(),
            auto_probe_enabled: true,
            auto_probe_interval_secs: default_auto_probe_interval_secs(),
            routing: RoutingSettings::default(),
        }
    }
}

impl PartialEq for AppSettings {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            codex_home,
            current_profile_id,
            auto_switch_enabled,
            probe_proxy,
            auto_token_refresh_enabled,
            auto_refresh_interval_secs,
            background_token_refresh_enabled,
            background_token_refresh_interval_secs,
            token_refresh_threshold_secs,
            auto_probe_enabled,
            auto_probe_interval_secs,
            routing,
        } = self;
        codex_home == &other.codex_home
            && current_profile_id == &other.current_profile_id
            && auto_switch_enabled == &other.auto_switch_enabled
            && probe_proxy.enabled == other.probe_proxy.enabled
            && probe_proxy.url == other.probe_proxy.url
            && auto_token_refresh_enabled == &other.auto_token_refresh_enabled
            && auto_refresh_interval_secs == &other.auto_refresh_interval_secs
            && background_token_refresh_enabled == &other.background_token_refresh_enabled
            && background_token_refresh_interval_secs
                == &other.background_token_refresh_interval_secs
            && token_refresh_threshold_secs == &other.token_refresh_threshold_secs
            && auto_probe_enabled == &other.auto_probe_enabled
            && auto_probe_interval_secs == &other.auto_probe_interval_secs
            && routing == &other.routing
    }
}

impl Eq for AppSettings {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RoutingSettings {
    #[serde(default = "default_routing_listen_host")]
    pub(crate) listen_host: String,
    #[serde(default = "default_routing_port")]
    pub(crate) port: u16,
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default)]
    pub(crate) risk_confirmed: bool,
    #[serde(default)]
    pub(crate) applied_to_codex: bool,
    #[serde(default)]
    pub(crate) mode: RoutingMode,
    #[serde(default)]
    pub(crate) fixed_profile_id: Option<String>,
    #[serde(default = "default_routing_sticky_ttl_secs")]
    pub(crate) sticky_ttl_secs: u64,
    #[serde(default = "default_routing_log_retention_days")]
    pub(crate) log_retention_days: u32,
    #[serde(default)]
    pub(crate) encrypted_access_key: Option<SecretEnvelope>,
}

impl Default for RoutingSettings {
    fn default() -> Self {
        Self {
            listen_host: default_routing_listen_host(),
            port: default_routing_port(),
            enabled: false,
            risk_confirmed: false,
            applied_to_codex: false,
            mode: RoutingMode::Auto,
            fixed_profile_id: None,
            sticky_ttl_secs: default_routing_sticky_ttl_secs(),
            log_retention_days: default_routing_log_retention_days(),
            encrypted_access_key: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RoutingMode {
    Auto,
    Fixed,
}

impl Default for RoutingMode {
    fn default() -> Self {
        Self::Auto
    }
}

pub(crate) fn default_routing_listen_host() -> String {
    "127.0.0.1".to_string()
}

pub(crate) fn default_routing_port() -> u16 {
    15_722
}

pub(crate) fn default_routing_sticky_ttl_secs() -> u64 {
    3_600
}

pub(crate) fn default_routing_log_retention_days() -> u32 {
    7
}

pub(crate) fn default_auto_refresh_interval_secs() -> u64 {
    600
}

pub(crate) fn default_background_token_refresh_interval_secs() -> u64 {
    3_600
}

pub(crate) fn default_token_refresh_threshold_secs() -> u64 {
    0
}

pub(crate) fn default_auto_probe_interval_secs() -> u64 {
    300
}

pub(crate) fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountProfile {
    pub(crate) id: String,
    pub(crate) alias: String,
    #[serde(default)]
    pub(crate) note: String,
    pub(crate) enabled: bool,
    pub(crate) priority: i32,
    pub(crate) cooldown_until: Option<String>,
    pub(crate) quota_rule: QuotaRule,
    pub(crate) summary: AuthSummary,
    pub(crate) encrypted_auth_json: SecretEnvelope,
    #[serde(default)]
    pub(crate) api_config: Option<ApiProviderConfig>,
    pub(crate) usage: UsageStats,
    #[serde(default)]
    pub(crate) route_health: RouteHealth,
    #[serde(default)]
    pub(crate) source_device_name: Option<String>,
    #[serde(default)]
    pub(crate) source_device_ip: Option<String>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiProviderConfig {
    pub(crate) provider_id: String,
    pub(crate) base_url: String,
    pub(crate) model: String,
    #[serde(default = "routing_protocol::default_wire_api")]
    pub(crate) wire_api: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuotaRule {
    pub(crate) hourly_limit: Option<u32>,
    pub(crate) daily_limit: Option<u32>,
    pub(crate) cooldown_minutes: u32,
}

impl Default for QuotaRule {
    fn default() -> Self {
        Self {
            hourly_limit: None,
            daily_limit: None,
            cooldown_minutes: 180,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageStats {
    pub(crate) hourly_used: u32,
    pub(crate) daily_used: u32,
    #[serde(default)]
    pub(crate) detected_limits: Vec<DetectedLimit>,
    pub(crate) detected_summary: Option<String>,
    pub(crate) last_probe_at: Option<String>,
    pub(crate) last_probe_status: Option<String>,
    pub(crate) last_error: Option<String>,
    pub(crate) last_used_at: Option<String>,
    pub(crate) estimated_reset_at: Option<String>,
    #[serde(default)]
    pub(crate) last_token_refresh_at: Option<String>,
    #[serde(default)]
    pub(crate) last_token_refresh_status: Option<String>,
    #[serde(default)]
    pub(crate) last_token_refresh_error: Option<String>,
    #[serde(default)]
    pub(crate) available_reset_count: Option<i64>,
    #[serde(default)]
    pub(crate) available_reset_expires_at: Option<String>,
    /// 最近一次有效探测返回的 Codex 主额度窗口最低剩余比例
    #[serde(default)]
    pub(crate) reset_lowest_remaining_percent: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetectedLimit {
    pub(crate) window: String,
    pub(crate) used: Option<u32>,
    pub(crate) limit: Option<u32>,
    pub(crate) remaining: Option<u32>,
    pub(crate) used_percent: Option<u32>,
    pub(crate) remaining_percent: Option<u32>,
    pub(crate) reset_at: Option<String>,
    pub(crate) label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AuthSummary {
    pub(crate) email: Option<String>,
    pub(crate) plan: Option<String>,
    pub(crate) subscription_active_start: Option<String>,
    pub(crate) subscription_active_until: Option<String>,
    pub(crate) subscription_last_checked: Option<String>,
    pub(crate) account_id: Option<String>,
    pub(crate) user_id: Option<String>,
    pub(crate) organization_id: Option<String>,
    pub(crate) access_token_exp: Option<i64>,
    pub(crate) id_token_exp: Option<i64>,
    pub(crate) auth_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SecretEnvelope {
    pub(crate) v: u32,
    pub(crate) alg: String,
    pub(crate) nonce: String,
    pub(crate) ciphertext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppEvent {
    pub(crate) ts: String,
    pub(crate) level: String,
    pub(crate) message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexHomeScan {
    pub(crate) codex_home: String,
    pub(crate) exists: bool,
    pub(crate) has_auth: bool,
    pub(crate) current_auth: Option<AuthSummary>,
    pub(crate) migratable: Vec<String>,
    pub(crate) excluded: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoreView {
    pub(crate) settings: AppSettings,
    pub(crate) profiles: Vec<AccountProfileView>,
    pub(crate) events: Vec<AppEvent>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountProfileView {
    pub(crate) id: String,
    pub(crate) alias: String,
    pub(crate) note: String,
    pub(crate) enabled: bool,
    pub(crate) priority: i32,
    pub(crate) cooldown_until: Option<String>,
    pub(crate) quota_rule: QuotaRule,
    pub(crate) summary: AuthSummary,
    pub(crate) api_config: Option<ApiProviderConfig>,
    pub(crate) usage: UsageStats,
    pub(crate) usage_reset_safety: UsageResetSafety,
    pub(crate) route_health: RouteHealth,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

/// 重置券的安全门槛与当前阻止原因
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageResetSafety {
    pub(crate) threshold_percent: u32,
    pub(crate) lowest_remaining_percent: Option<u32>,
    pub(crate) blocked_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RouteHealth {
    #[serde(default)]
    pub(crate) consecutive_failures: u32,
    #[serde(default)]
    pub(crate) active_connections: u32,
    #[serde(default)]
    pub(crate) last_route_at: Option<String>,
    #[serde(default)]
    pub(crate) last_status: Option<String>,
    #[serde(default)]
    pub(crate) last_error: Option<String>,
    #[serde(default)]
    pub(crate) cooldown_reason: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SwitchResult {
    pub(crate) profile_id: String,
    pub(crate) backup_path: Option<String>,
    pub(crate) codex_running: bool,
    pub(crate) message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageProbeResult {
    pub(crate) profile_id: String,
    pub(crate) status: String,
    pub(crate) http_status: Option<u16>,
    pub(crate) raw_json: Option<Value>,
    pub(crate) message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageResetResult {
    pub(crate) profile_id: String,
    pub(crate) outcome: String,
    pub(crate) available_reset_count: Option<i64>,
    pub(crate) message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TokenRefreshBatchResult {
    pub(crate) refreshed: u32,
    pub(crate) skipped: u32,
    pub(crate) failed: u32,
    pub(crate) message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexConfigFiles {
    pub(crate) codex_home: String,
    pub(crate) auth_json: ConfigFileView,
    pub(crate) config_toml: ConfigFileView,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigFileView {
    pub(crate) path: String,
    pub(crate) exists: bool,
    pub(crate) content: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExportEnvelope {
    pub(crate) format: String,
    pub(crate) version: u32,
    pub(crate) kdf: String,
    pub(crate) salt: String,
    pub(crate) nonce: String,
    pub(crate) ciphertext: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BundlePayload {
    pub(crate) manifest: BundleManifest,
    pub(crate) settings: AppSettings,
    pub(crate) profiles: Vec<ExportProfile>,
    pub(crate) files: Vec<BundleFile>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BundleManifest {
    pub(crate) format: String,
    pub(crate) version: u32,
    pub(crate) exported_at: String,
    pub(crate) platform: String,
    pub(crate) profile_count: usize,
    pub(crate) include_conversations: bool,
    pub(crate) files: Vec<BundleFileMeta>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BundleFileMeta {
    pub(crate) path: String,
    pub(crate) sha256: String,
    pub(crate) bytes: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BundleFile {
    pub(crate) path: String,
    pub(crate) sha256: String,
    pub(crate) bytes_base64: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExportProfile {
    pub(crate) id: String,
    pub(crate) alias: String,
    #[serde(default)]
    pub(crate) note: String,
    pub(crate) enabled: bool,
    pub(crate) priority: i32,
    pub(crate) cooldown_until: Option<String>,
    pub(crate) quota_rule: QuotaRule,
    pub(crate) summary: AuthSummary,
    pub(crate) auth_json: String,
    #[serde(default)]
    pub(crate) api_config: Option<ApiProviderConfig>,
    pub(crate) usage: UsageStats,
    #[serde(default)]
    pub(crate) source_device_name: Option<String>,
    #[serde(default)]
    pub(crate) source_device_ip: Option<String>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportResult {
    pub(crate) imported_profiles: usize,
    pub(crate) restored_files: usize,
    pub(crate) skipped_conversation_files: usize,
    pub(crate) skipped_expired_profiles: usize,
    pub(crate) message: String,
}
