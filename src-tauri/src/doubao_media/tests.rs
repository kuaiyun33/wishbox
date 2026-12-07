//! 豆包媒体网关单元测试：配置归一化、.env.local 原子读写、旧目录导入与 6 大 MCP 客户端备份/安装/卸载。

use std::fs;
use tempfile::TempDir;

use super::mcp_setup::{install_mcp_client_in, list_mcp_clients_in, uninstall_mcp_client_in};
use super::models::DoubaoMediaConfig;
use super::runtime::read_ark_pool_state_fast;
use super::store::{
    import_legacy_from_dir, load_config_from_dir, mask_secret, normalize_config, parse_env_file,
    read_voice_credentials_summary, save_config_to_dir,
};

#[test]
fn config_normalize_clamps_ports_and_deduplicates_cdp() {
    let cfg = DoubaoMediaConfig {
        gateway_port: 80,
        cdp_port: 27613,
        ark_base_url: "  https://ark.example.com/v3/// ".to_string(),
        ..Default::default()
    };
    let norm = normalize_config(cfg);
    assert_eq!(norm.gateway_port, 27613);
    assert_eq!(norm.cdp_port, 9226);
    assert_eq!(norm.ark_base_url, "https://ark.example.com/v3");
}

#[test]
fn save_config_syncs_env_and_preserves_voice_secrets() {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();
    fs::write(
        dir.join(".env.local"),
        "DOUBAO_VOICE_API_KEY=voice_secret_1234567890\nOPENSPEECH_APP_ID=app_99999999999\n",
    )
    .expect("write env");

    let cfg = DoubaoMediaConfig {
        gateway_port: 8899,
        cdp_port: 9333,
        ark_image_enabled: true,
        ..Default::default()
    };
    save_config_to_dir(dir, &cfg).expect("save config");

    let loaded = load_config_from_dir(dir);
    assert_eq!(loaded.gateway_port, 8899);
    assert_eq!(loaded.cdp_port, 9333);
    assert!(loaded.ark_image_enabled);

    let env_map = parse_env_file(&dir.join(".env.local"));
    assert_eq!(env_map.get("MEDIA_API_PORT").map(String::as_str), Some("8899"));
    assert_eq!(env_map.get("DOUBAO_CDP_PORT").map(String::as_str), Some("9333"));
    assert_eq!(env_map.get("ARK_IMAGE_ENABLED").map(String::as_str), Some("1"));
    assert_eq!(
        env_map.get("DOUBAO_VOICE_API_KEY").map(String::as_str),
        Some("voice_secret_1234567890")
    );

    let summary = read_voice_credentials_summary(dir);
    assert!(summary.configured);
    assert!(summary.has_voice_api_key);
    assert!(summary.masked_voice_api_key.contains("****"));
    assert_eq!(mask_secret("short"), "****");
}

#[test]
fn legacy_import_merges_keys_without_duplication() {
    let tmp = TempDir::new().expect("tempdir");
    let src_root = tmp.path().join("legacy");
    let src_tmp = src_root.join(".tmp");
    let dst_dir = tmp.path().join("target");
    fs::create_dir_all(&src_tmp).expect("mkdir src");
    fs::create_dir_all(&dst_dir).expect("mkdir dst");

    fs::write(
        src_tmp.join("ark_keys.json"),
        r#"{"version":1,"strategy":"random","keys":[{"id":"ark_1","label":"主密钥","apiKey":"ak-test-key-000001","enabled":true}]}"#,
    )
    .expect("write legacy keys");
    fs::write(
        src_tmp.join(".env.local"),
        "ARK_API_KEY=ak-test-key-000001\nARK_API_KEYS=ak-test-key-000002\nDOUBAO_VOICE_API_KEY=vk-test-99999999\n",
    )
    .expect("write legacy env");

    let first = import_legacy_from_dir(&dst_dir, &src_root).expect("first import");
    assert_eq!(first.imported_keys, 2);
    assert_eq!(first.skipped_keys, 1);
    assert!(first.imported_env_fields.contains(&"DOUBAO_VOICE_API_KEY".to_string()));

    let pool = read_ark_pool_state_fast(&dst_dir);
    assert_eq!(pool.summary.total, 2);
    assert_eq!(pool.summary.healthy, 2);

    // 二次导入应全部去重跳过
    let second = import_legacy_from_dir(&dst_dir, &src_root).expect("second import");
    assert_eq!(second.imported_keys, 0);
    assert_eq!(second.skipped_keys, 3);
}

#[test]
fn mcp_install_and_uninstall_preserve_other_entries_and_backup_once() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path();
    let script = "/Applications/随心百宝.app/Contents/Resources/resources/doubao-media/mcp_server.mjs";
    let data_dir = "/tmp/wishbox-doubao-test";

    // 预置现有配置（JSON 与 Codex TOML）
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        r#"{"mcpServers":{"existing":{"command":"echo","args":["hi"]}}}"#,
    )
    .unwrap();
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(
        home.join(".codex/config.toml"),
        "model = \"gpt-5\"\n[mcp_servers.other]\ncommand = \"echo\"\n",
    )
    .unwrap();

    // 安装到 Antigravity、Codex、VS Code
    let st_agy = install_mcp_client_in(home, "antigravity", "/opt/homebrew/bin/node", script, data_dir)
        .expect("install antigravity");
    assert!(st_agy.installed && st_agy.points_to_current && st_agy.has_backup);

    let st_codex = install_mcp_client_in(home, "codex", "/opt/homebrew/bin/node", script, data_dir)
        .expect("install codex");
    assert!(st_codex.installed && st_codex.points_to_current && st_codex.has_backup);

    let st_vscode = install_mcp_client_in(home, "vscode", "/opt/homebrew/bin/node", script, data_dir)
        .expect("install vscode");
    assert!(st_vscode.installed && st_vscode.points_to_current);

    // 验证原有配置未被破坏
    let agy_raw = fs::read_to_string(home.join(".gemini/config/mcp_config.json")).unwrap();
    assert!(agy_raw.contains("\"existing\""));
    assert!(agy_raw.contains("\"doubao-media\""));
    let codex_raw = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(codex_raw.contains("model = \"gpt-5\""));
    assert!(codex_raw.contains("[mcp_servers.other]"));
    assert!(codex_raw.contains("doubao_media"));

    // 卸载验证
    let un_codex = uninstall_mcp_client_in(home, "codex", script).expect("uninstall codex");
    assert!(!un_codex.installed);
    let list = list_mcp_clients_in(home, script);
    assert_eq!(list.len(), 6);
    assert!(list.iter().find(|c| c.id == "antigravity").unwrap().installed);
    assert!(!list.iter().find(|c| c.id == "codex").unwrap().installed);
}
