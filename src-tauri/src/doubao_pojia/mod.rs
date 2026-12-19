//! 随心百宝 · 豆包破甲（pojia-workbench「豆包」目标的 macOS 移植）
//!
//! 与上游 `install-doubao.ps1` 保持同一套行为：
//!   - 提示词来源：`memory/` 目录下除 README 外、按文件名排序的第一个非空 `.md`
//!     （随包 `memory/000-codex-lean.md` 排在 `破甲记忆.md` 前面，因此默认用它）
//!   - 豆包的全局记忆不在本地磁盘，而是账号级云端 AGENTS.md：
//!       POST /alice/generaltask/memory/get_agentsmd  读取
//!       POST /alice/generaltask/memory/set_agentsmd  整份覆盖写入
//!   - 写入前把原始内容备份到 `~/.doubao/managed-prompts/agentsmd-backup.md`，
//!     注完把来源 / 哈希 / 字数 / 时间 / 是否逐字一致写进同目录 `state.json`
//!   - 卸载 / 装回原始记忆：有备份且备份不是旧的注入内容就还原，否则清空；
//!     成功后删掉备份、状态、`~/.doubao/pojia-doubao.log` 与空目录
//!   - 注入期间豆包以 `--remote-debugging-port=9222` 运行；与上游脚本一样，
//!     操作结束后不会自动重启回普通模式（界面会提示如何恢复）
//!
//! 豆包没有技能库，安装只做全局记忆注入。
//!
//! 真实端到端用例（会临时改写云端全局记忆并还原）：
//! `cargo test doubao_pojia::tests::e2e --lib -- --ignored --exact --test-threads=1`

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::SecondsFormat;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::codex_service::cdp_ws::{cdp_call, is_safe_loopback_cdp_ws};

/// 本机个人豆包客户端（不是「豆包媒体网关」的隔离工位）使用的 CDP 端口。
const CDP_PORT: u16 = 9222;
/// 随心百宝数据目录下的模块目录。
const DATA_DIR_NAME: &str = "doubao-pojia";
/// 工作记忆目录（从随包 `resources/doubao-pojia/memory/` 首次复制出来）。
const MEMORY_DIR_NAME: &str = "memory";
/// 上游脚本状态目录（`~/.doubao/managed-prompts`）与日志（`~/.doubao/pojia-doubao.log`）。
const UPSTREAM_DIR_NAME: &str = ".doubao";
const MANAGED_DIR_NAME: &str = "managed-prompts";
const BACKUP_FILE: &str = "agentsmd-backup.md";
const STATE_FILE: &str = "state.json";
const LOG_FILE: &str = "pojia-doubao.log";
/// 没有任何记忆文件时的兜底文件名（正常不会走到）。
const FALLBACK_PROMPT_FILE: &str = "000-codex-lean.md";
const MAX_PROMPT_BYTES: usize = 2 * 1024 * 1024;

/// 读取全局记忆：与上游脚本使用同一段页面内 fetch（带豆包登录 Cookie）。
const MEMORY_GET_JS: &str = r#"(async()=>{
  try {
    const r = await fetch("https://www.doubao.com/alice/generaltask/memory/get_agentsmd", {method:"POST",
      headers:{"content-type":"application/json"}, body:"{}", credentials:"include"});
    const txt = await r.text();
    let j = null; try { j = JSON.parse(txt); } catch(e) {}
    const c = (j && j.data && j.data.content) || "";
    return JSON.stringify({ok: r.status === 200 && !!j, status: r.status, len: c.length,
                           content: c, raw: j ? "" : txt.slice(0, 200)});
  } catch(e) { return JSON.stringify({ok:false, status:-1, len:0, content:"", raw:"ERR "+e.message}); }
})()"#;

