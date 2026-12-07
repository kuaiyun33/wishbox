//! Antigravity 桌面端 / IDE / CLI 凭据读写与一键切号。
//!
//! 复刻 Cockpit Tools 1.5.x 的完整认证注入链路：
//! 1. macOS Keychain (`service="gemini"`, `account="antigravity"`, `go-keyring-base64:...`)
//! 2. `~/.gemini/jetski-standalone-oauth-token` 回退文件（权限 0600 原子写）
//! 3. `~/.gemini/antigravity-cli/antigravity-oauth-token`（如 CLI 已初始化则同步写入）
//! 4. `Antigravity` / `Antigravity IDE` 的 `User/globalStorage/state.vscdb` Protobuf 注入
//! 5. 可选优雅关闭并重启 Antigravity 应用

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::models::{AntigravityAccount, AntigravityImportSources, AntigravitySwitchResult};
use super::{oauth, protobuf, store};

const DESKTOP_FALLBACK_FILE: &str = "jetski-standalone-oauth-token";

#[derive(Serialize)]
struct CredentialToken {
    access_token: String,
    token_type: String,
    refresh_token: String,
    expiry: String,
}

#[derive(Serialize)]
struct CredentialPayload {
    token: CredentialToken,
    auth_method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    id_token: Option<String>,
}

#[derive(Deserialize)]
struct StoredCredentialToken {
    refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct StoredCredentialPayload {
    token: StoredCredentialToken,
}

fn home_dir() -> Result<PathBuf, String> {
    dirs::home_dir().ok_or_else(|| "无法获取用户主目录".to_string())
}

fn state_db_candidates() -> Vec<PathBuf> {
    let Ok(home) = home_dir() else {
        return Vec::new();
    };
    #[cfg(target_os = "macos")]
    {
        vec![
            home.join("Library/Application Support/Antigravity IDE/User/globalStorage/state.vscdb"),
            home.join("Library/Application Support/Antigravity/User/globalStorage/state.vscdb"),
        ]
    }
    #[cfg(target_os = "linux")]
    {
        vec![
            home.join(".config/Antigravity IDE/User/globalStorage/state.vscdb"),
            home.join(".config/Antigravity/User/globalStorage/state.vscdb"),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var("APPDATA")
            .ok()
            .map(PathBuf::from)
            .map(|appdata| {
                vec![
                    appdata.join("Antigravity IDE/User/globalStorage/state.vscdb"),
                    appdata.join("Antigravity/User/globalStorage/state.vscdb"),
                ]
            })
            .unwrap_or_default()
    }
}

/// 探测本机 Cockpit Tools、Antigravity 桌面端 / IDE 凭据与应用安装状态
pub fn detect_import_sources() -> AntigravityImportSources {
    let (cockpit_avail, cockpit_count) = store::detect_cockpit_tools_accounts();
    let fallback_exists = home_dir()
        .ok()
        .is_some_and(|h| h.join(".gemini").join(DESKTOP_FALLBACK_FILE).is_file());
    let local_desktop_available = fallback_exists || has_keychain_credential();
    let local_ide_available = state_db_candidates().iter().any(|p| p.is_file());

    #[cfg(target_os = "macos")]
    let (app_installed, ide_installed) = (
        Path::new("/Applications/Antigravity.app").is_dir(),
        Path::new("/Applications/Antigravity IDE.app").is_dir(),
    );
    #[cfg(not(target_os = "macos"))]
    let (app_installed, ide_installed) = (false, false);

    AntigravityImportSources {
        cockpit_tools_available: cockpit_avail,
        cockpit_tools_account_count: cockpit_count,
        local_desktop_available,
        local_ide_available,
        app_installed,
        ide_installed,
    }
}

fn normalize_secret_json(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Antigravity 系统凭据为空".to_string());
    }
    if let Some(encoded) = trimmed.strip_prefix("go-keyring-base64:") {
        let decoded = STANDARD
            .decode(encoded)
            .map_err(|_| "Keychain 凭据 Base64 解码失败".to_string())?;
        return String::from_utf8(decoded)
            .map_err(|_| "Keychain 凭据不是有效的 UTF-8 JSON".to_string());
    }
    Ok(trimmed.to_string())
}

fn parse_refresh_token_from_secret(raw: &str) -> Result<String, String> {
    let json_text = normalize_secret_json(raw)?;
    let parsed: StoredCredentialPayload =
        serde_json::from_str(&json_text).map_err(|e| format!("解析系统凭据 JSON 失败: {e}"))?;
    parsed
        .token
        .refresh_token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "系统凭据中缺少 refresh_token".to_string())
}

