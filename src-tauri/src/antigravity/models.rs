//! Antigravity 账号管理与配额数据结构。
//!
//! 对外 IPC 返回结构统一使用 `camelCase`，与 `src/types/antigravity.ts` 逐字段对应；
//! 内部持久化与 Cockpit Tools 导入结构支持 `snake_case` / `camelCase` 双兼容反序列化。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

/// Antigravity OAuth 凭据（仅保存在后端私有存储，不直接下发前端）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntigravityTokenData {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub expiry_timestamp: i64,
    #[serde(default = "default_token_type")]
    pub token_type: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_gcp_tos: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

fn default_token_type() -> String {
    "Bearer".to_string()
}

impl AntigravityTokenData {
    pub fn new(
        access_token: String,
        refresh_token: String,
        expires_in: i64,
        email: Option<String>,
        project_id: Option<String>,
        session_id: Option<String>,
    ) -> Self {
        let expiry_timestamp = chrono::Utc::now().timestamp() + expires_in;
        Self {
            access_token,
            refresh_token,
            expires_in,
            expiry_timestamp,
            token_type: "Bearer".to_string(),
            email,
            project_id,
            is_gcp_tos: None,
            oauth_client_key: None,
            id_token: None,
            session_id,
        }
    }

    pub fn with_oauth_metadata(
        mut self,
        oauth_client_key: Option<String>,
        id_token: Option<String>,
    ) -> Self {
        self.oauth_client_key = oauth_client_key;
        self.id_token = id_token;
        self
    }
}

/// 单个模型或配额池的剩余额度
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityModelQuota {
    pub name: String,
    #[serde(default, alias = "display_name")]
    pub display_name: Option<String>,
    pub percentage: i32,
    #[serde(default, alias = "reset_time")]
    pub reset_time: String,
    #[serde(
        default,
        alias = "summary_exhausted",
        skip_serializing_if = "Option::is_none"
    )]
    pub summary_exhausted: Option<bool>,
}

/// AI 积分信息（来自 loadCodeAssist paidTier.availableCredits）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityCreditInfo {
    #[serde(alias = "credit_type")]
    pub credit_type: String,
    #[serde(default, alias = "credit_amount")]
    pub credit_amount: Option<String>,
    #[serde(default, alias = "minimum_credit_amount_for_usage")]
    pub minimum_credit_amount_for_usage: Option<String>,
}

/// 配额摘要窗口
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityQuotaSummaryWindow {
    pub id: String,
    pub period: String,
    pub percentage: i32,
}

impl AntigravityQuotaSummaryWindow {
    fn group_key(&self) -> &str {
        let key = self
            .id
            .strip_suffix(self.period.as_str())
            .map(|id| id.trim_end_matches([':', '-']))
            .filter(|id| !id.is_empty())
            .unwrap_or(&self.id);
        match key {
            "3p" => "claude",
            "gemini-carbon-wtu" | "gemini-carbon" => "carbon",
            _ => key,
        }
    }

    fn is_retired_argon(id: &str) -> bool {
        let id = id.trim().to_ascii_lowercase();
        matches!(id.as_str(), "argon:weekly" | "argon:5h")
            || (id.starts_with("gemini-argon-") && (id.ends_with("-weekly") || id.ends_with("-5h")))
    }
}

/// 配额摘要分组（解析自 retrieveUserQuotaSummary）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityQuotaSummaryGroup {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    pub windows: Vec<AntigravityQuotaSummaryWindow>,
}