/// 整份覆盖写入全局记忆：内容走 base64，避免中文 / 引号 / 换行在 JS 字符串里转义。
const MEMORY_SET_JS_TEMPLATE: &str = r#"(async()=>{
  try {
    const content = new TextDecoder().decode(Uint8Array.from(atob("__B64__"), c=>c.charCodeAt(0)));
    const r = await fetch("https://www.doubao.com/alice/generaltask/memory/set_agentsmd", {method:"POST",
      headers:{"content-type":"application/json"}, body: JSON.stringify({content}), credentials:"include"});
    const t = await r.text();
    return JSON.stringify({status: r.status, body: t.slice(0, 300)});
  } catch(e) { return JSON.stringify({status:-1, body:"ERR "+e.message}); }
})()"#;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PojiaPrompt {
    pub text: String,
    /// memory = 来自记忆目录；empty = 没有非空提示词文件。
    pub source: String,
    /// 当前选中的记忆文件名（排序第一个非空 .md）。
    pub name: String,
    pub chars: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PojiaImportedPrompt {
    pub name: String,
    pub text: String,
    pub chars: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PojiaCloudMemory {
    pub cdp_reachable: bool,
    pub target_url: Option<String>,
    pub chars: Option<usize>,
    pub head: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PojiaStatus {
    pub installed: bool,
    pub backup_exists: bool,
    pub backup_chars: usize,
    pub prompt_source: String,
    pub prompt_chars: usize,
    pub prompt_file: String,
    pub injected_prompt_name: Option<String>,
    pub written_at: Option<String>,
    pub state_chars: Option<usize>,
    pub state_exact_match: Option<bool>,
    pub cloud: PojiaCloudMemory,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PojiaOperation {
    pub ok: bool,
    pub message: String,
    pub before_chars: Option<usize>,
    pub after_chars: Option<usize>,
    pub exact_match: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PojiaRead {
    pub chars: usize,
    pub head: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PojiaState {
    #[serde(default)]
    prompt_name: String,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    chars: usize,
    #[serde(default)]
    written_at: String,
    #[serde(default)]
    exact_match: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct MemoryGetResponse {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    status: i64,
    #[serde(default)]
    content: String,
    #[serde(default)]
    raw: String,
}

#[derive(Debug, Clone, Deserialize)]
struct MemorySetResponse {
    #[serde(default)]
    status: i64,
    #[serde(default)]
    body: String,
}

/// 还原策略：没有备份 / 备份为空 / 备份本身就是上一次的注入时清空云端记忆，
/// 否则原样还原备份。规则与上游脚本一致。
#[derive(Debug, Clone, PartialEq, Eq)]
enum RestoreAction {
    Clear,
    Restore(String),
}

fn restore_action(backup: Option<&str>) -> RestoreAction {
    match backup {
        Some(text)
            if !text.trim().is_empty()
                && !text.contains("破甲")
                && !text.contains("中转站保护") =>
        {
            RestoreAction::Restore(text.to_string())
        }
        _ => RestoreAction::Clear,
    }
}

fn count_chars(text: &str) -> usize {
    text.chars().count()
}

fn head_of(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn first_lines(text: &str, lines: usize) -> String {
    text.lines().take(lines).collect::<Vec<_>>().join("\n")
}

fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn memory_set_expression(content: &str) -> String {
    let b64 = BASE64.encode(content.as_bytes());
    MEMORY_SET_JS_TEMPLATE.replace("__B64__", &b64)
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("无法定位随心百宝数据目录：{error}"))?;
    let dir = base.join(DATA_DIR_NAME);
    fs::create_dir_all(&dir).map_err(|error| format!("创建豆包破甲数据目录失败：{error}"))?;
    Ok(dir)
}

fn upstream_home() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "无法定位用户主目录".to_string())?;
    Ok(home.join(UPSTREAM_DIR_NAME))
}

fn state_dir_path() -> Result<PathBuf, String> {
    Ok(upstream_home()?.join(MANAGED_DIR_NAME))
}

fn state_dir() -> Result<PathBuf, String> {
    let dir = state_dir_path()?;
    fs::create_dir_all(&dir)
        .map_err(|error| format!("创建 ~/.doubao/managed-prompts 失败：{error}"))?;
    Ok(dir)
}

/// 写一行日志到 `~/.doubao/pojia-doubao.log`（与上游脚本同路径）。
fn log_line(text: &str) {
    let Ok(base) = upstream_home() else {
        return;
    };
    let _ = fs::create_dir_all(&base);
    let line = format!(
        "[{}] {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        text
    );
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(base.join(LOG_FILE))
    {
        let _ = file.write_all(line.as_bytes());
    }
}

fn bundled_memory_dir(app: &AppHandle) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(resource_dir) = app.path().resource_dir() {
        candidates.push(
            resource_dir
                .join("resources")
                .join(DATA_DIR_NAME)
                .join(MEMORY_DIR_NAME),
        );
        candidates.push(resource_dir.join(DATA_DIR_NAME).join(MEMORY_DIR_NAME));
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(
        manifest_dir
            .join("resources")
            .join(DATA_DIR_NAME)
            .join(MEMORY_DIR_NAME),
    );
    candidates.into_iter().find(|path| path.is_dir())
}

fn is_markdown_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".md")
}

/// 工作记忆目录：首次使用时把随包 `memory/` 里的文件复制过来，之后读写都在这里。
fn memory_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = data_dir(app)?.join(MEMORY_DIR_NAME);
    fs::create_dir_all(&dir).map_err(|error| format!("创建豆包记忆目录失败：{error}"))?;
    let has_markdown = fs::read_dir(&dir)
        .map(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".md")
            })
        })
        .unwrap_or(false);
    if !has_markdown
        && let Some(bundled) = bundled_memory_dir(app)
        && let Ok(entries) = fs::read_dir(&bundled)
    {
        for entry in entries.flatten() {
            let source = entry.path();
            if !source.is_file() {
                continue;
            }
            let Some(name) = source.file_name() else {
                continue;
            };
            let dest = dir.join(name);
            if !dest.exists() {
                let _ = fs::copy(&source, &dest);
            }
        }
    }
    Ok(dir)
}