#[cfg(target_os = "macos")]
fn has_keychain_credential() -> bool {
    Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", "gemini", "-a", "antigravity"])
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(not(target_os = "macos"))]
fn has_keychain_credential() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn read_keychain_refresh_token() -> Result<Option<String>, String> {
    let output = Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            "gemini",
            "-a",
            "antigravity",
            "-w",
        ])
        .output()
        .map_err(|e| format!("调用 macOS Keychain 读取失败: {e}"))?;
    if output.status.success() {
        let secret = String::from_utf8(output.stdout)
            .map_err(|_| "macOS Keychain 返回内容不是有效 UTF-8".to_string())?;
        return parse_refresh_token_from_secret(&secret).map(Some);
    }
    if output.status.code() == Some(44) {
        return Ok(None);
    }
    Ok(None)
}

#[cfg(not(target_os = "macos"))]
fn read_keychain_refresh_token() -> Result<Option<String>, String> {
    Ok(None)
}

fn read_state_db_refresh_token(path: &Path) -> Result<Option<String>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("打开 state.vscdb 失败: {e}"))?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?",
            ["antigravityUnifiedStateSync.oauthToken"],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("读取 state.vscdb 登录态失败: {e}"))?;
    let Some(b64) = raw else {
        return Ok(None);
    };
    let blob = STANDARD
        .decode(b64.trim())
        .map_err(|e| format!("state.vscdb Base64 解码失败: {e}"))?;
    Ok(protobuf::extract_refresh_token_from_unified_oauth_token(
        &blob,
    ))
}

/// 从本机 Antigravity 客户端（优先读取本地回退文件与 state.vscdb，缺失时再回退 Keychain）读取 refresh_token
pub fn read_local_antigravity_refresh_token() -> Result<String, String> {
    let fallback = home_dir()?.join(".gemini").join(DESKTOP_FALLBACK_FILE);
    if fallback.is_file() {
        if let Ok(raw) = fs::read_to_string(&fallback) {
            if let Ok(rt) = parse_refresh_token_from_secret(&raw) {
                if !rt.trim().is_empty() {
                    return Ok(rt);
                }
            }
        }
    }
    for db_path in state_db_candidates() {
        if let Ok(Some(rt)) = read_state_db_refresh_token(&db_path) {
            if !rt.trim().is_empty() {
                return Ok(rt);
            }
        }
    }
    if let Ok(Some(rt)) = read_keychain_refresh_token() {
        if !rt.trim().is_empty() {
            return Ok(rt);
        }
    }
    Err(
        "未在本机检测到已登录的 Antigravity 凭据，请先登录 Antigravity 客户端或使用 OAuth 登录"
            .to_string(),
    )
}

fn build_credential_payload_json(account: &AntigravityAccount) -> Result<String, String> {
    let expiry = chrono::DateTime::from_timestamp(account.token.expiry_timestamp, 0)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);

    serde_json::to_string(&CredentialPayload {
        token: CredentialToken {
            access_token: account.token.access_token.clone(),
            token_type: "Bearer".to_string(),
            refresh_token: account.token.refresh_token.clone(),
            expiry,
        },
        auth_method: "consumer".to_string(),
        id_token: account.token.id_token.clone(),
    })
    .map_err(|e| format!("序列化 Antigravity 系统凭据失败: {e}"))
}

#[cfg(target_os = "macos")]
fn write_macos_keychain(payload_json: &str) -> Result<(), String> {
    let value = format!("go-keyring-base64:{}", STANDARD.encode(payload_json));
    let output = Command::new("/usr/bin/security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            "gemini",
            "-a",
            "antigravity",
            "-w",
            &value,
        ])
        .output()
        .map_err(|e| format!("写入 macOS Keychain 失败: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("macOS Keychain 写入失败: {}", stderr.trim()));
    }
    Ok(())
}

