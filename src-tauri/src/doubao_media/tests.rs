//! 豆包媒体网关单元测试：配置归一化、.env.local 原子读写、旧目录导入与 6 大 MCP 客户端备份/安装/卸载。

use std::fs;
use tempfile::TempDir;

use super::mcp_setup::{install_mcp_client_in, list_mcp_clients_in, uninstall_mcp_client_in};
use super::models::{DEFAULT_ACCOUNT_ID, DEFAULT_EMBEDDED_SESSION_ID, DEFAULT_PROFILE_DIR_NAME, DoubaoMediaConfig};
use super::runtime::read_ark_pool_state_fast;
use super::store::{
    add_doubao_account_in, count_sessions_by_account, delete_doubao_account_in, import_legacy_from_dir,
    list_local_conversations_in, load_accounts_pool_file_in, load_config_from_dir,
    mark_doubao_account_healthy_in, mask_secret, normalize_config, parse_env_file,
    read_voice_credentials_summary, reset_doubao_account_in, save_accounts_pool_file_in,
    save_config_to_dir, sessions_ledger_path_in, set_doubao_account_strategy_in,
    update_doubao_account_in,
};

#[test]
fn local_conversations_filter_and_sort_before_limit() {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();
    fs::write(
        sessions_ledger_path_in(dir),
        r#"{"sessions":[
            {"conversationId":"older","updatedAt":"2026-12-09T15:03:00+08:00"},
            {"conversationId":"unknown","updatedAt":"invalid"},
            {"conversationId":"another-account","accountId":"other","updatedAt":"2026-12-10T00:00:00Z"},
            {"conversationId":"newest","accountId":"default","updatedAt":"2026-12-09T14:45:00Z"}
        ]}"#,
    )
    .expect("write sessions");
    let cfg = load_config_from_dir(dir);
    let rows = list_local_conversations_in(dir, &cfg, DEFAULT_ACCOUNT_ID, 2);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["conversationId"], "newest");
    assert_eq!(rows[1]["conversationId"], "older");
    assert_eq!(rows[1]["accountId"], DEFAULT_ACCOUNT_ID);
}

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

#[test]
fn ark_pool_fast_read_masks_billing_creds_and_tracks_auto_paused() {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();
    fs::write(
        dir.join("ark_keys.json"),
        r#"{
          "version": 1,
          "strategy": "least-used",
          "autoRefreshIntervalSec": 300,
          "lastQuotaRefreshAt": "2026-12-07T09:00:00Z",
          "keys": [
            {
              "id": "ark_1",
              "label": "主力 Key",
              "apiKey": "ark-secret-111111111",
              "volcAccessKey": "AKLT_MY_ACCESS_KEY_999",
              "volcSecretKey": "SUPER_SECRET_SK_888",
              "enabled": true,
              "autoPaused": true,
              "autoPauseReason": "余额耗尽",
              "status": "exhausted",
              "cooldownUntil": 0
            },
            {
              "id": "ark_2",
              "label": "手动关闭 Key",
              "apiKey": "ark-secret-222222222",
              "enabled": false,
              "status": "healthy",
              "cooldownUntil": 0
            }
          ]
        }"#,
    )
    .expect("write ark_keys.json");

    let state = read_ark_pool_state_fast(dir);
    assert_eq!(state.strategy, "least-used");
    assert_eq!(state.auto_refresh_interval_sec, 300);
    assert_eq!(state.summary.total, 2);
    assert_eq!(state.summary.enabled, 1);
    assert_eq!(state.summary.auto_paused, 1);
    assert_eq!(state.summary.manual_disabled, 1);
    assert_eq!(state.summary.healthy, 0);

    let serialized = serde_json::to_string(&state).expect("serialize");
    assert!(!serialized.contains("SUPER_SECRET_SK_888"));
    assert!(!serialized.contains("AKLT_MY_ACCESS_KEY_999"));
    assert!(!serialized.contains("ark-secret-111111111"));
    assert!(state.keys[0].has_billing_creds);
    assert!(state.keys[0].auto_paused);
    assert!(!state.keys[1].enabled);
    assert_eq!(state.keys[1].status, "disabled");
}

