//! 豆包媒体网关 macOS 原生运行时控制面：
//! - 探测本机 Node / Chromium 浏览器 / Python3 / FFmpeg 与打包引擎脚本目录
//! - 管理独立隔离 Chrome 工位（无头静默 / 前台扫码登录自动回切 / 前台查看 / 进程树精准清理）
//! - 管理本地 HTTP 媒体网关子进程与端口冲突恢复
//! - 管理 macOS LaunchAgent 开机自启与活动日志缓冲

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

use crate::codex_service::cdp_ws::{cdp_call, cdp_evaluate, is_safe_loopback_cdp_ws};

use super::models::{
    ArkKeyEntry, ArkPoolState, ArkPoolSummary, DetectedBrowser, DoubaoMediaConfig, GatewayStats,
    GatewayStatus, IsolationReport, LogEntry, PreviewFileResponse, RuntimeEnvInfo, WorkerStatus,
};
use super::store;

const DOUBAO_WEB_CHAT_URL: &str = "https://www.doubao.com/chat/";
const DEFAULT_CHROME_MAJOR: &str = "147";
const LAUNCH_AGENT_LABEL: &str = "app.wishbox.doubao-media";
const ACTIVITY_LOG_CAP: usize = 200;
/// 豆包媒体网关在全局共用 `embedded_browser` 中的逻辑会话 ID（绑定独立持久化 `WKWebsiteDataStore`）。
pub(crate) const EMBEDDED_SESSION_ID: &str = "doubao-media";
const EMBEDDED_BROWSER_SENTINEL: &str = "embedded";
const EMBEDDED_BROWSER_DISPLAY_NAME: &str = "内置浏览器（WKWebView · 零 Dock 占用）";

/// 判断当前配置是否使用随心百宝内置原生 `WKWebView`（留空或 `embedded` 时默认启用，不碰系统 Chrome）。
pub(crate) fn uses_embedded_browser(cfg: &DoubaoMediaConfig) -> bool {
    let trimmed = cfg.browser_bin.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case(EMBEDDED_BROWSER_SENTINEL)
}

/// 推断当前运行中的 `随心百宝.app` 路径（用于 LaunchAgent 静默唤醒内置浏览器）。
fn resolve_wishbox_app_bundle() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.extension().and_then(|s| s.to_str()) == Some("app")
                && !ancestor.display().to_string().contains("/target/")
            {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    let installed = PathBuf::from("/Applications/随心百宝.app");
    if installed.is_dir() {
        return Some(installed);
    }
    None
}

/// 字节跳动 / 豆包网页版核心登录态认证 Cookie 名称（仅用于存在性判断，绝不输出值）。
const DOUBAO_AUTH_COOKIE_NAMES: &[&str] = &[
    "sessionid",
    "sessionid_ss",
    "sid_tt",
    "sid_guard",
    "uid_tt",
    "uid_tt_ss",
    "passport_auth_status",
    "passport_auth_status_ss",
    "sso_uid_tt",
    "sso_uid_tt_ss",
];

static ACTIVITY_LOGS: OnceLock<Mutex<VecDeque<LogEntry>>> = OnceLock::new();
static LAST_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();
/// 登录监听线程代际号：每次启动新登录流或停止工位自增，防止旧线程并发误关新窗口。
static LOGIN_WATCHER_GEN: AtomicU64 = AtomicU64::new(0);
static LOGIN_WATCHER_ACTIVE: AtomicBool = AtomicBool::new(false);
static PROBE_CACHE: OnceLock<Mutex<Option<(Instant, ProbeToolsCache)>>> = OnceLock::new();
static UA_CACHE: OnceLock<Mutex<std::collections::HashMap<String, String>>> = OnceLock::new();

/// 动态匹配本机浏览器真实主版本号构造正常 macOS UA（去除 HeadlessChrome 且避免 UA 与 Sec-CH-UA 版本冲突）。
fn resolve_chrome_user_agent(browser_bin: &str) -> String {
    let key = browser_bin.trim().to_string();
    let cache = UA_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Some(hit) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned() {
        return hit;
    }
    let major = run_cmd_capture(&key, &["--version"])
        .and_then(|raw| {
            raw.split_whitespace()
                .find_map(|tok| tok.split('.').next().filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())))
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| DEFAULT_CHROME_MAJOR.to_string());
    let ua = format!(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
    );
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(key, ua.clone());
    ua
}

#[derive(Debug, Clone)]
struct ProbeToolsCache {
    node_bin: String,
    node_version: String,
    python_bin: String,
    python_pillow_ready: bool,
    ffmpeg_bin: String,
    detected_browsers: Vec<DetectedBrowser>,
}

pub(crate) fn push_activity(level: &str, source: &str, message: impl Into<String>, detail: Option<Value>) {
    let msg = message.into();
    crate::applog::log_line!("[doubao-media:{source}] {msg}");
    let entry = LogEntry {
        ts: chrono::Utc::now().to_rfc3339(),
        level: level.to_string(),
        source: source.to_string(),
        message: msg,
        detail,
    };
    let mut guard = ACTIVITY_LOGS
        .get_or_init(|| Mutex::new(VecDeque::with_capacity(ACTIVITY_LOG_CAP)))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.push_front(entry);
    while guard.len() > ACTIVITY_LOG_CAP {
        guard.pop_back();
    }
}

pub(crate) fn list_activity_logs() -> Vec<LogEntry> {
    ACTIVITY_LOGS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

pub(crate) fn clear_activity_logs() {
    let mut guard = ACTIVITY_LOGS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.clear();
}

pub(crate) fn set_last_error(err: Option<String>) {
    let mut guard = LAST_ERROR
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = err;
}

pub(crate) fn get_last_error() -> Option<String> {
    LAST_ERROR
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub(crate) fn emit_updated(app: &AppHandle) {
    let _ = app.emit("doubao-media://updated", ());
}

pub(crate) fn invalidate_probe_cache() {
    if let Some(lock) = PROBE_CACHE.get() {
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
}

fn no_proxy_client(timeout_secs: u64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))
}

/// 查找内置豆包媒体引擎目录（打包 `.app` 内资源优先，开发模式自动定位仓库内 `src-tauri/resources/doubao-media`）。
pub(crate) fn resolve_engine_dir(app: &AppHandle) -> PathBuf {
    let mut candidates = Vec::new();
    if let Ok(res_dir) = app.path().resource_dir() {
        candidates.push(res_dir.join("resources").join("doubao-media"));
        candidates.push(res_dir.join("doubao-media"));
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest_dir.join("resources").join("doubao-media"));
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("src-tauri").join("resources").join("doubao-media"));
        candidates.push(cwd.join("resources").join("doubao-media"));
    }
    for c in &candidates {
        if c.join("media_api_server.mjs").is_file() && c.join("mcp_server.mjs").is_file() {
            return c.clone();
        }
    }
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("resources/doubao-media"))
}

