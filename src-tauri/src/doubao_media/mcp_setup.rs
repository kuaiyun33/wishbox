//! 主流 AI 客户端 MCP 一键检测、首次自动备份、原子写入与卸载（macOS 路径适配）。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::models::McpClientStatus;
use super::store::write_atomic_private;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigFormat {
    /// JSON `{ "mcpServers": { "<name>": { command, args, env } } }`
    JsonMcpServers,
    /// VS Code JSON `{ "servers": { "<name>": { type: "stdio", command, args, env } } }`
    JsonVsCodeServers,
    /// Codex TOML `[mcp_servers.<name>]`
    TomlCodex,
}

#[derive(Debug, Clone)]
struct McpClientSpec {
    id: &'static str,
    name: &'static str,
    server_name: &'static str,
    path: PathBuf,
    format: ConfigFormat,
}

fn client_specs_for_home(home: &Path) -> Vec<McpClientSpec> {
    vec![
        McpClientSpec {
            id: "antigravity",
            name: "Antigravity",
            server_name: "doubao-media",
            path: home.join(".gemini/config/mcp_config.json"),
            format: ConfigFormat::JsonMcpServers,
        },
        McpClientSpec {
            id: "codex",
            name: "Codex",
            server_name: "doubao_media",
            path: home.join(".codex/config.toml"),
            format: ConfigFormat::TomlCodex,
        },
        McpClientSpec {
            id: "claude_code",
            name: "Claude Code",
            server_name: "doubao-media",
            path: home.join(".claude.json"),
            format: ConfigFormat::JsonMcpServers,
        },
        McpClientSpec {
            id: "claude_desktop",
            name: "Claude Desktop",
            server_name: "doubao-media",
            path: home.join("Library/Application Support/Claude/claude_desktop_config.json"),
            format: ConfigFormat::JsonMcpServers,
        },
        McpClientSpec {
            id: "cursor",
            name: "Cursor",
            server_name: "doubao-media",
            path: home.join(".cursor/mcp.json"),
            format: ConfigFormat::JsonMcpServers,
        },
        McpClientSpec {
            id: "vscode",
            name: "VS Code",
            server_name: "doubao-media",
            path: home.join("Library/Application Support/Code/User/mcp.json"),
            format: ConfigFormat::JsonVsCodeServers,
        },
    ]
}

fn backup_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("mcp-config");
    path.with_file_name(format!("{name}.wishbox.backup"))
}

/// 仅首次留存备份，绝不覆盖原始备份文件。
fn backup_once(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let bak = backup_path_for(path);
    if bak.exists() {
        return Ok(());
    }
    fs::copy(path, &bak).map_err(|e| format!("备份原配置文件失败（{}）：{e}", bak.display()))?;
    Ok(())
}

fn inspect_spec(spec: &McpClientSpec, current_script: &str) -> McpClientStatus {
    let exists = spec.path.is_file();
    let has_backup = backup_path_for(&spec.path).is_file();
    let mut installed = false;
    let mut points_to_current = false;

    if exists {
        if let Ok(raw) = fs::read_to_string(&spec.path) {
            match spec.format {
                ConfigFormat::JsonMcpServers | ConfigFormat::JsonVsCodeServers => {
                    let root_key = if spec.format == ConfigFormat::JsonVsCodeServers {
                        "servers"
                    } else {
                        "mcpServers"
                    };
                    if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                        if let Some(entry) = val
                            .get(root_key)
                            .and_then(|m| m.get(spec.server_name))
                        {
                            installed = true;
                            if let Some(args) = entry.get("args").and_then(|a| a.as_array()) {
                                points_to_current = args
                                    .iter()
                                    .filter_map(|x| x.as_str())
                                    .any(|s| s == current_script);
                            }
                        }
                    }
                }
                ConfigFormat::TomlCodex => {
                    if let Ok(doc) = raw.parse::<toml_edit::DocumentMut>() {
                        if let Some(entry) = doc
                            .get("mcp_servers")
                            .and_then(|t| t.as_table())
                            .and_then(|t| t.get(spec.server_name))
                            .and_then(|t| t.as_table())
                        {
                            installed = true;
                            if let Some(args) = entry.get("args").and_then(|a| a.as_array()) {
                                points_to_current = args
                                    .iter()
                                    .filter_map(|x| x.as_str())
                                    .any(|s| s == current_script);
                            }
                        }
                    }
                }
            }
        }
    }

    McpClientStatus {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        server_name: spec.server_name.to_string(),
        config_path: spec.path.display().to_string(),
        config_exists: exists,
        installed,
        points_to_current,
        has_backup,
    }
}

