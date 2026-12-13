//! 零额外依赖的本地回环（`127.0.0.1`）CDP 兼容 HTTP + RFC 6455 WebSocket 桥接服务。
//!
//! 复用 [`crate::codex_service::cdp_ws::websocket_accept_key`]，将内置原生 `WKWebView`
//! 暴露为标准 Chrome DevTools Protocol 端点，使 `doubao-media` 的 Node 引擎、MCP 服务
//! 以及未来的外部脚本无需修改即可透明连接。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use tauri::AppHandle;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, watch};
use url::Url;

use crate::codex_service::cdp_ws::websocket_accept_key;

use super::{
    DEFAULT_SAFARI_UA, EvalOutcome, capture_session_png, close_session, debug_geometry,
    eval_expression, get_cookies_cdp, get_session_info, get_session_memory_footprint, hide_session,
    navigate, recycle_session_to_blank, reload, reset_bridge_flags, send_native_mouse,
    set_cookies_cdp, set_file_input_files, show_session, sleep_session_to_blank,
};

const MAX_HTTP_HEADER_BYTES: usize = 32 * 1024;
const MAX_WS_FRAME_BYTES: usize = 32 * 1024 * 1024;

struct BridgeEntry {
    session_id: String,
    port: u16,
    shutdown_tx: watch::Sender<bool>,
}

static BRIDGES: OnceLock<Mutex<HashMap<String, BridgeEntry>>> = OnceLock::new();
static CONNECTION_SEQ: AtomicU64 = AtomicU64::new(1);

fn bridges_map() -> &'static Mutex<HashMap<String, BridgeEntry>> {
    BRIDGES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 查询某个逻辑会话当前绑定的 CDP 桥接端口。
pub(crate) fn port_for_session(session_id: &str) -> Option<u16> {
    bridges_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(session_id)
        .map(|e| e.port)
}

/// 判断某个端口当前是否正由随心百宝内置浏览器桥接监听。
pub(crate) fn is_bridge_listening(port: u16) -> bool {
    bridges_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .any(|e| e.port == port)
}

/// 为指定内置浏览器会话启动（或复用）`127.0.0.1:<port>` CDP 兼容桥接服务。
pub(crate) fn ensure_bridge(app: &AppHandle, session_id: &str, port: u16) -> Result<u16, String> {
    let sid = session_id.trim().to_ascii_lowercase();
    {
        let guard = bridges_map().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(&sid) {
            if existing.port == port {
                return Ok(port);
            }
        }
    }

    // 若同会话切换了端口，或同端口被另一旧桥接占用，先优雅停止旧桥接
    stop_bridge_for_session(&sid);
    stop_bridge_on_port(port);

    let std_listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("内置浏览器 CDP 桥接绑定 127.0.0.1:{port} 失败：{e}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("设置非阻塞监听失败：{e}"))?;

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let app_clone = app.clone();
    let sid_clone = sid.clone();

    tauri::async_runtime::spawn(async move {
        let Ok(listener) = TcpListener::from_std(std_listener) else {
            return;
        };
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, _peer)) => {
                            let _ = stream.set_nodelay(true);
                            let app_conn = app_clone.clone();
                            let sid_conn = sid_clone.clone();
                            let conn_shutdown = shutdown_rx.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = handle_connection(stream, app_conn, sid_conn, port, conn_shutdown).await;
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    });

    bridges_map().lock().unwrap_or_else(|e| e.into_inner()).insert(
        sid.clone(),
        BridgeEntry {
            session_id: sid.clone(),
            port,
            shutdown_tx,
        },
    );
    crate::applog::log_line!(
        "[embedded-browser:cdp] 已为会话 {} 启动回环桥接 http://127.0.0.1:{}",
        sid,
        port
    );
    Ok(port)
}