fn inject_state_db(db_path: &Path, account: &AntigravityAccount) -> Result<(), String> {
    if !db_path.is_file() {
        return Ok(());
    }
    let conn = Connection::open(db_path).map_err(|e| format!("打开 state.vscdb 失败: {e}"))?;
    let current_topic = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?",
            ["antigravityUnifiedStateSync.oauthToken"],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("读取 state.vscdb OAuth 失败: {e}"))?
        .and_then(|v| STANDARD.decode(v.trim()).ok())
        .unwrap_or_default();

    let mut topic =
        protobuf::remove_unified_topic_entry(&current_topic, "oauthTokenInfoSentinelKey")?;
    let oauth_info = protobuf::create_oauth_info_with_metadata(
        &account.token.access_token,
        &account.token.refresh_token,
        account.token.expiry_timestamp,
        account.token.is_gcp_tos,
        account.token.id_token.as_deref(),
        Some(account.email.as_str()),
    );
    topic.extend(protobuf::create_unified_topic_entry(
        "oauthTokenInfoSentinelKey",
        &oauth_info,
    ));
    let topic_b64 = STANDARD.encode(&topic);
    conn.execute(
        "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?, ?)",
        ["antigravityUnifiedStateSync.oauthToken", &topic_b64],
    )
    .map_err(|e| format!("写入 state.vscdb OAuth 失败: {e}"))?;

    if !account.email.trim().is_empty() {
        let status_payload = protobuf::create_minimal_user_status_payload(&account.email);
        let status_topic =
            protobuf::create_unified_topic_entry("userStatusSentinelKey", &status_payload);
        let status_b64 = STANDARD.encode(status_topic);
        let _ = conn.execute(
            "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?, ?)",
            ["antigravityUnifiedStateSync.userStatus", &status_b64],
        );
    }

    if let Some(pid) = account
        .token
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pref = protobuf::create_string_value_payload(pid);
        let pref_topic = protobuf::create_unified_topic_entry("enterpriseGcpProjectId", &pref);
        let pref_b64 = STANDARD.encode(pref_topic);
        let _ = conn.execute(
            "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?, ?)",
            [
                "antigravityUnifiedStateSync.enterprisePreferences",
                &pref_b64,
            ],
        );
    } else {
        let _ = conn.execute(
            "DELETE FROM ItemTable WHERE key = ?",
            ["antigravityUnifiedStateSync.enterprisePreferences"],
        );
    }

    let _ = conn.execute(
        "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?, ?)",
        ["antigravityOnboarding", "true"],
    );
    Ok(())
}