fn sample_alert_candidate(
    target_id: &str,
    kind: super::alerts::DoubaoAlertKind,
    hint: &str,
) -> super::alerts::AlertCandidate {
    super::alerts::AlertCandidate {
        alert_key: format!("doubao_account:{}:{}", target_id, kind.as_str()),
        kind,
        title: format!("标题-{}", kind.as_str()),
        message: format!("消息-{target_id}-{}", kind.as_str()),
        source_kind: "doubao_account".to_string(),
        target_id: target_id.to_string(),
        target_label: format!("账号 {target_id}"),
        cdp_port: Some(9226),
        occurred_hint: hint.to_string(),
    }
}

#[test]
fn alert_sound_assets_are_distinct_valid_wav_files() {
    use std::collections::HashSet;
    use std::path::PathBuf;
    use super::alerts::DoubaoAlertKind;

    let kinds = [
        DoubaoAlertKind::VerificationRequired,
        DoubaoAlertKind::LoginRequired,
        DoubaoAlertKind::QuotaExhausted,
        DoubaoAlertKind::RateLimited,
        DoubaoAlertKind::ServiceError,
    ];
    let sounds_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("doubao-media")
        .join("sounds");
    let mut unique_files = HashSet::new();
    for kind in kinds {
        let name = kind.sound_file();
        assert!(unique_files.insert(name), "重复音效文件：{name}");
        let bytes = fs::read(sounds_dir.join(name)).expect("读取 MCP 生成音效文件失败");
        assert!(bytes.len() > 44, "音效文件过小：{name}");
        assert_eq!(&bytes[0..4], b"RIFF", "非 RIFF 头：{name}");
        assert_eq!(&bytes[8..12], b"WAVE", "非 WAVE 头：{name}");
    }
}

