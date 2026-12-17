//! 自动登录核心纯逻辑：密钥账号串解析、批量去重、RFC 6238 SHA-1 TOTP、接码页提取轮询与错误分类。

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use url::Url;

const BASE32_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const MAX_CREDENTIAL_LENGTH: usize = 4096;
const MAX_BATCH_TEXT_LENGTH: usize = 65536;
const PICKUP_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.4 Safari/605.1.15";

/// 解析后的单条密钥账号串（仅在内存中使用，绝不向界面或日志输出明文）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedCredential {
    pub(crate) email: String,
    pub(crate) password: String,
    pub(crate) totp_secret: String,
    pub(crate) pickup_url: String,
    pub(crate) masked_email: String,
}

/// 批量解析中的单条有效条目
#[derive(Debug, Clone)]
pub(crate) struct BatchItem {
    pub(crate) index: usize,
    pub(crate) text: String,
    pub(crate) parsed: ParsedCredential,
}

/// 批量解析错误只返回原始行号和原因，避免回传凭据明文
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchParseError {
    pub(crate) index: usize,
    pub(crate) error: String,
}

/// 批量解析中的重复邮箱条目
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchDuplicate {
    pub(crate) index: usize,
    pub(crate) email: String,
}

/// 批量密钥账号串解析结果
#[derive(Debug, Clone)]
pub(crate) struct ParsedBatch {
    pub(crate) items: Vec<BatchItem>,
    pub(crate) errors: Vec<BatchParseError>,
    pub(crate) duplicates: Vec<BatchDuplicate>,
    #[allow(dead_code)]
    pub(crate) total: usize,
}

/// 稳定的登录失败分类（供退避策略、状态展示与系统通知使用）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuthErrorClassification {
    pub(crate) code: &'static str,
    pub(crate) label: &'static str,
}

fn email_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[^\s@]+@[^\s@]+\.[^\s@]+$").expect("邮箱正则有效"))
}

fn sep4_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"-{4,}").expect("四短横分隔正则有效"))
}

fn sep3_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"-{3,}").expect("三短横分隔正则有效"))
}

fn base32_secret_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z2-7]{16,64}$").expect("Base32 正则有效"))
}

fn code_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            Regex::new(r#"(?i)<meta[^>]+name=["']verification-code["'][^>]*content=["'](\d{4,8})["']"#)
                .expect("meta 正则 1 有效"),
            Regex::new(r#"(?i)<meta[^>]+content=["'](\d{4,8})["'][^>]*name=["']verification-code["']"#)
                .expect("meta 正则 2 有效"),
            Regex::new(r#"(?i)data-code=["'](\d{4,8})["']"#).expect("data-code 正则有效"),
            Regex::new(r#"(?is)id=["']verification-code["'][^>]*>.{0,80}?(\d{4,8}).{0,20}?</"#)
                .expect("id verification-code 正则有效"),
        ]
    })
}

/// 统一全角短横线与常见破折号，便于粘贴解析
pub(crate) fn normalize_credential_text(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            '\u{FF0D}' | '\u{2014}' | '\u{2013}' | '\u{2212}' => '-',
            _ => ch,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// 按字符安全脱敏邮箱，避免多字节字符切片越界
pub(crate) fn mask_email(email: &str) -> String {
    let Some((local, domain)) = email.split_once('@') else {
        return "***".to_string();
    };
    let prefix: String = local.chars().take(2).collect();
    format!("{prefix}***@{domain}")
}

/// 校验并规范化接码网址（仅允许 http / https）
pub(crate) fn normalize_pickup_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let parsed = Url::parse(trimmed).map_err(|_| "接码网址无效".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("接码网址必须以 http(s) 开头".to_string());
    }
    Ok(parsed.to_string())
}

