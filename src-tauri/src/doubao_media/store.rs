//! 豆包媒体网关配置、凭据与日志文件持久化（独立数据目录，原子写盘，0o600 权限）。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::models::{
    DEFAULT_GATEWAY_PORT, DoubaoMediaConfig, LegacyImportResult, LogEntry, UpdateConfigInput,
    UpdateCredentialsInput, VoiceCredentialsSummary,
};

static STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock_store() -> std::sync::MutexGuard<'static, ()> {
    STORE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// 返回模块独立数据根目录：`app_data_dir()/doubao-media`。
pub(crate) fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{e}"))?;
    let dir = base.join("doubao-media");
    ensure_private_dir(&dir)?;
    Ok(dir)
}

pub(crate) fn profile_dir_in(dir: &Path) -> PathBuf {
    dir.join("chrome-profile")
}

pub(crate) fn config_path_in(dir: &Path) -> PathBuf {
    dir.join("config.json")
}

pub(crate) fn env_path_in(dir: &Path) -> PathBuf {
    dir.join(".env.local")
}

pub(crate) fn ark_keys_path_in(dir: &Path) -> PathBuf {
    dir.join("ark_keys.json")
}

pub(crate) fn api_log_path_in(dir: &Path) -> PathBuf {
    dir.join("media_api_server.log")
}

pub(crate) fn boot_log_path_in(dir: &Path) -> PathBuf {
    dir.join("media_boot.log")
}

