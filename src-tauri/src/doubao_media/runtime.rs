//! 豆包媒体网关 macOS 原生运行时控制面：
//! - 探测本机 Node / Chromium 浏览器 / Python3 / FFmpeg 与打包引擎脚本目录
//! - 管理独立隔离 Chrome 工位（无头静默 / 前台扫码登录自动回切 / 前台查看 / 进程树精准清理）
//! - 管理本地 HTTP 媒体网关子进程与端口冲突恢复
//! - 管理 macOS LaunchAgent 开机自启与活动日志缓冲

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

use crate::codex_service::cdp_ws::{cdp_call, cdp_evaluate, is_safe_loopback_cdp_ws};

use super::models::{
    ArkKeyEntry, ArkPoolState, ArkPoolSummary, DEFAULT_ACCOUNT_ID, DetectedBrowser,
    DoubaoAccountEntry, DoubaoAccountPoolState, DoubaoAccountPoolSummary, DoubaoAccountRecord,
    DoubaoMediaConfig, GatewayStats, GatewayStatus, IsolationReport, LogEntry,
    PreviewFileResponse, RuntimeEnvInfo, WorkerStatus,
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
/// 按账号隔离的登录监听线程状态（account_id -> (generation, active)），支持多账号独立扫码互不干扰。
static LOGIN_WATCHERS: OnceLock<Mutex<HashMap<String, (u64, bool)>>> = OnceLock::new();
static PROBE_CACHE: OnceLock<Mutex<Option<(Instant, ProbeToolsCache)>>> = OnceLock::new();
static UA_CACHE: OnceLock<Mutex<std::collections::HashMap<String, String>>> = OnceLock::new();

fn login_watchers() -> &'static Mutex<HashMap<String, (u64, bool)>> {
    LOGIN_WATCHERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn bump_login_watcher(account_id: &str, active: bool) -> u64 {
    let mut guard = login_watchers().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(account_id.to_string()).or_insert((0, false));
    entry.0 = entry.0.saturating_add(1);
    entry.1 = active;
    entry.0
}

fn current_login_watcher_gen(account_id: &str) -> u64 {
    login_watchers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(account_id)
        .map(|(g, _)| *g)
        .unwrap_or(0)
}

fn finish_login_watcher(account_id: &str, watcher_gen: u64) {
    let mut guard = login_watchers().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = guard.get_mut(account_id)
        && entry.0 == watcher_gen
    {
        entry.1 = false;
    }
}

pub(crate) fn is_account_logging_in(account_id: &str) -> bool {
    login_watchers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(account_id)
        .map(|(_, active)| *active)
        .unwrap_or(false)
}

fn any_account_logging_in() -> bool {
    login_watchers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .any(|(_, active)| *active)
}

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
    let mut guard = ACTIVITY_LOGS
        .get_or_init(|| Mutex::new(VecDeque::with_capacity(ACTIVITY_LOG_CAP)))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.push_front(LogEntry {
        ts: chrono::Utc::now().to_rfc3339(),
        level: level.to_string(),
        source: source.to_string(),
        message: msg,
        detail,
    });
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

fn no_proxy_client_duration(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))
}

fn no_proxy_client(timeout_secs: u64) -> Result<reqwest::blocking::Client, String> {
    no_proxy_client_duration(Duration::from_secs(timeout_secs))
}

/// 查找内置豆包媒体引擎目录（打包 `.app` 内资源优先，开发模式自动定位仓库内 `src-tauri/resources/doubao-media`）。
pub(crate) fn resolve_engine_dir(app: &AppHandle) -> PathBuf {
    let mut candidates = Vec::new();
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // 开发预览模式优先读取源码目录脚本，避免命中 target/debug 里的过期副本
    #[cfg(debug_assertions)]
    {
        candidates.push(manifest_dir.join("resources").join("doubao-media"));
    }
    if let Ok(res_dir) = app.path().resource_dir() {
        candidates.push(res_dir.join("resources").join("doubao-media"));
        candidates.push(res_dir.join("doubao-media"));
    }
    #[cfg(not(debug_assertions))]
    {
        candidates.push(manifest_dir.join("resources").join("doubao-media"));
    }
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
            let mut versions: Vec<_> = entries
                .flatten()
                .filter_map(|entry| {
                    let bin = entry.path().join("bin/node");
                    if !bin.is_file() {
                        return None;
                    }
                    let version = entry.file_name().to_str().and_then(|name| {
                        let (major, rest) = name.strip_prefix('v')?.split_once('.')?;
                        let (minor, patch) = rest.split_once('.')?;
                        Some([major.parse::<u32>().ok()?, minor.parse().ok()?, patch.parse().ok()?])
                    });
                    Some((version, bin))
                })
                .collect();
            versions.sort_unstable_by(|a, b| b.cmp(a));
            candidates.extend(versions.into_iter().map(|(_, bin)| bin));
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

type PsRow = (i32, i32, String);

fn read_ps_rows() -> Vec<PsRow> {
    let Ok(output) = Command::new("/bin/ps")
        .args(["-ax", "-o", "pid=,ppid=,command="])
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut rows = Vec::new();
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
        rows.push((pid, ppid, cmd));
    }
    rows
}