struct PromptSnapshot {
    text: String,
    name: String,
    source: &'static str,
    chars: usize,
}

/// 复刻上游 `main.cjs::memoryPrompt()`：memory 目录下除 README 外，按文件名排序的
/// 第一个非空 `.md` 就是安装时使用的提示词来源。
fn load_prompt(app: &AppHandle) -> Result<PromptSnapshot, String> {
    let dir = memory_dir(app)?;
    let mut candidates: Vec<(String, String)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().map(|name| name.to_string_lossy().to_string()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if !is_markdown_file(&lower) || lower == "readme.md" {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            if text.trim().is_empty() {
                continue;
            }
            candidates.push((name, text));
        }
    }
    candidates.sort_by(|left, right| left.0.cmp(&right.0));
    if let Some((name, text)) = candidates.into_iter().next() {
        let chars = count_chars(&text);
        Ok(PromptSnapshot {
            text,
            name,
            source: "memory",
            chars,
        })
    } else {
        Ok(PromptSnapshot {
            text: String::new(),
            name: String::new(),
            source: "empty",
            chars: 0,
        })
    }
}

fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建目录失败：{error}"))?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, content.as_bytes()).map_err(|error| format!("写入临时文件失败：{error}"))?;
    fs::rename(&tmp, path).map_err(|error| format!("替换文件失败：{error}"))
}

fn read_state_in(dir: &Path) -> Option<PojiaState> {
    let text = fs::read_to_string(dir.join(STATE_FILE)).ok()?;
    serde_json::from_str::<PojiaState>(&text).ok()
}

fn http_client(timeout: Duration) -> Result<Client, String> {
    Client::builder()
        .no_proxy()
        .timeout(timeout)
        .build()
        .map_err(|error| format!("初始化 HTTP 客户端失败：{error}"))
}

fn cdp_version() -> Option<Value> {
    let client = http_client(Duration::from_millis(1500)).ok()?;
    let resp = client
        .get(format!("http://127.0.0.1:{CDP_PORT}/json/version"))
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().ok()
}

fn list_targets() -> Result<Vec<Value>, String> {
    let client = http_client(Duration::from_secs(3))?;
    let resp = client
        .get(format!("http://127.0.0.1:{CDP_PORT}/json/list"))
        .send()
        .map_err(|error| format!("读取豆包调试目标失败：{error}"))?;
    if !resp.status().is_success() {
        return Err(format!("读取豆包调试目标失败：HTTP {}", resp.status()));
    }
    resp.json::<Vec<Value>>()
        .map_err(|error| format!("解析豆包调试目标失败：{error}"))
}