#[test]
fn alert_tracker_keeps_only_latest_cancels_on_recovery_and_dismisses_on_open() {
    use super::alerts::{AlertTracker, DoubaoAlertKind, ReconcileEffect};

    let mut tracker = AlertTracker::new(true);

    // 1. 冷启动基线已有旧限流异常，不应响铃
    let pre = sample_alert_candidate("old", DoubaoAlertKind::RateLimited, "2026-12-07T10:00:00Z");
    assert_eq!(
        tracker.reconcile(vec![pre.clone()], true, "2026-12-07T13:00:00Z"),
        ReconcileEffect::SummaryUpdated
    );
    assert!(tracker.snapshot().active.is_none());
    assert_eq!(tracker.snapshot().total_anomaly_count, 1);

    // 2. 新异常 A（限流）触发 -> 激活并播报对应音效
    let a = sample_alert_candidate("acc1", DoubaoAlertKind::RateLimited, "2026-12-07T13:01:00Z");
    match tracker.reconcile(vec![pre.clone(), a.clone()], true, "2026-12-07T13:01:00Z") {
        ReconcileEffect::Activated { alert, replaced_previous } => {
            assert_eq!(alert.id, 1);
            assert_eq!(alert.alert_type, "rate_limited");
            assert_eq!(alert.sound_file, "alert_ratelimit.wav");
            assert!(alert.sound_playing);
            assert!(replaced_previous.is_none());
        }
        other => panic!("预期 Activated，实际：{other:?}"),
    }

    // 3. 新异常 B（二次验证）在 A 未关闭时到达 -> 严格替换 A，仅保留最新 B
    let b = sample_alert_candidate("acc2", DoubaoAlertKind::VerificationRequired, "2026-12-07T13:02:00Z");
    match tracker.reconcile(vec![pre.clone(), a.clone(), b.clone()], true, "2026-12-07T13:02:00Z") {
        ReconcileEffect::Activated { alert, replaced_previous } => {
            assert_eq!(alert.id, 2);
            assert_eq!(alert.alert_type, "verification_required");
            assert_eq!(alert.sound_file, "alert_verify.wav");
            assert_eq!(alert.total_anomaly_count, 3);
            assert_eq!(replaced_previous.expect("应替换 A").alert_key, a.alert_key);
        }
        other => panic!("预期 Activated 替换，实际：{other:?}"),
    }

    // 4. 关闭提示音开关 -> SoundToggled 且 sound_playing 变为 false
    match tracker.reconcile(vec![pre.clone(), a.clone(), b.clone()], false, "2026-12-07T13:02:30Z") {
        ReconcileEffect::SoundToggled { active, sound_enabled } => {
            assert!(!sound_enabled);
            assert!(!active.sound_playing);
        }
        other => panic!("预期 SoundToggled，实际：{other:?}"),
    }

    // 5. B 自动恢复后立即取消告警，且已被替代的旧异常 A 不得死灰复燃
    match tracker.reconcile(vec![pre.clone(), a.clone()], true, "2026-12-07T13:03:00Z") {
        ReconcileEffect::Cleared { previous, reason } => {
            assert_eq!(previous.alert_key, b.alert_key);
            assert_eq!(reason, "auto_recovered");
        }
        other => panic!("预期 Cleared，实际：{other:?}"),
    }
    assert!(tracker.snapshot().active.is_none());
    assert_eq!(
        tracker.reconcile(vec![pre.clone(), a.clone()], true, "2026-12-07T13:03:05Z"),
        ReconcileEffect::Unchanged
    );

    // 6. B 再次出现 -> 因为之前已恢复，应重新触发告警；随后打开软件自动关闭，不再重复响铃
    match tracker.reconcile(vec![pre.clone(), a.clone(), b.clone()], true, "2026-12-07T13:04:00Z") {
        ReconcileEffect::Activated { alert, .. } => {
            assert_eq!(alert.id, 3);
            assert_eq!(alert.alert_type, "verification_required");
        }
        other => panic!("预期 B 重新 Activated，实际：{other:?}"),
    }
    let dismissed = tracker
        .dismiss("app_opened:main", "2026-12-07T13:04:05Z")
        .expect("应成功关闭");
    assert_eq!(dismissed.id, 3);
    assert!(tracker.snapshot().active.is_none());
    assert_eq!(
        tracker.snapshot().last_dismiss_reason.as_deref(),
        Some("app_opened:main")
    );
    // 未恢复期间轮询不重响
    assert_eq!(
        tracker.reconcile(vec![pre, a, b], true, "2026-12-07T13:04:10Z"),
        ReconcileEffect::Unchanged
    );

    // 7. 同轮并发出现 2 条新异常（同时间戳）-> 只激活最高优先级一条（login > quota）
    let q = sample_alert_candidate("acc3", DoubaoAlertKind::QuotaExhausted, "2026-12-07T13:05:00Z");
    let l = sample_alert_candidate("acc4", DoubaoAlertKind::LoginRequired, "2026-12-07T13:05:00Z");
    match tracker.reconcile(vec![q.clone(), l.clone()], true, "2026-12-07T13:05:00Z") {
        ReconcileEffect::Activated { alert, .. } => {
            assert_eq!(alert.alert_type, "login_required");
            assert_eq!(alert.sound_file, "alert_login.wav");
        }
        other => panic!("预期 Activated login_required，实际：{other:?}"),
    }
    assert_eq!(
        tracker.reconcile(vec![q, l], true, "2026-12-07T13:05:05Z"),
        ReconcileEffect::Unchanged
    );
}

#[test]
fn legacy_config_without_alert_sound_flag_defaults_to_enabled() {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();
    fs::write(
        dir.join("config.json"),
        r#"{
          "gatewayPort": 27613,
          "cdpPort": 9226,
          "enabled": true,
          "stopOnExit": true,
          "browserBin": "",
          "nodeBin": "",
          "pythonBin": "",
          "ffmpegBin": "",
          "defaultProjectRoot": "",
          "arkBaseUrl": "https://ark.cn-beijing.volces.com/api/v3",
          "arkAudioModel": "doubao-seed-audio-1-5-261128",
          "arkImageModel": "doubao-seedream-5-5-261028",
          "arkImageEnabled": false
        }"#,
    )
    .expect("write legacy config.json");
    let loaded = load_config_from_dir(dir);
    assert!(loaded.alert_sound_enabled);
}

