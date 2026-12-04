//! Antigravity Google OAuth 2.0 授权与本地回调服务。

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{TimeZone, Utc};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use tokio::time::timeout;
use url::Url;

use super::models::{AntigravityOAuthSession, AntigravityTokenData};

use super::oauth_client::GoogleOAuthClient;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const DEFAULT_OAUTH_CLIENT_KEY: &str = "antigravity_enterprise";
const NATIVE_OAUTH_USER_AGENT: &str = "vscode/1.X.X (Antigravity/4.3.0)";
const TOKEN_REFRESH_SKEW_SECONDS: i64 = 900;

const OAUTH_CALLBACK_PATH: &str = "/oauth-callback";
const MAX_HTTP_REQUEST_BYTES: usize = 32 * 1024;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(5);
const SESSION_TTL_SECONDS: i64 = 600;

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub expires_in: i64,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(skip)]
    pub oauth_client_key: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserInfo {
    #[serde(default)]
    pub id: Option<String>,
    pub email: String,
    pub name: Option<String>,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub picture: Option<String>,
}

impl UserInfo {
    pub fn display_name(&self) -> Option<String> {
        if let Some(name) = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(name.to_string());
        }
        match (
            self.given_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            self.family_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ) {
            (Some(g), Some(f)) => Some(format!("{g} {f}")),
            (Some(g), None) => Some(g.to_string()),
            (None, Some(f)) => Some(f.to_string()),
            (None, None) => None,
        }
    }
}

pub fn create_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

/// 生成 Google OAuth 授权地址
fn build_auth_url(
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> Result<String, String> {
    let scopes = [
        "openid",
        "https://www.googleapis.com/auth/cloud-platform",
        "https://www.googleapis.com/auth/userinfo.email",
        "https://www.googleapis.com/auth/userinfo.profile",
        "https://www.googleapis.com/auth/cclog",
        "https://www.googleapis.com/auth/experimentsandconfigs",
        "https://www.googleapis.com/auth/aicode",
    ]
    .join(" ");

    let params = [
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", &scopes),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("code_challenge_method", "S256"),
        ("code_challenge", code_challenge),
        ("state", state),
    ];

    Url::parse_with_params(AUTH_URL, &params)
        .map(|url| url.to_string())
        .map_err(|e| format!("构造 OAuth 授权链接失败: {e}"))
}

/// 使用 Authorization Code 交换 Token
async fn exchange_code(
    oauth: &GoogleOAuthClient,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<TokenResponse, String> {
    let client = create_http_client(20)?;
    let params = [
        ("client_id", oauth.id.as_str()),
        ("client_secret", oauth.secret.as_str()),
        ("code", code),
        ("code_verifier", verifier),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code"),
    ];

    let response = client
        .post(TOKEN_URL)
        .header(reqwest::header::USER_AGENT, NATIVE_OAUTH_USER_AGENT)
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("Token 交换请求失败: {e}"))?;

    let status = response.status();
    if status.is_success() {
        let mut token = response
            .json::<TokenResponse>()
            .await
            .map_err(|e| format!("Token 响应解析失败: {e}"))?;
        token.oauth_client_key = Some(DEFAULT_OAUTH_CLIENT_KEY.to_string());
        Ok(token)
    } else {
        let body = response.text().await.unwrap_or_default();
        Err(format!(
            "Token 交换失败 (HTTP {status}): {}",
            compact_body(&body)
        ))
    }
}

/// 使用 refresh_token 刷新 access_token（遇到 invalid_grant 退避重试一次以规避瞬态错误）
pub async fn refresh_access_token(refresh_token: &str) -> Result<TokenResponse, String> {
    let refresh_token = refresh_token.trim();
    if refresh_token.is_empty() {
        return Err("refresh_token 不能为空".to_string());
    }
    let client = create_http_client(20)?;
    let oauth = tokio::task::spawn_blocking(GoogleOAuthClient::load)
        .await
        .map_err(|_| "无法读取 OAuth 客户端")??;
    let params = [
        ("client_id", oauth.id.as_str()),
        ("client_secret", oauth.secret.as_str()),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];

    for attempt in 0..2 {
        let response = client
            .post(TOKEN_URL)
            .header(reqwest::header::USER_AGENT, NATIVE_OAUTH_USER_AGENT)
            .form(&params)
            .send()
            .await
            .map_err(|e| format!("刷新 Token 网络请求失败: {e}"))?;

        if response.status().is_success() {
            let mut token = response
                .json::<TokenResponse>()
                .await
                .map_err(|e| format!("刷新 Token 响应解析失败: {e}"))?;
            token.oauth_client_key = Some(DEFAULT_OAUTH_CLIENT_KEY.to_string());
            return Ok(token);
        }

        let body = response.text().await.unwrap_or_default();
        let is_invalid_grant = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned))
            .as_deref()
            == Some("invalid_grant");

        if attempt == 0 && is_invalid_grant {
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        return Err(format!("刷新 Token 失败: {}", compact_body(&body)));
    }

    Err("刷新 Token 失败".to_string())
}