fn inspect_process_tree_from_rows(rows: &[PsRow], profile_dir: &Path, cdp_port: u16) -> ProcessSnapshot {
    let mut snap = ProcessSnapshot::default();
    if rows.is_empty() {
        return snap;
    }
    let profile_str = profile_dir.display().to_string();
    let port_flag = format!("--remote-debugging-port={cdp_port}");
    let mut worker_set: HashSet<i32> = HashSet::new();
    let mut root_set: HashSet<i32> = HashSet::new();
    let self_pid = std::process::id() as i32;

    for (pid, _, cmd) in rows {
        if cmd.contains(&profile_str) || cmd.contains(&port_flag) {
            worker_set.insert(*pid);
            if !cmd.contains("--type=") {
                root_set.insert(*pid);
            }
        }
        if *pid != self_pid && cmd.contains("media_api_server.mjs") {
            snap.gateway_pids.push(*pid);
        }
    }

    // 递归合并子进程
    let mut changed = true;
    while changed {
        changed = false;
        for (pid, ppid, _) in rows {
            if worker_set.contains(ppid) && !worker_set.contains(pid) {
                worker_set.insert(*pid);
                changed = true;
            }
        }
    }

    for (pid, _, cmd) in rows {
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

pub(crate) fn inspect_process_tree(profile_dir: &Path, cdp_port: u16) -> ProcessSnapshot {
    let rows = read_ps_rows();
    inspect_process_tree_from_rows(&rows, profile_dir, cdp_port)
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
fn snapshot_doubao_cookies(port: u16) -> Option<Vec<Value>> {
    let ws = fetch_browser_ws_url(port)?;
    let res = cdp_call(&ws, port, "Storage.getCookies", json!({}), Duration::from_millis(2500)).ok()?;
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
    let current = snapshot_doubao_cookies(port).unwrap_or_default();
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

/// 单端口只读 CDP 探测结果（含登录态、人机验证浮层只读检测与账号昵称提示）。
#[derive(Debug, Clone, Default)]
pub(crate) struct CdpProbeDetail {
    pub cdp_alive: bool,
    pub logged_in: Option<bool>,
    pub has_verification: Option<bool>,
    pub account_hint: String,
    pub href: String,
    pub error: Option<String>,
}

/// 探测指定 CDP 端口上的豆包页面登录态、只读人机验证浮层与 URL（纯 Rust 零子进程，超时 1.8s）。
pub(crate) fn probe_cdp_worker_detail(port: u16) -> CdpProbeDetail {
    let Ok(client) = no_proxy_client(2) else {
        return CdpProbeDetail::default();
    };
    let ver_url = format!("http://127.0.0.1:{port}/json/version");
    let Ok(ver_resp) = client.get(&ver_url).send() else {
        return CdpProbeDetail::default();
    };
    if !ver_resp.status().is_success() {
        return CdpProbeDetail::default();
    }
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    let Ok(list_resp) = client.get(&list_url).send() else {
        return CdpProbeDetail {
            cdp_alive: true,
            error: Some("CDP 已响应，但获取页面列表失败".to_string()),
            ..Default::default()
        };
    };
    let Ok(targets) = list_resp.json::<Vec<Value>>() else {
        return CdpProbeDetail {
            cdp_alive: true,
            ..Default::default()
        };
    };
    let chat = targets.iter().find(|t| {
        let url = t.get("url").and_then(Value::as_str).unwrap_or("");
        t.get("type").and_then(Value::as_str) == Some("page")
            && (url.contains("doubao.com/chat") || url.contains("doubao-chat/chat"))
    });
    let Some(page) = chat else {
        let blank_page = targets.iter().find(|t| {
            let url = t.get("url").and_then(Value::as_str).unwrap_or("");
            t.get("type").and_then(Value::as_str) == Some("page")
                && crate::embedded_browser::is_blank_url(url)
        });
        if blank_page.is_some() {
            // 休眠待命页：仅读取持久化 Cookie Store 判定登录态，不唤醒渲染或导航回重页面
            return CdpProbeDetail {
                cdp_alive: true,
                logged_in: snapshot_doubao_cookies(port)
                    .map(|cookies| count_auth_cookies(&cookies) > 0),
                href: "about:blank".to_string(),
                ..Default::default()
            };
        }
        return CdpProbeDetail {
            cdp_alive: true,
            ..Default::default()
        };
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
        return CdpProbeDetail {
            cdp_alive: true,
            href,
            ..Default::default()
        };
    }

    let expr = r#"(() => {
      try {
        if (document.readyState === 'loading') return null;
        let loggedIn = null;
        const explicitLogin = document.querySelector('[data-testid="to_login_button"]');
        if (explicitLogin) {
          const r = explicitLogin.getBoundingClientRect();
          if (r.width > 20 && r.height > 16) loggedIn = false;
        }
        if (loggedIn === null) {
          const hasLoginBtn = [...document.querySelectorAll('button,[role="button"]')].some((b) => {
            if ((b.textContent || '').trim() !== '登录') return false;
            const r = b.getBoundingClientRect();
            return r.width > 40 && r.height > 20;
          });
          if (hasLoginBtn) loggedIn = false;
        }
        if (loggedIn === null) {
          if (localStorage.getItem('flow_web_has_login') === 'true') loggedIn = true;
          else if (/用户\d+/.test(document.body?.innerText || '')) loggedIn = true;
        }
        const isVis = (el, minW, minH) => {
          if (!el) return false;
          const st = getComputedStyle(el);
          if (st.display === 'none' || st.visibility === 'hidden' || Number(st.opacity) === 0) return false;
          const r = el.getBoundingClientRect();
          return r.width >= minW && r.height >= minH && r.bottom > 0 && r.right > 0;
        };
        let hasVerification = false;
        for (const el of document.querySelectorAll('iframe[src*="captcha"],iframe[src*="verify"],[id*="captcha" i],[class*="captcha" i],[class*="secsdk" i],[class*="verify-modal" i],[class*="tt-verify" i]')) {
          if (isVis(el, 120, 80)) { hasVerification = true; break; }
        }
        if (!hasVerification) {
          for (const el of document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="modal" i],[class*="dialog" i],[class*="popup" i],[class*="overlay" i]')) {
            const rawTxt = el.textContent || '';
            if (!rawTxt || rawTxt.length > 1600) continue;
            const txt = rawTxt.replace(/\s+/g, ' ').trim();
            if (txt.length >= 600 || !/安全验证|人机验证|请完成.*验证|拖动滑块|向右滑动|请按顺序点击|点击.*完成验证|验证你是真人|请选择所有符合.*描述的图片|并拖拽到下方|拖拽到这里/.test(txt)) {
              continue;
            }
            if (isVis(el, 180, 100)) {
              hasVerification = true;
              break;
            }
          }
        }
        let accountHint = '';
        if (loggedIn === true) {
          const sidebar = document.querySelector('[data-testid="flow_chat_sidebar"], nav, aside') || document.body;
          const btn = sidebar?.querySelector?.('[data-testid*="user_info"],[data-testid*="avatar"],[data-testid*="account"]');
          const raw = (btn?.innerText || btn?.getAttribute?.('aria-label') || btn?.getAttribute?.('title') || '').replace(/\s+/g, ' ').trim();
          if (raw && raw.length >= 2 && raw.length <= 32 && !/^(登录|注册|设置|头像)$/.test(raw)) {
            accountHint = raw;
          } else {
            const m = (sidebar?.innerText || '').slice(-300).match(/用户\d{4,}/);
            if (m) accountHint = m[0];
          }
        }
        return { loggedIn, hasVerification, accountHint };
      } catch { return null; }
    })()"#;

    match cdp_evaluate(ws, port, expr, Duration::from_millis(1800)) {
        Ok(Value::Object(map)) => CdpProbeDetail {
            cdp_alive: true,
            logged_in: map.get("loggedIn").and_then(Value::as_bool),
            has_verification: map.get("hasVerification").and_then(Value::as_bool),
            account_hint: map
                .get("accountHint")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .chars()
                .take(48)
                .collect(),
            href,
            error: None,
        },
        Ok(Value::Bool(b)) => CdpProbeDetail {
            cdp_alive: true,
            logged_in: Some(b),
            href,
            ..Default::default()
        },
        Ok(_) => CdpProbeDetail {
            cdp_alive: true,
            href,
            ..Default::default()
        },
        Err(e) => CdpProbeDetail {
            cdp_alive: true,
            href,
            error: Some(e),
            ..Default::default()
        },
    }
}

/// 探测指定 CDP 端口上的豆包页面登录态与 URL（兼容旧元组签名）。
pub(crate) fn probe_cdp_worker(port: u16) -> (bool, Option<bool>, String, Option<String>) {
    let d = probe_cdp_worker_detail(port);
    (d.cdp_alive, d.logged_in, d.href, d.error)
}

/// 优雅停止单个指定豆包账号的隔离工位进程树（绝不触碰其他账号、个人浏览器或个人豆包）。
pub(crate) fn stop_account_worker_record(
    app: &AppHandle,
    data_dir: &Path,
    rec: &DoubaoAccountRecord,
    invalidate_watcher: bool,
) -> Result<usize, String> {
    if invalidate_watcher {
        bump_login_watcher(&rec.id, false);
    }
    let profile_dir = store::account_profile_dir_in(data_dir, rec);

    // 优先关闭随心百宝内置原生 WKWebView 会话及其回环 CDP 桥接（持久化 Cookie 由 WebKit 自动保留）
    let embedded_closed =
        crate::embedded_browser::close_session(app, &rec.session_id).unwrap_or(false);
    crate::embedded_browser::cdp_bridge::stop_bridge_for_session(&rec.session_id);

    let snap = inspect_process_tree(&profile_dir, rec.cdp_port);
    let count = snap.worker_pids.len() + usize::from(embedded_closed);

    if !snap.worker_pids.is_empty() {
        // 第 1 级：发送 CDP Browser.close，触发 Chrome Network Service 有序 flush Cookie SQLite 并标记 exit_type = Normal
        if let Some(browser_ws) = fetch_browser_ws_url(rec.cdp_port) {
            let _ = cdp_call(
                &browser_ws,
                rec.cdp_port,
                "Browser.close",
                json!({}),
                Duration::from_millis(1800),
            );
            let graceful_deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < graceful_deadline {
                std::thread::sleep(Duration::from_millis(150));
                if inspect_process_tree(&profile_dir, rec.cdp_port)
                    .worker_pids
                    .is_empty()
                {
                    break;
                }
            }
        }

        // 第 2 级：若仍有残留，仅向主浏览器进程发 SIGTERM
        let rem = inspect_process_tree(&profile_dir, rec.cdp_port);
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
                if inspect_process_tree(&profile_dir, rec.cdp_port)
                    .worker_pids
                    .is_empty()
                {
                    break;
                }
            }
        }

        // 第 3 级：仅当彻底卡死时才 SIGKILL 兜底
        let stuck = inspect_process_tree(&profile_dir, rec.cdp_port);
        for pid in stuck.worker_pids {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }

    store::write_account_worker_mode_in(data_dir, &rec.id, "stopped");
    if count > 0 {
        let msg = format!(
            "已优雅停止豆包工位「{}」(CDP {}，清理 {} 个隔离实例，Cookie 已落盘)",
            rec.label, rec.cdp_port, count
        );
        store::append_boot_log_in(data_dir, &msg);
        push_activity("info", "worker", msg, None);
    }
    emit_updated(app);
    Ok(count)
}