fn run_cmd_capture(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn detect_browsers() -> Vec<DetectedBrowser> {
    let mut list = Vec::new();
    let mut specs: Vec<(&str, PathBuf)> = vec![
        (
            "Google Chrome",
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        ),
        (
            "Microsoft Edge",
            PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
        ),
        (
            "Brave Browser",
            PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        ),
        (
            "Chromium",
            PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
        ),
        (
            "Google Chrome Canary",
            PathBuf::from(
                "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
            ),
        ),
    ];
    if let Some(home) = dirs::home_dir() {
        specs.push((
            "Google Chrome (用户)",
            home.join("Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        ));
        specs.push((
            "Microsoft Edge (用户)",
            home.join("Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
        ));
    }
    for (name, path) in specs {
        if path.is_file() {
            list.push(DetectedBrowser {
                name: name.to_string(),
                path: path.display().to_string(),
            });
        }
    }
    list
}

fn detect_node_bin(override_bin: &str) -> (String, String) {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !override_bin.trim().is_empty() {
        candidates.push(PathBuf::from(override_bin.trim()));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/node"));
    candidates.push(PathBuf::from("/usr/local/bin/node"));
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".volta/bin/node"));
        let nvm_dir = home.join(".nvm/versions/node");
        if let Ok(entries) = fs::read_dir(&nvm_dir) {
            let mut vers: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path().join("bin/node"))
                .filter(|p| p.is_file())
                .collect();
            vers.sort();
            vers.reverse();
            candidates.extend(vers);
        }
        // 兜底：Doubao 沙箱内置 Node
        let doubao_bases = home.join("Library/Application Support/Doubao/sandbox_runtime/bases");
        if let Ok(entries) = fs::read_dir(doubao_bases) {
            for e in entries.flatten() {
                let p = e.path().join("bin/node");
                if p.is_file() {
                    candidates.push(p);
                }
            }
        }
    }
    if let Some(which_node) = run_cmd_capture("/usr/bin/which", &["node"]) {
        if !which_node.is_empty() {
            candidates.push(PathBuf::from(which_node));
        }
    }

    for p in candidates {
        if p.is_file() {
            let s = p.display().to_string();
            if let Some(ver) = run_cmd_capture(&s, &["-v"]) {
                return (s, ver);
            }
        }
    }
    (String::new(), String::new())
}

fn detect_python_bin(override_bin: &str) -> (String, bool) {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !override_bin.trim().is_empty() {
        candidates.push(PathBuf::from(override_bin.trim()));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/python3"));
    candidates.push(PathBuf::from("/usr/local/bin/python3"));
    candidates.push(PathBuf::from("/usr/bin/python3"));
    for p in candidates {
        if p.is_file() {
            let s = p.display().to_string();
            let pillow = run_cmd_capture(&s, &["-c", "import PIL; print('ok')"])
                .map(|v| v.contains("ok"))
                .unwrap_or(false);
            return (s, pillow);
        }
    }
    (String::new(), false)
}

fn detect_ffmpeg_bin(override_bin: &str, python_bin: &str) -> String {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !override_bin.trim().is_empty() {
        candidates.push(PathBuf::from(override_bin.trim()));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/ffmpeg"));
    candidates.push(PathBuf::from("/usr/local/bin/ffmpeg"));
    candidates.push(PathBuf::from("/usr/bin/ffmpeg"));
    for p in candidates {
        if p.is_file() {
            return p.display().to_string();
        }
    }
    if !python_bin.is_empty() {
        if let Some(exe) = run_cmd_capture(
            python_bin,
            &["-c", "import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())"],
        ) {
            if Path::new(&exe).is_file() {
                return exe;
            }
        }
    }
    String::new()
}

pub(crate) fn detect_runtime_env(app: &AppHandle, cfg: &DoubaoMediaConfig) -> Result<RuntimeEnvInfo, String> {
    let data_dir = store::data_dir(app)?;
    let profile_dir = store::profile_dir_in(&data_dir);
    let engine_dir = resolve_engine_dir(app);
    let engine_ready = engine_dir.join("media_api_server.mjs").is_file()
        && engine_dir.join("mcp_server.mjs").is_file();

    let use_cache = cfg.node_bin.is_empty() && cfg.python_bin.is_empty() && cfg.ffmpeg_bin.is_empty();
    let cached = if use_cache {
        let lock = PROBE_CACHE.get_or_init(|| Mutex::new(None));
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(30))
            .map(|(_, c)| c.clone())
    } else {
        None
    };

    let tools = if let Some(c) = cached {
        c
    } else {
        let (node_bin, node_version) = detect_node_bin(&cfg.node_bin);
        let (python_bin, python_pillow_ready) = detect_python_bin(&cfg.python_bin);
        let ffmpeg_bin = detect_ffmpeg_bin(&cfg.ffmpeg_bin, &python_bin);
        let detected_browsers = detect_browsers();
        let next = ProbeToolsCache {
            node_bin,
            node_version,
            python_bin,
            python_pillow_ready,
            ffmpeg_bin,
            detected_browsers,
        };
        if use_cache {
            let lock = PROBE_CACHE.get_or_init(|| Mutex::new(None));
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some((Instant::now(), next.clone()));
        }
        next
    };

    let (browser_bin, browser_name, browser_is_embedded) = if uses_embedded_browser(cfg) {
        (
            EMBEDDED_BROWSER_SENTINEL.to_string(),
            EMBEDDED_BROWSER_DISPLAY_NAME.to_string(),
            true,
        )
    } else if Path::new(&cfg.browser_bin).is_file() {
        let name = Path::new(&cfg.browser_bin)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("自定义浏览器")
            .to_string();
        (cfg.browser_bin.clone(), name, false)
    } else {
        (
            String::new(),
            format!("自定义浏览器路径不存在（{}）", cfg.browser_bin),
            false,
        )
    };

    Ok(RuntimeEnvInfo {
        engine_dir: engine_dir.display().to_string(),
        engine_ready,
        data_dir: data_dir.display().to_string(),
        profile_dir: profile_dir.display().to_string(),
        node_ready: !tools.node_bin.is_empty(),
        node_bin: tools.node_bin,
        node_version: tools.node_version,
        browser_ready: !browser_bin.is_empty(),
        browser_is_embedded,
        browser_bin,
        browser_name,
        detected_browsers: tools.detected_browsers,
        python_bin: tools.python_bin,
        python_pillow_ready: tools.python_pillow_ready,
        ffmpeg_ready: !tools.ffmpeg_bin.is_empty(),
        ffmpeg_bin: tools.ffmpeg_bin,
    })
}

/// 扫描进程表，精确识别隔离工位进程树（绝不包含用户日常浏览器或个人豆包）。
#[derive(Debug, Clone, Default)]
pub(crate) struct ProcessSnapshot {
    pub worker_pids: Vec<i32>,
    /// 隔离工位主浏览器进程（不含 `--type=` 的子进程），优雅退出时优先只向主进程发信号，防止提前杀死 Network Service 丢失 Cookie。
    pub worker_root_pids: Vec<i32>,
    pub personal_doubao_count: usize,
    pub personal_browser_count: usize,
    pub gateway_pids: Vec<i32>,
}

pub(crate) fn inspect_process_tree(profile_dir: &Path, cdp_port: u16) -> ProcessSnapshot {
    let mut snap = ProcessSnapshot::default();
    let profile_str = profile_dir.display().to_string();
    let port_flag = format!("--remote-debugging-port={cdp_port}");
    let Ok(output) = Command::new("/bin/ps")
        .args(["-ax", "-o", "pid=,ppid=,command="])
        .stdin(Stdio::null())
        .output()
    else {
        return snap;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut rows: Vec<(i32, i32, String)> = Vec::new();
    let mut worker_set: HashSet<i32> = HashSet::new();
    let mut root_set: HashSet<i32> = HashSet::new();
    let self_pid = std::process::id() as i32;

    for line in text.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.splitn(3, char::is_whitespace);
        let Some(pid_s) = parts.next() else { continue };
        let rest = trimmed[pid_s.len()..].trim_start();
        let mut rest_parts = rest.splitn(2, char::is_whitespace);
        let Some(ppid_s) = rest_parts.next() else { continue };
        let cmd = rest_parts.next().unwrap_or("").trim().to_string();
        let Ok(pid) = pid_s.parse::<i32>() else { continue };
        let Ok(ppid) = ppid_s.parse::<i32>() else { continue };

        if cmd.contains(&profile_str) || cmd.contains(&port_flag) {
            worker_set.insert(pid);
            if !cmd.contains("--type=") {
                root_set.insert(pid);
            }
        }
        if pid != self_pid && cmd.contains("media_api_server.mjs") {
            snap.gateway_pids.push(pid);
        }
        rows.push((pid, ppid, cmd));
    }

    // 递归合并子进程
    let mut changed = true;
    while changed {
        changed = false;
        for (pid, ppid, _) in &rows {
            if worker_set.contains(ppid) && !worker_set.contains(pid) {
                worker_set.insert(*pid);
                changed = true;
            }
        }
    }

    for (pid, _, cmd) in &rows {
        if worker_set.contains(pid) {
            continue;
        }
        if cmd.contains("/Doubao.app/") {
            snap.personal_doubao_count += 1;
        } else if (cmd.contains("/Google Chrome.app/") || cmd.contains("/Microsoft Edge.app/"))
            && !cmd.contains("--type=")
        {
            snap.personal_browser_count += 1;
        }
    }

    snap.worker_pids = worker_set.into_iter().collect();
    snap.worker_root_pids = root_set.into_iter().collect();
    snap
}

fn fetch_browser_ws_url(port: u16) -> Option<String> {
    let client = no_proxy_client(2).ok()?;
    let resp = client
        .get(format!("http://127.0.0.1:{port}/json/version"))
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val = resp.json::<Value>().ok()?;
    let ws = val.get("webSocketDebuggerUrl").and_then(Value::as_str)?.to_string();
    if is_safe_loopback_cdp_ws(&ws, port) {
        Some(ws)
    } else {
        None
    }
}

fn is_doubao_domain(domain: &str) -> bool {
    let d = domain.to_ascii_lowercase();
    d == "doubao.com"
        || d.ends_with(".doubao.com")
        || d == "bytedance.com"
        || d.ends_with(".bytedance.com")
}

fn is_doubao_auth_cookie(cookie: &Value) -> bool {
    let domain = cookie.get("domain").and_then(Value::as_str).unwrap_or("");
    let name = cookie.get("name").and_then(Value::as_str).unwrap_or("");
    let value = cookie.get("value").and_then(Value::as_str).unwrap_or("");
    !value.is_empty() && is_doubao_domain(domain) && DOUBAO_AUTH_COOKIE_NAMES.contains(&name)
}

/// 通过 CDP `Storage.getCookies` 在内存中抓取豆包域 Cookie（严禁打印或落日志）。
fn snapshot_doubao_cookies(port: u16) -> Vec<Value> {
    let Some(ws) = fetch_browser_ws_url(port) else {
        return Vec::new();
    };
    let Ok(res) = cdp_call(&ws, port, "Storage.getCookies", json!({}), Duration::from_millis(2500))
    else {
        return Vec::new();
    };
    res.get("cookies")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|c| {
                    let domain = c.get("domain").and_then(Value::as_str).unwrap_or("");
                    let value = c.get("value").and_then(Value::as_str).unwrap_or("");
                    !value.is_empty() && is_doubao_domain(domain)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn count_auth_cookies(cookies: &[Value]) -> usize {
    cookies.iter().filter(|c| is_doubao_auth_cookie(c)).count()
}

/// 将 `Storage.getCookies` 返回的条目转换为 `Storage.setCookies` 可接受的 CookieParam。
fn to_cookie_param(c: &Value) -> Option<Value> {
    let name = c.get("name").and_then(Value::as_str)?;
    let value = c.get("value").and_then(Value::as_str)?;
    let domain = c.get("domain").and_then(Value::as_str)?;
    let path = c.get("path").and_then(Value::as_str).unwrap_or("/");
    if name.is_empty() || value.is_empty() || domain.is_empty() {
        return None;
    }
    let mut obj = serde_json::Map::new();
    obj.insert("name".to_string(), json!(name));
    obj.insert("value".to_string(), json!(value));
    obj.insert("domain".to_string(), json!(domain));
    obj.insert("path".to_string(), json!(path));
    if let Some(secure) = c.get("secure").and_then(Value::as_bool) {
        obj.insert("secure".to_string(), json!(secure));
    }
    if let Some(http_only) = c.get("httpOnly").and_then(Value::as_bool) {
        obj.insert("httpOnly".to_string(), json!(http_only));
    }
    if let Some(same_site) = c.get("sameSite").and_then(Value::as_str)
        && matches!(same_site, "Strict" | "Lax" | "None")
    {
        obj.insert("sameSite".to_string(), json!(same_site));
    }
    let is_session = c.get("session").and_then(Value::as_bool).unwrap_or(false);
    if !is_session
        && let Some(exp) = c.get("expires").and_then(Value::as_f64)
        && exp > 0.0
    {
        obj.insert("expires".to_string(), json!(exp));
    }
    Some(Value::Object(obj))
}

/// 若重启无头模式后丢失了部分认证 Cookie（如 `session: true` 临时会话态），在内存中通过 CDP 补种并刷新页面。
fn restore_missing_auth_cookies(port: u16, saved: &[Value]) -> usize {
    if saved.is_empty() {
        return 0;
    }
    let Some(ws) = fetch_browser_ws_url(port) else {
        return 0;
    };
    let current = snapshot_doubao_cookies(port);
    let existing: HashSet<(String, String)> = current
        .iter()
        .filter_map(|c| {
            let d = c.get("domain").and_then(Value::as_str)?.to_string();
            let n = c.get("name").and_then(Value::as_str)?.to_string();
            Some((d, n))
        })
        .collect();
    let missing: Vec<Value> = saved
        .iter()
        .filter(|c| {
            let d = c.get("domain").and_then(Value::as_str).unwrap_or("");
            let n = c.get("name").and_then(Value::as_str).unwrap_or("");
            is_doubao_auth_cookie(c) && !existing.contains(&(d.to_string(), n.to_string()))
        })
        .filter_map(to_cookie_param)
        .collect();
    if missing.is_empty() {
        return 0;
    }
    let restored = missing.len();
    if cdp_call(
        &ws,
        port,
        "Storage.setCookies",
        json!({ "cookies": missing }),
        Duration::from_millis(3000),
    )
    .is_err()
    {
        return 0;
    }
    // 刷新豆包聊天页让补种的 Cookie 立即生效
    if let Ok(client) = no_proxy_client(2)
        && let Ok(resp) = client.get(format!("http://127.0.0.1:{port}/json/list")).send()
        && let Ok(targets) = resp.json::<Vec<Value>>()
        && let Some(page_ws) = targets.iter().find_map(|t| {
            let url = t.get("url").and_then(Value::as_str).unwrap_or("");
            if t.get("type").and_then(Value::as_str) == Some("page")
                && (url.contains("doubao.com") || url.contains("doubao-chat"))
            {
                t.get("webSocketDebuggerUrl").and_then(Value::as_str)
            } else {
                None
            }
        })
    {
        let _ = cdp_call(page_ws, port, "Page.reload", json!({}), Duration::from_millis(2000));
    }
    restored
}

/// 探测指定 CDP 端口上的豆包页面登录态与 URL（纯 Rust 零子进程，超时 1.8s）。
pub(crate) fn probe_cdp_worker(port: u16) -> (bool, Option<bool>, String, Option<String>) {
    let Ok(client) = no_proxy_client(2) else {
        return (false, None, String::new(), None);
    };
    let ver_url = format!("http://127.0.0.1:{port}/json/version");
    let Ok(ver_resp) = client.get(&ver_url).send() else {
        return (false, None, String::new(), None);
    };
    if !ver_resp.status().is_success() {
        return (false, None, String::new(), None);
    }
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    let Ok(list_resp) = client.get(&list_url).send() else {
        return (true, None, String::new(), Some("CDP 已响应，但获取页面列表失败".to_string()));
    };
    let Ok(targets) = list_resp.json::<Vec<Value>>() else {
        return (true, None, String::new(), None);
    };
    let chat = targets.iter().find(|t| {
        let url = t.get("url").and_then(Value::as_str).unwrap_or("");
        t.get("type").and_then(Value::as_str) == Some("page")
            && (url.contains("doubao.com/chat") || url.contains("doubao-chat/chat"))
    });
    let Some(page) = chat else {
        return (true, None, String::new(), None);
    };
    let href = page
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let ws = page
        .get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !is_safe_loopback_cdp_ws(ws, port) {
        return (true, None, href, None);
    }

    let expr = r#"(() => {
      try {
        if (document.readyState === 'loading') return null;
        const explicitLogin = document.querySelector('[data-testid="to_login_button"]');
        if (explicitLogin) {
          const r = explicitLogin.getBoundingClientRect();
          if (r.width > 20 && r.height > 16) return false;
        }
        const hasLoginBtn = [...document.querySelectorAll('button,[role="button"]')].some((b) => {
          const r = b.getBoundingClientRect();
          return r.width > 40 && r.height > 20 && (b.innerText || '').trim() === '登录';
        });
        if (hasLoginBtn) return false;
        if (localStorage.getItem('flow_web_has_login') === 'true') return true;
        if (/用户\d+/.test(document.body?.innerText || '')) return true;
        return null;
      } catch { return null; }
    })()"#;

    match cdp_evaluate(ws, port, expr, Duration::from_millis(1800)) {
        Ok(Value::Bool(b)) => (true, Some(b), href, None),
        Ok(_) => (true, None, href, None),
        Err(e) => (true, None, href, Some(e)),
    }
}

/// 优雅停止隔离豆包工位进程树（优先发送 CDP `Browser.close` 让 Chrome 将 Cookie/IndexedDB 完整落盘，绝不触碰个人浏览器或豆包）。
fn stop_worker_inner(app: &AppHandle, invalidate_watcher: bool) -> Result<usize, String> {
    if invalidate_watcher {
        LOGIN_WATCHER_GEN.fetch_add(1, Ordering::SeqCst);
        LOGIN_WATCHER_ACTIVE.store(false, Ordering::SeqCst);
    }
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let profile_dir = store::profile_dir_in(&data_dir);

    // 优先关闭随心百宝内置原生 WKWebView 会话及其回环 CDP 桥接（持久化 Cookie 由 WebKit 自动保留）
    let embedded_closed = crate::embedded_browser::close_session(app, EMBEDDED_SESSION_ID).unwrap_or(false);
    crate::embedded_browser::cdp_bridge::stop_bridge_for_session(EMBEDDED_SESSION_ID);

    let snap = inspect_process_tree(&profile_dir, cfg.cdp_port);
    let count = snap.worker_pids.len() + usize::from(embedded_closed);

    if !snap.worker_pids.is_empty() {
        // 第 1 级：发送 CDP Browser.close，触发 Chrome Network Service 有序 flush Cookie SQLite 并标记 exit_type = Normal
        if let Some(browser_ws) = fetch_browser_ws_url(cfg.cdp_port) {
            let _ = cdp_call(
                &browser_ws,
                cfg.cdp_port,
                "Browser.close",
                json!({}),
                Duration::from_millis(1800),
            );
            let graceful_deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < graceful_deadline {
                std::thread::sleep(Duration::from_millis(150));
                if inspect_process_tree(&profile_dir, cfg.cdp_port)
                    .worker_pids
                    .is_empty()
                {
                    break;
                }
            }
        }

        // 第 2 级：若仍有残留，仅向主浏览器进程发 SIGTERM（切勿先杀 Network Service 子进程）
        let rem = inspect_process_tree(&profile_dir, cfg.cdp_port);
        if !rem.worker_pids.is_empty() {
            let targets = if !rem.worker_root_pids.is_empty() {
                rem.worker_root_pids
            } else {
                rem.worker_pids
            };
            for pid in targets {
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
            let term_deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < term_deadline {
                std::thread::sleep(Duration::from_millis(150));
                if inspect_process_tree(&profile_dir, cfg.cdp_port)
                    .worker_pids
                    .is_empty()
                {
                    break;
                }
            }
        }

        // 第 3 级：仅当彻底卡死时才 SIGKILL 兜底
        let stuck = inspect_process_tree(&profile_dir, cfg.cdp_port);
        for pid in stuck.worker_pids {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }

    store::write_worker_mode_in(&data_dir, "stopped");
    let msg = format!("已优雅停止隔离豆包工位（清理 {count} 个隔离进程，Cookie 已落盘，未影响个人浏览器或豆包）");
    store::append_boot_log_in(&data_dir, &msg);
    push_activity("info", "worker", msg, None);
    emit_updated(app);
    Ok(count)
}

/// 停止隔离豆包工位进程树（绝不触碰用户日常浏览器或个人豆包）。
pub(crate) fn stop_worker(app: &AppHandle) -> Result<usize, String> {
    stop_worker_inner(app, true)
}

/// 启动隔离豆包工位（默认使用随心百宝内置原生 `WKWebView`，零体积且不占用系统 Chrome/Dock；
/// 若用户显式指定外部浏览器路径，则兼容使用外部 Chromium `--headless=new`）。
pub(crate) fn start_worker(app: &AppHandle, visible: bool) -> Result<(), String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let desired_mode = if visible { "visible" } else { "headless" };

    if uses_embedded_browser(&cfg) {
        if !visible {
            LOGIN_WATCHER_GEN.fetch_add(1, Ordering::SeqCst);
            LOGIN_WATCHER_ACTIVE.store(false, Ordering::SeqCst);
        }
        // 若此前残留旧版外部 Chrome 占用同一 CDP 端口，先优雅清理，再切回内置 WKWebView
        if !crate::embedded_browser::cdp_bridge::is_bridge_listening(cfg.cdp_port) {
            let profile_dir = store::profile_dir_in(&data_dir);
            if !inspect_process_tree(&profile_dir, cfg.cdp_port).worker_pids.is_empty() {
                let _ = stop_worker_inner(app, false);
            }
        }
        let mut opts = crate::embedded_browser::BrowserSessionOptions::new(
            EMBEDDED_SESSION_ID,
            "随心百宝 · 豆包隔离工位（内置浏览器）",
            DOUBAO_WEB_CHAT_URL,
        );
        opts.width = 1280.0;
        opts.height = 860.0;
        opts.visible = visible;
        opts.persistent = true;
        opts.hide_on_close = true;
        opts.mute_when_hidden = true;

        let already = crate::embedded_browser::has_session(app, EMBEDDED_SESSION_ID);
        crate::embedded_browser::ensure_session(app, opts)?;
        crate::embedded_browser::cdp_bridge::ensure_bridge(app, EMBEDDED_SESSION_ID, cfg.cdp_port)?;
        store::write_worker_mode_in(&data_dir, desired_mode);

        let msg = if already {
            format!(
                "内置豆包工位已切换为{}（WKWebView，CDP {}，免重启保留登录态）",
                if visible { "前台窗口" } else { "后台静默隐藏" },
                cfg.cdp_port
            )
        } else {
            format!(
                "内置豆包工位已启动（WKWebView，模式：{}，CDP {}，零 Dock 占用）",
                if visible { "前台窗口" } else { "后台静默隐藏" },
                cfg.cdp_port
            )
        };
        store::append_boot_log_in(&data_dir, &msg);
        push_activity("success", "worker", msg, None);
        emit_updated(app);
        return Ok(());
    }

    // 显式指定外部 Chromium 浏览器路径时的兼容分支
    let _ = crate::embedded_browser::close_session(app, EMBEDDED_SESSION_ID);
    let env = detect_runtime_env(app, &cfg)?;
    if !env.browser_ready {
        return Err(format!(
            "自定义的外部浏览器路径不存在（{}），请重新选择或切回默认的「内置浏览器（WKWebView）」",
            cfg.browser_bin
        ));
    }
    let profile_dir = store::profile_dir_in(&data_dir);
    store::ensure_private_dir(&profile_dir)?;

    let (cdp_alive, _, _, _) = probe_cdp_worker(cfg.cdp_port);
    if cdp_alive {
        let cur_mode = store::read_worker_mode_in(&data_dir);
        if cur_mode == desired_mode {
            return Ok(());
        }
        let _ = stop_worker(app);
    }

    let user_agent = resolve_chrome_user_agent(&env.browser_bin);
    let mut args = vec![
        "--remote-debugging-address=127.0.0.1".to_string(),
        format!("--remote-debugging-port={}", cfg.cdp_port),
        format!("--user-data-dir={}", profile_dir.display()),
        "--window-size=1280,860".to_string(),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-blink-features=AutomationControlled".to_string(),
        "--disable-renderer-backgrounding".to_string(),
        "--disable-background-timer-throttling".to_string(),
        "--disable-backgrounding-occluded-windows".to_string(),
        format!("--user-agent={user_agent}"),
    ];
    if !visible {
        args.push("--headless=new".to_string());
        args.push("--mute-audio".to_string());
    }
    args.push(DOUBAO_WEB_CHAT_URL.to_string());

    Command::new(&env.browser_bin)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动隔离浏览器失败（{}）：{e}", env.browser_bin))?;

    store::write_worker_mode_in(&data_dir, desired_mode);

    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(450));
        let (alive, _, _, _) = probe_cdp_worker(cfg.cdp_port);
        if alive {
            let msg = format!(
                "隔离豆包工位已启动（{}，模式：{}，CDP {}）",
                env.browser_name,
                if visible { "前台窗口" } else { "纯后台无头静默" },
                cfg.cdp_port
            );
            store::append_boot_log_in(&data_dir, &msg);
            push_activity("success", "worker", msg, None);
            emit_updated(app);
            return Ok(());
        }
    }

    Err(format!(
        "隔离浏览器已拉起，但 20 秒内 CDP 端口 {} 未就绪，请检查端口占用或重试",
        cfg.cdp_port
    ))
}

/// 打开前台登录窗，并在后台自动监听登录完成（含认证 Cookie 双重校验）或关窗，随后优雅切回纯后台静默模式。
///
/// 内置 `WKWebView` 模式下直接弹出并隐藏同一持久会话窗口，无需重启浏览器或重连 Cookie。
pub(crate) fn start_login_flow(app: &AppHandle) -> Result<(), String> {
    let cfg = store::load_config(app)?;
    let embedded = uses_embedded_browser(&cfg);
    if !embedded {
        let _ = stop_worker(app);
    }
    start_worker(app, true)?;
    let data_dir = store::data_dir(app)?;
    store::write_worker_mode_in(&data_dir, "logging_in");
    let initial_hide_seq = if embedded {
        crate::embedded_browser::user_hide_seq(EMBEDDED_SESSION_ID)
    } else {
        0
    };
    let my_gen = LOGIN_WATCHER_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    LOGIN_WATCHER_ACTIVE.store(true, Ordering::SeqCst);
    push_activity(
        "info",
        "worker",
        if embedded {
            "已打开内置隔离豆包登录窗口（WKWebView，零 Dock 占用）；登录成功后将自动隐藏回后台静默运行"
        } else {
            "已打开隔离豆包登录窗口，请在浏览器中完成登录；检测到认证 Cookie 写入后将优雅保存并自动切回后台无头运行"
        },
        None,
    );
    emit_updated(app);

    let app_clone = app.clone();
    std::thread::Builder::new()
        .name("doubao-login-watcher".to_string())
        .spawn(move || {
            struct WatcherActiveGuard(u64);
            impl Drop for WatcherActiveGuard {
                fn drop(&mut self) {
                    if LOGIN_WATCHER_GEN.load(Ordering::SeqCst) == self.0 {
                        LOGIN_WATCHER_ACTIVE.store(false, Ordering::SeqCst);
                    }
                }
            }
            let _guard = WatcherActiveGuard(my_gen);
            let Ok(cfg) = store::load_config(&app_clone) else {
                return;
            };
            let deadline = Instant::now() + Duration::from_secs(300);
            let mut detected_login = false;
            let mut dom_ok_streak: u8 = 0;
            let mut cookie_ok_streak: u8 = 0;

            while Instant::now() < deadline && LOGIN_WATCHER_GEN.load(Ordering::SeqCst) == my_gen {
                std::thread::sleep(Duration::from_millis(1200));
                if LOGIN_WATCHER_GEN.load(Ordering::SeqCst) != my_gen {
                    return;
                }
                if embedded {
                    if !crate::embedded_browser::has_session(&app_clone, EMBEDDED_SESSION_ID)
                        || crate::embedded_browser::user_hide_seq(EMBEDDED_SESSION_ID) != initial_hide_seq
                        || !crate::embedded_browser::is_session_visible(&app_clone, EMBEDDED_SESSION_ID)
                    {
                        break;
                    }
                }
                let (alive, logged_in, _, _) = probe_cdp_worker(cfg.cdp_port);
                if !alive {
                    // 用户手动关闭了登录窗口
                    break;
                }
                if logged_in == Some(true) {
                    dom_ok_streak = dom_ok_streak.saturating_add(1);
                    let auth_cnt = count_auth_cookies(&snapshot_doubao_cookies(cfg.cdp_port));
                    if auth_cnt > 0 {
                        cookie_ok_streak = cookie_ok_streak.saturating_add(1);
                    } else {
                        cookie_ok_streak = 0;
                    }
                    // 优先要求：认证 Cookie + DOM 连续 2 次确认；若豆包改名 Cookie 则 DOM 连续稳定 5 次后也放行
                    if cookie_ok_streak >= 2 || dom_ok_streak >= 5 {
                        detected_login = true;
                        break;
                    }
                } else {
                    dom_ok_streak = 0;
                    cookie_ok_streak = 0;
                }
            }

            if LOGIN_WATCHER_GEN.load(Ordering::SeqCst) != my_gen {
                return;
            }

            if embedded {
                if detected_login {
                    std::thread::sleep(Duration::from_millis(1500));
                }
                if LOGIN_WATCHER_GEN.load(Ordering::SeqCst) != my_gen {
                    return;
                }
                if crate::embedded_browser::has_session(&app_clone, EMBEDDED_SESSION_ID) {
                    let _ = crate::embedded_browser::hide_session(&app_clone, EMBEDDED_SESSION_ID);
                    if let Ok(dd) = store::data_dir(&app_clone) {
                        store::write_worker_mode_in(&dd, "headless");
                    }
                }
                if detected_login {
                    let final_auth_cnt = count_auth_cookies(&snapshot_doubao_cookies(cfg.cdp_port));
                    set_last_error(None);
                    push_activity(
                        "success",
                        "worker",
                        format!(
                            "豆包登录成功并已持久化到独立 WKWebsiteDataStore（认证 Cookie {final_auth_cnt} 条），已无感隐藏回后台静默运行"
                        ),
                        None,
                    );
                } else {
                    push_activity(
                        "info",
                        "worker",
                        "内置登录窗口已收起，继续保持后台静默运行",
                        None,
                    );
                }
                emit_updated(&app_clone);
                return;
            }

            // 外部浏览器兼容分支：等待落盘并快照 Cookie 后重启为无头模式
            let mut saved_cookies: Vec<Value> = Vec::new();
            if detected_login {
                std::thread::sleep(Duration::from_millis(2500));
                if LOGIN_WATCHER_GEN.load(Ordering::SeqCst) != my_gen {
                    return;
                }
                saved_cookies = snapshot_doubao_cookies(cfg.cdp_port);
            }

            // 优雅发送 Browser.close 退出前台窗口，让 Chrome 完整 flush SQLite Cookies
            let _ = stop_worker_inner(&app_clone, false);
            if LOGIN_WATCHER_GEN.load(Ordering::SeqCst) != my_gen {
                return;
            }
            if let Err(e) = start_worker(&app_clone, false) {
                set_last_error(Some(format!("登录后切回无头模式失败：{e}")));
                push_activity("error", "worker", format!("切回无头静默失败：{e}"), None);
                emit_updated(&app_clone);
                return;
            }

            if detected_login {
                // 检查重启无头后是否有 session 认证 Cookie 丢失，有则内存回填并刷新页面
                let restored = restore_missing_auth_cookies(cfg.cdp_port, &saved_cookies);
                let mut headless_logged_in = false;
                let verify_deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < verify_deadline {
                    let (_, ok, _, _) = probe_cdp_worker(cfg.cdp_port);
                    if ok == Some(true) {
                        headless_logged_in = true;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(600));
                }
                let final_auth_cnt = count_auth_cookies(&snapshot_doubao_cookies(cfg.cdp_port));
                if headless_logged_in {
                    set_last_error(None);
                    let extra = if restored > 0 {
                        format!("（已自动补种 {restored} 条会话 Cookie）")
                    } else {
                        String::new()
                    };
                    push_activity(
                        "success",
                        "worker",
                        format!(
                            "豆包登录成功并已持久落盘（认证 Cookie {final_auth_cnt} 条）{extra}，已切回纯后台无头静默模式"
                        ),
                        None,
                    );
                } else {
                    push_activity(
                        "warn",
                        "worker",
                        format!(
                            "已切回无头模式，但登录态复检尚未通过（认证 Cookie {final_auth_cnt} 条，原快照 {} 条）；如仍提示待登录请重新扫码",
                            count_auth_cookies(&saved_cookies)
                        ),
                        None,
                    );
                }
            } else {
                push_activity(
                    "info",
                    "worker",
                    "登录窗口已关闭，已自动恢复隔离工位后台静默运行",
                    None,
                );
            }
            emit_updated(&app_clone);
        })
        .ok();

    Ok(())
}

/// 探测本地 HTTP 网关 `/v1/health`。
pub(crate) fn probe_gateway_health(port: u16) -> Option<Value> {
    let client = no_proxy_client(3).ok()?;
    let url = format!("http://127.0.0.1:{port}/v1/health");
    let resp = client.get(&url).send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().ok()
}

pub(crate) fn stop_gateway(app: &AppHandle) -> Result<usize, String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let profile_dir = store::profile_dir_in(&data_dir);
    let snap = inspect_process_tree(&profile_dir, cfg.cdp_port);
    let count = snap.gateway_pids.len();
    for pid in &snap.gateway_pids {
        unsafe {
            libc::kill(*pid, libc::SIGTERM);
        }
    }
    if count > 0 {
        std::thread::sleep(Duration::from_millis(600));
        let after = inspect_process_tree(&profile_dir, cfg.cdp_port);
        for pid in after.gateway_pids {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
    let msg = format!("已停止本地媒体网关（清理 {count} 个网关进程）");
    store::append_boot_log_in(&data_dir, &msg);
    push_activity("info", "gateway", msg, None);
    emit_updated(app);
    Ok(count)
}

pub(crate) fn start_gateway(app: &AppHandle) -> Result<(), String> {
    let cfg = store::load_config(app)?;
    let env = detect_runtime_env(app, &cfg)?;
    if !env.engine_ready {
        return Err(format!("媒体网关引擎脚本缺失：{}", env.engine_dir));
    }
    if !env.node_ready {
        return Err("未检测到可用的 Node.js（需要 Node >= 22），请先安装 Node.js 或在配置中指定路径".to_string());
    }
    if probe_gateway_health(cfg.gateway_port).is_some() {
        set_last_error(None);
        return Ok(());
    }

    let data_dir = store::data_dir(app)?;
    store::sync_env_with_config(&data_dir, &cfg)?;

    let server_script = PathBuf::from(&env.engine_dir).join("media_api_server.mjs");
    let mut cmd = Command::new(&env.node_bin);
    cmd.arg(&server_script)
        .env("DOUBAO_MEDIA_DATA_DIR", &env.data_dir)
        .env("DOUBAO_PROFILE_DIR", &env.profile_dir)
        .env("MEDIA_API_PORT", cfg.gateway_port.to_string())
        .env("DOUBAO_CDP_PORT", cfg.cdp_port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if !env.browser_bin.is_empty() {
        cmd.env("DOUBAO_BROWSER_BIN", &env.browser_bin);
    }
    if !env.python_bin.is_empty() {
        cmd.env("DOUBAO_PYTHON_BIN", &env.python_bin);
    }
    if !env.ffmpeg_bin.is_empty() {
        cmd.env("FFMPEG_BIN", &env.ffmpeg_bin);
    }

    cmd.spawn()
        .map_err(|e| format!("启动本地媒体网关进程失败：{e}"))?;

    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
        if probe_gateway_health(cfg.gateway_port).is_some() {
            set_last_error(None);
            let msg = format!("本地媒体网关已启动（http://127.0.0.1:{}）", cfg.gateway_port);
            store::append_boot_log_in(&data_dir, &msg);
            push_activity("success", "gateway", msg, None);
            emit_updated(app);
            return Ok(());
        }
    }

    let err = format!(
        "本地媒体网关未能在 12 秒内监听端口 {}，可能存在端口冲突",
        cfg.gateway_port
    );
    set_last_error(Some(err.clone()));
    Err(err)
}

/// 优先在冷门高位端口段（18100..44999）随机分配一个空闲的 loopback TCP 端口，避开 8787 等常用端口；全忙时回退 OS 临时端口。
pub(crate) fn allocate_free_port() -> Result<u16, String> {
    use rand::RngCore;
    let mut rng = rand::rngs::OsRng;
    let span: u32 = 44999 - 18100 + 1;
    for _ in 0..48 {
        let cand = (18100 + (rng.next_u32() % span)) as u16;
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", cand)) {
            drop(listener);
            return Ok(cand);
        }
    }
    let listener =
        TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("申请空闲端口失败：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取空闲端口失败：{e}"))?
        .port();
    Ok(port)
}

pub(crate) fn kill_port_listeners(port: u16) -> Result<usize, String> {
    let output = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("查询端口占用失败：{e}"))?;
    let self_pid = std::process::id() as i32;
    let mut killed = 0usize;
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if let Ok(pid) = line.trim().parse::<i32>() {
            if pid > 0 && pid != self_pid {
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
                killed += 1;
            }
        }
    }
    if killed > 0 {
        std::thread::sleep(Duration::from_millis(450));
    }
    Ok(killed)
}

