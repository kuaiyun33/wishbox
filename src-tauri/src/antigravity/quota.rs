//! Antigravity Cloud Code 配额查询引擎。
//!
//! 对齐 Cockpit Tools 1.5.x 与官方 Antigravity 客户端协议：
//! 1. `v1internal:loadCodeAssist`（识别订阅等级 `FREE`/`PRO`/`ULTRA`、GCP projectId、AI Credits）
//! 2. 必要时轮询 `v1internal:onboardUser`
//! 3. `v1internal:fetchAvailableModels`（获取各模型配额百分比与重置时间）
//! 4. `v1internal:retrieveUserQuotaSummary`（获取 5h 与 weekly 聚合池：`gemini:5h`/`gemini:weekly`/`claude:5h`/`claude:weekly`/`carbon:weekly`）

use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::models::{
    AntigravityAccount, AntigravityCreditInfo, AntigravityQuotaData, AntigravityQuotaErrorInfo,
    AntigravityQuotaSummaryGroup, AntigravityRefreshStats, AntigravityTokenData,
};
use super::oauth;

const CLOUD_CODE_DAILY_BASE_URL: &str = "https://daily-cloudcode-pa.googleapis.com";
const CLOUD_CODE_PROD_BASE_URL: &str = "https://cloudcode-pa.googleapis.com";
const LOAD_CODE_ASSIST_PATH: &str = "v1internal:loadCodeAssist";
const ONBOARD_USER_PATH: &str = "v1internal:onboardUser";
const FETCH_AVAILABLE_MODELS_PATH: &str = "v1internal:fetchAvailableModels";
const RETRIEVE_QUOTA_SUMMARY_PATH: &str = "v1internal:retrieveUserQuotaSummary";

const MIN_IDE_VERSION: &str = "2.25.0";
const DEFAULT_CLOUD_CODE_CL: &str = "1003475615";
const DEFAULT_GOOGLE_CLIENT_VERSION: &str = "10.3.0";
const DEFAULT_NODE_VERSION: &str = "22.21.1";
const QUOTA_CACHE_TTL: Duration = Duration::from_secs(60);

struct CachedQuotaEntry {
    fetched_at: Instant,
    quota: AntigravityQuotaData,
}

static QUOTA_CACHE: OnceLock<Mutex<HashMap<String, CachedQuotaEntry>>> = OnceLock::new();

fn quota_cache() -> &'static Mutex<HashMap<String, CachedQuotaEntry>> {
    QUOTA_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn parse_semver(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

fn detect_installed_antigravity_version() -> String {
    #[cfg(target_os = "macos")]
    {
        for bundle in [
            PathBuf::from("/Applications/Antigravity.app"),
            PathBuf::from("/Applications/Antigravity IDE.app"),
        ] {
            let plist_path = bundle.join("Contents/Info.plist");
            if let Ok(val) = plist::Value::from_file(&plist_path) {
                if let Some(ver) = val
                    .as_dictionary()
                    .and_then(|d| d.get("CFBundleShortVersionString"))
                    .and_then(|v| v.as_string())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let (Some(det), Some(min_req)) =
                        (parse_semver(ver), parse_semver(MIN_IDE_VERSION))
                    {
                        if det >= min_req {
                            return ver.to_string();
                        }
                    }
                }
            }
        }
    }
    MIN_IDE_VERSION.to_string()
}

fn ua_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "windows",
        "linux" => "linux",
        _ => "darwin",
    }
}

fn ua_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => "arm64",
    }
}

fn platform_name() -> &'static str {
    match (ua_os(), ua_arch()) {
        ("darwin", "amd64") => "DARWIN_AMD64",
        ("darwin", "arm64") => "DARWIN_ARM64",
        ("linux", "amd64") => "LINUX_AMD64",
        ("linux", "arm64") => "LINUX_ARM64",
        ("windows", "amd64") => "WINDOWS_AMD64",
        _ => "PLATFORM_UNSPECIFIED",
    }
}