pub(crate) fn stop_account_worker(app: &AppHandle, account_id: &str) -> Result<usize, String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let rec = store::find_account_record(&data_dir, &cfg, Some(account_id))?;
    stop_account_worker_record(app, &data_dir, &rec, true)
}

/// 停止账号池内全部隔离豆包工位进程树（绝不触碰用户日常浏览器或个人豆包）。
pub(crate) fn stop_worker(app: &AppHandle) -> Result<usize, String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let pool = store::load_accounts_pool_file_in(&data_dir, &cfg);
    let mut total = 0usize;
    for rec in &pool.accounts {
        total += stop_account_worker_record(app, &data_dir, rec, true)?;
    }
    if total == 0 {
        store::write_worker_mode_in(&data_dir, "stopped");
    }
    emit_updated(app);
    Ok(total)
}

/// 启动单个指定豆包账号的隔离工位（默认使用内置原生 `WKWebView` 独立分舱，支持外部 Chromium 兼容）。
pub(crate) fn start_account_worker_record(
    app: &AppHandle,
    cfg: &DoubaoMediaConfig,
    data_dir: &Path,
    rec: &DoubaoAccountRecord,
    visible: bool,
) -> Result<(), String> {
    let desired_mode = if visible { "visible" } else { "headless" };

    if uses_embedded_browser(cfg) {
        if !visible {
            bump_login_watcher(&rec.id, false);
        }
        // 若此前残留外部 Chrome 占用同一 CDP 端口，先优雅清理，再切回内置 WKWebView
        if !crate::embedded_browser::cdp_bridge::is_bridge_listening(rec.cdp_port) {
            let profile_dir = store::account_profile_dir_in(data_dir, rec);
            if !inspect_process_tree(&profile_dir, rec.cdp_port).worker_pids.is_empty() {
                let _ = stop_account_worker_record(app, data_dir, rec, false);
            }
        }
        let win_title = format!("随心百宝 · 豆包工位：{} (CDP {})", rec.label, rec.cdp_port);
        // 后台静默启动时停在 about:blank 低占用待命，首个实际任务或切到前台时再按需导航至豆包聊天页
        let initial_url = if visible { DOUBAO_WEB_CHAT_URL } else { "about:blank" };
        let mut opts = crate::embedded_browser::BrowserSessionOptions::new(
            rec.session_id.clone(),
            win_title,
            initial_url,
        );
        opts.width = 1280.0;
        opts.height = 860.0;
        opts.visible = visible;
        opts.persistent = true;
        opts.hide_on_close = true;
        opts.mute_when_hidden = true;

        let already = crate::embedded_browser::has_session(app, &rec.session_id);
        let was_visible = already && crate::embedded_browser::is_session_visible(app, &rec.session_id);
        let info = crate::embedded_browser::ensure_session(app, opts)?;
        if visible && crate::embedded_browser::is_blank_url(&info.url) {
            let _ = crate::embedded_browser::navigate(app, &rec.session_id, DOUBAO_WEB_CHAT_URL);
        }
        if !already {
            crate::embedded_browser::purge_session_http_cache_if_needed(
                app,
                &rec.session_id,
                crate::embedded_browser::DEFAULT_HTTP_CACHE_MAX_BYTES,
            );
        }
        crate::embedded_browser::cdp_bridge::ensure_bridge(app, &rec.session_id, rec.cdp_port)?;
        store::write_account_worker_mode_in(data_dir, &rec.id, desired_mode);

        if !already {
            let msg = format!(
                "内置豆包工位「{}」已启动（WKWebView，模式：{}，CDP {}，零 Dock 占用）",
                rec.label,
                if visible { "前台窗口" } else { "后台静默隐藏" },
                rec.cdp_port
            );
            store::append_boot_log_in(data_dir, &msg);
            push_activity("success", "worker", msg, None);
        } else if was_visible != visible {
            // 显隐切换仅记录活动日志，不再污染启动引导日志 media_boot.log；若已处于目标可见态仅置顶聚焦，不重复刷屏
            let msg = format!(
                "内置豆包工位「{}」已切换为{}（WKWebView，CDP {}，免重启保留登录态）",
                rec.label,
                if visible { "前台窗口" } else { "后台静默隐藏" },
                rec.cdp_port
            );
            push_activity("success", "worker", msg, None);
        }
        emit_updated(app);
        return Ok(());
    }

    // 显式指定外部 Chromium 浏览器路径时的兼容分支
    let _ = crate::embedded_browser::close_session(app, &rec.session_id);
    let env = detect_runtime_env(app, cfg)?;
    if !env.browser_ready {
        return Err(format!(
            "自定义的外部浏览器路径不存在（{}），请重新选择或切回默认的「内置浏览器（WKWebView）」",
            cfg.browser_bin
        ));
    }
    let profile_dir = store::account_profile_dir_in(data_dir, rec);
    store::ensure_private_dir(&profile_dir)?;

    let (cdp_alive, _, _, _) = probe_cdp_worker(rec.cdp_port);
    if cdp_alive {
        let cur_mode = store::read_account_worker_mode_in(data_dir, &rec.id);
        if cur_mode == desired_mode {
            return Ok(());
        }
        let _ = stop_account_worker_record(app, data_dir, rec, true);
    }

    let user_agent = resolve_chrome_user_agent(&env.browser_bin);
    let mut args = vec![
        "--remote-debugging-address=127.0.0.1".to_string(),
        format!("--remote-debugging-port={}", rec.cdp_port),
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

    store::write_account_worker_mode_in(data_dir, &rec.id, desired_mode);

    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(450));
        let (alive, _, _, _) = probe_cdp_worker(rec.cdp_port);
        if alive {
            let msg = format!(
                "隔离豆包工位「{}」已启动（{}，模式：{}，CDP {}）",
                rec.label,
                env.browser_name,
                if visible { "前台窗口" } else { "纯后台无头静默" },
                rec.cdp_port
            );
            store::append_boot_log_in(data_dir, &msg);
            push_activity("success", "worker", msg, None);
            emit_updated(app);
            return Ok(());
        }
    }

    Err(format!(
        "账号「{}」隔离浏览器已拉起，但 20 秒内 CDP 端口 {} 未就绪，请检查端口占用或重试",
        rec.label, rec.cdp_port
    ))
}

pub(crate) fn start_account_worker(
    app: &AppHandle,
    account_id: Option<&str>,
    visible: bool,
) -> Result<(), String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let rec = store::find_account_record(&data_dir, &cfg, account_id)?;
    start_account_worker_record(app, &cfg, &data_dir, &rec, visible)
}

/// 将指定账号的前台窗口切回纯后台静默运行；若只读检测确认已登录且无验证弹窗，则同步恢复其健康态。
pub(crate) fn hide_account_worker(app: &AppHandle, account_id: Option<&str>) -> Result<(), String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let rec = store::find_account_record(&data_dir, &cfg, account_id)?;
    bump_login_watcher(&rec.id, false);
    if uses_embedded_browser(&cfg) {
        if crate::embedded_browser::has_session(app, &rec.session_id) {
            let _ = crate::embedded_browser::hide_session(app, &rec.session_id)?;
            store::write_account_worker_mode_in(&data_dir, &rec.id, "headless");
            let probe = probe_cdp_worker_detail(rec.cdp_port);
            if probe.logged_in == Some(true) && probe.has_verification == Some(false) {
                let hint = (!probe.account_hint.is_empty()).then_some(probe.account_hint.as_str());
                store::mark_doubao_account_healthy_in(&data_dir, &rec.id, hint);
            }
            push_activity(
                "info",
                "worker",
                format!("已将豆包工位「{}」(CDP {}) 收起回后台静默运行", rec.label, rec.cdp_port),
                None,
            );
            emit_updated(app);
            return Ok(());
        }
    }
    start_account_worker_record(app, &cfg, &data_dir, &rec, false)?;
    let probe = probe_cdp_worker_detail(rec.cdp_port);
    if probe.logged_in == Some(true) && probe.has_verification == Some(false) {
        let hint = (!probe.account_hint.is_empty()).then_some(probe.account_hint.as_str());
        store::mark_doubao_account_healthy_in(&data_dir, &rec.id, hint);
    }
    Ok(())
}