impl AntigravityQuotaSummaryGroup {
    pub fn parse(summary: &Value) -> Option<Vec<Self>> {
        let mut groups = Vec::new();
        for group in summary.get("groups")?.as_array()? {
            let mut windows = Vec::new();
            for bucket in group.get("buckets")?.as_array()? {
                let id = bucket.get("bucketId")?.as_str()?.trim();
                if id.is_empty() {
                    return None;
                }
                if AntigravityQuotaSummaryWindow::is_retired_argon(id) {
                    continue;
                }
                windows.push(AntigravityQuotaSummaryWindow {
                    id: id.to_owned(),
                    period: bucket
                        .get("window")
                        .and_then(Value::as_str)
                        .or_else(|| id.ends_with("weekly").then_some("weekly"))
                        .or_else(|| id.ends_with("5h").then_some("5h"))
                        .unwrap_or_default()
                        .to_owned(),
                    percentage: (bucket.get("remainingFraction")?.as_f64()? * 100.0) as i32,
                });
            }
            let Some(id) = windows
                .iter()
                .map(AntigravityQuotaSummaryWindow::group_key)
                .min()
            else {
                continue;
            };
            groups.push(Self {
                id: id.to_owned(),
                name: group
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_owned(),
                models: group
                    .get("description")
                    .and_then(Value::as_str)
                    .and_then(|description| {
                        description.trim().strip_prefix("Models within this group:")
                    })
                    .map(|models| {
                        models
                            .split(',')
                            .map(str::trim)
                            .filter(|model| !model.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
                windows,
            });
        }
        Some(groups)
    }
}

/// 账号配额快照
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityQuotaData {
    #[serde(default)]
    pub models: Vec<AntigravityModelQuota>,
    #[serde(default, alias = "last_updated")]
    pub last_updated: i64,
    #[serde(default, alias = "quota_summary_stale")]
    pub quota_summary_stale: bool,
    #[serde(
        default,
        alias = "quota_summary_updated_at",
        skip_serializing_if = "Option::is_none"
    )]
    pub quota_summary_updated_at: Option<i64>,
    #[serde(
        default,
        alias = "quota_summary_groups",
        skip_serializing_if = "Option::is_none"
    )]
    pub quota_summary_groups: Option<Vec<AntigravityQuotaSummaryGroup>>,
    #[serde(default, alias = "is_forbidden")]
    pub is_forbidden: bool,
    #[serde(default, alias = "subscription_tier")]
    pub subscription_tier: Option<String>,
    #[serde(default)]
    pub credits: Vec<AntigravityCreditInfo>,
    #[serde(default, alias = "tier_id")]
    pub tier_id: Option<String>,
    #[serde(default, alias = "is_gcp_tos")]
    pub is_gcp_tos: Option<bool>,
    #[serde(default, alias = "project_id")]
    pub project_id: Option<String>,
}

impl AntigravityQuotaData {
    pub fn new() -> Self {
        Self {
            models: Vec::new(),
            last_updated: chrono::Utc::now().timestamp(),
            quota_summary_stale: false,
            quota_summary_updated_at: None,
            quota_summary_groups: None,
            is_forbidden: false,
            subscription_tier: None,
            credits: Vec::new(),
            tier_id: None,
            is_gcp_tos: None,
            project_id: None,
        }
    }

    pub fn add_model(
        &mut self,
        name: String,
        display_name: Option<String>,
        percentage: i32,
        reset_time: String,
    ) {
        self.models.push(AntigravityModelQuota {
            name,
            display_name,
            percentage,
            reset_time,
            summary_exhausted: None,
        });
    }
}

impl Default for AntigravityQuotaData {
    fn default() -> Self {
        Self::new()
    }
}

/// 配额查询错误信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityQuotaErrorInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<u16>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(
        default,
        alias = "validation_url",
        skip_serializing_if = "Option::is_none"
    )]
    pub validation_url: Option<String>,
    pub timestamp: i64,
}

/// 持久化在本地的完整账号记录（包含敏感凭据，不直接发给前端）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntigravityAccount {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
    pub token: AntigravityTokenData,
    #[serde(default)]
    pub quota: Option<AntigravityQuotaData>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub disabled_reason: Option<String>,
    #[serde(default)]
    pub disabled_at: Option<i64>,
    #[serde(default)]
    pub protected_models: HashSet<String>,
    #[serde(default)]
    pub quota_error: Option<AntigravityQuotaErrorInfo>,
    #[serde(default)]
    pub usage_updated_at: Option<i64>,
    pub created_at: i64,
    pub last_used: i64,
    #[serde(default)]
    pub last_switched_at: Option<i64>,
}

impl AntigravityAccount {
    pub fn new(id: String, email: String, token: AntigravityTokenData) -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            id,
            email,
            name: None,
            tags: Vec::new(),
            notes: None,
            token,
            quota: None,
            disabled: false,
            disabled_reason: None,
            disabled_at: None,
            protected_models: HashSet::new(),
            quota_error: None,
            usage_updated_at: None,
            created_at: now,
            last_used: now,
            last_switched_at: None,
        }
    }

    pub fn update_quota(&mut self, mut quota: AntigravityQuotaData) {
        let is_known_tier = |tier: &String| {
            let trimmed = tier.trim();
            !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown")
        };
        quota.subscription_tier = quota.subscription_tier.filter(is_known_tier).or_else(|| {
            self.quota
                .as_ref()?
                .subscription_tier
                .clone()
                .filter(is_known_tier)
        });
        if quota.project_id.is_none() {
            quota.project_id = self.token.project_id.clone();
        }
        if quota.is_gcp_tos.is_none() {
            quota.is_gcp_tos = self.token.is_gcp_tos;
        }
        self.quota = Some(quota);
    }

    pub fn to_view(&self) -> AntigravityAccountView {
        AntigravityAccountView {
            id: self.id.clone(),
            email: self.email.clone(),
            name: self.name.clone(),
            tags: self.tags.clone(),
            notes: self.notes.clone(),
            has_refresh_token: !self.token.refresh_token.trim().is_empty(),
            token_expiry_timestamp: self.token.expiry_timestamp,
            project_id: self
                .quota
                .as_ref()
                .and_then(|q| q.project_id.clone())
                .or_else(|| self.token.project_id.clone()),
            is_gcp_tos: self
                .quota
                .as_ref()
                .and_then(|q| q.is_gcp_tos)
                .or(self.token.is_gcp_tos),
            quota: self.quota.clone(),
            quota_error: self.quota_error.clone(),
            disabled: self.disabled,
            disabled_reason: self.disabled_reason.clone(),
            disabled_at: self.disabled_at,
            usage_updated_at: self.usage_updated_at,
            created_at: self.created_at,
            last_used: self.last_used,
            last_switched_at: self.last_switched_at,
        }
    }
}

