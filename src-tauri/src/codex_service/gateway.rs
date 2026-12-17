//! Codex 服务高并发本地多协议 HTTP API 网关。

use super::identity;
use super::models::*;
use super::protocol::*;
use super::routing::*;
use super::store::*;
use crate::accounts::{
    AccountProfile, ProxySettings, build_probe_client, decrypt_secret, display_err, encrypt_secret,
    load_master_key, load_store, mutate_store, now_string, push_event,
    refresh_auth_json_with_client, routing_anthropic, routing_protocol, should_refresh_access_token,
    summarize_auth,
};
use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use reqwest::blocking::Client;
use reqwest::header::{HeaderName, HeaderValue};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use uuid::Uuid;

const MAX_REQUEST_BODY_BYTES: usize = 32 * 1024 * 1024;
const MAX_ERROR_BODY_BYTES: usize = 512 * 1024;
const MAX_BUFFER_TRANSFORM_BYTES: usize = 64 * 1024 * 1024;
const MAX_UPSTREAM_CLIENTS: usize = 64;
const HTTP2_FAILURE_WINDOW: Duration = Duration::from_secs(60);
const HTTP1_FALLBACK_TTL: Duration = Duration::from_secs(300);
pub(crate) const SSE_KEEPALIVE_FRAME: &[u8] = b": keepalive\n\n";
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const MIN_SSE_IDLE_TIMEOUT_MS: u64 = 15_000;
const MAX_SSE_IDLE_TIMEOUT_MS: u64 = 600_000;
const SSE_PUMP_CHANNEL_CAPACITY: usize = 8;
const CHATGPT_CODEX_RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const CHATGPT_CODEX_COMPACT_URL: &str = "https://chatgpt.com/backend-api/codex/responses/compact";
const DEFAULT_CODEX_ORIGINATOR: &str = "codex_cli_rs";
const TURN_STATE_HEADER: &str = "x-codex-turn-state";
const TURN_METADATA_HEADER: &str = "x-codex-turn-metadata";
const ROUTING_HINT_HEADER: &str = "x-codex-routing-hint";
const LITE_HEADER: &str = "x-openai-internal-codex-responses-lite";
const EXPOSE_HEADERS: &str = "x-request-id, x-oai-request-id, retry-after, location, x-codex-turn-state";

struct GatewayServerHandle {
    bind_host: String,
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

static SERVER_HANDLE: OnceLock<Mutex<Option<GatewayServerHandle>>> = OnceLock::new();
static LAST_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static ACTIVE_CONNECTIONS: AtomicU32 = AtomicU32::new(0);
static RECENT_HEALTH_HYDRATED: AtomicBool = AtomicBool::new(false);

fn server_slot() -> &'static Mutex<Option<GatewayServerHandle>> {
    SERVER_HANDLE.get_or_init(|| Mutex::new(None))
}

fn last_error_slot() -> &'static Mutex<Option<String>> {
    LAST_ERROR.get_or_init(|| Mutex::new(None))
}

pub(crate) fn set_last_error(message: Option<String>) {
    if let Ok(mut guard) = last_error_slot().lock() {
        *guard = message;
    }
}

pub(crate) fn get_last_error() -> Option<String> {
    last_error_slot().lock().ok().and_then(|g| g.clone())
}

pub(crate) fn is_running() -> bool {
    server_slot().lock().ok().is_some_and(|g| g.is_some())
}

pub(crate) fn active_connections() -> u32 {
    ACTIVE_CONNECTIONS.load(Ordering::Relaxed)
}

#[allow(dead_code)]
pub(crate) fn running_port() -> Option<u16> {
    server_slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|h| h.port))
}

pub(crate) fn detect_lan_ip() -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        None
    } else {
        Some(ip.to_string())
    }
}

pub(crate) fn service_base_url(collection: &CodexServiceCollection) -> String {
    format!(
        "http://{}:{}/v1",
        collection.client_base_url_host.as_str(),
        collection.port
    )
}

pub(crate) fn service_lan_base_url(collection: &CodexServiceCollection) -> Option<String> {
    if collection.access_scope != AccessScope::Lan {
        return None;
    }
    detect_lan_ip().map(|ip| format!("http://{}:{}/v1", ip, collection.port))
}

fn stop_handle(slot: &mut Option<GatewayServerHandle>) {
    if let Some(mut handle) = slot.take() {
        handle.stop.store(true, Ordering::Relaxed);
        // 用一次短连接唤醒可能阻塞中的 accept
        let wake_host = if handle.bind_host == "0.0.0.0" {
            "127.0.0.1"
        } else {
            handle.bind_host.as_str()
        };
        let _ = std::net::TcpStream::connect_timeout(
            &format!("{wake_host}:{}", handle.port)
                .parse()
                .unwrap_or_else(|_| std::net::SocketAddr::from(([127, 0, 0, 1], handle.port))),
            Duration::from_millis(120),
        );
        if let Some(join) = handle.thread.take() {
            let _ = join.join();
        }
    }
}

pub(crate) fn start_gateway(app: &AppHandle, collection: &CodexServiceCollection) -> Result<(), String> {
    if RECENT_HEALTH_HYDRATED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_ok()
    {
        let events = load_recent_health_events(app, OVERLOAD_HYDRATE_WINDOW_MS);
        let _ = hydrate_recent_health_events_at(&events, now_ms());
    }
    let bind_host = collection.access_scope.bind_host().to_string();
    let port = collection.port;
    let mut guard = server_slot().lock().map_err(display_err)?;
    if guard
        .as_ref()
        .is_some_and(|h| h.bind_host == bind_host && h.port == port)
    {
        set_last_error(None);
        return Ok(());
    }
    stop_handle(&mut guard);

    let server = Server::http((bind_host.as_str(), port)).map_err(|error| {
        let msg = format!("Codex 服务启动失败（端口 {port}）：{error}");
        set_last_error(Some(msg.clone()));
        msg
    })?;
    let server = Arc::new(server);
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let thread_app = app.clone();
    let thread_server = server.clone();

    let handle = thread::Builder::new()
        .name(format!("codex-service-{port}"))
        .spawn(move || accept_loop(thread_app, thread_server, thread_stop))
        .map_err(|e| format!("无法启动网关监听线程：{e}"))?;

    *guard = Some(GatewayServerHandle {
        bind_host,
        port,
        stop,
        thread: Some(handle),
    });
    set_last_error(None);
    let _ = app.emit("codex-service://updated", ());
    Ok(())
}

pub(crate) fn stop_gateway(app: &AppHandle) -> Result<(), String> {
    let mut guard = server_slot().lock().map_err(display_err)?;
    stop_handle(&mut guard);
    set_last_error(None);
    let _ = app.emit("codex-service://updated", ());
    Ok(())
}

pub(crate) fn restart_gateway(app: &AppHandle, collection: &CodexServiceCollection) -> Result<(), String> {
    stop_gateway(app)?;
    if collection.enabled {
        start_gateway(app, collection)?;
    }
    Ok(())
}

pub(crate) fn allocate_free_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("分配可用随机端口失败：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取随机端口失败：{e}"))?
        .port();
    drop(listener);
    Ok(port)
}

/// 尝试释放被其他进程占用的目标监听端口（绝不终止自身进程）。
pub(crate) fn kill_port_listeners(port: u16) -> Result<u32, String> {
    #[cfg(unix)]
    {
        let self_pid = std::process::id();
        let output = std::process::Command::new("lsof")
            .args(["-nP", "-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
            .output()
            .map_err(|e| format!("查询端口占用进程失败：{e}"))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let mut killed = 0u32;
        for line in text.lines() {
            let Ok(pid) = line.trim().parse::<u32>() else {
                continue;
            };
            if pid == 0 || pid == self_pid {
                continue;
            }
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status();
            killed += 1;
        }
        if killed > 0 {
            thread::sleep(Duration::from_millis(350));
        }
        Ok(killed)
    }
    #[cfg(not(unix))]
    {
        let _ = port;
        Err("当前系统暂不支持自动释放端口".to_string())
    }
}

fn accept_loop(app: AppHandle, server: Arc<Server>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        match server.recv_timeout(Duration::from_millis(300)) {
            Ok(Some(request)) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let req_app = app.clone();
                let _ = thread::Builder::new()
                    .name("codex-svc-req".to_string())
                    .spawn(move || {
                        ACTIVE_CONNECTIONS.fetch_add(1, Ordering::Relaxed);
                        handle_http_request(req_app, request);
                        ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::Relaxed);
                    });
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientProtocol {
    Responses,
    ResponsesCompact,
    ChatCompletions,
    AnthropicMessages,
    ImageGeneration,
    ImageEdit,
}

impl ClientProtocol {
    fn as_str(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::ResponsesCompact => "responses_compact",
            Self::ChatCompletions => "chat_completions",
            Self::AnthropicMessages => "anthropic_messages",
            Self::ImageGeneration => "image_generation",
            Self::ImageEdit => "image_edit",
        }
    }

    fn request_kind(self) -> RequestKind {
        match self {
            Self::ImageGeneration => RequestKind::ImageGeneration,
            Self::ImageEdit => RequestKind::ImageEdit,
            _ => RequestKind::Text,
        }
    }
}

fn request_headers_list(request: &Request) -> Vec<(String, String)> {
    request
        .headers()
        .iter()
        .map(|h| {
            (
                h.field.as_str().to_string().to_ascii_lowercase(),
                h.value.as_str().to_string(),
            )
        })
        .collect()
}

fn header_first<'a>(headers: &'a [(String, String)], name_lower: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name_lower))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

fn header_all<'a>(headers: &'a [(String, String)], name_lower: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name_lower))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
        .collect()
}

fn connection_scoped_headers(headers: &[(String, String)]) -> HashSet<String> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, v)| v.split(','))
        .map(|field| field.trim().to_ascii_lowercase())
        .filter(|field| !field.is_empty())
        .collect()
}

/// 判断下游客户端请求头是否应透传至上游（与 cockpit-tools `outbound_headers` 口径对齐）。
/// 保留 `x-codex-turn-state`、`session-id`、`thread-id`、`x-client-request-id`、`x-codex-window-id`、
/// `x-codex-turn-metadata`、`x-codex-beta-features`、`x-codex-installation-id`、`originator`、`user-agent` 等所有会话与缓存粘性路由头。
pub(crate) fn should_forward_request_header(
    name_lower: &str,
    connection_scoped: &HashSet<String>,
) -> bool {
    if name_lower.is_empty()
        || name_lower.starts_with("x-wishbox-")
        || connection_scoped.contains(name_lower)
    {
        return false;
    }
    !matches!(
        name_lower,
        "chatgpt-account-id"
            | "x-api-key"
            | "x-goog-api-key"
            | "host"
            | "authorization"
            | "cookie"
            | "content-length"
            | "content-type"
            | "content-encoding"
            | "accept"
            | "accept-encoding"
            | "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "expect"
            | "sec-websocket-key"
            | "sec-websocket-version"
            | "sec-websocket-extensions"
            | "sec-websocket-protocol"
            // 入口代理元数据不应带入新的上游连接
            | "forwarded"
            | "x-forwarded-for"
            | "x-forwarded-host"
            | "x-forwarded-proto"
            | "x-forwarded-port"
            | "x-forwarded-server"
            | "x-real-ip"
            | "true-client-ip"
            | "cf-connecting-ip"
            | "cf-connecting-ipv6"
            | "cf-pseudo-ipv4"
            | "cf-ipcountry"
            | "cf-ray"
            | "cf-visitor"
            | "cf-warp-tag-id"
            | "cf-worker"
            | "cf-ew-via"
            | "cdn-loop"
    )
}

/// 判断上游 HTTP 响应头是否应透传回客户端（与 cockpit-tools `downstream_response` 口径对齐）。
/// 关键：保留 `x-codex-turn-state`、`x-request-id`、`x-oai-request-id`、`retry-after`、`x-models-etag` 等。
pub(crate) fn should_forward_response_header(
    name_lower: &str,
    connection_scoped: &HashSet<String>,
) -> bool {
    if name_lower.is_empty()
        || name_lower.starts_with("x-wishbox-")
        || connection_scoped.contains(name_lower)
        || [
            "x-litellm-",
            "helicone-",
            "x-portkey-",
            "cf-aig-",
            "x-kong-",
            "x-bt-",
        ]
        .iter()
        .any(|prefix| name_lower.starts_with(prefix))
    {
        return false;
    }
    !matches!(
        name_lower,
        "content-length"
            | "content-encoding"
            | "content-type"
            | "transfer-encoding"
            | "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "set-cookie"
            | "upgrade"
            | "date"
            | "server"
            | "access-control-allow-origin"
            | "access-control-allow-methods"
            | "access-control-allow-headers"
            | "access-control-allow-credentials"
            | "access-control-expose-headers"
            | "access-control-max-age"
            | "x-cpa-trace-id"
    )
}

/// 将上游 `reqwest::header::HeaderMap` 中允许透传的响应头转换为 `tiny_http::Header`。
pub(crate) fn collect_downstream_response_headers(
    upstream_headers: &reqwest::header::HeaderMap,
) -> Vec<Header> {
    let connection_scoped: HashSet<String> = upstream_headers
        .get_all(reqwest::header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = Vec::new();
    for (name, value) in upstream_headers {
        let lower = name.as_str().to_ascii_lowercase();
        if !should_forward_response_header(&lower, &connection_scoped) {
            continue;
        }
        if let Ok(header) = Header::from_bytes(name.as_str().as_bytes(), value.as_bytes()) {
            out.push(header);
        }
    }
    out
}

/// 解压入站请求体（支持 Codex 客户端常用的 `zstd` 压缩，并严格限制解压后体积防炸弹）。
pub(crate) fn decode_inbound_request_body(
    raw_body: &[u8],
    headers: &[(String, String)],
    max_bytes: usize,
) -> Result<Vec<u8>, (u16, String)> {
    let encodings: Vec<String> = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("content-encoding"))
        .flat_map(|(_, v)| v.split(','))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "identity")
        .collect();
    if encodings.is_empty() {
        return Ok(raw_body.to_vec());
    }
    let mut current = raw_body.to_vec();
    for encoding in encodings.iter().rev() {
        match encoding.as_str() {
            "zstd" => {
                let decoder = zstd::stream::read::Decoder::new(Cursor::new(current.as_slice()))
                    .map_err(|e| (400, format!("zstd 请求体解压初始化失败：{e}")))?;
                let mut decoded = Vec::new();
                decoder
                    .take((max_bytes as u64).saturating_add(1))
                    .read_to_end(&mut decoded)
                    .map_err(|e| (400, format!("zstd 请求体解压失败：{e}")))?;
                if decoded.len() > max_bytes {
                    return Err((413, "解压后的请求体超过最大限制（32MB）".to_string()));
                }
                current = decoded;
            }
            other => {
                return Err((
                    415,
                    format!("不支持的请求体压缩格式：{other}（当前支持 identity、zstd）"),
                ));
            }
        }
    }
    Ok(current)
}

fn extract_client_api_key(headers: &[(String, String)], url: &str) -> Option<String> {
    if let Some(auth) = header_first(headers, "authorization") {
        if let Some(rest) = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
        {
            let token = rest.trim();
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    if let Some(key) = header_first(headers, "x-api-key") {
        return Some(key.to_string());
    }
    if let Some(key) = header_first(headers, "x-goog-api-key") {
        return Some(key.to_string());
    }
    if let Some((_, query)) = url.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && (k == "key" || k == "api_key")
                && !v.trim().is_empty()
            {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn authenticate_key<'a>(
    collection: &'a CodexServiceCollection,
    token: Option<&str>,
) -> Result<&'a ServiceApiKey, (u16, String)> {
    let Some(token) = token.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err((401, "缺少 API Key（请通过 Authorization: Bearer 或 x-api-key 传入）".to_string()));
    };
    let Some(found) = collection.api_keys.iter().find(|item| item.key == token) else {
        return Err((401, "无效的 API Key".to_string()));
    };
    if !found.enabled {
        return Err((403, format!("API Key「{}」已被禁用", found.label)));
    }
    if let Some(limit) = found.token_limit
        && limit > 0
        && found.token_used >= limit
    {
        return Err((
            429,
            format!(
                "API Key「{}」已达到 Token 上限（{} / {}）",
                found.label, found.token_used, limit
            ),
        ));
    }
    Ok(found)
}

fn cors_headers(requested_headers: Option<&str>) -> Vec<Header> {
    let allow_headers = requested_headers
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.chars().any(char::is_control))
        .unwrap_or("*");
    let pairs = [
        ("Access-Control-Allow-Origin", "*"),
        ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
        ("Access-Control-Allow-Headers", allow_headers),
        ("Access-Control-Expose-Headers", EXPOSE_HEADERS),
    ];
    pairs
        .iter()
        .filter_map(|(k, v)| Header::from_bytes(k.as_bytes(), v.as_bytes()).ok())
        .collect()
}

fn respond_json(request: Request, status: u16, value: &Value) {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut headers = cors_headers(None);
    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], &b"application/json; charset=utf-8"[..]) {
        headers.push(h);
    }
    let response = Response::new(
        StatusCode(status),
        headers,
        Cursor::new(body),
        None,
        None,
    );
    let _ = request.respond(response);
}

fn respond_error_json(request: Request, status: u16, protocol: Option<ClientProtocol>, message: &str) {
    let payload = if protocol == Some(ClientProtocol::AnthropicMessages) {
        json!({
            "type": "error",
            "error": {
                "type": if status == 401 { "authentication_error" } else if status == 429 { "rate_limit_error" } else { "api_error" },
                "message": message
            }
        })
    } else {
        json!({
            "error": {
                "message": message,
                "type": if status == 401 { "authentication_error" } else if status == 429 { "rate_limit_error" } else { "server_error" },
                "code": status
            }
        })
    };
    respond_json(request, status, &payload);
}

fn handle_http_request(app: AppHandle, mut request: Request) {
    let started = Instant::now();
    let method = request.method().clone();
    let full_url = request.url().to_string();
    let path = full_url.split('?').next().unwrap_or(&full_url).trim_end_matches('/').to_string();
    let path = if path.is_empty() { "/".to_string() } else { path };
    let headers = request_headers_list(&request);
    let peer_ip = request
        .remote_addr()
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());

    if method == Method::Options {
        let req_headers = header_first(&headers, "access-control-request-headers");
        let response = Response::new(
            StatusCode(204),
            cors_headers(req_headers),
            Cursor::new(Vec::new()),
            None,
            None,
        );
        let _ = request.respond(response);
        return;
    }

    // 共享 1455 端口时，优先透传自动登录的 OAuth 回调请求，不中断在线 API 服务
    if method == Method::Get && path == "/auth/callback" {
        if let Some((status, html)) =
            crate::accounts::auto_login::handle_gateway_oauth_callback(&full_url)
        {
            let mut response = Response::from_string(html).with_status_code(StatusCode(status));
            if let Ok(header) = Header::from_bytes("Content-Type", "text/html; charset=utf-8") {
                response = response.with_header(header);
            }
            let _ = request.respond(response);
            return;
        }
    }

    let Ok(collection) = load_collection(&app) else {
        respond_error_json(request, 500, None, "无法读取 Codex 服务配置");
        return;
    };

    // 健康检查无需鉴权
    if method == Method::Get && (path == "/health" || path == "/v1/health") {
        let store = load_store(&app).ok();
        let profiles = store.as_ref().map(|s| s.profiles.as_slice()).unwrap_or(&[]);
        let overview = compute_pool_quota_overview(&collection, profiles);
        respond_json(
            request,
            200,
            &json!({
                "status": "ok",
                "service": "wishbox-codex-service",
                "port": collection.port,
                "activeConnections": active_connections(),
                "totalAccounts": overview.total_accounts,
                "availableAccounts": overview.available_accounts,
                "fiveHourRemainingPercent": overview.five_hour_remaining_percent,
                "weeklyRemainingPercent": overview.weekly_remaining_percent
            }),
        );
        return;
    }

    // 内部实时额度聚合接口（供本机状态胶囊与健康探针调用）
    if method == Method::Get && path == "/__codex_service/quota" {
        let store = load_store(&app).ok();
        let profiles = store.as_ref().map(|s| s.profiles.as_slice()).unwrap_or(&[]);
        let overview = compute_pool_quota_overview(&collection, profiles);
        respond_json(request, 200, &serde_json::to_value(&overview).unwrap_or_else(|_| json!({})));
        return;
    }

    // 模型列表接口（支持 OpenAI / Gemini / Ollama，兼容带或不带 Key）
    if method == Method::Get && matches!(path.as_str(), "/v1/models" | "/models" | "/v1beta/models" | "/api/tags") {
        let token = extract_client_api_key(&headers, &full_url);
        let matched_key = match token.as_deref() {
            Some(tok) => match authenticate_key(&collection, Some(tok)) {
                Ok(key) => Some(key),
                Err((status, msg)) => {
                    respond_error_json(request, status, None, &msg);
                    return;
                }
            },
            None => None,
        };
        let store = load_store(&app).ok();
        let profiles = store.as_ref().map(|s| s.profiles.as_slice()).unwrap_or(&[]);
        let models = effective_model_catalog(
            &collection,
            profiles,
            &super::model_catalog::read(&app),
            matched_key,
        );
        let payload = match path.as_str() {
            "/v1beta/models" => build_gemini_models_json(&models),
            "/api/tags" => build_ollama_tags_json(&models),
            _ => build_openai_models_json(&models),
        };
        respond_json(request, 200, &payload);
        return;
    }

    // 推断客户端协议
    let client_protocol = if method == Method::Post {
        match path.as_str() {
            "/v1/responses" | "/responses" | "/backend-api/codex/responses" => {
                Some(ClientProtocol::Responses)
            }
            "/v1/responses/compact"
            | "/responses/compact"
            | "/backend-api/codex/responses/compact" => Some(ClientProtocol::ResponsesCompact),
            "/v1/chat/completions" | "/chat/completions" => Some(ClientProtocol::ChatCompletions),
            "/v1/messages" => Some(ClientProtocol::AnthropicMessages),
            "/v1/images/generations" => Some(ClientProtocol::ImageGeneration),
            "/v1/images/edits" => Some(ClientProtocol::ImageEdit),
            _ => None,
        }
    } else {
        None
    };

    let Some(client_protocol) = client_protocol else {
        respond_error_json(request, 404, None, &format!("未找到接口路径：{path}"));
        return;
    };

    // 鉴权
    let token = extract_client_api_key(&headers, &full_url);
    let api_key = match authenticate_key(&collection, token.as_deref()) {
        Ok(k) => k.clone(),
        Err((status, msg)) => {
            respond_error_json(request, status, Some(client_protocol), &msg);
            return;
        }
    };

    // 读取请求体
    let mut raw_body = Vec::new();
    let read_result = request
        .as_reader()
        .take(MAX_REQUEST_BODY_BYTES as u64 + 1)
        .read_to_end(&mut raw_body);
    if let Err(err) = read_result {
        respond_error_json(request, 400, Some(client_protocol), &format!("读取请求体失败：{err}"));
        return;
    }
    if raw_body.len() > MAX_REQUEST_BODY_BYTES {
        respond_error_json(request, 413, Some(client_protocol), "请求体超过最大限制（32MB）");
        return;
    }

    let raw_body = if client_protocol == ClientProtocol::ImageEdit {
        raw_body
    } else {
        match decode_inbound_request_body(&raw_body, &headers, MAX_REQUEST_BODY_BYTES) {
            Ok(decoded) => decoded,
            Err((status, message)) => {
                respond_error_json(request, status, Some(client_protocol), &message);
                return;
            }
        }
    };

    // 每次入站 HTTP 请求始终生成全局唯一 request_id；
    // Codex 等客户端会在整个会话的多轮请求中复用 x-client-request-id，
    // 因此仅将其另存为 client_request_id 供排障关联，同时保持向上游透传原始请求头不变。
    let client_request_id = header_first(&headers, "x-client-request-id").map(ToString::to_string);
    let request_id = format!("req_{}", Uuid::new_v4().simple());

    match handle_proxy_request(
        app.clone(),
        &collection,
        &api_key,
        client_protocol,
        &headers,
        &raw_body,
        &request_id,
        client_request_id.as_deref(),
        &peer_ip,
        started,
    ) {
        Ok(response) => {
            stream_chunked_response_flushed(request, response);
        }
        Err(failure) => {
            let status = failure.status;
            let response_message = failure.message.clone();
            let record = build_proxy_failure_log_record(
                now_ms(),
                request_id,
                client_request_id,
                &api_key,
                client_protocol,
                peer_ip,
                started.elapsed().as_millis() as u64,
                collection.request_payload_logging,
                &raw_body,
                failure,
            );
            let _ = insert_request_log(&app, record, collection.log_retention_days);
            let _ = app.emit("codex-service://updated", ());
            respond_error_json(request, status, Some(client_protocol), &response_message);
        }
    }
}