/// 获取 Google 用户资料
pub async fn get_user_info(access_token: &str) -> Result<UserInfo, String> {
    let client = create_http_client(15)?;
    let response = client
        .get(USERINFO_URL)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("获取用户信息失败: {e}"))?;

    if response.status().is_success() {
        response
            .json::<UserInfo>()
            .await
            .map_err(|e| format!("解析用户信息失败: {e}"))
    } else {
        let body = response.text().await.unwrap_or_default();
        Err(format!("获取用户信息失败: {}", compact_body(&body)))
    }
}

/// 若 access_token 将在 15 分钟内过期则刷新，否则直接复用
pub async fn ensure_fresh_token(
    current: &AntigravityTokenData,
) -> Result<(AntigravityTokenData, bool), String> {
    let now = Utc::now().timestamp();
    if current.expiry_timestamp > now + TOKEN_REFRESH_SKEW_SECONDS
        && !current.access_token.trim().is_empty()
    {
        return Ok((current.clone(), false));
    }

    let response = refresh_access_token(&current.refresh_token).await?;
    let mut next = AntigravityTokenData::new(
        response.access_token,
        response
            .refresh_token
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| current.refresh_token.clone()),
        response.expires_in,
        current.email.clone(),
        current.project_id.clone(),
        current.session_id.clone(),
    )
    .with_oauth_metadata(
        response
            .oauth_client_key
            .or_else(|| current.oauth_client_key.clone()),
        response.id_token.or_else(|| current.id_token.clone()),
    );
    next.is_gcp_tos = current.is_gcp_tos;
    Ok((next, true))
}

fn compact_body(body: &str) -> String {
    let compact = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        "空响应".to_string()
    } else {
        compact.chars().take(240).collect()
    }
}

/// 在系统默认浏览器打开 http/https URL
pub fn open_external_url(raw_url: &str) -> Result<(), String> {
    let parsed = Url::parse(raw_url.trim()).map_err(|e| format!("链接格式无效: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("仅支持打开 http/https 链接".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("open")
            .arg(parsed.as_str())
            .status()
            .map_err(|e| format!("无法拉起系统浏览器: {e}"))?;
        if !status.success() {
            return Err("系统浏览器返回打开失败".to_string());
        }
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", parsed.as_str()])
            .spawn()
            .map_err(|e| format!("无法拉起系统浏览器: {e}"))?;
        return Ok(());
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        Command::new("xdg-open")
            .arg(parsed.as_str())
            .spawn()
            .map_err(|e| format!("无法拉起系统浏览器: {e}"))?;
        return Ok(());
    }
}

// ---------- 本地回环 OAuth 回调服务 ----------

struct ActiveOAuthFlow {
    login_id: String,
    #[allow(dead_code)]
    auth_url: String,
    redirect_uri: String,
    client: GoogleOAuthClient,
    code_verifier: String,
    expected_state: String,
    expires_at: i64,
    received_code: Arc<Mutex<Option<String>>>,
    cancel_tx: watch::Sender<bool>,
    code_tx: Arc<tokio::sync::Mutex<Option<oneshot::Sender<Result<String, String>>>>>,
    code_rx: Option<oneshot::Receiver<Result<String, String>>>,
}

static OAUTH_STATE: OnceLock<Mutex<Option<ActiveOAuthFlow>>> = OnceLock::new();

fn oauth_state() -> &'static Mutex<Option<ActiveOAuthFlow>> {
    OAUTH_STATE.get_or_init(|| Mutex::new(None))
}

