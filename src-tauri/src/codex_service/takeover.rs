//! 本机 Codex 配置接管/恢复 与 Claude Code settings.json 一键配置。

use super::gateway::service_base_url;
use super::model_catalog;
use super::models::*;
use super::protocol::build_codex_model_catalog;
use super::store::load_collection;
use crate::accounts::{
    AccountProfile, codex_sessions, display_err, load_store, mutate_store, push_event,
    resolve_codex_home, write_private_file_atomic,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::AppHandle;
use toml_edit::DocumentMut;

const CONFIG_BACKUP_NAME: &str = "config.toml.wishbox-codex-service.backup";
const AUTH_BACKUP_NAME: &str = "auth.json.wishbox-codex-service.backup";
const CLAUDE_BACKUP_NAME: &str = "settings.json.wishbox-codex-service.backup";
const MODEL_CATALOG_PREFIX: &str = "wishbox-codex-service-models-";
const MODEL_CATALOG_KEY: &str = "model_catalog_json";
static CODEX_TAKEOVER_LOCK: Mutex<()> = Mutex::new(());

/// 检查本机 `~/.codex` 当前是否已接管到 Wishbox Codex 服务。
pub(crate) fn inspect_codex_attachment(
    app: &AppHandle,
    collection: &CodexServiceCollection,
) -> ProfileAttachmentState {
    let store = load_store(app).ok();
    let codex_home = resolve_codex_home(app, store.and_then(|s| s.settings.codex_home))
        .unwrap_or_else(|_| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".codex")
        });
    let expected_base_url = service_base_url(collection);
    let config_path = codex_home.join("config.toml");
    let auth_path = codex_home.join("auth.json");
    let has_backup = codex_home.join(CONFIG_BACKUP_NAME).exists()
        || codex_home.join(AUTH_BACKUP_NAME).exists();

    let mut state = ProfileAttachmentState {
        codex_home: codex_home.to_string_lossy().to_string(),
        attached: false,
        config_attached: false,
        auth_attached: false,
        model_provider: None,
        base_url: None,
        expected_base_url: expected_base_url.clone(),
        has_backup,
        diagnostics: Vec::new(),
    };

    match fs::read_to_string(&config_path) {
        Ok(raw) => match raw.parse::<toml_edit::DocumentMut>() {
            Ok(doc) => {
                let provider_id = doc
                    .get("model_provider")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                state.model_provider = provider_id.clone();
                if let Some(pid) = provider_id {
                    if let Some(provider) = doc
                        .get("model_providers")
                        .and_then(|table| table.get(&pid))
                    {
                        let base_url = provider
                            .get("base_url")
                            .and_then(|v| v.as_str())
                            .map(ToString::to_string);
                        state.base_url = base_url.clone();
                        let marked = provider
                            .get(SERVICE_PROVIDER_MARKER)
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                            || pid == SERVICE_PROVIDER_ID;
                        let url_matches = base_url.as_deref() == Some(expected_base_url.as_str());
                        state.config_attached = marked && url_matches;
                        if !marked {
                            state
                                .diagnostics
                                .push("config.toml 当前未指向 Wishbox Codex 服务".to_string());
                        } else if !url_matches {
                            state
                                .diagnostics
                                .push("config.toml 中的服务地址与当前端口或主机不一致".to_string());
                        }
                    } else {
                        state
                            .diagnostics
                            .push(format!("未找到 provider「{pid}」配置块"));
                    }
                } else {
                    state
                        .diagnostics
                        .push("config.toml 尚未配置 model_provider".to_string());
                }
            }
            Err(err) => state.diagnostics.push(format!("config.toml 解析失败：{err}")),
        },
        Err(_) => state
            .diagnostics
            .push("未找到 ~/.codex/config.toml（首次应用时会自动创建）".to_string()),
    }

    if let Ok(auth_raw) = fs::read_to_string(&auth_path)
        && let Ok(auth_val) = serde_json::from_str::<Value>(&auth_raw)
    {
        let api_key = auth_val.get("OPENAI_API_KEY").and_then(Value::as_str);
        state.auth_attached = api_key.is_some_and(|k| collection.api_keys.iter().any(|item| item.key == k));
    }
    if !state.auth_attached {
        state
            .diagnostics
            .push("auth.json 未使用当前 Codex 服务密钥".to_string());
    }

    state.attached = state.config_attached && state.auth_attached;
    if state.attached && state.diagnostics.is_empty() {
        state
            .diagnostics
            .push("本机 Codex 配置已接管至本地 Codex 服务".to_string());
    }
    state
}