/// 统一调用本地网关 HTTP GET（自动禁止走系统代理）。
pub(crate) fn gateway_get_json(port: u16, route: &str, timeout_secs: u64) -> Result<Value, String> {
    let client = no_proxy_client(timeout_secs)?;
    let url = format!("http://127.0.0.1:{port}{route}");
    let resp = client
        .get(&url)
        .send()
        .map_err(|e| format!("请求本地媒体网关失败（{route}）：{e}"))?;
    let status = resp.status();
    let text = resp.text().map_err(|e| format!("读取网关响应失败：{e}"))?;
    let val: Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "ok": false, "error": text }));
    if !status.is_success() || val.get("ok") == Some(&Value::Bool(false)) {
        let msg = val
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("网关返回错误");
        return Err(msg.to_string());
    }
    Ok(val)
}

/// 统一调用本地网关 HTTP POST（遇到豆包 422 结构化错误也保留完整 JSON 便于前端展示）。
pub(crate) fn gateway_post_json(
    port: u16,
    route: &str,
    payload: &Value,
    timeout_secs: u64,
) -> Result<Value, String> {
    let client = no_proxy_client(timeout_secs)?;
    let url = format!("http://127.0.0.1:{port}{route}");
    let resp = client
        .post(&url)
        .json(payload)
        .send()
        .map_err(|e| format!("请求本地媒体网关失败（{route}）：{e}"))?;
    let status = resp.status();
    let text = resp.text().map_err(|e| format!("读取网关响应失败：{e}"))?;
    let val: Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "ok": false, "error": text }));
    if !status.is_success() && status.as_u16() != 422 {
        let msg = val
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("网关返回错误");
        return Err(msg.to_string());
    }
    Ok(val)
}

