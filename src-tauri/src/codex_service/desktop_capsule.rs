//! Codex 桌面端底栏状态胶囊：通过 loopback CDP 实时注入、持续更新并在停止服务/关闭开关时彻底移除。

use super::cdp_ws::{cdp_evaluate, is_safe_loopback_cdp_ws};
use super::gateway;
use super::models::*;
use super::routing::compute_pool_quota_overview;
use super::store::{load_collection, now_ms, query_capsule_live_metrics};
use crate::accounts::{load_store, usage};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

const CAPSULE_SCRIPT_TEMPLATE: &str = include_str!("capsule_script.js");
const CAPSULE_STYLES_CSS: &str = include_str!("capsule_styles.css");

struct CapsuleWorker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

static CAPSULE_WORKER: OnceLock<Mutex<Option<CapsuleWorker>>> = OnceLock::new();
static CAPSULE_STATUS: OnceLock<Mutex<DesktopCapsuleStatus>> = OnceLock::new();
static LAST_CDP_PORT: OnceLock<Mutex<Option<u16>>> = OnceLock::new();
static REFRESHING_QUOTA: AtomicBool = AtomicBool::new(false);

fn worker_slot() -> &'static Mutex<Option<CapsuleWorker>> {
    CAPSULE_WORKER.get_or_init(|| Mutex::new(None))
}

fn status_slot() -> &'static Mutex<DesktopCapsuleStatus> {
    CAPSULE_STATUS.get_or_init(|| Mutex::new(DesktopCapsuleStatus::default()))
}

fn last_cdp_port_slot() -> &'static Mutex<Option<u16>> {
    LAST_CDP_PORT.get_or_init(|| Mutex::new(None))
}

/// 定位已安装的 Codex 桌面端（优先 Codex.app，其次 ChatGPT.app，macOS 下 OpenAI 将 Codex 打包为 com.openai.codex）。
pub(crate) fn find_codex_desktop_app_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut candidates = vec![
            PathBuf::from("/Applications/Codex.app"),
            PathBuf::from("/Applications/ChatGPT.app"),
        ];
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join("Applications/Codex.app"));
            candidates.push(home.join("Applications/ChatGPT.app"));
        }
        candidates.into_iter().find(|p| p.exists())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DesktopProcessInfo {
    pub(crate) running: bool,
    pub(crate) pids: Vec<u32>,
    pub(crate) cdp_port: Option<u16>,
}

fn parse_cdp_port_from_cmd(cmd: &str) -> Option<u16> {
    let mut tokens = cmd.split_whitespace();
    while let Some(tok) = tokens.next() {
        let clean = tok.trim_matches(['"', '\'']);
        if clean == "--remote-debugging-port" {
            return tokens
                .next()
                .map(|v| v.trim_matches(['"', '\'']))
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|p| *p > 0);
        }
        if let Some(rest) = clean.strip_prefix("--remote-debugging-port=") {
            return rest
                .trim_matches(['"', '\''])
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0);
        }
    }
    None
}

/// 探测当前运行中的 Codex / ChatGPT 桌面端进程及其 loopback CDP 调试端口。
pub(crate) fn inspect_running_codex_desktop() -> DesktopProcessInfo {
    let mut info = DesktopProcessInfo::default();
    #[cfg(target_os = "macos")]
    {
        let Ok(output) = Command::new("ps").args(["-ww", "-eo", "pid=,command="]).output() else {
            return info;
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut split = trimmed.splitn(2, char::is_whitespace);
            let Some(pid_str) = split.next() else {
                continue;
            };
            let Some(cmd) = split.next().map(str::trim) else {
                continue;
            };
            let Ok(pid) = pid_str.parse::<u32>() else {
                continue;
            };
            let is_codex_desktop = (cmd.contains("/Codex.app/Contents/MacOS/")
                || cmd.contains("/ChatGPT.app/Contents/MacOS/"))
                && !cmd.contains("Helper")
                && !cmd.contains("crashpad")
                && !cmd.contains("--type=");
            if is_codex_desktop {
                info.running = true;
                info.pids.push(pid);
                if info.cdp_port.is_none() {
                    info.cdp_port = parse_cdp_port_from_cmd(cmd);
                }
            }
        }
    }
    if info.running && info.cdp_port.is_none() {
        if let Some(saved_port) = last_cdp_port_slot().lock().ok().and_then(|g| *g) {
            if !query_cdp_page_targets(saved_port).is_empty() {
                info.cdp_port = Some(saved_port);
            }
        }
    }
    if let Some(port) = info.cdp_port
        && let Ok(mut guard) = last_cdp_port_slot().lock()
    {
        *guard = Some(port);
    }
    info
}