fn build_load_code_assist_ua(ide_version: &str) -> String {
    format!(
        "antigravity/{ide_version} {}/{} google-api-nodejs-client/{DEFAULT_GOOGLE_CLIENT_VERSION}",
        ua_os(),
        ua_arch()
    )
}

fn build_cloud_code_ua(ide_version: &str) -> String {
    format!(
        "antigravity/{ide_version} (aidev_client; os_type={}; arch={}; cl={DEFAULT_CLOUD_CODE_CL})",
        ua_os(),
        ua_arch()
    )
}

fn build_cloud_code_metadata(ide_version: &str, duet_project: Option<&str>) -> Value {
    let mut meta = serde_json::Map::new();
    meta.insert("ideName".into(), Value::String("antigravity".into()));
    meta.insert("ideType".into(), Value::String("ANTIGRAVITY".into()));
    meta.insert("ideVersion".into(), Value::String(ide_version.to_string()));
    meta.insert(
        "pluginVersion".into(),
        Value::String(env!("CARGO_PKG_VERSION").to_string()),
    );
    meta.insert("platform".into(), Value::String(platform_name().into()));
    meta.insert("updateChannel".into(), Value::String("stable".into()));
    meta.insert("pluginType".into(), Value::String("GEMINI".into()));
    if let Some(project) = duet_project.map(str::trim).filter(|s| !s.is_empty()) {
        meta.insert("duetProject".into(), Value::String(project.to_string()));
    }
    Value::Object(meta)
}

fn valid_project_id(project_id: Option<&str>) -> Option<&str> {
    project_id
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "aicode-consumers")
}

fn resolve_base_url(token: &AntigravityTokenData) -> &'static str {
    if token.is_gcp_tos.unwrap_or(false) && valid_project_id(token.project_id.as_deref()).is_some()
    {
        CLOUD_CODE_PROD_BASE_URL
    } else {
        CLOUD_CODE_DAILY_BASE_URL
    }
}

#[derive(Debug, Deserialize)]
struct LoadProjectResponse {
    #[serde(rename = "cloudaicompanionProject")]
    project: Option<Value>,
    #[serde(rename = "currentTier")]
    current_tier: Option<Tier>,
    #[serde(rename = "paidTier")]
    paid_tier: Option<Tier>,
    #[serde(rename = "allowedTiers")]
    allowed_tiers: Option<Vec<AllowedTier>>,
}