/// 启动隔离豆包工位：`visible=false` 时拉起全部已启用账号；`visible=true` 时仅在前台打开默认主账号。
pub(crate) fn start_worker(app: &AppHandle, visible: bool) -> Result<(), String> {
    if visible {
        return start_account_worker(app, None, true);
    }
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let pool = store::load_accounts_pool_file_in(&data_dir, &cfg);
    let targets: Vec<DoubaoAccountRecord> = {
        let enabled: Vec<_> = pool.accounts.iter().filter(|a| a.enabled).cloned().collect();
        if enabled.is_empty() {
            pool.accounts.into_iter().take(1).collect()
        } else {
            enabled
        }
    };
    let mut ok_count = 0usize;
    let mut errors = Vec::new();
    for rec in &targets {
        match start_account_worker_record(app, &cfg, &data_dir, rec, false) {
            Ok(()) => ok_count += 1,
            Err(e) => {
                push_activity(
                    "warn",
                    "worker",
                    format!("启动账号「{}」(CDP {}) 失败：{e}", rec.label, rec.cdp_port),
                    None,
                );
                errors.push(format!("「{}」: {e}", rec.label));
            }
        }
    }
    if ok_count == 0 && !errors.is_empty() {
        return Err(errors.join("；"));
    }
    Ok(())
}

/// 打开指定账号的前台登录窗，并在后台自动监听登录完成（含认证 Cookie 双重校验）或关窗，随后优雅切回纯后台静默模式。
pub(crate) fn start_account_login_flow(
    app: &AppHandle,
    account_id: Option<&str>,
) -> Result<(), String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let rec = store::find_account_record(&data_dir, &cfg, account_id)?;
    let embedded = uses_embedded_browser(&cfg);
    if !embedded {
        let _ = stop_account_worker_record(app, &data_dir, &rec, true);
    }
    start_account_worker_record(app, &cfg, &data_dir, &rec, true)?;
    store::write_account_worker_mode_in(&data_dir, &rec.id, "logging_in");
    let initial_hide_seq = if embedded {
        crate::embedded_browser::user_hide_seq(&rec.session_id)
    } else {
        0
    };
    let my_gen = bump_login_watcher(&rec.id, true);
    push_activity(
        "info",
        "worker",
        if embedded {
            format!(
                "已打开账号「{}」(CDP {}) 的内置隔离登录窗口（WKWebView）；登录成功后将自动隐藏回后台静默运行",
                rec.label, rec.cdp_port
            )
        } else {
            format!(
                "已打开账号「{}」(CDP {}) 的隔离登录窗口；检测到认证 Cookie 写入后将优雅保存并自动切回后台无头运行",
                rec.label, rec.cdp_port
            )
        },
        None,
    );
    emit_updated(app);

    let app_clone = app.clone();
    let rec_clone = rec.clone();
    std::thread::Builder::new()
        .name(format!("doubao-login-{}", rec.id))
        .spawn(move || {
            struct WatcherActiveGuard {
                account_id: String,
                watcher_gen: u64,
            }
            impl Drop for WatcherActiveGuard {
                fn drop(&mut self) {
                    finish_login_watcher(&self.account_id, self.watcher_gen);
                }
            }
            let _guard = WatcherActiveGuard {
                account_id: rec_clone.id.clone(),
                watcher_gen: my_gen,
            };
            let deadline = Instant::now() + Duration::from_secs(300);
            let mut detected_login = false;
            let mut last_hint = String::new();
            let mut dom_ok_streak: u8 = 0;
            let mut cookie_ok_streak: u8 = 0;

            while Instant::now() < deadline && current_login_watcher_gen(&rec_clone.id) == my_gen {
                std::thread::sleep(Duration::from_millis(1200));
                if current_login_watcher_gen(&rec_clone.id) != my_gen {
                    return;
                }
                if embedded {
                    if !crate::embedded_browser::has_session(&app_clone, &rec_clone.session_id)
                        || crate::embedded_browser::user_hide_seq(&rec_clone.session_id) != initial_hide_seq
                        || !crate::embedded_browser::is_session_visible(&app_clone, &rec_clone.session_id)
                    {
                        break;
                    }
                }
                let probe = probe_cdp_worker_detail(rec_clone.cdp_port);
                if !probe.cdp_alive {
                    break;
                }
                if probe.logged_in == Some(true) && probe.has_verification == Some(false) {
                    if !probe.account_hint.is_empty() {
                        last_hint = probe.account_hint;
                    }
                    dom_ok_streak = dom_ok_streak.saturating_add(1);
                    let auth_cnt = count_auth_cookies(
                        &snapshot_doubao_cookies(rec_clone.cdp_port).unwrap_or_default(),
                    );
                    if auth_cnt > 0 {
                        cookie_ok_streak = cookie_ok_streak.saturating_add(1);
                    } else {
                        cookie_ok_streak = 0;
                    }
                    if cookie_ok_streak >= 2 || dom_ok_streak >= 5 {
                        detected_login = true;
                        break;
                    }
                } else {
                    dom_ok_streak = 0;
                    cookie_ok_streak = 0;
                }
            }

            if current_login_watcher_gen(&rec_clone.id) != my_gen {
                return;
            }

            if embedded {
                if detected_login {
                    std::thread::sleep(Duration::from_millis(1500));
                }
                if current_login_watcher_gen(&rec_clone.id) != my_gen {
                    return;
                }
                if crate::embedded_browser::has_session(&app_clone, &rec_clone.session_id) {
                    let _ = crate::embedded_browser::hide_session(&app_clone, &rec_clone.session_id);
                    if let Ok(dd) = store::data_dir(&app_clone) {
                        store::write_account_worker_mode_in(&dd, &rec_clone.id, "headless");
                        if detected_login {
                            let hint = (!last_hint.is_empty()).then_some(last_hint.as_str());
                            store::mark_doubao_account_healthy_in(&dd, &rec_clone.id, hint);
                        }
                    }
                }
                if detected_login {
                    let final_auth_cnt =
                        count_auth_cookies(&snapshot_doubao_cookies(rec_clone.cdp_port).unwrap_or_default());
                    set_last_error(None);
                    push_activity(
                        "success",
                        "worker",
                        format!(
                            "账号「{}」(CDP {}) 登录成功并已持久化到独立分舱（认证 Cookie {final_auth_cnt} 条），已无感隐藏回后台静默运行",
                            rec_clone.label, rec_clone.cdp_port
                        ),
                        None,
                    );
                } else {
                    push_activity(
                        "info",
                        "worker",
                        format!(
                            "账号「{}」内置登录窗口已收起，继续保持后台静默运行",
                            rec_clone.label
                        ),
                        None,
                    );
                }
                emit_updated(&app_clone);
                return;
            }

            // 外部浏览器兼容分支
            let mut saved_cookies: Vec<Value> = Vec::new();
            if detected_login {
                std::thread::sleep(Duration::from_millis(2500));
                if current_login_watcher_gen(&rec_clone.id) != my_gen {
                    return;
                }
                saved_cookies = snapshot_doubao_cookies(rec_clone.cdp_port).unwrap_or_default();
            }

            let Ok(dd) = store::data_dir(&app_clone) else {
                return;
            };
            let Ok(latest_cfg) = store::load_config(&app_clone) else {
                return;
            };
            let _ = stop_account_worker_record(&app_clone, &dd, &rec_clone, false);
            if current_login_watcher_gen(&rec_clone.id) != my_gen {
                return;
            }
            if let Err(e) =
                start_account_worker_record(&app_clone, &latest_cfg, &dd, &rec_clone, false)
            {
                set_last_error(Some(format!("账号「{}」登录后切回无头模式失败：{e}", rec_clone.label)));
                push_activity(
                    "error",
                    "worker",
                    format!("账号「{}」切回无头静默失败：{e}", rec_clone.label),
                    None,
                );
                emit_updated(&app_clone);
                return;
            }

            if detected_login {
                let restored = restore_missing_auth_cookies(rec_clone.cdp_port, &saved_cookies);
                let mut headless_logged_in = false;
                let verify_deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < verify_deadline {
                    let probe = probe_cdp_worker_detail(rec_clone.cdp_port);
                    if probe.logged_in == Some(true) {
                        headless_logged_in = true;
                        if !probe.account_hint.is_empty() {
                            last_hint = probe.account_hint;
                        }
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(600));
                }
                let final_auth_cnt =
                    count_auth_cookies(&snapshot_doubao_cookies(rec_clone.cdp_port).unwrap_or_default());
                if headless_logged_in {
                    set_last_error(None);
                    let hint = (!last_hint.is_empty()).then_some(last_hint.as_str());
                    store::mark_doubao_account_healthy_in(&dd, &rec_clone.id, hint);
                    let extra = if restored > 0 {
                        format!("（已自动补种 {restored} 条会话 Cookie）")
                    } else {
                        String::new()
                    };
                    push_activity(
                        "success",
                        "worker",
                        format!(
                            "账号「{}」登录成功并已持久落盘（认证 Cookie {final_auth_cnt} 条）{extra}，已切回纯后台无头静默模式",
                            rec_clone.label
                        ),
                        None,
                    );
                } else {
                    push_activity(
                        "warn",
                        "worker",
                        format!(
                            "账号「{}」已切回无头模式，但登录态复检尚未通过（认证 Cookie {final_auth_cnt} 条，原快照 {} 条）；如仍提示待登录请重新扫码",
                            rec_clone.label,
                            count_auth_cookies(&saved_cookies)
                        ),
                        None,
                    );
                }
            } else {
                push_activity(
                    "info",
                    "worker",
                    format!("账号「{}」登录窗口已关闭，已自动恢复后台静默运行", rec_clone.label),
                    None,
                );
            }
            emit_updated(&app_clone);
        })
        .ok();

    Ok(())
}