fn oauth_success_html() -> &'static str {
    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
    <!doctype html><meta charset=\"utf-8\"><title>Antigravity 授权成功</title>\
    <style>body{font-family:-apple-system,BlinkMacSystemFont,'PingFang SC',sans-serif;display:grid;place-items:center;height:100vh;margin:0;background:#f5f4f2;color:#1f2023}main{text-align:center;padding:32px 40px;background:#fff;border-radius:16px;box-shadow:0 8px 30px rgba(0,0,0,.06)}h1{margin:0 0 8px;color:#4e8a6a;font-size:20px}p{margin:0;color:#5c5e64;font-size:14px}</style>\
    <main><h1>Antigravity 授权成功</h1><p>请关闭此页面，返回随心百宝即可自动完成添加。</p></main>\
    <script>setTimeout(function(){window.close()},1800)</script>"
}

fn oauth_fail_html(message: &str) -> String {
    format!(
        "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
        <!doctype html><meta charset=\"utf-8\"><title>授权失败</title>\
        <style>body{{font-family:-apple-system,BlinkMacSystemFont,'PingFang SC',sans-serif;display:grid;place-items:center;height:100vh;margin:0;background:#f5f4f2;color:#1f2023}}main{{text-align:center;padding:32px 40px;background:#fff;border-radius:16px}}h1{{margin:0 0 8px;color:#bf5f58;font-size:20px}}p{{margin:0;color:#5c5e64;font-size:14px}}</style>\
        <main><h1>授权未完成</h1><p>{message}</p></main>"
    )
}

fn extract_code_from_callback_url(
    callback_url: &Url,
    expected_state: &str,
) -> Result<String, String> {
    let mut code = None;
    let mut state = None;
    for (k, v) in callback_url.query_pairs() {
        match k.as_ref() {
            "code" if code.is_none() => code = Some(v.into_owned()),
            "state" if state.is_none() => state = Some(v.into_owned()),
            _ => {}
        }
    }
    let Some(code) = code.filter(|v| !v.trim().is_empty()) else {
        return Err("回调链接中缺少 Authorization Code".to_string());
    };
    let Some(state) = state.filter(|v| !v.trim().is_empty()) else {
        return Err("回调链接中缺少 OAuth state".to_string());
    };
    if state != expected_state {
        return Err("OAuth state 校验失败，请重新发起授权".to_string());
    }
    Ok(code)
}