/// 解析单条密钥账号串：`邮箱----密码----2FA密钥[----接码网址]`
pub(crate) fn parse_credential(value: &str) -> Result<ParsedCredential, String> {
    let raw = normalize_credential_text(value);
    if raw.is_empty() {
        return Err("请填写密钥账号串".to_string());
    }
    if raw.chars().count() > MAX_CREDENTIAL_LENGTH {
        return Err("密钥账号串过长".to_string());
    }
    let mut parts: Vec<&str> = sep4_regex()
        .split(&raw)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() < 3 {
        parts = sep3_regex()
            .split(&raw)
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
    }
    if parts.len() < 3 || parts.len() > 4 {
        return Err("密钥账号串格式应为：邮箱----密码----2FA密钥[----接码网址]".to_string());
    }
    let email = parts[0].to_string();
    let password = parts[1].to_string();
    let raw_secret = parts[2];
    let raw_url = parts.get(3).copied().unwrap_or("");

    if !email_regex().is_match(&email) || email.len() > 320 {
        return Err("密钥账号串中的邮箱无效".to_string());
    }
    if password.is_empty() || password.len() > 256 {
        return Err("密钥账号串中的密码无效".to_string());
    }
    let totp_secret: String = raw_secret
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase()
        .trim_end_matches('=')
        .to_string();
    if !base32_secret_regex().is_match(&totp_secret) {
        return Err("2FA 密钥无效（应为 16–64 位 Base32）".to_string());
    }
    let pickup_url = normalize_pickup_url(raw_url)?;
    let masked_email = mask_email(&email);
    Ok(ParsedCredential {
        email,
        password,
        totp_secret,
        pickup_url,
        masked_email,
    })
}

/// 替换或追加接码网址，同时保留邮箱、密码与 2FA 密钥
pub(crate) fn with_pickup_url(value: &str, url: &str) -> Result<String, String> {
    let parsed = parse_credential(value)?;
    let next = normalize_pickup_url(url)?;
    if next.is_empty() {
        Ok(format!(
            "{}----{}----{}",
            parsed.email, parsed.password, parsed.totp_secret
        ))
    } else {
        Ok(format!(
            "{}----{}----{}----{}",
            parsed.email, parsed.password, parsed.totp_secret, next
        ))
    }
}

/// 解析多行批量密钥账号串，跳过空行与 `#` 注释行，并按邮箱去重
pub(crate) fn parse_batch(value: &str) -> Result<ParsedBatch, String> {
    if value.chars().count() > MAX_BATCH_TEXT_LENGTH {
        return Err("批量文本过长，请分批提交".to_string());
    }
    let normalized = value.replace("\r\n", "\n").replace('\r', "\n");
    let mut total = 0;
    let mut items = Vec::new();
    let mut errors = Vec::new();
    let mut duplicates = Vec::new();
    let mut seen = HashSet::new();

    for (index, line) in normalized.split('\n').map(str::trim).enumerate() {
        if line.is_empty() {
            continue;
        }
        total += 1;
        if line.starts_with('#') {
            continue;
        }
        match parse_credential(line) {
            Ok(parsed) => {
                let key = parsed.email.to_ascii_lowercase();
                if !seen.insert(key) {
                    duplicates.push(BatchDuplicate {
                        index,
                        email: parsed.email,
                    });
                    continue;
                }
                items.push(BatchItem {
                    index,
                    text: line.to_string(),
                    parsed,
                });
            }
            Err(error) => errors.push(BatchParseError { index, error }),
        }
    }

    if items.is_empty() {
        let detail = errors
            .first()
            .map(|err| format!("，第 {} 行：{}", err.index + 1, err.error))
            .unwrap_or_default();
        return Err(format!("没有可用的密钥账号串{detail}"));
    }

    Ok(ParsedBatch {
        items,
        errors,
        duplicates,
        total,
    })
}