fn backup_once(src: &Path, backup: &Path) -> Result<(), String> {
    if backup.exists() {
        return Ok(());
    }
    if src.exists() {
        fs::copy(src, backup).map_err(|e| format!("备份原配置失败：{e}"))?;
    }
    Ok(())
}

/// 识别 Wishbox 按 Key 生成的目录引用，避免覆盖用户自定义的目录。
fn is_managed_catalog(codex_home: &Path, path: &str) -> bool {
    let path = Path::new(path);
    path.parent() == Some(codex_home)
        && path.file_name().and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(MODEL_CATALOG_PREFIX)?.strip_suffix(".json"))
            .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// 各 Key 使用独立的模型目录，切换 Key 失败时旧配置仍能载入原目录。
fn update_managed_catalog(
    app: &AppHandle,
    doc: &mut DocumentMut,
    codex_home: &Path,
    collection: &CodexServiceCollection,
    profiles: &[AccountProfile],
    key: &ServiceApiKey,
) -> Result<bool, String> {
    let reference = doc.get(MODEL_CATALOG_KEY);
    if reference.is_some_and(|value| {
        !value.as_str().is_some_and(|path| is_managed_catalog(codex_home, path))
    }) {
        return Ok(false);
    }
    let hash = format!("{:x}", Sha256::digest(key.id.as_bytes()));
    let catalog_path = codex_home.join(format!("{MODEL_CATALOG_PREFIX}{hash}.json"));
    let path = catalog_path.to_str().ok_or("Codex 模型目录路径无效")?;

    let models = build_codex_model_catalog(collection, profiles, &model_catalog::read(app), key);
    let bytes = serde_json::to_vec(&models).map_err(display_err)?;
    if fs::read(&catalog_path).ok().as_deref() != Some(bytes.as_slice()) {
        write_private_file_atomic(&catalog_path, &bytes)
            .map_err(|err| format!("保存 Codex 客户端模型目录失败：{err}"))?;
    }
    if reference.and_then(|value| value.as_str()) != Some(path) {
        doc[MODEL_CATALOG_KEY] = toml_edit::value(path);
        return Ok(true);
    }
    Ok(false)
}

/// 刷新已接管的客户端目录，并为此前接管的配置自动添加目录引用。
pub(super) fn sync_attached_model_catalog(app: &AppHandle) -> Result<(), String> {
    let _guard = CODEX_TAKEOVER_LOCK.lock().map_err(display_err)?;
    let store = load_store(app)?;
    let codex_home = resolve_codex_home(app, store.settings.codex_home)?;
    let config_path = codex_home.join("config.toml");
    let raw = match fs::read_to_string(&config_path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(display_err(err)),
    };
    let mut doc: DocumentMut = raw.parse().map_err(display_err)?;
    if doc.get("model_provider").and_then(|v| v.as_str()) != Some(SERVICE_PROVIDER_ID) {
        return Ok(());
    }
    let collection = load_collection(app)?;
    let token = doc
        .get("model_providers")
        .and_then(|providers| providers.get(SERVICE_PROVIDER_ID))
        .and_then(|provider| provider.get("experimental_bearer_token"))
        .and_then(|value| value.as_str());
    let Some(key) = collection.api_keys.iter().find(|key| Some(key.key.as_str()) == token)
    else {
        return Ok(());
    };
    if update_managed_catalog(app, &mut doc, &codex_home, &collection, &store.profiles, key)? {
        write_private_file_atomic(&config_path, doc.to_string().as_bytes())
            .map_err(|err| format!("添加 Codex 模型目录引用失败：{err}"))?;
    }
    Ok(())
}