pub(crate) fn list_mcp_clients(current_script: &str) -> Vec<McpClientStatus> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    list_mcp_clients_in(&home, current_script)
}

pub(crate) fn list_mcp_clients_in(home: &Path, current_script: &str) -> Vec<McpClientStatus> {
    client_specs_for_home(home)
        .iter()
        .map(|s| inspect_spec(s, current_script))
        .collect()
}

pub(crate) fn install_mcp_client(
    client_id: &str,
    node_bin: &str,
    mcp_script: &str,
    data_dir: &str,
) -> Result<McpClientStatus, String> {
    let home = dirs::home_dir().ok_or_else(|| "无法解析用户主目录".to_string())?;
    install_mcp_client_in(&home, client_id, node_bin, mcp_script, data_dir)
}

pub(crate) fn install_mcp_client_in(
    home: &Path,
    client_id: &str,
    node_bin: &str,
    mcp_script: &str,
    data_dir: &str,
) -> Result<McpClientStatus, String> {
    let specs = client_specs_for_home(home);
    let spec = specs
        .iter()
        .find(|s| s.id == client_id)
        .ok_or_else(|| format!("不支持的 MCP 客户端：{client_id}"))?;

    if node_bin.trim().is_empty() {
        return Err("未检测到可用的 Node.js，请先在配置中指定 Node 路径".to_string());
    }
    if mcp_script.trim().is_empty() {
        return Err("MCP 引擎脚本路径为空".to_string());
    }

    if let Some(parent) = spec.path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建配置目录失败（{}）：{e}", parent.display()))?;
    }
    backup_once(&spec.path)?;

    match spec.format {
        ConfigFormat::JsonMcpServers | ConfigFormat::JsonVsCodeServers => {
            let root_key = if spec.format == ConfigFormat::JsonVsCodeServers {
                "servers"
            } else {
                "mcpServers"
            };
            let mut root = if spec.path.is_file() {
                let raw = fs::read_to_string(&spec.path)
                    .map_err(|e| format!("读取配置失败（{}）：{e}", spec.path.display()))?;
                if raw.trim().is_empty() {
                    json!({})
                } else {
                    serde_json::from_str::<Value>(&raw)
                        .map_err(|e| format!("现有 JSON 配置解析失败，为避免损坏已取消写入：{e}"))?
                }
            } else {
                json!({})
            };
            let obj = root
                .as_object_mut()
                .ok_or_else(|| "配置文件根节点不是 JSON 对象".to_string())?;
            if !obj.get(root_key).map(|v| v.is_object()).unwrap_or(false) {
                obj.insert(root_key.to_string(), Value::Object(Map::new()));
            }
            let servers = obj
                .get_mut(root_key)
                .and_then(|v| v.as_object_mut())
                .ok_or_else(|| "无法访问 MCP 服务器节点".to_string())?;

            let entry = if spec.format == ConfigFormat::JsonVsCodeServers {
                json!({
                    "type": "stdio",
                    "command": node_bin,
                    "args": [mcp_script],
                    "env": {
                        "DOUBAO_MEDIA_DATA_DIR": data_dir
                    }
                })
            } else {
                json!({
                    "command": node_bin,
                    "args": [mcp_script],
                    "env": {
                        "DOUBAO_MEDIA_DATA_DIR": data_dir
                    }
                })
            };
            servers.insert(spec.server_name.to_string(), entry);
            let out = serde_json::to_string_pretty(&root)
                .map_err(|e| format!("序列化 JSON 失败：{e}"))?;
            write_atomic_private(&spec.path, &format!("{out}\n"))?;
        }
        ConfigFormat::TomlCodex => {
            let mut doc = if spec.path.is_file() {
                let raw = fs::read_to_string(&spec.path)
                    .map_err(|e| format!("读取 Codex 配置失败：{e}"))?;
                raw.parse::<toml_edit::DocumentMut>()
                    .map_err(|e| format!("解析 Codex config.toml 失败，已取消写入：{e}"))?
            } else {
                toml_edit::DocumentMut::new()
            };
            if !doc.contains_key("mcp_servers") {
                doc["mcp_servers"] = toml_edit::Item::Table(toml_edit::Table::new());
            }
            let mut server_tbl = toml_edit::Table::new();
            server_tbl["command"] = toml_edit::value(node_bin);
            let mut args_arr = toml_edit::Array::new();
            args_arr.push(mcp_script);
            server_tbl["args"] = toml_edit::value(args_arr);
            let mut env_tbl = toml_edit::InlineTable::new();
            env_tbl.insert("DOUBAO_MEDIA_DATA_DIR", data_dir.into());
            server_tbl["env"] = toml_edit::value(env_tbl);

            if let Some(mcp_tbl) = doc["mcp_servers"].as_table_mut() {
                mcp_tbl.insert(spec.server_name, toml_edit::Item::Table(server_tbl));
            }
            write_atomic_private(&spec.path, &doc.to_string())?;
        }
    }

    Ok(inspect_spec(spec, mcp_script))
}