pub(crate) struct ProxyFailure {
    pub(crate) status: u16,
    pub(crate) category: String,
    pub(crate) message: String,
    pub(crate) account_id: String,
    pub(crate) account_alias: String,
    pub(crate) account_email: String,
    pub(crate) requested_model: String,
    pub(crate) upstream_model: String,
    pub(crate) session_id: Option<String>,
    pub(crate) thread_id: Option<String>,
    pub(crate) attempts_json: Option<String>,
}

/// 将代理前/调度期失败转换为持久化请求日志记录；`request_payload` 与 `response_payload` 均严格遵守 `request_payload_logging` 开关。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_proxy_failure_log_record(
    timestamp: i64,
    request_id: String,
    client_request_id: Option<String>,
    api_key: &ServiceApiKey,
    client_protocol: ClientProtocol,
    peer_ip: String,
    latency_ms: u64,
    request_payload_logging: bool,
    raw_body: &[u8],
    failure: ProxyFailure,
) -> NewRequestLogRecord {
    let ProxyFailure {
        status,
        category,
        message,
        account_id,
        account_alias,
        account_email,
        requested_model,
        upstream_model,
        session_id,
        thread_id,
        attempts_json,
    } = failure;
    NewRequestLogRecord {
        timestamp,
        request_id,
        account_id,
        account_alias,
        account_email,
        api_key_id: api_key.id.clone(),
        api_key_label: api_key.label.clone(),
        client_protocol: client_protocol.as_str().to_string(),
        upstream_protocol: "unknown".to_string(),
        model_id: requested_model.clone(),
        requested_model,
        upstream_model,
        request_kind: client_protocol.request_kind(),
        reasoning_effort: None,
        success: false,
        http_status: Some(status),
        error_category: category,
        error_message: message.clone(),
        latency_ms,
        first_response_ms: None,
        output_generation_ms: None,
        input_tokens: 0,
        output_tokens: 0,
        total_tokens: 0,
        cached_tokens: 0,
        reasoning_tokens: 0,
        estimated_cost_usd: 0.0,
        session_id,
        thread_id,
        peer_ip,
        fallback_note: None,
        client_request_id,
        request_payload: request_payload_logging
            .then(|| String::from_utf8_lossy(raw_body).into_owned()),
        response_payload: request_payload_logging.then_some(message),
        attempts_json,
    }
}

/// 从入站请求头与请求体中提取的会话/线程/缓存键/粘性路由令牌。
/// `raw_*` 与 `prompt_cache_key` 严格保留客户端原始大小写供上游透传；`session_id` / `thread_id` 供本地亲和与日志检索。
#[derive(Debug, Clone, Default)]
pub(crate) struct RequestIdentities {
    pub(crate) raw_session_id: Option<String>,
    pub(crate) raw_thread_id: Option<String>,
    pub(crate) prompt_cache_key: Option<String>,
    pub(crate) claude_cache_scope: Option<String>,
    pub(crate) chat_cache_scope: Option<String>,
    pub(crate) incoming_turn_states: Vec<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) thread_id: Option<String>,
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .map(ToString::to_string)
}

fn cache_digest(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn extract_claude_cache_scope(headers: &[(String, String)], body: &Value) -> Option<String> {
    let stable_id = |value: &str| -> Option<String> {
        let trimmed = value.trim();
        (!trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control))
            .then(|| trimmed.to_string())
    };
    let metadata_user = body
        .pointer("/metadata/user_id")
        .and_then(Value::as_str)
        .filter(|value| value.len() <= 4096)
        .unwrap_or_default();
    let structured = metadata_user
        .starts_with('{')
        .then(|| serde_json::from_str::<Value>(metadata_user).ok())
        .flatten();
    let session = header_first(headers, "x-claude-code-session-id")
        .and_then(stable_id)
        .or_else(|| {
            structured
                .as_ref()?
                .get("session_id")?
                .as_str()
                .and_then(stable_id)
        })
        .or_else(|| {
            let (_, suffix) = metadata_user.rsplit_once("_session_")?;
            stable_id(suffix)
                .filter(|v| v.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        })?;
    let agent = header_first(headers, "x-claude-code-agent-id")
        .and_then(stable_id)
        .unwrap_or_else(|| "main".to_string());
    Some(cache_digest(&[&session, &agent]))
}

pub(crate) fn extract_request_identities(
    headers: &[(String, String)],
    json_body: &Value,
) -> RequestIdentities {
    let flat = json_body.get("client_metadata");
    let body_turn_meta = flat
        .and_then(|m| m.get(TURN_METADATA_HEADER))
        .and_then(Value::as_str)
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(Value::is_object);
    let header_turn_meta = header_first(headers, TURN_METADATA_HEADER)
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(Value::is_object);
    let canonical = body_turn_meta.as_ref().or(header_turn_meta.as_ref());

    let raw_session_id = non_empty_str(canonical.and_then(|v| v.get("session_id")))
        .or_else(|| non_empty_str(flat.and_then(|v| v.get("session_id"))))
        .or_else(|| header_first(headers, "session-id").map(ToString::to_string))
        .or_else(|| header_first(headers, "session_id").map(ToString::to_string))
        .or_else(|| header_first(headers, "x-session-id").map(ToString::to_string));

    let prompt_cache_key = non_empty_str(json_body.get("prompt_cache_key"))
        .or_else(|| non_empty_str(canonical.and_then(|v| v.get("prompt_cache_key"))));

    let raw_thread_id = non_empty_str(canonical.and_then(|v| v.get("thread_id")))
        .or_else(|| non_empty_str(flat.and_then(|v| v.get("thread_id"))))
        .or_else(|| header_first(headers, "thread-id").map(ToString::to_string))
        .or_else(|| header_first(headers, "x-codex-thread-id").map(ToString::to_string))
        .or_else(|| header_first(headers, "conversation_id").map(ToString::to_string))
        .or_else(|| header_first(headers, "x-conversation-id").map(ToString::to_string))
        // 注意：Codex 客户端通常在整个会话周期内复用同一个 `x-client-request-id`，
        // 此处仅作为 `raw_thread_id` 的低优先级兜底以兼容会话粘性与上游 KV 缓存命中；
        // 风险：若第三方客户端将其作为逐请求随机 ID，则回退结果无法跨轮聚合会话，
        // 且无论何种客户端均不得复用该头作为日志唯一 `request_id`。
        .or_else(|| header_first(headers, "x-client-request-id").map(ToString::to_string))
        .or_else(|| prompt_cache_key.clone())
        .or_else(|| non_empty_str(json_body.get("conversation_id")))
        .or_else(|| non_empty_str(json_body.get("thread_id")));

    let claude_cache_scope = extract_claude_cache_scope(headers, json_body);
    let chat_cache_scope = raw_session_id
        .clone()
        .or_else(|| raw_thread_id.clone())
        .or_else(|| non_empty_str(json_body.pointer("/metadata/user_id")))
        .or_else(|| non_empty_str(json_body.get("user")));

    let mut incoming_turn_states = Vec::new();
    let mut push_turn_state = |candidate: Option<String>| {
        if let Some(tok) = candidate
            && !incoming_turn_states.iter().any(|existing| existing == &tok)
        {
            incoming_turn_states.push(tok);
        }
    };
    for value in header_all(headers, TURN_STATE_HEADER) {
        if !value.chars().any(char::is_control) {
            push_turn_state(Some(value.to_string()));
        }
    }
    push_turn_state(non_empty_str(flat.and_then(|v| v.get(TURN_STATE_HEADER))));
    push_turn_state(non_empty_str(
        body_turn_meta.as_ref().and_then(|v| v.get(TURN_STATE_HEADER)),
    ));
    push_turn_state(non_empty_str(
        header_turn_meta
            .as_ref()
            .and_then(|v| v.get(TURN_STATE_HEADER)),
    ));

    let thread_id = raw_thread_id
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let session_id = raw_session_id
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            claude_cache_scope
                .as_deref()
                .map(|s| format!("cc_{}", &s[..s.len().min(24)]))
        })
        .or_else(|| {
            prompt_cache_key
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        })
        // 未显式携带 session_id / claude_cache_scope / prompt_cache_key 时，
        // 回退至 thread_id（可能源自 `x-client-request-id` 的会话级标识）以维持 Codex 会话亲和路由；
        // 若客户端每轮发送不同 `x-client-request-id`，该回退会退化为单次请求键，不会影响正确性但会降低亲和复用。
        .or_else(|| thread_id.clone())
        .or_else(|| {
            non_empty_str(json_body.pointer("/metadata/user_id"))
                .or_else(|| non_empty_str(json_body.get("user")))
                .map(|u| format!("u_{}", &cache_digest(&[&u])[..16]))
        });

    RequestIdentities {
        raw_session_id,
        raw_thread_id,
        prompt_cache_key,
        claude_cache_scope,
        chat_cache_scope,
        incoming_turn_states,
        session_id,
        thread_id,
    }
}

/// 跨账号故障转移或切换账号时，剥离旧账号签发的 `x-codex-turn-state` 及跨号状态锚点
/// （`previous_response_id`、`parent_response_id`、`conversation`、`conversation_id`）。
pub(crate) fn strip_turn_state_from_headers_and_body(
    headers: &mut Vec<(String, String)>,
    body: &mut Value,
) {
    identity::strip_cross_account_state_anchors(headers, body);
}

const GPT_SIGNATURE_MAX_BYTES: usize = 32 * 1024 * 1024;
const GPT_RAW_B64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);
const GPT_PADDED_B64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
);

/// 校验 OpenAI Responses `reasoning.encrypted_content` 是否符合 Fernet 密文传输格式（对齐 cockpit-tools `codex_cpa_wire.rs`）。
pub(crate) fn is_valid_gpt_encrypted_reasoning(raw: &str) -> bool {
    let raw = raw.trim();
    if raw.len() > GPT_SIGNATURE_MAX_BYTES
        || !raw.starts_with("gAAAA")
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'='))
    {
        return false;
    }
    let Ok(decoded) = GPT_RAW_B64.decode(raw).or_else(|_| GPT_PADDED_B64.decode(raw)) else {
        return false;
    };
    decoded.len() >= 73 && decoded[0] == 0x80 && (decoded.len() - 57) % 16 == 0
}

/// 官方 ChatGPT Codex OAuth `reasoning` 历史项清洗（对齐 cockpit-tools `codex_cpa_wire.rs`）：
/// 1. 保留缺失、`null` 或空数组 `[]` 的 `content` 原样不变；非空 `content` 迁移 `reasoning_text` 到 `summary` 后置为 `[]`；
/// 2. 校验 `encrypted_content` 的 Fernet 格式，非法时剔除并在 `store=false` 时移除孤儿 `id`。
pub(crate) fn sanitize_codex_oauth_reasoning(body: &mut Value) {
    let strip_orphan_ids = body.get("store").and_then(Value::as_bool) != Some(true);
    let Some(items) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items {
        if item.get("type").and_then(Value::as_str).map(str::trim) != Some("reasoning") {
            continue;
        }
        if let Some(parts) = item
            .get("content")
            .and_then(Value::as_array)
            .filter(|parts| !parts.is_empty())
        {
            let needs_summary = item.get("summary").is_none_or(|summary| {
                summary.is_null() || summary.as_array().is_some_and(Vec::is_empty)
            });
            let migrated_summary = if needs_summary {
                parts
                    .iter()
                    .filter(|part| {
                        part.get("type").and_then(Value::as_str).map(str::trim)
                            == Some("reasoning_text")
                    })
                    .filter_map(|part| {
                        let text = match part.get("text") {
                            Some(Value::String(s)) => s.clone(),
                            Some(Value::Null) | None => String::new(),
                            Some(other) => other.to_string(),
                        };
                        (!text.is_empty()).then(|| json!({ "type": "summary_text", "text": text }))
                    })
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            if let Some(obj) = item.as_object_mut() {
                if !migrated_summary.is_empty() {
                    obj.insert("summary".to_string(), Value::Array(migrated_summary));
                }
                obj.insert("content".to_string(), json!([]));
            }
        }
        if let Some(cipher_val) = item.get("encrypted_content") {
            let valid = cipher_val
                .as_str()
                .is_some_and(|raw| raw == raw.trim() && is_valid_gpt_encrypted_reasoning(raw));
            if !valid
                && let Some(obj) = item.as_object_mut()
            {
                obj.remove("encrypted_content");
                if strip_orphan_ids {
                    obj.remove("id");
                }
            }
        }
    }
}

/// 规范化发往 ChatGPT Codex 后端的 `input` 超长 `id` 与 `call_id`（<= 64 字符，对齐 cockpit-tools `codex_cpa_wire_ids.rs`）。
fn sanitize_codex_input_ids(body: &mut Value) {
    const LIMIT: usize = 64;
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    let mut used_ids: HashSet<String> = input
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect();
    let mut short_ids: HashMap<String, String> = HashMap::new();
    input.retain_mut(|item| {
        if item.get("type").and_then(Value::as_str) == Some("reasoning")
            && item
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.chars().count() > LIMIT)
            && item
                .get("encrypted_content")
                .and_then(Value::as_str)
                .is_some_and(|c| !c.is_empty())
        {
            return false;
        }
        if let Some(orig) = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| id.chars().count() > LIMIT)
            .map(ToString::to_string)
        {
            let replacement = short_ids
                .entry(orig.clone())
                .or_insert_with(|| {
                    let mut attempt = 0usize;
                    loop {
                        let seed = if attempt == 0 {
                            orig.clone()
                        } else {
                            format!("{orig}\0{attempt}")
                        };
                        let digest = Sha256::digest(seed.as_bytes());
                        let suffix: String = digest[..8]
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect();
                        let prefix: String = orig
                            .chars()
                            .take(LIMIT - 17)
                            .map(|ch| {
                                if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
                                    ch
                                } else {
                                    '_'
                                }
                            })
                            .collect();
                        let candidate = format!("{prefix}_{suffix}");
                        if used_ids.insert(candidate.clone()) {
                            break candidate;
                        }
                        attempt += 1;
                    }
                })
                .clone();
            item["id"] = Value::String(replacement);
        }
        true
    });

    let mut used_calls: HashSet<String> = input
        .iter()
        .filter_map(|item| item.get("call_id").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect();
    let mut call_map: HashMap<String, String> = HashMap::new();
    for item in input.iter() {
        if !matches!(
            item.get("type").and_then(Value::as_str),
            Some("function_call" | "custom_tool_call")
        ) {
            continue;
        }
        let Some(orig) = item
            .get("call_id")
            .and_then(Value::as_str)
            .filter(|id| id.len() > LIMIT)
        else {
            continue;
        };
        if call_map.contains_key(orig) {
            continue;
        }
        let mut attempt = 0usize;
        loop {
            let seed = if attempt == 0 {
                orig.to_string()
            } else {
                format!("{orig}_{attempt}")
            };
            let digest = Sha256::digest(seed.as_bytes());
            let suffix: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
            let mut end = 47.min(orig.len());
            while !orig.is_char_boundary(end) {
                end -= 1;
            }
            let candidate = format!("{}_{suffix}", &orig[..end]);
            if used_calls.insert(candidate.clone()) {
                call_map.insert(orig.to_string(), candidate);
                break;
            }
            attempt += 1;
        }
    }
    if !call_map.is_empty() {
        for item in input.iter_mut() {
            if matches!(
                item.get("type").and_then(Value::as_str),
                Some(
                    "function_call"
                        | "custom_tool_call"
                        | "function_call_output"
                        | "custom_tool_call_output"
                )
            ) && let Some(short) = item
                .get("call_id")
                .and_then(Value::as_str)
                .and_then(|id| call_map.get(id))
            {
                item["call_id"] = Value::String(short.clone());
            }
        }
    }
}

/// 检测请求体 `client_metadata` 是否开启 Responses-Lite 协议（对齐 cockpit-tools `codex_protocol::responses_lite_metadata_enabled`）。
fn responses_lite_metadata_enabled(body: &Value) -> bool {
    body.pointer("/client_metadata/ws_request_header_x_openai_internal_codex_responses_lite")
        .is_some_and(|value| {
            value == &Value::Bool(true)
                || value
                    .as_str()
                    .is_some_and(|text| text.trim().eq_ignore_ascii_case("true"))
        })
}

fn responses_lite_tool_supported(tool: &Value) -> bool {
    match tool["type"].as_str().unwrap_or("").trim() {
        "function" | "custom" | "namespace" => true,
        "tool_search" => tool["execution"]
            .as_str()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("client")),
        _ => false,
    }
}

fn filter_responses_lite_tool_array(object: &mut Value, key: &str) {
    let should_remove = if let Some(items) = object.get_mut(key).and_then(Value::as_array_mut) {
        items.retain(responses_lite_tool_supported);
        items.is_empty()
    } else {
        false
    };
    if should_remove && let Some(map) = object.as_object_mut() {
        map.remove(key);
    }
}

fn filter_responses_lite_tool_choice(choice: &mut Value) -> bool {
    if let Some(choice_name) = choice.as_str() {
        return matches!(
            choice_name.trim().to_ascii_lowercase().as_str(),
            "auto" | "none" | "required"
        );
    }
    if !choice.is_object() {
        return false;
    }
    match choice["type"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "function" | "custom" | "namespace" => true,
        "tool_search" => responses_lite_tool_supported(choice),
        "allowed_tools" => {
            filter_responses_lite_tool_array(choice, "tools");
            filter_responses_lite_tool_array(choice, "allowed_tools");
            if let Some(nested) = choice
                .get_mut("allowed_tools")
                .filter(|value| value.is_object())
            {
                filter_responses_lite_tool_array(nested, "tools");
            }
            choice
                .get("tools")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty())
                || choice
                    .get("allowed_tools")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
                || choice
                    .pointer("/allowed_tools/tools")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
        }
        _ => false,
    }
}

fn responses_lite_is_additional_tools(item: &Value) -> bool {
    item["type"]
        .as_str()
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("additional_tools"))
}

/// 过滤 Responses-Lite 路由不支持的托管工具与 `tool_choice`（对齐 cockpit-tools `codex_wire_lite::filter`）。
fn filter_responses_lite_tools(object: &mut Value) {
    if let Some(input) = object.get_mut("input").and_then(Value::as_array_mut) {
        for item in input
            .iter_mut()
            .filter(|item| responses_lite_is_additional_tools(item))
        {
            filter_responses_lite_tools(item);
        }
        input.retain(|item| {
            !responses_lite_is_additional_tools(item)
                || item
                    .get("tools")
                    .and_then(Value::as_array)
                    .is_some_and(|tools| !tools.is_empty())
        });
    }
    if let Some(response) = object.get_mut("response").filter(|value| value.is_object()) {
        filter_responses_lite_tools(response);
    }
    filter_responses_lite_tool_array(object, "tools");
    let remove_choice = object
        .get_mut("tool_choice")
        .is_some_and(|choice| !filter_responses_lite_tool_choice(choice));
    if remove_choice && let Some(map) = object.as_object_mut() {
        map.remove("tool_choice");
    }
}

fn responses_lite_is_image_tool(tool: &Value) -> bool {
    let eq = |value: &Value, expected: &str| {
        value
            .as_str()
            .is_some_and(|text| text.trim().eq_ignore_ascii_case(expected))
    };
    if eq(tool, "image_generation")
        || eq(tool, "image_gen.imagegen")
        || eq(&tool["type"], "image_generation")
        || (eq(&tool["type"], "tool") && eq(&tool["name"], "image_generation"))
        || eq(&tool["name"], "image_gen.imagegen")
        || tool
            .pointer("/function/name")
            .is_some_and(|name| eq(name, "image_gen.imagegen"))
    {
        return true;
    }
    (eq(&tool["name"], "image_gen") || eq(&tool["namespace"], "image_gen"))
        && tool["tools"].as_array().is_some_and(|tools| {
            tools.iter().any(|entry| {
                eq(&entry["name"], "imagegen")
                    || entry
                        .pointer("/function/name")
                        .is_some_and(|name| eq(name, "imagegen"))
            })
        })
}