/// 离线降级：直接调用 Node 子脚本执行（如网关未启动时管理 Ark Key 池或查预设）。
pub(crate) fn run_node_engine_json(
    app: &AppHandle,
    script_name: &str,
    args: &[String],
) -> Result<Value, String> {
    let cfg = store::load_config(app)?;
    let env = detect_runtime_env(app, &cfg)?;
    if !env.node_ready {
        return Err("未检测到 Node.js，无法执行引擎命令".to_string());
    }
    let script = PathBuf::from(&env.engine_dir).join(script_name);
    let mut cmd = Command::new(&env.node_bin);
    cmd.arg(&script)
        .args(args)
        .env("DOUBAO_MEDIA_DATA_DIR", &env.data_dir)
        .env("DOUBAO_PROFILE_DIR", &env.profile_dir)
        .env("MEDIA_API_PORT", cfg.gateway_port.to_string())
        .env("DOUBAO_CDP_PORT", cfg.cdp_port.to_string())
        .stdin(Stdio::null());
    if !env.browser_bin.is_empty() {
        cmd.env("DOUBAO_BROWSER_BIN", &env.browser_bin);
    }
    if !env.python_bin.is_empty() {
        cmd.env("DOUBAO_PYTHON_BIN", &env.python_bin);
    }
    if !env.ffmpeg_bin.is_empty() {
        cmd.env("FFMPEG_BIN", &env.ffmpeg_bin);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("执行引擎脚本失败（{script_name}）：{e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if let Ok(val) = serde_json::from_str::<Value>(&stdout) {
        if !out.status.success() && val.get("ok") == Some(&Value::Bool(false)) {
            if let Some(err) = val.get("error").and_then(Value::as_str) {
                return Err(err.to_string());
            }
        }
        return Ok(val);
    }
    if !out.status.success() {
        return Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("脚本 {script_name} 执行失败")
        });
    }
    Ok(json!({ "ok": true, "output": stdout }))
}