fn parse_manual_callback_url(raw: &str, redirect_uri: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("回调链接不能为空".to_string());
    }
    let redirect = Url::parse(redirect_uri).map_err(|e| format!("redirect_uri 无效: {e}"))?;
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let url = Url::parse(trimmed).map_err(|e| format!("回调链接格式无效: {e}"))?;
        if url.origin() != redirect.origin()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("回调地址不属于本次本地授权".to_string());
        }
        return Ok(url);
    }
    let host = redirect
        .host_str()
        .ok_or_else(|| "redirect_uri 缺少主机名".to_string())?;
    let origin = match redirect.port() {
        Some(port) => format!("{}://{host}:{port}", redirect.scheme()),
        None => format!("{}://{host}", redirect.scheme()),
    };
    if trimmed.starts_with('/') {
        Url::parse(&format!("{origin}{trimmed}")).map_err(|e| format!("回调链接格式无效: {e}"))
    } else {
        Url::parse(&format!(
            "{origin}{OAUTH_CALLBACK_PATH}?{}",
            trimmed.trim_start_matches('?')
        ))
        .map_err(|e| format!("回调链接格式无效: {e}"))
    }
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Result<String, String> {
    let mut buffer = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    loop {
        let n = timeout(REQUEST_READ_TIMEOUT, stream.read(&mut chunk))
            .await
            .map_err(|_| "读取回调请求超时".to_string())?
            .map_err(|e| format!("读取回调请求失败: {e}"))?;
        if n == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..n]);
        if buffer.windows(4).any(|w| w == b"\r\n\r\n") || buffer.len() >= MAX_HTTP_REQUEST_BYTES {
            break;
        }
    }
    if buffer.is_empty() {
        return Err("回调请求为空".to_string());
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

struct LoopbackListeners {
    ipv4: Option<TcpListener>,
    ipv6: Option<TcpListener>,
    port: u16,
}

async fn bind_loopback() -> Result<LoopbackListeners, String> {
    let (first, is_v6) = match TcpListener::bind("[::1]:0").await {
        Ok(l) => (l, true),
        Err(_) => (
            TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("无法监听本地 OAuth 回调端口: {e}"))?,
            false,
        ),
    };
    let port = first
        .local_addr()
        .map_err(|e| format!("获取本地端口失败: {e}"))?
        .port();
    let other_addr = if is_v6 {
        format!("127.0.0.1:{port}")
    } else {
        format!("[::1]:{port}")
    };
    let other = TcpListener::bind(&other_addr).await.ok();
    let (ipv4, ipv6) = if is_v6 {
        (other, Some(first))
    } else {
        (Some(first), other)
    };
    Ok(LoopbackListeners { ipv4, ipv6, port })
}

async fn accept_opt(
    listener: &Option<TcpListener>,
) -> std::io::Result<(tokio::net::TcpStream, std::net::SocketAddr)> {
    match listener {
        Some(l) => l.accept().await,
        None => std::future::pending().await,
    }
}

fn format_expiry(ts: i64) -> String {
    Utc.timestamp_opt(ts, 0)
        .single()
        .unwrap_or_else(Utc::now)
        .to_rfc3339()
}