#[test]
fn alert_shared_probe_cache_and_verify_tracker_prevent_stale_ping_pong() {
    use std::collections::{HashMap, HashSet};
    use std::time::{Duration, Instant};

    use super::alerts::{
        AlertTracker, DoubaoAlertKind, LiveAccountProbeCache, LiveVerifyTracker, ReconcileEffect,
        SharedLiveProbeCache,
    };

    let t0 = Instant::now();
    let mut cache = SharedLiveProbeCache::default();
    let mut valid_ids = HashSet::new();
    valid_ids.insert("default".to_string());

    // 1. 实时状态刷新共享缓存：推进 probe_seq 并标记新鲜
    let mut live_map = HashMap::new();
    live_map.insert(
        "default".to_string(),
        LiveAccountProbeCache {
            cdp_alive: Some(true),
            logged_in: Some(true),
            has_verification: Some(true),
        },
    );
    let snap1 = cache.update(Some(true), live_map, Some(&valid_ids), t0);
    assert_eq!(snap1.probe_seq, 1);
    assert_eq!(snap1.gateway_alive, Some(true));
    assert!(cache.is_fresh(t0 + Duration::from_secs(2), Duration::from_secs(8)));
    assert!(!cache.is_fresh(t0 + Duration::from_secs(9), Duration::from_secs(8)));

    // 2. 慢后台探活携带过期 expected_seq=0 返回时，绝不覆写刚写入的实时快照
    let mut stale_map = HashMap::new();
    stale_map.insert(
        "default".to_string(),
        LiveAccountProbeCache {
            cdp_alive: Some(true),
            logged_in: Some(true),
            has_verification: Some(false),
        },
    );
    let after_stale = cache.update_if_seq_matches(
        0,
        Some(false),
        stale_map,
        Some(&valid_ids),
        t0 + Duration::from_secs(1),
    );
    assert_eq!(after_stale.probe_seq, 1);
    assert_eq!(after_stale.gateway_alive, Some(true));
    assert_eq!(
        after_stale.accounts.get("default").and_then(|a| a.has_verification),
        Some(true)
    );

    // 3. 合并包含 None 的部分探活字段时，不反向覆盖已有有效值
    let mut partial_map = HashMap::new();
    partial_map.insert(
        "default".to_string(),
        LiveAccountProbeCache {
            cdp_alive: Some(true),
            logged_in: None,
            has_verification: None,
        },
    );
    let snap2 = cache.update(None, partial_map, Some(&valid_ids), t0 + Duration::from_secs(2));
    assert_eq!(snap2.probe_seq, 2);
    assert_eq!(snap2.gateway_alive, Some(true));
    assert_eq!(snap2.accounts.get("default").and_then(|a| a.logged_in), Some(true));
    assert_eq!(
        snap2.accounts.get("default").and_then(|a| a.has_verification),
        Some(true)
    );

    // 4. 明确离线（cdp_alive=Some(false)）时清空过期 DOM 登录态
    let mut offline_map = HashMap::new();
    offline_map.insert(
        "default".to_string(),
        LiveAccountProbeCache {
            cdp_alive: Some(false),
            logged_in: None,
            has_verification: Some(false),
        },
    );
    let snap3 = cache.update(Some(true), offline_map, Some(&valid_ids), t0 + Duration::from_secs(3));
    assert_eq!(snap3.accounts.get("default").and_then(|a| a.logged_in), None);

    // 5. LiveVerifyTracker：复用同序号或旧序号缓存绝不误清 saw_live_verify
    let mut vt = LiveVerifyTracker::default();
    assert!(vt.update("default", true, Some(true), Some(true), Some(true), 5));
    // 复用同 seq=5 或旧 seq=4 且 has_verification=false -> 仍保持验证活跃，不误恢复
    assert!(vt.update("default", true, Some(true), Some(true), Some(false), 5));
    assert!(vt.update("default", true, Some(true), Some(true), Some(false), 4));
    assert!(vt.update("default", false, Some(true), Some(true), Some(false), 4));
    // 严格更新的独立探活 seq=6 确认无验证弹窗 -> 正常解除并维持 cleared 状态
    assert!(!vt.update("default", true, Some(true), Some(true), Some(false), 6));
    assert!(!vt.update("default", true, Some(true), Some(true), Some(false), 7));

    // 6. AlertTracker::reconcile_with_seq：丢弃严格早于已应用序号的后台旧快照，杜绝乒乓误恢复
    let mut tracker = AlertTracker::new(true);
    assert_eq!(
        tracker.reconcile_with_seq(vec![], true, "2026-12-08T01:00:00Z", 1),
        ReconcileEffect::Unchanged
    );
    let verify_cand = sample_alert_candidate(
        "default",
        DoubaoAlertKind::VerificationRequired,
        "2026-12-08T01:00:05Z",
    );
    assert!(matches!(
        tracker.reconcile_with_seq(vec![verify_cand], true, "2026-12-08T01:00:05Z", 5),
        ReconcileEffect::Activated { .. }
    ));
    // 乱序旧缓存 seq=4 声称无异常 -> 必须忽略，维持当前告警
    assert_eq!(
        tracker.reconcile_with_seq(vec![], true, "2026-12-08T01:00:06Z", 4),
        ReconcileEffect::Unchanged
    );
    assert!(tracker.snapshot().active.is_some());
    // 新探活 seq=6 确认恢复 -> 正常自动取消告警
    assert!(matches!(
        tracker.reconcile_with_seq(vec![], true, "2026-12-08T01:00:10Z", 6),
        ReconcileEffect::Cleared { reason, .. } if reason == "auto_recovered"
    ));
}