/// 纯 Rust 直接读取脱敏后的 `ark_keys.json` 快照（毫秒级，零子进程，用于 UI 频繁刷新）。
pub(crate) fn read_ark_pool_state_fast(data_dir: &Path) -> ArkPoolState {
    let path = store::ark_keys_path_in(data_dir);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let raw_val: Value = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "strategy": "random", "keys": [] }));

    let strategy = raw_val
        .get("strategy")
        .and_then(Value::as_str)
        .unwrap_or("random")
        .to_string();

    let mut keys = Vec::new();
    let mut summary = ArkPoolSummary::default();

    if let Some(arr) = raw_val.get("keys").and_then(Value::as_array) {
        for item in arr {
            let api_key = item.get("apiKey").and_then(Value::as_str).unwrap_or("");
            if api_key.trim().is_empty() {
                continue;
            }
            let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("healthy")
                .to_string();
            let cooldown_until = item.get("cooldownUntil").and_then(Value::as_i64).unwrap_or(0);
            let rem_sec = if cooldown_until > now_ms {
                ((cooldown_until - now_ms) / 1000) as u64
            } else {
                0
            };

            summary.total += 1;
            if enabled {
                summary.enabled += 1;
                if status == "invalid" {
                    summary.invalid += 1;
                } else if status == "exhausted" && rem_sec > 0 {
                    summary.exhausted += 1;
                    summary.cooling_down += 1;
                } else if rem_sec > 0 {
                    summary.cooling_down += 1;
                } else {
                    summary.healthy += 1;
                }
            }

            keys.push(ArkKeyEntry {
                id: item.get("id").and_then(Value::as_str).unwrap_or("").to_string(),
                label: item.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
                masked_key: store::mask_secret(api_key),
                enabled,
                status,
                cooldown_remaining_sec: rem_sec,
                success_count: item.get("successCount").and_then(Value::as_u64).unwrap_or(0),
                fail_count: item.get("failCount").and_then(Value::as_u64).unwrap_or(0),
                consecutive_fails: item.get("consecutiveFails").and_then(Value::as_u64).unwrap_or(0),
                last_used_at: item
                    .get("lastUsedAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                last_error: item
                    .get("lastError")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                last_http_status: item.get("lastHttpStatus").and_then(Value::as_u64).unwrap_or(0),
                created_at: item
                    .get("createdAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
    }

    ArkPoolState {
        strategy,
        summary,
        keys,
    }
}

/// macOS LaunchAgent 开机自启 plist 路径。
pub(crate) fn autostart_plist_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library/LaunchAgents")
        .join(format!("{LAUNCH_AGENT_LABEL}.plist"))
}

pub(crate) fn is_autostart_enabled() -> bool {
    autostart_plist_path().is_file()
}

pub(crate) fn set_autostart_enabled(app: &AppHandle, enable: bool) -> Result<bool, String> {
    let plist_path = autostart_plist_path();
    let cfg = store::load_config(app)?;
    let env = detect_runtime_env(app, &cfg)?;

    let uid = unsafe { libc::getuid() };
    let domain = format!("gui/{uid}");

    if !enable {
        let _ = Command::new("/bin/launchctl")
            .args(["bootout", &domain, &plist_path.display().to_string()])
            .output();
        if plist_path.exists() {
            fs::remove_file(&plist_path).map_err(|e| format!("删除 LaunchAgent 失败：{e}"))?;
        }
        push_activity("info", "autostart", "已关闭 macOS 开机自启 (LaunchAgent)", None);
        emit_updated(app);
        return Ok(false);
    }

    if !env.node_ready || !env.engine_ready {
        return Err("Node.js 或媒体网关引擎未就绪，无法配置开机自启".to_string());
    }

    if let Some(parent) = plist_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 LaunchAgents 目录失败：{e}"))?;
    }

    let raw_mgr_script = PathBuf::from(&env.engine_dir).join("service_manager.mjs");
    let mgr_script = if raw_mgr_script.display().to_string().contains("/target/debug/") {
        resolve_wishbox_app_bundle()
            .map(|b| b.join("Contents/Resources/resources/doubao-media/service_manager.mjs"))
            .filter(|p| p.is_file())
            .unwrap_or(raw_mgr_script)
    } else {
        raw_mgr_script
    };
    let log_out = PathBuf::from(&env.data_dir).join("launchd.stdout.log");
    let log_err = PathBuf::from(&env.data_dir).join("launchd.stderr.log");

    let mut env_entries = String::new();
    env_entries.push_str(&format!(
        "    <key>DOUBAO_MEDIA_DATA_DIR</key><string>{}</string>\n",
        xml_escape(&env.data_dir)
    ));
    env_entries.push_str(&format!(
        "    <key>DOUBAO_PROFILE_DIR</key><string>{}</string>\n",
        xml_escape(&env.profile_dir)
    ));
    env_entries.push_str(&format!(
        "    <key>MEDIA_API_PORT</key><string>{}</string>\n",
        cfg.gateway_port
    ));
    env_entries.push_str(&format!(
        "    <key>DOUBAO_CDP_PORT</key><string>{}</string>\n",
        cfg.cdp_port
    ));
    if !uses_embedded_browser(&cfg) && !env.browser_bin.is_empty() {
        env_entries.push_str(&format!(
            "    <key>DOUBAO_BROWSER_BIN</key><string>{}</string>\n",
            xml_escape(&env.browser_bin)
        ));
    }
    if let Some(app_bundle) = resolve_wishbox_app_bundle() {
        env_entries.push_str(&format!(
            "    <key>WISHBOX_APP_BUNDLE</key><string>{}</string>\n",
            xml_escape(&app_bundle.display().to_string())
        ));
    }

    let plist_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LAUNCH_AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>{}</string>
    <string>start-all</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
{env_entries}  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{}</string>
  <key>StandardErrorPath</key>
  <string>{}</string>
</dict>
</plist>
"#,
        xml_escape(&env.node_bin),
        xml_escape(&mgr_script.display().to_string()),
        xml_escape(&log_out.display().to_string()),
        xml_escape(&log_err.display().to_string()),
    );

    fs::write(&plist_path, plist_xml)
        .map_err(|e| format!("写入 LaunchAgent plist 失败：{e}"))?;
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &domain, &plist_path.display().to_string()])
        .output();
    let _ = Command::new("/bin/launchctl")
        .args(["bootstrap", &domain, &plist_path.display().to_string()])
        .output();

    push_activity(
        "success",
        "autostart",
        format!("已开启 macOS 开机自启（{}）", plist_path.display()),
        None,
    );
    emit_updated(app);
    Ok(true)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// 隔离与进程树自检。