/// 停止指定会话的 CDP 桥接服务。
pub(crate) fn stop_bridge_for_session(session_id: &str) {
    let sid = session_id.trim().to_ascii_lowercase();
    let entry = bridges_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&sid);
    if let Some(e) = entry {
        let _ = e.shutdown_tx.send(true);
        crate::applog::log_line!(
            "[embedded-browser:cdp] 已停止会话 {} 的回环桥接（端口 {}）",
            e.session_id,
            e.port
        );
    }
}

fn stop_bridge_on_port(port: u16) {
    let target_sid = bridges_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .find(|e| e.port == port)
        .map(|e| e.session_id.clone());
    if let Some(sid) = target_sid {
        stop_bridge_for_session(&sid);
    }
}

/// 停止全部 CDP 桥接服务。
pub(crate) fn stop_all_bridges() {
    let drained: Vec<BridgeEntry> = bridges_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
        .map(|(_, v)| v)
        .collect();
    for entry in drained {
        let _ = entry.shutdown_tx.send(true);
    }
}

/// 校验 WebSocket 握手 `Origin` 头（拒绝非本机网页发起的跨站 WebSocket 劫持；无 `Origin` 的本地 CLI/Node 客户端放行）。
pub(crate) fn is_allowed_ws_origin(origin: Option<&str>) -> bool {
    let Some(raw) = origin.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    matches!(
        parsed.host_str(),
        Some("127.0.0.1") | Some("localhost") | Some("::1") | Some("[::1]")
    )
}

struct HttpRequestHead {
    method: String,
    target: String,
    headers: HashMap<String, String>,
}

async fn read_http_head<R: AsyncRead + Unpin>(reader: &mut R) -> Result<HttpRequestHead, String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(5), reader.read(&mut chunk))
            .await
            .map_err(|_| "读取 HTTP 请求头超时".to_string())?
            .map_err(|e| format!("读取 HTTP 请求失败：{e}"))?;
        if n == 0 {
            return Err("连接已关闭".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
        if !buf[0].is_ascii_uppercase() {
            return Err("非明文 HTTP 请求".to_string());
        }
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() > MAX_HTTP_HEADER_BYTES {
            return Err("HTTP 请求头过大".to_string());
        }
    }
    let header_end = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let target = parts.next().unwrap_or("/").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok(HttpRequestHead {
        method,
        target,
        headers,
    })
}

async fn write_http_json<W: AsyncWrite + Unpin>(
    writer: &mut W,
    status: u16,
    reason: &str,
    body: &Value,
) -> Result<(), String> {
    let payload = body.to_string();
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=UTF-8\r\n\
         Cache-Control: no-store\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    writer
        .write_all(resp.as_bytes())
        .await
        .map_err(|e| format!("写入 HTTP 响应失败：{e}"))?;
    let _ = writer.flush().await;
    Ok(())
}

/// 编码服务端 -> 客户端 WebSocket 帧（RFC 6455 §5.1：服务端帧不加掩码）。
pub(crate) fn encode_server_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len < 126 {
        frame.push(len as u8);
    } else if len <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    frame
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IncomingWsFrame {
    Text(String),
    Ping(Vec<u8>),
    Pong,
    Close,
    Binary,
}