#[derive(Debug, Deserialize)]
struct AllowedTier {
    id: Option<String>,
    #[serde(rename = "isDefault")]
    is_default: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct Tier {
    id: Option<String>,
    #[serde(rename = "availableCredits", default)]
    available_credits: Option<Vec<AvailableCreditRaw>>,
}

#[derive(Debug, Deserialize)]
struct AvailableCreditRaw {
    #[serde(rename = "creditType")]
    credit_type: Option<String>,
    #[serde(rename = "creditAmount")]
    credit_amount: Option<String>,
    #[serde(rename = "minimumCreditAmountForUsage")]
    minimum_credit_amount_for_usage: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OnboardUserResponse {
    name: Option<String>,
    done: Option<bool>,
    response: Option<OnboardResponseInner>,
}

#[derive(Debug, Deserialize)]
struct OnboardResponseInner {
    #[serde(rename = "cloudaicompanionProject")]
    project: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct QuotaModelsResponse {
    #[serde(default)]
    models: HashMap<String, RawModelInfo>,
}

#[derive(Debug, Deserialize)]
struct RawModelInfo {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "quotaInfo")]
    quota_info: Option<RawQuotaInfo>,
}

#[derive(Debug, Deserialize)]
struct RawQuotaInfo {
    #[serde(rename = "remainingFraction")]
    remaining_fraction: Option<f64>,
    #[serde(rename = "resetTime")]
    reset_time: Option<String>,
}

fn extract_project_id(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(text.to_string());
    }
    value
        .as_object()
        .and_then(|o| o.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_credits(tier: &Tier) -> Vec<AntigravityCreditInfo> {
    tier.available_credits
        .as_ref()
        .map(|list| {
            list.iter()
                .filter_map(|raw| {
                    let credit_type = raw.credit_type.as_ref()?.clone();
                    raw.credit_amount.as_ref()?;
                    Some(AntigravityCreditInfo {
                        credit_type,
                        credit_amount: raw.credit_amount.clone(),
                        minimum_credit_amount_for_usage: raw
                            .minimum_credit_amount_for_usage
                            .clone(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_google_api_error(status: u16, text: &str) -> AntigravityQuotaErrorInfo {
    let mut message = if text.trim().is_empty() {
        format!("API 返回状态码 {status}")
    } else {
        text.chars().take(400).collect()
    };
    let mut reason: Option<String> = None;
    let mut validation_url: Option<String> = None;

    if let Ok(val) = serde_json::from_str::<Value>(text) {
        if let Some(err_obj) = val.get("error") {
            if let Some(msg) = err_obj.get("message").and_then(Value::as_str) {
                message = msg.to_string();
            }
            if let Some(details) = err_obj.get("details").and_then(Value::as_array) {
                for detail in details {
                    if reason.is_none() {
                        reason = detail
                            .get("reason")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                    if validation_url.is_none() {
                        validation_url = detail
                            .get("metadata")
                            .and_then(|m| m.get("validation_url"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                }
            }
        }
    }

    if reason.is_none() {
        if message.contains("Verify your account") {
            reason = Some("VALIDATION_REQUIRED".to_string());
        } else if message.contains("Subscription required") {
            reason = Some("SUBSCRIPTION_REQUIRED".to_string());
        }
    }

    AntigravityQuotaErrorInfo {
        code: Some(status),
        message,
        reason,
        validation_url,
        timestamp: Utc::now().timestamp(),
    }
}

fn is_explicit_denial(err: &AntigravityQuotaErrorInfo) -> bool {
    matches!(
        err.reason.as_deref(),
        Some("VALIDATION_REQUIRED" | "SUBSCRIPTION_REQUIRED")
    ) || err
        .validation_url
        .as_deref()
        .is_some_and(|u| !u.trim().is_empty())
}

async fn try_onboard_user(
    client: &reqwest::Client,
    base_url: &str,
    access_token: &str,
    ide_version: &str,
    tier_id: &str,
    project_hint: Option<&str>,
) -> Option<String> {
    let mut payload = json!({
        "tierId": tier_id,
        "metadata": build_cloud_code_metadata(ide_version, project_hint)
    });
    if let Some(pid) = project_hint.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "cloudaicompanionProject".into(),
                Value::String(pid.to_string()),
            );
        }
    }
    let ua = build_load_code_assist_ua(ide_version);
    let resp = client
        .post(format!("{base_url}/{ONBOARD_USER_PATH}"))
        .bearer_auth(access_token)
        .header(reqwest::header::USER_AGENT, &ua)
        .json(&payload)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let mut data = resp.json::<OnboardUserResponse>().await.ok()?;
    for _ in 0..8 {
        if data.done.unwrap_or(false) {
            return data
                .response
                .and_then(|r| r.project)
                .and_then(|p| extract_project_id(&p));
        }
        let op_name = data.name.as_deref()?.trim();
        if op_name.is_empty() {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let poll = client
            .get(format!("{base_url}/v1internal/{op_name}"))
            .bearer_auth(access_token)
            .header(reqwest::header::USER_AGENT, &ua)
            .send()
            .await
            .ok()?;
        if !poll.status().is_success() {
            return None;
        }
        data = poll.json::<OnboardUserResponse>().await.ok()?;
    }
    None
}

async fn fetch_project_and_tier(
    client: &reqwest::Client,
    base_url: &str,
    access_token: &str,
    ide_version: &str,
    preferred_project_id: Option<&str>,
) -> (Option<String>, Option<String>, Vec<AntigravityCreditInfo>) {
    let mut payload = json!({
        "metadata": build_cloud_code_metadata(ide_version, preferred_project_id),
        "mode": "FULL_ELIGIBILITY_CHECK"
    });
    if let Some(pid) = preferred_project_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "cloudaicompanionProject".into(),
                Value::String(pid.to_string()),
            );
        }
    }

    let ua = build_load_code_assist_ua(ide_version);
    let resp = client
        .post(format!("{base_url}/{LOAD_CODE_ASSIST_PATH}"))
        .bearer_auth(access_token)
        .header(reqwest::header::USER_AGENT, &ua)
        .header(
            "x-goog-api-client",
            format!("gl-node/{DEFAULT_NODE_VERSION}"),
        )
        .json(&payload)
        .send()
        .await;

    let Ok(res) = resp else {
        return (None, None, Vec::new());
    };
    if !res.status().is_success() {
        return (None, None, Vec::new());
    }
    let Ok(data) = res.json::<LoadProjectResponse>().await else {
        return (None, None, Vec::new());
    };

    let paid_tier_id = data.paid_tier.as_ref().and_then(|t| t.id.clone());
    let current_tier_id = data.current_tier.as_ref().and_then(|t| t.id.clone());
    let subscription_tier = paid_tier_id.or(current_tier_id);
    let credits = data
        .paid_tier
        .as_ref()
        .map(extract_credits)
        .unwrap_or_default();

    if let Some(pid) = data.project.as_ref().and_then(extract_project_id) {
        return (Some(pid), subscription_tier, credits);
    }

    let onboard_tier = data
        .allowed_tiers
        .as_ref()
        .and_then(|tiers| {
            tiers
                .iter()
                .find(|t| t.is_default.unwrap_or(false))
                .and_then(|t| t.id.clone())
                .or_else(|| tiers.iter().find_map(|t| t.id.clone()))
        })
        .or_else(|| subscription_tier.clone());

    if let Some(tier_id) = onboard_tier {
        if let Some(pid) = try_onboard_user(
            client,
            base_url,
            access_token,
            ide_version,
            &tier_id,
            preferred_project_id,
        )
        .await
        {
            return (Some(pid), subscription_tier, credits);
        }
    }

    (None, subscription_tier, credits)
}

fn build_quota_data(
    models_resp: QuotaModelsResponse,
    subscription_tier: Option<String>,
    credits: Vec<AntigravityCreditInfo>,
    quota_summary: Option<Value>,
    project_id: Option<String>,
    is_gcp_tos: Option<bool>,
) -> AntigravityQuotaData {
    let mut quota = AntigravityQuotaData::new();
    quota.quota_summary_groups = quota_summary
        .as_ref()
        .and_then(AntigravityQuotaSummaryGroup::parse);
    if quota.quota_summary_groups.is_some() {
        quota.quota_summary_updated_at = Some(Utc::now().timestamp());
    }

    for (name, info) in models_resp.models {
        let display_name = info
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        if let Some(qi) = info.quota_info {
            let percentage = qi
                .remaining_fraction
                .map(|f| (f * 100.0).round() as i32)
                .unwrap_or(0);
            let reset_time = qi.reset_time.unwrap_or_default();
            let lower = name.to_ascii_lowercase();
            if lower.contains("gemini")
                || lower.contains("claude")
                || lower.contains("argon")
                || lower.contains("carbon")
                || lower.contains("gpt")
            {
                quota.add_model(name, display_name, percentage, reset_time);
            }
        }
    }
    // 消除 HashMap 遍历顺序随机导致的序列化抖动
    quota.models.sort_by(|a, b| a.name.cmp(&b.name));

    if let Some(summary) = quota_summary {
        if let Some(groups) = summary.get("groups").and_then(Value::as_array) {
            for group in groups {
                if let Some(buckets) = group.get("buckets").and_then(Value::as_array) {
                    for bucket in buckets {
                        let bucket_id = bucket
                            .get("bucketId")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let display_name = bucket
                            .get("displayName")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let remaining_fraction =
                            bucket.get("remainingFraction").and_then(Value::as_f64);
                        let reset_time = bucket
                            .get("resetTime")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        if let (Some(id), Some(frac)) = (bucket_id, remaining_fraction) {
                            let pct = (frac * 100.0).round() as i32;
                            let exhausted = (pct <= 0).then_some(true);
                            quota.models.push(super::models::AntigravityModelQuota {
                                name: id,
                                display_name,
                                percentage: pct,
                                reset_time,
                                summary_exhausted: exhausted,
                            });
                        }
                    }
                }
            }
        }
    }

    quota.subscription_tier = subscription_tier;
    quota.credits = credits;
    quota.project_id = project_id;
    quota.is_gcp_tos = is_gcp_tos;
    quota
}

pub struct QuotaFetchOutcome {
    pub quota: AntigravityQuotaData,
    pub error: Option<AntigravityQuotaErrorInfo>,
}

/// 查询单个账号的最新配额
pub async fn fetch_quota_for_account(
    account: &AntigravityAccount,
    skip_cache: bool,
) -> Result<
    (
        AntigravityQuotaData,
        Option<AntigravityQuotaErrorInfo>,
        Option<AntigravityTokenData>,
    ),
    String,
> {
    let (fresh_token, token_refreshed) = oauth::ensure_fresh_token(&account.token).await?;

    let cache_key = account.email.trim().to_lowercase();
    if !skip_cache {
        if let Ok(cache) = quota_cache().lock() {
            if let Some(hit) = cache.get(&cache_key) {
                if hit.fetched_at.elapsed() < QUOTA_CACHE_TTL {
                    return Ok((
                        hit.quota.clone(),
                        None,
                        token_refreshed.then_some(fresh_token),
                    ));
                }
            }
        }
    }

    let outcome = fetch_quota_network(&fresh_token).await?;
    if outcome.error.is_none() {
        if let Ok(mut cache) = quota_cache().lock() {
            cache.insert(
                cache_key,
                CachedQuotaEntry {
                    fetched_at: Instant::now(),
                    quota: outcome.quota.clone(),
                },
            );
        }
    }

    Ok((
        outcome.quota,
        outcome.error,
        token_refreshed.then_some(fresh_token),
    ))
}

async fn fetch_quota_network(token: &AntigravityTokenData) -> Result<QuotaFetchOutcome, String> {
    let client = oauth::create_http_client(20)?;
    let ide_version = detect_installed_antigravity_version();
    let base_url = resolve_base_url(token);
    let preferred_pid = valid_project_id(token.project_id.as_deref());

    let (resolved_pid, subscription_tier, credits) = fetch_project_and_tier(
        &client,
        base_url,
        &token.access_token,
        &ide_version,
        preferred_pid,
    )
    .await;

    let effective_pid = resolved_pid.or_else(|| preferred_pid.map(str::to_string));
    let payload = effective_pid
        .as_ref()
        .map(|id| json!({ "project": id }))
        .unwrap_or_else(|| json!({}));
    let cloud_ua = build_cloud_code_ua(&ide_version);

    let mut models_error: Option<AntigravityQuotaErrorInfo> = None;
    let mut models_resp = QuotaModelsResponse {
        models: HashMap::new(),
    };

    for attempt in 1..=2 {
        let resp = client
            .post(format!("{base_url}/{FETCH_AVAILABLE_MODELS_PATH}"))
            .bearer_auth(&token.access_token)
            .header(reqwest::header::USER_AGENT, &cloud_ua)
            .json(&payload)
            .send()
            .await;

        match resp {
            Ok(res) => {
                let status = res.status();
                let body = res.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::FORBIDDEN {
                    let err = parse_google_api_error(status.as_u16(), &body);
                    if is_explicit_denial(&err) {
                        let mut quota = AntigravityQuotaData::new();
                        quota.is_forbidden = true;
                        quota.subscription_tier = subscription_tier;
                        quota.credits = credits;
                        quota.project_id = effective_pid;
                        quota.is_gcp_tos = token.is_gcp_tos;
                        return Ok(QuotaFetchOutcome {
                            quota,
                            error: Some(err),
                        });
                    }
                    models_error = Some(err);
                    break;
                } else if status.is_success() {
                    models_resp = serde_json::from_str::<QuotaModelsResponse>(&body)
                        .map_err(|e| format!("解析模型配额响应失败: {e}"))?;
                    break;
                } else if attempt < 2 && (status.as_u16() >= 500 || status.as_u16() == 429) {
                    tokio::time::sleep(Duration::from_millis(800)).await;
                    continue;
                } else {
                    return Err(format!(
                        "查询配额失败 (HTTP {status}): {}",
                        body.chars().take(200).collect::<String>()
                    ));
                }
            }
            Err(e) => {
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(800)).await;
                } else {
                    return Err(format!("查询配额网络错误: {e}"));
                }
            }
        }
    }

    let mut summary_val: Option<Value> = None;
    let mut summary_error: Option<AntigravityQuotaErrorInfo> = None;
    if let Ok(res) = client
        .post(format!("{base_url}/{RETRIEVE_QUOTA_SUMMARY_PATH}"))
        .bearer_auth(&token.access_token)
        .header(reqwest::header::USER_AGENT, &cloud_ua)
        .json(&payload)
        .send()
        .await
    {
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        if status.is_success() {
            summary_val = serde_json::from_str::<Value>(&body).ok();
        } else {
            let parsed = parse_google_api_error(status.as_u16(), &body);
            if parsed.reason.as_deref() == Some("VALIDATION_REQUIRED")
                || parsed.validation_url.is_some()
                || parsed.message.contains("Verify your account")
            {
                summary_error = Some(parsed);
            }
        }
    }

    let mut quota = build_quota_data(
        models_resp,
        subscription_tier,
        credits,
        summary_val,
        effective_pid,
        token.is_gcp_tos,
    );
    if models_error.is_some() {
        quota.is_forbidden = summary_error.is_some();
    }

    Ok(QuotaFetchOutcome {
        error: summary_error.or_else(|| models_error.filter(|_| quota.models.is_empty())),
        quota,
    })
}

/// 后台自动批量刷新结果（在 `AntigravityRefreshStats` 基础上补充实质变更账号数）
pub struct BackgroundRefreshOutcome {
    pub stats: AntigravityRefreshStats,
    pub changed: usize,
}

async fn refresh_single_account_with_mode(
    account_id: &str,
    skip_cache: bool,
    force_persist: bool,
) -> Result<(AntigravityAccount, bool), String> {
    let account = super::store::get_account(account_id)?;
    match fetch_quota_for_account(&account, skip_cache).await {
        Ok((quota, quota_error, maybe_token)) => {
            let disabled_reason = quota_error.as_ref().and_then(|e| {
                if e.reason.as_deref() == Some("VALIDATION_REQUIRED") || e.validation_url.is_some()
                {
                    Some("verification_required".to_string())
                } else {
                    None
                }
            });
            super::store::apply_account_quota_refresh(
                account_id,
                maybe_token,
                Some(quota),
                quota_error,
                disabled_reason,
                force_persist,
            )
        }
        Err(err) => {
            let disabled_reason = if err.contains("invalid_grant") {
                Some(format!("invalid_grant: {err}"))
            } else {
                None
            };
            let qerr = AntigravityQuotaErrorInfo {
                code: None,
                message: err.clone(),
                reason: disabled_reason
                    .as_ref()
                    .map(|_| "INVALID_GRANT".to_string()),
                validation_url: None,
                timestamp: Utc::now().timestamp(),
            };
            let _ = super::store::apply_account_quota_refresh(
                account_id,
                None,
                None,
                Some(qerr),
                disabled_reason,
                force_persist,
            );
            Err(err)
        }
    }
}

/// 刷新单个账号并写回本地账号库（手动刷新，始终落盘更新 `last_updated`）
pub async fn refresh_single_account(
    account_id: &str,
    skip_cache: bool,
) -> Result<AntigravityAccount, String> {
    refresh_single_account_with_mode(account_id, skip_cache, true)
        .await
        .map(|(updated, _)| updated)
}

async fn refresh_all_accounts_with_mode(
    force_persist: bool,
) -> Result<BackgroundRefreshOutcome, String> {
    let (accounts, _) = super::store::list_accounts_and_current()?;
    let total = accounts.len();
    if total == 0 {
        return Ok(BackgroundRefreshOutcome {
            stats: AntigravityRefreshStats {
                total: 0,
                success: 0,
                failed: 0,
                details: Vec::new(),
            },
            changed: 0,
        });
    }

    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let mut handles = Vec::with_capacity(total);
    for acc in accounts {
        let sem = semaphore.clone();
        let id = acc.id.clone();
        let email = acc.email.clone();
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            match refresh_single_account_with_mode(&id, true, force_persist).await {
                Ok((_, changed)) => (true, changed, None),
                Err(err) => (false, false, Some(format!("{email}: {err}"))),
            }
        }));
    }

    let mut success = 0usize;
    let mut changed = 0usize;
    let mut failed = 0usize;
    let mut details = Vec::new();
    for handle in handles {
        match handle.await {
            Ok((true, is_changed, _)) => {
                success += 1;
                if is_changed {
                    changed += 1;
                }
            }
            Ok((false, _, Some(msg))) => {
                failed += 1;
                details.push(msg);
            }
            Ok((false, _, None)) => failed += 1,
            Err(err) => {
                failed += 1;
                details.push(format!("后台刷新任务异常: {err}"));
            }
        }
    }

    Ok(BackgroundRefreshOutcome {
        stats: AntigravityRefreshStats {
            total,
            success,
            failed,
            details,
        },
        changed,
    })
}

/// 并发批量刷新全部账号配额（最多 4 路并发；手动触发，始终更新时间戳并落盘）
pub async fn refresh_all_accounts() -> Result<AntigravityRefreshStats, String> {
    refresh_all_accounts_with_mode(true)
        .await
        .map(|outcome| outcome.stats)
}

/// 后台定时并发刷新全部账号配额（无实质变化时跳过 `accounts.json` / `.bak` 写盘）
pub async fn refresh_all_accounts_background() -> Result<BackgroundRefreshOutcome, String> {
    refresh_all_accounts_with_mode(false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_model(remaining_fraction: f64, reset_time: &str) -> RawModelInfo {
        RawModelInfo {
            display_name: None,
            quota_info: Some(RawQuotaInfo {
                remaining_fraction: Some(remaining_fraction),
                reset_time: Some(reset_time.to_string()),
            }),
        }
    }

    #[test]
    fn build_quota_data_sorts_models_deterministically_by_name() {
        let mut models = HashMap::new();
        models.insert("gpt-4o".to_string(), raw_model(0.5, "2026-12-08T05:00:00Z"));
        models.insert("gemini-2.5-pro".to_string(), raw_model(1.0, "2026-12-08T05:00:00Z"));
        models.insert("claude-sonnet-4".to_string(), raw_model(0.8, "2026-12-08T05:00:00Z"));
        models.insert("argon-preview".to_string(), raw_model(1.0, "2026-12-08T05:00:00Z"));
        models.insert("carbon-v1".to_string(), raw_model(0.9, "2026-12-08T05:00:00Z"));
        models.insert("unrelated-model".to_string(), raw_model(1.0, "2026-12-08T05:00:00Z"));

        let quota = build_quota_data(
            QuotaModelsResponse { models },
            Some("PRO".to_string()),
            Vec::new(),
            None,
            Some("proj-1".to_string()),
            Some(false),
        );
        let names: Vec<&str> = quota.models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "argon-preview",
                "carbon-v1",
                "claude-sonnet-4",
                "gemini-2.5-pro",
                "gpt-4o",
            ]
        );
    }
}