pub(crate) fn check_isolation(app: &AppHandle) -> Result<IsolationReport, String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let profile_dir = store::profile_dir_in(&data_dir);
    let snap = inspect_process_tree(&profile_dir, cfg.cdp_port);
    let embedded_alive = crate::embedded_browser::has_session(app, EMBEDDED_SESSION_ID);
    let embedded_visible = crate::embedded_browser::is_session_visible(app, EMBEDDED_SESSION_ID);
    let total_worker_count = snap.worker_pids.len() + usize::from(embedded_alive);
    let mode = if total_worker_count == 0 {
        "stopped".to_string()
    } else if LOGIN_WATCHER_ACTIVE.load(Ordering::SeqCst) {
        "logging_in".to_string()
    } else if embedded_alive {
        if embedded_visible {
            "visible".to_string()
        } else {
            "headless".to_string()
        }
    } else {
        store::read_worker_mode_in(&data_dir)
    };
    let visible_windows = if embedded_alive {
        usize::from(embedded_visible)
    } else if mode == "visible" || mode == "logging_in" {
        1
    } else {
        0
    };
    let gw_running = probe_gateway_health(cfg.gateway_port).is_some();
    let engine_note = if embedded_alive {
        "内置 WKWebView（独立持久化分舱，零 Dock 占用）"
    } else {
        "外部隔离浏览器"
    };
    let summary = format!(
        "隔离自检通过（{engine_note}）：隔离工位实例 {total_worker_count} 个（可见窗口 {visible_windows} 个），日常个人豆包进程 {} 个、个人浏览器主进程 {} 个，完全互不干扰。",
        snap.personal_doubao_count,
        snap.personal_browser_count
    );
    push_activity("info", "isolation", summary.clone(), None);
    Ok(IsolationReport {
        worker_mode: mode,
        worker_process_count: total_worker_count,
        visible_window_count: visible_windows,
        personal_doubao_count: snap.personal_doubao_count,
        personal_browser_count: snap.personal_browser_count,
        profile_dir: profile_dir.display().to_string(),
        cdp_port: cfg.cdp_port,
        gateway_running: gw_running,
        summary,
    })
}