/// 将本机 `~/.codex/config.toml` 和 `auth.json` 接管到 Wishbox Codex 服务。
pub(crate) fn apply_codex_takeover(
    app: &AppHandle,
    collection: &CodexServiceCollection,
    key_id: Option<&str>,
) -> Result<ProfileAttachmentState, String> {
    let _guard = CODEX_TAKEOVER_LOCK.lock().map_err(display_err)?;
    let chosen_key = key_id
        .and_then(|id| collection.api_keys.iter().find(|k| k.id == id && k.enabled))
        .or_else(|| collection.api_keys.iter().find(|k| k.enabled))
        .ok_or_else(|| "没有可用的 API Key，请先启用至少一个客户端 Key".to_string())?;

    let store = load_store(app)?;
    let codex_home = resolve_codex_home(app, store.settings.codex_home.clone())?;
    fs::create_dir_all(&codex_home).map_err(display_err)?;

    let config_path = codex_home.join("config.toml");
    let config_backup = codex_home.join(CONFIG_BACKUP_NAME);
    let auth_path = codex_home.join("auth.json");
    let auth_backup = codex_home.join(AUTH_BACKUP_NAME);

    let current_toml = fs::read_to_string(&config_path).unwrap_or_default();
    let mut doc = if current_toml.trim().is_empty() {
        toml_edit::DocumentMut::new()
    } else {
        current_toml
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("解析 config.toml 失败：{e}"))?
    };

    // 仅在尚未指向自身服务时保留原始备份，避免覆盖用户原有配置备份
    let already_self = doc
        .get("model_provider")
        .and_then(|v| v.as_str())
        .is_some_and(|pid| pid == SERVICE_PROVIDER_ID);
    if !already_self {
        backup_once(&config_path, &config_backup)?;
        backup_once(&auth_path, &auth_backup)?;
    }

    doc["model_provider"] = toml_edit::value(SERVICE_PROVIDER_ID);
    if !doc.as_table().contains_key("model_providers") || !doc["model_providers"].is_table() {
        doc["model_providers"] = toml_edit::table();
    }
    doc["model_providers"][SERVICE_PROVIDER_ID] = toml_edit::Item::Table(toml_edit::Table::new());
    let provider = doc["model_providers"][SERVICE_PROVIDER_ID]
        .as_table_mut()
        .ok_or_else(|| "无法写入 Codex 服务 provider 配置".to_string())?;
    provider["name"] = toml_edit::value("Wishbox Codex Service");
    provider["base_url"] = toml_edit::value(service_base_url(collection));
    provider["wire_api"] = toml_edit::value("responses");
    provider["experimental_bearer_token"] = toml_edit::value(chosen_key.key.clone());
    provider["requires_openai_auth"] = toml_edit::value(false);
    // 建连与首包前重试主要由 Wishbox 网关内部完成，保留 1 次请求级兜底；
    // 若 HTTP 200 SSE 已吐出部分内容后上游断流，网关无法替客户端重放半截轮次，开启流重试让 Codex 自动无感续试。
    provider["request_max_retries"] = toml_edit::value(1);
    provider["stream_max_retries"] = toml_edit::value(4);
    provider["stream_idle_timeout_ms"] = toml_edit::value(600_000);
    provider["supports_websockets"] = toml_edit::value(false);
    provider[SERVICE_PROVIDER_MARKER] = toml_edit::value(true);

    update_managed_catalog(app, &mut doc, &codex_home, collection, &store.profiles, chosen_key)?;

    let auth_payload = serde_json::to_vec_pretty(&json!({
        "auth_mode": "apikey",
        "OPENAI_API_KEY": chosen_key.key
    }))
    .map_err(display_err)?;

    let prior_auth = match fs::read(&auth_path) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(display_err(err)),
    };
    write_private_file_atomic(&auth_path, &auth_payload).map_err(display_err)?;
    if let Err(err) = write_private_file_atomic(&config_path, doc.to_string().as_bytes()) {
        let rollback = match prior_auth {
            Some(bytes) => write_private_file_atomic(&auth_path, &bytes),
            None => fs::remove_file(&auth_path),
        };
        return Err(match rollback {
            Ok(()) => format!("保存 config.toml 失败：{err}"),
            Err(rollback_err) => format!("保存 config.toml 失败：{err}，恢复 auth.json 失败：{rollback_err}"),
        });
    }

    let _ = codex_sessions::repair_session_visibility(&codex_home, SERVICE_PROVIDER_ID);
    let _ = mutate_store(app, |s| {
        push_event(s, "info", "已将本机 Codex 配置接管至 Wishbox Codex 服务");
        Ok(())
    });

    Ok(inspect_codex_attachment(app, collection))
}