/// 按已知分类码映射为稳定的错误分类（供结构化页面解析直接指定）
pub(crate) fn classification_for_code(code: &str) -> Option<AuthErrorClassification> {
    let label = match code {
        "cancelled" => "已取消",
        "banned" => "账号被封禁或停用",
        "auth_failed" => "账号或密码错误",
        "two_factor" => "2FA 验证失败",
        "email_code" => "需要邮箱验证码",
        "rate_limit" => "请求过于频繁",
        "access_denied" => "访问受限或被拒绝",
        "oauth_port" => "OAuth 回调端口被占用",
        "page_stalled" => "登录页面停滞超时",
        "network" => "网络或超时",
        "page_error" => "登录页面报错",
        "unknown" => "登录失败",
        _ => return None,
    };
    let static_code = match code {
        "cancelled" => "cancelled",
        "banned" => "banned",
        "auth_failed" => "auth_failed",
        "two_factor" => "two_factor",
        "email_code" => "email_code",
        "rate_limit" => "rate_limit",
        "access_denied" => "access_denied",
        "oauth_port" => "oauth_port",
        "page_stalled" => "page_stalled",
        "network" => "network",
        "page_error" => "page_error",
        _ => "unknown",
    };
    Some(AuthErrorClassification {
        code: static_code,
        label,
    })
}

/// 优先使用结构化诊断分类提示，缺失时回退到错误文本分类
pub(crate) fn classify_auth_error_with_hint(
    hint: Option<&str>,
    message: &str,
) -> AuthErrorClassification {
    if let Some(code) = hint.and_then(classification_for_code) {
        return code;
    }
    classify_auth_error(message)
}

/// 将登录错误映射为稳定分类，供退避重试、封禁停用和界面展示使用
pub(crate) fn classify_auth_error(message: &str) -> AuthErrorClassification {
    let lower = message.to_ascii_lowercase();
    if message.contains("已取消") || lower.contains("cancelled") || lower.contains("canceled") {
        return AuthErrorClassification {
            code: "cancelled",
            label: "已取消",
        };
    }
    if lower.contains("account_deactivated")
        || lower.contains("account_deleted")
        || lower.contains("account_disabled")
        || lower.contains("account_suspended")
        || lower.contains("account_banned")
        || lower.contains("user_deactivated")
        || lower.contains("deactivated")
        || (lower.contains("disabled") && !lower.contains("signup_disabled"))
        || lower.contains("banned")
        || lower.contains("suspended")
        || lower.contains("account closed")
        || lower.contains("account has been closed")
        || lower.contains("account has been deleted")
        || lower.contains("deleted or deactivated")
        || message.contains("已被删除")
        || message.contains("删除或停用")
        || message.contains("封禁")
        || message.contains("停用")
        || message.contains("禁用")
        || message.contains("已注销")
    {
        return AuthErrorClassification {
            code: "banned",
            label: "账号被封禁或停用",
        };
    }
    if lower.contains("incorrect email address or password")
        || lower.contains("wrong email or password")
        || lower.contains("wrong_email_or_password")
        || lower.contains("invalid_credentials")
        || lower.contains("invalid_email_or_password")
        || message.contains("邮箱或密码错误")
        || message.contains("邮箱地址或密码不正确")
        || message.contains("密码错误")
        || message.contains("密码不正确")
        || (lower.contains("invalid") && lower.contains("password"))
    {
        return AuthErrorClassification {
            code: "auth_failed",
            label: "账号或密码错误",
        };
    }
    if lower.contains("2fa")
        || lower.contains("totp")
        || lower.contains("mfa")
        || lower.contains("authenticator")
        || message.contains("身份验证器")
        || message.contains("身份验证应用")
        || message.contains("双因素")
        || message.contains("两步验证")
        || (message.contains("验证码")
            && !message.contains("邮箱验证码")
            && (message.contains("无效") || message.contains("不正确") || message.contains("错误")))
    {
        return AuthErrorClassification {
            code: "two_factor",
            label: "2FA 验证失败",
        };
    }
    if message.contains("邮箱验证码")
        || message.contains("接码")
        || lower.contains("email code")
        || lower.contains("verification code")
    {
        return AuthErrorClassification {
            code: "email_code",
            label: "需要邮箱验证码",
        };
    }
    if lower.contains("too_many_requests")
        || lower.contains("rate_limit")
        || lower.contains("rate limit")
        || lower.contains("too many attempts")
        || lower.contains("try again later")
        || message.contains("请求过于频繁")
        || message.contains("操作过于频繁")
        || message.contains("频率限制")
    {
        return AuthErrorClassification {
            code: "rate_limit",
            label: "请求过于频繁",
        };
    }
    if lower.contains("unsupported_country")
        || lower.contains("country_not_supported")
        || lower.contains("not available in your country")
        || lower.contains("access_denied")
        || lower.contains("signup_disabled")
        || lower.contains("password_reset_required")
        || message.contains("地区不支持")
        || message.contains("地区不可用")
        || message.contains("访问被拒绝")
        || message.contains("授权被拒绝")
        || message.contains("需要重置密码")
    {
        return AuthErrorClassification {
            code: "access_denied",
            label: "访问受限或被拒绝",
        };
    }
    if message.contains("回调端口") || lower.contains("oauth_port_in_use") {
        return AuthErrorClassification {
            code: "oauth_port",
            label: "OAuth 回调端口被占用",
        };
    }
    if lower.contains("page_stalled")
        || message.contains("页面停滞")
        || message.contains("未知页面")
        || message.contains("停留在")
        || message.contains("未完成人工确认")
    {
        return AuthErrorClassification {
            code: "page_stalled",
            label: "登录页面停滞超时",
        };
    }
    if lower.contains("fetch failed")
        || lower.contains("network")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("temporarily_unavailable")
        || lower.contains("econn")
        || lower.contains("enotfound")
        || lower.contains("etimedout")
        || message.contains("网络")
        || message.contains("超时")
        || message.contains("无法加载")
    {
        return AuthErrorClassification {
            code: "network",
            label: "网络或超时",
        };
    }
    if message.contains("身份验证错误")
        || message.contains("登录页面报错")
        || message.contains("糟糕，出错了")
        || lower.contains("authentication error")
        || lower.contains("sign-in error")
        || lower.contains("login error")
        || lower.contains("something went wrong")
        || lower.contains("an error occurred")
        || lower.contains("error_code:")
        || lower.contains("server_error")
        || lower.contains("internal_error")
        || lower.contains("invalid_auth_step")
    {
        return AuthErrorClassification {
            code: "page_error",
            label: "登录页面报错",
        };
    }
    AuthErrorClassification {
        code: "unknown",
        label: "登录失败",
    }
}

