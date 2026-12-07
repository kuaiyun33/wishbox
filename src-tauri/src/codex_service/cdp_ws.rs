//! 零额外依赖的 loopback RFC 6455 WebSocket 客户端，专用于连接本机 Codex 桌面端 CDP 调试端口。

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rand::RngCore;
use rand::rngs::OsRng;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Duration;
use url::Url;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// 校验 CDP WebSocket URL 必须是本机 loopback 且与期望端口一致。
pub(crate) fn is_safe_loopback_cdp_ws(raw: &str, expected_port: u16) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "ws" {
        return false;
    }
    if url.port() != Some(expected_port) {
        return false;
    }
    match url.host_str() {
        Some("127.0.0.1") | Some("localhost") | Some("::1") | Some("[::1]") => true,
        Some(other) => other
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false),
        None => false,
    }
}

/// 纯 Rust RFC 3174 SHA-1 实现，仅用于校验 WebSocket `Sec-WebSocket-Accept` 握手头。
fn sha1_digest(input: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (input.len() as u64) * 8;
    let mut padded = input.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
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
    for (idx, word) in [h0, h1, h2, h3, h4].iter().enumerate() {
        out[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub(crate) fn websocket_accept_key(client_key: &str) -> String {
    let mut combined = String::with_capacity(client_key.len() + WS_GUID.len());
    combined.push_str(client_key);
    combined.push_str(WS_GUID);
    STANDARD.encode(sha1_digest(combined.as_bytes()))
}

fn write_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> Result<(), String> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | (opcode & 0x0F)); // FIN = 1
    let len = payload.len();
    if len < 126 {
        frame.push(0x80 | (len as u8));
    } else if len <= u16::MAX as usize {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    let mut mask = [0u8; 4];
    OsRng.fill_bytes(&mut mask);
    frame.extend_from_slice(&mask);
    for (idx, &byte) in payload.iter().enumerate() {
        frame.push(byte ^ mask[idx & 3]);
    }
    stream
        .write_all(&frame)
        .map_err(|e| format!("发送 WebSocket 帧失败：{e}"))?;
    stream.flush().map_err(|e| format!("刷新 WebSocket 失败：{e}"))
}

enum WsFrame {
    Text(String),
    Ping(Vec<u8>),
    Pong,
    Close,
    Binary,
}

fn read_ws_frame<R: Read>(reader: &mut R) -> Result<WsFrame, String> {
    let mut message_opcode: Option<u8> = None;
    let mut assembled: Vec<u8> = Vec::new();

    loop {
        let mut head = [0u8; 2];
        reader
            .read_exact(&mut head)
            .map_err(|e| format!("读取 WebSocket 帧头失败：{e}"))?;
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
                    .map_err(|e| format!("读取 WebSocket 16 位长度失败：{e}"))?;
                u16::from_be_bytes(ext) as usize
            }
            _ => {
                let mut ext = [0u8; 8];
                reader
                    .read_exact(&mut ext)
                    .map_err(|e| format!("读取 WebSocket 64 位长度失败：{e}"))?;
                let val = u64::from_be_bytes(ext);
                if val > 16 * 1024 * 1024 {
                    return Err("WebSocket 帧过大".to_string());
                }
                val as usize
            }
        };
        let mask_key = if masked {
            let mut m = [0u8; 4];
            reader
                .read_exact(&mut m)
                .map_err(|e| format!("读取 WebSocket 掩码失败：{e}"))?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            reader
                .read_exact(&mut payload)
                .map_err(|e| format!("读取 WebSocket 帧负载失败：{e}"))?;
        }
        if let Some(mask) = mask_key {
            for (idx, b) in payload.iter_mut().enumerate() {
                *b ^= mask[idx & 3];
            }
        }

        match opcode {
            0x8 => return Ok(WsFrame::Close),
            0x9 => return Ok(WsFrame::Ping(payload)),
            0xA => return Ok(WsFrame::Pong),
            0x1 | 0x2 => {
                message_opcode = Some(opcode);
                assembled.extend_from_slice(&payload);
                if fin {
                    break;
                }
            }
            0x0 => {
                assembled.extend_from_slice(&payload);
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

    match message_opcode.unwrap_or(0x1) {
        0x1 => String::from_utf8(assembled)
            .map(WsFrame::Text)
            .map_err(|e| format!("WebSocket 文本不是合法 UTF-8：{e}")),
        _ => Ok(WsFrame::Binary),
    }
}

/// 在指定 CDP WebSocket target 上发送任意 CDP 命令并返回 `result` 对象。
pub(crate) fn cdp_call(
    ws_url: &str,
    expected_port: u16,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    if !is_safe_loopback_cdp_ws(ws_url, expected_port) {
        return Err("拒绝连接非本机或端口不匹配的 CDP 地址".to_string());
    }
    let parsed = Url::parse(ws_url).map_err(|e| format!("解析 CDP URL 失败：{e}"))?;
    let host = parsed.host_str().unwrap_or("127.0.0.1");
    let port = parsed.port().unwrap_or(expected_port);
    let path_and_query = match parsed.query() {
        Some(q) => format!("{}?{}", parsed.path(), q),
        None => parsed.path().to_string(),
    };
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|e| format!("解析本机地址失败：{e}"))?;

    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("连接 CDP 端口 {port} 失败：{e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let _ = stream.set_nodelay(true);

    let mut key_bytes = [0u8; 16];
    OsRng.fill_bytes(&mut key_bytes);
    let ws_key = STANDARD.encode(key_bytes);
    let expected_accept = websocket_accept_key(&ws_key);

    let handshake = format!(
        "GET {path_and_query} HTTP/1.1\r\n\
         Host: {host}:{port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {ws_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream
        .write_all(handshake.as_bytes())
        .map_err(|e| format!("发送 CDP 握手请求失败：{e}"))?;
    stream.flush().map_err(|e| format!("刷新握手失败：{e}"))?;

    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| format!("读取 CDP 握手响应失败：{e}"))?;
    if !status_line.contains("101") {
        return Err(format!("CDP WebSocket 握手被拒绝：{}", status_line.trim()));
    }

    let mut accept_matched = false;
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取 CDP 握手头失败：{e}"))?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("sec-websocket-accept")
            && val.trim() == expected_accept
        {
            accept_matched = true;
        }
    }
    if !accept_matched {
        return Err("CDP WebSocket 握手 Accept 校验失败".to_string());
    }

    let command = json!({
        "id": 1,
        "method": method,
        "params": params
    })
    .to_string();
    write_ws_frame(&mut stream, 0x1, command.as_bytes())?;

    // 读取响应直到 id == 1 返回
    for _ in 0..32 {
        match read_ws_frame(&mut reader)? {
            WsFrame::Text(text) => {
                let Ok(val) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if val.get("id").and_then(Value::as_u64) == Some(1) {
                    let _ = write_ws_frame(&mut stream, 0x8, &[]);
                    if let Some(err) = val.get("error") {
                        return Err(format!("CDP 执行错误：{err}"));
                    }
                    return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                }
            }
            WsFrame::Ping(payload) => {
                let _ = write_ws_frame(&mut stream, 0xA, &payload);
            }
            WsFrame::Pong | WsFrame::Binary => {}
            WsFrame::Close => return Err("CDP 连接被远端关闭".to_string()),
        }
    }

    Err("等待 CDP 执行结果超时".to_string())
}

/// 在指定 CDP WebSocket target 上执行一次 `Runtime.evaluate` 并返回 `result.value`。
pub(crate) fn cdp_evaluate(
    ws_url: &str,
    expected_port: u16,
    expression: &str,
    timeout: Duration,
) -> Result<Value, String> {
    let result = cdp_call(
        ws_url,
        expected_port,
        "Runtime.evaluate",
        json!({
            "expression": expression,
            "returnByValue": true,
            "awaitPromise": false
        }),
        timeout,
    )?;
    if let Some(exc) = result.get("exceptionDetails") {
        return Err(format!("页面脚本异常：{exc}"));
    }
    Ok(result.pointer("/result/value").cloned().unwrap_or(Value::Null))
}