/// 安全读取图片/音频生成结果文件为 Base64 Data URL（限制最大 18MB，供创作测试台即时预览与试听）。
pub(crate) fn read_preview_file(app: &AppHandle, file_path: &str) -> Result<PreviewFileResponse, String> {
    let path = PathBuf::from(file_path.trim());
    if !path.is_file() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    let canonical = fs::canonicalize(&path).map_err(|e| format!("解析文件路径失败：{e}"))?;
    let data_dir = store::data_dir(app)?;
    let canonical_data = fs::canonicalize(&data_dir).unwrap_or(data_dir);
    let cfg = store::load_config(app)?;
    let allowed_in_data = canonical.starts_with(&canonical_data);
    let allowed_in_project = !cfg.default_project_root.is_empty()
        && fs::canonicalize(&cfg.default_project_root)
            .map(|root| canonical.starts_with(root))
            .unwrap_or(false);
    if !allowed_in_data && !allowed_in_project {
        return Err("仅允许预览豆包媒体数据目录或已配置工作区内的媒体产物文件".to_string());
    }
    let meta = fs::metadata(&canonical).map_err(|e| format!("读取文件属性失败：{e}"))?;
    if meta.len() > 18 * 1024 * 1024 {
        return Err("文件超过 18MB，请直接在 Finder 中打开查看".to_string());
    }
    let ext = canonical
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        _ => return Err(format!("不支持内联预览的文件类型：.{ext}")),
    };
    let bytes = fs::read(&canonical).map_err(|e| format!("读取文件内容失败：{e}"))?;
    let b64 = STANDARD.encode(&bytes);
    Ok(PreviewFileResponse {
        file: canonical.display().to_string(),
        mime: mime.to_string(),
        bytes: bytes.len() as u64,
        data_url: format!("data:{mime};base64,{b64}"),
    })
}