fn responses_lite_uses_image(object: &Value) -> bool {
    object["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(responses_lite_is_image_tool))
        || object
            .get("tool_choice")
            .is_some_and(responses_lite_is_image_tool)
        || object["input"].as_array().is_some_and(|input| {
            input
                .iter()
                .filter(|item| responses_lite_is_additional_tools(item))
                .any(responses_lite_uses_image)
        })
        || object
            .get("response")
            .filter(|value| value.is_object())
            .is_some_and(responses_lite_uses_image)
}

/// 规范化 ChatGPT Codex 后端请求体字段与 Responses-Lite 协议约束（完整对齐 cockpit-tools `codex_wire.rs` + `codex_wire_lite.rs`）。
fn normalize_codex_oauth_wire_body(
    body: &mut Value,
    outbound_headers: &mut Vec<(String, String)>,
    is_compact: bool,
) {
    let streaming = body.get("stream").and_then(Value::as_bool) == Some(true);
    if !body.is_object() {
        return;
    }

    if is_compact {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("stream");
        }
    } else if let Some(obj) = body.as_object_mut() {
        // 1. 强制规范化 include，保留官方允许的附加字段
        let mut include = vec!["reasoning.encrypted_content"];
        if let Some(requested) = obj.get("include").and_then(Value::as_array) {
            for allowed in [
                "web_search_call.action.sources",
                "web_search_call.results",
                "output.encrypted_content",
            ] {
                if requested.iter().any(|item| item.as_str() == Some(allowed)) {
                    include.push(allowed);
                }
            }
        }
        obj.insert("include".to_string(), json!(include));

        // 2. 剔除 ChatGPT Codex 后端不接受的公开 API 字段
        for field in [
            "max_completion_tokens",
            "temperature",
            "top_p",
            "truncation",
            "prompt_cache_options",
            "prompt_cache_retention",
            "context_management",
            "user",
            "safety_identifier",
            "generate",
        ] {
            obj.remove(field);
        }

        // 3. 过滤 stream_options，仅保留 reasoning_summary_delivery
        let delivery = streaming
            .then(|| {
                obj.get("stream_options")?
                    .get("reasoning_summary_delivery")
                    .cloned()
            })
            .flatten();
        obj.remove("stream_options");
        if let Some(delivery) = delivery {
            obj.insert(
                "stream_options".to_string(),
                json!({ "reasoning_summary_delivery": delivery }),
            );
        }

        // 4. 规范化 input 内的 system -> developer 与 prompt_cache_breakpoint
        if let Some(items) = obj.get_mut("input").and_then(Value::as_array_mut) {
            for item in items {
                if item.get("role").and_then(Value::as_str) == Some("system") {
                    item["role"] = json!("developer");
                }
                if let Some(parts) = item.get_mut("content").and_then(Value::as_array_mut) {
                    for part in parts {
                        if let Some(part_obj) = part.as_object_mut() {
                            part_obj.remove("prompt_cache_breakpoint");
                        }
                    }
                }
            }
        }

        // 5. 规范化内置搜索工具名称（web_search_preview* -> web_search）
        let normalize_tool = |tool: &mut Value| {
            if matches!(
                tool.get("type").and_then(Value::as_str),
                Some("web_search_preview" | "web_search_preview_2025_03_11")
            ) {
                tool["type"] = json!("web_search");
            }
        };
        if let Some(tools) = obj.get_mut("tools").and_then(Value::as_array_mut) {
            for entry in tools {
                normalize_tool(entry);
            }
        }
        if let Some(choice) = obj.get_mut("tool_choice") {
            normalize_tool(choice);
            if let Some(tools) = choice.get_mut("tools").and_then(Value::as_array_mut) {
                for entry in tools {
                    normalize_tool(entry);
                }
            }
        }

        // 6. 非 compact 预置 parallel_tool_calls 默认值（后续由 Responses-Lite 规则覆写或按 tools 裁剪）
        if obj.get("parallel_tool_calls") != Some(&Value::Bool(false)) {
            obj.insert("parallel_tool_calls".to_string(), Value::Bool(true));
        }
    }

    // 7. Responses-Lite 协议对齐：携带 X-OpenAI-Internal-Codex-Responses-Lite 头或对应 client_metadata 时
    // 强制设置 parallel_tool_calls = false（即使无 tools 也绝不能删除），并过滤 Lite 不支持的托管工具。
    let metadata_lite = responses_lite_metadata_enabled(body);
    let header_lite = outbound_headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case(LITE_HEADER));
    let explicit_lite = outbound_headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case(LITE_HEADER) && v.trim().eq_ignore_ascii_case("true"))
        || metadata_lite;

    if explicit_lite {
        body["parallel_tool_calls"] = Value::Bool(false);
    } else if !body
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| !tools.is_empty())
        && let Some(obj) = body.as_object_mut()
    {
        obj.remove("parallel_tool_calls");
    }

    if !is_compact && (header_lite || metadata_lite) {
        body["parallel_tool_calls"] = Value::Bool(false);
        if !responses_lite_uses_image(body) {
            filter_responses_lite_tools(body);
        }
        if metadata_lite && !header_lite {
            outbound_headers.push((LITE_HEADER.to_string(), "true".to_string()));
        }
    }
}

/// 生成官方 ChatGPT Codex 后端路由提示头（对齐 cockpit-tools `codex_wire_headers.rs`）。
pub(crate) fn format_codex_routing_hint(
    model: &str,
    service_tier: Option<&str>,
) -> Option<String> {
    let model = model.trim();
    if model.is_empty() || model.chars().any(char::is_control) {
        return None;
    }
    let mut hint = format!("model={model}");
    if let Some(tier) = service_tier
        .map(str::trim)
        .filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
    {
        hint.push_str(";tier=");
        hint.push_str(tier);
    }
    Some(hint)
}

/// 为 ChatGPT Codex OAuth 上游准备最终出站请求头、请求体与 `Accept` 头（纯函数，便于单元测试）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_codex_oauth_upstream_request(
    client_protocol: ClientProtocol,
    json_body: &Value,
    client_headers: &[(String, String)],
    identities: &RequestIdentities,
    api_key_id: &str,
    account_id: &str,
    upstream_model: &str,
    effective_speed: AccountSpeedTier,
    strip_turn_state: bool,
) -> Result<(Vec<(String, String)>, Value, &'static str), String> {
    let is_compact = client_protocol == ClientProtocol::ResponsesCompact;
    let mut responses_body = match client_protocol {
        ClientProtocol::ChatCompletions => chat_request_to_responses(json_body, upstream_model)?,
        ClientProtocol::AnthropicMessages => anthropic_request_to_responses(json_body, upstream_model)?,
        ClientProtocol::ImageGeneration => {
            let prompt = json_body
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or("Generate an image");
            json!({
                "model": "gpt-5.4",
                "instructions": "Generate the requested image using the image_generation tool.",
                "input": [{
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": prompt }]
                }],
                "tools": [{ "type": "image_generation" }],
                "stream": true,
                "store": false
            })
        }
        _ => {
            let mut body = json_body.clone();
            body["model"] = Value::String(upstream_model.to_string());
            if let Some(input_str) = body
                .get("input")
                .and_then(Value::as_str)
                .map(ToString::to_string)
            {
                body["input"] = json!([{
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": input_str }]
                }]);
            }
            if body.get("instructions").is_none_or(Value::is_null) {
                body["instructions"] = Value::String(String::new());
            }
            if is_compact {
                if let Some(obj) = body.as_object_mut() {
                    obj.remove("stream");
                }
            } else {
                body["store"] = Value::Bool(false);
                body["stream"] = Value::Bool(true);
            }
            body
        }
    };

    // 规范化 service_tier（严格对齐 cockpit-tools `codex_wire.rs`：只允许 priority / ultrafast，
    // 剔除客户端 config.toml 可能传入的 "default"/"standard" 等非线协议值，避免拼出非法 `;tier=default` 路由头）
    let mut normalized_tier: Option<&'static str> = None;
    if let Some(tier_raw) = responses_body
        .get("service_tier")
        .and_then(Value::as_str)
        .map(|t| t.trim().to_ascii_lowercase())
    {
        match tier_raw.as_str() {
            "priority" | "fast" => normalized_tier = Some("priority"),
            "ultrafast" => normalized_tier = Some("ultrafast"),
            _ => {}
        }
    }
    if let Some(obj) = responses_body.as_object_mut() {
        obj.remove("service_tier");
    }
    if !is_compact {
        if let Some(tier) = normalized_tier.or_else(|| effective_speed.service_tier_wire()) {
            responses_body["service_tier"] = Value::String(tier.to_string());
        }
    }

    let connection_scoped = connection_scoped_headers(client_headers);
    let mut outbound_headers: Vec<(String, String)> = Vec::new();
    let mut has_session_id = false;
    let mut has_originator = false;

    for (name, value) in client_headers {
        let lower = name.to_ascii_lowercase();
        if !should_forward_request_header(&lower, &connection_scoped) {
            continue;
        }
        // 清理 Claude Code 私有头与旧映射前 routing hint，避免透传给 OpenAI 后端
        if matches!(
            lower.as_str(),
            "x-claude-code-session-id"
                | "x-claude-code-agent-id"
                | "x-codex-routing-hint"
                | "session_id"
        ) {
            continue;
        }
        if client_protocol == ClientProtocol::AnthropicMessages && lower.starts_with("anthropic-") {
            continue;
        }
        if lower == "session-id" {
            if value.trim().is_empty() {
                continue;
            }
            has_session_id = true;
        }
        if lower == "originator" {
            if value.trim().is_empty() {
                continue;
            }
            has_originator = true;
        }
        if lower == TURN_STATE_HEADER && value.trim().is_empty() {
            continue;
        }
        outbound_headers.push((lower, value.clone()));
    }

    // 兼容旧客户端下划线写法 `session_id`，统一升级为官方规范头 `session-id`
    if !has_session_id
        && let Some(legacy) = header_first(client_headers, "session_id")
    {
        outbound_headers.push(("session-id".to_string(), legacy.to_string()));
        has_session_id = true;
    }

    normalize_codex_oauth_wire_body(&mut responses_body, &mut outbound_headers, is_compact);
    sanitize_codex_oauth_reasoning(&mut responses_body);
    sanitize_codex_input_ids(&mut responses_body);

    // 为 Chat Completions / Anthropic (Claude Code) 与未显式携带 prompt_cache_key 的 Responses 补齐稳定缓存键
    if client_protocol != ClientProtocol::ImageGeneration {
        let body_cache_key = non_empty_str(responses_body.get("prompt_cache_key"));
        let mut current_cache_key = body_cache_key
            .clone()
            .or_else(|| identities.prompt_cache_key.clone());
        if !is_compact
            && body_cache_key.is_none()
            && let Some(ref key) = current_cache_key
        {
            responses_body["prompt_cache_key"] = Value::String(key.clone());
        }
        if current_cache_key.is_none() {
            let derived = match client_protocol {
                ClientProtocol::AnthropicMessages => identities
                    .claude_cache_scope
                    .as_deref()
                    .map(|scope| {
                        cache_digest(&[
                            "wishbox-claude-cache",
                            api_key_id,
                            account_id,
                            upstream_model,
                            scope,
                        ])
                    }),
                ClientProtocol::ChatCompletions => identities
                    .chat_cache_scope
                    .as_deref()
                    .map(|scope| {
                        cache_digest(&[
                            "wishbox-chat-cache",
                            api_key_id,
                            account_id,
                            upstream_model,
                            scope,
                        ])
                    }),
                ClientProtocol::Responses => outbound_headers
                    .iter()
                    .find(|(k, _)| k == "session-id")
                    .map(|(_, v)| v.trim().to_string())
                    .filter(|v| !v.is_empty()),
                _ => None,
            };
            if let Some(key) = derived {
                responses_body["prompt_cache_key"] = Value::String(key.clone());
                current_cache_key = Some(key);
            }
        }
        if !has_session_id
            && let Some(session_val) = current_cache_key
                .or_else(|| identities.raw_session_id.clone())
                .or_else(|| identities.raw_thread_id.clone())
        {
            outbound_headers.push(("session-id".to_string(), session_val));
        }
    }

    if !has_originator {
        outbound_headers.push((
            "originator".to_string(),
            DEFAULT_CODEX_ORIGINATOR.to_string(),
        ));
    }

    if strip_turn_state {
        strip_turn_state_from_headers_and_body(&mut outbound_headers, &mut responses_body);
    }

    let hint_model = responses_body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(upstream_model);
    let hint_tier = responses_body.get("service_tier").and_then(Value::as_str);
    if let Some(hint) = format_codex_routing_hint(hint_model, hint_tier) {
        outbound_headers.push((ROUTING_HINT_HEADER.to_string(), hint));
    }

    let accept = if is_compact {
        "application/json"
    } else {
        "text/event-stream"
    };

    Ok((outbound_headers, responses_body, accept))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct UpstreamClientKey {
    account_id: String,
    proxy_url: Option<String>,
    connect_timeout_ms: u64,
    total_timeout_ms: u64,
    http1_only: bool,
}

impl UpstreamClientKey {
    fn base_scope(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.account_id,
            self.proxy_url.as_deref().unwrap_or(""),
            self.connect_timeout_ms,
            self.total_timeout_ms
        )
    }
}

struct CachedUpstreamClient {
    client: Client,
    last_used: u64,
}

struct TransportRecoveryEntry {
    first_failure: Instant,
    fallback_until: Option<Instant>,
}

#[derive(Default)]
struct UpstreamClientCache {
    entries: HashMap<UpstreamClientKey, CachedUpstreamClient>,
    recovery: HashMap<String, TransportRecoveryEntry>,
    clock: u64,
}

static UPSTREAM_CLIENT_CACHE: OnceLock<Mutex<UpstreamClientCache>> = OnceLock::new();

fn upstream_client_cache() -> &'static Mutex<UpstreamClientCache> {
    UPSTREAM_CLIENT_CACHE.get_or_init(|| Mutex::new(UpstreamClientCache::default()))
}

pub(super) fn resolve_proxy_url(
    collection: &CodexServiceCollection,
    global_proxy: &ProxySettings,
) -> Option<String> {
    collection
        .upstream_proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            global_proxy
                .enabled
                .then(|| global_proxy.url.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

fn is_http1_fallback_active(cache: &mut UpstreamClientCache, scope: &str, now: Instant) -> bool {
    cache.recovery.retain(|_, entry| {
        entry.fallback_until.map_or_else(
            || now.saturating_duration_since(entry.first_failure) < HTTP2_FAILURE_WINDOW,
            |until| now < until,
        )
    });
    cache
        .recovery
        .get(scope)
        .is_some_and(|entry| entry.fallback_until.is_some())
}

const CODEX_ZSTD_MIN_BYTES: usize = 1024;
const CODEX_ZSTD_FAST_THRESHOLD_BYTES: usize = 4 * 1024 * 1024;
const TLS_ROOTS_TTL: Duration = Duration::from_secs(30 * 60);

static CACHED_TLS_ROOTS: OnceLock<Mutex<Option<(Instant, Arc<rustls::RootCertStore>)>>> =
    OnceLock::new();

/// 复用系统受信任根证书（定期刷新），避免为每个账号重复扫描钥匙串；
/// 但每次构建 Client 都会新建独立 `rustls::ClientConfig`，确保各账号 TLS session resumption store 完全隔离。
#[cfg(target_os = "macos")]
fn load_shared_tls_roots() -> Option<Arc<rustls::RootCertStore>> {
    let slot = CACHED_TLS_ROOTS.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = slot.lock()
        && let Some((loaded_at, roots)) = guard.as_ref()
        && loaded_at.elapsed() < TLS_ROOTS_TTL
    {
        return Some(roots.clone());
    }

    use security_framework::trust_settings::{Domain, TrustSettings, TrustSettingsForCertificate};
    let mut denied: HashSet<Vec<u8>> = HashSet::new();
    let mut trusted_ders: Vec<Vec<u8>> = Vec::new();
    let mut seen: HashSet<Vec<u8>> = HashSet::new();

    for domain in [Domain::User, Domain::Admin, Domain::System] {
        let ts = TrustSettings::new(domain);
        let Ok(iter) = ts.iter() else {
            continue;
        };
        for cert in iter {
            let der = cert.to_der();
            let digest = Sha256::digest(&der).to_vec();
            if denied.contains(&digest) {
                continue;
            }
            let trust = ts.tls_trust_settings_for_certificate(&cert).ok().flatten();
            match trust {
                Some(TrustSettingsForCertificate::Deny) => {
                    denied.insert(digest);
                }
                Some(
                    TrustSettingsForCertificate::TrustRoot
                    | TrustSettingsForCertificate::TrustAsRoot,
                ) => {
                    if seen.insert(digest) {
                        trusted_ders.push(der);
                    }
                }
                None if domain == Domain::System => {
                    if seen.insert(digest) {
                        trusted_ders.push(der);
                    }
                }
                _ => {}
            }
        }
    }

    let mut roots = rustls::RootCertStore::empty();
    let (added, _) = roots.add_parsable_certificates(
        trusted_ders
            .into_iter()
            .map(rustls::pki_types::CertificateDer::from),
    );
    if added == 0 {
        return None;
    }
    let arc = Arc::new(roots);
    if let Ok(mut guard) = slot.lock() {
        *guard = Some((Instant::now(), arc.clone()));
    }
    Some(arc)
}

#[cfg(not(target_os = "macos"))]
fn load_shared_tls_roots() -> Option<Arc<rustls::RootCertStore>> {
    None
}

fn build_isolated_rustls_config(http1_only: bool) -> Option<rustls::ClientConfig> {
    let roots = load_shared_tls_roots()?;
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .ok()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = if http1_only {
        vec![b"http/1.1".to_vec()]
    } else {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    };
    Some(tls)
}

/// 重复的内联 base64 图片可能触发 ChatGPT 后端对 zstd 请求体的偶发 400（对齐 cockpit-tools `http_compression.rs`）。
pub(crate) fn has_duplicate_inline_images(body: &Value) -> bool {
    fn visit<'a>(value: &'a Value, seen: &mut HashSet<&'a str>) -> bool {
        match value {
            Value::Object(obj) => {
                if obj.get("type").and_then(Value::as_str) == Some("input_image")
                    && let Some(url) = obj.get("image_url").and_then(Value::as_str)
                    && url.starts_with("data:image/")
                    && !seen.insert(url)
                {
                    return true;
                }
                obj.values().any(|v| visit(v, seen))
            }
            Value::Array(items) => items.iter().any(|v| visit(v, seen)),
            _ => false,
        }
    }
    let mut seen = HashSet::new();
    body.get("input")
        .is_some_and(|input| visit(input, &mut seen))
}

/// 对发往 ChatGPT Codex 后端的 >= 1KB 请求体做 zstd 压缩（对齐 cockpit-tools `http_compression.rs`）。
/// 返回 `(最终字节, 是否已启用 zstd)`；若压缩后不小于原文则自动回退明文。
pub(crate) fn maybe_compress_codex_request_body(
    body: &Value,
    plain_bytes: &[u8],
) -> Option<Vec<u8>> {
    if plain_bytes.len() < CODEX_ZSTD_MIN_BYTES || has_duplicate_inline_images(body) {
        return None;
    }
    let level = if plain_bytes.len() > CODEX_ZSTD_FAST_THRESHOLD_BYTES {
        1
    } else {
        3
    };
    let compressed = zstd::stream::encode_all(plain_bytes, level).ok()?;
    (compressed.len() < plain_bytes.len()).then_some(compressed)
}

/// 判断上游 400/415 是否因拒绝 zstd 请求压缩所致（若是则立即透明回退明文重发）。
fn is_zstd_request_rejection(status: u16, body: &[u8]) -> bool {
    if status == 415 {
        return true;
    }
    if status != 400 {
        return false;
    }
    let lower = String::from_utf8_lossy(body).to_ascii_lowercase();
    [
        "content-encoding",
        "content encoding",
        "zstd",
        "decompress",
        "unsupported encoding",
        "could not parse the json body",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// 按账号+代理+超时维度复用持久化 `reqwest::blocking::Client`（独立 TLS session store + HTTP/2 keepalive），
/// 避免每次请求重新建立 TCP/TLS 连接并保持单账号完全隔离（对齐 cockpit-tools `codex_local_access_native_transport.rs`）。
pub(crate) fn get_or_build_upstream_client(
    account_id: &str,
    proxy_url: Option<String>,
    connect_timeout_ms: u64,
    total_timeout_ms: u64,
) -> Result<(Client, UpstreamClientKey), String> {
    let connect_timeout_ms = connect_timeout_ms.clamp(2_000, 120_000);
    let total_timeout_ms = total_timeout_ms.clamp(10_000, 1_800_000);
    let mut key = UpstreamClientKey {
        account_id: account_id.to_string(),
        proxy_url,
        connect_timeout_ms,
        total_timeout_ms,
        http1_only: false,
    };
    let scope = key.base_scope();
    let now = Instant::now();

    if let Ok(mut cache) = upstream_client_cache().lock() {
        key.http1_only = is_http1_fallback_active(&mut cache, &scope, now);
        let next_clock = cache.clock.saturating_add(1);
        if let Some(entry) = cache.entries.get_mut(&key) {
            entry.last_used = next_clock;
            let client = entry.client.clone();
            cache.clock = next_clock;
            return Ok((client, key));
        }
    }

    // 在锁外构建客户端，避免 TLS 初始化阻塞其他账号请求
    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(key.connect_timeout_ms))
        .timeout(Duration::from_millis(key.total_timeout_ms))
        .pool_max_idle_per_host(8)
        .pool_idle_timeout(Duration::from_secs(20))
        .tcp_keepalive(Duration::from_secs(30))
        .tcp_keepalive_interval(Duration::from_secs(10));

    if let Some(tls) = build_isolated_rustls_config(key.http1_only) {
        builder = builder.use_preconfigured_tls(tls);
    }

    if key.http1_only {
        builder = builder.http1_only();
    } else {
        builder = builder.http2_adaptive_window(true);
    }

    if let Some(ref proxy_url) = key.proxy_url {
        let proxy = reqwest::Proxy::all(proxy_url)
            .map_err(|e| format!("无效的上游代理地址「{proxy_url}」：{e}"))?;
        builder = builder.proxy(proxy);
    }
    let built = builder
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;

    let mut evicted: Vec<Client> = Vec::new();
    let final_client = if let Ok(mut cache) = upstream_client_cache().lock() {
        let next_clock = cache.clock.saturating_add(1);
        if let Some(existing) = cache.entries.get_mut(&key) {
            existing.last_used = next_clock;
            let client = existing.client.clone();
            cache.clock = next_clock;
            evicted.push(built);
            client
        } else {
            cache.clock = next_clock;
            cache.entries.insert(
                key.clone(),
                CachedUpstreamClient {
                    client: built.clone(),
                    last_used: next_clock,
                },
            );
            while cache.entries.len() > MAX_UPSTREAM_CLIENTS {
                let oldest = cache
                    .entries
                    .iter()
                    .min_by_key(|(_, v)| v.last_used)
                    .map(|(k, _)| k.clone());
                let Some(oldest_key) = oldest else {
                    break;
                };
                if let Some(removed) = cache.entries.remove(&oldest_key) {
                    evicted.push(removed.client);
                }
            }
            built
        }
    } else {
        built
    };
    drop(evicted);
    Ok((final_client, key))
}

/// 当上游连接出现网络/TLS/HTTP2 异常时驱逐对应连接池；若 60s 内连续两次触发 HTTP/2 故障，则临时降级 HTTP/1.1 300s。
pub(crate) fn invalidate_upstream_client(key: &UpstreamClientKey, record_h2_failure: bool) {
    let removed = if let Ok(mut cache) = upstream_client_cache().lock() {
        let entry = cache.entries.remove(key);
        if record_h2_failure && !key.http1_only {
            let scope = key.base_scope();
            let now = Instant::now();
            is_http1_fallback_active(&mut cache, &scope, now);
            if let Some(rec) = cache.recovery.get_mut(&scope) {
                if rec.fallback_until.is_none() {
                    rec.fallback_until = Some(now + HTTP1_FALLBACK_TTL);
                }
            } else {
                cache.recovery.insert(
                    scope,
                    TransportRecoveryEntry {
                        first_failure: now,
                        fallback_until: None,
                    },
                );
            }
        }
        entry.map(|e| e.client)
    } else {
        None
    };
    drop(removed);
}

/// 展开 `std::error::Error::source()` 链路，避免 `request or response body error` 吞掉底层 hyper/h2/tls 原因。
pub(crate) fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut cur = err.source();
    while let Some(src) = cur {
        let s = src.to_string();
        if !s.is_empty() && !parts.iter().any(|p| p == &s) {
            parts.push(s);
        }
        cur = src.source();
    }
    parts.join(": ")
}

/// 替代 `tiny_http::Request::respond` 发送未知长度的 HTTP/1.1 分块响应：
/// 1. 每次读取到上游分片（含 SSE `: keepalive\n\n` 心跳）后立即 `flush()`，避免 1KB `BufWriter` 滞留；
/// 2. 上游读取中途返回 `Err` 时仍显式写入 `0\r\n\r\n` 并 `flush()`，彻底规避 `tiny_http 0.12` + `chunked_transfer 1.5`
///    因提前 `?` 返回跳过 `flush()` 导致 keep-alive 连接静默挂死 300 秒（`idle timeout waiting for SSE`）的问题。
pub(crate) fn stream_chunked_response_flushed(
    request: Request,
    response: Response<Box<dyn Read + Send>>,
) {
    if request.method() == &Method::Head
        || response.data_length().is_some()
        || *request.http_version() < tiny_http::HTTPVersion(1, 1)
    {
        let _ = request.respond(response);
        return;
    }

    let status = response.status_code();
    let client_wants_close = request.headers().iter().any(|h| {
        h.field.equiv("Connection") && h.value.as_str().to_ascii_lowercase().contains("close")
    });
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nServer: tiny-http (Rust)\r\nDate: {}\r\n",
        status.0,
        status.default_reason_phrase(),
        chrono::Utc::now().format("%a, %d %b %Y %H:%M:%S GMT"),
    );
    for h in response.headers() {
        let name = h.field.as_str().as_str();
        if name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("connection")
            || name.eq_ignore_ascii_case("server")
            || name.eq_ignore_ascii_case("date")
        {
            continue;
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(h.value.as_str());
        head.push_str("\r\n");
    }
    if client_wants_close {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("Transfer-Encoding: chunked\r\n\r\n");

    let mut reader = response.into_reader();
    let mut writer = request.into_writer();
    if writer.write_all(head.as_bytes()).is_err() || writer.flush().is_err() {
        return;
    }

    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => {
                let _ = writer.write_all(b"0\r\n\r\n");
                let _ = writer.flush();
                break;
            }
            Ok(n) => {
                let size_line = format!("{n:x}\r\n");
                if writer.write_all(size_line.as_bytes()).is_err()
                    || writer.write_all(&buf[..n]).is_err()
                    || writer.write_all(b"\r\n").is_err()
                    || writer.flush().is_err()
                {
                    break;
                }
            }
        }
    }
}