fn allocate_cdp_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("分配 Codex CDP 调试端口失败：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取 CDP 调试端口失败：{e}"))?
        .port();
    drop(listener);
    Ok(port)
}

/// 关闭现有 Codex 桌面端主进程，用于重启附带 loopback CDP 调试端口。
#[cfg(target_os = "macos")]
fn close_running_codex_desktop(app_path: &Path) {
    let app_name = app_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ChatGPT");
    let _ = Command::new("osascript")
        .args(["-e", &format!("tell application \"{app_name}\" to quit")])
        .output();

    for _ in 0..20 {
        thread::sleep(Duration::from_millis(150));
        if !inspect_running_codex_desktop().running {
            return;
        }
    }
    // 兜底温和 SIGTERM
    let info = inspect_running_codex_desktop();
    for pid in info.pids {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
    }
    for _ in 0..15 {
        thread::sleep(Duration::from_millis(150));
        if !inspect_running_codex_desktop().running {
            return;
        }
    }
}

/// 启动或重启 Codex 桌面端并附带 loopback CDP 调试端口（仅绑定 127.0.0.1）。
pub(crate) fn launch_codex_desktop_with_cdp(relaunch_if_running: bool) -> Result<u16, String> {
    let Some(app_path) = find_codex_desktop_app_path() else {
        return Err("未在系统中找到 Codex.app 或 ChatGPT.app".to_string());
    };
    let current = inspect_running_codex_desktop();
    if current.running {
        if let Some(port) = current.cdp_port
            && !relaunch_if_running
        {
            return Ok(port);
        }
        #[cfg(target_os = "macos")]
        close_running_codex_desktop(&app_path);
    }

    let port = allocate_cdp_port()?;
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("open")
            .arg("-n")
            .arg("-a")
            .arg(&app_path)
            .arg("--args")
            .arg("--remote-debugging-address=127.0.0.1")
            .arg(format!("--remote-debugging-port={port}"))
            .status()
            .map_err(|e| format!("启动 Codex 桌面端失败：{e}"))?;
        if !status.success() {
            return Err("启动 Codex 桌面端命令返回非零状态".to_string());
        }
    }
    if let Ok(mut guard) = last_cdp_port_slot().lock() {
        *guard = Some(port);
    }
    Ok(port)
}

#[allow(dead_code)]
/// 若外部代码（如切号重启）需要追加 CDP 参数，提供统一端口分配。
pub(crate) fn extra_cdp_launch_args_if_enabled(app: &AppHandle) -> Vec<String> {
    let Ok(col) = load_collection(app) else {
        return Vec::new();
    };
    if !col.desktop_capsule_enabled {
        return Vec::new();
    }
    let Ok(port) = allocate_cdp_port() else {
        return Vec::new();
    };
    if let Ok(mut guard) = last_cdp_port_slot().lock() {
        *guard = Some(port);
    }
    vec![
        "--remote-debugging-address=127.0.0.1".to_string(),
        format!("--remote-debugging-port={port}"),
    ]
}

#[derive(Debug, Clone)]
struct CdpPageTarget {
    ws_url: String,
    #[allow(dead_code)]
    url: String,
}

fn query_cdp_page_targets(port: u16) -> Vec<CdpPageTarget> {
    let Ok(client) = Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(600))
        .timeout(Duration::from_millis(1200))
        .build()
    else {
        return Vec::new();
    };
    let Ok(resp) = client
        .get(format!("http://127.0.0.1:{port}/json/list"))
        .send()
    else {
        return Vec::new();
    };
    let Ok(items) = resp.json::<Vec<Value>>() else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|item| {
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
            if kind != "page" {
                return None;
            }
            let url = item
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if url.starts_with("devtools://") || url.starts_with("chrome-extension://") {
                return None;
            }
            let ws_url = item
                .get("webSocketDebuggerUrl")
                .and_then(Value::as_str)?
                .to_string();
            if !is_safe_loopback_cdp_ws(&ws_url, port) {
                return None;
            }
            Some(CdpPageTarget { ws_url, url })
        })
        .collect()
}

