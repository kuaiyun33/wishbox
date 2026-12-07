//! 并发多会话 OAuth 回调服务与令牌交换（完全独立运行，不依赖 Cockpit Tools）。
//!
//! 单个回环监听服务按 OAuth `state` 路由并发登录回调；当 Wishbox 自身的 Codex API 网关
//! 已占用 1455 端口时，自动复用网关 `/auth/callback` 透传而不中断在线 API 流量。

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use rand::rngs::OsRng;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use url::Url;

pub(crate) const OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub(crate) const DEFAULT_AUTH_ENDPOINT: &str = "https://auth.openai.com/oauth/authorize";
pub(crate) const DEFAULT_TOKEN_ENDPOINT: &str = "https://auth.openai.com/oauth/token";
pub(crate) const DEFAULT_HOSTED_AUTH: &str = "https://chatgpt.com/codex/desktop-auth";
const SCOPES: &str =
    "openid profile email offline_access api.connectors.read api.connectors.invoke";
const DEFAULT_APP_VERSION: &str = "26.820.60940";

/// OAuth 端点配置（生产使用 OpenAI 官方端点，测试可指向本机模拟服务）
#[derive(Debug, Clone)]
pub(crate) struct OAuthEndpoints {
    pub(crate) auth_endpoint: String,
    pub(crate) token_endpoint: String,
    pub(crate) hosted_auth: Option<String>,
    pub(crate) app_version: String,
    pub(crate) stable_id: String,
}

impl Default for OAuthEndpoints {
    fn default() -> Self {
        Self {
            auth_endpoint: DEFAULT_AUTH_ENDPOINT.to_string(),
            token_endpoint: DEFAULT_TOKEN_ENDPOINT.to_string(),
            hosted_auth: Some(DEFAULT_HOSTED_AUTH.to_string()),
            app_version: DEFAULT_APP_VERSION.to_string(),
            stable_id: String::new(),
        }
    }
}

/// 令牌交换后返回的完整凭据
#[derive(Debug, Clone)]
pub(crate) struct ExchangedTokens {
    pub(crate) id_token: String,
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
    pub(crate) email: String,
}

/// 单个并发 OAuth 登录会话
pub(crate) struct OAuthSession {
    pub(crate) state: String,
    pub(crate) verifier: String,
    pub(crate) redirect_uri: String,
    pub(crate) auth_url: String,
    receiver: Option<oneshot::Receiver<Result<String, String>>>,
    sessions: Arc<Mutex<HashMap<String, oneshot::Sender<Result<String, String>>>>>,
    timeout: Duration,
}

impl OAuthSession {
    /// 等待回调返回授权码，同时支持超时与外部取消信号
    pub(crate) async fn wait_for_code(
        &mut self,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<String, String> {
        if *cancel_rx.borrow() {
            self.cancel();
            return Err("已取消".to_string());
        }
        let Some(rx) = self.receiver.take() else {
            return Err("OAuth 会话已消费".to_string());
        };
        let result = tokio::select! {
            res = rx => match res {
                Ok(inner) => inner,
                Err(_) => Err("OAuth 回调服务已关闭".to_string()),
            },
            _ = tokio::time::sleep(self.timeout) => Err("等待 OAuth 回调超时".to_string()),
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    Err("已取消".to_string())
                } else {
                    Err("已取消".to_string())
                }
            }
        };
        self.remove_entry();
        result
    }

    /// 取消当前 OAuth 会话并清理 state 路由表
    pub(crate) fn cancel(&mut self) {
        self.receiver.take();
        self.remove_entry();
    }

    fn remove_entry(&self) {
        if let Ok(mut guard) = self.sessions.lock() {
            guard.remove(&self.state);
        }
    }
}

impl Drop for OAuthSession {
    fn drop(&mut self) {
        self.remove_entry();
    }
}

fn random_base64url() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn create_pkce() -> (String, String, String) {
    let verifier = random_base64url();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_base64url();
    (verifier, challenge, state)
}