/// 为阻塞式上游 SSE 读取器增加有界通道泵、完整事件边界心跳（`: keepalive\n\n`）以及真实空闲超时熔断。
pub(crate) struct IdleGuardedSseReader {
    rx: mpsc::Receiver<std::io::Result<Vec<u8>>>,
    keepalive_interval: Duration,
    idle_timeout: Duration,
    last_activity: Instant,
    pending: Vec<u8>,
    pending_pos: usize,
    tail: [u8; 4],
    tail_len: usize,
    done: bool,
}

impl IdleGuardedSseReader {
    pub(crate) fn wrap(
        inner: Box<dyn Read + Send>,
        keepalive_interval: Duration,
        idle_timeout: Duration,
    ) -> Box<dyn Read + Send> {
        let (tx, rx) = mpsc::sync_channel::<std::io::Result<Vec<u8>>>(SSE_PUMP_CHANNEL_CAPACITY);
        let reader_slot = Arc::new(Mutex::new(Some(inner)));
        let thread_slot = Arc::clone(&reader_slot);
        let spawned = thread::Builder::new()
            .name("codex-sse-pump".to_string())
            .spawn(move || {
                let Some(mut reader) = thread_slot.lock().ok().and_then(|mut g| g.take()) else {
                    return;
                };
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => {
                            let _ = tx.send(Ok(Vec::new()));
                            break;
                        }
                        Ok(n) => {
                            if tx.send(Ok(buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                        Err(err) => {
                            let _ = tx.send(Err(err));
                            break;
                        }
                    }
                }
            });
        match spawned {
            Ok(_) => Box::new(Self {
                rx,
                keepalive_interval: keepalive_interval.max(Duration::from_millis(10)),
                idle_timeout: idle_timeout.max(Duration::from_millis(20)),
                last_activity: Instant::now(),
                pending: Vec::new(),
                pending_pos: 0,
                tail: [0; 4],
                tail_len: 0,
                done: false,
            }),
            Err(_) => reader_slot
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .unwrap_or_else(|| Box::new(Cursor::new(Vec::new()))),
        }
    }

    fn push_tail(&mut self, bytes: &[u8]) {
        for &b in bytes.iter().rev().take(4).rev() {
            if self.tail_len < 4 {
                self.tail[self.tail_len] = b;
                self.tail_len += 1;
            } else {
                self.tail.rotate_left(1);
                self.tail[3] = b;
            }
        }
    }

    fn at_event_boundary(&self) -> bool {
        if self.tail_len == 0 {
            return true;
        }
        let slice = &self.tail[..self.tail_len];
        slice.ends_with(b"\n\n") || slice.ends_with(b"\r\n\r\n")
    }
}

impl Read for IdleGuardedSseReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() || self.done {
            return Ok(0);
        }
        if self.pending_pos < self.pending.len() {
            let remaining = &self.pending[self.pending_pos..];
            let n = remaining.len().min(buf.len());
            buf[..n].copy_from_slice(&remaining[..n]);
            self.pending_pos += n;
            if self.pending_pos >= self.pending.len() {
                self.pending.clear();
                self.pending_pos = 0;
            }
            return Ok(n);
        }

        loop {
            let elapsed = self.last_activity.elapsed();
            if elapsed >= self.idle_timeout {
                self.done = true;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!(
                        "上游 SSE 空闲超时（{}s 内未收到任何数据）",
                        self.idle_timeout.as_secs().max(1)
                    ),
                ));
            }
            let wait = self.keepalive_interval.min(self.idle_timeout.saturating_sub(elapsed));
            match self.rx.recv_timeout(wait) {
                Ok(Ok(bytes)) if bytes.is_empty() => {
                    self.done = true;
                    return Ok(0);
                }
                Ok(Ok(bytes)) => {
                    self.last_activity = Instant::now();
                    self.push_tail(&bytes);
                    let n = bytes.len().min(buf.len());
                    buf[..n].copy_from_slice(&bytes[..n]);
                    if n < bytes.len() {
                        self.pending = bytes;
                        self.pending_pos = n;
                    }
                    return Ok(n);
                }
                Ok(Err(err)) => {
                    self.done = true;
                    return Err(err);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.done = true;
                    return Ok(0);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.last_activity.elapsed() >= self.idle_timeout {
                        self.done = true;
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            format!(
                                "上游 SSE 空闲超时（{}s 内未收到任何数据）",
                                self.idle_timeout.as_secs().max(1)
                            ),
                        ));
                    }
                    if self.at_event_boundary() && buf.len() >= SSE_KEEPALIVE_FRAME.len() {
                        buf[..SSE_KEEPALIVE_FRAME.len()].copy_from_slice(SSE_KEEPALIVE_FRAME);
                        return Ok(SSE_KEEPALIVE_FRAME.len());
                    }
                }
            }
        }
    }
}

pub(crate) fn is_probable_h2_transport_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("http2")
        || lower.contains("h2 protocol")
        || lower.contains("goaway")
        || lower.contains("stream error")
        || lower.contains("stream closed")
        || lower.contains("connection reset")
        || lower.contains("connection closed before message completed")
        || lower.contains("request or response body error")
        || lower.contains("error reading a body from connection")
        || lower.contains("unexpected eof")
        || lower.contains("broken pipe")
        || lower.contains("tls")
}

fn apply_header_pairs(
    mut req: reqwest::blocking::RequestBuilder,
    pairs: &[(String, String)],
) -> reqwest::blocking::RequestBuilder {
    for (name, value) in pairs {
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            req = req.header(hn, hv);
        }
    }
    req
}

const MAX_SAME_ACCOUNT_NETWORK_RETRIES: u8 = 2;
const SAME_ACCOUNT_NETWORK_RETRY_DELAYS_MS: [u64; 2] = [500, 1_500];
const MAX_RETRY_AFTER_HINT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const QUOTA_PROBE_DEBOUNCE_MS: i64 = 30_000;

/// 判断网络/传输错误发生时是否应优先在原亲和账号上重建连接重试一次。
/// 目的：偶发连接断开或 HTTP/2 传输抖动并非坏凭据，直接切号会导致 100K+ Prompt Cache 冷启动失效并引发双号乒乓。
pub(crate) fn should_retry_same_affinity_account_on_network_error(
    selected_id: &str,
    session_bound_account: Option<&str>,
    turn_state_owner: Option<&str>,
    tried_other_account: bool,
    same_account_network_retries: u8,
) -> bool {
    if tried_other_account || same_account_network_retries > 0 {
        return false;
    }
    session_bound_account == Some(selected_id) || turn_state_owner == Some(selected_id)
}

/// 粗估请求体输入 Token 数，用于在 HTTP 200 流提前中断且上游未返回 usage 时给出日志提示。
/// 遇到 `data:image/...;base64,...` 图像载荷按单张约 1,200 tokens 估算，避免按 base64 长度虚高。
pub(crate) fn estimate_request_input_tokens(raw_body: &[u8]) -> Option<u64> {
    if raw_body.is_empty() {
        return None;
    }
    let text = std::str::from_utf8(raw_body).ok()?;
    let mut image_count: u64 = 0;
    let mut ascii_chars: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    let mut rest = text;
    while let Some(pos) = rest.find("data:image/") {
        let prefix = &rest[..pos];
        for ch in prefix.chars() {
            if ch.is_ascii() {
                ascii_chars += 1;
            } else {
                non_ascii_chars += 1;
            }
        }
        let after = &rest[pos..];
        if let Some(end_quote) = after.find('"') {
            let slice = &after[..end_quote];
            if slice.contains(";base64,") {
                image_count += 1;
                rest = &after[end_quote..];
                continue;
            }
        }
        ascii_chars += "data:image/".len() as u64;
        rest = &after["data:image/".len()..];
    }
    for ch in rest.chars() {
        if ch.is_ascii() {
            ascii_chars += 1;
        } else {
            non_ascii_chars += 1;
        }
    }
    // JSON 结构开销约占 20%，ASCII 按 ~4.5 chars/token，非 ASCII（中文等）按 ~1.5 chars/token 估算
    let text_tokens = (ascii_chars / 5).saturating_add((non_ascii_chars.saturating_mul(2)) / 3);
    let total = text_tokens.saturating_add(image_count.saturating_mul(1_200));
    (total > 0).then_some(total)
}

fn append_interrupted_input_hint(
    message: String,
    http_status: u16,
    estimated_input_tokens: Option<u64>,
) -> String {
    if let Some(est) = estimated_input_tokens
        && est > 0
        && http_status < 400
    {
        format!("{message}（上游已返回 HTTP {http_status}，可能已消耗约 ~{est} 输入 Token）")
    } else {
        message
    }
}

static LAST_QUOTA_PROBE_TRIGGER: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();

/// 解析 HTTP `Retry-After` 请求头（支持非负秒数或 RFC 2822 / HTTP-date），返回距 `now_ms` 的等待毫秒数。
pub(crate) fn parse_retry_after_header_ms(raw: &str, now_ms: i64) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<f64>()
        && secs.is_finite()
        && secs > 0.0
    {
        let ms = (secs * 1000.0).ceil() as i64;
        return Some(ms.clamp(1, MAX_RETRY_AFTER_HINT_MS));
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(trimmed) {
        let diff = dt.timestamp_millis().saturating_sub(now_ms);
        if diff > 0 {
            return Some(diff.min(MAX_RETRY_AFTER_HINT_MS));
        }
    }
    None
}

fn parse_positive_ms_value(val: &Value) -> Option<i64> {
    let ms = val
        .as_f64()
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    if ms.is_finite() && ms > 0.0 {
        Some((ms.ceil() as i64).clamp(1, MAX_RETRY_AFTER_HINT_MS))
    } else {
        None
    }
}

fn parse_retry_after_value_ms(val: &Value, now_ms: i64) -> Option<i64> {
    if let Some(secs) = val.as_f64()
        && secs.is_finite()
        && secs > 0.0
    {
        return Some(((secs * 1000.0).ceil() as i64).clamp(1, MAX_RETRY_AFTER_HINT_MS));
    }
    val.as_str()
        .and_then(|s| parse_retry_after_header_ms(s, now_ms))
}

fn json_retry_delay_ms(obj: &serde_json::Map<String, Value>, now_ms: i64) -> Option<i64> {
    let mut best: Option<i64> = None;
    let mut consider = |candidate: Option<i64>| {
        if let Some(ms) = candidate.filter(|v| *v > 0) {
            best = Some(best.map_or(ms, |cur| cur.max(ms)));
        }
    };
    for key in ["retry_after_ms", "retry-after-ms"] {
        if let Some(val) = obj.get(key) {
            consider(parse_positive_ms_value(val));
        }
    }
    for key in [
        "resets_in_seconds",
        "retry_after_seconds",
        "retry_after",
        "retry-after",
    ] {
        if let Some(val) = obj.get(key) {
            consider(parse_retry_after_value_ms(val, now_ms));
        }
    }
    // 兼容 OpenAI SSE `event: error` 将退避时间放在 `error.headers.{retry-after,retry-after-ms}` 中的结构
    if let Some(hdrs) = obj.get("headers").and_then(Value::as_object) {
        for (k, val) in hdrs {
            if k.eq_ignore_ascii_case("retry-after-ms") {
                consider(parse_positive_ms_value(val));
            } else if k.eq_ignore_ascii_case("retry-after") {
                consider(parse_retry_after_value_ms(val, now_ms));
            }
        }
    }
    if best.is_some() {
        return best;
    }
    if let Some(val) = obj.get("resets_at").or_else(|| obj.get("reset_at")) {
        if let Some(epoch) = val
            .as_i64()
            .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        {
            let target_ms = if epoch > 10_000_000_000 {
                epoch
            } else {
                epoch.saturating_mul(1000)
            };
            let diff = target_ms.saturating_sub(now_ms);
            if diff > 0 {
                return Some(diff.min(MAX_RETRY_AFTER_HINT_MS));
            }
        } else if let Some(text) = val.as_str()
            && let Some(dt) = crate::accounts::parse_time(text)
        {
            let diff = dt.timestamp_millis().saturating_sub(now_ms);
            if diff > 0 {
                return Some(diff.min(MAX_RETRY_AFTER_HINT_MS));
            }
        }
    }
    None
}

/// 解析上游 HTTP 失败响应的冷却选项（对齐 cockpit-tools `codex_native_api/events.rs` & `upstream_errors.rs`）：
/// 准确提取 `Retry-After` / `resets_in_seconds` / `resets_at`，区分“确认额度耗尽（硬冷却）”与“瞬时限流（软冷却）”。
pub(crate) fn classify_upstream_failure_cooldown(
    status: u16,
    retry_after_header: Option<&str>,
    body: &[u8],
    now_ms: i64,
) -> FailureCooldownOptions {
    let header_ms = retry_after_header.and_then(|v| parse_retry_after_header_ms(v, now_ms));
    let mut body_ms: Option<i64> = None;
    let mut codes: Vec<String> = Vec::new();
    let mut messages: Vec<String> = Vec::new();

    if let Ok(val) = serde_json::from_slice::<Value>(body) {
        let candidates = [
            val.pointer("/error").and_then(Value::as_object),
            val.pointer("/response/error").and_then(Value::as_object),
            val.as_object(),
        ];
        for obj in candidates.into_iter().flatten() {
            if body_ms.is_none() {
                body_ms = json_retry_delay_ms(obj, now_ms);
            }
            for key in ["code", "type"] {
                if let Some(s) = obj
                    .get(key)
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                {
                    codes.push(s);
                }
            }
            for key in ["message", "detail"] {
                if let Some(s) = obj
                    .get(key)
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                {
                    messages.push(s);
                }
            }
        }
    }

    let retry_after_ms = match (header_ms, body_ms) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    if status != 429 {
        return FailureCooldownOptions {
            retry_after_ms,
            confirmed_quota: false,
            transient_rate_limit: false,
        };
    }

    let confirmed_code = codes.iter().any(|c| {
        matches!(
            c.as_str(),
            "usage_limit_reached"
                | "insufficient_quota"
                | "quota_exceeded"
                | "subscription_sharing_usage_limit_exceeded"
        )
    });
    let transient_code = codes.iter().any(|c| {
        matches!(
            c.as_str(),
            "rate_limit_exceeded"
                | "requests_limit_exceeded"
                | "too_many_requests"
                | "model_overloaded"
                | "server_overloaded"
                | "server_is_overloaded"
                | "capacity_exceeded"
        )
    });
    let confirmed_msg = messages.iter().any(|m| {
        m.contains("usage limit")
            || m.contains("exceeded your current quota")
            || m.contains("insufficient quota")
            || m.contains("hit your limit")
    });
    let transient_msg = messages.iter().any(|m| {
        m.contains("too many requests")
            || m.contains("overloaded")
            || m.contains("at capacity")
            || m.contains("high demand")
            || m.contains("try again in a moment")
    });

    let confirmed_quota = confirmed_code || (!transient_code && confirmed_msg);
    let transient_rate_limit = !confirmed_quota && (transient_code || transient_msg);

    FailureCooldownOptions {
        retry_after_ms,
        confirmed_quota,
        transient_rate_limit,
    }
}

/// 复用上游失败分类器，判断 HTTP 200 SSE 流内显式下发的错误事件是否应冷却账号并解除会话亲和。
/// 仅对额度耗尽、限流与过载/容量已满返回等效状态码（429/503）；普通请求错误或截断事件返回 `None`。
pub(crate) fn classify_stream_error_failure(
    payload: Option<&[u8]>,
    message: &str,
    now_ms: i64,
) -> Option<(u16, &'static str, FailureCooldownOptions)> {
    let fallback_body;
    let body = match payload {
        Some(bytes) if !bytes.is_empty() => bytes,
        _ => {
            fallback_body = serde_json::to_vec(&json!({ "message": message })).ok()?;
            &fallback_body
        }
    };
    let opts = classify_upstream_failure_cooldown(429, None, body, now_ms);
    if opts.confirmed_quota {
        Some((429, "quota_exhausted", opts))
    } else if opts.transient_rate_limit {
        let lower_body = String::from_utf8_lossy(body).to_ascii_lowercase();
        let lower_msg = message.to_ascii_lowercase();
        let is_overload = ["overloaded", "at capacity", "capacity_exceeded", "high demand", "service_unavailable"]
            .iter()
            .any(|needle| lower_body.contains(needle) || lower_msg.contains(needle));
        if !is_overload && opts.retry_after_ms.is_some() {
            Some((429, "rate_limited", opts))
        } else {
            Some((503, "upstream_overloaded", opts))
        }
    } else {
        None
    }
}

const MAX_SSE_PEEK_BYTES: usize = 256 * 1024;

pub(crate) enum SsePeekOutcome {
    Ready {
        prefix: Vec<u8>,
        reason: &'static str,
    },
    RetryableFailure {
        status: u16,
        category: &'static str,
        message: String,
        cooldown_opts: FailureCooldownOptions,
        raw_prefix: Vec<u8>,
    },
    TransportError(String),
}