#[allow(dead_code)]
pub(crate) fn start_login_flow(app: &AppHandle) -> Result<(), String> {
    start_account_login_flow(app, None)
}

/// 轻量探测本地 HTTP 网关 `/v1/health?fast=1`（不连 CDP、不扫 `ps`，超时 2500ms；兼容未实现 `fast` 参数的旧版网关）。
pub(crate) fn probe_gateway_health_fast(port: u16) -> Option<Value> {
    let client = no_proxy_client_duration(Duration::from_millis(2500)).ok()?;
    let url = format!("http://127.0.0.1:{port}/v1/health?fast=1");
    let resp = client.get(&url).send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().ok()
}

/// 探测本地 HTTP 网关完整 `/v1/health`（超时 6s，复用网关缓存与并发合并）。
pub(crate) fn probe_gateway_health(port: u16) -> Option<Value> {
    let client = no_proxy_client(6).ok()?;
    let url = format!("http://127.0.0.1:{port}/v1/health");
    let resp = client.get(&url).send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().ok()
}

/// 完整快照超时时独立确认网关存活，避免页面探测超时被当作网关离线。
pub(crate) fn probe_gateway_snapshot(port: u16) -> (Option<Value>, bool) {
    let health = probe_gateway_health(port);
    let running = health.is_some() || probe_gateway_health_fast(port).is_some();
    (health, running)
}

/// 扫描进程表中非僵尸态 `media_api_server.mjs` 进程，返回 `(has_any, has_foreign)`。
fn scan_gateway_processes(expected_script: &str) -> (bool, bool) {
    Command::new("/bin/ps")
        .args(["-ax", "-o", "stat=,command="])
        .stdin(Stdio::null())
        .output()
        .ok()
        .map(|out| {
            let text = String::from_utf8_lossy(&out.stdout);
            let gw_lines: Vec<&str> = text
                .lines()
                .filter_map(|l| {
                    let trimmed = l.trim_start();
                    let mut parts = trimmed.splitn(2, char::is_whitespace);
                    let stat = parts.next()?;
                    if stat.starts_with('Z') {
                        return None;
                    }
                    let cmd = parts.next()?.trim();
                    cmd.contains("media_api_server.mjs").then_some(cmd)
                })
                .collect();
            let foreign = gw_lines.iter().any(|l| !l.contains(expected_script));
            (!gw_lines.is_empty(), foreign)
        })
        .unwrap_or((false, false))
}