async fn read_ws_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<IncomingWsFrame, String> {
    let mut msg_opcode: Option<u8> = None;
    let mut assembled = Vec::new();
    loop {
        let mut head = [0u8; 2];
        reader
            .read_exact(&mut head)
            .await
            .map_err(|e| format!("读取 WS 帧头失败：{e}"))?;
        let fin = (head[0] & 0x80) != 0;
        let opcode = head[0] & 0x0F;
        let masked = (head[1] & 0x80) != 0;
        let len_code = head[1] & 0x7F;
        let payload_len: usize = match len_code {
            0..=125 => len_code as usize,
            126 => {
                let mut ext = [0u8; 2];
                reader
                    .read_exact(&mut ext)
                    .await
                    .map_err(|e| format!("读取 WS 16 位长度失败：{e}"))?;
                u16::from_be_bytes(ext) as usize
            }
            _ => {
                let mut ext = [0u8; 8];
                reader
                    .read_exact(&mut ext)
                    .await
                    .map_err(|e| format!("读取 WS 64 位长度失败：{e}"))?;
                let val = u64::from_be_bytes(ext);
                if val > MAX_WS_FRAME_BYTES as u64 {
                    return Err("WS 帧超出最大限制".to_string());
                }
                val as usize
            }
        };
        let mask_key = if masked {
            let mut m = [0u8; 4];
            reader
                .read_exact(&mut m)
                .await
                .map_err(|e| format!("读取 WS 掩码失败：{e}"))?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            reader
                .read_exact(&mut payload)
                .await
                .map_err(|e| format!("读取 WS 负载失败：{e}"))?;
        }
        if let Some(mask) = mask_key {
            for (idx, b) in payload.iter_mut().enumerate() {
                *b ^= mask[idx & 3];
            }
        }
        match opcode {
            0x8 => return Ok(IncomingWsFrame::Close),
            0x9 => return Ok(IncomingWsFrame::Ping(payload)),
            0xA => return Ok(IncomingWsFrame::Pong),
            0x1 | 0x2 => {
                msg_opcode = Some(opcode);
                assembled.extend_from_slice(&payload);
                if fin {
                    break;
                }
            }
            0x0 => {
                assembled.extend_from_slice(&payload);
                if assembled.len() > MAX_WS_FRAME_BYTES {
                    return Err("WS 分片消息过大".to_string());
                }
                if fin {
                    break;
                }
            }
            _ => {
                if fin {
                    break;
                }
            }
        }
    }
    match msg_opcode.unwrap_or(0x1) {
        0x1 => String::from_utf8(assembled)
            .map(IncomingWsFrame::Text)
            .map_err(|e| format!("WS 文本不是合法 UTF-8：{e}")),
        _ => Ok(IncomingWsFrame::Binary),
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    app: AppHandle,
    session_id: String,
    port: u16,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), String> {
    let req = read_http_head(&mut stream).await?;
    let path_only = req.target.split('?').next().unwrap_or("/");
    let query = req.target.split_once('?').map(|(_, q)| q).unwrap_or("");

    let is_ws = req
        .headers
        .get("upgrade")
        .map(|v| v.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);

    if is_ws {
        if !is_allowed_ws_origin(req.headers.get("origin").map(String::as_str)) {
            return write_http_json(
                &mut stream,
                403,
                "Forbidden",
                &json!({ "error": "forbidden origin" }),
            )
            .await;
        }
        let Some(ws_key) = req.headers.get("sec-websocket-key").cloned() else {
            return write_http_json(
                &mut stream,
                400,
                "Bad Request",
                &json!({ "error": "missing Sec-WebSocket-Key" }),
            )
            .await;
        };
        let accept = websocket_accept_key(&ws_key);
        let upgrade_resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream
            .write_all(upgrade_resp.as_bytes())
            .await
            .map_err(|e| format!("发送 WS 握手响应失败：{e}"))?;
        let _ = stream.flush().await;
        return run_ws_session(stream, app, session_id, port, shutdown_rx).await;
    }

    if req.method != "GET" && req.method != "POST" {
        return write_http_json(
            &mut stream,
            405,
            "Method Not Allowed",
            &json!({ "error": "method not allowed" }),
        )
        .await;
    }

    match path_only {
        "/json/version" => {
            let info = get_session_info(&app, &session_id);
            let ua = info
                .as_ref()
                .map(|i| i.user_agent.as_str())
                .unwrap_or(DEFAULT_SAFARI_UA);
            let visible = info.as_ref().map(|i| i.visible).unwrap_or(false);
            let body = json!({
                "Browser": "Wishbox-WKWebView/1.0",
                "Protocol-Version": "1.3",
                "User-Agent": ua,
                "V8-Version": "WebKit",
                "WebKit-Version": "605.1.15",
                "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/browser"),
                "wishboxEmbedded": true,
                "sessionId": session_id,
                "visible": visible,
            });
            write_http_json(&mut stream, 200, "OK", &body).await
        }
        "/json/list" | "/json" => {
            let list = if let Some(info) = get_session_info(&app, &session_id) {
                let target_id = format!("wb_{}", info.id.replace('-', "_"));
                json!([{
                    "description": "Wishbox embedded WKWebView",
                    "id": target_id,
                    "title": info.title,
                    "type": "page",
                    "url": info.url,
                    "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/page/{target_id}"),
                }])
            } else {
                json!([])
            };
            write_http_json(&mut stream, 200, "OK", &list).await
        }
        "/wishbox/control" => {
            let action = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("action="))
                .unwrap_or("status")
                .to_string();
            let app_ctl = app.clone();
            let sid_ctl = session_id.clone();
            let res = tauri::async_runtime::spawn_blocking(move || match action.as_str() {
                "show" => show_session(&app_ctl, &sid_ctl).map(|i| json!({ "ok": true, "session": i })),
                "hide" => hide_session(&app_ctl, &sid_ctl).map(|i| json!({ "ok": true, "session": i })),
                "sleep" => sleep_session_to_blank(&app_ctl, &sid_ctl).map(|slept| {
                    json!({ "ok": true, "slept": slept, "session": get_session_info(&app_ctl, &sid_ctl) })
                }),
                "recycle" => recycle_session_to_blank(&app_ctl, &sid_ctl).map(|recycled| {
                    json!({ "ok": true, "recycled": recycled, "session": get_session_info(&app_ctl, &sid_ctl) })
                }),
                "status" => {
                    let session = get_session_info(&app_ctl, &sid_ctl);
                    let (web_process_pid, memory_bytes) = if session.is_some() {
                        get_session_memory_footprint(&app_ctl, &sid_ctl)
                    } else {
                        (None, None)
                    };
                    Ok(json!({
                        "ok": true,
                        "session": session,
                        "webProcessPid": web_process_pid,
                        "memoryBytes": memory_bytes,
                    }))
                }
                other => Err(format!("未知控制动作：{other}")),
            })
            .await
            .map_err(|e| format!("控制任务中断：{e}"))
            .and_then(|inner| inner);
            match res {
                Ok(v) => write_http_json(&mut stream, 200, "OK", &v).await,
                Err(e) => write_http_json(&mut stream, 400, "Bad Request", &json!({ "ok": false, "error": e })).await,
            }
        }
        _ => {
            let _ = &mut shutdown_rx;
            write_http_json(&mut stream, 404, "Not Found", &json!({ "error": "not found" })).await
        }
    }
}