#[test]
fn alert_offline_debouncer_ignores_single_timeout_and_same_probe_seq() {
    use super::alerts::TransientOfflineDebouncer;

    let mut debouncer = TransientOfflineDebouncer::default();
    assert!(!debouncer.observe("gateway", Some(false), 1));
    // 单次瞬态超时不触发离线告警
    assert!(!debouncer.observe("gateway", Some(true), 2));
    // 2s 快速轮询重复传入同一 probe_seq=2 不得累加为第 2 次独立探活
    assert!(!debouncer.observe("gateway", Some(true), 2));
    assert!(!debouncer.observe("gateway", Some(true), 2));
    assert!(!debouncer.observe("gateway", Some(true), 1));
    // 下一次独立探活恢复在线 -> 连续计数清零
    assert!(!debouncer.observe("gateway", Some(false), 3));
    // 连续 2 次独立探活离线才确认离线
    assert!(!debouncer.observe("gateway", Some(true), 4));
    assert!(debouncer.observe("gateway", Some(true), 5));
    // 单次在线抖动（及同序号重复）不提前误恢复
    assert!(debouncer.observe("gateway", Some(false), 6));
    assert!(debouncer.observe("gateway", Some(false), 6));
    // 连续 2 次独立探活在线才自动恢复
    assert!(!debouncer.observe("gateway", Some(false), 7));

    debouncer.reset("gateway");
    assert!(!debouncer.observe("gateway", Some(true), 8));
}

#[test]
fn gateway_health_pid_matching_guards_against_stale_gateway() {
    use serde_json::json;
    use super::runtime::gateway_health_matches_spawned_pid;

    assert!(gateway_health_matches_spawned_pid(&json!({ "ok": true, "pid": 4321 }), 4321, true));
    assert!(!gateway_health_matches_spawned_pid(&json!({ "ok": true, "pid": 9999 }), 4321, true));
    assert!(gateway_health_matches_spawned_pid(&json!({ "ok": true }), 4321, true));
    assert!(!gateway_health_matches_spawned_pid(&json!({ "ok": true }), 4321, false));
}