pub(crate) fn worker_mode_path_in(dir: &Path) -> PathBuf {
    dir.join("silent_worker_mode.txt")
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|e| format!("创建目录失败（{}）：{e}", dir.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// 原子写入敏感文件并设置权限为 `0o600`。
pub(crate) fn write_atomic_private(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let tmp = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    fs::write(&tmp, content.as_bytes())
        .map_err(|e| format!("写入临时文件失败（{}）：{e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("原子替换文件失败（{}）：{e}", path.display())
    })
}

pub(crate) fn mask_secret(val: &str) -> String {
    let s = val.trim();
    if s.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 10 {
        return "****".to_string();
    }
    let head: String = chars[..6].iter().collect();
    let tail: String = chars[chars.len() - 5..].iter().collect();
    format!("{head}****{tail}")
}

/// 归一化配置值，确保端口与 URL 落在合法范围。
pub(crate) fn normalize_config(mut cfg: DoubaoMediaConfig) -> DoubaoMediaConfig {
    if cfg.gateway_port < 1024 {
        cfg.gateway_port = DEFAULT_GATEWAY_PORT;
    }
    if cfg.cdp_port < 1024 {
        cfg.cdp_port = 9226;
    }
    if cfg.cdp_port == cfg.gateway_port {
        cfg.cdp_port = if cfg.gateway_port == 9226 { 9227 } else { 9226 };
    }
    let trimmed_browser = cfg.browser_bin.trim();
    cfg.browser_bin = if trimmed_browser.eq_ignore_ascii_case("embedded") {
        String::new()
    } else {
        trimmed_browser.to_string()
    };
    cfg.node_bin = cfg.node_bin.trim().to_string();
    cfg.python_bin = cfg.python_bin.trim().to_string();
    cfg.ffmpeg_bin = cfg.ffmpeg_bin.trim().to_string();
    cfg.default_project_root = cfg.default_project_root.trim().to_string();
    let base = cfg.ark_base_url.trim().trim_end_matches('/');
    cfg.ark_base_url = if base.is_empty() {
        DoubaoMediaConfig::default().ark_base_url
    } else {
        base.to_string()
    };
    if cfg.ark_audio_model.trim().is_empty() {
        cfg.ark_audio_model = DoubaoMediaConfig::default().ark_audio_model;
    } else {
        cfg.ark_audio_model = cfg.ark_audio_model.trim().to_string();
    }
    if cfg.ark_image_model.trim().is_empty() {
        cfg.ark_image_model = DoubaoMediaConfig::default().ark_image_model;
    } else {
        cfg.ark_image_model = cfg.ark_image_model.trim().to_string();
    }
    cfg
}

pub(crate) fn load_config_from_dir(dir: &Path) -> DoubaoMediaConfig {
    let path = config_path_in(dir);
    let parsed = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<DoubaoMediaConfig>(&raw).ok())
        .unwrap_or_default();
    normalize_config(parsed)
}

pub(crate) fn load_config(app: &AppHandle) -> Result<DoubaoMediaConfig, String> {
    let _g = lock_store();
    let dir = data_dir(app)?;
    let path = config_path_in(&dir);
    if !path.is_file() {
        let mut init_cfg = DoubaoMediaConfig::default();
        if let Ok(port) = super::runtime::allocate_free_port() {
            init_cfg.gateway_port = port;
        }
        return save_config_to_dir(&dir, &init_cfg).or_else(|_| Ok(normalize_config(init_cfg)));
    }
    Ok(load_config_from_dir(&dir))
}

pub(crate) fn save_config_to_dir(dir: &Path, cfg: &DoubaoMediaConfig) -> Result<DoubaoMediaConfig, String> {
    let norm = normalize_config(cfg.clone());
    let text = serde_json::to_string_pretty(&norm)
        .map_err(|e| format!("序列化配置失败：{e}"))?;
    write_atomic_private(&config_path_in(dir), &text)?;
    sync_env_with_config(dir, &norm)?;
    Ok(norm)
}

pub(crate) fn update_config(app: &AppHandle, input: UpdateConfigInput) -> Result<DoubaoMediaConfig, String> {
    let _g = lock_store();
    let dir = data_dir(app)?;
    let mut cfg = load_config_from_dir(&dir);
    if let Some(p) = input.gateway_port {
        cfg.gateway_port = p;
    }
    if let Some(p) = input.cdp_port {
        cfg.cdp_port = p;
    }
    if let Some(v) = input.stop_on_exit {
        cfg.stop_on_exit = v;
    }
    if let Some(v) = input.browser_bin {
        cfg.browser_bin = v;
    }
    if let Some(v) = input.node_bin {
        cfg.node_bin = v;
    }
    if let Some(v) = input.python_bin {
        cfg.python_bin = v;
    }
    if let Some(v) = input.ffmpeg_bin {
        cfg.ffmpeg_bin = v;
    }
    if let Some(v) = input.default_project_root {
        cfg.default_project_root = v;
    }
    if let Some(v) = input.ark_base_url {
        cfg.ark_base_url = v;
    }
    if let Some(v) = input.ark_audio_model {
        cfg.ark_audio_model = v;
    }
    if let Some(v) = input.ark_image_model {
        cfg.ark_image_model = v;
    }
    if let Some(v) = input.ark_image_enabled {
        cfg.ark_image_enabled = v;
    }
    save_config_to_dir(&dir, &cfg)
}

pub(crate) fn set_enabled_flag(app: &AppHandle, enabled: bool) -> Result<DoubaoMediaConfig, String> {
    let _g = lock_store();
    let dir = data_dir(app)?;
    let mut cfg = load_config_from_dir(&dir);
    cfg.enabled = enabled;
    save_config_to_dir(&dir, &cfg)
}

/// 解析 `.env.local` 为有序键值对。
pub(crate) fn parse_env_file(path: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return map;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let mut val = v.trim().to_string();
        if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            val = val[1..val.len() - 1].to_string();
        }
        map.insert(key.to_string(), val);
    }
    map
}

fn format_env_value(val: &str) -> String {
    if val.contains(' ') || val.contains('#') || val.contains('"') || val.contains('\'') {
        let escaped = val.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        val.to_string()
    }
}

pub(crate) fn write_env_file(path: &Path, map: &BTreeMap<String, String>) -> Result<(), String> {
    let mut lines = vec!["# 随心百宝 · 豆包媒体网关本地环境配置（自动同步，含敏感凭据，权限 0600）".to_string()];
    for (k, v) in map {
        if !v.trim().is_empty() {
            lines.push(format!("{k}={}", format_env_value(v.trim())));
        }
    }
    lines.push(String::new());
    write_atomic_private(path, &lines.join("\n"))
}