pub(crate) fn build_injection_script(payload: &Value) -> String {
    let payload_json = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    let styles_json = serde_json::to_string(CAPSULE_STYLES_CSS).unwrap_or_else(|_| "\"\"".to_string());
    CAPSULE_SCRIPT_TEMPLATE
        .replace("__WISHBOX_CAPSULE_PAYLOAD__", &payload_json)
        .replace("__WISHBOX_CAPSULE_STYLES__", &styles_json)
}

pub(crate) fn build_cleanup_script() -> String {
    build_injection_script(&json!({ "action": "cleanup" }))
}

/// 立刻向当前所有可达的 Codex 桌面端页面下发清理脚本，使底栏状态胶囊瞬时消失。
pub(crate) fn cleanup_desktop_capsule_now() -> usize {
    let info = inspect_running_codex_desktop();
    let port = info
        .cdp_port
        .or_else(|| last_cdp_port_slot().lock().ok().and_then(|g| *g));
    let Some(port) = port else {
        return 0;
    };
    let targets = query_cdp_page_targets(port);
    if targets.is_empty() {
        return 0;
    }
    let script = build_cleanup_script();
    let mut cleaned = 0usize;
    for target in &targets {
        if cdp_evaluate(&target.ws_url, port, &script, Duration::from_millis(1200)).is_ok() {
            cleaned += 1;
        }
    }
    cleaned
}

fn stop_worker_only() {
    if let Ok(mut guard) = worker_slot().lock()
        && let Some(mut worker) = guard.take()
    {
        worker.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = worker.thread.take() {
            let _ = handle.join();
        }
    }
}

/// 同步胶囊后台注入状态：
/// - 当 API 运行中且开关开启：确保后台推送循环运行（按需为无 CDP 端口的 Codex 优雅重启一次带入调试端口）
/// - 当 API 停止或开关关闭：立即停止循环并执行 CDP 清理，使底栏胶囊彻底消失
pub(crate) fn sync_capsule_runtime(app: &AppHandle, auto_relaunch_without_cdp: bool) {
    let collection = match load_collection(app) {
        Ok(c) => c,
        Err(_) => return,
    };
    let running = gateway::is_running();
    let should_active = running && collection.desktop_capsule_enabled;

    if !should_active {
        stop_worker_only();
        let _ = cleanup_desktop_capsule_now();
        let app_path = find_codex_desktop_app_path();
        let proc_info = inspect_running_codex_desktop();
        if let Ok(mut status) = status_slot().lock() {
            *status = DesktopCapsuleStatus {
                enabled: collection.desktop_capsule_enabled,
                service_running: running,
                active: false,
                desktop_installed: app_path.is_some(),
                desktop_app_path: app_path.map(|p| p.to_string_lossy().to_string()),
                desktop_running: proc_info.running,
                cdp_port: proc_info.cdp_port,
                connected_targets: 0,
                injected: false,
                needs_cdp_relaunch: proc_info.running && proc_info.cdp_port.is_none(),
                last_pushed_at: status.last_pushed_at,
                last_error: None,
                five_hour_percent: None,
                weekly_percent: None,
                tokens_per_second: None,
                cache_hit_rate: None,
                sample_requests: 0,
                current_thread_id: None,
            };
        }
        let _ = app.emit("codex-service://updated", ());
        return;
    }

    // 若要求自动生效且 Codex 已在运行但没有 CDP 调试端口，先自动附带 CDP 端口重启一次
    if auto_relaunch_without_cdp {
        let info = inspect_running_codex_desktop();
        if info.running && info.cdp_port.is_none() {
            let _ = launch_codex_desktop_with_cdp(true);
        }
    }

    // 确保推送循环正在运行
    if let Ok(mut guard) = worker_slot().lock() {
        if guard.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread_app = app.clone();
        if let Ok(handle) = thread::Builder::new()
            .name("codex-desktop-capsule".to_string())
            .spawn(move || capsule_loop(thread_app, thread_stop))
        {
            *guard = Some(CapsuleWorker {
                stop,
                thread: Some(handle),
            });
        }
    }
}