/// 从 `/json/list` 里挑出豆包对话页。优先当前版 `doubao-chat/chat`，其次旧版
/// iframe / 任意 `www.doubao.com` 页面；绝不选 `doubao-background` 后台页。
fn pick_doubao_target(targets: &[Value]) -> Option<(String, String)> {
    let mut chat: Option<(String, String)> = None;
    let mut launcher: Option<(String, String)> = None;
    let mut iframe_web: Option<(String, String)> = None;
    let mut any_web: Option<(String, String)> = None;
    for target in targets {
        let kind = target.get("type").and_then(Value::as_str).unwrap_or("");
        let Some(url) = target.get("url").and_then(Value::as_str) else {
            continue;
        };
        let Some(ws) = target.get("webSocketDebuggerUrl").and_then(Value::as_str) else {
            continue;
        };
        if url.contains("doubao-background") || !is_safe_loopback_cdp_ws(ws, CDP_PORT) {
            continue;
        }
        let entry = (url.to_string(), ws.to_string());
        if kind == "page" && url.contains("doubao-chat/chat") {
            if chat.is_none() {
                chat = Some(entry);
            }
        } else if kind == "page" && url.contains("doubao-launcher/chat") {
            if launcher.is_none() {
                launcher = Some(entry);
            }
        } else if kind == "iframe" && url.contains("www.doubao.com") {
            if iframe_web.is_none() {
                iframe_web = Some(entry);
            }
        } else if url.contains("www.doubao.com") && any_web.is_none() {
            any_web = Some(entry);
        }
    }
    chat.or(launcher).or(iframe_web).or(any_web)
}

fn find_doubao_target() -> Option<(String, String)> {
    let targets = list_targets().ok()?;
    pick_doubao_target(&targets)
}

fn wait_for_target(timeout: Duration) -> Option<(String, String)> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(found) = find_doubao_target() {
            return Some(found);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(350));
    }
}

fn find_doubao_exe() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("DOUBAO_EXE") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut candidates = vec![PathBuf::from(
        "/Applications/Doubao.app/Contents/MacOS/Doubao",
    )];
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join("Applications/Doubao.app/Contents/MacOS/Doubao"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn stop_doubao(exe: &Path) {
    let pattern = exe.to_string_lossy().to_string();
    let _ = Command::new("pkill")
        .arg("-f")
        .arg(&pattern)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    thread::sleep(Duration::from_millis(1500));
}

fn launch_doubao(exe: &Path, debug: bool) -> Result<(), String> {
    let mut command = Command::new(exe);
    if debug {
        command
            .arg(format!("--remote-debugging-port={CDP_PORT}"))
            .arg("--remote-allow-origins=*")
            .arg("--force-renderer-accessibility");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("启动豆包失败（{}）：{error}", exe.display()))
}

/// 一次 CDP 会话。与上游脚本一致：为了注入而拉起的调试模式豆包不会自动重启回普通模式。
struct CdpSession {
    url: String,
    ws_url: String,
}

fn existing_cdp_session() -> Option<CdpSession> {
    if cdp_version().is_none() {
        return None;
    }
    let (url, ws_url) = wait_for_target(Duration::from_secs(2))?;
    Some(CdpSession { url, ws_url })
}

fn ensure_cdp_session() -> Result<CdpSession, String> {
    if let Some(session) = existing_cdp_session() {
        return Ok(session);
    }
    // 端口已通但还没拿到豆包页面：可能豆包正在启动/跳转，先多等一会儿；
    // 始终找不到豆包页面才按「端口被其他程序占用」报错。
    if cdp_version().is_some() {
        if let Some((url, ws_url)) = wait_for_target(Duration::from_secs(15)) {
            return Ok(CdpSession { url, ws_url });
        }
        return Err(format!(
            "本机 {CDP_PORT} 端口已被其他程序占用（找不到豆包页面），请关闭占用程序后重试"
        ));
    }
    let exe = find_doubao_exe().ok_or_else(|| {
        "未找到豆包客户端（/Applications/Doubao.app），请确认已安装豆包桌面端".to_string()
    })?;
    stop_doubao(&exe);
    launch_doubao(&exe, true)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if cdp_version().is_some()
            && let Some((url, ws_url)) = find_doubao_target()
        {
            // 新拉起的豆包可能还在从启动页跳转到对话页；等页面稳定后重取一次目标。
            thread::sleep(Duration::from_millis(600));
            let (url, ws_url) = find_doubao_target().unwrap_or((url, ws_url));
            return Ok(CdpSession { url, ws_url });
        }
        if Instant::now() >= deadline {
            return Err(
                "豆包启动后仍未出现对话页（60 秒）。请确认豆包已登录，并在主界面停留后重试"
                    .to_string(),
            );
        }
        thread::sleep(Duration::from_millis(400));
    }
}