/// 将 `DoubaoMediaConfig` 中的公共项同步写入 `.env.local`，保留用户配置的敏感凭据。
pub(crate) fn sync_env_with_config(dir: &Path, cfg: &DoubaoMediaConfig) -> Result<(), String> {
    let env_path = env_path_in(dir);
    let mut map = parse_env_file(&env_path);
    map.insert("MEDIA_API_PORT".to_string(), cfg.gateway_port.to_string());
    map.insert("DOUBAO_CDP_PORT".to_string(), cfg.cdp_port.to_string());
    map.insert("ARK_BASE_URL".to_string(), cfg.ark_base_url.clone());
    map.insert("ARK_AUDIO_MODEL".to_string(), cfg.ark_audio_model.clone());
    map.insert("ARK_IMAGE_MODEL".to_string(), cfg.ark_image_model.clone());
    if cfg.ark_image_enabled {
        map.insert("ARK_IMAGE_ENABLED".to_string(), "1".to_string());
    } else {
        map.remove("ARK_IMAGE_ENABLED");
    }
    let set_opt = |m: &mut BTreeMap<String, String>, k: &str, v: &str| {
        if v.trim().is_empty() {
            m.remove(k);
        } else {
            m.insert(k.to_string(), v.trim().to_string());
        }
    };
    set_opt(&mut map, "DOUBAO_BROWSER_BIN", &cfg.browser_bin);
    set_opt(&mut map, "DOUBAO_PYTHON_BIN", &cfg.python_bin);
    set_opt(&mut map, "FFMPEG_BIN", &cfg.ffmpeg_bin);
    set_opt(&mut map, "DEFAULT_PROJECT_ROOT", &cfg.default_project_root);
    write_env_file(&env_path, &map)
}

pub(crate) fn read_voice_credentials_summary(dir: &Path) -> VoiceCredentialsSummary {
    let map = parse_env_file(&env_path_in(dir));
    let api_key = map
        .get("DOUBAO_VOICE_API_KEY")
        .or_else(|| map.get("OPENSPEECH_API_KEY"))
        .cloned()
        .unwrap_or_default();
    let app_id = map.get("OPENSPEECH_APP_ID").cloned().unwrap_or_default();
    let access_key = map.get("OPENSPEECH_ACCESS_KEY").cloned().unwrap_or_default();
    let has_api_key = !api_key.trim().is_empty();
    let has_app_id = !app_id.trim().is_empty();
    let has_access_key = !access_key.trim().is_empty();
    VoiceCredentialsSummary {
        has_voice_api_key: has_api_key,
        masked_voice_api_key: mask_secret(&api_key),
        has_app_id,
        masked_app_id: mask_secret(&app_id),
        has_access_key,
        masked_access_key: mask_secret(&access_key),
        configured: has_api_key || (has_app_id && has_access_key),
    }
}

pub(crate) fn update_credentials(
    app: &AppHandle,
    input: UpdateCredentialsInput,
) -> Result<(), String> {
    let _g = lock_store();
    let dir = data_dir(app)?;
    let env_path = env_path_in(&dir);
    let mut map = parse_env_file(&env_path);

    if let Some(v) = input.voice_api_key {
        let t = v.trim().to_string();
        if t.is_empty() {
            map.remove("DOUBAO_VOICE_API_KEY");
            map.remove("OPENSPEECH_API_KEY");
        } else {
            map.insert("DOUBAO_VOICE_API_KEY".to_string(), t);
        }
    }
    if let Some(v) = input.openspeech_app_id {
        let t = v.trim().to_string();
        if t.is_empty() {
            map.remove("OPENSPEECH_APP_ID");
        } else {
            map.insert("OPENSPEECH_APP_ID".to_string(), t);
        }
    }
    if let Some(v) = input.openspeech_access_key {
        let t = v.trim().to_string();
        if t.is_empty() {
            map.remove("OPENSPEECH_ACCESS_KEY");
        } else {
            map.insert("OPENSPEECH_ACCESS_KEY".to_string(), t);
        }
    }
    write_env_file(&env_path, &map)?;

    let mut cfg = load_config_from_dir(&dir);
    let mut cfg_changed = false;
    if let Some(v) = input.ark_base_url {
        cfg.ark_base_url = v;
        cfg_changed = true;
    }
    if let Some(v) = input.ark_audio_model {
        cfg.ark_audio_model = v;
        cfg_changed = true;
    }
    if let Some(v) = input.ark_image_model {
        cfg.ark_image_model = v;
        cfg_changed = true;
    }
    if let Some(v) = input.ark_image_enabled {
        cfg.ark_image_enabled = v;
        cfg_changed = true;
    }
    if cfg_changed {
        save_config_to_dir(&dir, &cfg)?;
    }
    Ok(())
}

