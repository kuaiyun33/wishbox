//! 豆包媒体网关单元测试：配置归一化、.env.local 原子读写、旧目录导入与 6 大 MCP 客户端备份/安装/卸载。

use std::fs;
use tempfile::TempDir;

use super::mcp_setup::{install_mcp_client_in, list_mcp_clients_in, uninstall_mcp_client_in};
use super::models::{DEFAULT_ACCOUNT_ID, DEFAULT_EMBEDDED_SESSION_ID, DEFAULT_PROFILE_DIR_NAME, DoubaoMediaConfig};
use super::runtime::read_ark_pool_state_fast;
use super::store::{
    add_doubao_account_in, count_sessions_by_account, delete_doubao_account_in, import_legacy_from_dir,
    load_accounts_pool_file_in, load_config_from_dir, mark_doubao_account_healthy_in, mask_secret,
    normalize_config, parse_env_file, read_voice_credentials_summary, reset_doubao_account_in,
    save_accounts_pool_file_in, save_config_to_dir, set_doubao_account_strategy_in,
    update_doubao_account_in,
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

#[test]
fn multi_account_pool_bootstrap_crud_port_sync_and_session_counts() {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();
    let cfg = load_config_from_dir(dir);

    // 1. 零迁移默认引导主账号
    let boot = load_accounts_pool_file_in(dir, &cfg);
    assert_eq!(boot.strategy, "round-robin");
    assert_eq!(boot.accounts.len(), 1);
    assert_eq!(boot.accounts[0].id, DEFAULT_ACCOUNT_ID);
    assert_eq!(boot.accounts[0].session_id, DEFAULT_EMBEDDED_SESSION_ID);
    assert_eq!(boot.accounts[0].profile_dir_name, DEFAULT_PROFILE_DIR_NAME);
    assert_eq!(boot.accounts[0].cdp_port, cfg.cdp_port);

    // 2. 新增账号与端口冲突校验
    let acc2 = add_doubao_account_in(dir, "备用账号 A", Some(19227), true).expect("add acc2");
    assert_eq!(acc2.cdp_port, 19227);
    assert_eq!(acc2.session_id, format!("doubao-media-{}", acc2.id));
    assert!(add_doubao_account_in(dir, "冲突账号", Some(19227), true).is_err());
    assert!(add_doubao_account_in(dir, "网关冲突", Some(cfg.gateway_port), true).is_err());

    let acc3 = add_doubao_account_in(dir, "", None, true).expect("add acc3 auto port");
    assert!(acc3.cdp_port > 19227);
    assert_eq!(acc3.label, "豆包账号 #3");

    // 3. 修改 default 端口时同步 config.cdp_port
    let (_prev, next_default) =
        update_doubao_account_in(dir, DEFAULT_ACCOUNT_ID, Some("主力号".to_string()), None, Some(19226))
            .expect("update default");
    assert_eq!(next_default.label, "主力号");
    assert_eq!(next_default.cdp_port, 19226);
    assert_eq!(load_config_from_dir(dir).cdp_port, 19226);

    // 4. 禁止删除 default
    assert!(delete_doubao_account_in(dir, DEFAULT_ACCOUNT_ID).is_err());

    // 5. 策略切换校验
    assert_eq!(
        set_doubao_account_strategy_in(dir, "least-used").expect("set strategy"),
        "least-used"
    );
    assert!(set_doubao_account_strategy_in(dir, "invalid-mode").is_err());

    // 6. needs_verify 恢复与 reset
    let mut pool = load_accounts_pool_file_in(dir, &load_config_from_dir(dir));
    pool.accounts[1].status = "needs_verify".to_string();
    pool.accounts[1].last_error = "人机验证".to_string();
    pool.accounts[2].status = "rate_limited".to_string();
    pool.accounts[2].cooldown_until = 9_999_999_999_000;
    save_accounts_pool_file_in(dir, &pool).expect("save pool");

    mark_doubao_account_healthy_in(dir, &acc2.id, Some("小豆包B"));
    let after_mark = load_accounts_pool_file_in(dir, &load_config_from_dir(dir));
    assert_eq!(after_mark.accounts[1].status, "healthy");
    assert_eq!(after_mark.accounts[1].account_hint, "小豆包B");
    assert_eq!(after_mark.accounts[2].status, "rate_limited");

    let reset_cnt = reset_doubao_account_in(dir, Some(&acc3.id)).expect("reset acc3");
    assert_eq!(reset_cnt, 1);
    let after_reset = load_accounts_pool_file_in(dir, &load_config_from_dir(dir));
    assert_eq!(after_reset.accounts[2].status, "healthy");
    assert_eq!(after_reset.accounts[2].cooldown_until, 0);

    // 7. 会话绑定统计（无 accountId 的旧记录归入 default）
    fs::write(
        dir.join("doubao_sessions.json"),
        format!(
            r#"[
              {{"conversationId":"c1","accountId":"{}"}},
              {{"conversationId":"c2","accountId":"{}"}},
              {{"conversationId":"c3"}},
              {{"conversationId":"c4","accountId":"default"}}
            ]"#,
            acc2.id, acc2.id
        ),
    )
    .expect("write sessions");
    let counts = count_sessions_by_account(dir);
    assert_eq!(counts.get(&acc2.id).copied(), Some(2));
    assert_eq!(counts.get(DEFAULT_ACCOUNT_ID).copied(), Some(2));

    // 8. 删除非默认账号
    delete_doubao_account_in(dir, &acc3.id).expect("delete acc3");
    assert_eq!(
        load_accounts_pool_file_in(dir, &load_config_from_dir(dir)).accounts.len(),
        2
    );
}