/// 在向客户端提交 HTTP 200 响应头前预读上游 Responses SSE 前导帧（如 `response.created` / `in_progress` / `metadata`）。
/// 若在首条实际输出（或非 reasoning 输出项、完成事件）前收到可重试流内错误（如 `server_is_overloaded`）或空 EOF，
/// 返回 `RetryableFailure` 供 `handle_proxy_request` 在当次请求内透明切换账号；若遇到网络断流或空闲超时，
/// 返回 `TransportError` 以便驱逐坏连接池并优先在原亲和账号重试；否则保留全部已读字节原样回放。
pub(crate) fn peek_upstream_sse_before_commit(
    reader: &mut dyn Read,
    started: Instant,
    now_fn: impl Fn() -> i64,
) -> SsePeekOutcome {
    let mut prefix = Vec::new();
    let mut probe = StreamUsageProbe::new(started, false);
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => {
                probe.finish();
                if let Some(msg) = probe.error.as_deref() {
                    if let Some((status, category, cooldown_opts)) =
                        classify_stream_error_failure(probe.error_payload.as_deref(), msg, now_fn())
                    {
                        return SsePeekOutcome::RetryableFailure {
                            status,
                            category,
                            message: msg.to_string(),
                            cooldown_opts,
                            raw_prefix: prefix,
                        };
                    }
                } else if probe.usage.total_tokens == 0 && !probe.has_started_output() {
                    return SsePeekOutcome::RetryableFailure {
                        status: 502,
                        category: "empty_completion",
                        message: "上游返回空响应（HTTP 200，无输出增量、无 token 用量）".to_string(),
                        cooldown_opts: FailureCooldownOptions::default(),
                        raw_prefix: prefix,
                    };
                }
                return SsePeekOutcome::Ready {
                    prefix,
                    reason: "eof",
                };
            }
            Ok(n) => {
                let slice = &chunk[..n];
                // 跳过 IdleGuardedSseReader 注入的本地心跳，避免污染回放前缀
                if slice == SSE_KEEPALIVE_FRAME {
                    continue;
                }
                prefix.extend_from_slice(slice);
                probe.observe(slice);
                if let Some(msg) = probe.error.as_deref() {
                    if let Some((status, category, cooldown_opts)) =
                        classify_stream_error_failure(probe.error_payload.as_deref(), msg, now_fn())
                    {
                        return SsePeekOutcome::RetryableFailure {
                            status,
                            category,
                            message: msg.to_string(),
                            cooldown_opts,
                            raw_prefix: prefix,
                        };
                    }
                    return SsePeekOutcome::Ready {
                        prefix,
                        reason: "non_retryable_error",
                    };
                }
                let ready_reason = if probe.has_started_output() {
                    Some("output")
                } else if probe.usage.total_tokens > 0 {
                    Some("usage")
                } else if prefix.len() >= MAX_SSE_PEEK_BYTES {
                    Some("buffer_cap")
                } else {
                    None
                };
                if let Some(reason) = ready_reason {
                    return SsePeekOutcome::Ready { prefix, reason };
                }
            }
            Err(err) => {
                return SsePeekOutcome::TransportError(format_error_chain(&err));
            }
        }
    }
}

/// 收到确认额度耗尽的 429 后，防抖异步触发一次单账号额度探测以同步最新剩余额度与重置时间。
fn trigger_quota_probe_for_account_debounced(app: AppHandle, account_id: String) {
    let now = now_ms();
    let should_run = {
        let map = LAST_QUOTA_PROBE_TRIGGER.get_or_init(|| Mutex::new(HashMap::new()));
        let Ok(mut guard) = map.lock() else {
            return;
        };
        let recent = guard
            .get(&account_id)
            .is_some_and(|last| now.saturating_sub(*last) < QUOTA_PROBE_DEBOUNCE_MS);
        if recent {
            false
        } else {
            guard.insert(account_id.clone(), now);
            true
        }
    };
    if !should_run {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let _ = crate::accounts::usage::probe_usage(app.clone(), account_id).await;
        let _ = app.emit("accounts-updated", ());
        let _ = app.emit("codex-service://updated", ());
    });
}

fn header_retry_after_str(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn refresh_oauth_profile_blocking(app: &AppHandle, profile_id: &str) -> Result<String, String> {
    let store = load_store(app)?;
    let key = load_master_key(app)?;
    let proxy = store.settings.probe_proxy.clone();
    let profile = store
        .profiles
        .iter()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    if profile.api_config.is_some() {
        return Err("API 账号无需 OAuth 刷新".to_string());
    }
    let auth_json = String::from_utf8(decrypt_secret(&profile.encrypted_auth_json, &key)?)
        .map_err(display_err)?;
    let client = build_probe_client(&proxy)?;
    let rt = tokio::runtime::Runtime::new().map_err(display_err)?;
    let updated = rt.block_on(refresh_auth_json_with_client(&client, &auth_json))?;
    let summary = summarize_auth(&updated)?;
    let encrypted = encrypt_secret(updated.as_bytes(), &key)?;
    mutate_store(app, |s| {
        let mut refreshed_alias = None;
        if let Some(p) = s.profiles.iter_mut().find(|p| p.id == profile_id) {
            p.summary = summary;
            p.encrypted_auth_json = encrypted;
            p.usage.last_token_refresh_at = Some(now_string());
            p.usage.last_token_refresh_status = Some("ok".to_string());
            p.usage.last_token_refresh_error = None;
            refreshed_alias = Some(p.alias.clone());
        }
        if let Some(alias) = refreshed_alias {
            push_event(s, "info", &format!("Codex 服务已自动刷新账号「{alias}」的 OAuth Token"));
        }
        Ok(())
    })?;
    if clear_auth_cooldown(profile_id) {
        let _ = app.emit("codex-service://updated", ());
    }
    Ok(updated)
}

/// 计算入站 `x-codex-turn-state` 是否允许参与粘性路由：
/// - 令牌已被标记为不可路由（原账号过载/限流/鉴权失败或已切号）时返回 `None`；
/// - 若当前会话已明确绑定到另一账号（前序请求已完成故障转移），同样以更新的会话亲和为准，禁止旧令牌反劫持回原号。
pub(crate) fn resolve_preferred_turn_state_account<'a>(
    turn_state_owner: Option<&'a str>,
    turn_state_routable: bool,
    session_bound_account: Option<&str>,
) -> Option<&'a str> {
    let owner = turn_state_owner.filter(|_| turn_state_routable)?;
    if session_bound_account.is_some_and(|bound| bound != owner) {
        return None;
    }
    Some(owner)
}

/// 判断向 `selected_account_id` 发送请求时是否必须剥离入站 `x-codex-turn-state`：
/// - 已知该令牌归属于另一账号；
/// - 当前会话已绑定到另一账号（说明本次因额度耗尽/冷却/暂停发生了切号）；
/// - 同一次请求的重试循环中已尝试过另一账号（故障转移，注意同账号 401 刷新 Token 重试不剥离）。
pub(crate) fn should_strip_turn_state_for_account(
    selected_account_id: &str,
    turn_state_owner: Option<&str>,
    session_bound_account: Option<&str>,
    tried_other_account: bool,
) -> bool {
    tried_other_account
        || turn_state_owner.is_some_and(|owner| owner != selected_account_id)
        || session_bound_account.is_some_and(|bound| bound != selected_account_id)
}

/// 计算单次请求内的过载退避恢复等待时长（毫秒，对齐 cockpit-tools `codex_native_api/overload.rs`）：
/// 25 秒恢复窗口内最多 3 轮退避（`1s -> 2s -> 4s` + `0..=150ms` 抖动，单次封顶 `5s`）。
pub(crate) const MAX_OVERLOAD_RECOVERY_ROUNDS: u8 = 3;
pub(crate) const OVERLOAD_RECOVERY_WINDOW_MS: u64 = 25_000;

pub(crate) fn compute_overload_recovery_delay_ms(
    round: u8,
    elapsed_ms: u64,
    jitter_seed: u8,
) -> Option<u64> {
    if round >= MAX_OVERLOAD_RECOVERY_ROUNDS || elapsed_ms >= OVERLOAD_RECOVERY_WINDOW_MS {
        return None;
    }
    let backoff_ms = 1_000u64.saturating_mul(1u64 << u32::from(round.min(4)));
    let jitter_ms = u64::from(jitter_seed) % 151;
    let delay_ms = backoff_ms.saturating_add(jitter_ms).min(5_000);
    if elapsed_ms.saturating_add(delay_ms) >= OVERLOAD_RECOVERY_WINDOW_MS {
        return None;
    }
    Some(delay_ms)
}