/// 从用户显式指定的旧版 `DoubaoMediaGateway` 根目录或 `.tmp` 目录安全导入 Ark Key 与环境凭据（只读源目录）。
pub(crate) fn import_legacy_from_dir(
    target_dir: &Path,
    source_input: &Path,
) -> Result<LegacyImportResult, String> {
    let source_dir = if source_input.join(".tmp").is_dir() {
        source_input.join(".tmp")
    } else if source_input.is_dir() {
        source_input.to_path_buf()
    } else {
        return Err(format!("所选目录不存在：{}", source_input.display()));
    };

    let mut candidate_keys: Vec<(String, String)> = Vec::new();
    let legacy_keys_file = source_dir.join("ark_keys.json");
    if legacy_keys_file.is_file() {
        if let Ok(raw) = fs::read_to_string(&legacy_keys_file) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some(arr) = val.get("keys").and_then(|x| x.as_array()) {
                    for item in arr {
                        let api_key = item
                            .get("apiKey")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !api_key.is_empty() {
                            let label = item
                                .get("label")
                                .and_then(|x| x.as_str())
                                .unwrap_or("导入密钥")
                                .trim()
                                .to_string();
                            candidate_keys.push((label, api_key));
                        }
                    }
                }
            }
        }
    }

    let mut imported_env_fields = Vec::new();
    let legacy_env_file = source_dir.join(".env.local");
    if legacy_env_file.is_file() {
        let src_env = parse_env_file(&legacy_env_file);
        if let Some(k) = src_env.get("ARK_API_KEY") {
            if !k.trim().is_empty() {
                candidate_keys.push(("主密钥 (导入)".to_string(), k.trim().to_string()));
            }
        }
        if let Some(multi) = src_env.get("ARK_API_KEYS") {
            for part in multi.split([',', ';', '\n', '\r']) {
                let t = part.trim();
                if !t.is_empty() {
                    candidate_keys.push(("备用密钥 (导入)".to_string(), t.to_string()));
                }
            }
        }

        let dst_env_path = env_path_in(target_dir);
        let mut dst_env = parse_env_file(&dst_env_path);
        let mut cfg = load_config_from_dir(target_dir);
        for key in [
            "DOUBAO_VOICE_API_KEY",
            "OPENSPEECH_API_KEY",
            "OPENSPEECH_APP_ID",
            "OPENSPEECH_ACCESS_KEY",
        ] {
            if let Some(val) = src_env.get(key) {
                if !val.trim().is_empty() {
                    dst_env.insert(key.to_string(), val.trim().to_string());
                    imported_env_fields.push(key.to_string());
                }
            }
        }
        if let Some(v) = src_env.get("ARK_BASE_URL") {
            if !v.trim().is_empty() {
                cfg.ark_base_url = v.trim().to_string();
                imported_env_fields.push("ARK_BASE_URL".to_string());
            }
        }
        if let Some(v) = src_env.get("ARK_AUDIO_MODEL") {
            if !v.trim().is_empty() {
                cfg.ark_audio_model = v.trim().to_string();
                imported_env_fields.push("ARK_AUDIO_MODEL".to_string());
            }
        }
        if let Some(v) = src_env.get("ARK_IMAGE_MODEL") {
            if !v.trim().is_empty() {
                cfg.ark_image_model = v.trim().to_string();
                imported_env_fields.push("ARK_IMAGE_MODEL".to_string());
            }
        }
        write_env_file(&dst_env_path, &dst_env)?;
        save_config_to_dir(target_dir, &cfg)?;
    }

    // 合并写入目标 ark_keys.json（按 apiKey 去重）
    let dst_keys_path = ark_keys_path_in(target_dir);
    let mut pool: Value = fs::read_to_string(&dst_keys_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "version": 1, "strategy": "random", "rrCursor": 0, "keys": [] }));
    let keys_arr = pool
        .get_mut("keys")
        .and_then(|v| v.as_array_mut())
        .ok_or_else(|| "ark_keys.json 格式异常".to_string())?;

    let mut existing: std::collections::HashSet<String> = keys_arr
        .iter()
        .filter_map(|item| item.get("apiKey").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();

    let mut imported_keys = 0usize;
    let mut skipped_keys = 0usize;
    let now = chrono::Utc::now().to_rfc3339();
    for (label, api_key) in candidate_keys {
        if existing.contains(&api_key) {
            skipped_keys += 1;
            continue;
        }
        existing.insert(api_key.clone());
        let id = format!("ark_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        keys_arr.push(json!({
            "id": id,
            "label": if label.is_empty() { format!("导入密钥 #{}", keys_arr.len() + 1) } else { label },
            "apiKey": api_key,
            "enabled": true,
            "status": "healthy",
            "cooldownUntil": 0,
            "successCount": 0,
            "failCount": 0,
            "consecutiveFails": 0,
            "lastUsedAt": "",
            "lastError": "",
            "lastHttpStatus": 0,
            "createdAt": now,
        }));
        imported_keys += 1;
    }

    if imported_keys > 0 {
        let text = serde_json::to_string_pretty(&pool)
            .map_err(|e| format!("序列化密钥池失败：{e}"))?;
        write_atomic_private(&dst_keys_path, &text)?;
    }

    if imported_keys == 0 && skipped_keys == 0 && imported_env_fields.is_empty() {
        return Err(format!(
            "在 {} 中未发现 ark_keys.json 或 .env.local 可导入项",
            source_dir.display()
        ));
    }

    Ok(LegacyImportResult {
        imported_keys,
        skipped_keys,
        imported_env_fields,
        source_dir: source_dir.display().to_string(),
    })
}