/// 恢复接管前的本机 `~/.codex` 配置。
pub(crate) fn restore_codex_takeover(
    app: &AppHandle,
    collection: &CodexServiceCollection,
) -> Result<ProfileAttachmentState, String> {
    let _guard = CODEX_TAKEOVER_LOCK.lock().map_err(display_err)?;
    let store = load_store(app)?;
    let codex_home = resolve_codex_home(app, store.settings.codex_home.clone())?;
    let config_path = codex_home.join("config.toml");
    let config_backup = codex_home.join(CONFIG_BACKUP_NAME);
    let auth_path = codex_home.join("auth.json");
    let auth_backup = codex_home.join(AUTH_BACKUP_NAME);

    if auth_backup.exists() {
        fs::copy(&auth_backup, &auth_path).map_err(|e| format!("恢复 auth.json 失败：{e}"))?;
        let _ = fs::remove_file(&auth_backup);
    }
    if config_backup.exists() {
        fs::copy(&config_backup, &config_path).map_err(|e| format!("恢复 config.toml 失败：{e}"))?;
        let _ = fs::remove_file(&config_backup);
    } else if config_path.exists() {
        // 没有备份时，只清理 Wishbox 写入的配置引用。
        if let Ok(raw) = fs::read_to_string(&config_path)
            && let Ok(mut doc) = raw.parse::<toml_edit::DocumentMut>()
        {
            if doc.get("model_provider").and_then(|v| v.as_str()) == Some(SERVICE_PROVIDER_ID) {
                doc.remove("model_provider");
                if doc.get(MODEL_CATALOG_KEY).and_then(|v| v.as_str())
                    .is_some_and(|path| is_managed_catalog(&codex_home, path))
                {
                    doc.remove(MODEL_CATALOG_KEY);
                }
                write_private_file_atomic(&config_path, doc.to_string().as_bytes())
                    .map_err(display_err)?;
            }
        }
    }

    let _ = mutate_store(app, |s| {
        push_event(s, "info", "已恢复接管前的本机 Codex 配置");
        Ok(())
    });

    Ok(inspect_codex_attachment(app, collection))
}

// ───────────────────────────── Claude Code 配置接管 ─────────────────────────────

fn claude_settings_path() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "无法定位用户主目录".to_string())?;
    Ok(home.join(".claude").join("settings.json"))
}