#[test]
fn gateway_stays_online_when_only_the_full_health_probe_fails() {
    use std::time::Duration;
    use tiny_http::{Response, Server};

    let server = Server::http(("127.0.0.1", 0)).expect("bind mock gateway");
    let port = server.server_addr().to_ip().expect("gateway address").port();
    let responder = std::thread::spawn(move || {
        for (route, status) in [
            ("/v1/health", 503),
            ("/v1/health?fast=1", 200),
            ("/v1/health", 503),
            ("/v1/health?fast=1", 503),
        ] {
            let req = server.recv_timeout(Duration::from_secs(4)).unwrap().expect("health request");
            assert_eq!(req.url(), route);
            req.respond(Response::from_string(r#"{"ok":true,"fast":true}"#).with_status_code(status))
                .expect("respond to health probe");
        }
    });

    let (health, running) = super::runtime::probe_gateway_snapshot(port);
    assert!(health.is_none());
    assert!(running);

    let (health, running) = super::runtime::probe_gateway_snapshot(port);
    assert!(health.is_none());
    assert!(!running);
    responder.join().expect("mock gateway responses");
}

#[test]
fn sleeping_worker_stays_online_when_cookie_store_is_unreadable() {
    use std::time::Duration;
    use tiny_http::{Response, Server};

    let server = Server::http(("127.0.0.1", 0)).expect("bind mock CDP");
    let port = server.server_addr().to_ip().expect("CDP address").port();
    let responder = std::thread::spawn(move || {
        for (route, body) in [
            ("/json/version", "{}"),
            ("/json/list", r#"[{"type":"page","url":"about:blank"}]"#),
            ("/json/version", "{}"),
        ] {
            let req = server
                .recv_timeout(Duration::from_secs(4))
                .unwrap()
                .expect("CDP request");
            assert_eq!(req.url(), route);
            req.respond(Response::from_string(body)).expect("respond to CDP probe");
        }
    });

    let probe = super::runtime::probe_cdp_worker_detail(port);
    assert!(probe.cdp_alive);
    assert_eq!(probe.href, "about:blank");
    assert_eq!(probe.logged_in, None);
    assert_eq!(probe.has_verification, None);
    responder.join().expect("mock CDP responses");
}

#[test]
fn boot_log_rotates_and_request_logs_skip_blanks_with_short_file_tag() {
    use super::store::{api_log_path_in, append_boot_log_in, boot_log_path_in, read_request_logs};

    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();

    // 1. 超过 2000 行时截断保留末尾 1000 行
    let seed_lines: String = (0..2005)
        .map(|i| format!("[2026-12-08 08:00:00] line-{i}\n"))
        .collect();
    fs::write(boot_log_path_in(dir), seed_lines).expect("seed boot log lines");
    append_boot_log_in(dir, "latest-line");
    let after_lines = fs::read_to_string(boot_log_path_in(dir)).expect("read rotated boot log");
    let kept: Vec<&str> = after_lines.lines().collect();
    assert_eq!(kept.len(), 1000);
    assert!(kept.last().unwrap().contains("latest-line"));
    assert!(!after_lines.contains("line-0\n"));

    // 2. 超过 512KB 时同样截断保留末尾 1000 行
    let pad = "x".repeat(500);
    let big_seed: String = (0..1200)
        .map(|i| format!("[2026-12-08 08:00:00] big-{i}-{pad}\n"))
        .collect();
    assert!(big_seed.len() > 512 * 1024);
    fs::write(boot_log_path_in(dir), big_seed).expect("seed big boot log");
    append_boot_log_in(dir, "latest-big");
    let after_big = fs::read_to_string(boot_log_path_in(dir)).expect("read big rotated log");
    let kept_big: Vec<&str> = after_big.lines().collect();
    assert_eq!(kept_big.len(), 1000);
    assert!(kept_big.last().unwrap().contains("latest-big"));

    // 3. read_request_logs 先过滤空行再 take(limit)，并在 *_ok 文案中附带简短输出路径
    let req_raw = [
        r#"{"ts":"2026-12-08T01:00:01Z","event":"image_ok","model":"seedream-5-5","seconds":3.2,"file":"/tmp/work/api_out/hero.png"}"#,
        "",
        "   ",
        r#"{"ts":"2026-12-08T01:00:02Z","event":"video_ok","model":"seedance-2.0-mini","seconds":42.0,"file":"/tmp/work/api_out/clip.mp4"}"#,
        "",
        r#"{"ts":"2026-12-08T01:00:03Z","event":"continue_ok","conversationId":"c1","seconds":2.5,"file":"/tmp/work/api_out/cont_1.png"}"#,
        r#"{"ts":"2026-12-08T01:00:04Z","event":"audio_ok","provider":"ark","durationSec":12.0,"file":"/tmp/work/api_out/bgm.ogg"}"#,
        "",
        r#"{"ts":"2026-12-08T01:00:05Z","event":"speech_ok","voice":"fan_caomei","provider":"tts2","durationSec":4.1,"file":"voice.wav"}"#,
        "",
    ]
    .join("\n");
    fs::write(api_log_path_in(dir), req_raw).expect("write api log");
    let entries = read_request_logs(dir, 5);
    assert_eq!(entries.len(), 5, "空行不应挤占 limit 名额");
    assert!(entries[0].message.contains("voice.wav"));
    assert!(entries[1].message.contains("api_out/bgm.ogg"));
    assert!(entries[2].message.contains("api_out/cont_1.png"));
    assert!(entries[3].message.contains("api_out/clip.mp4"));
    assert!(entries[4].message.contains("api_out/hero.png"));
}

#[test]
fn 工位异常自动重启护栏_滚动窗口限次与冷却() {
    use crate::doubao_media::alerts::{
        record_worker_auto_restart, worker_auto_restart_allowed, AUTO_RESTART_COOLDOWN_UNTIL_MS,
        AUTO_RESTART_COUNT, AUTO_RESTART_LAST_MS,
    };
    use std::sync::atomic::Ordering;

    const MIN: u64 = 60_000;

    // 重置护栏状态
    AUTO_RESTART_LAST_MS.store(0, Ordering::SeqCst);
    AUTO_RESTART_COUNT.store(0, Ordering::SeqCst);
    AUTO_RESTART_COOLDOWN_UNTIL_MS.store(0, Ordering::SeqCst);

    let t0: u64 = 1_800_000_000_000;
    // 第 1 次：允许并记录；随后 10 分钟内因最小间隔被拒
    assert!(worker_auto_restart_allowed(t0));
    record_worker_auto_restart(t0);
    assert!(!worker_auto_restart_allowed(t0 + 5 * MIN));
    // 第 2 次：11 分钟后允许；窗口内累计 2 次
    assert!(worker_auto_restart_allowed(t0 + 11 * MIN));
    record_worker_auto_restart(t0 + 11 * MIN);
    // 第 3 次：再过 11 分钟（累计 22 分钟，仍在 30 分钟窗口内）允许；累计 3 次
    assert!(worker_auto_restart_allowed(t0 + 22 * MIN));
    record_worker_auto_restart(t0 + 22 * MIN);
    // 达到 3 次上限 → 进入冷却，窗口剩余时间内一律拒绝
    assert!(!worker_auto_restart_allowed(t0 + 23 * MIN));
    assert!(!worker_auto_restart_allowed(t0 + 29 * MIN));
    // 冷却过期（重启窗口 30 分钟从最后一条记录起算 + 冷却 30 分钟）
    assert!(worker_auto_restart_allowed(t0 + 53 * MIN));

    // 滚动窗口过期清零计数：伪造"很久以前"有 3 次记录，现在应视为从零开始
    AUTO_RESTART_COUNT.store(3, Ordering::SeqCst);
    AUTO_RESTART_LAST_MS.store(t0, Ordering::SeqCst);
    AUTO_RESTART_COOLDOWN_UNTIL_MS.store(0, Ordering::SeqCst);
    assert!(worker_auto_restart_allowed(t0 + 61 * MIN));
}