/// 标准 RFC 4648 Base32 解码
pub(crate) fn base32_decode(value: &str) -> Result<Vec<u8>, String> {
    let clean: String = value
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    let trimmed = clean.trim_end_matches('=');
    let mut bits: u32 = 0;
    let mut buffer: u32 = 0;
    let mut bytes = Vec::with_capacity(trimmed.len() * 5 / 8);

    for ch in trimmed.bytes() {
        let Some(index) = BASE32_ALPHABET.iter().position(|&b| b == ch) else {
            return Err("2FA 密钥包含无效字符".to_string());
        };
        buffer = (buffer << 5) | (index as u32);
        bits += 5;
        if bits >= 8 {
            bytes.push(((buffer >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    Ok(bytes)
}

/// RFC 3174 SHA-1 实现（仅用于 RFC 6238 TOTP 的 HMAC-SHA1 计算，避免引入额外外部依赖）
fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let offset = i * 4;
            *word = u32::from_be_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// RFC 2104 HMAC-SHA1
fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    let mut block_key = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha1_digest(key);
        block_key[..20].copy_from_slice(&hashed);
    } else {
        block_key[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= block_key[i];
        opad[i] ^= block_key[i];
    }

    let mut inner = Vec::with_capacity(64 + message.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(message);
    let inner_hash = sha1_digest(&inner);

    let mut outer = Vec::with_capacity(64 + 20);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha1_digest(&outer)
}

/// 用新的 2FA 密钥重建密钥账号串，保留原有接码网址。
pub(crate) fn compose_credential(
    email: &str,
    password: &str,
    totp: &str,
    pickup_url: &str,
) -> String {
    let mut text = format!("{email}----{password}----{totp}");
    if !pickup_url.trim().is_empty() {
        text.push_str("----");
        text.push_str(pickup_url.trim());
    }
    text
}

/// 计算 RFC 6238 SHA-1 TOTP 验证码
pub(crate) fn totp_code(
    secret: &str,
    now_ms: u64,
    digits: u32,
    period_secs: u64,
) -> Result<String, String> {
    let key = base32_decode(secret)?;
    if key.is_empty() {
        return Err("2FA 密钥为空".to_string());
    }
    let counter = (now_ms / 1000) / period_secs.max(1);
    let digest = hmac_sha1(&key, &counter.to_be_bytes());
    let offset = (digest[19] & 0x0f) as usize;
    let binary = (((digest[offset] & 0x7f) as u32) << 24)
        | ((digest[offset + 1] as u32) << 16)
        | ((digest[offset + 2] as u32) << 8)
        | (digest[offset + 3] as u32);
    let modulus = 10u32.pow(digits);
    Ok(format!(
        "{:0width$}",
        binary % modulus,
        width = digits as usize
    ))
}

/// 当前 TOTP 周期剩余毫秒数
pub(crate) fn totp_remaining_ms(now_ms: u64, period_secs: u64) -> u64 {
    let period_ms = period_secs.max(1) * 1000;
    period_ms - (now_ms % period_ms)
}

/// 从接码网页 HTML 中提取 4–8 位数字验证码
pub(crate) fn extract_email_code(html: &str) -> Option<String> {
    for pattern in code_patterns() {
        if let Some(caps) = pattern.captures(html) {
            if let Some(matched) = caps.get(1) {
                return Some(matched.as_str().to_string());
            }
        }
    }
    None
}

/// 在等待期间响应取消信号的异步休眠
pub(crate) async fn cancellable_sleep(
    duration: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(), String> {
    if *cancel_rx.borrow() {
        return Err("已取消".to_string());
    }
    tokio::select! {
        _ = tokio::time::sleep(duration) => Ok(()),
        changed = cancel_rx.changed() => {
            if changed.is_err() || *cancel_rx.borrow() {
                Err("已取消".to_string())
            } else {
                Ok(())
            }
        }
    }
}

/// 轮询接码网址直到出现验证码或超时
pub(crate) async fn fetch_email_code<F>(
    client: &reqwest::Client,
    url: &str,
    timeout: Duration,
    interval: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
    mut on_wait: F,
) -> Result<String, String>
where
    F: FnMut(),
{
    if url.trim().is_empty() {
        return Err("需要邮箱验证码，但密钥账号串没有提供接码网址".to_string());
    }
    let deadline = Instant::now() + timeout;
    let mut last_error: Option<String> = None;

    while Instant::now() < deadline {
        if *cancel_rx.borrow() {
            return Err("已取消".to_string());
        }
        let req = client
            .get(url)
            .timeout(Duration::from_secs(15))
            .header(reqwest::header::USER_AGENT, PICKUP_USER_AGENT)
            .header(reqwest::header::CACHE_CONTROL, "no-cache")
            .header(reqwest::header::PRAGMA, "no-cache");

        let response = tokio::select! {
            res = req.send() => res,
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    return Err("已取消".to_string());
                }
                continue;
            }
        };

        match response {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    match resp.text().await {
                        Ok(html) => {
                            if let Some(code) = extract_email_code(&html) {
                                return Ok(code);
                            }
                        }
                        Err(err) => last_error = Some(err.to_string()),
                    }
                } else {
                    last_error = Some(format!("接码网址返回 HTTP {}", status.as_u16()));
                }
            }
            Err(err) => {
                if *cancel_rx.borrow() {
                    return Err("已取消".to_string());
                }
                last_error = Some(err.to_string());
            }
        }

        on_wait();
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        cancellable_sleep(interval.min(remaining), cancel_rx).await?;
    }

    match last_error {
        Some(err) => Err(format!("接码网址读取失败：{err}")),
        None => Err("等待邮箱验证码超时，请确认接码网址能显示最新验证码".to_string()),
    }
}