pub(crate) fn append_boot_log_in(dir: &Path, message: &str) {
    let _ = ensure_private_dir(dir);
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let line = format!("[{ts}] {message}\n");
    let path = boot_log_path_in(dir);
    use std::io::Write;
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

pub(crate) fn read_worker_mode_in(dir: &Path) -> String {
    fs::read_to_string(worker_mode_path_in(dir))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "headless".to_string())
}

pub(crate) fn write_worker_mode_in(dir: &Path, mode: &str) {
    let _ = write_atomic_private(&worker_mode_path_in(dir), mode);
}

pub(crate) fn read_request_logs(dir: &Path, limit: usize) -> Vec<LogEntry> {
    let Ok(raw) = fs::read_to_string(api_log_path_in(dir)) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for line in raw.lines().rev().take(limit) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            let ts = val
                .get("ts")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let event = val
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("info");
            let level = match event {
                "error" | "unhandledRejection" | "uncaughtException" => "error",
                "warn" => "warn",
                "image_ok" | "continue_ok" | "audio_ok" | "speech_ok" | "media_api_ready" => "success",
                _ => "info",
            };
            let message = match event {
                "media_api_ready" => format!(
                    "本地网关已就绪（{}）",
                    val.get("url").and_then(|v| v.as_str()).unwrap_or("")
                ),
                "image_ok" => format!(
                    "生图成功 · {} · {:.1}s{}",
                    val.get("model").and_then(|v| v.as_str()).unwrap_or("seedream-5-5"),
                    val.get("seconds").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    if val.get("hasAlpha").and_then(|v| v.as_bool()).unwrap_or(false) {
                        " · 透明通道"
                    } else {
                        ""
                    }
                ),
                "continue_ok" => format!(
                    "会话续接完成 · #{} · {:.1}s",
                    val.get("conversationId").and_then(|v| v.as_str()).unwrap_or("-"),
                    val.get("seconds").and_then(|v| v.as_f64()).unwrap_or(0.0)
                ),
                "audio_ok" => format!(
                    "音频生成成功 · {} · {:.1}s",
                    val.get("provider").and_then(|v| v.as_str()).unwrap_or(""),
                    val.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0)
                ),
                "speech_ok" => format!(
                    "语音合成成功 · {} ({}) · {:.1}s",
                    val.get("voice").and_then(|v| v.as_str()).unwrap_or(""),
                    val.get("provider").and_then(|v| v.as_str()).unwrap_or(""),
                    val.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0)
                ),
                _ => val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .map(|s| format!("[{event}] {s}"))
                    .unwrap_or_else(|| trimmed.to_string()),
            };
            rows.push(LogEntry {
                ts,
                level: level.to_string(),
                source: "gateway".to_string(),
                message,
                detail: Some(val),
            });
        } else {
            rows.push(LogEntry {
                ts: String::new(),
                level: "info".to_string(),
                source: "gateway".to_string(),
                message: trimmed.to_string(),
                detail: None,
            });
        }
    }
    rows
}

pub(crate) fn read_boot_logs(dir: &Path, limit: usize) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(boot_log_path_in(dir)) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = raw
        .lines()
        .map(|s| s.trim_end().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if lines.len() > limit {
        lines.drain(0..lines.len() - limit);
    }
    lines.reverse();
    lines
}