/// 启动新的 Google OAuth 授权会话（可选择是否立即拉起浏览器）
pub async fn start_oauth_session(
    app: AppHandle,
    open_browser: bool,
) -> Result<AntigravityOAuthSession, String> {
    cancel_oauth_session();

    let client = tokio::task::spawn_blocking(GoogleOAuthClient::load)
        .await
        .map_err(|_| "无法读取 OAuth 客户端")??;
    let listeners = bind_loopback().await?;
    let port = listeners.port;
    let host = match (listeners.ipv4.is_some(), listeners.ipv6.is_some()) {
        (true, true) => "127.0.0.1",
        (true, false) => "127.0.0.1",
        (false, true) => "[::1]",
        (false, false) => return Err("未能绑定任何本地回环地址".to_string()),
    };
    let redirect_uri = format!("http://{host}:{port}{OAUTH_CALLBACK_PATH}");
    let login_id = uuid::Uuid::new_v4().to_string();
    let state_token = uuid::Uuid::new_v4().to_string();
    let mut entropy = [0_u8; 32];
    OsRng.fill_bytes(&mut entropy);
    let code_verifier = URL_SAFE_NO_PAD.encode(entropy);
    let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));
    let auth_url = build_auth_url(&client.id, &redirect_uri, &state_token, &code_challenge)?;
    let expires_at = Utc::now().timestamp() + SESSION_TTL_SECONDS;

    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    let (code_tx, code_rx) = oneshot::channel::<Result<String, String>>();
    let code_tx = Arc::new(tokio::sync::Mutex::new(Some(code_tx)));
    let received_code = Arc::new(Mutex::new(None));

    let bg_tx = code_tx.clone();
    let bg_code = received_code.clone();
    let bg_state = state_token.clone();
    let bg_login_id = login_id.clone();
    let bg_app = app.clone();

    tokio::spawn(async move {
        let deadline =
            tokio::time::Instant::now() + Duration::from_secs(SESSION_TTL_SECONDS as u64);
        loop {
            let accept_res = tokio::select! {
                res = accept_opt(&listeners.ipv4) => Some(res),
                res = accept_opt(&listeners.ipv6) => Some(res),
                _ = cancel_rx.changed() => None,
                _ = tokio::time::sleep_until(deadline) => None,
            };
            let Some(Ok((mut stream, _))) = accept_res else {
                if accept_res.is_none() {
                    break;
                }
                continue;
            };

            let req = match read_http_request(&mut stream).await {
                Ok(r) => r,
                Err(_) => continue,
            };
            let Some(first_line) = req.lines().next() else {
                continue;
            };
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("");

            if method != "GET" {
                let _ = stream
                    .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nAllow: GET\r\nContent-Length: 0\r\n\r\n")
                    .await;
                continue;
            }

            let parsed = if target.starts_with("http://") || target.starts_with("https://") {
                Url::parse(target)
            } else {
                Url::parse(&format!("http://localhost:{port}{target}"))
            };
            let Ok(url) = parsed else {
                let _ = stream
                    .write_all(oauth_fail_html("回调 URL 格式无效").as_bytes())
                    .await;
                continue;
            };
            if url.path() != OAUTH_CALLBACK_PATH {
                let _ = stream
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found")
                    .await;
                continue;
            }

            match extract_code_from_callback_url(&url, &bg_state) {
                Ok(code) => {
                    let _ = stream.write_all(oauth_success_html().as_bytes()).await;
                    let _ = stream.flush().await;
                    if let Ok(mut slot) = bg_code.lock() {
                        *slot = Some(code.clone());
                    }
                    if let Some(sender) = bg_tx.lock().await.take() {
                        let _ = sender.send(Ok(code));
                    }
                    let _ = bg_app.emit(
                        "antigravity://oauth-callback-received",
                        serde_json::json!({ "loginId": bg_login_id }),
                    );
                    break;
                }
                Err(err) => {
                    let _ = stream.write_all(oauth_fail_html(&err).as_bytes()).await;
                    let _ = stream.flush().await;
                }
            }
        }
    });

    let session = AntigravityOAuthSession {
        login_id: login_id.clone(),
        auth_url: auth_url.clone(),
        redirect_uri: redirect_uri.clone(),
        expires_at: format_expiry(expires_at),
        callback_received: false,
    };

    {
        let mut guard = oauth_state()
            .lock()
            .map_err(|_| "OAuth 会话状态锁已损坏".to_string())?;
        *guard = Some(ActiveOAuthFlow {
            login_id,
            auth_url: auth_url.clone(),
            redirect_uri,
            client,
            code_verifier,
            expected_state: state_token,
            expires_at,
            received_code,
            cancel_tx,
            code_tx,
            code_rx: Some(code_rx),
        });
    }

    if open_browser {
        if let Err(err) = open_external_url(&auth_url) {
            crate::applog::log_line!("[antigravity] 自动打开授权链接失败（仍可手动复制）: {err}");
        }
    }

    Ok(session)
}

/// 手动提交浏览器地址栏回调 URL
pub async fn submit_oauth_callback(
    app: AppHandle,
    login_id: &str,
    callback_url: &str,
) -> Result<(), String> {
    let (redirect_uri, expected_state, code_tx, received_code) = {
        let guard = oauth_state()
            .lock()
            .map_err(|_| "OAuth 会话状态锁已损坏".to_string())?;
        let flow = guard
            .as_ref()
            .ok_or_else(|| "当前没有进行中的授权会话，请先发起授权".to_string())?;
        if flow.login_id != login_id {
            return Err("授权会话 ID 不匹配，请重新发起授权".to_string());
        }
        if flow.expires_at <= Utc::now().timestamp() {
            return Err("授权会话已超时，请重新发起授权".to_string());
        }
        (
            flow.redirect_uri.clone(),
            flow.expected_state.clone(),
            flow.code_tx.clone(),
            flow.received_code.clone(),
        )
    };

    let parsed = parse_manual_callback_url(callback_url, &redirect_uri)?;
    if parsed.path() != OAUTH_CALLBACK_PATH {
        return Err(format!("回调路径必须为 {OAUTH_CALLBACK_PATH}"));
    }
    let code = extract_code_from_callback_url(&parsed, &expected_state)?;

    if let Ok(mut slot) = received_code.lock() {
        *slot = Some(code.clone());
    }
    if let Some(sender) = code_tx.lock().await.take() {
        let _ = sender.send(Ok(code));
    }
    let _ = app.emit(
        "antigravity://oauth-callback-received",
        serde_json::json!({ "loginId": login_id }),
    );
    Ok(())
}