/// 停止胶囊并清理（应用退出时调用）。
pub(crate) fn shutdown_capsule() {
    stop_worker_only();
    let _ = cleanup_desktop_capsule_now();
}

/// 读取当前底栏胶囊实时状态（若后台未激活也会刷新本机进程状态）。
pub(crate) fn current_capsule_status(
    app: &AppHandle,
    collection: &CodexServiceCollection,
) -> DesktopCapsuleStatus {
    let running = gateway::is_running();
    let mut snapshot = status_slot()
        .lock()
        .ok()
        .map(|g| g.clone())
        .unwrap_or_default();
    let app_path = find_codex_desktop_app_path();
    snapshot.enabled = collection.desktop_capsule_enabled;
    snapshot.service_running = running;
    snapshot.desktop_installed = app_path.is_some();
    snapshot.desktop_app_path = app_path.map(|p| p.to_string_lossy().to_string());

    if !running || !collection.desktop_capsule_enabled {
        let proc_info = inspect_running_codex_desktop();
        snapshot.active = false;
        snapshot.injected = false;
        snapshot.connected_targets = 0;
        snapshot.desktop_running = proc_info.running;
        snapshot.cdp_port = proc_info.cdp_port;
        snapshot.needs_cdp_relaunch = proc_info.running && proc_info.cdp_port.is_none();
    } else if let Ok(store) = load_store(app) {
        // 即时补齐最新额度与指标，避免前端刚打开页面看到空值
        let overview = compute_pool_quota_overview(collection, &store.profiles);
        let live = query_capsule_live_metrics(app, snapshot.current_thread_id.as_deref())
            .unwrap_or_default();
        snapshot.five_hour_percent = overview.five_hour_remaining_percent;
        snapshot.weekly_percent = overview.weekly_remaining_percent;
        snapshot.tokens_per_second = live.tokens_per_second;
        snapshot.cache_hit_rate = live.cache_hit_rate;
        snapshot.sample_requests = live.sample_requests;
    }
    snapshot
}

fn trigger_pool_quota_refresh(app: AppHandle) {
    if REFRESHING_QUOTA.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let collection = load_collection(&app).ok();
        let store = load_store(&app).ok();
        if let (Some(col), Some(st)) = (collection, store) {
            for id in col.account_ids {
                let is_oauth = st
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .is_some_and(|p| p.api_config.is_none());
                if is_oauth {
                    let _ = usage::probe_usage(app.clone(), id).await;
                }
            }
        }
        REFRESHING_QUOTA.store(false, Ordering::SeqCst);
        let _ = app.emit("codex-service://updated", ());
    });
}