/// 若当前已开启 macOS 开机自启，则按最新配置静默刷新 LaunchAgent plist。
pub(crate) fn sync_autostart_if_enabled(app: &AppHandle) {
    if is_autostart_enabled() {
        let _ = set_autostart_enabled(app, true);
    }
}

/// 组装完整的 `WorkerStatus` 与 `GatewayStatus`。
pub(crate) fn inspect_live_statuses(
    app: &AppHandle,
    data_dir: &Path,
    cfg: &DoubaoMediaConfig,
    ark_pool: &ArkPoolState,
    voice_configured: bool,
) -> (WorkerStatus, GatewayStatus) {
    let profile_dir = store::profile_dir_in(data_dir);
    let procs = inspect_process_tree(&profile_dir, cfg.cdp_port);
    let embedded_alive = crate::embedded_browser::has_session(app, EMBEDDED_SESSION_ID);
    let embedded_visible = crate::embedded_browser::is_session_visible(app, EMBEDDED_SESSION_ID);
    let worker_count = procs.worker_pids.len() + usize::from(embedded_alive);
    let health_opt = probe_gateway_health(cfg.gateway_port);

    let (cdp_alive, logged_in, href, worker_err) = if let Some(ref h) = health_opt {
        let d = h.pointer("/providers/doubaoCdp");
        let alive = d.and_then(|v| v.get("cdpAlive")).and_then(Value::as_bool).unwrap_or(false);
        let li = d.and_then(|v| v.get("loggedIn")).and_then(Value::as_bool);
        let u = d
            .and_then(|v| v.get("href"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let err = d
            .and_then(|v| v.get("error"))
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        (alive, li, u, err)
    } else {
        probe_cdp_worker(cfg.cdp_port)
    };

    let worker_mode = if !cdp_alive && worker_count == 0 {
        "stopped".to_string()
    } else if LOGIN_WATCHER_ACTIVE.load(Ordering::SeqCst) {
        "logging_in".to_string()
    } else if embedded_alive {
        if embedded_visible {
            "visible".to_string()
        } else {
            "headless".to_string()
        }
    } else {
        let saved = store::read_worker_mode_in(data_dir);
        if saved == "stopped" && cdp_alive {
            "headless".to_string()
        } else {
            saved
        }
    };

    let visible_windows = if embedded_alive {
        usize::from(embedded_visible)
    } else if worker_mode == "visible" || worker_mode == "logging_in" {
        1
    } else {
        0
    };

    let worker = WorkerStatus {
        running: cdp_alive || worker_count > 0,
        cdp_alive,
        logged_in,
        mode: worker_mode,
        port: cfg.cdp_port,
        cdp_url: format!("http://127.0.0.1:{}", cfg.cdp_port),
        href,
        worker_process_count: worker_count,
        visible_window_count: visible_windows,
        personal_doubao_count: procs.personal_doubao_count,
        error: worker_err,
    };

    let gateway = if let Some(h) = health_opt {
        let s = h.get("stats");
        GatewayStatus {
            running: true,
            port: cfg.gateway_port,
            base_url: format!("http://127.0.0.1:{}", cfg.gateway_port),
            doubao_pending: h
                .pointer("/queue/doubaoPending")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            image_ready: h
                .get("imageReady")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            image_recovery_hint: h
                .get("imageRecoveryHint")
                .and_then(Value::as_str)
                .map(|v| v.to_string()),
            default_image_provider: h
                .pointer("/defaults/imageProvider")
                .and_then(Value::as_str)
                .unwrap_or("doubao-cdp")
                .to_string(),
            default_audio_provider: h
                .pointer("/defaults/audioProvider")
                .and_then(Value::as_str)
                .unwrap_or("local-sfx")
                .to_string(),
            default_speech_provider: h
                .pointer("/defaults/speechProvider")
                .and_then(Value::as_str)
                .unwrap_or("none")
                .to_string(),
            voice_preset_count: h
                .pointer("/providers/voicePresets")
                .and_then(Value::as_u64)
                .unwrap_or(14) as usize,
            sfx_preset_count: h
                .pointer("/providers/localSfx/presets")
                .and_then(Value::as_u64)
                .unwrap_or(15) as usize,
            stats: GatewayStats {
                started_at: s
                    .and_then(|v| v.get("startedAt"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                images_ok: s.and_then(|v| v.get("imagesOk")).and_then(Value::as_u64).unwrap_or(0),
                audio_ok: s.and_then(|v| v.get("audioOk")).and_then(Value::as_u64).unwrap_or(0),
                speech_ok: s.and_then(|v| v.get("speechOk")).and_then(Value::as_u64).unwrap_or(0),
                errors: s.and_then(|v| v.get("errors")).and_then(Value::as_u64).unwrap_or(0),
            },
        }
    } else {
        GatewayStatus {
            running: false,
            port: cfg.gateway_port,
            base_url: format!("http://127.0.0.1:{}", cfg.gateway_port),
            doubao_pending: 0,
            image_ready: worker.cdp_alive && worker.logged_in == Some(true),
            image_recovery_hint: if !worker.cdp_alive {
                Some("独立静默豆包工位未启动，点击「一键启动」即可后台静默运行。".to_string())
            } else if worker.logged_in == Some(false) {
                Some("独立静默豆包工位尚未登录，点击「扫码登录豆包」完成一次登录即可。".to_string())
            } else {
                None
            },
            default_image_provider: "doubao-cdp".to_string(),
            default_audio_provider: if ark_pool.summary.enabled > 0 {
                "ark".to_string()
            } else {
                "local-sfx".to_string()
            },
            default_speech_provider: if voice_configured {
                "tts2".to_string()
            } else if ark_pool.summary.enabled > 0 {
                "ark".to_string()
            } else {
                "none".to_string()
            },
            voice_preset_count: 14,
            sfx_preset_count: 15,
            stats: GatewayStats::default(),
        }
    };

    (worker, gateway)
}