/// 构造 Codex Desktop 精简 OAuth 授权链接
pub(crate) fn build_auth_url(
    redirect_uri: &str,
    challenge: &str,
    state: &str,
    endpoints: &OAuthEndpoints,
) -> Result<String, String> {
    let parsed_redirect = Url::parse(redirect_uri).map_err(|_| "OAuth 回调地址无效".to_string())?;
    let host_ok = matches!(parsed_redirect.host_str(), Some("localhost") | Some("127.0.0.1"));
    if parsed_redirect.scheme() != "http"
        || !host_ok
        || parsed_redirect.port().is_none()
        || parsed_redirect.path() != "/auth/callback"
    {
        return Err("OAuth 回调地址无效".to_string());
    }

    let mut authorize =
        Url::parse(&endpoints.auth_endpoint).map_err(|_| "OAuth 授权端点无效".to_string())?;
    {
        let mut pairs = authorize.query_pairs_mut();
        pairs.append_pair("response_type", "code");
        pairs.append_pair("client_id", OAUTH_CLIENT_ID);
        pairs.append_pair("redirect_uri", redirect_uri);
        pairs.append_pair("scope", SCOPES);
        pairs.append_pair("code_challenge", challenge);
        pairs.append_pair("code_challenge_method", "S256");
        pairs.append_pair("id_token_add_organizations", "true");
        pairs.append_pair("codex_cli_simplified_flow", "true");
        pairs.append_pair("codex_streamlined_login", "true");
        pairs.append_pair("state", state);
        pairs.append_pair("originator", "Codex Desktop");
        pairs.append_pair("codex_app_version", &endpoints.app_version);
        if !endpoints.stable_id.trim().is_empty() {
            pairs.append_pair("source_surface_stable_id", endpoints.stable_id.trim());
            pairs.append_pair("codex_origin_stable_id", endpoints.stable_id.trim());
        }
    }

    if let Some(hosted) = endpoints
        .hosted_auth
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        let mut wrapped =
            Url::parse(hosted).map_err(|_| "OAuth 托管登录入口无效".to_string())?;
        {
            let mut pairs = wrapped.query_pairs_mut();
            pairs.append_pair("authorize_url", authorize.as_str());
            pairs.append_pair("codex_streamlined_login", "true");
            pairs.append_pair("no_universal_links", "1");
        }
        Ok(wrapped.to_string())
    } else {
        Ok(authorize.to_string())
    }
}

/// 使用授权码交换 OAuth 令牌并校验邮箱载荷
pub(crate) async fn exchange_code(
    client: &reqwest::Client,
    token_endpoint: &str,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> Result<ExchangedTokens, String> {
    if code.trim().is_empty() {
        return Err("缺少授权码".to_string());
    }
    let response = client
        .post(token_endpoint)
        .timeout(Duration::from_secs(30))
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, "Codex Desktop/0.49.0")
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", OAUTH_CLIENT_ID),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect_uri),
        ])
        .send()
        .await
        .map_err(|error| format!("交换令牌失败：{error}"))?;

    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("读取令牌响应失败：{error}"))?;
    let body = serde_json::from_str::<Value>(&text).ok();

    if !status.is_success() {
        let detail = body
            .as_ref()
            .and_then(|v| {
                v.pointer("/error/message")
                    .and_then(Value::as_str)
                    .or_else(|| v.get("error_description").and_then(Value::as_str))
                    .or_else(|| v.get("error").and_then(Value::as_str))
            })
            .map(String::from)
            .unwrap_or_else(|| {
                let preview: String = text.chars().take(200).collect();
                if preview.trim().is_empty() {
                    format!("HTTP {}", status.as_u16())
                } else {
                    preview
                }
            });
        return Err(format!("交换令牌失败：{detail}"));
    }

    let Some(json) = body else {
        return Err("令牌响应格式无效".to_string());
    };
    let id_token = json
        .get("id_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "令牌响应格式无效".to_string())?
        .to_string();
    let access_token = json
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "令牌响应格式无效".to_string())?
        .to_string();
    let refresh_token = json
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(String::from);

    let email = crate::accounts::decode_jwt_claims(&id_token)
        .and_then(|claims| claims.get("email").and_then(Value::as_str).map(String::from))
        .or_else(|| {
            crate::accounts::decode_jwt_claims(&access_token).and_then(|claims| {
                claims
                    .get("https://api.openai.com/profile")
                    .and_then(|profile| profile.get("email"))
                    .and_then(Value::as_str)
                    .map(String::from)
            })
        })
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "令牌缺少账号邮箱".to_string())?;

    Ok(ExchangedTokens {
        id_token,
        access_token,
        refresh_token,
        email,
    })
}