async fn run_ws_session(
    stream: TcpStream,
    app: AppHandle,
    session_id: String,
    port: u16,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), String> {
    let (mut reader, mut writer) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let net_enabled = Arc::new(AtomicBool::new(false));
    let focus_emulated = Arc::new(AtomicBool::new(false));
    let net_notify = Arc::new(Notify::new());
    let conn_alive = Arc::new(AtomicBool::new(true));
    let input_owner = CONNECTION_SEQ.fetch_add(1, Ordering::Relaxed);

    // 独立写任务：保证响应帧、Pong 帧与 Network 事件有序无竞争写出
    let writer_task = tauri::async_runtime::spawn(async move {
        while let Some(frame) = rx.recv().await {
            if writer.write_all(&frame).await.is_err() {
                break;
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    });

    // 仅当客户端调用 Network.enable 后按 400ms 排空页面网络事件缓冲；关闭期间零唤醒等待
    let net_flag_poll = Arc::clone(&net_enabled);
    let net_notify_poll = Arc::clone(&net_notify);
    let alive_poll = Arc::clone(&conn_alive);
    let tx_poll = tx.clone();
    let app_poll = app.clone();
    let sid_poll = session_id.clone();
    let net_task = tauri::async_runtime::spawn(async move {
        loop {
            if !alive_poll.load(Ordering::Relaxed) {
                break;
            }
            if !net_flag_poll.load(Ordering::Relaxed) {
                let notified = net_notify_poll.notified();
                if !alive_poll.load(Ordering::Relaxed) {
                    break;
                }
                if !net_flag_poll.load(Ordering::Relaxed) {
                    notified.await;
                }
                continue;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(400)) => {}
                _ = net_notify_poll.notified() => {
                    continue;
                }
            }
            if !alive_poll.load(Ordering::Relaxed) || !net_flag_poll.load(Ordering::Relaxed) {
                continue;
            }
            let a = app_poll.clone();
            let s = sid_poll.clone();
            let drained = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(
                    &a,
                    &s,
                    "window.__wbBridge ? window.__wbBridge.drainNetEvents() : []",
                    false,
                    Duration::from_millis(1200),
                )
            })
            .await
            .ok()
            .and_then(Result::ok);

            if let Some(EvalOutcome::Value {
                value: Value::Array(items),
                ..
            }) = drained
            {
                for item in items {
                    let req_id = item.get("requestId").and_then(Value::as_str).unwrap_or("");
                    let url = item.get("url").and_then(Value::as_str).unwrap_or("");
                    if req_id.is_empty() || url.is_empty() {
                        continue;
                    }
                    let status = item.get("status").and_then(Value::as_u64).unwrap_or(200);
                    let mime = item.get("mimeType").and_then(Value::as_str).unwrap_or("");
                    let size = item
                        .get("encodedDataLength")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let ev_resp = json!({
                        "method": "Network.responseReceived",
                        "params": {
                            "requestId": req_id,
                            "response": {
                                "url": url,
                                "status": status,
                                "mimeType": mime,
                            }
                        }
                    })
                    .to_string();
                    let _ = tx_poll.send(encode_server_ws_frame(0x1, ev_resp.as_bytes()));
                    if size > 0 {
                        let ev_fin = json!({
                            "method": "Network.loadingFinished",
                            "params": {
                                "requestId": req_id,
                                "encodedDataLength": size,
                            }
                        })
                        .to_string();
                        let _ = tx_poll.send(encode_server_ws_frame(0x1, ev_fin.as_bytes()));
                    }
                }
            }
        }
    });

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    let _ = tx.send(encode_server_ws_frame(0x8, &[]));
                    break;
                }
            }
            frame_res = read_ws_frame(&mut reader) => {
                match frame_res {
                    Ok(IncomingWsFrame::Text(text)) => {
                        let Ok(req) = serde_json::from_str::<Value>(&text) else {
                            continue;
                        };
                        let Some(id) = req.get("id").cloned() else {
                            continue;
                        };
                        let method = req
                            .get("method")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

                        let app_cmd = app.clone();
                        let sid_cmd = session_id.clone();
                        let tx_cmd = tx.clone();
                        let net_cmd = Arc::clone(&net_enabled);
                        let focus_cmd = Arc::clone(&focus_emulated);
                        let net_notify_cmd = Arc::clone(&net_notify);
                        let alive_cmd = Arc::clone(&conn_alive);
                        let should_close_browser = method == "Browser.close";

                        tauri::async_runtime::spawn(async move {
                            let res = dispatch_cdp_method(
                                app_cmd.clone(),
                                sid_cmd.clone(),
                                port,
                                &method,
                                params,
                                net_cmd,
                                focus_cmd,
                                net_notify_cmd,
                                input_owner,
                                alive_cmd,
                            )
                            .await;
                            let reply = match res {
                                Ok(result) => json!({ "id": id, "result": result }),
                                Err(msg) => json!({
                                    "id": id,
                                    "error": { "code": -32000, "message": msg }
                                }),
                            }
                            .to_string();
                            let _ = tx_cmd.send(encode_server_ws_frame(0x1, reply.as_bytes()));
                            if should_close_browser {
                                tokio::time::sleep(Duration::from_millis(40)).await;
                                let _ = tauri::async_runtime::spawn_blocking(move || {
                                    let _ = close_session(&app_cmd, &sid_cmd);
                                })
                                .await;
                            }
                        });
                    }
                    Ok(IncomingWsFrame::Ping(payload)) => {
                        let _ = tx.send(encode_server_ws_frame(0xA, &payload));
                    }
                    Ok(IncomingWsFrame::Pong) | Ok(IncomingWsFrame::Binary) => {}
                    Ok(IncomingWsFrame::Close) | Err(_) => break,
                }
            }
        }
    }

    conn_alive.store(false, Ordering::Relaxed);
    let clear_net = net_enabled.swap(false, Ordering::Relaxed);
    let clear_focus = focus_emulated.swap(false, Ordering::Relaxed);
    net_notify.notify_waiters();
    reset_bridge_flags(&app, &session_id, clear_net, clear_focus);
    let _ = super::release_native_input(input_owner);
    drop(tx);
    let _ = net_task.await;
    let _ = writer_task.await;
    Ok(())
}