/// 计算单轮最多尝试的不同账号数：对齐 cockpit-tools，`max_retry_credentials == 0` 表示不限制次数（遍历池内全部可用账号）。
pub(crate) fn effective_max_credential_attempts(
    max_retry_credentials: u32,
    pool_size: usize,
) -> usize {
    if max_retry_credentials == 0 {
        pool_size.clamp(1, 64)
    } else {
        (max_retry_credentials.saturating_add(1)).clamp(1, 64) as usize
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_proxy_request(
    app: AppHandle,
    collection: &CodexServiceCollection,
    api_key: &ServiceApiKey,
    client_protocol: ClientProtocol,
    headers: &[(String, String)],
    raw_body: &[u8],
    request_id: &str,
    client_request_id: Option<&str>,
    peer_ip: &str,
    started: Instant,
) -> Result<Response<Box<dyn Read + Send>>, ProxyFailure> {
    let fail = |status: u16, category: &str, message: String| ProxyFailure {
        status,
        category: category.to_string(),
        message,
        account_id: String::new(),
        account_alias: String::new(),
        account_email: String::new(),
        requested_model: String::new(),
        upstream_model: String::new(),
        session_id: None,
        thread_id: None,
        attempts_json: None,
    };

    let mut json_body: Value = if client_protocol == ClientProtocol::ImageEdit {
        json!({ "model": "gpt-image-1" })
    } else {
        serde_json::from_slice(raw_body)
            .map_err(|e| fail(400, "invalid_json", format!("请求体不是合法 JSON：{e}")))?
    };

    let identities = extract_request_identities(headers, &json_body);
    let session_id = identities.session_id.clone();
    let thread_id = identities.thread_id.clone();
    let raw_model = json_body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("gpt-5.4");
    let (requested_model, upstream_model) = resolve_requested_model(collection, api_key, raw_model)
        .map_err(|msg| ProxyFailure {
            status: 400,
            category: "model_policy".to_string(),
            message: msg,
            account_id: String::new(),
            account_alias: String::new(),
            account_email: String::new(),
            requested_model: raw_model.to_string(),
            upstream_model: raw_model.to_string(),
            session_id: session_id.clone(),
            thread_id: thread_id.clone(),
            attempts_json: None,
        })?;

    let client_streaming = json_body
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // 读取思考强度并按 Key 上限裁剪
    let requested_effort = json_body
        .pointer("/reasoning/effort")
        .or_else(|| json_body.get("reasoning_effort"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let effective_effort = clamp_reasoning_effort(
        requested_effort.as_deref(),
        api_key.max_reasoning_effort.as_deref(),
    );
    if let Some(ref eff) = effective_effort {
        if json_body.get("reasoning").is_some() {
            json_body["reasoning"]["effort"] = Value::String(eff.clone());
        } else if json_body.get("reasoning_effort").is_some() {
            json_body["reasoning_effort"] = Value::String(eff.clone());
        }
    }

    let store = load_store(&app).map_err(|e| fail(500, "store_error", e))?;
    let master_key = load_master_key(&app).map_err(|e| fail(500, "key_error", e))?;
    let proxy_url = resolve_proxy_url(collection, &store.settings.probe_proxy);

    let scoped_pool_len = scoped_account_ids_for_key(collection, api_key).len().max(1);
    let max_attempts =
        effective_max_credential_attempts(collection.max_retry_credentials, scoped_pool_len);
    let is_image = matches!(
        client_protocol,
        ClientProtocol::ImageGeneration | ClientProtocol::ImageEdit
    );

    // 解析入站 x-codex-turn-state 所属账号与可路由状态，并从 SQLite 回源重启前保存的会话亲和绑定
    let (turn_state_owner, turn_state_routable) = if !is_image {
        match identities
            .incoming_turn_states
            .iter()
            .find_map(|tok| lookup_turn_state_owner_status(tok))
        {
            Some((owner, routable)) => (Some(owner), routable),
            None => (None, true),
        }
    } else {
        (None, true)
    };
    let session_bound_account = if collection.session_affinity && !is_image {
        if let Some(ref key) = session_id {
            lookup_session_affinity(Some(key)).or_else(|| {
                let (acc_id, expires_at_ms) = load_session_affinity(&app, key)?;
                hydrate_session_affinity(key, &acc_id, expires_at_ms);
                Some(acc_id)
            })
        } else {
            None
        }
    } else {
        None
    };
    let preferred_turn_state_account = resolve_preferred_turn_state_account(
        turn_state_owner.as_deref(),
        turn_state_routable,
        session_bound_account.as_deref(),
    )
    .map(ToString::to_string);

    let mut attempted = HashSet::new();
    let mut hard_excluded = HashSet::new();
    let mut ever_tried = HashSet::new();
    let mut token_refreshed_ids = HashSet::new();
    let mut attempt_records: Vec<Value> = Vec::new();
    let mut last_failure: Option<ProxyFailure> = None;
    let mut credential_attempts: usize = 0;
    let mut same_account_network_retries: u8 = 0;
    let mut overload_recovery_rounds: u8 = 0;
    let mut overload_recovery_started: Option<Instant> = None;
    let mut waited_for_cooldown_round = false;
    let mut skip_next_retry_sleep = false;
    let loop_limit = max_attempts
        .saturating_mul(usize::from(MAX_OVERLOAD_RECOVERY_ROUNDS) + 1)
        .saturating_add(usize::from(MAX_SAME_ACCOUNT_NETWORK_RETRIES))
        .saturating_add(max_attempts)
        .saturating_add(4)
        .min(128);

    for loop_idx in 0..loop_limit {
        if loop_idx > 0 && !skip_next_retry_sleep && collection.max_retry_interval_ms > 0 {
            thread::sleep(Duration::from_millis(collection.max_retry_interval_ms));
        }
        skip_next_retry_sleep = false;

        let mut current_store = load_store(&app).unwrap_or_else(|_| store.clone());
        if !is_image {
            super::model_catalog::retain_accounts_advertising_model(
                collection,
                api_key,
                &mut current_store.profiles,
                &super::model_catalog::read(&app),
                &upstream_model,
            );
        }
        let (selected, conn_guard) = match reserve_upstream_account(
            collection,
            api_key,
            &current_store.profiles,
            &upstream_model,
            session_id.as_deref(),
            preferred_turn_state_account.as_deref(),
            &attempted,
            is_image,
        ) {
            Ok(p) => p,
            Err(msg) => {
                // 对齐 cockpit-tools `native_select_route_with_owner_wait`：若最短硬冷却在重试等待预算内，短暂等待到期后再试一次。
                if !waited_for_cooldown_round
                    && last_failure.is_none()
                    && collection.max_retry_interval_ms > 0
                    && let Some(wait_ms) = closest_hard_cooldown_wait_ms(
                        collection,
                        api_key,
                        &current_store.profiles,
                        &upstream_model,
                        &attempted,
                        is_image,
                    )
                    && wait_ms > 0
                    && wait_ms <= collection.max_retry_interval_ms
                {
                    waited_for_cooldown_round = true;
                    thread::sleep(Duration::from_millis(wait_ms));
                    skip_next_retry_sleep = true;
                    continue;
                }
                if let Some(mut prev) = last_failure {
                    prev.attempts_json = serde_json::to_string(&attempt_records).ok();
                    return Err(prev);
                }
                return Err(ProxyFailure {
                    status: 503,
                    category: "no_available_account".to_string(),
                    message: msg,
                    account_id: String::new(),
                    account_alias: String::new(),
                    account_email: String::new(),
                    requested_model,
                    upstream_model,
                    session_id,
                    thread_id,
                    attempts_json: serde_json::to_string(&attempt_records).ok(),
                });
            }
        };
        let tried_other_account = ever_tried.iter().any(|id| id != &selected.id);
        let strip_turn_state = !turn_state_routable
            || should_strip_turn_state_for_account(
                &selected.id,
                turn_state_owner.as_deref(),
                session_bound_account.as_deref(),
                tried_other_account,
            );
        attempted.insert(selected.id.clone());
        ever_tried.insert(selected.id.clone());
        let sequence = attempt_records.len() + 1;

        let (client, client_key) = get_or_build_upstream_client(
            &selected.id,
            proxy_url.clone(),
            collection.timeouts.upstream_connect_timeout_ms,
            collection.timeouts.request_timeout_ms,
        )
        .map_err(|e| fail(500, "client_error", e))?;

        let mut auth_json = match decrypt_secret(&selected.encrypted_auth_json, &master_key)
            .and_then(|bytes| String::from_utf8(bytes).map_err(display_err))
        {
            Ok(s) => s,
            Err(err) => {
                hard_excluded.insert(selected.id.clone());
                if mark_account_model_failure(
                    &selected.id,
                    Some(&upstream_model),
                    None,
                    "credential_error",
                    &err,
                    collection.disable_cooling,
                    collection.transient_cooldown_ms,
                    FailureCooldownOptions::default(),
                ) {
                    let _ = app.emit("codex-service://updated", ());
                }
                attempt_records.push(json!({
                    "sequence": sequence,
                    "accountId": selected.id,
                    "alias": selected.alias,
                    "success": false,
                    "error": err
                }));
                last_failure = Some(ProxyFailure {
                    status: 500,
                    category: "credential_error".to_string(),
                    message: err,
                    account_id: selected.id.clone(),
                    account_alias: selected.alias.clone(),
                    account_email: selected.summary.email.clone().unwrap_or_default(),
                    requested_model: requested_model.clone(),
                    upstream_model: upstream_model.clone(),
                    session_id: session_id.clone(),
                    thread_id: thread_id.clone(),
                    attempts_json: None,
                });
                credential_attempts = credential_attempts.saturating_add(1);
                if credential_attempts >= max_attempts {
                    break;
                }
                continue;
            }
        };

        // OAuth 账号临近过期提前自动刷新
        if selected.api_config.is_none()
            && should_refresh_access_token(selected.summary.access_token_exp, 120)
        {
            if let Ok(refreshed) = refresh_oauth_profile_blocking(&app, &selected.id) {
                auth_json = refreshed;
            }
        }

        let attempt_started = Instant::now();
        let send_outcome = send_to_upstream(
            &app,
            &client,
            collection,
            api_key,
            &selected,
            &auth_json,
            client_protocol,
            &json_body,
            raw_body,
            headers,
            &identities,
            &upstream_model,
            client_streaming,
            strip_turn_state,
        );

        let UpstreamDispatchResult {
            status,
            headers: upstream_headers,
            body: mut upstream_resp_body,
            upstream_protocol,
            actual_upstream_model,
        } = match send_outcome {
            Ok(res) => res,
            Err(err_msg) => {
                // 对齐 cockpit-tools：共享网络/传输/连接超时不是坏凭据，绝不把账号打进冷却！
                // 若当前命中的是会话亲和账号，先重建连接并在原账号重试 1 次以保住 Prompt Cache，
                // 失败后再切换到池中其他可用账号；若无其他账号则继续对同账号做有界退避重试。
                invalidate_upstream_client(&client_key, is_probable_h2_transport_error(&err_msg));
                let prefer_affinity_retry = should_retry_same_affinity_account_on_network_error(
                    &selected.id,
                    session_bound_account.as_deref(),
                    preferred_turn_state_account.as_deref(),
                    tried_other_account,
                    same_account_network_retries,
                );
                let mut attempt_entry = json!({
                    "sequence": sequence,
                    "accountId": selected.id,
                    "alias": selected.alias,
                    "latencyMs": attempt_started.elapsed().as_millis() as u64,
                    "success": false,
                    "error": err_msg
                });
                if prefer_affinity_retry {
                    attempt_entry["note"] = json!("affinity_same_account_retry");
                }
                attempt_records.push(attempt_entry);
                last_failure = Some(ProxyFailure {
                    status: 502,
                    category: "network_error".to_string(),
                    message: err_msg,
                    account_id: selected.id.clone(),
                    account_alias: selected.alias.clone(),
                    account_email: selected.summary.email.clone().unwrap_or_default(),
                    requested_model: requested_model.clone(),
                    upstream_model: upstream_model.clone(),
                    session_id: session_id.clone(),
                    thread_id: thread_id.clone(),
                    attempts_json: None,
                });
                if prefer_affinity_retry {
                    let delay_ms = SAME_ACCOUNT_NETWORK_RETRY_DELAYS_MS
                        [usize::from(same_account_network_retries)];
                    same_account_network_retries = same_account_network_retries.saturating_add(1);
                    attempted.remove(&selected.id);
                    drop(conn_guard);
                    thread::sleep(Duration::from_millis(delay_ms));
                    skip_next_retry_sleep = true;
                    continue;
                }
                let has_alternate = credential_attempts + 1 < max_attempts
                    && select_upstream_account(
                        collection,
                        api_key,
                        &current_store.profiles,
                        &upstream_model,
                        session_id.as_deref(),
                        None,
                        &attempted,
                        is_image,
                    )
                    .is_ok();
                if has_alternate {
                    credential_attempts = credential_attempts.saturating_add(1);
                    continue;
                }
                if same_account_network_retries < MAX_SAME_ACCOUNT_NETWORK_RETRIES {
                    let delay_ms = SAME_ACCOUNT_NETWORK_RETRY_DELAYS_MS
                        [usize::from(same_account_network_retries)];
                    same_account_network_retries = same_account_network_retries.saturating_add(1);
                    attempted.remove(&selected.id);
                    drop(conn_guard);
                    thread::sleep(Duration::from_millis(delay_ms));
                    skip_next_retry_sleep = true;
                    continue;
                }
                break;
            }
        };

        // 401/403 且是 OAuth 账号时，每个账号优先尝试刷新 Token 重试一次
        if matches!(status, 401 | 403)
            && selected.api_config.is_none()
            && !token_refreshed_ids.contains(&selected.id)
            && refresh_oauth_profile_blocking(&app, &selected.id).is_ok()
        {
            token_refreshed_ids.insert(selected.id.clone());
            attempted.remove(&selected.id);
            attempt_records.push(json!({
                "sequence": sequence,
                "accountId": selected.id,
                "alias": selected.alias,
                "status": status,
                "note": "token_refreshed_retry"
            }));
            skip_next_retry_sleep = true;
            continue;
        }

        // 401/403 刷新失败（或非 OAuth）时，若池中还有其他可用账号，记录 60s 软冷却并切号重试
        if matches!(status, 401 | 403)
            && credential_attempts + 1 < max_attempts
            && select_upstream_account(
                collection,
                api_key,
                &current_store.profiles,
                &upstream_model,
                session_id.as_deref(),
                None,
                &attempted,
                is_image,
            )
            .is_ok()
        {
            let mut err_bytes = Vec::new();
            let _ = (&mut upstream_resp_body)
                .take(MAX_ERROR_BODY_BYTES as u64)
                .read_to_end(&mut err_bytes);
            let err_summary = summarize_http_error(&err_bytes, status);
            hard_excluded.insert(selected.id.clone());
            if mark_account_model_failure(
                &selected.id,
                Some(&upstream_model),
                Some(status),
                "auth_error",
                &err_summary,
                collection.disable_cooling,
                collection.transient_cooldown_ms,
                FailureCooldownOptions::default(),
            ) {
                let _ = app.emit("codex-service://updated", ());
            }
            demote_turn_state_owners_for_account(&identities.incoming_turn_states, &selected.id);
            attempt_records.push(json!({
                "sequence": sequence,
                "accountId": selected.id,
                "alias": selected.alias,
                "status": status,
                "latencyMs": attempt_started.elapsed().as_millis() as u64,
                "success": false,
                "error": err_summary
            }));
            last_failure = Some(ProxyFailure {
                status,
                category: format!("http_{status}"),
                message: err_summary,
                account_id: selected.id.clone(),
                account_alias: selected.alias.clone(),
                account_email: selected.summary.email.clone().unwrap_or_default(),
                requested_model: requested_model.clone(),
                upstream_model: actual_upstream_model,
                session_id: session_id.clone(),
                thread_id: thread_id.clone(),
                attempts_json: None,
            });
            credential_attempts = credential_attempts.saturating_add(1);
            continue;
        }

        // 可重试状态码（408 / 429 / 500 / 502 / 503 / 504 / 529）时按精确分类写入模型/账号冷却并切换下一账号；
        // 若为过载/5xx 且首轮候选已耗尽，则在 25 秒恢复窗口内执行最多 3 轮指数退避重试（对齐 cockpit-tools `overload.rs`）。
        if matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 529) {
            let has_round_alternate = credential_attempts + 1 < max_attempts
                && select_upstream_account(
                    collection,
                    api_key,
                    &current_store.profiles,
                    &upstream_model,
                    session_id.as_deref(),
                    None,
                    &attempted,
                    is_image,
                )
                .is_ok();
            let is_http_overload_status = matches!(status, 408 | 500 | 502 | 503 | 504 | 529);
            let can_overload_round = is_http_overload_status
                && overload_recovery_rounds < MAX_OVERLOAD_RECOVERY_ROUNDS
                && overload_recovery_started
                    .is_none_or(|t0| (t0.elapsed().as_millis() as u64) < OVERLOAD_RECOVERY_WINDOW_MS);
            if has_round_alternate || can_overload_round {
                let retry_after_hdr = header_retry_after_str(&upstream_headers);
                let mut err_bytes = Vec::new();
                let _ = (&mut upstream_resp_body)
                    .take(MAX_ERROR_BODY_BYTES as u64)
                    .read_to_end(&mut err_bytes);
                let err_summary = summarize_http_error(&err_bytes, status);
                let cooldown_opts = classify_upstream_failure_cooldown(
                    status,
                    retry_after_hdr.as_deref(),
                    &err_bytes,
                    now_ms(),
                );
                let category = if status == 429 && cooldown_opts.confirmed_quota {
                    "quota_exhausted"
                } else if status == 429 {
                    "rate_limited"
                } else {
                    "upstream_overloaded"
                };
                if cooldown_opts.confirmed_quota {
                    hard_excluded.insert(selected.id.clone());
                }
                if mark_account_model_failure(
                    &selected.id,
                    Some(&upstream_model),
                    Some(status),
                    category,
                    &err_summary,
                    collection.disable_cooling,
                    collection.transient_cooldown_ms,
                    cooldown_opts,
                ) {
                    let _ = app.emit("codex-service://updated", ());
                }
                demote_turn_state_owners_for_account(&identities.incoming_turn_states, &selected.id);
                if is_http_overload_status || cooldown_opts.transient_rate_limit {
                    invalidate_upstream_client(&client_key, false);
                }
                if cooldown_opts.confirmed_quota && selected.api_config.is_none() {
                    trigger_quota_probe_for_account_debounced(app.clone(), selected.id.clone());
                }
                if let Some(ref key) = session_id {
                    clear_session_affinity_if_owner(Some(key), &selected.id);
                    delete_session_affinity_if_owner(&app, key, &selected.id);
                }
                let mut attempt_entry = json!({
                    "sequence": sequence,
                    "accountId": selected.id,
                    "alias": selected.alias,
                    "status": status,
                    "latencyMs": attempt_started.elapsed().as_millis() as u64,
                    "success": false,
                    "error": err_summary
                });
                last_failure = Some(ProxyFailure {
                    status,
                    category: category.to_string(),
                    message: err_summary,
                    account_id: selected.id.clone(),
                    account_alias: selected.alias.clone(),
                    account_email: selected.summary.email.clone().unwrap_or_default(),
                    requested_model: requested_model.clone(),
                    upstream_model: actual_upstream_model,
                    session_id: session_id.clone(),
                    thread_id: thread_id.clone(),
                    attempts_json: None,
                });
                if has_round_alternate {
                    attempt_records.push(attempt_entry);
                    credential_attempts = credential_attempts.saturating_add(1);
                    drop(conn_guard);
                    continue;
                }
                if is_http_overload_status || cooldown_opts.transient_rate_limit {
                    let rec_start = *overload_recovery_started.get_or_insert_with(Instant::now);
                    let elapsed_ms = rec_start.elapsed().as_millis() as u64;
                    if let Some(delay_ms) = compute_overload_recovery_delay_ms(
                        overload_recovery_rounds,
                        elapsed_ms,
                        rand::random::<u8>(),
                    ) && select_upstream_account(
                        collection,
                        api_key,
                        &current_store.profiles,
                        &upstream_model,
                        session_id.as_deref(),
                        None,
                        &hard_excluded,
                        is_image,
                    )
                    .is_ok()
                    {
                        attempt_entry["note"] = json!(format!(
                            "overload_backoff_round_{}",
                            overload_recovery_rounds + 1
                        ));
                        attempt_records.push(attempt_entry);
                        overload_recovery_rounds = overload_recovery_rounds.saturating_add(1);
                        attempted = hard_excluded.clone();
                        credential_attempts = 0;
                        drop(conn_guard);
                        thread::sleep(Duration::from_millis(delay_ms));
                        skip_next_retry_sleep = true;
                        continue;
                    }
                }
                attempt_records.push(attempt_entry);
                drop(conn_guard);
                break;
            }
        }

        let upstream_ct_raw = upstream_headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let upstream_is_sse = upstream_ct_raw.to_ascii_lowercase().contains("text/event-stream");
        let expect_responses_sse = (upstream_protocol == "codex_oauth_responses"
            && client_protocol != ClientProtocol::ResponsesCompact)
            || (upstream_protocol == "provider_responses" && upstream_is_sse);
        let sse_idle_timeout = Duration::from_millis(
            collection
                .timeouts
                .stream_idle_timeout_ms
                .clamp(MIN_SSE_IDLE_TIMEOUT_MS, MAX_SSE_IDLE_TIMEOUT_MS),
        );
        let has_alternate_for_failover = credential_attempts + 1 < max_attempts
            && select_upstream_account(
                collection,
                api_key,
                &current_store.profiles,
                &upstream_model,
                session_id.as_deref(),
                None,
                &attempted,
                is_image,
            )
            .is_ok();
        let can_overload_recover = overload_recovery_rounds < MAX_OVERLOAD_RECOVERY_ROUNDS
            && overload_recovery_started
                .is_none_or(|t0| (t0.elapsed().as_millis() as u64) < OVERLOAD_RECOVERY_WINDOW_MS);
        let can_retry_transport = has_alternate_for_failover
            || same_account_network_retries < MAX_SAME_ACCOUNT_NETWORK_RETRIES;
        let peek_skip_reason: Option<String> = if status >= 400 {
            Some("http_error".to_string())
        } else if is_image {
            Some("image".to_string())
        } else if collection.immediate_sse_response {
            Some("immediate_sse".to_string())
        } else if !expect_responses_sse {
            Some(format!("non_sse:{upstream_protocol}:{upstream_ct_raw}"))
        } else if !has_alternate_for_failover && !can_retry_transport && !can_overload_recover {
            Some(format!("retry_budget:{credential_attempts}/{max_attempts}"))
        } else {
            None
        };
        let already_idle_guarded = status < 400 && !is_image && (expect_responses_sse || upstream_is_sse);
        let mut raw_upstream: Box<dyn Read + Send> = if already_idle_guarded {
            IdleGuardedSseReader::wrap(upstream_resp_body, SSE_KEEPALIVE_INTERVAL, sse_idle_timeout)
        } else {
            upstream_resp_body
        };
        let (upstream_body, peek_trace): (Box<dyn Read + Send>, Option<String>) =
            if peek_skip_reason.is_none() {
                match peek_upstream_sse_before_commit(raw_upstream.as_mut(), attempt_started, now_ms)
                {
                    SsePeekOutcome::RetryableFailure {
                        status: synth_status,
                        category,
                        message,
                        cooldown_opts,
                        raw_prefix,
                    } => {
                        let is_overload_like =
                            matches!(category, "upstream_overloaded" | "empty_completion")
                                || cooldown_opts.transient_rate_limit;
                        if cooldown_opts.confirmed_quota {
                            hard_excluded.insert(selected.id.clone());
                        }
                        if has_alternate_for_failover {
                            if mark_account_model_failure(
                                &selected.id,
                                Some(&upstream_model),
                                Some(synth_status),
                                category,
                                &message,
                                collection.disable_cooling,
                                collection.transient_cooldown_ms,
                                cooldown_opts,
                            ) {
                                let _ = app.emit("codex-service://updated", ());
                            }
                            demote_turn_state_owners_for_account(
                                &identities.incoming_turn_states,
                                &selected.id,
                            );
                            if is_overload_like {
                                invalidate_upstream_client(&client_key, false);
                            }
                            if cooldown_opts.confirmed_quota && selected.api_config.is_none() {
                                trigger_quota_probe_for_account_debounced(
                                    app.clone(),
                                    selected.id.clone(),
                                );
                            }
                            if let Some(ref key) = session_id {
                                clear_session_affinity_if_owner(Some(key), &selected.id);
                                delete_session_affinity_if_owner(&app, key, &selected.id);
                            }
                            let mut entry = json!({
                                "sequence": sequence,
                                "accountId": selected.id,
                                "alias": selected.alias,
                                "status": synth_status,
                                "httpStatus": status,
                                "latencyMs": attempt_started.elapsed().as_millis() as u64,
                                "success": false,
                                "error": message,
                                "note": "pre_output_sse_failover"
                            });
                            if let Some(ms) = cooldown_opts.retry_after_ms {
                                entry["cooldownMs"] = json!(ms);
                            }
                            let _ = raw_prefix;
                            attempt_records.push(entry);
                            last_failure = Some(ProxyFailure {
                                status: synth_status,
                                category: category.to_string(),
                                message,
                                account_id: selected.id.clone(),
                                account_alias: selected.alias.clone(),
                                account_email: selected.summary.email.clone().unwrap_or_default(),
                                requested_model: requested_model.clone(),
                                upstream_model: actual_upstream_model,
                                session_id: session_id.clone(),
                                thread_id: thread_id.clone(),
                                attempts_json: None,
                            });
                            credential_attempts = credential_attempts.saturating_add(1);
                            drop(conn_guard);
                            continue;
                        }
                        // 首轮备用账号已用完时，若属服务端过载/瞬时限流且处于 25 秒恢复窗口内，
                        // 执行退避 + 抖动后重置非额度耗尽账号集合再尝试一轮（对齐 cockpit-tools `overload.rs`）。
                        if is_overload_like && can_overload_recover {
                            let rec_start =
                                *overload_recovery_started.get_or_insert_with(Instant::now);
                            let elapsed_ms = rec_start.elapsed().as_millis() as u64;
                            if let Some(delay_ms) = compute_overload_recovery_delay_ms(
                                overload_recovery_rounds,
                                elapsed_ms,
                                rand::random::<u8>(),
                            ) {
                                if mark_account_model_failure(
                                    &selected.id,
                                    Some(&upstream_model),
                                    Some(synth_status),
                                    category,
                                    &message,
                                    collection.disable_cooling,
                                    collection.transient_cooldown_ms,
                                    cooldown_opts,
                                ) {
                                    let _ = app.emit("codex-service://updated", ());
                                }
                                demote_turn_state_owners_for_account(
                                    &identities.incoming_turn_states,
                                    &selected.id,
                                );
                                invalidate_upstream_client(&client_key, false);
                                if let Some(ref key) = session_id {
                                    clear_session_affinity_if_owner(Some(key), &selected.id);
                                    delete_session_affinity_if_owner(&app, key, &selected.id);
                                }
                                if select_upstream_account(
                                    collection,
                                    api_key,
                                    &current_store.profiles,
                                    &upstream_model,
                                    session_id.as_deref(),
                                    None,
                                    &hard_excluded,
                                    is_image,
                                )
                                .is_ok()
                                {
                                    let mut entry = json!({
                                        "sequence": sequence,
                                        "accountId": selected.id,
                                        "alias": selected.alias,
                                        "status": synth_status,
                                        "httpStatus": status,
                                        "latencyMs": attempt_started.elapsed().as_millis() as u64,
                                        "success": false,
                                        "error": message,
                                        "note": format!(
                                            "pre_output_sse_overload_backoff_round_{}",
                                            overload_recovery_rounds + 1
                                        )
                                    });
                                    if let Some(ms) = cooldown_opts.retry_after_ms {
                                        entry["cooldownMs"] = json!(ms);
                                    }
                                    attempt_records.push(entry);
                                    last_failure = Some(ProxyFailure {
                                        status: synth_status,
                                        category: category.to_string(),
                                        message,
                                        account_id: selected.id.clone(),
                                        account_alias: selected.alias.clone(),
                                        account_email: selected
                                            .summary
                                            .email
                                            .clone()
                                            .unwrap_or_default(),
                                        requested_model: requested_model.clone(),
                                        upstream_model: actual_upstream_model,
                                        session_id: session_id.clone(),
                                        thread_id: thread_id.clone(),
                                        attempts_json: None,
                                    });
                                    overload_recovery_rounds =
                                        overload_recovery_rounds.saturating_add(1);
                                    attempted = hard_excluded.clone();
                                    credential_attempts = 0;
                                    drop(conn_guard);
                                    thread::sleep(Duration::from_millis(delay_ms));
                                    skip_next_retry_sleep = true;
                                    continue;
                                }
                            }
                        }
                        let len = raw_prefix.len();
                        (
                            Box::new(Cursor::new(raw_prefix).chain(raw_upstream)),
                            Some(format!("passthrough:no_alternate:{len}B")),
                        )
                    }
                    SsePeekOutcome::TransportError(err_msg) => {
                        // 首条实际输出前出现断流或空闲超时：立即驱逐坏连接池（必要时降级 HTTP/1.1），
                        // 优先在原亲和账号重建连接重试 1 次保住 Prompt Cache，否则切到备用账号。
                        invalidate_upstream_client(
                            &client_key,
                            is_probable_h2_transport_error(&err_msg),
                        );
                        let prefer_affinity_retry =
                            should_retry_same_affinity_account_on_network_error(
                                &selected.id,
                                session_bound_account.as_deref(),
                                preferred_turn_state_account.as_deref(),
                                tried_other_account,
                                same_account_network_retries,
                            );
                        let note = if prefer_affinity_retry {
                            "pre_output_sse_affinity_retry"
                        } else if has_alternate_for_failover {
                            "pre_output_sse_transport_failover"
                        } else {
                            "pre_output_sse_same_account_retry"
                        };
                        attempt_records.push(json!({
                            "sequence": sequence,
                            "accountId": selected.id,
                            "alias": selected.alias,
                            "status": 502,
                            "httpStatus": status,
                            "latencyMs": attempt_started.elapsed().as_millis() as u64,
                            "success": false,
                            "error": err_msg,
                            "note": note
                        }));
                        last_failure = Some(ProxyFailure {
                            status: 502,
                            category: "stream_transport_error".to_string(),
                            message: err_msg,
                            account_id: selected.id.clone(),
                            account_alias: selected.alias.clone(),
                            account_email: selected.summary.email.clone().unwrap_or_default(),
                            requested_model: requested_model.clone(),
                            upstream_model: actual_upstream_model,
                            session_id: session_id.clone(),
                            thread_id: thread_id.clone(),
                            attempts_json: None,
                        });
                        if prefer_affinity_retry {
                            let delay_ms = SAME_ACCOUNT_NETWORK_RETRY_DELAYS_MS
                                [usize::from(same_account_network_retries)];
                            same_account_network_retries =
                                same_account_network_retries.saturating_add(1);
                            attempted.remove(&selected.id);
                            drop(conn_guard);
                            thread::sleep(Duration::from_millis(delay_ms));
                            skip_next_retry_sleep = true;
                            continue;
                        }
                        if has_alternate_for_failover {
                            credential_attempts = credential_attempts.saturating_add(1);
                            drop(conn_guard);
                            continue;
                        }
                        if same_account_network_retries < MAX_SAME_ACCOUNT_NETWORK_RETRIES {
                            let delay_ms = SAME_ACCOUNT_NETWORK_RETRY_DELAYS_MS
                                [usize::from(same_account_network_retries)];
                            same_account_network_retries =
                                same_account_network_retries.saturating_add(1);
                            attempted.remove(&selected.id);
                            drop(conn_guard);
                            thread::sleep(Duration::from_millis(delay_ms));
                            skip_next_retry_sleep = true;
                            continue;
                        }
                        drop(conn_guard);
                        break;
                    }
                    SsePeekOutcome::Ready { prefix, reason } => {
                        let len = prefix.len();
                        (
                            Box::new(Cursor::new(prefix).chain(raw_upstream)),
                            Some(format!("ready:{reason}:{len}B")),
                        )
                    }
                }
            } else {
                (raw_upstream, peek_skip_reason.map(|r| format!("skip:{r}")))
            };

        // 成功或不可重试的确定响应 -> 绑定并持久化会话亲和、记录上游 x-codex-turn-state 归属并构建返回流
        if status < 400 && !is_image {
            if collection.session_affinity
                && let Some(ref key) = session_id
                && let Some(expires_at_ms) = bind_session_affinity(
                    Some(key),
                    &selected.id,
                    collection.session_affinity_ttl_ms,
                )
            {
                save_session_affinity(&app, key, &selected.id, expires_at_ms);
            }
            for value in upstream_headers.get_all(TURN_STATE_HEADER) {
                if let Ok(token) = value.to_str() {
                    record_turn_state_owner(token, &selected.id);
                }
            }
            demote_turn_state_owners_other_than(&identities.incoming_turn_states, &selected.id);
        }

        let fallback_note = (sequence > 1).then(|| {
            if tried_other_account {
                format!("故障转移（第 {sequence} 次尝试）")
            } else {
                format!("重试恢复（第 {sequence} 次尝试）")
            }
        });
        let mut final_attempt = json!({
            "sequence": sequence,
            "accountId": selected.id,
            "alias": selected.alias,
            "status": status,
            "latencyMs": attempt_started.elapsed().as_millis() as u64,
            "success": status < 400
        });
        if let Some(trace) = peek_trace {
            final_attempt["peek"] = json!(trace);
        }
        attempt_records.push(final_attempt);

        let estimated_input_tokens = (!is_image)
            .then(|| estimate_request_input_tokens(raw_body))
            .flatten();

        return build_client_response(
            app,
            collection.clone(),
            api_key.clone(),
            selected,
            conn_guard,
            client_key,
            status,
            upstream_headers,
            upstream_body,
            already_idle_guarded,
            client_protocol,
            upstream_protocol,
            requested_model,
            actual_upstream_model,
            effective_effort,
            client_streaming,
            request_id.to_string(),
            client_request_id.map(ToString::to_string),
            session_id,
            thread_id,
            peer_ip.to_string(),
            fallback_note,
            collection
                .request_payload_logging
                .then(|| String::from_utf8_lossy(raw_body).into_owned()),
            serde_json::to_string(&attempt_records).ok(),
            identities.incoming_turn_states.clone(),
            estimated_input_tokens,
            started,
        );
    }

    if let Some(mut prev) = last_failure {
        prev.attempts_json = serde_json::to_string(&attempt_records).ok();
        return Err(prev);
    }
    Err(fail(503, "no_available_account", "没有可用的上游账号".to_string()))
}

fn filter_provider_forward_headers(
    client_headers: &[(String, String)],
    strip_turn_state: bool,
    keep_anthropic_headers: bool,
) -> Vec<(String, String)> {
    let connection_scoped = connection_scoped_headers(client_headers);
    client_headers
        .iter()
        .filter_map(|(name, value)| {
            let lower = name.to_ascii_lowercase();
            if !should_forward_request_header(&lower, &connection_scoped) {
                return None;
            }
            if lower == LITE_HEADER {
                return None;
            }
            if strip_turn_state && lower == TURN_STATE_HEADER {
                return None;
            }
            if !keep_anthropic_headers && lower.starts_with("anthropic-") {
                return None;
            }
            Some((lower, value.clone()))
        })
        .collect()
}

struct UpstreamDispatchResult {
    status: u16,
    headers: reqwest::header::HeaderMap,
    body: Box<dyn Read + Send>,
    upstream_protocol: String,
    actual_upstream_model: String,
}

fn wrap_upstream_response(
    resp: reqwest::blocking::Response,
    upstream_protocol: String,
    actual_upstream_model: String,
) -> UpstreamDispatchResult {
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    UpstreamDispatchResult {
        status,
        headers,
        body: Box::new(resp),
        upstream_protocol,
        actual_upstream_model,
    }
}

#[allow(clippy::too_many_arguments)]
fn send_to_upstream(
    app: &AppHandle,
    client: &Client,
    collection: &CodexServiceCollection,
    api_key_record: &ServiceApiKey,
    profile: &AccountProfile,
    auth_json: &str,
    client_protocol: ClientProtocol,
    json_body: &Value,
    raw_body: &[u8],
    client_headers: &[(String, String)],
    identities: &RequestIdentities,
    upstream_model: &str,
    client_streaming: bool,
    strip_turn_state: bool,
) -> Result<UpstreamDispatchResult, String> {
    let auth: Value = serde_json::from_str(auth_json).map_err(display_err)?;

    // 分支 A：第三方 API Key 供应商账号
    if let Some(api_cfg) = &profile.api_config {
        let api_key = auth
            .get("OPENAI_API_KEY")
            .and_then(Value::as_str)
            .ok_or_else(|| "API 账号缺少 OPENAI_API_KEY".to_string())?;
        let base = api_cfg.base_url.trim_end_matches('/');
        let target_model = if api_cfg.model.trim().is_empty() {
            upstream_model.to_string()
        } else {
            api_cfg.model.clone()
        };

        // 如果客户端协议和上游原生协议一致，直接透传（最高保真）
        if client_protocol == ClientProtocol::ImageGeneration {
            let url = format!("{base}/images/generations");
            let resp = client
                .post(&url)
                .bearer_auth(api_key)
                .header("content-type", "application/json")
                .body(raw_body.to_vec())
                .send()
                .map_err(|e| format!("上游图片请求失败：{e}"))?;
            return Ok(wrap_upstream_response(resp, "images".to_string(), target_model));
        }

        if client_protocol == ClientProtocol::ChatCompletions
            && api_cfg.wire_api == "chat_completions"
        {
            let mut body = json_body.clone();
            body["model"] = Value::String(target_model.clone());
            let mut forwarded = filter_provider_forward_headers(client_headers, strip_turn_state, false);
            if strip_turn_state {
                strip_turn_state_from_headers_and_body(&mut forwarded, &mut body);
            }
            let url = format!("{base}/chat/completions");
            let req = apply_header_pairs(client.post(&url), &forwarded)
                .bearer_auth(api_key)
                .header("content-type", "application/json")
                .header(
                    "accept",
                    if client_streaming {
                        "text/event-stream"
                    } else {
                        "application/json"
                    },
                );
            let resp = req
                .json(&body)
                .send()
                .map_err(|e| format!("上游 Chat 请求失败：{e}"))?;
            return Ok(wrap_upstream_response(
                resp,
                "chat_completions_direct".to_string(),
                target_model,
            ));
        }

        if client_protocol == ClientProtocol::AnthropicMessages
            && api_cfg.wire_api == "anthropic_messages"
        {
            let mut body = json_body.clone();
            body["model"] = Value::String(target_model.clone());
            // 保留客户端传入的 anthropic-version / anthropic-beta（如 prompt-caching 特性头）
            let mut forwarded = filter_provider_forward_headers(client_headers, strip_turn_state, true);
            if !forwarded.iter().any(|(k, v)| k == "anthropic-version" && !v.trim().is_empty()) {
                forwarded.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
            }
            let url = if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            };
            let req = apply_header_pairs(client.post(&url), &forwarded)
                .header("x-api-key", api_key)
                .header("content-type", "application/json")
                .header(
                    "accept",
                    if client_streaming {
                        "text/event-stream"
                    } else {
                        "application/json"
                    },
                );
            let resp = req
                .json(&body)
                .send()
                .map_err(|e| format!("上游 Anthropic 请求失败：{e}"))?;
            return Ok(wrap_upstream_response(
                resp,
                "anthropic_direct".to_string(),
                target_model,
            ));
        }

        // 其余组合：统一经 Responses 中间格式 + 现有 routing_protocol 转换到目标供应商协议
        let mut responses_body = match client_protocol {
            ClientProtocol::ChatCompletions => chat_request_to_responses(json_body, &target_model)?,
            ClientProtocol::AnthropicMessages => anthropic_request_to_responses(json_body, &target_model)?,
            _ => json_body.clone(),
        };
        if client_protocol == ClientProtocol::Responses {
            responses_body["stream"] = Value::Bool(client_streaming);
        }
        let mut forwarded = filter_provider_forward_headers(
            client_headers,
            strip_turn_state,
            api_cfg.wire_api == "anthropic_messages",
        );
        if strip_turn_state {
            strip_turn_state_from_headers_and_body(&mut forwarded, &mut responses_body);
        }
        let prepared = routing_protocol::prepare_api_request(
            &api_cfg.provider_id,
            &api_cfg.base_url,
            &target_model,
            &api_cfg.wire_api,
            responses_body,
        )?;
        let mut req = apply_header_pairs(client.post(&prepared.endpoint), &forwarded)
            .header("content-type", "application/json")
            .header(
                "accept",
                if prepared.streaming {
                    "text/event-stream"
                } else {
                    "application/json"
                },
            );
        req = if prepared.protocol == routing_protocol::WireProtocol::AnthropicMessages {
            if !forwarded.iter().any(|(k, v)| k == "anthropic-version" && !v.trim().is_empty()) {
                req = req.header("anthropic-version", "2023-06-01");
            }
            req.header("x-api-key", api_key)
        } else {
            req.bearer_auth(api_key)
        };
        let resp = req
            .body(prepared.body)
            .send()
            .map_err(|e| format!("上游 API 请求失败：{e}"))?;
        return Ok(wrap_upstream_response(
            resp,
            format!("provider_{}", prepared.protocol.canonical()),
            target_model,
        ));
    }

    // 分支 B：ChatGPT Codex OAuth 账号（账号级会话隔离 + 独立安装 ID + zstd 请求压缩）
    let effective_speed = collection
        .account_speeds
        .get(&profile.id)
        .copied()
        .unwrap_or(collection.default_speed_tier);

    let (mut outbound_headers, mut responses_body, accept) = prepare_codex_oauth_upstream_request(
        client_protocol,
        json_body,
        client_headers,
        identities,
        &api_key_record.id,
        &profile.id,
        upstream_model,
        effective_speed,
        strip_turn_state,
    )?;

    // 1. 账号级会话/线程/窗口/缓存键隔离映射（同账号稳定命中 Prompt Cache，跨号完全隔离）
    if collection.session_identity_mapping {
        identity::rewrite_session_identities_for_account(
            app,
            &api_key_record.id,
            profile,
            &mut outbound_headers,
            &mut responses_body,
        );
    }

    // 2. 账号级持久化独立 x-codex-installation-id（覆盖 Header、body 与 turn metadata）
    if let Ok(installation_id) = identity::resolve_account_installation_id(app, profile) {
        identity::apply_account_installation_id(
            &installation_id,
            &mut outbound_headers,
            &mut responses_body,
        );
    }

    let url = if client_protocol == ClientProtocol::ResponsesCompact {
        CHATGPT_CODEX_COMPACT_URL
    } else {
        CHATGPT_CODEX_RESPONSES_URL
    };

    let plain_bytes =
        serde_json::to_vec(&responses_body).map_err(|e| format!("序列化上游请求体失败：{e}"))?;
    let build_codex_req = |body: Vec<u8>, compressed: bool| -> Result<reqwest::blocking::RequestBuilder, String> {
        let mut req = apply_header_pairs(client.post(url), &outbound_headers)
            .header("content-type", "application/json")
            .header("accept", accept);
        if compressed {
            req = req.header("content-encoding", "zstd");
        }
        Ok(authenticate_codex_oauth_request(req, profile, &auth)?.body(body))
    };

    if let Some(compressed_bytes) = maybe_compress_codex_request_body(&responses_body, &plain_bytes) {
        let mut resp = build_codex_req(compressed_bytes, true)?
            .send()
            .map_err(|e| format!("请求 ChatGPT Codex 上游失败：{}", format_error_chain(&e)))?;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let is_sse = headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
        if matches!(status, 400 | 415) && !is_sse {
            let mut prefix = Vec::new();
            let _ = (&mut resp).take(64 * 1024).read_to_end(&mut prefix);
            if is_zstd_request_rejection(status, &prefix) {
                let fallback_resp = build_codex_req(plain_bytes, false)?
                    .send()
                    .map_err(|e| format!("请求 ChatGPT Codex 上游失败：{}", format_error_chain(&e)))?;
                return Ok(wrap_upstream_response(
                    fallback_resp,
                    "codex_oauth_responses".to_string(),
                    upstream_model.to_string(),
                ));
            }
            return Ok(UpstreamDispatchResult {
                status,
                headers,
                body: Box::new(Cursor::new(prefix).chain(resp)),
                upstream_protocol: "codex_oauth_responses".to_string(),
                actual_upstream_model: upstream_model.to_string(),
            });
        }
        return Ok(UpstreamDispatchResult {
            status,
            headers,
            body: Box::new(resp),
            upstream_protocol: "codex_oauth_responses".to_string(),
            actual_upstream_model: upstream_model.to_string(),
        });
    }

    let resp = build_codex_req(plain_bytes, false)?
        .send()
        .map_err(|e| format!("请求 ChatGPT Codex 上游失败：{}", format_error_chain(&e)))?;

    Ok(wrap_upstream_response(
        resp,
        "codex_oauth_responses".to_string(),
        upstream_model.to_string(),
    ))
}

/// 为官方 Codex 请求附加 OAuth 凭据与账号标识。
pub(super) fn authenticate_codex_oauth_request(
    request: reqwest::blocking::RequestBuilder,
    profile: &AccountProfile,
    auth: &Value,
) -> Result<reqwest::blocking::RequestBuilder, String> {
    let access_token = auth
        .pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "OAuth 账号缺少 access_token".to_string())?;
    let request = request.bearer_auth(access_token);
    let account_id = profile
        .summary
        .account_id
        .as_deref()
        .or_else(|| auth.pointer("/tokens/account_id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty());
    Ok(match account_id {
        Some(id) => request.header("chatgpt-account-id", id),
        None => request,
    })
}

fn summarize_http_error(body: &[u8], status: u16) -> String {
    if let Ok(val) = serde_json::from_slice::<Value>(body) {
        if let Some(msg) = val
            .pointer("/error/message")
            .or_else(|| val.get("detail"))
            .or_else(|| val.get("message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return msg.chars().take(360).collect();
        }
    }
    let text = String::from_utf8_lossy(body).trim().to_string();
    if text.is_empty() {
        format!("上游返回 HTTP {status}")
    } else {
        text.chars().take(360).collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_client_response(
    app: AppHandle,
    collection: CodexServiceCollection,
    api_key: ServiceApiKey,
    profile: AccountProfile,
    conn_guard: ConnectionGuard,
    client_key: UpstreamClientKey,
    status: u16,
    upstream_headers: reqwest::header::HeaderMap,
    mut upstream: Box<dyn Read + Send>,
    already_idle_guarded: bool,
    client_protocol: ClientProtocol,
    upstream_protocol: String,
    requested_model: String,
    upstream_model: String,
    reasoning_effort: Option<String>,
    client_streaming: bool,
    request_id: String,
    client_request_id: Option<String>,
    session_id: Option<String>,
    thread_id: Option<String>,
    peer_ip: String,
    fallback_note: Option<String>,
    request_payload: Option<String>,
    attempts_json: Option<String>,
    incoming_turn_states: Vec<String>,
    estimated_input_tokens: Option<u64>,
    started: Instant,
) -> Result<Response<Box<dyn Read + Send>>, ProxyFailure> {
    let upstream_ct = upstream_headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string)
        .unwrap_or_default();

    let mut headers = cors_headers(None);
    // 透传上游非 hop-by-hop 响应头（关键：包含 x-codex-turn-state 粘性路由令牌、x-request-id、retry-after 等）
    headers.extend(collect_downstream_response_headers(&upstream_headers));
    for (k, v) in [
        ("x-wishbox-request-id", request_id.as_str()),
        ("x-wishbox-account-id", profile.id.as_str()),
        ("x-wishbox-account-alias", profile.alias.as_str()),
        ("x-wishbox-model", upstream_model.as_str()),
    ] {
        if let Ok(h) = Header::from_bytes(k.as_bytes(), v.as_bytes()) {
            headers.push(h);
        }
    }

    // 上游返回错误状态码：仅真实账号/上游状态码（401/402/403/408/429/5xx）写入冷却；400/普通 404/409/413/422 等请求级错误不冷却账号。
    if status >= 400 {
        let retry_after_hdr = header_retry_after_str(&upstream_headers);
        let mut body = Vec::new();
        let _ = (&mut upstream)
            .take(MAX_ERROR_BODY_BYTES as u64)
            .read_to_end(&mut body);
        let err_msg = summarize_http_error(&body, status);
        let cooldown_opts = classify_upstream_failure_cooldown(
            status,
            retry_after_hdr.as_deref(),
            &body,
            now_ms(),
        );
        let category = if status == 429 && cooldown_opts.confirmed_quota {
            "quota_exhausted"
        } else if status == 429 {
            "rate_limited"
        } else if matches!(status, 401 | 402 | 403) {
            "auth_error"
        } else {
            "upstream_http_error"
        };
        mark_account_model_failure(
            &profile.id,
            Some(&upstream_model),
            Some(status),
            category,
            &err_msg,
            collection.disable_cooling,
            collection.transient_cooldown_ms,
            cooldown_opts,
        );
        if matches!(status, 401 | 402 | 403 | 408 | 429 | 500..=599) {
            demote_turn_state_owners_for_account(&incoming_turn_states, &profile.id);
        }
        if matches!(status, 500..=599) || cooldown_opts.transient_rate_limit {
            invalidate_upstream_client(&client_key, false);
        }
        if cooldown_opts.confirmed_quota && profile.api_config.is_none() {
            trigger_quota_probe_for_account_debounced(app.clone(), profile.id.clone());
        }
        let ct = if upstream_ct.is_empty() {
            "application/json"
        } else {
            upstream_ct.as_str()
        };
        if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], ct.as_bytes()) {
            headers.push(h);
        }
        let reader = ObservedResponseReader::new(
            Box::new(Cursor::new(body)),
            app,
            collection,
            api_key,
            profile,
            conn_guard,
            client_protocol,
            upstream_protocol,
            requested_model,
            upstream_model,
            reasoning_effort,
            request_id,
            client_request_id,
            session_id,
            thread_id,
            peer_ip,
            fallback_note,
            request_payload,
            attempts_json,
            None,
            started,
            status,
            Some(err_msg),
        );
        return Ok(Response::new(
            StatusCode(status),
            headers,
            Box::new(reader) as Box<dyn Read + Send>,
            None,
            None,
        ));
    }

    // 决定响应体如何转换回客户端期望的格式
    let upstream_is_sse = upstream_ct.to_ascii_lowercase().contains("text/event-stream");
    let direct_passthrough = matches!(
        upstream_protocol.as_str(),
        "chat_completions_direct" | "anthropic_direct" | "images"
    );

    let (body_reader, content_type): (Box<dyn Read + Send>, &'static str) = if direct_passthrough {
        let ct = if upstream_is_sse {
            "text/event-stream; charset=utf-8"
        } else {
            "application/json; charset=utf-8"
        };
        (upstream, ct)
    } else if upstream_protocol == "provider_chat_completions"
        || upstream_protocol == "provider_anthropic_messages"
    {
        // 先转换成标准 Responses 格式
        let responses_reader: Box<dyn Read + Send> = if upstream_is_sse {
            if upstream_protocol == "provider_chat_completions" {
                routing_protocol::chat_sse_reader(upstream)
            } else {
                routing_anthropic::anthropic_sse_reader(upstream)
            }
        } else {
            let mut raw = Vec::new();
            let _ = (&mut upstream)
                .take(MAX_BUFFER_TRANSFORM_BYTES as u64)
                .read_to_end(&mut raw);
            let transformed = if upstream_protocol == "provider_chat_completions" {
                routing_protocol::transform_chat_response(&raw, Some(&upstream_ct), true)
            } else {
                routing_anthropic::transform_anthropic_response(&raw, Some(&upstream_ct), true)
            }
            .unwrap_or(routing_protocol::TransformedResponse {
                body: raw,
                content_type: "application/json",
            });
            Box::new(Cursor::new(transformed.body))
        };
        convert_responses_stream_for_client(
            responses_reader,
            client_protocol,
            client_streaming,
            &requested_model,
        )
    } else {
        // ChatGPT OAuth / Responses 上游（始终返回 Responses SSE 或 JSON）
        convert_responses_stream_for_client(
            upstream,
            client_protocol,
            client_streaming,
            &requested_model,
        )
    };

    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes()) {
        headers.push(h);
    }

    let guarded_reader: Box<dyn Read + Send> =
        if !already_idle_guarded && content_type.starts_with("text/event-stream") {
            let idle_timeout = Duration::from_millis(
                collection
                    .timeouts
                    .stream_idle_timeout_ms
                    .clamp(MIN_SSE_IDLE_TIMEOUT_MS, MAX_SSE_IDLE_TIMEOUT_MS),
            );
            IdleGuardedSseReader::wrap(body_reader, SSE_KEEPALIVE_INTERVAL, idle_timeout)
        } else {
            body_reader
        };

    let final_reader: Box<dyn Read + Send> =
        if collection.immediate_sse_response && content_type.starts_with("text/event-stream") {
            Box::new(Cursor::new(b": accepted\n\n".to_vec()).chain(guarded_reader))
        } else {
            guarded_reader
        };

    let observed = ObservedResponseReader::new(
        final_reader,
        app,
        collection,
        api_key,
        profile,
        conn_guard,
        client_protocol,
        upstream_protocol,
        requested_model,
        upstream_model,
        reasoning_effort,
        request_id,
        client_request_id,
        session_id,
        thread_id,
        peer_ip,
        fallback_note,
        request_payload,
        attempts_json,
        estimated_input_tokens,
        started,
        status,
        None,
    )
    .with_client_key(client_key)
    .with_incoming_turn_states(incoming_turn_states);

    Ok(Response::new(
        StatusCode(status),
        headers,
        Box::new(observed) as Box<dyn Read + Send>,
        None,
        None,
    ))
}

fn convert_responses_stream_for_client(
    responses_stream: Box<dyn Read + Send>,
    client_protocol: ClientProtocol,
    client_streaming: bool,
    requested_model: &str,
) -> (Box<dyn Read + Send>, &'static str) {
    match client_protocol {
        ClientProtocol::Responses | ClientProtocol::ResponsesCompact => {
            if client_streaming {
                (responses_stream, "text/event-stream; charset=utf-8")
            } else {
                let mut raw = Vec::new();
                let mut reader = responses_stream;
                let _ = (&mut reader)
                    .take(MAX_BUFFER_TRANSFORM_BYTES as u64)
                    .read_to_end(&mut raw);
                let agg = aggregate_responses_bytes(&raw, requested_model);
                let obj = agg.raw_response_obj.unwrap_or_else(|| {
                    json!({
                        "id": agg.id,
                        "object": "response",
                        "status": if agg.error.is_some() { "failed" } else { "completed" },
                        "model": requested_model,
                        "output": [{
                            "type": "message",
                            "role": "assistant",
                            "content": [{ "type": "output_text", "text": agg.text }]
                        }],
                        "usage": {
                            "input_tokens": agg.usage.input_tokens,
                            "output_tokens": agg.usage.output_tokens,
                            "total_tokens": agg.usage.total_tokens,
                            "input_tokens_details": { "cached_tokens": agg.usage.cached_tokens },
                            "output_tokens_details": { "reasoning_tokens": agg.usage.reasoning_tokens }
                        }
                    })
                });
                let bytes = serde_json::to_vec(&obj).unwrap_or(raw);
                (Box::new(Cursor::new(bytes)), "application/json; charset=utf-8")
            }
        }
        ClientProtocol::ChatCompletions => {
            if client_streaming {
                (
                    Box::new(ResponsesToChatSseReader::new(
                        responses_stream,
                        requested_model.to_string(),
                    )),
                    "text/event-stream; charset=utf-8",
                )
            } else {
                let mut raw = Vec::new();
                let mut reader = responses_stream;
                let _ = (&mut reader)
                    .take(MAX_BUFFER_TRANSFORM_BYTES as u64)
                    .read_to_end(&mut raw);
                let agg = aggregate_responses_bytes(&raw, requested_model);
                let chat = aggregated_to_chat_json(&agg, requested_model);
                let bytes = serde_json::to_vec(&chat).unwrap_or_default();
                (Box::new(Cursor::new(bytes)), "application/json; charset=utf-8")
            }
        }
        ClientProtocol::AnthropicMessages => {
            if client_streaming {
                (
                    Box::new(ResponsesToAnthropicSseReader::new(
                        responses_stream,
                        requested_model.to_string(),
                    )),
                    "text/event-stream; charset=utf-8",
                )
            } else {
                let mut raw = Vec::new();
                let mut reader = responses_stream;
                let _ = (&mut reader)
                    .take(MAX_BUFFER_TRANSFORM_BYTES as u64)
                    .read_to_end(&mut raw);
                let agg = aggregate_responses_bytes(&raw, requested_model);
                let msg = aggregated_to_anthropic_json(&agg, requested_model);
                let bytes = serde_json::to_vec(&msg).unwrap_or_default();
                (Box::new(Cursor::new(bytes)), "application/json; charset=utf-8")
            }
        }
        ClientProtocol::ImageGeneration | ClientProtocol::ImageEdit => {
            let mut raw = Vec::new();
            let mut reader = responses_stream;
            let _ = (&mut reader)
                .take(MAX_BUFFER_TRANSFORM_BYTES as u64)
                .read_to_end(&mut raw);
            (Box::new(Cursor::new(raw)), "application/json; charset=utf-8")
        }
    }
}

const MAX_COMPLETION_LINE_BYTES: usize = 64 * 1024;
const COMPLETION_TAIL_WINDOW_BYTES: usize = 128;
const CLIENT_ABORTED_ERROR_CATEGORY: &str = "client_aborted";
const CLIENT_ABORTED_ERROR_MESSAGE: &str = "客户端提前断开连接，响应流未完成";

/// 响应日志落库目标：生产环境经 `AppHandle` 落库并广播事件；单元测试直接写入临时目录。
enum ObservedLogSink {
    App(AppHandle),
    #[cfg(test)]
    Dir(std::path::PathBuf),
}

impl ObservedLogSink {
    fn persist(&self, record: NewRequestLogRecord, retention_days: u32, key_id: &str, added_tokens: u64, now: i64) {
        match self {
            Self::App(app) => {
                let _ = insert_request_log(app, record, retention_days);
                let _ = mutate_collection(app, |col| {
                    if let Some(k) = col.api_keys.iter_mut().find(|k| k.id == key_id) {
                        k.last_used_at = Some(now);
                        k.token_used = k.token_used.saturating_add(added_tokens);
                    }
                    Ok(())
                });
                let _ = app.emit("codex-service://updated", ());
            }
            #[cfg(test)]
            Self::Dir(dir) => {
                let _ = insert_request_log_in_dir(dir, record, retention_days);
                let _ = mutate_collection_in_dir(dir, |col| {
                    if let Some(k) = col.api_keys.iter_mut().find(|k| k.id == key_id) {
                        k.last_used_at = Some(now);
                        k.token_used = k.token_used.saturating_add(added_tokens);
                    }
                    Ok(())
                });
            }
        }
    }

    fn clear_session_affinity_if_owner(
        &self,
        session_key: Option<&str>,
        expected_account_id: &str,
    ) {
        let Some(key) = session_key.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        clear_session_affinity_if_owner(Some(key), expected_account_id);
        match self {
            Self::App(app) => delete_session_affinity_if_owner(app, key, expected_account_id),
            #[cfg(test)]
            Self::Dir(dir) => delete_session_affinity_if_owner_in_dir(dir, key, expected_account_id),
        }
    }
}

/// 轻量级响应流完成事件追踪器（与 `StreamUsageProbe` 配合使用，避免对超大单行重复缓冲或解析）。
#[derive(Debug, Default)]
struct StreamCompletionTracker {
    completed: bool,
    line_buf: Vec<u8>,
    oversized: bool,
    tail_buf: Vec<u8>,
}

impl StreamCompletionTracker {
    fn observe(&mut self, chunk: &[u8]) {
        if self.completed || chunk.is_empty() {
            return;
        }
        let mut slice = chunk;
        while !slice.is_empty() && !self.completed {
            if let Some(pos) = slice.iter().position(|b| *b == b'\n') {
                let segment = &slice[..pos];
                if self.oversized {
                    self.push_tail(segment);
                    self.inspect_oversized_tail();
                    self.oversized = false;
                    self.tail_buf.clear();
                } else if self.line_buf.is_empty() {
                    if segment.len() <= MAX_COMPLETION_LINE_BYTES {
                        self.inspect_line(segment);
                    } else {
                        self.inspect_oversized_prefix_parts(segment, &[]);
                        self.push_tail(segment);
                        self.inspect_oversized_tail();
                        self.tail_buf.clear();
                    }
                } else if self.line_buf.len().saturating_add(segment.len())
                    <= MAX_COMPLETION_LINE_BYTES
                {
                    self.line_buf.extend_from_slice(segment);
                    let line = std::mem::take(&mut self.line_buf);
                    self.inspect_line(&line);
                } else {
                    let prefix = std::mem::take(&mut self.line_buf);
                    self.inspect_oversized_prefix_parts(&prefix, segment);
                    self.push_tail(&prefix);
                    self.push_tail(segment);
                    self.inspect_oversized_tail();
                    self.tail_buf.clear();
                }
                slice = &slice[pos + 1..];
            } else {
                if self.oversized {
                    self.push_tail(slice);
                } else if self.line_buf.len().saturating_add(slice.len())
                    > MAX_COMPLETION_LINE_BYTES
                {
                    if !self.line_buf.is_empty() {
                        let prefix = std::mem::take(&mut self.line_buf);
                        self.inspect_oversized_prefix_parts(&prefix, slice);
                        self.push_tail(&prefix);
                    } else {
                        self.inspect_oversized_prefix_parts(slice, &[]);
                    }
                    self.push_tail(slice);
                    self.oversized = true;
                } else {
                    self.line_buf.extend_from_slice(slice);
                }
                break;
            }
        }
    }

    fn finish(&mut self) {
        if self.completed {
            return;
        }
        if self.oversized {
            self.inspect_oversized_tail();
            self.oversized = false;
            self.tail_buf.clear();
            return;
        }
        if !self.line_buf.is_empty() {
            let rest = std::mem::take(&mut self.line_buf);
            self.inspect_line(&rest);
        }
    }

    fn push_tail(&mut self, bytes: &[u8]) {
        if bytes.len() >= COMPLETION_TAIL_WINDOW_BYTES {
            self.tail_buf.clear();
            self.tail_buf
                .extend_from_slice(&bytes[bytes.len() - COMPLETION_TAIL_WINDOW_BYTES..]);
        } else {
            self.tail_buf.extend_from_slice(bytes);
            if self.tail_buf.len() > COMPLETION_TAIL_WINDOW_BYTES {
                let excess = self.tail_buf.len() - COMPLETION_TAIL_WINDOW_BYTES;
                self.tail_buf.drain(..excess);
            }
        }
    }

    fn inspect_oversized_prefix_parts(&mut self, first: &[u8], second: &[u8]) {
        if self.completed {
            return;
        }
        let mut head = Vec::with_capacity(256);
        let take_first = first.len().min(256);
        head.extend_from_slice(&first[..take_first]);
        if head.len() < 256 && !second.is_empty() {
            let take_second = second.len().min(256 - head.len());
            head.extend_from_slice(&second[..take_second]);
        }
        let text = String::from_utf8_lossy(&head);
        let trimmed = text.trim_start();
        let data = trimmed
            .strip_prefix("data:")
            .map(str::trim_start)
            .unwrap_or(trimmed);
        if let Some(after_brace) = data.strip_prefix('{').map(str::trim_start)
            && let Some(after_key) = after_brace.strip_prefix("\"type\"").map(str::trim_start)
            && let Some(after_colon) = after_key.strip_prefix(':').map(str::trim_start)
            && (after_colon.starts_with("\"response.completed\"")
                || after_colon.starts_with("\"response.done\"")
                || after_colon.starts_with("\"message_stop\""))
        {
            self.completed = true;
        }
    }

    fn inspect_oversized_tail(&mut self) {
        if self.completed || self.tail_buf.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.tail_buf);
        let trimmed = text.trim_end();
        // 仅匹配行尾未转义的顶层 type 属性（JSON 字符串内部双引号会被转义为 \"）
        for event_name in ["response.completed", "response.done", "message_stop"] {
            let compact = format!(",\"type\":\"{event_name}\"}}");
            let spaced = format!(", \"type\": \"{event_name}\"}}");
            if trimmed.ends_with(&compact) || trimmed.ends_with(&spaced) {
                self.completed = true;
                return;
            }
        }
    }

    fn inspect_line(&mut self, raw: &[u8]) {
        let Ok(text) = std::str::from_utf8(raw) else {
            return;
        };
        let line = text.trim();
        if line.is_empty() || line.starts_with(':') || line.starts_with("event:") {
            return;
        }
        let data = line.strip_prefix("data:").map(str::trim).unwrap_or(line);
        if data == "[DONE]" {
            self.completed = true;
            return;
        }
        if !data.starts_with('{') {
            return;
        }
        // 仅在可能包含结束标记的行上执行 JSON 解析，避免对普通 delta 重复反序列化
        let maybe_terminal = data.contains("response.completed")
            || data.contains("response.done")
            || data.contains("message_stop")
            || data.contains("finish_reason")
            || data.contains("stop_reason")
            || data.contains("chat.completion")
            || data.contains("\"completed\"");
        if !maybe_terminal {
            return;
        }
        let Ok(val) = serde_json::from_str::<Value>(data) else {
            return;
        };
        let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        if matches!(
            event_type,
            "response.completed" | "response.done" | "message_stop"
        ) {
            self.completed = true;
            return;
        }
        if val
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        {
            self.completed = true;
            return;
        }
        if event_type == "message"
            && val
                .get("stop_reason")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        {
            self.completed = true;
            return;
        }
        if val.get("object").and_then(Value::as_str) == Some("chat.completion") {
            self.completed = true;
            return;
        }
        if val.get("object").and_then(Value::as_str) == Some("response")
            && val.get("status").and_then(Value::as_str) == Some("completed")
        {
            self.completed = true;
        }
    }
}

/// 包装客户端响应流：读取过程中实时采集 TTFT、流式生成时长、Token 用量与完成事件，结束时自动落库与更新健康状态。
pub(crate) struct ObservedResponseReader {
    inner: Box<dyn Read + Send>,
    sink: ObservedLogSink,
    collection: CodexServiceCollection,
    api_key: ServiceApiKey,
    profile: AccountProfile,
    _conn_guard: ConnectionGuard,
    client_key: Option<UpstreamClientKey>,
    client_protocol: ClientProtocol,
    upstream_protocol: String,
    requested_model: String,
    upstream_model: String,
    reasoning_effort: Option<String>,
    request_id: String,
    client_request_id: Option<String>,
    session_id: Option<String>,
    thread_id: Option<String>,
    peer_ip: String,
    fallback_note: Option<String>,
    request_payload: Option<String>,
    attempts_json: Option<String>,
    incoming_turn_states: Vec<String>,
    estimated_input_tokens: Option<u64>,
    started: Instant,
    http_status: u16,
    initial_error: Option<String>,
    probe: StreamUsageProbe,
    completion: StreamCompletionTracker,
    eof_reached: bool,
    finished: bool,
}

impl ObservedResponseReader {
    #[allow(clippy::too_many_arguments)]
    fn new(
        inner: Box<dyn Read + Send>,
        app: AppHandle,
        collection: CodexServiceCollection,
        api_key: ServiceApiKey,
        profile: AccountProfile,
        conn_guard: ConnectionGuard,
        client_protocol: ClientProtocol,
        upstream_protocol: String,
        requested_model: String,
        upstream_model: String,
        reasoning_effort: Option<String>,
        request_id: String,
        client_request_id: Option<String>,
        session_id: Option<String>,
        thread_id: Option<String>,
        peer_ip: String,
        fallback_note: Option<String>,
        request_payload: Option<String>,
        attempts_json: Option<String>,
        estimated_input_tokens: Option<u64>,
        started: Instant,
        http_status: u16,
        initial_error: Option<String>,
    ) -> Self {
        Self::with_sink(
            inner,
            ObservedLogSink::App(app),
            collection,
            api_key,
            profile,
            conn_guard,
            client_protocol,
            upstream_protocol,
            requested_model,
            upstream_model,
            reasoning_effort,
            request_id,
            client_request_id,
            session_id,
            thread_id,
            peer_ip,
            fallback_note,
            request_payload,
            attempts_json,
            estimated_input_tokens,
            started,
            http_status,
            initial_error,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_for_test(
        inner: Box<dyn Read + Send>,
        dir: std::path::PathBuf,
        collection: CodexServiceCollection,
        api_key: ServiceApiKey,
        profile: AccountProfile,
        conn_guard: ConnectionGuard,
        client_protocol: ClientProtocol,
        request_id: String,
        client_request_id: Option<String>,
        http_status: u16,
        initial_error: Option<String>,
    ) -> Self {
        Self::new_for_test_with_estimated_input(
            inner,
            dir,
            collection,
            api_key,
            profile,
            conn_guard,
            client_protocol,
            request_id,
            client_request_id,
            None,
            http_status,
            initial_error,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_for_test_with_estimated_input(
        inner: Box<dyn Read + Send>,
        dir: std::path::PathBuf,
        collection: CodexServiceCollection,
        api_key: ServiceApiKey,
        profile: AccountProfile,
        conn_guard: ConnectionGuard,
        client_protocol: ClientProtocol,
        request_id: String,
        client_request_id: Option<String>,
        estimated_input_tokens: Option<u64>,
        http_status: u16,
        initial_error: Option<String>,
    ) -> Self {
        Self::with_sink(
            inner,
            ObservedLogSink::Dir(dir),
            collection,
            api_key,
            profile,
            conn_guard,
            client_protocol,
            "codex_oauth_responses".to_string(),
            "gpt-5.4".to_string(),
            "gpt-5.4".to_string(),
            None,
            request_id,
            client_request_id,
            None,
            None,
            "127.0.0.1".to_string(),
            None,
            None,
            None,
            estimated_input_tokens,
            Instant::now(),
            http_status,
            initial_error,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_sink(
        inner: Box<dyn Read + Send>,
        sink: ObservedLogSink,
        collection: CodexServiceCollection,
        api_key: ServiceApiKey,
        profile: AccountProfile,
        conn_guard: ConnectionGuard,
        client_protocol: ClientProtocol,
        upstream_protocol: String,
        requested_model: String,
        upstream_model: String,
        reasoning_effort: Option<String>,
        request_id: String,
        client_request_id: Option<String>,
        session_id: Option<String>,
        thread_id: Option<String>,
        peer_ip: String,
        fallback_note: Option<String>,
        request_payload: Option<String>,
        attempts_json: Option<String>,
        estimated_input_tokens: Option<u64>,
        started: Instant,
        http_status: u16,
        initial_error: Option<String>,
    ) -> Self {
        let capture = collection.request_payload_logging;
        Self {
            inner,
            sink,
            collection,
            api_key,
            profile,
            _conn_guard: conn_guard,
            client_key: None,
            client_protocol,
            upstream_protocol,
            requested_model,
            upstream_model,
            reasoning_effort,
            request_id,
            client_request_id,
            session_id,
            thread_id,
            peer_ip,
            fallback_note,
            request_payload,
            attempts_json,
            incoming_turn_states: Vec::new(),
            estimated_input_tokens,
            started,
            http_status,
            initial_error,
            probe: StreamUsageProbe::new(started, capture),
            completion: StreamCompletionTracker::default(),
            eof_reached: false,
            finished: false,
        }
    }

    fn with_client_key(mut self, client_key: UpstreamClientKey) -> Self {
        self.client_key = Some(client_key);
        self
    }

    fn with_incoming_turn_states(mut self, tokens: Vec<String>) -> Self {
        self.incoming_turn_states = tokens;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    fn flush_observed_turn_states(&mut self) {
        if self.http_status >= 400 {
            let _ = self.probe.take_observed_turn_states();
            return;
        }
        for token in self.probe.take_observed_turn_states() {
            record_turn_state_owner(&token, &self.profile.id);
        }
    }

    fn finalize(&mut self, io_error: Option<String>, dropped: bool) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.probe.finish();
        self.completion.finish();

        let has_io_error = io_error.is_some();
        let probe_err = self.probe.error.clone();
        let probe_err_payload = self.probe.error_payload.clone();
        let existing_err = io_error
            .or_else(|| probe_err.clone())
            .or_else(|| self.initial_error.clone());
        // 若已读到上游 EOF，或已观测到结束事件（response.completed / message_stop / [DONE] 等）/ 有效 token 用量，
        // 即使客户端在收到完成事件后早于上游 EOF 主动关闭连接，仍按正常完成处理。
        let stream_completed = self.eof_reached
            || self.completion.completed
            || self.probe.usage.total_tokens > 0;
        let client_aborted =
            dropped && self.http_status < 400 && existing_err.is_none() && !stream_completed;
        // HTTP 200 不等于成功：上游过载时可能返回空流（无输出增量、usage 全 0）。
        // 只要没有错误事件、没有输出、也没有 token 用量，就按失败落日志并触发换号。
        let empty_completion = self.http_status < 400
            && existing_err.is_none()
            && !client_aborted
            && self.probe.usage.total_tokens == 0
            && !self.probe.has_output();

        let err = if client_aborted {
            Some(append_interrupted_input_hint(
                CLIENT_ABORTED_ERROR_MESSAGE.to_string(),
                self.http_status,
                self.estimated_input_tokens,
            ))
        } else if empty_completion {
            Some(append_interrupted_input_hint(
                "上游返回空响应（HTTP 200，无输出增量、无 token 用量），已按失败处理"
                    .to_string(),
                self.http_status,
                self.estimated_input_tokens,
            ))
        } else if self.probe.usage.total_tokens == 0 {
            existing_err.map(|msg| {
                append_interrupted_input_hint(msg, self.http_status, self.estimated_input_tokens)
            })
        } else {
            existing_err
        };
        let now = now_ms();
        let success = self.http_status < 400 && err.is_none();
        let stream_failure_cooldown = if self.http_status < 400
            && !has_io_error
            && self.initial_error.is_none()
            && let Some(ref msg) = probe_err
        {
            classify_stream_error_failure(probe_err_payload.as_deref(), msg, now)
        } else {
            None
        };
        if empty_completion {
            // 空 200 必须等同于坏网关：把该账号当前模型按 502 语义冷却并解除会话亲和，
            // 否则下一次模型调用仍会被粘在同一账号上，三层兜底全部拿到空串。
            let _ = mark_account_model_failure(
                &self.profile.id,
                Some(&self.upstream_model),
                Some(502),
                "empty_completion",
                "上游返回空响应（HTTP 200，无输出增量、无 token 用量）",
                self.collection.disable_cooling,
                self.collection.transient_cooldown_ms,
                FailureCooldownOptions::default(),
            );
            demote_turn_state_owners_for_account(&self.incoming_turn_states, &self.profile.id);
            if let Some(ref key) = self.client_key {
                invalidate_upstream_client(key, false);
            }
            self.sink
                .clear_session_affinity_if_owner(self.session_id.as_deref(), &self.profile.id);
        } else if let Some((status, category, cooldown_opts)) = stream_failure_cooldown {
            // 上游在 HTTP 200 SSE 流内明确下发过载/限流/额度耗尽事件时，按对应语义冷却并解除会话亲和，
            // 避免重试与切换模型继续死锁在异常账号上；纯传输中断与 client_aborted 仍不冷却账号。
            let _ = mark_account_model_failure(
                &self.profile.id,
                Some(&self.upstream_model),
                Some(status),
                category,
                probe_err.as_deref().unwrap_or("上游响应流返回错误事件"),
                self.collection.disable_cooling,
                self.collection.transient_cooldown_ms,
                cooldown_opts,
            );
            demote_turn_state_owners_for_account(&self.incoming_turn_states, &self.profile.id);
            if category == "upstream_overloaded" || cooldown_opts.transient_rate_limit {
                if let Some(ref key) = self.client_key {
                    invalidate_upstream_client(key, false);
                }
            }
            self.sink
                .clear_session_affinity_if_owner(self.session_id.as_deref(), &self.profile.id);
        }
        if success {
            self.flush_observed_turn_states();
            mark_account_model_success(&self.profile.id, Some(&self.upstream_model));
        } else {
            let _ = self.probe.take_observed_turn_states();
        }
        // 对齐 cockpit-tools：HTTP 200 建连后的流中断/客户端取消/读超时属于传输或调用方生命周期，不冷却或惩罚上游账号。

        let usage = &self.probe.usage;
        let cost = estimate_cost_usd(
            &self.upstream_model,
            usage.input_tokens,
            usage.cached_tokens,
            usage.output_tokens,
        );
        let response_payload = if self.probe.capture_payload && !self.probe.payload_buf.is_empty() {
            Some(String::from_utf8_lossy(&self.probe.payload_buf).into_owned())
        } else {
            None
        };

        let record = NewRequestLogRecord {
            timestamp: now,
            request_id: self.request_id.clone(),
            account_id: self.profile.id.clone(),
            account_alias: self.profile.alias.clone(),
            account_email: self
                .profile
                .summary
                .email
                .clone()
                .or_else(|| self.profile.api_config.as_ref().map(|c| c.base_url.clone()))
                .unwrap_or_default(),
            api_key_id: self.api_key.id.clone(),
            api_key_label: self.api_key.label.clone(),
            client_protocol: self.client_protocol.as_str().to_string(),
            upstream_protocol: self.upstream_protocol.clone(),
            model_id: self.requested_model.clone(),
            requested_model: self.requested_model.clone(),
            upstream_model: self.upstream_model.clone(),
            request_kind: self.client_protocol.request_kind(),
            reasoning_effort: self.reasoning_effort.clone(),
            success,
            http_status: Some(self.http_status),
            error_category: if success {
                String::new()
            } else if client_aborted {
                CLIENT_ABORTED_ERROR_CATEGORY.to_string()
            } else if empty_completion {
                "empty_completion".to_string()
            } else if self.http_status >= 400 {
                format!("http_{}", self.http_status)
            } else {
                "stream_error".to_string()
            },
            error_message: err.unwrap_or_default(),
            latency_ms: self.started.elapsed().as_millis() as u64,
            first_response_ms: self.probe.first_response_ms(),
            output_generation_ms: self.probe.output_generation_ms(),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            total_tokens: usage.total_tokens,
            cached_tokens: usage.cached_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            estimated_cost_usd: cost,
            session_id: self.session_id.clone(),
            thread_id: self.thread_id.clone(),
            peer_ip: self.peer_ip.clone(),
            fallback_note: self.fallback_note.clone(),
            client_request_id: self.client_request_id.clone(),
            request_payload: self.request_payload.clone(),
            response_payload,
            attempts_json: self.attempts_json.clone(),
        };

        // 写入请求日志并更新 API Key 最后使用时间与累计 Token
        self.sink.persist(
            record,
            self.collection.log_retention_days,
            &self.api_key.id,
            usage.total_tokens,
            now,
        );
    }
}

impl Read for ObservedResponseReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.inner.read(buf) {
            Ok(0) => {
                self.eof_reached = true;
                self.finalize(None, false);
                Ok(0)
            }
            Ok(n) => {
                let chunk = &buf[..n];
                // 跳过本地保活注释帧，避免污染 TTFT、负载快照与流完成探针
                if chunk != SSE_KEEPALIVE_FRAME {
                    self.probe.observe(chunk);
                    self.completion.observe(chunk);
                    self.flush_observed_turn_states();
                }
                Ok(n)
            }
            Err(err) => {
                let err_msg = format_error_chain(&err);
                if let Some(ref key) = self.client_key {
                    invalidate_upstream_client(key, is_probable_h2_transport_error(&err_msg));
                }
                self.finalize(Some(err_msg), false);
                Err(err)
            }
        }
    }
}

impl Drop for ObservedResponseReader {
    fn drop(&mut self) {
        self.finalize(None, true);
    }
}