pub(crate) fn preview_claude_code_settings(
    collection: &CodexServiceCollection,
    key_id: Option<&str>,
) -> Result<ClaudeCodeSettingsPreview, String> {
    let chosen_key = key_id
        .and_then(|id| collection.api_keys.iter().find(|k| k.id == id && k.enabled))
        .or_else(|| collection.api_keys.iter().find(|k| k.enabled))
        .ok_or_else(|| "没有可用的 API Key".to_string())?;

    let path = claude_settings_path()?;
    let backup = path.with_file_name(CLAUDE_BACKUP_NAME);
    let base_url = format!(
        "http://{}:{}",
        collection.client_base_url_host.as_str(),
        collection.port
    );

    let mut applied = false;
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
    {
        let current_url = val.pointer("/env/ANTHROPIC_BASE_URL").and_then(Value::as_str);
        let current_tok = val
            .pointer("/env/ANTHROPIC_AUTH_TOKEN")
            .or_else(|| val.pointer("/env/ANTHROPIC_API_KEY"))
            .and_then(Value::as_str);
        applied = current_url == Some(base_url.as_str())
            && current_tok.is_some_and(|t| collection.api_keys.iter().any(|k| k.key == t));
    }

    let mut changes = HashMap::new();
    changes.insert("ANTHROPIC_BASE_URL".to_string(), base_url.clone());
    changes.insert(
        "ANTHROPIC_AUTH_TOKEN".to_string(),
        format!("{}••••••••", &chosen_key.key[..chosen_key.key.len().min(10)]),
    );

    Ok(ClaudeCodeSettingsPreview {
        path: path.to_string_lossy().to_string(),
        applied,
        has_backup: backup.exists(),
        base_url,
        api_key_label: chosen_key.label.clone(),
        changes,
    })
}

pub(crate) fn apply_claude_code_settings(
    collection: &CodexServiceCollection,
    key_id: Option<&str>,
) -> Result<ClaudeCodeSettingsPreview, String> {
    let chosen_key = key_id
        .and_then(|id| collection.api_keys.iter().find(|k| k.id == id && k.enabled))
        .or_else(|| collection.api_keys.iter().find(|k| k.enabled))
        .ok_or_else(|| "没有可用的 API Key".to_string())?;

    let path = claude_settings_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(display_err)?;
    }
    let backup = path.with_file_name(CLAUDE_BACKUP_NAME);
    backup_once(&path, &backup)?;

    let mut root: Value = if path.exists() {
        let raw = fs::read_to_string(&path).unwrap_or_else(|_| "{}".to_string());
        serde_json::from_str(&raw).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };
    if !root.is_object() {
        root = json!({});
    }
    let obj = root.as_object_mut().expect("root is object");
    let env_val = obj.entry("env").or_insert_with(|| Value::Object(Map::new()));
    if !env_val.is_object() {
        *env_val = Value::Object(Map::new());
    }
    let env_map = env_val.as_object_mut().expect("env is object");
    let base_url = format!(
        "http://{}:{}",
        collection.client_base_url_host.as_str(),
        collection.port
    );
    env_map.insert("ANTHROPIC_BASE_URL".into(), Value::String(base_url));
    env_map.insert("ANTHROPIC_AUTH_TOKEN".into(), Value::String(chosen_key.key.clone()));

    let bytes = serde_json::to_vec_pretty(&root).map_err(display_err)?;
    fs::write(&path, bytes).map_err(|e| format!("写入 Claude Code 设置失败：{e}"))?;

    preview_claude_code_settings(collection, Some(&chosen_key.id))
}

pub(crate) fn restore_claude_code_settings(
    collection: &CodexServiceCollection,
) -> Result<ClaudeCodeSettingsPreview, String> {
    let path = claude_settings_path()?;
    let backup = path.with_file_name(CLAUDE_BACKUP_NAME);
    if backup.exists() {
        fs::copy(&backup, &path).map_err(|e| format!("恢复 Claude Code 设置失败：{e}"))?;
        let _ = fs::remove_file(&backup);
    } else if path.exists()
        && let Ok(raw) = fs::read_to_string(&path)
        && let Ok(mut val) = serde_json::from_str::<Value>(&raw)
        && let Some(env) = val.get_mut("env").and_then(Value::as_object_mut)
    {
        env.remove("ANTHROPIC_BASE_URL");
        env.remove("ANTHROPIC_AUTH_TOKEN");
        let _ = fs::write(&path, serde_json::to_vec_pretty(&val).unwrap_or_default());
    }
    preview_claude_code_settings(collection, None)
}