fn write_all_credentials(account: &AntigravityAccount) -> Result<(), String> {
    let payload_json = build_credential_payload_json(account)?;
    let home = home_dir()?;
    let gemini_dir = home.join(".gemini");

    #[cfg(target_os = "macos")]
    write_macos_keychain(&payload_json)?;

    // 同步桌面回退文件
    store::write_private_string_atomic(&gemini_dir.join(DESKTOP_FALLBACK_FILE), &payload_json)?;

    // 如 CLI 已初始化，同步写入 CLI 会话文件
    let cli_dir = gemini_dir.join("antigravity-cli");
    if cli_dir.is_dir() {
        let _ = store::write_private_string_atomic(
            &cli_dir.join("antigravity-oauth-token"),
            &payload_json,
        );
    }

    // 如存在 Antigravity IDE / Legacy state.vscdb，同步注入
    for db_path in state_db_candidates() {
        if db_path.is_file() {
            if let Err(err) = inject_state_db(&db_path, account) {
                crate::applog::log_line!(
                    "[antigravity] 注入 state.vscdb 失败（已忽略继续）({}): {err}",
                    db_path.display()
                );
            }
        }
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn find_running_antigravity_apps() -> (Vec<u32>, Vec<u32>) {
    let owner = unsafe { libc::geteuid() };
    let Ok(output) = Command::new("ps")
        .args(["-axww", "-o", "uid=,pid=,command="])
        .output()
    else {
        return (Vec::new(), Vec::new());
    };
    if !output.status.success() {
        return (Vec::new(), Vec::new());
    }
    let mut app_pids = Vec::new();
    let mut ide_pids = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let trimmed = line.trim_start();
        let Some((uid_str, rest)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        if uid_str.parse::<u32>().ok() != Some(owner) {
            continue;
        }
        let rest = rest.trim_start();
        let Some((pid_str, cmd)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let lower = cmd.trim_start().to_ascii_lowercase();
        if lower.contains("helper")
            || lower.contains("crashpad")
            || lower.contains("cockpit")
            || lower.contains("ziyong")
            || lower.contains("--type=")
        {
            continue;
        }
        if lower.contains("antigravity ide.app/contents/macos/") {
            ide_pids.push(pid);
        } else if lower.contains("antigravity.app/contents/macos/") {
            app_pids.push(pid);
        }
    }
    (app_pids, ide_pids)
}

#[cfg(target_os = "macos")]
fn terminate_pids(pids: &[u32], wait_timeout: Duration) {
    if pids.is_empty() {
        return;
    }
    for pid in pids {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
    }
    let deadline = Instant::now() + wait_timeout;
    while Instant::now() < deadline {
        let any_alive = pids.iter().any(|pid| {
            Command::new("kill")
                .args(["-0", &pid.to_string()])
                .status()
                .is_ok_and(|s| s.success())
        });
        if !any_alive {
            return;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

/// 启动本机已安装的 Antigravity 应用
pub fn launch_antigravity_app() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        for app_path in [
            "/Applications/Antigravity.app",
            "/Applications/Antigravity IDE.app",
        ] {
            if Path::new(app_path).is_dir() {
                let status = Command::new("open")
                    .args(["-a", app_path])
                    .status()
                    .map_err(|e| format!("启动 {app_path} 失败: {e}"))?;
                if status.success() {
                    return Ok(());
                }
            }
        }
        return Err("未在 /Applications 中找到 Antigravity.app 或 Antigravity IDE.app".to_string());
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("当前平台暂不支持自动启动 Antigravity 应用".to_string())
    }
}

/// 一键切换 Antigravity 账号（刷新凭据 -> 可选关闭运行中客户端 -> 注入凭据 -> 更新当前激活记录 -> 可选重启客户端）
pub async fn switch_account(
    account_id: String,
    restart_app: bool,
) -> Result<AntigravitySwitchResult, String> {
    let mut account = store::get_account(&account_id)?;
    let (fresh_token, refreshed) = oauth::ensure_fresh_token(&account.token).await?;
    if refreshed {
        account = store::update_account_token(&account_id, fresh_token)?;
    }

    let account_for_io = account.clone();
    let (restarted, warning) =
        tokio::task::spawn_blocking(move || -> Result<(bool, Option<String>), String> {
            #[cfg(target_os = "macos")]
            let (was_app_running, was_ide_running) = if restart_app {
                let (app_pids, ide_pids) = find_running_antigravity_apps();
                let app_run = !app_pids.is_empty();
                let ide_run = !ide_pids.is_empty();
                terminate_pids(&app_pids, Duration::from_secs(6));
                terminate_pids(&ide_pids, Duration::from_secs(6));
                (app_run, ide_run)
            } else {
                (false, false)
            };

            write_all_credentials(&account_for_io)?;

            #[cfg(target_os = "macos")]
            if restart_app {
                let mut warnings = Vec::new();
                let mut launched_any = false;
                if was_app_running
                    || (!was_ide_running && Path::new("/Applications/Antigravity.app").is_dir())
                {
                    match Command::new("open")
                        .args(["-a", "/Applications/Antigravity.app"])
                        .status()
                    {
                        Ok(s) if s.success() => launched_any = true,
                        Ok(_) => warnings.push("启动 Antigravity.app 返回失败".to_string()),
                        Err(e) => warnings.push(format!("启动 Antigravity.app 失败: {e}")),
                    }
                }
                if was_ide_running
                    || (!launched_any && Path::new("/Applications/Antigravity IDE.app").is_dir())
                {
                    match Command::new("open")
                        .args(["-a", "/Applications/Antigravity IDE.app"])
                        .status()
                    {
                        Ok(s) if s.success() => launched_any = true,
                        Ok(_) => warnings.push("启动 Antigravity IDE.app 返回失败".to_string()),
                        Err(e) => warnings.push(format!("启动 Antigravity IDE.app 失败: {e}")),
                    }
                }
                let warn = (!warnings.is_empty()).then(|| warnings.join("；"));
                return Ok((launched_any, warn));
            }

            Ok((false, None))
        })
        .await
        .map_err(|e| format!("切号后台任务异常: {e}"))??;

    let committed = store::commit_switched_account(&account_id)?;
    Ok(AntigravitySwitchResult {
        account: committed.to_view(),
        restarted,
        warning,
    })
}