/// 校验 `/v1/health` 响应是否确实来自本次 `spawn` 的网关进程（旧版无 `pid` 字段时退回检查子进程仍存活）。
pub(crate) fn gateway_health_matches_spawned_pid(
    health: &Value,
    spawned_pid: u32,
    child_still_alive: bool,
) -> bool {
    match health.get("pid").and_then(Value::as_u64) {
        Some(pid) => pid == u64::from(spawned_pid),
        None => child_still_alive,
    }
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
    let server_script = PathBuf::from(&env.engine_dir).join("media_api_server.mjs");
    let expected_script = server_script.display().to_string();
    // 无论 /v1/health 是否暂时超时，先核对进程表中的 media_api_server.mjs 是否来自当前脚本路径
    let (has_any_gw_proc, has_foreign_gw_proc) = scan_gateway_processes(&expected_script);

    let health_now = probe_gateway_health_fast(cfg.gateway_port);
    let supports_multi_account = health_now
        .as_ref()
        .and_then(|h| h.pointer("/providers/doubaoAccounts"))
        .is_some();

    if health_now.is_some() && supports_multi_account && !has_foreign_gw_proc && has_any_gw_proc {
        set_last_error(None);
        return Ok(());
    }

    let mut should_replace_existing =
        has_foreign_gw_proc || (health_now.is_some() && !supports_multi_account);

    if !should_replace_existing {
        let port_busy = TcpListener::bind(("127.0.0.1", cfg.gateway_port)).is_err();
        if has_any_gw_proc || port_busy {
            // 同版本网关进程已存活或端口已被占用：绝不盲目 spawn 新进程，先循环短暂等待并重试轻量探活
            let wait_deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < wait_deadline {
                if let Some(h) = probe_gateway_health_fast(cfg.gateway_port) {
                    if h.pointer("/providers/doubaoAccounts").is_some() {
                        set_last_error(None);
                        return Ok(());
                    }
                    should_replace_existing = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            if !should_replace_existing {
                let (still_any_gw, still_foreign_gw) = scan_gateway_processes(&expected_script);
                if still_foreign_gw {
                    should_replace_existing = true;
                } else if still_any_gw {
                    let err = format!(
                        "检测到同版本本地媒体网关进程仍在运行，但端口 {} 在 6 秒内探活无响应（已跳过重复拉起），请先停止或重启网关",
                        cfg.gateway_port
                    );
                    set_last_error(Some(err.clone()));
                    return Err(err);
                } else if TcpListener::bind(("127.0.0.1", cfg.gateway_port)).is_err() {
                    let err = format!(
                        "端口 {} 已被其他进程占用且媒体网关健康检查无响应，请释放端口或切换随机端口",
                        cfg.gateway_port
                    );
                    set_last_error(Some(err.clone()));
                    return Err(err);
                }
            }
        }
    }

    if should_replace_existing {
        // 检测到旧版或其他路径的本地媒体网关仍在运行，自动平滑替换为当前版本
        let _ = stop_gateway(app);
        let release_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < release_deadline
            && TcpListener::bind(("127.0.0.1", cfg.gateway_port)).is_err()
        {
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    let data_dir = store::data_dir(app)?;
    store::sync_env_with_config(&data_dir, &cfg)?;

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

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动本地媒体网关进程失败：{e}"))?;
    let spawned_pid = child.id();

    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
        if let Ok(Some(status)) = child.try_wait() {
            // 若因并发竞态（EADDRINUSE -> exit 0）退出且端口已有健康多账号网关，直接复用且不写假启动日志
            if status.success() {
                if let Some(h) = probe_gateway_health_fast(cfg.gateway_port) {
                    if h.pointer("/providers/doubaoAccounts").is_some() {
                        set_last_error(None);
                        return Ok(());
                    }
                }
            }
            let err = format!(
                "本地媒体网关进程提前退出（exit={status}），请检查端口 {} 是否被其他程序占用",
                cfg.gateway_port
            );
            set_last_error(Some(err.clone()));
            return Err(err);
        }
        if let Some(h) = probe_gateway_health_fast(cfg.gateway_port) {
            if h.pointer("/providers/doubaoAccounts").is_some() {
                let child_alive = if h.get("pid").and_then(Value::as_u64).is_some() {
                    true
                } else {
                    matches!(child.try_wait(), Ok(None))
                };
                if gateway_health_matches_spawned_pid(&h, spawned_pid, child_alive) {
                    // 启动轻量后台 reaper 线程回收子进程，彻底杜绝 <defunct> 僵尸进程
                    let _ = std::thread::Builder::new()
                        .name(format!("doubao-gw-reaper-{spawned_pid}"))
                        .spawn(move || {
                            let _ = child.wait();
                        });
                    set_last_error(None);
                    let msg = format!("本地媒体网关已启动（http://127.0.0.1:{}）", cfg.gateway_port);
                    store::append_boot_log_in(&data_dir, &msg);
                    push_activity("success", "gateway", msg, None);
                    emit_updated(app);
                    return Ok(());
                }
                // 命中旧/并发网关 PID：绝不误判为本次新进程启动成功，继续等待本进程退出或就绪
            }
        }
    }

    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
    }
    let _ = child.wait();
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

pub(crate) fn run_node_engine_json_stdin(
    app: &AppHandle,
    script_name: &str,
    args: &[String],
    stdin_payload: &Value,
) -> Result<Value, String> {
    use std::io::Write;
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
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !env.browser_bin.is_empty() {
        cmd.env("DOUBAO_BROWSER_BIN", &env.browser_bin);
    }
    if !env.python_bin.is_empty() {
        cmd.env("DOUBAO_PYTHON_BIN", &env.python_bin);
    }
    if !env.ffmpeg_bin.is_empty() {
        cmd.env("FFMPEG_BIN", &env.ffmpeg_bin);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动引擎脚本失败（{script_name}）：{e}"))?;
    if let Some(mut sin) = child.stdin.take() {
        let bytes = serde_json::to_vec(stdin_payload)
            .map_err(|e| format!("序列化参数失败：{e}"))?;
        let _ = sin.write_all(&bytes);
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("等待引擎脚本输出失败（{script_name}）：{e}"))?;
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

/// 纯 Rust 直接读取脱敏后的 `ark_keys.json` 快照（毫秒级，零子进程，绝不泄露明文 API Key / SK）。
pub(crate) fn read_ark_pool_state_fast(data_dir: &Path) -> ArkPoolState {
    let path = store::ark_keys_path_in(data_dir);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let raw_val: Value = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "strategy": "random", "autoRefreshIntervalSec": 600, "keys": [] }));

    let strategy = raw_val
        .get("strategy")
        .and_then(Value::as_str)
        .unwrap_or("random")
        .to_string();
    let auto_refresh_interval_sec = raw_val
        .get("autoRefreshIntervalSec")
        .and_then(Value::as_u64)
        .map(store::clamp_refresh_interval_sec)
        .unwrap_or(600);
    let last_quota_refresh_at = raw_val
        .get("lastQuotaRefreshAt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let mut keys = Vec::new();
    let mut summary = ArkPoolSummary::default();

    if let Some(arr) = raw_val.get("keys").and_then(Value::as_array) {
        for item in arr {
            let api_key = item.get("apiKey").and_then(Value::as_str).unwrap_or("");
            if api_key.trim().is_empty() {
                continue;
            }
            let volc_ak = item.get("volcAccessKey").and_then(Value::as_str).unwrap_or("").trim();
            let volc_sk = item.get("volcSecretKey").and_then(Value::as_str).unwrap_or("").trim();
            let has_billing_creds = !volc_ak.is_empty() && !volc_sk.is_empty();
            let masked_access_key = if volc_ak.is_empty() {
                String::new()
            } else {
                store::mask_secret(volc_ak)
            };
            let volc_region = item
                .get("volcRegion")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("cn-beijing")
                .to_string();

            let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let raw_status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("healthy")
                .to_string();
            let cooldown_until = item.get("cooldownUntil").and_then(Value::as_i64).unwrap_or(0);
            let rem_sec = if cooldown_until > now_ms {
                ((cooldown_until - now_ms + 999) / 1000) as u64
            } else {
                0
            };
            let cooling = rem_sec > 0;
            let raw_auto_paused = item.get("autoPaused").and_then(Value::as_bool).unwrap_or(false);
            let auto_paused = enabled && (raw_auto_paused || (raw_status == "exhausted" && cooling));
            let auto_pause_reason = if auto_paused {
                let r = item.get("autoPauseReason").and_then(Value::as_str).unwrap_or("");
                if r.is_empty() {
                    "余额或免费额度不足".to_string()
                } else {
                    r.to_string()
                }
            } else {
                String::new()
            };
            let effective_status = if !enabled {
                "disabled".to_string()
            } else if raw_status == "invalid" {
                "invalid".to_string()
            } else if auto_paused {
                "exhausted".to_string()
            } else if cooling {
                raw_status.clone()
            } else {
                "healthy".to_string()
            };
            let healthy_now = enabled && !auto_paused && !cooling && effective_status == "healthy";

            summary.total += 1;
            if enabled {
                summary.enabled += 1;
                if auto_paused {
                    summary.auto_paused += 1;
                }
                if effective_status == "invalid" {
                    summary.invalid += 1;
                } else if effective_status == "exhausted" {
                    summary.exhausted += 1;
                    if cooling {
                        summary.cooling_down += 1;
                    }
                } else if cooling {
                    summary.cooling_down += 1;
                } else {
                    summary.healthy += 1;
                }
            } else {
                summary.manual_disabled += 1;
            }

            let manual_limits = item
                .get("manualLimits")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let mut model_quotas = item
                .get("modelQuotas")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if let Some(obj) = model_quotas.as_object_mut() {
                for mk in ["audio", "image", "tts"] {
                    if let Some(mq) = obj.get_mut(mk).and_then(Value::as_object_mut) {
                        let m_cd_until = mq.get("cooldownUntil").and_then(Value::as_i64).unwrap_or(0);
                        let m_rem = if m_cd_until > now_ms {
                            ((m_cd_until - now_ms + 999) / 1000) as u64
                        } else {
                            0
                        };
                        mq.insert("cooldownRemainingSec".to_string(), json!(m_rem));
                    }
                }
            }
            let quota_snapshot = item
                .get("quotaSnapshot")
                .cloned()
                .unwrap_or_else(|| {
                    json!({
                        "source": "none",
                        "availableBalance": null,
                        "cashBalance": null,
                        "creditLimit": null,
                        "arrearsBalance": null,
                        "currency": "CNY",
                        "packageSummary": [],
                        "lastCheckedAt": "",
                        "error": ""
                    })
                });

            keys.push(ArkKeyEntry {
                id: item.get("id").and_then(Value::as_str).unwrap_or("").to_string(),
                label: item.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
                masked_key: store::mask_secret(api_key),
                has_billing_creds,
                masked_access_key,
                volc_region,
                enabled,
                auto_paused,
                auto_pause_reason,
                status: effective_status,
                healthy_now,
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
                manual_limits,
                model_quotas,
                quota_snapshot,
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
        auto_refresh_interval_sec,
        last_quota_refresh_at,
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

/// 隔离与进程树自检（覆盖账号池内全部隔离工位）。
pub(crate) fn check_isolation(app: &AppHandle) -> Result<IsolationReport, String> {
    let cfg = store::load_config(app)?;
    let data_dir = store::data_dir(app)?;
    let pool = store::load_accounts_pool_file_in(&data_dir, &cfg);
    let profile_dir = store::profile_dir_in(&data_dir);

    let mut all_worker_pids: HashSet<i32> = HashSet::new();
    let mut embedded_alive_count = 0usize;
    let mut visible_windows = 0usize;
    let mut personal_doubao_count = 0usize;
    let mut personal_browser_count = 0usize;

    for (idx, rec) in pool.accounts.iter().enumerate() {
        let pdir = store::account_profile_dir_in(&data_dir, rec);
        let snap = inspect_process_tree(&pdir, rec.cdp_port);
        for pid in snap.worker_pids {
            all_worker_pids.insert(pid);
        }
        if idx == 0 {
            personal_doubao_count = snap.personal_doubao_count;
            personal_browser_count = snap.personal_browser_count;
        }
        let emb_alive = crate::embedded_browser::has_session(app, &rec.session_id);
        let emb_vis = crate::embedded_browser::is_session_visible(app, &rec.session_id);
        if emb_alive {
            embedded_alive_count += 1;
            if emb_vis {
                visible_windows += 1;
            }
        } else {
            let m = store::read_account_worker_mode_in(&data_dir, &rec.id);
            if (m == "visible" || m == "logging_in") && !inspect_process_tree(&pdir, rec.cdp_port).worker_pids.is_empty() {
                visible_windows += 1;
            }
        }
    }

    let total_worker_count = all_worker_pids.len() + embedded_alive_count;
    let mode = if total_worker_count == 0 {
        "stopped".to_string()
    } else if any_account_logging_in() {
        "logging_in".to_string()
    } else if visible_windows > 0 {
        "visible".to_string()
    } else {
        "headless".to_string()
    };
    let gw_running = probe_gateway_health_fast(cfg.gateway_port).is_some();
    let engine_note = if embedded_alive_count > 0 {
        "内置 WKWebView（多账号独立持久化分舱，零 Dock 占用）"
    } else {
        "外部隔离浏览器"
    };
    let summary = format!(
        "隔离自检通过（{engine_note}）：配置账号 {} 个，隔离工位实例 {total_worker_count} 个（可见窗口 {visible_windows} 个），日常个人豆包进程 {personal_doubao_count} 个、个人浏览器主进程 {personal_browser_count} 个，完全互不干扰。",
        pool.accounts.len()
    );
    push_activity("info", "isolation", summary.clone(), None);
    Ok(IsolationReport {
        worker_mode: mode,
        worker_process_count: total_worker_count,
        visible_window_count: visible_windows,
        personal_doubao_count,
        personal_browser_count,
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
    let ext = canonical
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (mime, max_bytes) = match ext.as_str() {
        "png" => ("image/png", 18 * 1024 * 1024),
        "jpg" | "jpeg" => ("image/jpeg", 18 * 1024 * 1024),
        "webp" => ("image/webp", 18 * 1024 * 1024),
        "mp4" => ("video/mp4", 32 * 1024 * 1024),
        "webm" => ("video/webm", 32 * 1024 * 1024),
        "mov" => ("video/quicktime", 32 * 1024 * 1024),
        "wav" => ("audio/wav", 18 * 1024 * 1024),
        "mp3" => ("audio/mpeg", 18 * 1024 * 1024),
        "ogg" => ("audio/ogg", 18 * 1024 * 1024),
        "m4a" => ("audio/mp4", 18 * 1024 * 1024),
        _ => return Err(format!("不支持内联预览的文件类型：.{ext}")),
    };
    let meta = fs::metadata(&canonical).map_err(|e| format!("读取文件属性失败：{e}"))?;
    if meta.len() > max_bytes {
        let mb = max_bytes / (1024 * 1024);
        return Err(format!("文件超过 {mb}MB，请直接在 Finder 中打开查看"));
    }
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

/// 组装完整的 `WorkerStatus`、`GatewayStatus` 与 `DoubaoAccountPoolState`。
pub(crate) fn inspect_live_statuses(
    app: &AppHandle,
    data_dir: &Path,
    cfg: &DoubaoMediaConfig,
    ark_pool: &ArkPoolState,
    voice_configured: bool,
) -> (WorkerStatus, GatewayStatus, DoubaoAccountPoolState) {
    let pool_file = store::load_accounts_pool_file_in(data_dir, cfg);
    let session_counts = store::count_sessions_by_account(data_dir);
    let (health_opt, gateway_running) = probe_gateway_snapshot(cfg.gateway_port);
    let now_ms = chrono::Utc::now().timestamp_millis();

    // 若网关在线，优先复用 /v1/health 返回的 doubaoAccounts 实时快照，避免重复 CDP 探测
    let mut gw_live_map: HashMap<String, &Value> = HashMap::new();
    if let Some(ref h) = health_opt
        && let Some(arr) = h.pointer("/providers/doubaoAccounts/accounts").and_then(Value::as_array)
    {
        for item in arr {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                gw_live_map.insert(id.to_string(), item);
            }
        }
    }

    // 对网关快照未覆盖到的账号（如旧版网关或刚新增的账号）并发执行直连 CDP 探测
    let missing_accounts: Vec<(String, u16)> = pool_file
        .accounts
        .iter()
        .filter(|rec| !gw_live_map.contains_key(&rec.id))
        .map(|rec| (rec.id.clone(), rec.cdp_port))
        .collect();
    let fallback_probes: HashMap<String, CdpProbeDetail> = if !missing_accounts.is_empty() {
        std::thread::scope(|scope| {
            let handles: Vec<_> = missing_accounts
                .into_iter()
                .map(|(id, port)| scope.spawn(move || (id, probe_cdp_worker_detail(port))))
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().ok())
                .collect()
        })
    } else {
        HashMap::new()
    };

    let pending_map = health_opt
        .as_ref()
        .and_then(|h| h.pointer("/queue/byAccount"))
        .and_then(Value::as_object);

    let mut entries = Vec::with_capacity(pool_file.accounts.len());
    let mut summary = DoubaoAccountPoolSummary::default();
    let mut total_proc_count = 0usize;
    let mut total_visible_windows = 0usize;
    let mut personal_doubao_count = 0usize;

    let ps_rows = read_ps_rows();
    for (idx, rec) in pool_file.accounts.iter().enumerate() {
        let pdir = store::account_profile_dir_in(data_dir, rec);
        let procs = inspect_process_tree_from_rows(&ps_rows, &pdir, rec.cdp_port);
        if idx == 0 {
            personal_doubao_count = procs.personal_doubao_count;
        }
        let emb_alive = crate::embedded_browser::has_session(app, &rec.session_id);
        let emb_visible = crate::embedded_browser::is_session_visible(app, &rec.session_id);
        let acc_proc_count = procs.worker_pids.len() + usize::from(emb_alive);
        total_proc_count += acc_proc_count;

        let (cdp_alive, logged_in, has_verification, href, live_hint) =
            if let Some(item) = gw_live_map.get(&rec.id) {
                (
                    item.get("cdpAlive").and_then(Value::as_bool).unwrap_or(false),
                    item.get("loggedIn").and_then(Value::as_bool),
                    item.get("hasVerification").and_then(Value::as_bool),
                    item.get("href").and_then(Value::as_str).unwrap_or("").to_string(),
                    item.get("accountHint").and_then(Value::as_str).unwrap_or("").to_string(),
                )
            } else if let Some(p) = fallback_probes.get(&rec.id) {
                (
                    p.cdp_alive,
                    p.logged_in,
                    p.has_verification,
                    p.href.clone(),
                    p.account_hint.clone(),
                )
            } else {
                (false, None, None, String::new(), String::new())
            };

        let acc_mode = if !cdp_alive && acc_proc_count == 0 {
            "stopped".to_string()
        } else if is_account_logging_in(&rec.id) {
            "logging_in".to_string()
        } else if emb_alive {
            if emb_visible {
                "visible".to_string()
            } else {
                "headless".to_string()
            }
        } else {
            let saved = store::read_account_worker_mode_in(data_dir, &rec.id);
            if saved == "stopped" && cdp_alive {
                "headless".to_string()
            } else {
                saved
            }
        };

        let acc_visible_windows = if emb_alive {
            usize::from(emb_visible)
        } else if acc_mode == "visible" || acc_mode == "logging_in" {
            1
        } else {
            0
        };
        total_visible_windows += acc_visible_windows;

        let today_str = chrono::Local::now().format("%Y-%m-%d").to_string();
        let used_today = if rec.daily_used_date == today_str {
            rec.daily_used_today
        } else {
            0
        };
        let daily_limit = rec.daily_quota_limit.filter(|&l| l > 0);
        let daily_exhausted = daily_limit.map(|l| used_today >= l).unwrap_or(false);
        let daily_quota = super::models::DoubaoDailyQuota {
            limit: daily_limit,
            used_today,
            remaining: daily_limit.map(|l| l.saturating_sub(used_today)),
            date: today_str,
        };

        let rem_sec = if rec.cooldown_until > now_ms {
            ((rec.cooldown_until - now_ms + 999) / 1000) as u64
        } else {
            0
        };
        let cooling = rem_sec > 0;
        let effective_status = if !rec.enabled {
            "disabled".to_string()
        } else if has_verification == Some(true) || rec.status == "needs_verify" {
            "needs_verify".to_string()
        } else if logged_in == Some(false) || (rec.status == "login_required" && logged_in != Some(true)) {
            "login_required".to_string()
        } else if daily_exhausted {
            "exhausted".to_string()
        } else if cooling {
            if rec.status.is_empty() {
                "error".to_string()
            } else {
                rec.status.clone()
            }
        } else if !cdp_alive {
            "offline".to_string()
        } else {
            "healthy".to_string()
        };

        let auto_paused = rec.enabled
            && (rec.auto_paused
                || effective_status == "exhausted"
                || effective_status == "needs_verify"
                || daily_exhausted);
        let auto_pause_reason = if !auto_paused {
            String::new()
        } else if !rec.auto_pause_reason.is_empty() {
            rec.auto_pause_reason.clone()
        } else if effective_status == "needs_verify" {
            "触发人机验证，待手动前台完成".to_string()
        } else if let Some(lim) = daily_limit.filter(|_| daily_exhausted) {
            format!("已达今日参考上限（{used_today}/{lim}），次日自动恢复")
        } else {
            "生图额度已达上限，自动临时暂停".to_string()
        };

        let healthy_now = rec.enabled
            && !auto_paused
            && !cooling
            && effective_status == "healthy"
            && cdp_alive
            && logged_in == Some(true)
            && has_verification != Some(true);

        let pending = pending_map
            .and_then(|m| m.get(&rec.id))
            .and_then(Value::as_u64)
            .or_else(|| {
                gw_live_map
                    .get(&rec.id)
                    .and_then(|item| item.get("pending"))
                    .and_then(Value::as_u64)
            })
            .unwrap_or(0);

        summary.total += 1;
        summary.total_pending += pending;
        if rec.enabled {
            summary.enabled += 1;
            if auto_paused {
                summary.auto_paused += 1;
            }
            if cdp_alive {
                summary.online += 1;
                if logged_in == Some(true) {
                    summary.logged_in += 1;
                }
            }
            if healthy_now {
                summary.healthy += 1;
            }
            if cooling {
                summary.cooling_down += 1;
            }
            if effective_status == "exhausted" {
                summary.exhausted += 1;
            } else if effective_status == "needs_verify" {
                summary.needs_verify += 1;
            } else if effective_status == "login_required" {
                summary.login_required += 1;
            }
        } else {
            summary.manual_disabled += 1;
        }

        let account_hint = if !live_hint.is_empty() {
            live_hint
        } else {
            rec.account_hint.clone()
        };

        entries.push(DoubaoAccountEntry {
            id: rec.id.clone(),
            label: rec.label.clone(),
            cdp_port: rec.cdp_port,
            cdp_url: format!("http://127.0.0.1:{}", rec.cdp_port),
            session_id: rec.session_id.clone(),
            profile_dir: pdir.display().to_string(),
            is_default: rec.id == DEFAULT_ACCOUNT_ID,
            enabled: rec.enabled,
            auto_paused,
            auto_pause_reason,
            status: effective_status,
            healthy_now,
            cooldown_remaining_sec: rem_sec,
            daily_quota,
            last_quota_checked_at: rec.last_quota_checked_at.clone(),
            running: cdp_alive || acc_proc_count > 0,
            cdp_alive,
            logged_in,
            has_verification,
            mode: acc_mode,
            href,
            pending,
            worker_process_count: acc_proc_count,
            visible_window_count: acc_visible_windows,
            session_count: *session_counts.get(&rec.id).unwrap_or(&0),
            success_count: rec.success_count,
            fail_count: rec.fail_count,
            consecutive_fails: rec.consecutive_fails,
            last_used_at: rec.last_used_at.clone(),
            last_error: rec.last_error.clone(),
            last_error_code: rec.last_error_code.clone(),
            account_hint,
            created_at: rec.created_at.clone(),
        });
    }

    // 合成兼容单工位摘要（优先展示已健康账号，否则回退默认主账号）
    let primary = entries
        .iter()
        .find(|e| e.healthy_now)
        .or_else(|| entries.iter().find(|e| e.is_default))
        .or_else(|| entries.first());
    let any_running = entries.iter().any(|e| e.running);
    let any_cdp_alive = entries.iter().any(|e| e.cdp_alive);
    let agg_logged_in = if entries.iter().any(|e| e.enabled && e.cdp_alive && e.logged_in == Some(true)) {
        Some(true)
    } else if entries.iter().any(|e| e.enabled && e.cdp_alive && e.logged_in == Some(false)) {
        Some(false)
    } else {
        primary.and_then(|p| p.logged_in)
    };
    let agg_mode = if !any_running && !any_cdp_alive {
        "stopped".to_string()
    } else if entries.iter().any(|e| e.mode == "logging_in") {
        "logging_in".to_string()
    } else if total_visible_windows > 0 {
        "visible".to_string()
    } else {
        "headless".to_string()
    };

    let worker = WorkerStatus {
        running: any_running,
        cdp_alive: any_cdp_alive,
        logged_in: agg_logged_in,
        mode: agg_mode,
        port: primary.map(|p| p.cdp_port).unwrap_or(cfg.cdp_port),
        cdp_url: format!(
            "http://127.0.0.1:{}",
            primary.map(|p| p.cdp_port).unwrap_or(cfg.cdp_port)
        ),
        href: primary.map(|p| p.href.clone()).unwrap_or_default(),
        worker_process_count: total_proc_count,
        visible_window_count: total_visible_windows,
        personal_doubao_count,
        error: primary
            .filter(|p| !p.last_error.is_empty())
            .map(|p| p.last_error.clone()),
    };

    let computed_image_ready = summary.healthy > 0;

    let gateway = if let Some(h) = health_opt {
        let s = h.get("stats");
        GatewayStatus {
            running: true,
            port: cfg.gateway_port,
            base_url: format!("http://127.0.0.1:{}", cfg.gateway_port),
            doubao_pending: h
                .pointer("/queue/doubaoPending")
                .and_then(Value::as_u64)
                .unwrap_or(summary.total_pending),
            image_ready: h
                .get("imageReady")
                .and_then(Value::as_bool)
                .unwrap_or(computed_image_ready),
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
                videos_ok: s.and_then(|v| v.get("videosOk")).and_then(Value::as_u64).unwrap_or(0),
                audio_ok: s.and_then(|v| v.get("audioOk")).and_then(Value::as_u64).unwrap_or(0),
                speech_ok: s.and_then(|v| v.get("speechOk")).and_then(Value::as_u64).unwrap_or(0),
                errors: s.and_then(|v| v.get("errors")).and_then(Value::as_u64).unwrap_or(0),
            },
        }
    } else {
        GatewayStatus {
            running: gateway_running,
            port: cfg.gateway_port,
            base_url: format!("http://127.0.0.1:{}", cfg.gateway_port),
            doubao_pending: 0,
            image_ready: computed_image_ready,
            image_recovery_hint: if summary.needs_verify > 0 && summary.healthy == 0 {
                Some("有豆包账号触发人机/安全验证，请前往「账号池」打开对应前台窗口手动完成验证。".to_string())
            } else if !worker.cdp_alive {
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

    let account_pool = DoubaoAccountPoolState {
        strategy: pool_file.strategy,
        last_account_id: pool_file.last_account_id,
        auto_refresh_interval_sec: store::clamp_refresh_interval_sec(pool_file.auto_refresh_interval_sec),
        last_quota_refresh_at: pool_file.last_quota_refresh_at,
        summary,
        accounts: entries,
    };

    (worker, gateway, account_pool)
}