/// 等待或取出授权码并完成 Google Token 交换
pub async fn complete_oauth_session(login_id: &str) -> Result<TokenResponse, String> {
    let (existing_code, code_rx, redirect_uri, client, verifier) = {
        let mut guard = oauth_state()
            .lock()
            .map_err(|_| "OAuth 会话状态锁已损坏".to_string())?;
        let flow = guard
            .as_mut()
            .ok_or_else(|| "当前没有进行中的授权会话".to_string())?;
        if flow.login_id != login_id {
            return Err("授权会话 ID 不匹配".to_string());
        }
        if flow.expires_at <= Utc::now().timestamp() {
            return Err("授权会话已超时，请重新发起授权".to_string());
        }
        let cached = flow.received_code.lock().ok().and_then(|g| g.clone());
        let rx = if cached.is_none() {
            flow.code_rx.take()
        } else {
            None
        };
        (
            cached,
            rx,
            flow.redirect_uri.clone(),
            flow.client.clone(),
            flow.code_verifier.clone(),
        )
    };

    let code = if let Some(c) = existing_code {
        c
    } else if let Some(rx) = code_rx {
        match timeout(Duration::from_secs(SESSION_TTL_SECONDS as u64), rx).await {
            Ok(Ok(Ok(c))) => c,
            Ok(Ok(Err(e))) => {
                cancel_oauth_session();
                return Err(e);
            }
            Ok(Err(_)) => {
                cancel_oauth_session();
                return Err("授权已取消或连接中断".to_string());
            }
            Err(_) => {
                cancel_oauth_session();
                return Err("等待浏览器授权回调超时，请重试".to_string());
            }
        }
    } else {
        return Err("浏览器授权尚未完成，请先在浏览器同意授权或粘贴回调地址".to_string());
    };

    let token_res = exchange_code(&client, &code, &redirect_uri, &verifier).await?;
    cancel_oauth_session();
    Ok(token_res)
}

pub fn cancel_oauth_session() {
    if let Ok(mut guard) = oauth_state().lock() {
        if let Some(flow) = guard.take() {
            let _ = flow.cancel_tx.send(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_url_exposes_only_public_pkce_parameters() {
        let client_id = "000-demo.apps.googleusercontent.com";
        let redirect = "http://127.0.0.1:17550/oauth-callback";
        let url = Url::parse(
            &build_auth_url(client_id, redirect, "fixture-state", "fixture-challenge").unwrap(),
        )
        .unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(
            params.get("redirect_uri").map(String::as_str),
            Some(redirect)
        );
        assert_eq!(
            params.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        assert_eq!(
            params.get("code_challenge").map(String::as_str),
            Some("fixture-challenge")
        );
        assert_eq!(
            params.get("state").map(String::as_str),
            Some("fixture-state")
        );
        assert!(!params.contains_key("client_secret"));
        assert!(!params.contains_key("code_verifier"));
    }

    #[test]
    fn pasted_callback_must_belong_to_this_session_origin_and_state() {
        let redirect = "http://127.0.0.1:17550/oauth-callback";
        let callback =
            parse_manual_callback_url("?state=fixture-state&code=fixture-code", redirect).unwrap();
        assert_eq!(
            extract_code_from_callback_url(&callback, "fixture-state").unwrap(),
            "fixture-code"
        );
        assert!(extract_code_from_callback_url(&callback, "different-state").is_err());
        assert!(
            parse_manual_callback_url(
                "https://example.invalid/oauth-callback?state=fixture-state&code=fixture-code",
                redirect
            )
            .is_err()
        );
        assert!(
            parse_manual_callback_url(
                "http://127.0.0.1:17551/oauth-callback?state=fixture-state&code=fixture-code",
                redirect
            )
            .is_err()
        );
    }
}