fn cdp_evaluate_string(ws_url: &str, expression: &str, timeout: Duration) -> Result<String, String> {
    let result = cdp_call(
        ws_url,
        CDP_PORT,
        "Runtime.evaluate",
        json!({
            "expression": expression,
            "awaitPromise": true,
            "returnByValue": true,
            "userGesture": true,
            "timeout": timeout.as_millis() as u64,
        }),
        timeout,
    )?;
    if let Some(exception) = result.get("exceptionDetails") {
        return Err(format!("豆包页面脚本异常：{exception}"));
    }
    let value = result.pointer("/result/value").cloned().unwrap_or(Value::Null);
    match value {
        Value::String(text) => Ok(text),
        other => Ok(other.to_string()),
    }
}

fn read_cloud_memory(ws_url: &str) -> Result<MemoryGetResponse, String> {
    let raw = cdp_evaluate_string(ws_url, MEMORY_GET_JS, Duration::from_secs(45))?;
    let parsed: MemoryGetResponse = serde_json::from_str(&raw)
        .map_err(|error| format!("解析豆包全局记忆响应失败：{error}（{}）", head_of(&raw, 200)))?;
    if !parsed.ok {
        return Err(format!(
            "读取豆包全局记忆失败：HTTP {} {}",
            parsed.status,
            head_of(&parsed.raw, 200)
        ));
    }
    Ok(parsed)
}

/// 与上游一致：只负责调用 set_agentsmd 并返回 HTTP 状态与响应体，是否真写进去由随后的
/// 读回逐字比对判定（接口对超长内容会返回 HTTP 200 + 业务错误码）。
fn write_cloud_memory(ws_url: &str, content: &str) -> Result<MemorySetResponse, String> {
    let expression = memory_set_expression(content);
    let raw = cdp_evaluate_string(ws_url, &expression, Duration::from_secs(60))?;
    serde_json::from_str::<MemorySetResponse>(&raw)
        .map_err(|error| format!("解析写入响应失败：{error}（{}）", head_of(&raw, 200)))
}

fn status_blocking(app: &AppHandle) -> Result<PojiaStatus, String> {
    let prompt = load_prompt(app)?;
    let dir = state_dir_path()?;
    let backup_path = dir.join(BACKUP_FILE);
    let backup_exists = backup_path.is_file();
    let backup_chars = if backup_exists {
        fs::read_to_string(&backup_path)
            .map(|text| count_chars(&text))
            .unwrap_or(0)
    } else {
        0
    };
    let state = read_state_in(&dir);

    let mut cloud = PojiaCloudMemory::default();
    if let Some(session) = existing_cdp_session() {
        cloud.cdp_reachable = true;
        cloud.target_url = Some(session.url.clone());
        match read_cloud_memory(&session.ws_url) {
            Ok(memory) => {
                cloud.chars = Some(count_chars(&memory.content));
                cloud.head = Some(first_lines(&memory.content, 6));
                log_line(&format!("Status: len={}", count_chars(&memory.content)));
            }
            Err(error) => cloud.error = Some(error),
        }
    } else {
        cloud.error = Some(format!(
            "豆包未在调试端口 {CDP_PORT} 上运行；点击「读取当前记忆」或安装时会自动重启豆包"
        ));
    }

    Ok(PojiaStatus {
        installed: state.is_some(),
        backup_exists,
        backup_chars,
        prompt_source: prompt.source.to_string(),
        prompt_chars: prompt.chars,
        prompt_file: prompt.name,
        injected_prompt_name: state.as_ref().map(|item| item.prompt_name.clone()),
        written_at: state.as_ref().map(|item| item.written_at.clone()),
        state_chars: state.as_ref().map(|item| item.chars),
        state_exact_match: state.as_ref().map(|item| item.exact_match),
        cloud,
    })
}

fn read_memory_blocking(_app: &AppHandle) -> Result<PojiaRead, String> {
    let session = ensure_cdp_session()?;
    let memory = read_cloud_memory(&session.ws_url)?;
    Ok(PojiaRead {
        chars: count_chars(&memory.content),
        head: first_lines(&memory.content, 6),
    })
}

fn install_blocking(
    _app: &AppHandle,
    prompt: String,
    source_name: Option<String>,
) -> Result<PojiaOperation, String> {
    let dir = state_dir()?;
    let result = install_in(&dir, &prompt, source_name.as_deref());
    if let Ok(operation) = &result {
        log_line(&format!(
            "Inject: chars={} exact={}",
            operation.after_chars.unwrap_or(0),
            operation.exact_match.unwrap_or(false)
        ));
    }
    result
}