fn capsule_loop(app: AppHandle, stop: Arc<AtomicBool>) {
    let mut current_thread_id: Option<String> = None;
    let mut handled_refresh_token: Option<String> = None;
    let mut last_injected_state = false;

    while !stop.load(Ordering::Relaxed) {
        let Ok(collection) = load_collection(&app) else {
            thread::sleep(Duration::from_secs(2));
            continue;
        };
        let running = gateway::is_running();
        if !running || !collection.desktop_capsule_enabled {
            let _ = cleanup_desktop_capsule_now();
            break;
        }

        let app_path = find_codex_desktop_app_path();
        let proc_info = inspect_running_codex_desktop();
        let store = load_store(&app).ok();
        let profiles = store.as_ref().map(|s| s.profiles.as_slice()).unwrap_or(&[]);
        let overview = compute_pool_quota_overview(&collection, profiles);
        let live = query_capsule_live_metrics(&app, current_thread_id.as_deref()).unwrap_or_default();

        let mut connected_targets = 0usize;
        let mut injected = false;
        let mut last_error: Option<String> = None;
        let mut observed_thread: Option<String> = None;
        let mut pending_refresh_token: Option<String> = None;

        if let Some(port) = proc_info.cdp_port {
            let targets = query_cdp_page_targets(port);
            connected_targets = targets.len();
            if !targets.is_empty() {
                let recent_logs_json: Vec<Value> = live
                    .recent_logs
                    .iter()
                    .take(6)
                    .map(|r| {
                        json!({
                            "model": r.requested_model,
                            "account": if r.account_alias.is_empty() { &r.account_email } else { &r.account_alias },
                            "totalTokens": r.total_tokens,
                            "success": r.success,
                            "latencyMs": r.latency_ms
                        })
                    })
                    .collect();

                let payload = json!({
                    "action": "render",
                    "port": collection.port,
                    "fiveHourPercent": overview.five_hour_remaining_percent,
                    "weeklyPercent": overview.weekly_remaining_percent,
                    "tokensPerSecond": live.tokens_per_second,
                    "cacheHitRate": live.cache_hit_rate,
                    "totalAccounts": overview.total_accounts,
                    "availableAccounts": overview.available_accounts,
                    "coolingAccounts": overview.cooling_accounts,
                    "quotaLimitedAccounts": overview.quota_limited_accounts,
                    "abnormalAccounts": overview.abnormal_accounts,
                    "plans": overview.plans,
                    "todayRequests": live.today_requests,
                    "todayTotalTokens": live.today_total_tokens,
                    "todayCostUsd": live.today_cost_usd,
                    "recentLogs": recent_logs_json,
                    "refreshing": REFRESHING_QUOTA.load(Ordering::Relaxed),
                    "handledRefreshToken": handled_refresh_token
                });

                let script = build_injection_script(&payload);
                for target in &targets {
                    match cdp_evaluate(&target.ws_url, port, &script, Duration::from_millis(1500)) {
                        Ok(val) => {
                            if val.get("capsuleVisible").and_then(Value::as_bool) == Some(true)
                                || val.get("ok").and_then(Value::as_bool) == Some(true)
                            {
                                injected = true;
                            }
                            if observed_thread.is_none() {
                                observed_thread = val
                                    .get("threadId")
                                    .and_then(Value::as_str)
                                    .map(ToString::to_string);
                            }
                            if pending_refresh_token.is_none() {
                                pending_refresh_token = val
                                    .get("refreshRequestToken")
                                    .and_then(Value::as_str)
                                    .filter(|tok| handled_refresh_token.as_deref() != Some(*tok))
                                    .map(ToString::to_string);
                            }
                        }
                        Err(err) => {
                            last_error = Some(err);
                        }
                    }
                }
            }
        }

        if let Some(tid) = observed_thread {
            current_thread_id = Some(tid);
        }
        if let Some(tok) = pending_refresh_token {
            handled_refresh_token = Some(tok);
            trigger_pool_quota_refresh(app.clone());
        }

        let now = now_ms();
        if let Ok(mut status) = status_slot().lock() {
            *status = DesktopCapsuleStatus {
                enabled: collection.desktop_capsule_enabled,
                service_running: running,
                active: true,
                desktop_installed: app_path.is_some(),
                desktop_app_path: app_path.map(|p| p.to_string_lossy().to_string()),
                desktop_running: proc_info.running,
                cdp_port: proc_info.cdp_port,
                connected_targets,
                injected,
                needs_cdp_relaunch: proc_info.running && proc_info.cdp_port.is_none(),
                last_pushed_at: injected.then_some(now).or(status.last_pushed_at),
                last_error: if injected { None } else { last_error },
                five_hour_percent: overview.five_hour_remaining_percent,
                weekly_percent: overview.weekly_remaining_percent,
                tokens_per_second: live.tokens_per_second,
                cache_hit_rate: live.cache_hit_rate,
                sample_requests: live.sample_requests,
                current_thread_id: current_thread_id.clone(),
            };
        }

        if injected != last_injected_state {
            last_injected_state = injected;
            let _ = app.emit("codex-service://updated", ());
        }

        // 每 1.5 秒响应一次（拆分 300ms 步长，保证收到 stop 时 <300ms 退出并立刻清理）
        for _ in 0..5 {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(300));
        }
    }
}