pub(crate) fn uninstall_mcp_client(
    client_id: &str,
    current_script: &str,
) -> Result<McpClientStatus, String> {
    let home = dirs::home_dir().ok_or_else(|| "无法解析用户主目录".to_string())?;
    uninstall_mcp_client_in(&home, client_id, current_script)
}

pub(crate) fn uninstall_mcp_client_in(
    home: &Path,
    client_id: &str,
    current_script: &str,
) -> Result<McpClientStatus, String> {
    let specs = client_specs_for_home(home);
    let spec = specs
        .iter()
        .find(|s| s.id == client_id)
        .ok_or_else(|| format!("不支持的 MCP 客户端：{client_id}"))?;

    if !spec.path.is_file() {
        return Ok(inspect_spec(spec, current_script));
    }
    backup_once(&spec.path)?;

    match spec.format {
        ConfigFormat::JsonMcpServers | ConfigFormat::JsonVsCodeServers => {
            let root_key = if spec.format == ConfigFormat::JsonVsCodeServers {
                "servers"
            } else {
                "mcpServers"
            };
            let raw = fs::read_to_string(&spec.path)
                .map_err(|e| format!("读取配置失败：{e}"))?;
            let mut root = serde_json::from_str::<Value>(&raw)
                .map_err(|e| format!("现有 JSON 解析失败：{e}"))?;
            if let Some(servers) = root.get_mut(root_key).and_then(|v| v.as_object_mut()) {
                servers.remove(spec.server_name);
            }
            let out = serde_json::to_string_pretty(&root)
                .map_err(|e| format!("序列化 JSON 失败：{e}"))?;
            write_atomic_private(&spec.path, &format!("{out}\n"))?;
        }
        ConfigFormat::TomlCodex => {
            let raw = fs::read_to_string(&spec.path)
                .map_err(|e| format!("读取 Codex 配置失败：{e}"))?;
            let mut doc = raw
                .parse::<toml_edit::DocumentMut>()
                .map_err(|e| format!("解析 Codex config.toml 失败：{e}"))?;
            if let Some(mcp_tbl) = doc.get_mut("mcp_servers").and_then(|v| v.as_table_mut()) {
                mcp_tbl.remove(spec.server_name);
            }
            write_atomic_private(&spec.path, &doc.to_string())?;
        }
    }

    Ok(inspect_spec(spec, current_script))
}