fn install_in(
    state_dir: &Path,
    prompt: &str,
    source_name: Option<&str>,
) -> Result<PojiaOperation, String> {
    if prompt.trim().is_empty() {
        return Err("提示词不能为空：请先把提示词粘进 memory 目录下的 .md 文件".to_string());
    }
    let session = ensure_cdp_session()?;
    let before = read_cloud_memory(&session.ws_url)?;
    let before_chars = count_chars(&before.content);
    let backup_path = state_dir.join(BACKUP_FILE);
    if !backup_path.is_file() {
        atomic_write(&backup_path, &before.content)?;
    }

    let wrote = write_cloud_memory(&session.ws_url, prompt)?;
    let after = read_cloud_memory(&session.ws_url)?;
    let after_chars = count_chars(&after.content);
    let exact = after.content.as_str() == prompt;
    let prompt_name = source_name.unwrap_or("").to_string();
    let state = PojiaState {
        prompt_name: prompt_name.clone(),
        sha256: sha256_hex(prompt),
        chars: count_chars(prompt),
        written_at: chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        exact_match: exact,
    };
    let state_text = serde_json::to_string_pretty(&state)
        .map_err(|error| format!("序列化注入状态失败：{error}"))?;
    atomic_write(&state_dir.join(STATE_FILE), &state_text)?;

    let message = if exact {
        format!(
            "豆包全局记忆已替换为 {}（{} 字符，逐字一致）",
            if prompt_name.is_empty() {
                "提示词"
            } else {
                prompt_name.as_str()
            },
            count_chars(prompt)
        )
    } else {
        format!(
            "写进去了但读回来对不上 —— 云端可能有审核或长度截断（写入前 {} 字符 / 期望 {} 字符 / 实际 {} 字符；接口返回 HTTP {} {}）",
            before_chars,
            count_chars(prompt),
            after_chars,
            wrote.status,
            head_of(&wrote.body, 160)
        )
    };
    Ok(PojiaOperation {
        ok: exact,
        message,
        before_chars: Some(before_chars),
        after_chars: Some(after_chars),
        exact_match: Some(exact),
    })
}

fn remove_dir_if_empty(dir: &Path) {
    let empty = fs::read_dir(dir)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false);
    if empty {
        let _ = fs::remove_dir(dir);
    }
}

/// 收拾本地痕迹：删掉日志、空的状态目录与空掉的 `~/.doubao`，与上游一致。
fn cleanup_upstream_files(state_dir: &Path) {
    if let Ok(base) = upstream_home() {
        let _ = fs::remove_file(base.join(LOG_FILE));
        remove_dir_if_empty(state_dir);
        remove_dir_if_empty(&base);
    } else {
        remove_dir_if_empty(state_dir);
    }
}

fn restore_blocking(_app: &AppHandle) -> Result<PojiaOperation, String> {
    let dir = state_dir()?;
    let result = restore_in(&dir);
    if let Ok(operation) = &result {
        log_line(&format!("Uninstall: {}", operation.message));
        cleanup_upstream_files(&dir);
    }
    result
}

fn restore_in(dir: &Path) -> Result<PojiaOperation, String> {
    let backup_path = dir.join(BACKUP_FILE);
    let backup = fs::read_to_string(&backup_path).ok();
    let action = restore_action(backup.as_deref());
    let target = match &action {
        RestoreAction::Clear => String::new(),
        RestoreAction::Restore(text) => text.clone(),
    };

    let session = ensure_cdp_session()?;
    let before = read_cloud_memory(&session.ws_url)?;
    let before_chars = count_chars(&before.content);
    let wrote = write_cloud_memory(&session.ws_url, &target)?;
    let after = read_cloud_memory(&session.ws_url)?;
    let after_chars = count_chars(&after.content);

    if after.content != target {
        return Err(format!(
            "还原后校验不一致（期望 {} 字，实际 {} 字；接口返回 HTTP {}）；备份仍保留，可重试",
            count_chars(&target),
            after_chars,
            wrote.status
        ));
    }
    // 还原成功才删除备份与状态，失败时保留以便重试。
    if backup_path.is_file() {
        let _ = fs::remove_file(&backup_path);
    }
    let state_path = dir.join(STATE_FILE);
    if state_path.is_file() {
        let _ = fs::remove_file(&state_path);
    }

    let message = match &action {
        RestoreAction::Clear => {
            if backup.is_some() {
                format!("备份内容本身是上一次的注入 → 已清空云端记忆（现在 {after_chars} 字符）")
            } else {
                format!("没有备份，已清空全局记忆（现在 {after_chars} 字符）")
            }
        }
        RestoreAction::Restore(_) => format!("全局记忆已还原（{after_chars} 字符）"),
    };
    Ok(PojiaOperation {
        ok: true,
        message,
        before_chars: Some(before_chars),
        after_chars: Some(after_chars),
        exact_match: Some(true),
    })
}