/// 返回前端的安全视图（不包含明文 accessToken / refreshToken / idToken）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityAccountView {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub tags: Vec<String>,
    pub notes: Option<String>,
    pub has_refresh_token: bool,
    pub token_expiry_timestamp: i64,
    pub project_id: Option<String>,
    pub is_gcp_tos: Option<bool>,
    pub quota: Option<AntigravityQuotaData>,
    pub quota_error: Option<AntigravityQuotaErrorInfo>,
    pub disabled: bool,
    pub disabled_reason: Option<String>,
    pub disabled_at: Option<i64>,
    pub usage_updated_at: Option<i64>,
    pub created_at: i64,
    pub last_used: i64,
    pub last_switched_at: Option<i64>,
}

/// 本机可导入来源探测结果
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityImportSources {
    pub cockpit_tools_available: bool,
    pub cockpit_tools_account_count: usize,
    pub local_desktop_available: bool,
    pub local_ide_available: bool,
    pub app_installed: bool,
    pub ide_installed: bool,
}

/// Antigravity 账号管理持久化设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravitySettings {
    /// 是否启用后台定时自动刷新配额（默认开启）
    #[serde(default = "default_true")]
    pub auto_refresh_enabled: bool,
    /// 自动刷新间隔（分钟，默认 15 分钟，范围 1..=1440）
    #[serde(default = "default_auto_refresh_interval_mins")]
    pub auto_refresh_interval_mins: u64,
    /// 后台自动刷新时是否一并增量同步本地会话 Token 用量
    #[serde(default)]
    pub auto_sync_usage: bool,
    /// 点击一键切号时默认重启 Antigravity 客户端
    #[serde(default = "default_true")]
    pub restart_app_on_switch: bool,
    /// 切号前是否弹窗二次确认
    #[serde(default = "default_true")]
    pub confirm_before_switch: bool,
    /// 低配额预警阈值（百分比，默认 20%）
    #[serde(default = "default_low_quota_threshold")]
    pub low_quota_threshold: u8,
}

fn default_true() -> bool {
    true
}

fn default_auto_refresh_interval_mins() -> u64 {
    15
}

fn default_low_quota_threshold() -> u8 {
    20
}

impl Default for AntigravitySettings {
    fn default() -> Self {
        Self {
            auto_refresh_enabled: true,
            auto_refresh_interval_mins: 15,
            auto_sync_usage: false,
            restart_app_on_switch: true,
            confirm_before_switch: true,
            low_quota_threshold: 20,
        }
    }
}

impl AntigravitySettings {
    pub fn normalized(mut self) -> Self {
        self.auto_refresh_interval_mins = self.auto_refresh_interval_mins.clamp(1, 1440);
        self.low_quota_threshold = self.low_quota_threshold.clamp(5, 80);
        self
    }
}

/// 操作记录条目
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityActivityEvent {
    pub id: String,
    pub timestamp: i64,
    pub action: String,
    pub summary: String,
    /// `"info"` | `"success"` | `"warning"` | `"error"`
    pub level: String,
}

/// 账号总览页面完整快照
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityAccountsSnapshot {
    pub accounts: Vec<AntigravityAccountView>,
    pub current_account_id: Option<String>,
    pub import_sources: AntigravityImportSources,
    pub settings: AntigravitySettings,
    pub events: Vec<AntigravityActivityEvent>,
    pub last_auto_refresh_at: Option<i64>,
    pub next_auto_refresh_at: Option<i64>,
    pub data_dir: String,
}

/// Google OAuth 授权会话状态
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityOAuthSession {
    pub login_id: String,
    pub auth_url: String,
    pub redirect_uri: String,
    pub expires_at: String,
    pub callback_received: bool,
}

/// 批量刷新配额统计
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityRefreshStats {
    pub total: usize,
    pub success: usize,
    pub failed: usize,
    pub details: Vec<String>,
}

/// 账号切换结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravitySwitchResult {
    pub account: AntigravityAccountView,
    pub restarted: bool,
    pub warning: Option<String>,
}

/// 批量导入结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityImportResult {
    pub imported: Vec<AntigravityAccountView>,
    pub failed: Vec<String>,
}