async fn dispatch_cdp_method(
    app: AppHandle,
    session_id: String,
    port: u16,
    method: &str,
    params: Value,
    net_enabled: Arc<AtomicBool>,
    focus_emulated: Arc<AtomicBool>,
    net_notify: Arc<Notify>,
    input_owner: u64,
    conn_alive: Arc<AtomicBool>,
) -> Result<Value, String> {
    match method {
        "Runtime.enable" | "Page.enable" | "DOM.enable" | "Page.setWebLifecycleState" => {
            Ok(json!({}))
        }
        // 原生 WKWebView 快照。返回 CDP 标准的 { data: <base64 png> } 形状，
        // 让外部视觉识别脚本可以完全按 Chrome 的方式消费，无需了解底层是 WKWebView。
        "Page.captureScreenshot" => {
            let (method, bytes) = capture_session_png(&app, &session_id).await?;
            use base64::Engine as _;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(json!({
                "data": b64,
                // 非标准扩展字段：说明截图来自哪条通道，便于排查
                "xNightwatchCapture": method,
                "xNightwatchBytes": bytes.len(),
            }))
        }
        "Browser.close" => Ok(json!({})),
        "Browser.getVersion" => {
            let info = get_session_info(&app, &session_id);
            let ua = info
                .as_ref()
                .map(|i| i.user_agent.as_str())
                .unwrap_or(DEFAULT_SAFARI_UA);
            Ok(json!({
                "protocolVersion": "1.3",
                "product": "Wishbox-WKWebView/1.0",
                "revision": "1",
                "userAgent": ua,
                "jsVersion": "JavaScriptCore",
                "port": port,
            }))
        }
        "Emulation.setFocusEmulationEnabled" => {
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            focus_emulated.store(enabled, Ordering::Relaxed);
            let expr = format!(
                "window.__wbBridge ? window.__wbBridge.setFocusEmulated({enabled}) : true"
            );
            let _ = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(&app, &session_id, &expr, false, Duration::from_secs(3))
            })
            .await;
            Ok(json!({}))
        }
        "Network.enable" => {
            net_enabled.store(true, Ordering::Relaxed);
            net_notify.notify_one();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(
                    &app,
                    &session_id,
                    "window.__wbBridge ? window.__wbBridge.setNetEnabled(true) : false",
                    false,
                    Duration::from_secs(3),
                )
            })
            .await;
            Ok(json!({}))
        }
        "Network.disable" => {
            net_enabled.store(false, Ordering::Relaxed);
            net_notify.notify_one();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(
                    &app,
                    &session_id,
                    "window.__wbBridge ? window.__wbBridge.setNetEnabled(false) : false",
                    false,
                    Duration::from_secs(3),
                )
            })
            .await;
            Ok(json!({}))
        }
        "Page.navigate" => {
            let url = params
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "Page.navigate 缺少 url 参数".to_string())?
                .to_string();
            tauri::async_runtime::spawn_blocking(move || navigate(&app, &session_id, &url))
                .await
                .map_err(|e| format!("任务中断：{e}"))??;
            Ok(json!({ "frameId": "main" }))
        }
        "Page.reload" => {
            tauri::async_runtime::spawn_blocking(move || reload(&app, &session_id))
                .await
                .map_err(|e| format!("任务中断：{e}"))??;
            Ok(json!({}))
        }
        "Runtime.evaluate" => {
            let expr = params
                .get("expression")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let await_promise = params
                .get("awaitPromise")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let outcome = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(
                    &app,
                    &session_id,
                    &expr,
                    await_promise,
                    Duration::from_secs(28),
                )
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            match outcome {
                EvalOutcome::Value {
                    value,
                    is_undefined,
                } => {
                    if is_undefined {
                        Ok(json!({ "result": { "type": "undefined" } }))
                    } else {
                        let js_type = match &value {
                            Value::Null => "object",
                            Value::Bool(_) => "boolean",
                            Value::Number(_) => "number",
                            Value::String(_) => "string",
                            Value::Array(_) | Value::Object(_) => "object",
                        };
                        Ok(json!({ "result": { "type": js_type, "value": value } }))
                    }
                }
                EvalOutcome::Exception(desc) => Ok(json!({
                    "result": { "type": "object", "subtype": "error", "description": desc },
                    "exceptionDetails": {
                        "text": "Uncaught",
                        "exception": { "description": desc }
                    }
                })),
            }
        }
        "Storage.getCookies" | "Network.getCookies" => {
            let cookies = tauri::async_runtime::spawn_blocking(move || {
                get_cookies_cdp(&app, &session_id)
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            Ok(json!({ "cookies": cookies }))
        }
        "Storage.setCookies" => {
            let list = params
                .get("cookies")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            tauri::async_runtime::spawn_blocking(move || {
                set_cookies_cdp(&app, &session_id, &list)
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            Ok(json!({}))
        }
        "DOM.getDocument" => Ok(json!({
            "root": {
                "nodeId": 1,
                "backendNodeId": 1,
                "nodeType": 9,
                "nodeName": "#document",
                "localName": "",
                "nodeValue": ""
            }
        })),
        "DOM.querySelectorAll" => {
            let root_id = params.get("nodeId").and_then(Value::as_u64).unwrap_or(1);
            let selector = params
                .get("selector")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let sel_json = serde_json::to_string(&selector).map_err(|e| e.to_string())?;
            let expr = format!(
                "window.__wbBridge ? window.__wbBridge.querySelectorAll({root_id}, {sel_json}) : []"
            );
            let out = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(&app, &session_id, &expr, false, Duration::from_secs(5))
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            match out {
                EvalOutcome::Value { value, .. } => Ok(json!({ "nodeIds": value })),
                EvalOutcome::Exception(msg) => Err(msg),
            }
        }
        "DOM.getAttributes" => {
            let node_id = params.get("nodeId").and_then(Value::as_u64).unwrap_or(0);
            let expr = format!(
                "window.__wbBridge ? window.__wbBridge.getAttributes({node_id}) : []"
            );
            let out = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(&app, &session_id, &expr, false, Duration::from_secs(5))
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            match out {
                EvalOutcome::Value { value, .. } => Ok(json!({ "attributes": value })),
                EvalOutcome::Exception(msg) => Err(msg),
            }
        }
        "DOM.setFileInputFiles" => {
            let node_id = params
                .get("nodeId")
                .and_then(Value::as_u64)
                .ok_or_else(|| "DOM.setFileInputFiles 缺少 nodeId".to_string())?;
            let files: Vec<String> = params
                .get("files")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            tauri::async_runtime::spawn_blocking(move || {
                set_file_input_files(&app, &session_id, node_id, &files)
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            Ok(json!({}))
        }
        "Input.insertText" => {
            let text = params
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let text_json = serde_json::to_string(&text).map_err(|e| e.to_string())?;
            let expr = format!(
                "window.__wbBridge ? window.__wbBridge.insertText({text_json}) : {{ ok: false }}"
            );
            let out = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(&app, &session_id, &expr, false, Duration::from_secs(8))
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            match out {
                EvalOutcome::Value { .. } => Ok(json!({})),
                EvalOutcome::Exception(msg) => Err(msg),
            }
        }
        "Input.dispatchKeyEvent" => {
            let p_json = serde_json::to_string(&params).map_err(|e| e.to_string())?;
            let expr = format!(
                "window.__wbBridge ? window.__wbBridge.dispatchKeyEvent({p_json}) : {{ ok: false }}"
            );
            let out = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(&app, &session_id, &expr, false, Duration::from_secs(5))
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            match out {
                EvalOutcome::Value { .. } => Ok(json!({})),
                EvalOutcome::Exception(msg) => Err(msg),
            }
        }
        "Input.dispatchMouseEvent" => {
            let p_json = serde_json::to_string(&params).map_err(|e| e.to_string())?;
            let expr = format!(
                "window.__wbBridge ? window.__wbBridge.dispatchMouseEvent({p_json}) : {{ ok: false }}"
            );
            let out = tauri::async_runtime::spawn_blocking(move || {
                eval_expression(&app, &session_id, &expr, false, Duration::from_secs(5))
            })
            .await
            .map_err(|e| format!("任务中断：{e}"))??;
            match out {
                EvalOutcome::Value { .. } => Ok(json!({})),
                EvalOutcome::Exception(msg) => Err(msg),
            }
        }
        // 系统输入队列中的原生鼠标事件（CGEvent）。用于跨域 iframe 里的验证码：
        // 页面内合成事件到不了 iframe 内部，必须让 WebKit 自己路由。
        "Nightwatch.prepareNativeInput" => {
            if let Err(error) = super::prepare_native_input(&app, &session_id, input_owner, conn_alive).await {
                let _ = super::cancel_native_input(input_owner);
                if super::restore_native_input(&app, &session_id, input_owner).await.is_err() {
                    let _ = super::release_native_input(input_owner);
                }
                return Err(error);
            }
            Ok(json!({}))
        }
        "Nightwatch.dispatchNativeMouse" => {
            let kind = params
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("mouseMoved")
                .to_string();
            let x = params.get("x").and_then(Value::as_f64).unwrap_or(f64::NAN);
            let y = params.get("y").and_then(Value::as_f64).unwrap_or(f64::NAN);
            if kind != "mouseReleased" && (!x.is_finite() || !y.is_finite()) {
                return Err("Nightwatch.dispatchNativeMouse 缺少有效坐标".to_string());
            }
            let buttons = params
                .get("buttons")
                .and_then(Value::as_i64)
                .unwrap_or(if kind == "mousePressed" { 1 } else { 0 });
            // 拒绝定位后视口发生变化的旧坐标。
            let viewport_height = params.get("viewportHeight").and_then(Value::as_f64);
            let sid = session_id.clone();
            let app_ref = app.clone();
            if let Err(error) = send_native_mouse(&app_ref, &sid, &kind, x, y, buttons, viewport_height, input_owner).await {
                let _ = super::cancel_native_input(input_owner);
                if super::restore_native_input(&app, &session_id, input_owner).await.is_err() {
                    let _ = super::release_native_input(input_owner);
                }
                return Err(error);
            }
            Ok(json!({}))
        }
        // 收尾：把工位切回后台静默。
        // 原生输入要求窗口可见并成为 key window，验证通过后必须还原，
        // 否则夜间无人值守会一直有个窗口敞在前台。
        "Nightwatch.restoreHidden" => {
            super::restore_native_input(&app, &session_id, input_owner).await?;
            Ok(json!({}))
        }
        "Nightwatch.debugGeometry" => {
            let app_ref = app.clone();
            let sid = session_id.clone();
            debug_geometry(&app_ref, &sid).await
        }
        other => Err(format!("内置浏览器 CDP 桥接暂未实现方法：{other}")),
    }
}