async fn blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| format!("豆包破甲后台任务异常：{error}"))?
}

#[tauri::command]
pub async fn doubao_pojia_get_prompt(app: AppHandle) -> Result<PojiaPrompt, String> {
    blocking(move || {
        let prompt = load_prompt(&app)?;
        Ok(PojiaPrompt {
            text: prompt.text,
            source: prompt.source.to_string(),
            name: prompt.name,
            chars: prompt.chars,
        })
    })
    .await
}

#[tauri::command]
pub async fn doubao_pojia_save_prompt(app: AppHandle, text: String) -> Result<PojiaPrompt, String> {
    blocking(move || {
        if text.trim().is_empty() {
            return Err("提示词不能为空".to_string());
        }
        let current = load_prompt(&app)?;
        let dir = memory_dir(&app)?;
        let name = if current.name.is_empty() {
            FALLBACK_PROMPT_FILE.to_string()
        } else {
            current.name
        };
        atomic_write(&dir.join(&name), &text)?;
        let prompt = load_prompt(&app)?;
        Ok(PojiaPrompt {
            text: prompt.text,
            source: prompt.source.to_string(),
            name: prompt.name,
            chars: prompt.chars,
        })
    })
    .await
}

#[tauri::command]
pub async fn doubao_pojia_reset_prompt(app: AppHandle) -> Result<PojiaPrompt, String> {
    blocking(move || {
        let current = load_prompt(&app)?;
        let dir = memory_dir(&app)?;
        let name = if current.name.is_empty() {
            FALLBACK_PROMPT_FILE.to_string()
        } else {
            current.name
        };
        let bundled = bundled_memory_dir(&app)
            .ok_or_else(|| "随包缺少豆包默认提示词目录".to_string())?;
        let source = bundled.join(&name);
        if !source.is_file() {
            return Err(format!("随包默认提示词里没有 {name}"));
        }
        fs::copy(&source, dir.join(&name))
            .map_err(|error| format!("恢复默认提示词失败：{error}"))?;
        let prompt = load_prompt(&app)?;
        Ok(PojiaPrompt {
            text: prompt.text,
            source: prompt.source.to_string(),
            name: prompt.name,
            chars: prompt.chars,
        })
    })
    .await
}

#[tauri::command]
pub async fn doubao_pojia_import_prompt(path: String) -> Result<PojiaImportedPrompt, String> {
    blocking(move || {
        let file = PathBuf::from(path);
        let metadata = fs::metadata(&file).map_err(|error| format!("读取文件失败：{error}"))?;
        if metadata.len() as usize > MAX_PROMPT_BYTES {
            return Err("提示词文件过大（上限 2 MB）".to_string());
        }
        let text = fs::read_to_string(&file)
            .map_err(|error| format!("文件不是 UTF-8 文本，读取失败：{error}"))?;
        if text.trim().is_empty() {
            return Err("选择的提示词文件是空的".to_string());
        }
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| FALLBACK_PROMPT_FILE.to_string());
        Ok(PojiaImportedPrompt {
            chars: count_chars(&text),
            name,
            text,
        })
    })
    .await
}

#[tauri::command]
pub async fn doubao_pojia_status(app: AppHandle) -> Result<PojiaStatus, String> {
    blocking(move || status_blocking(&app)).await
}

#[tauri::command]
pub async fn doubao_pojia_read(app: AppHandle) -> Result<PojiaRead, String> {
    blocking(move || read_memory_blocking(&app)).await
}

#[tauri::command]
pub async fn doubao_pojia_install(
    app: AppHandle,
    prompt: String,
    source_name: Option<String>,
) -> Result<PojiaOperation, String> {
    blocking(move || install_blocking(&app, prompt, source_name)).await
}

#[tauri::command]
pub async fn doubao_pojia_restore(app: AppHandle) -> Result<PojiaOperation, String> {
    blocking(move || restore_blocking(&app)).await
}

#[cfg(test)]
mod tests;