/// 并发 OAuth 回调代理服务
pub(crate) struct OAuthBroker {
    port: u16,
    shared_gateway: bool,
    endpoints: OAuthEndpoints,
    session_timeout: Duration,
    sessions: Arc<Mutex<HashMap<String, oneshot::Sender<Result<String, String>>>>>,
    shutdown_tx: Option<watch::Sender<bool>>,
}

impl OAuthBroker {
    /// 启动独立回环监听；按候选端口依次尝试（若 Wishbox 自身 Codex 网关已占 1455 则无缝共享）
    pub(crate) async fn start(
        candidate_ports: &[u16],
        gateway_port: Option<u16>,
        endpoints: OAuthEndpoints,
        session_timeout: Duration,
    ) -> Result<Arc<Self>, String> {
        let mut last_error = String::new();
        for &port in candidate_ports {
            if port != 0 && gateway_port == Some(port) {
                return Ok(Arc::new(Self {
                    port,
                    shared_gateway: true,
                    endpoints,
                    session_timeout,
                    sessions: Arc::new(Mutex::new(HashMap::new())),
                    shutdown_tx: None,
                }));
            }
            match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => {
                    let bound_port = listener
                        .local_addr()
                        .map_err(|err| format!("读取 OAuth 回调端口失败：{err}"))?
                        .port();
                    let sessions = Arc::new(Mutex::new(HashMap::new()));
                    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
                    let sessions_clone = Arc::clone(&sessions);
                    tokio::spawn(async move {
                        loop {
                            tokio::select! {
                                _ = shutdown_rx.changed() => {
                                    if *shutdown_rx.borrow() {
                                        break;
                                    }
                                }
                                accepted = listener.accept() => {
                                    let Ok((mut stream, _)) = accepted else {
                                        continue;
                                    };
                                    let sessions_ref = Arc::clone(&sessions_clone);
                                    tokio::spawn(async move {
                                        let mut buf = [0u8; 8192];
                                        let Ok(Ok(n)) = tokio::time::timeout(
                                            Duration::from_secs(5),
                                            stream.read(&mut buf),
                                        ).await else {
                                            return;
                                        };
                                        if n == 0 {
                                            return;
                                        }
                                        let req_text = String::from_utf8_lossy(&buf[..n]);
                                        let first_line = req_text.lines().next().unwrap_or("");
                                        let mut parts = first_line.split_whitespace();
                                        let _method = parts.next().unwrap_or("");
                                        let target = parts.next().unwrap_or("/");
                                        let (status, html) = dispatch_callback_target(
                                            &sessions_ref,
                                            bound_port,
                                            target,
                                        );
                                        let reason = match status {
                                            200 => "OK",
                                            400 => "Bad Request",
                                            404 => "Not Found",
                                            _ => "Error",
                                        };
                                        let response = format!(
                                            "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                                            html.len()
                                        );
                                        let _ = stream.write_all(response.as_bytes()).await;
                                        let _ = stream.shutdown().await;
                                    });
                                }
                            }
                        }
                    });
                    return Ok(Arc::new(Self {
                        port: bound_port,
                        shared_gateway: false,
                        endpoints,
                        session_timeout,
                        sessions,
                        shutdown_tx: Some(shutdown_tx),
                    }));
                }
                Err(err) => {
                    last_error = err.to_string();
                }
            }
        }
        Err(format!(
            "OAuth 回调端口 1455/1457 被占用（oauth_port_in_use），请先取消正在进行的登录或调整占用端口（{last_error}）"
        ))
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn is_shared_gateway(&self) -> bool {
        self.shared_gateway
    }

    /// 创建独立的并发 OAuth 会话
    pub(crate) fn create_session(&self) -> Result<OAuthSession, String> {
        let (verifier, challenge, state) = create_pkce();
        let redirect_uri = format!("http://localhost:{}/auth/callback", self.port);
        let auth_url = build_auth_url(&redirect_uri, &challenge, &state, &self.endpoints)?;
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| "OAuth 会话表锁已损坏".to_string())?;
            guard.insert(state.clone(), tx);
        }
        Ok(OAuthSession {
            state,
            verifier,
            redirect_uri,
            auth_url,
            receiver: Some(rx),
            sessions: Arc::clone(&self.sessions),
            timeout: self.session_timeout,
        })
    }

    /// 处理完整回调 URL 或相对路径（供 Webview `on_navigation` 和共享网关透传调用）
    pub(crate) fn accept_callback_url(&self, raw: &str) -> Option<(u16, String)> {
        let parsed = if raw.starts_with("http://") || raw.starts_with("https://") {
            Url::parse(raw).ok()?
        } else {
            Url::parse(&format!("http://localhost:{}{raw}", self.port)).ok()?
        };
        if parsed.path() != "/auth/callback" {
            return None;
        }
        let state = parsed
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        if state.is_empty() {
            return None;
        }
        let sender = {
            let mut guard = self.sessions.lock().ok()?;
            guard.remove(&state)
        }?;
        let error = parsed
            .query_pairs()
            .find(|(k, _)| k == "error")
            .map(|(_, v)| v.into_owned());
        let error_desc = parsed
            .query_pairs()
            .find(|(k, _)| k == "error_description")
            .map(|(_, v)| v.into_owned());
        let code = parsed
            .query_pairs()
            .find(|(k, _)| k == "code")
            .map(|(_, v)| v.into_owned());

        if let Some(err) = error {
            let reason = error_desc.unwrap_or(err);
            let _ = sender.send(Err(format!("授权被拒绝：{reason}")));
            return Some((
                200,
                "<!doctype html><meta charset=\"utf-8\"><h2>授权未完成</h2><p>可以关闭此窗口并返回随心百宝查看原因。</p>".to_string(),
            ));
        }
        if let Some(code) = code.filter(|value| !value.trim().is_empty()) {
            let _ = sender.send(Ok(code));
            return Some((
                200,
                "<!doctype html><meta charset=\"utf-8\"><h2>授权成功</h2><p>可以关闭此窗口并返回随心百宝。</p>".to_string(),
            ));
        }
        let _ = sender.send(Err("未收到授权码".to_string()));
        Some((
            200,
            "<!doctype html><meta charset=\"utf-8\"><h2>未收到授权码</h2><p>可以关闭此窗口并返回随心百宝重试。</p>".to_string(),
        ))
    }

    /// 停止本地回调监听并中止所有未完成会话
    pub(crate) fn stop(&self) {
        if let Some(tx) = &self.shutdown_tx {
            let _ = tx.send(true);
        }
        if let Ok(mut guard) = self.sessions.lock() {
            for (_, sender) in guard.drain() {
                let _ = sender.send(Err("OAuth 回调服务已关闭".to_string()));
            }
        }
    }
}

fn dispatch_callback_target(
    sessions: &Arc<Mutex<HashMap<String, oneshot::Sender<Result<String, String>>>>>,
    port: u16,
    target: &str,
) -> (u16, String) {
    let Ok(parsed) = Url::parse(&format!("http://localhost:{port}{target}")) else {
        return (400, "Bad request".to_string());
    };
    if parsed.path() != "/auth/callback" {
        return (404, "Not found".to_string());
    }
    let state = parsed
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    let sender = {
        let Ok(mut guard) = sessions.lock() else {
            return (500, "Internal error".to_string());
        };
        guard.remove(&state)
    };
    let Some(sender) = sender else {
        return (
            400,
            "<!doctype html><meta charset=\"utf-8\"><h2>登录会话已失效，请回到随心百宝重新授权</h2>"
                .to_string(),
        );
    };
    let error = parsed
        .query_pairs()
        .find(|(k, _)| k == "error")
        .map(|(_, v)| v.into_owned());
    let error_desc = parsed
        .query_pairs()
        .find(|(k, _)| k == "error_description")
        .map(|(_, v)| v.into_owned());
    let code = parsed
        .query_pairs()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.into_owned());

    if let Some(err) = error {
        let _ = sender.send(Err(format!("授权被拒绝：{}", error_desc.unwrap_or(err))));
        return (
            200,
            "<!doctype html><meta charset=\"utf-8\"><h2>授权未完成</h2><p>可以关闭此窗口并返回随心百宝查看原因。</p>"
                .to_string(),
        );
    }
    match code.filter(|value| !value.trim().is_empty()) {
        Some(code) => {
            let _ = sender.send(Ok(code));
            (
                200,
                "<!doctype html><meta charset=\"utf-8\"><h2>授权成功</h2><p>可以关闭此窗口并返回随心百宝。</p>"
                    .to_string(),
            )
        }
        None => {
            let _ = sender.send(Err("未收到授权码".to_string()));
            (
                200,
                "<!doctype html><meta charset=\"utf-8\"><h2>未收到授权码</h2><p>可以关闭此窗口并返回随心百宝重试。</p>"
                    .to_string(),
            )
        }
    }
}
