//! Codex 服务模块单元测试：覆盖存储、多协议转换、模型规则、流式探针、WebSocket 握手校验与胶囊脚本。

use super::cdp_ws::{is_safe_loopback_cdp_ws, websocket_accept_key};
use super::desktop_capsule::{build_cleanup_script, build_injection_script};
use super::model_catalog::{
    AccountCatalogs, AccountModels, parse_account_models, retain_accounts_advertising_model,
};
use super::models::*;
use super::protocol::*;
use super::routing::{
    FailureCooldownOptions, build_account_health_list, build_account_health_list_at,
    clamp_active_transient_cooldowns_at, clear_cooldown_after_quota_refresh,
    compute_pool_quota_overview, mark_account_failure_at, recover_accounts,
    reserve_upstream_account, select_upstream_account_at,
};
use super::store::*;
use crate::accounts::{
    AccountProfile, ApiProviderConfig, AuthSummary, DetectedLimit, QuotaRule, RouteHealth,
    SecretEnvelope, UsageStats,
};
use serde_json::json;
use std::time::Instant;

#[test]
fn restart_on_takeover_defaults_to_enabled_and_persists_a_disabled_choice() {
    let dir = tempfile::tempdir().unwrap();
    let initial = load_collection_in_dir(dir.path()).unwrap();
    assert!(initial.restart_codex_on_takeover);

    let path = dir.path().join("codex_service.json");
    let mut initial_json = serde_json::to_value(&initial).unwrap();
    initial_json
        .as_object_mut()
        .unwrap()
        .remove("restartCodexOnTakeover");
    std::fs::write(&path, serde_json::to_vec(&initial_json).unwrap()).unwrap();
    assert!(load_collection_in_dir(dir.path()).unwrap().restart_codex_on_takeover);

    mutate_collection_in_dir(dir.path(), |col| {
        col.restart_codex_on_takeover = false;
        Ok(())
    })
    .unwrap();
    assert!(!load_collection_in_dir(dir.path()).unwrap().restart_codex_on_takeover);
}

#[test]
fn websocket_rfc6455_accept_key_matches_standard_vector() {
    // RFC 6455 Section 1.3 官方测试向量
    let accept = websocket_accept_key("dGhlIHNhbXBsZSBub25jZQ==");
    assert_eq!(accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    assert!(is_safe_loopback_cdp_ws("ws://127.0.0.1:9222/devtools/page/abc", 9222));
    assert!(!is_safe_loopback_cdp_ws("ws://127.0.0.1:9223/devtools/page/abc", 9222));
    assert!(!is_safe_loopback_cdp_ws("ws://192.168.1.5:9222/devtools/page/abc", 9222));
}

#[test]
fn model_patterns_aliases_and_prefix_work() {
    assert!(matches_model_pattern("gpt-5*", "gpt-5.4"));
    assert!(matches_model_pattern("*codex*", "gpt-5.2-codex"));
    assert!(!matches_model_pattern("o3", "o4-mini"));

    let dir = tempfile::tempdir().expect("tempdir");
    let (mut col, _) = mutate_collection_in_dir(dir.path(), |c| {
        c.account_ids.push("acct-model-patterns".into());
        c.model_aliases.push(ModelAliasRule {
            source_model: "gpt-5.4".to_string(),
            alias: "claude-sonnet-4-5".to_string(),
            fork: true,
        });
        c.excluded_models.push("o3".to_string());
        c.api_keys[0].model_prefix = Some("wb/".to_string());
        Ok(())
    })
    .expect("mutate");

    let profiles = [mock_quota_profile("acct-model-patterns", "plus", None, None, false)];
    let catalogs = AccountCatalogs::from([(
        profiles[0].id.clone(),
        AccountModels {
            model_ids: vec!["gpt-5.4".into(), "o3".into()],
            fetched_at: 0,
            client_version: String::new(),
            model_details: None,
        },
    )]);
    let catalog = effective_model_catalog(&col, &profiles, &catalogs, Some(&col.api_keys[0]));
    assert!(catalog.contains(&"wb/claude-sonnet-4-5".to_string()));
    assert!(catalog.contains(&"wb/gpt-5.4".to_string()));
    assert!(!catalog.contains(&"wb/o3".to_string()));

    let (req_m, up_m) =
        resolve_requested_model(&col, &col.api_keys[0], "wb/claude-sonnet-4-5").expect("resolve");
    assert_eq!(req_m, "claude-sonnet-4-5");
    assert_eq!(up_m, "gpt-5.4");
    assert!(resolve_requested_model(&col, &col.api_keys[0], "gpt-5.4").is_err());

    col.api_keys[0].model_prefix = None;
    assert!(resolve_requested_model(&col, &col.api_keys[0], "o3").is_err());
}

#[test]
fn account_catalog_tracks_model_changes_and_key_scope() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (col, _) = mutate_collection_in_dir(dir.path(), |c| {
        c.account_ids = vec!["first".into(), "third-party".into()];
        c.api_keys[0].inherit_account_pool = false;
        c.api_keys[0].account_ids = vec!["first".into(), "second".into()];
        c.model_aliases.push(ModelAliasRule {
            source_model: "retiring-model".into(),
            alias: "alias".into(),
            fork: false,
        });
        Ok(())
    }).expect("mutate");
    let profiles = [
        mock_quota_profile("first", "plus", None, None, false),
        mock_quota_profile("second", "plus", None, None, false),
        mock_quota_profile("third-party", "plus", None, None, true),
    ];
    let mut catalogs = AccountCatalogs::from([
        (
            "first".into(),
            parse_account_models(
                br#"{"models":[{"slug":"retiring-model","display_name":"Upstream model","context_window":200000,"model_messages":{"instructions_template":"Upstream instructions"}}]}"#,
                "0.177.1", 0,
            ).unwrap(),
        ),
        (
            "second".into(),
            parse_account_models(br#"{"models":[{"slug":"scoped-model"}]}"#, "0.177.1", 0).unwrap(),
        ),
    ]);

    assert_eq!(effective_model_catalog(&col, &profiles, &catalogs, None), ["alias", "gpt-5.4"]);
    let key = &col.api_keys[0];
    assert_eq!(effective_model_catalog(&col, &profiles, &catalogs, Some(key)), ["alias", "scoped-model"]);
    let native = build_codex_model_catalog(&col, &profiles, &catalogs, key);
    let models = native["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["slug"], "alias");
    assert_eq!(models[0]["display_name"], "alias");
    assert_eq!(models[0]["context_window"], 200_000);
    assert_eq!(models[0]["model_messages"]["instructions_template"], "Upstream instructions");
    assert!(models[0].get("base_instructions").is_none());
    assert_eq!(models[1]["slug"], "scoped-model");
    assert_eq!(models[1]["base_instructions"], "");
    assert_eq!(models[1]["shell_type"], "unified_exec");
    assert_eq!(models[1]["truncation_policy"]["mode"], "tokens");
    let refreshed = parse_account_models(
        br#"{"models":[
            {"slug":"new-model","visibility":"list","supported_in_api":true},
            {"slug":"NEW-MODEL","visibility":"list"},
            {"slug":"hidden-model","visibility":"hide","supported_in_api":true},
            {"slug":"internal-model","visibility":"list","supported_in_api":false}
        ]}"#,
        "0.177.1", 1,
    ).expect("parse model response");
    catalogs.insert("first".into(), refreshed);
    assert_eq!(effective_model_catalog(&col, &profiles, &catalogs, Some(key)), ["new-model", "scoped-model"]);
    assert!(parse_account_models(br#"{"models":[]}"#, "0.177.1", 1)
        .expect("valid empty directory").model_ids.is_empty());
    assert!(parse_account_models(br#"{"error":"unexpected response"}"#, "0.177.1", 1).is_err());
}

#[test]
fn advertised_models_route_to_listed_accounts_within_key_scope() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (col, _) = mutate_collection_in_dir(dir.path(), |c| {
        c.account_ids = vec!["legacy".into(), "listed".into(), "unknown".into()];
        c.api_keys[0].inherit_account_pool = false;
        c.api_keys[0].account_ids = c.account_ids.clone();
        c.api_keys[0].priority_account_ids = vec!["legacy".into()];
        Ok(())
    })
    .expect("mutate");
    let key = &col.api_keys[0];
    let profiles = [
        mock_quota_profile("legacy", "plus", None, None, false),
        mock_quota_profile("listed", "plus", None, None, false),
        mock_quota_profile("unknown", "plus", None, None, false),
    ];
    let catalogs = AccountCatalogs::from([
        (
            "legacy".into(),
            AccountModels {
                model_ids: vec!["legacy-model".into()],
                fetched_at: 0,
                client_version: String::new(),
                model_details: None,
            },
        ),
        (
            "listed".into(),
            AccountModels {
                model_ids: vec!["listed-model".into()],
                fetched_at: 0,
                client_version: String::new(),
                model_details: None,
            },
        ),
    ]);

    let mut candidates = profiles.to_vec();
    retain_accounts_advertising_model(&col, key, &mut candidates, &catalogs, "listed-model");
    let selected = select_upstream_account_at(
        &col,
        key,
        &candidates,
        "listed-model",
        None,
        Some("legacy"),
        &Default::default(),
        false,
        0,
    )
    .expect("select listed model");
    assert_eq!(selected.id, "listed");

    let mut candidates = profiles.to_vec();
    retain_accounts_advertising_model(&col, key, &mut candidates, &catalogs, "manual-model");
    assert_eq!(candidates.len(), profiles.len());

    let mut restricted_key = key.clone();
    restricted_key.account_ids = vec!["legacy".into()];
    retain_accounts_advertising_model(
        &col,
        &restricted_key,
        &mut candidates,
        &catalogs,
        "listed-model",
    );
    assert_eq!(candidates.len(), profiles.len());
}

#[test]
fn chat_and_anthropic_protocol_conversions_roundtrip() {
    let chat_req = json!({
        "model": "gpt-5.4",
        "messages": [
            { "role": "system", "content": "Be terse." },
            { "role": "user", "content": "Say OK" }
        ],
        "stream": false
    });
    let converted = chat_request_to_responses(&chat_req, "gpt-5.4").expect("convert chat");
    assert_eq!(converted["instructions"], "Be terse.");
    assert_eq!(converted["stream"], true);

    let anth_req = json!({
        "model": "claude-sonnet-4-5",
        "system": "Act as coder",
        "messages": [{ "role": "user", "content": [{ "type": "text", "text": "Hi" }] }]
    });
    let converted_a = anthropic_request_to_responses(&anth_req, "gpt-5.4").expect("convert anth");
    assert_eq!(converted_a["instructions"], "Act as coder");
    assert_eq!(converted_a["model"], "gpt-5.4");

    let sse_sample = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hel\"}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"lo\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5.4\",\"usage\":{\"input_tokens\":100,\"output_tokens\":20,\"total_tokens\":120,\"input_tokens_details\":{\"cached_tokens\":60}}}}\n\n"
    );
    let agg = aggregate_responses_bytes(sse_sample.as_bytes(), "gpt-5.4");
    assert_eq!(agg.text, "Hello");
    assert_eq!(agg.usage.input_tokens, 100);
    assert_eq!(agg.usage.cached_tokens, 60);
    assert_eq!(agg.usage.output_tokens, 20);

    let chat_json = aggregated_to_chat_json(&agg, "gpt-5.4");
    assert_eq!(chat_json["choices"][0]["message"]["content"], "Hello");
    assert_eq!(chat_json["usage"]["prompt_tokens_details"]["cached_tokens"], 60);

    let anth_json = aggregated_to_anthropic_json(&agg, "claude-sonnet-4-5");
    assert_eq!(anth_json["content"][0]["text"], "Hello");
    assert_eq!(anth_json["usage"]["cache_read_input_tokens"], 60);
}

#[test]
fn sqlite_logs_stats_and_capsule_live_metrics_work() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = now_ms();
    insert_request_log_in_dir(
        dir.path(),
        NewRequestLogRecord {
            timestamp: now,
            request_id: "req_test_1".to_string(),
            account_id: "acc_1".to_string(),
            account_alias: "主号".to_string(),
            account_email: "a@example.com".to_string(),
            api_key_id: "primary".to_string(),
            api_key_label: "默认密钥".to_string(),
            client_protocol: "responses".to_string(),
            upstream_protocol: "codex_oauth_responses".to_string(),
            model_id: "gpt-5.4".to_string(),
            requested_model: "gpt-5.4".to_string(),
            upstream_model: "gpt-5.4".to_string(),
            request_kind: RequestKind::Text,
            reasoning_effort: Some("medium".to_string()),
            success: true,
            http_status: Some(200),
            error_category: String::new(),
            error_message: String::new(),
            latency_ms: 1200,
            first_response_ms: Some(200),
            output_generation_ms: Some(1000),
            input_tokens: 1000,
            output_tokens: 80,
            total_tokens: 1080,
            cached_tokens: 750,
            reasoning_tokens: 10,
            estimated_cost_usd: 0.002,
            session_id: Some("sess_1".to_string()),
            thread_id: Some("11111111-2222-3333-4444-555555555555".to_string()),
            peer_ip: "127.0.0.1".to_string(),
            fallback_note: None,
            client_request_id: Some("client_req_test_1".to_string()),
            request_payload: None,
            response_payload: None,
            attempts_json: None,
        },
        30,
    )
    .expect("insert log");

    let page = query_request_logs_in_dir(
        dir.path(),
        &RequestLogQuery {
            page: 1,
            page_size: 20,
            ..Default::default()
        },
    )
    .expect("query");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].request_id, "req_test_1");

    let stats = query_stats_window_in_dir(dir.path(), now - 60_000, now + 60_000).expect("stats");
    assert_eq!(stats.totals.request_count, 1);
    assert_eq!(stats.totals.cached_tokens, 750);
    assert_eq!(stats.accounts.len(), 1);

    let live = query_capsule_live_metrics_in_dir(
        dir.path(),
        Some("11111111-2222-3333-4444-555555555555"),
    )
    .expect("live metrics");
    assert!((live.tokens_per_second.unwrap_or(0.0) - 80.0).abs() < 0.01);
    assert_eq!(live.cache_hit_rate, Some(75.0));
}

#[test]
fn stream_probe_and_capsule_scripts_are_valid() {
    let mut probe = StreamUsageProbe::new(Instant::now(), false);
    probe.observe(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hi\"}\n\n");
    probe.observe(b"data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":200,\"output_tokens\":40,\"total_tokens\":240,\"input_tokens_details\":{\"cached_tokens\":100}}}}\n\n");
    probe.finish();
    assert_eq!(probe.usage.input_tokens, 200);
    assert_eq!(probe.usage.cached_tokens, 100);
    assert_eq!(probe.usage.output_tokens, 40);
    assert!(probe.first_response_ms().is_some());
    assert!(probe.has_output());

    // HTTP 200 空流：只有空的 delta，没有文本/推理/工具输出，usage 全 0。
    let mut empty = StreamUsageProbe::new(Instant::now(), false);
    empty.observe(b"data: {\"choices\":[{\"delta\":{}}]}\n\n");
    empty.observe(b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n");
    empty.finish();
    assert!(!empty.has_output());
    assert_eq!(empty.usage.total_tokens, 0);

    let render_script = build_injection_script(&json!({ "action": "render", "fiveHourPercent": 88 }));
    assert!(render_script.contains("fiveHourPercent"));
    assert!(!render_script.contains("__WISHBOX_CAPSULE_PAYLOAD__"));

    let cleanup = build_cleanup_script();
    assert!(cleanup.contains("\"action\":\"cleanup\""));
}

#[test]
fn default_speed_tier_and_cli_launch_command_work() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (col, _) = mutate_collection_in_dir(dir.path(), |c| {
        assert_eq!(c.default_speed_tier, AccountSpeedTier::Standard);
        c.default_speed_tier = AccountSpeedTier::Fast;
        Ok(())
    })
    .expect("mutate speed");
    assert_eq!(col.default_speed_tier, AccountSpeedTier::Fast);
    assert_eq!(col.default_speed_tier.service_tier_wire(), Some("priority"));

    let cmd = super::commands::build_cli_launch_command(
        "http://127.0.0.1:1455/v1",
        "sk-wb-test'key",
        Some("/tmp/my project"),
        None,
    );
    assert!(cmd.starts_with("cd '/tmp/my project' && "));
    assert!(cmd.contains("OPENAI_BASE_URL='http://127.0.0.1:1455/v1'"));
    assert!(cmd.contains("OPENAI_API_KEY='sk-wb-test'\\''key'"));
    assert!(cmd.ends_with(" codex"));
}

fn mock_quota_profile(
    id: &str,
    plan: &str,
    five_hour: Option<u32>,
    weekly: Option<u32>,
    is_api_key: bool,
) -> AccountProfile {
    let mut detected_limits = Vec::new();
    if let Some(rem) = five_hour {
        detected_limits.push(DetectedLimit {
            window: "5h".to_string(),
            remaining_percent: Some(rem),
            label: Some("5小时".to_string()),
            ..Default::default()
        });
    }
    if let Some(rem) = weekly {
        detected_limits.push(DetectedLimit {
            window: "1w".to_string(),
            remaining_percent: Some(rem),
            label: Some("1周".to_string()),
            ..Default::default()
        });
    }
    AccountProfile {
        id: id.to_string(),
        alias: id.to_string(),
        note: String::new(),
        enabled: true,
        priority: 100,
        cooldown_until: None,
        quota_rule: QuotaRule::default(),
        summary: AuthSummary {
            email: Some(format!("{id}@example.com")),
            plan: Some(plan.to_string()),
            ..Default::default()
        },
        encrypted_auth_json: SecretEnvelope {
            v: 1,
            alg: "AES-256-GCM".to_string(),
            nonce: String::new(),
            ciphertext: String::new(),
        },
        api_config: is_api_key.then(|| ApiProviderConfig {
            provider_id: "ext".to_string(),
            base_url: "https://api.example.com/v1".to_string(),
            model: "gpt-5.4".to_string(),
            wire_api: "responses".to_string(),
        }),
        usage: UsageStats {
            detected_limits,
            ..Default::default()
        },
        route_health: RouteHealth::default(),
        source_device_name: None,
        source_device_ip: None,
        created_at: "2026-12-01T00:00:00Z".to_string(),
        updated_at: "2026-12-01T00:00:00Z".to_string(),
    }
}

#[test]
fn mixed_quota_windows_follow_all_routing_strategies() {
    let dir = tempfile::tempdir().unwrap();
    let mut col = load_collection_in_dir(dir.path()).unwrap();
    col.restrict_free_accounts = false;
    let now = now_ms();
    let mut weekly = mock_quota_profile("route-weekly", "plus", None, Some(88), false);
    weekly.summary.subscription_active_until = Some("2098-01-01T00:00:00Z".into());
    weekly.usage.detected_limits[0].window = "primary_window".into();
    weekly.usage.detected_limits[0].reset_at = Some("2097-01-01T00:00:00Z".into());
    weekly.usage.detected_limits.push(DetectedLimit {
        window: "5小时".into(),
        label: Some("专项额度 5小时".into()),
        remaining_percent: Some(0),
        reset_at: Some("2096-01-01T00:00:00Z".into()),
        ..Default::default()
    });
    let short = mock_quota_profile("route-short", "free", Some(30), None, false);
    let mut dual = mock_quota_profile("route-dual", "pro", Some(22), Some(100), false);
    dual.summary.subscription_active_until = Some("2099-01-01T00:00:00Z".into());
    dual.usage.detected_limits[0].reset_at = Some("2099-01-01T00:00:00Z".into());
    let unknown = mock_quota_profile("route-unknown", "plus", None, None, false);
    let exhausted = mock_quota_profile("route-exhausted", "enterprise", Some(0), Some(100), false);
    let profiles = [exhausted, unknown, weekly, short, dual];
    col.account_ids = profiles.iter().map(|p| p.id.clone()).collect();
    col.account_quota_floors.insert(
        "route-dual".into(),
        AccountQuotaFloors {
            hourly_percent: Some(20),
            weekly_percent: None,
        },
    );
    col.account_quota_floors.insert(
        "route-weekly".into(),
        AccountQuotaFloors {
            hourly_percent: Some(99),
            weekly_percent: None,
        },
    );

    let select = |col: &CodexServiceCollection, attempted: &_, is_image| {
        select_upstream_account_at(
            col,
            &col.api_keys[0],
            &profiles,
            "gpt-6.3",
            None,
            None,
            attempted,
            is_image,
            now,
        )
        .unwrap()
    };
    let cases = [
        (RoutingStrategy::Auto, "route-weekly"),
        (RoutingStrategy::Random, ""),
        (RoutingStrategy::SingleAccount, "route-weekly"),
        (RoutingStrategy::QuotaHighFirst, "route-weekly"),
        (RoutingStrategy::QuotaLowFirst, "route-dual"),
        (RoutingStrategy::PlanHighFirst, "route-dual"),
        (RoutingStrategy::PlanLowFirst, "route-short"),
        (RoutingStrategy::ExpirySoonFirst, "route-weekly"),
        (RoutingStrategy::FiveHourResetSoonFirst, "route-dual"),
        (RoutingStrategy::Custom, "route-short"),
    ];
    for (strategy, expected) in cases {
        col.routing_strategy = strategy;
        col.custom_routing_rules = match strategy {
            RoutingStrategy::SingleAccount | RoutingStrategy::Custom => vec![
                CustomRoutingRule {
                    account_id: "route-exhausted".into(),
                    priority: 300,
                    weight: 100,
                    is_backup: false,
                    is_preferred: true,
                },
                CustomRoutingRule {
                    account_id: "route-weekly".into(),
                    priority: 300,
                    weight: 100,
                    is_backup: true,
                    is_preferred: true,
                },
                CustomRoutingRule {
                    account_id: "route-short".into(),
                    priority: 200,
                    weight: 200,
                    is_backup: false,
                    is_preferred: false,
                },
            ],
            _ => Vec::new(),
        };
        for is_image in [false, true] {
            let picked = select(&col, &Default::default(), is_image);
            if strategy == RoutingStrategy::Random {
                assert_ne!(picked.id, "route-exhausted");
            } else {
                assert_eq!(picked.id, expected, "{strategy:?}, image={is_image}");
            }
            let attempted = ["route-unknown", "route-short", "route-dual"]
                .map(str::to_string)
                .into_iter()
                .collect();
            assert_eq!(
                select(&col, &attempted, is_image).id,
                "route-weekly",
                "{strategy:?}"
            );
        }
    }
}

#[test]
fn quota_priority_ranks_reset_windows_with_current_headroom() {
    let dir = tempfile::tempdir().unwrap();
    let mut col = load_collection_in_dir(dir.path()).unwrap();
    let mut reset = mock_quota_profile("rank-reset", "plus", Some(0), Some(100), false);
    reset.usage.detected_limits[0].reset_at = Some("2020-01-01T00:00:00Z".into());
    let mut future = mock_quota_profile("rank-future", "plus", Some(25), Some(100), false);
    future.usage.detected_limits[0].reset_at = Some("2099-01-01T00:00:00Z".into());
    let unknown = mock_quota_profile("rank-unknown", "plus", None, None, false);
    let profiles = [unknown, reset, future];
    col.account_ids = profiles.iter().map(|p| p.id.clone()).collect();
    for (strategy, expected) in [
        (RoutingStrategy::QuotaHighFirst, "rank-reset"),
        (RoutingStrategy::QuotaLowFirst, "rank-future"),
        (RoutingStrategy::FiveHourResetSoonFirst, "rank-future"),
    ] {
        col.routing_strategy = strategy;
        let picked = select_upstream_account_at(
            &col,
            &col.api_keys[0],
            &profiles,
            "gpt-6.3",
            None,
            None,
            &Default::default(),
            false,
            now_ms(),
        )
        .unwrap();
        assert_eq!(picked.id, expected, "{strategy:?}");
    }
}

#[test]
fn intelligent_balance_rotates_real_dispatches_and_respects_concurrency() {
    let dir = tempfile::tempdir().unwrap();
    let mut col = load_collection_in_dir(dir.path()).unwrap();
    col.routing_strategy = RoutingStrategy::Auto;
    col.max_account_concurrency = 1;
    let profiles = [
        mock_quota_profile("rotate-weekly", "plus", None, Some(100), false),
        mock_quota_profile("rotate-dual", "plus", Some(99), Some(100), false),
        mock_quota_profile("rotate-low", "plus", None, Some(88), false),
    ];
    col.account_ids = profiles.iter().map(|p| p.id.clone()).collect();
    let attempted = Default::default();
    let select = |reserve| {
        if reserve {
            let (p, connection) = reserve_upstream_account(
                &col,
                &col.api_keys[0],
                &profiles,
                "gpt-6.3",
                None,
                None,
                &attempted,
                false,
            )
            .unwrap();
            drop(connection);
            p.id
        } else {
            select_upstream_account_at(
                &col,
                &col.api_keys[0],
                &profiles,
                "gpt-6.3",
                None,
                None,
                &attempted,
                false,
                now_ms(),
            )
            .unwrap()
            .id
        }
    };
    assert_eq!(select(false), "rotate-weekly");
    assert_eq!(select(false), "rotate-weekly");
    for expected in ["rotate-weekly", "rotate-dual"].into_iter().cycle().take(6) {
        assert_eq!(select(true), expected);
    }

    let barrier = std::sync::Barrier::new(profiles.len());
    let picked = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..profiles.len())
            .map(|_| {
                scope.spawn(|| {
                    let result = reserve_upstream_account(
                        &col,
                        &col.api_keys[0],
                        &profiles,
                        "gpt-6.3",
                        None,
                        None,
                        &attempted,
                        false,
                    );
                    barrier.wait();
                    result.map(|(profile, _connection)| profile.id)
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap().unwrap())
            .collect::<std::collections::HashSet<_>>()
    });
    assert_eq!(picked.len(), profiles.len());
}

#[test]
fn pool_quota_overview_sums_five_hour_and_weekly_percents_instead_of_averaging() {
    let dir = tempfile::tempdir().expect("tempdir");
    // 场景 1：两个 100% 账号，5h 和周均应汇总为 200%
    let mut col = load_collection_in_dir(dir.path()).expect("load collection");
    col.account_ids = vec!["a1".to_string(), "a2".to_string(), "a1".to_string()];
    let profiles = vec![
        mock_quota_profile("a1", "plus", Some(100), Some(100), false),
        mock_quota_profile("a2", "plus", Some(100), Some(100), false),
    ];
    let overview = compute_pool_quota_overview(&col, &profiles);
    assert_eq!(overview.total_accounts, 2);
    assert_eq!(overview.five_hour_remaining_percent, Some(200.0));
    assert_eq!(overview.weekly_remaining_percent, Some(200.0));
    assert_eq!(overview.plans.len(), 1);
    assert_eq!(overview.plans[0].five_hour_remaining_percent, Some(200.0));
    assert_eq!(overview.plans[0].weekly_remaining_percent, Some(200.0));

    // 场景 2：4 个号中 1 个周 64%、3 个周 0% 且均无 5h 数据，应汇总为周 64%、5h 为 None（而非均值 16%）
    col.account_ids = vec![
        "p1".to_string(),
        "p2".to_string(),
        "p3".to_string(),
        "p4".to_string(),
    ];
    let four_profiles = vec![
        mock_quota_profile("p1", "plus", None, Some(64), false),
        mock_quota_profile("p2", "plus", None, Some(0), false),
        mock_quota_profile("p3", "plus", None, Some(0), false),
        mock_quota_profile("p4", "plus", None, Some(0), false),
    ];
    let overview_four = compute_pool_quota_overview(&col, &four_profiles);
    assert_eq!(overview_four.total_accounts, 4);
    assert_eq!(overview_four.available_accounts, 1);
    assert_eq!(overview_four.five_hour_remaining_percent, None);
    assert_eq!(overview_four.weekly_remaining_percent, Some(64.0));
    assert_eq!(overview_four.plans[0].five_hour_remaining_percent, None);
    assert_eq!(overview_four.plans[0].weekly_remaining_percent, Some(64.0));

    // 场景 3：多套餐混合 + API 源（不计入 5h/周累加）
    col.account_ids = vec![
        "plus1".to_string(),
        "plus2".to_string(),
        "pro1".to_string(),
        "api1".to_string(),
    ];
    let mixed_profiles = vec![
        mock_quota_profile("plus1", "plus", Some(80), Some(100), false),
        mock_quota_profile("plus2", "plus", Some(60), Some(22), false),
        mock_quota_profile("pro1", "pro", Some(100), Some(95), false),
        mock_quota_profile("api1", "plus", Some(100), Some(100), true),
    ];
    let mixed = compute_pool_quota_overview(&col, &mixed_profiles);
    assert_eq!(mixed.total_accounts, 4);
    assert_eq!(mixed.five_hour_remaining_percent, Some(240.0));
    assert_eq!(mixed.weekly_remaining_percent, Some(217.0));
    let plus = mixed.plans.iter().find(|p| p.plan == "PLUS").expect("PLUS plan");
    assert_eq!(plus.five_hour_remaining_percent, Some(140.0));
    assert_eq!(plus.weekly_remaining_percent, Some(122.0));
    let pro = mixed.plans.iter().find(|p| p.plan == "PRO").expect("PRO plan");
    assert_eq!(pro.five_hour_remaining_percent, Some(100.0));
    assert_eq!(pro.weekly_remaining_percent, Some(95.0));
    let api = mixed.plans.iter().find(|p| p.plan == "API_KEY").expect("API_KEY plan");
    assert_eq!(api.five_hour_remaining_percent, None);
    assert_eq!(api.weekly_remaining_percent, None);
}

#[test]
fn codex_oauth_preserves_sticky_routing_headers_and_strips_hop_by_hop() {
    use super::gateway::{
        ClientProtocol, extract_request_identities, prepare_codex_oauth_upstream_request,
    };

    let client_headers = vec![
        ("authorization".to_string(), "Bearer sk-wb-local".to_string()),
        ("host".to_string(), "127.0.0.1:1455".to_string()),
        ("cookie".to_string(), "secret=1".to_string()),
        ("chatgpt-account-id".to_string(), "spoofed".to_string()),
        ("connection".to_string(), "keep-alive, x-custom-hop".to_string()),
        ("x-custom-hop".to_string(), "drop-me".to_string()),
        ("x-forwarded-for".to_string(), "10.0.0.1".to_string()),
        ("cf-ray".to_string(), "abc-LAX".to_string()),
        ("x-wishbox-internal".to_string(), "drop".to_string()),
        ("x-codex-turn-state".to_string(), "ts_opaque_token_123".to_string()),
        ("session-id".to_string(), "01A24A29-Session".to_string()),
        ("thread-id".to_string(), "01A24A29-Thread".to_string()),
        ("x-client-request-id".to_string(), "01A24A29-Req".to_string()),
        ("x-codex-window-id".to_string(), "01A24A29-Thread:0".to_string()),
        (
            "x-codex-turn-metadata".to_string(),
            r#"{"prompt_cache_key":"01A24A29-Cache","turn_id":"t1"}"#.to_string(),
        ),
        ("x-codex-beta-features".to_string(), "feature_a".to_string()),
        ("x-codex-installation-id".to_string(), "inst-uuid".to_string()),
        ("x-codex-routing-hint".to_string(), "model=stale-alias".to_string()),
        ("openai-beta".to_string(), "responses=experimental".to_string()),
        ("originator".to_string(), "Codex Desktop".to_string()),
        ("user-agent".to_string(), "Codex Desktop/26.1120".to_string()),
        ("version".to_string(), "26.1120.50957".to_string()),
    ];
    let body = json!({
        "model": "gpt-6.2-sol",
        "instructions": "Be precise.",
        "prompt_cache_key": "01A24A29-Cache",
        "input": [{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }],
        "stream": true,
        "store": false
    });

    let identities = extract_request_identities(&client_headers, &body);
    assert_eq!(identities.raw_session_id.as_deref(), Some("01A24A29-Session"));
    assert_eq!(identities.raw_thread_id.as_deref(), Some("01A24A29-Thread"));
    assert_eq!(identities.prompt_cache_key.as_deref(), Some("01A24A29-Cache"));
    assert_eq!(identities.incoming_turn_states, vec!["ts_opaque_token_123"]);
    assert_eq!(identities.session_id.as_deref(), Some("01a24a29-session"));
    assert_eq!(identities.thread_id.as_deref(), Some("01a24a29-thread"));

    let (out_headers, out_body, accept) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &body,
        &client_headers,
        &identities,
        "primary",
        "acc-1",
        "gpt-6.2-sol",
        AccountSpeedTier::Fast,
        false,
    )
    .expect("prepare oauth request");

    assert_eq!(accept, "text/event-stream");
    let find = |k: &str| out_headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    // 必须透传的粘性路由与会话缓存头（严格保留原始大小写值）
    assert_eq!(find("x-codex-turn-state"), Some("ts_opaque_token_123"));
    assert_eq!(find("session-id"), Some("01A24A29-Session"));
    assert_eq!(find("thread-id"), Some("01A24A29-Thread"));
    assert_eq!(find("x-client-request-id"), Some("01A24A29-Req"));
    assert_eq!(find("x-codex-window-id"), Some("01A24A29-Thread:0"));
    assert!(find("x-codex-turn-metadata").is_some());
    assert_eq!(find("x-codex-beta-features"), Some("feature_a"));
    assert_eq!(find("x-codex-installation-id"), Some("inst-uuid"));
    assert_eq!(find("openai-beta"), Some("responses=experimental"));
    assert_eq!(find("originator"), Some("Codex Desktop"));
    assert_eq!(find("user-agent"), Some("Codex Desktop/26.1120"));
    assert_eq!(find("version"), Some("26.1120.50957"));
    // 路由提示头必须按最终模型与 service_tier 刷新，覆盖旧客户端别名提示
    assert_eq!(find("x-codex-routing-hint"), Some("model=gpt-6.2-sol;tier=priority"));
    assert_eq!(out_body["service_tier"], "priority");
    assert_eq!(out_body["prompt_cache_key"], "01A24A29-Cache");

    // 必须剔除的敏感头、hop-by-hop 头与入口代理头
    for forbidden in [
        "authorization",
        "host",
        "cookie",
        "chatgpt-account-id",
        "connection",
        "x-custom-hop",
        "x-forwarded-for",
        "cf-ray",
        "x-wishbox-internal",
    ] {
        assert_eq!(find(forbidden), None, "header {forbidden} should be stripped");
    }

    // 仅在 x-codex-turn-metadata 中携带 prompt_cache_key 时，应自动回填到顶层 prompt_cache_key
    let meta_only_headers = vec![(
        "x-codex-turn-metadata".to_string(),
        r#"{"prompt_cache_key":"MetaOnly-Cache-Key"}"#.to_string(),
    )];
    let meta_only_body = json!({
        "model": "gpt-6.2-sol",
        "input": [{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }],
        "stream": true
    });
    let meta_identities = extract_request_identities(&meta_only_headers, &meta_only_body);
    let (meta_out_headers, meta_out_body, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &meta_only_body,
        &meta_only_headers,
        &meta_identities,
        "primary",
        "acc-1",
        "gpt-6.2-sol",
        AccountSpeedTier::default(),
        false,
    )
    .expect("prepare meta-only request");
    assert_eq!(meta_out_body["prompt_cache_key"], "MetaOnly-Cache-Key");
    assert_eq!(
        meta_out_headers
            .iter()
            .find(|(n, _)| n == "session-id")
            .map(|(_, v)| v.as_str()),
        Some("MetaOnly-Cache-Key")
    );
}

#[test]
fn legacy_session_id_and_cross_account_turn_state_stripping_work() {
    use super::gateway::{
        ClientProtocol, extract_request_identities, prepare_codex_oauth_upstream_request,
        should_strip_turn_state_for_account,
    };

    // 旧客户端仅传下划线 session_id 且不带 prompt_cache_key / originator
    let headers = vec![
        ("session_id".to_string(), "legacy-sess-99".to_string()),
        ("x-codex-turn-state".to_string(), "ts_from_acc_a".to_string()),
        (
            "x-codex-turn-metadata".to_string(),
            r#"{"turn_id":"t2","x-codex-turn-state":"ts_from_acc_a"}"#.to_string(),
        ),
    ];
    let body = json!({
        "model": "gpt-6.2-sol",
        "input": "hello",
        "client_metadata": {
            "x-codex-turn-state": "ts_from_acc_a",
            "x-codex-turn-metadata": r#"{"turn_id":"t2","x-codex-turn-state":"ts_from_acc_a"}"#
        }
    });
    let ids = extract_request_identities(&headers, &body);
    let (out_headers, out_body, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &body,
        &headers,
        &ids,
        "primary",
        "acc-b",
        "gpt-6.2-sol",
        AccountSpeedTier::Standard,
        true,
    )
    .expect("prepare with turn-state strip");

    let find = |k: &str| out_headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    // 下划线 session_id 规范化为 session-id 并同步回填 prompt_cache_key，originator 兜底为 codex_cli_rs
    assert_eq!(find("session_id"), None);
    assert_eq!(find("session-id"), Some("legacy-sess-99"));
    assert_eq!(out_body["prompt_cache_key"], "legacy-sess-99");
    assert_eq!(find("originator"), Some("codex_cli_rs"));
    assert_eq!(find("x-codex-routing-hint"), Some("model=gpt-6.2-sol"));

    // 跨账号切换时，所有位置的 x-codex-turn-state 必须彻底剥离，同时保留其他 metadata 字段
    assert_eq!(find("x-codex-turn-state"), None);
    let hdr_meta: serde_json::Value =
        serde_json::from_str(find("x-codex-turn-metadata").expect("turn metadata header"))
            .expect("valid header meta json");
    assert_eq!(hdr_meta["turn_id"], "t2");
    assert!(hdr_meta.get("x-codex-turn-state").is_none());
    assert!(out_body["client_metadata"].get("x-codex-turn-state").is_none());
    let body_meta: serde_json::Value = serde_json::from_str(
        out_body["client_metadata"]["x-codex-turn-metadata"]
            .as_str()
            .expect("body turn metadata str"),
    )
    .expect("valid body meta json");
    assert_eq!(body_meta["turn_id"], "t2");
    assert!(body_meta.get("x-codex-turn-state").is_none());

    // 校验跨账号剥离判定（同账号 401 刷新重试不剥离；切号/故障转移/已知异主均剥离）
    assert!(!should_strip_turn_state_for_account("acc-a", Some("acc-a"), Some("acc-a"), false));
    assert!(!should_strip_turn_state_for_account("acc-a", None, None, false));
    assert!(should_strip_turn_state_for_account("acc-b", Some("acc-a"), None, false));
    assert!(should_strip_turn_state_for_account("acc-b", None, Some("acc-a"), false));
    assert!(should_strip_turn_state_for_account("acc-b", None, None, true));
}

#[test]
fn claude_and_chat_requests_derive_stable_prompt_cache_key_and_strip_claude_headers() {
    use super::gateway::{
        ClientProtocol, extract_request_identities, prepare_codex_oauth_upstream_request,
    };

    let claude_headers = vec![
        ("x-claude-code-session-id".to_string(), "cc-sess-42".to_string()),
        ("x-claude-code-agent-id".to_string(), "main".to_string()),
        ("anthropic-version".to_string(), "2023-06-01".to_string()),
        ("anthropic-beta".to_string(), "prompt-caching-2024-07-31".to_string()),
    ];
    let claude_body = json!({
        "model": "claude-sonnet-4-5",
        "system": "You are a coder.",
        "messages": [{ "role": "user", "content": "hi" }]
    });
    let ids = extract_request_identities(&claude_headers, &claude_body);
    assert!(ids.claude_cache_scope.is_some());

    let (h1, b1, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::AnthropicMessages,
        &claude_body,
        &claude_headers,
        &ids,
        "key-1",
        "acc-1",
        "gpt-5.4",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("claude req 1");
    let (_, b2, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::AnthropicMessages,
        &claude_body,
        &claude_headers,
        &ids,
        "key-1",
        "acc-1",
        "gpt-5.4",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("claude req 2");
    let (_, b_other_acc, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::AnthropicMessages,
        &claude_body,
        &claude_headers,
        &ids,
        "key-1",
        "acc-2",
        "gpt-5.4",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("claude req other acc");

    let k1 = b1["prompt_cache_key"].as_str().expect("claude cache key");
    assert!(!k1.is_empty());
    assert_eq!(k1, b2["prompt_cache_key"].as_str().unwrap());
    assert_ne!(k1, b_other_acc["prompt_cache_key"].as_str().unwrap());
    assert_eq!(
        h1.iter().find(|(k, _)| k == "session-id").map(|(_, v)| v.as_str()),
        Some(k1)
    );
    assert!(!h1.iter().any(|(k, _)| k.starts_with("x-claude-code-")));
    assert!(!h1.iter().any(|(k, _)| k.starts_with("anthropic-")));
}

#[test]
fn oauth_reasoning_and_compact_preserve_official_wire_contract() {
    use super::gateway::{
        ClientProtocol, extract_request_identities, prepare_codex_oauth_upstream_request,
        sanitize_codex_oauth_reasoning,
    };

    use base64::Engine as _;
    let mut fernet_raw = vec![0x42u8; 73];
    fernet_raw[0] = 0x80;
    fernet_raw[1..9].fill(0);
    let valid_fernet = base64::engine::general_purpose::URL_SAFE.encode(fernet_raw);

    let mut body = json!({
        "store": false,
        "input": [
            {
                "type": "reasoning",
                "summary": [{ "type": "summary_text", "text": "kept" }],
                "content": [],
                "encrypted_content": valid_fernet
            },
            {
                "type": "reasoning",
                "id": "rs_invalid_orphan",
                "summary": [],
                "content": [{ "type": "reasoning_text", "text": "migrated thought" }],
                "encrypted_content": "gAAAA_invalid_short"
            },
            {
                "type": "reasoning",
                "content": null
            }
        ]
    });
    sanitize_codex_oauth_reasoning(&mut body);
    // 空数组 content: [] 必须保持为 []，合法 Fernet encrypted_content 保留
    assert_eq!(body["input"][0]["content"], json!([]));
    assert_eq!(body["input"][0]["encrypted_content"], valid_fernet);
    // 非空 reasoning_text 在 summary 为空时迁移到 summary，再将 content 置为 []；非法 encrypted_content 与孤儿 id 被剥离
    assert_eq!(body["input"][1]["summary"][0]["type"], "summary_text");
    assert_eq!(body["input"][1]["summary"][0]["text"], "migrated thought");
    assert_eq!(body["input"][1]["content"], json!([]));
    assert!(body["input"][1].get("encrypted_content").is_none());
    assert!(body["input"][1].get("id").is_none());
    assert_eq!(body["input"][2]["content"], serde_json::Value::Null);

    // /v1/responses/compact 不应强制注入 stream: true，且 Accept 为 application/json
    let compact_body = json!({
        "model": "gpt-6.2-sol",
        "stream": true,
        "input": []
    });
    let ids = extract_request_identities(&[], &compact_body);
    let (_, out_compact, accept) = prepare_codex_oauth_upstream_request(
        ClientProtocol::ResponsesCompact,
        &compact_body,
        &[],
        &ids,
        "primary",
        "acc-1",
        "gpt-6.2-sol",
        AccountSpeedTier::Fast,
        false,
    )
    .expect("prepare compact");
    assert_eq!(accept, "application/json");
    assert!(out_compact.get("stream").is_none());
    assert!(out_compact.get("service_tier").is_none());
    assert_eq!(out_compact["instructions"], "");
}

#[test]
fn downstream_response_headers_forward_turn_state_and_filter_hop_by_hop() {
    use super::gateway::collect_downstream_response_headers;
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

    let mut upstream = HeaderMap::new();
    upstream.insert("x-codex-turn-state", HeaderValue::from_static("ts_resp_xyz"));
    upstream.insert("x-oai-request-id", HeaderValue::from_static("req_abc"));
    upstream.insert("x-models-etag", HeaderValue::from_static("etag-1"));
    upstream.insert("retry-after", HeaderValue::from_static("12"));
    upstream.insert("content-length", HeaderValue::from_static("999"));
    upstream.insert("content-encoding", HeaderValue::from_static("gzip"));
    upstream.insert("content-type", HeaderValue::from_static("text/event-stream"));
    upstream.insert("transfer-encoding", HeaderValue::from_static("chunked"));
    upstream.insert("set-cookie", HeaderValue::from_static("sid=secret"));
    upstream.insert("date", HeaderValue::from_static("Sun, 06 Dec 2026 12:00:00 GMT"));
    upstream.insert("server", HeaderValue::from_static("cloudflare"));
    upstream.insert("connection", HeaderValue::from_static("keep-alive, x-drop-conn"));
    upstream.insert(
        HeaderName::from_static("x-drop-conn"),
        HeaderValue::from_static("1"),
    );
    upstream.insert("access-control-allow-origin", HeaderValue::from_static("https://evil"));

    let forwarded = collect_downstream_response_headers(&upstream);
    let find = |k: &str| {
        forwarded
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(k))
            .map(|h| h.value.as_str())
    };
    assert_eq!(find("x-codex-turn-state"), Some("ts_resp_xyz"));
    assert_eq!(find("x-oai-request-id"), Some("req_abc"));
    assert_eq!(find("x-models-etag"), Some("etag-1"));
    assert_eq!(find("retry-after"), Some("12"));
    for blocked in [
        "content-length",
        "content-encoding",
        "content-type",
        "transfer-encoding",
        "set-cookie",
        "date",
        "server",
        "connection",
        "x-drop-conn",
        "access-control-allow-origin",
    ] {
        assert_eq!(find(blocked), None, "response header {blocked} should be blocked");
    }
}

#[test]
fn stream_probe_handles_large_completed_line_and_captures_metadata_turn_state() {
    let mut probe = StreamUsageProbe::new(Instant::now(), false);
    probe.observe(
        b"event: response.metadata\ndata: {\"type\":\"response.metadata\",\"headers\":{\"X-Codex-Turn-State\":\"ts_meta_777\"}}\n\n",
    );
    assert_eq!(probe.take_observed_turn_states(), vec!["ts_meta_777"]);
    assert!(probe.take_observed_turn_states().is_empty());

    // 构造超过旧 256KB 上限（~400KB）的 response.completed 单行，验证分块读取不会丢失 cached_tokens
    let big_blob = "A".repeat(400 * 1024);
    let line = format!(
        "data: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_big\",\"output\":[{{\"type\":\"reasoning\",\"encrypted_content\":\"{big_blob}\"}}],\"usage\":{{\"input_tokens\":200000,\"output_tokens\":120,\"total_tokens\":200120,\"input_tokens_details\":{{\"cached_tokens\":198400}}}}}}}}\n\n"
    );
    for chunk in line.as_bytes().chunks(8192) {
        probe.observe(chunk);
    }
    probe.finish();
    assert_eq!(probe.usage.input_tokens, 200_000);
    assert_eq!(probe.usage.cached_tokens, 198_400);
    assert_eq!(probe.usage.output_tokens, 120);
}

#[test]
fn inbound_zstd_request_body_decodes_and_enforces_limit() {
    use super::gateway::decode_inbound_request_body;

    let original = br#"{"model":"gpt-6.2-sol","prompt_cache_key":"k1","input":"hello world"}"#;
    let compressed = zstd::stream::encode_all(std::io::Cursor::new(original), 3).expect("zstd");
    let headers = vec![("content-encoding".to_string(), "zstd".to_string())];
    let decoded = decode_inbound_request_body(&compressed, &headers, 1024).expect("decode zstd");
    assert_eq!(decoded, original);

    let too_large = decode_inbound_request_body(&compressed, &headers, 10);
    assert_eq!(too_large.unwrap_err().0, 413);

    let unsupported = decode_inbound_request_body(
        original,
        &[("content-encoding".to_string(), "lz4".to_string())],
        1024,
    );
    assert_eq!(unsupported.unwrap_err().0, 415);
}

#[test]
fn persistent_session_affinity_and_turn_state_routing_work() {
    use super::routing::{
        hydrate_session_affinity, lookup_turn_state_owner, record_turn_state_owner,
        select_upstream_account,
    };
    use std::collections::HashSet;

    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load col");
    col.account_ids = vec!["acct_a".to_string(), "acct_b".to_string()];
    col.routing_strategy = RoutingStrategy::QuotaHighFirst;
    let profiles = vec![
        mock_quota_profile("acct_a", "plus", Some(20), Some(20), false),
        mock_quota_profile("acct_b", "plus", Some(95), Some(95), false),
    ];

    // SQLite 持久化亲和：写入 -> 模拟重启后从 SQLite 回源 -> 命中低额度但已绑定的 acct_a
    let sess_key = format!("sess_persist_{}", uuid::Uuid::new_v4().simple());
    let future_exp = now_ms() + 3_600_000;
    save_session_affinity_in_dir(dir.path(), &sess_key, "acct_a", future_exp);
    let loaded = load_session_affinity_in_dir(dir.path(), &sess_key, now_ms()).expect("loaded");
    assert_eq!(loaded.0, "acct_a");
    hydrate_session_affinity(&sess_key, &loaded.0, loaded.1);

    let picked = select_upstream_account(
        &col,
        &col.api_keys[0],
        &profiles,
        "gpt-6.2-sol",
        Some(&sess_key),
        None,
        &HashSet::new(),
        false,
    )
    .expect("select via persisted affinity");
    assert_eq!(picked.id, "acct_a");

    // turn-state 归属优先于策略与普通会话亲和
    let ts_tok = format!("ts_owner_{}", uuid::Uuid::new_v4().simple());
    record_turn_state_owner(&ts_tok, "acct_a");
    assert_eq!(lookup_turn_state_owner(&ts_tok).as_deref(), Some("acct_a"));
    let picked_ts = select_upstream_account(
        &col,
        &col.api_keys[0],
        &profiles,
        "gpt-6.2-sol",
        Some("unrelated_session"),
        Some("acct_a"),
        &HashSet::new(),
        false,
    )
    .expect("select via turn state owner");
    assert_eq!(picked_ts.id, "acct_a");

    // 过期亲和记录应自动清理并返回 None
    let expired_key = format!("sess_expired_{}", uuid::Uuid::new_v4().simple());
    save_session_affinity_in_dir(dir.path(), &expired_key, "acct_a", now_ms() - 1000);
    assert!(load_session_affinity_in_dir(dir.path(), &expired_key, now_ms()).is_none());
}

#[test]
fn upstream_client_pool_reuses_and_falls_back_to_http1_after_repeated_h2_failures() {
    use super::gateway::{get_or_build_upstream_client, invalidate_upstream_client};

    let acct = format!("pool_acct_{}", uuid::Uuid::new_v4().simple());
    let (client1, key1) = get_or_build_upstream_client(&acct, None, 10_000, 60_000).expect("c1");
    let (_, key2) = get_or_build_upstream_client(&acct, None, 10_000, 60_000).expect("c2");
    assert_eq!(key1, key2);

    // 真实 loopback 服务端校验 keep-alive 复用与 x-codex-turn-state 响应头回传
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind mock server");
    let addr = server.server_addr().to_ip().expect("ip addr");
    let handle = std::thread::spawn(move || {
        for turn in 1..=2 {
            let req = server.recv().expect("recv req");
            let got_ts = req
                .headers()
                .iter()
                .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case("x-codex-turn-state"))
                .map(|h| h.value.as_str().to_string());
            if turn == 2 {
                assert_eq!(got_ts.as_deref(), Some("ts_mock_sticky_1"));
            }
            let mut resp = tiny_http::Response::from_string(format!("{{\"turn\":{turn}}}"));
            resp.add_header(
                tiny_http::Header::from_bytes("x-codex-turn-state", "ts_mock_sticky_1").unwrap(),
            );
            let _ = req.respond(resp);
        }
    });

    let url = format!("http://{addr}/responses");
    let r1 = client1.post(&url).body("{}").send().expect("r1");
    let ts1 = r1
        .headers()
        .get("x-codex-turn-state")
        .and_then(|v| v.to_str().ok())
        .expect("turn state header")
        .to_string();
    assert_eq!(ts1, "ts_mock_sticky_1");
    let _ = r1.text();

    let (client_reused, _) = get_or_build_upstream_client(&acct, None, 10_000, 60_000).expect("c3");
    let r2 = client_reused
        .post(&url)
        .header("x-codex-turn-state", &ts1)
        .body("{}")
        .send()
        .expect("r2");
    assert_eq!(r2.status().as_u16(), 200);
    let _ = r2.text();
    handle.join().expect("server thread");

    // 连续两次 HTTP/2 故障后应切换为 http1_only 降级池
    invalidate_upstream_client(&key1, true);
    let (_, key_after_1) = get_or_build_upstream_client(&acct, None, 10_000, 60_000).expect("c4");
    assert_eq!(key_after_1, key1);
    invalidate_upstream_client(&key_after_1, true);
    let (_, key_after_2) = get_or_build_upstream_client(&acct, None, 10_000, 60_000).expect("c5");
    assert_ne!(key_after_2, key1);
    invalidate_upstream_client(&key_after_2, false);
}

#[test]
fn network_and_request_scoped_errors_do_not_cool_account() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load collection");
    let id = "cool-test-net-only";
    col.account_ids = vec![id.to_string()];
    let profiles = vec![mock_quota_profile(id, "plus", Some(80), Some(80), false)];
    let t0 = 1_900_000_000_000_i64;

    // 共享网络错误、流中断、400/404/422 请求级错误均不写入冷却
    assert!(!mark_account_failure_at(
        id,
        None,
        "network_error",
        "connection reset",
        false,
        DEFAULT_TRANSIENT_COOLDOWN_MS,
        FailureCooldownOptions::default(),
        t0,
    ));
    assert!(!mark_account_failure_at(
        id,
        Some(400),
        "upstream_http_error",
        "model is not supported",
        false,
        DEFAULT_TRANSIENT_COOLDOWN_MS,
        FailureCooldownOptions::default(),
        t0,
    ));
    assert!(!mark_account_failure_at(
        id,
        Some(404),
        "upstream_http_error",
        "not found",
        false,
        DEFAULT_TRANSIENT_COOLDOWN_MS,
        FailureCooldownOptions::default(),
        t0,
    ));
    assert!(!mark_account_failure_at(
        id,
        Some(422),
        "upstream_http_error",
        "invalid payload",
        false,
        DEFAULT_TRANSIENT_COOLDOWN_MS,
        FailureCooldownOptions::default(),
        t0,
    ));

    let list = build_account_health_list_at(&col, &profiles, t0 + 100);
    assert_eq!(list.len(), 1);
    assert!(list[0].available);
    assert_eq!(list[0].consecutive_failures, 0);
    assert_eq!(list[0].cooldown_remaining_ms, 0);
    assert_eq!(list[0].last_failure_status, None);
}

#[test]
fn soft_cooldown_auto_expires_and_allows_soft_fallback_when_pool_has_no_healthy_account() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load collection");
    let a = "cool-test-soft-a";
    let b = "cool-test-soft-b";
    let exhausted = "cool-test-soft-exhausted";
    col.account_ids = vec![a.to_string(), b.to_string(), exhausted.to_string()];
    let api_key = col.api_keys[0].clone();
    let profiles = vec![
        mock_quota_profile(a, "plus", None, Some(60), false),
        mock_quota_profile(b, "plus", None, Some(50), false),
        mock_quota_profile(exhausted, "plus", None, Some(0), false),
    ];
    let t0 = 1_900_001_000_000_i64;

    // a 收到一次 502 -> 3s 软冷却；有健康号 b 时优先切到 b
    assert!(mark_account_failure_at(
        a,
        Some(502),
        "upstream_overloaded",
        "bad gateway",
        false,
        DEFAULT_TRANSIENT_COOLDOWN_MS,
        FailureCooldownOptions::default(),
        t0,
    ));
    let picked = select_upstream_account_at(
        &col,
        &api_key,
        &profiles,
        "gpt-6.2-sol",
        None,
        None,
        &std::collections::HashSet::new(),
        false,
        t0 + 1_000,
    )
    .expect("should pick healthy account b");
    assert_eq!(picked.id, b);

    // b 收到一次 401 -> 60s 软冷却；池中无健康号时 soft_fallback 应优先放行剩余冷却更短的 a（而不是返回 503）
    assert!(mark_account_failure_at(
        b,
        Some(401),
        "auth_error",
        "unauthorized",
        false,
        DEFAULT_TRANSIENT_COOLDOWN_MS,
        FailureCooldownOptions::default(),
        t0,
    ));
    let fallback = select_upstream_account_at(
        &col,
        &api_key,
        &profiles,
        "gpt-6.2-sol",
        None,
        None,
        &std::collections::HashSet::new(),
        false,
        t0 + 1_000,
    )
    .expect("soft_fallback should bypass soft cooldown");
    assert_eq!(fallback.id, a);

    // a 的 3s 冷却自然到期后，build_account_health_list_at 自动清理残留失败字段（含 last_failure_status）
    let after_a_expiry = build_account_health_list_at(&col, &profiles, t0 + 3_500);
    let ha = after_a_expiry.iter().find(|h| h.account_id == a).expect("ha");
    assert!(ha.available);
    assert_eq!(ha.consecutive_failures, 0);
    assert_eq!(ha.cooldown_remaining_ms, 0);
    assert_eq!(ha.last_failure_status, None);
    assert_eq!(ha.last_failure_category, None);
    assert_eq!(ha.last_failure_message, None);

    // b 收到成功或 recover 后，last_failure_status 必须清空
    recover_accounts(&[b.to_string()]);
    let after_b_recover = build_account_health_list_at(&col, &profiles, t0 + 4_000);
    let hb = after_b_recover.iter().find(|h| h.account_id == b).expect("hb");
    assert!(hb.available);
    assert_eq!(hb.last_failure_status, None);
    assert_eq!(hb.consecutive_failures, 0);
}

#[test]
fn confirmed_quota_cooldown_blocks_even_when_cooling_disabled_and_clears_after_fresh_probe() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load collection");
    let id = "cool-test-confirmed-quota";
    col.account_ids = vec![id.to_string()];
    col.disable_cooling = true;
    let api_key = col.api_keys[0].clone();
    let profiles = vec![mock_quota_profile(id, "plus", None, Some(40), false)];
    let t0 = 1_900_002_000_000_i64;

    assert!(mark_account_failure_at(
        id,
        Some(429),
        "quota_exhausted",
        "usage limit reached",
        true,
        DEFAULT_TRANSIENT_COOLDOWN_MS,
        FailureCooldownOptions {
            retry_after_ms: Some(120_000),
            confirmed_quota: true,
            transient_rate_limit: false,
        },
        t0,
    ));

    // disable_cooling = true 也不能绕过确认额度耗尽的硬冷却
    let err = select_upstream_account_at(
        &col,
        &api_key,
        &profiles,
        "gpt-6.2-sol",
        None,
        None,
        &std::collections::HashSet::new(),
        false,
        t0 + 5_000,
    )
    .expect_err("confirmed quota must block dispatch");
    assert!(err.contains("quota_exhausted"), "unexpected error: {err}");

    // 早于冷却写入时刻发起的旧探测快照不得误清新的 429 冷却
    assert!(!clear_cooldown_after_quota_refresh(id, t0 - 100, true));
    assert!(!clear_cooldown_after_quota_refresh(id, t0, true));

    // 晚于冷却写入时刻发起的新探测确认有额度 -> 立即解除冷却
    assert!(clear_cooldown_after_quota_refresh(id, t0 + 1_000, true));
    let selected = select_upstream_account_at(
        &col,
        &api_key,
        &profiles,
        "gpt-6.2-sol",
        None,
        None,
        &std::collections::HashSet::new(),
        false,
        t0 + 5_000,
    )
    .expect("fresh probe should unlock confirmed quota cooldown");
    assert_eq!(selected.id, id);
}

#[test]
fn quota_window_auto_recovers_after_reset_at_and_ignores_additional_limits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load collection");
    let reset_done = "cool-test-reset-done";
    let reset_future = "cool-test-reset-future";
    col.account_ids = vec![reset_done.to_string(), reset_future.to_string()];

    let mut p_done = mock_quota_profile(reset_done, "plus", None, Some(0), false);
    p_done.usage.detected_limits = vec![
        DetectedLimit {
            window: "1周".to_string(),
            label: Some("1周".to_string()),
            remaining_percent: Some(0),
            reset_at: Some("2026-12-01T00:00:00+00:00".to_string()),
            ..Default::default()
        },
        // 附加限额窗口（GPT reserve 0% 且未来重置）不得误伤主窗口判断
        DetectedLimit {
            window: "1周".to_string(),
            label: Some("GPT reserve Weekly".to_string()),
            remaining_percent: Some(0),
            reset_at: Some("2099-01-01T00:00:00+00:00".to_string()),
            ..Default::default()
        },
    ];

    let mut p_future = mock_quota_profile(reset_future, "plus", None, Some(0), false);
    p_future.usage.detected_limits = vec![DetectedLimit {
        window: "1周".to_string(),
        label: Some("1周".to_string()),
        remaining_percent: Some(0),
        reset_at: Some("2099-01-01T00:00:00+00:00".to_string()),
        ..Default::default()
    }];

    let profiles = vec![p_done, p_future];
    let overview = compute_pool_quota_overview(&col, &profiles);
    assert_eq!(overview.total_accounts, 2);
    assert_eq!(overview.available_accounts, 1);
    assert_eq!(overview.quota_limited_accounts, 1);
    assert_eq!(overview.cooling_accounts, 0);
    assert_eq!(overview.abnormal_accounts, 0);

    let health = build_account_health_list(&col, &profiles);
    let h_done = health.iter().find(|h| h.account_id == reset_done).expect("h_done");
    assert!(h_done.available);
    let h_future = health.iter().find(|h| h.account_id == reset_future).expect("h_future");
    assert!(!h_future.available);
    assert_eq!(h_future.scheduler_reason.as_deref(), Some("quota_exhausted"));
    assert!(h_future.cooldown_until.is_some());
    assert!(h_future.cooldown_remaining_ms > 0);
}

#[test]
fn health_reports_persisted_and_active_upstream_auth_failures() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load collection");
    let probe_id = "health-probe-401";
    let route_id = "health-route-403";
    col.account_ids = vec![probe_id.into(), route_id.into(), "removed".into(), route_id.into()];

    let mut probe = mock_quota_profile(probe_id, "plus", None, None, false);
    probe.usage.last_probe_status = Some("401".into());
    let route = mock_quota_profile(route_id, "plus", None, None, false);
    let now = 1_900_000_000_000;
    assert!(mark_account_failure_at(
        route_id,
        Some(403),
        "auth_error",
        "forbidden",
        false,
        DEFAULT_TRANSIENT_COOLDOWN_MS,
        FailureCooldownOptions::default(),
        now,
    ));

    let health = build_account_health_list_at(&col, &[probe, route], now + 1_000);
    assert_eq!(health.len(), 2);
    for item in health {
        assert!(!item.available);
        assert_eq!(item.scheduler_reason.as_deref(), Some("unauthorized"));
    }
    recover_accounts(&[route_id.into()]);
}

#[test]
fn classify_upstream_429_distinguishes_confirmed_quota_and_transient_rate_limit() {
    use super::gateway::classify_upstream_failure_cooldown;

    let now = 1_900_003_000_000_i64;
    let quota_body = br#"{"error":{"type":"usage_limit_reached","code":"usage_limit_reached","message":"You have hit your usage limit","resets_in_seconds":3600}}"#;
    let quota_opts = classify_upstream_failure_cooldown(429, None, quota_body, now);
    assert!(quota_opts.confirmed_quota);
    assert!(!quota_opts.transient_rate_limit);
    assert_eq!(quota_opts.retry_after_ms, Some(3_600_000));

    let transient_body = br#"{"error":{"type":"rate_limit_exceeded","message":"Too many requests, try again in a moment"}}"#;
    let transient_opts = classify_upstream_failure_cooldown(429, Some("2"), transient_body, now);
    assert!(!transient_opts.confirmed_quota);
    assert!(transient_opts.transient_rate_limit);
    assert_eq!(transient_opts.retry_after_ms, Some(2_000));

    let reset_at_sec = (now / 1000) + 90;
    let reset_body = format!(r#"{{"error":{{"code":"insufficient_quota","resets_at":{reset_at_sec}}}}}"#);
    let reset_opts = classify_upstream_failure_cooldown(429, None, reset_body.as_bytes(), now);
    assert!(reset_opts.confirmed_quota);
    assert_eq!(reset_opts.retry_after_ms, Some(90_000));
}

fn mock_log_record(
    timestamp: i64,
    request_id: &str,
    client_request_id: Option<&str>,
    success: bool,
    http_status: Option<u16>,
    error_category: &str,
    error_message: &str,
    fallback_note: Option<&str>,
    response_payload: Option<&str>,
) -> NewRequestLogRecord {
    NewRequestLogRecord {
        timestamp,
        request_id: request_id.to_string(),
        account_id: "acc_dup".to_string(),
        account_alias: "测试号".to_string(),
        account_email: "dup@example.com".to_string(),
        api_key_id: "primary".to_string(),
        api_key_label: "默认密钥".to_string(),
        client_protocol: "responses".to_string(),
        upstream_protocol: "codex_oauth_responses".to_string(),
        model_id: "gpt-5.4".to_string(),
        requested_model: "gpt-5.4".to_string(),
        upstream_model: "gpt-5.4".to_string(),
        request_kind: RequestKind::Text,
        reasoning_effort: None,
        success,
        http_status,
        error_category: error_category.to_string(),
        error_message: error_message.to_string(),
        latency_ms: 320,
        first_response_ms: Some(80),
        output_generation_ms: Some(240),
        input_tokens: 100,
        output_tokens: 20,
        total_tokens: 120,
        cached_tokens: 0,
        reasoning_tokens: 0,
        estimated_cost_usd: 0.001,
        session_id: Some("sess_search_alpha".to_string()),
        thread_id: Some("thread_search_beta".to_string()),
        peer_ip: "127.0.0.1".to_string(),
        fallback_note: fallback_note.map(ToString::to_string),
        client_request_id: client_request_id.map(ToString::to_string),
        request_payload: Some("{\"input\":\"hi\"}".to_string()),
        response_payload: response_payload.map(ToString::to_string),
        attempts_json: None,
    }
}

#[test]
fn duplicate_request_id_details_are_isolated_by_primary_key_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = now_ms();
    let shared_req_id = "legacy-shared-client-req-uuid";

    // 模拟历史遗留库中多条请求共用同一个 request_id（早期失败行 + 中间故障转移行 + 最新成功行）
    insert_request_log_in_dir(
        dir.path(),
        mock_log_record(
            now - 3_000,
            shared_req_id,
            Some("cli_trace_gamma"),
            false,
            Some(502),
            "http_502",
            "upstream bad gateway",
            None,
            Some("{\"error\":\"bad gateway\"}"),
        ),
        30,
    )
    .expect("insert failed row");
    insert_request_log_in_dir(
        dir.path(),
        mock_log_record(
            now - 2_000,
            shared_req_id,
            Some("cli_trace_gamma"),
            true,
            Some(200),
            "",
            "",
            Some("故障转移（第 2 次尝试）"),
            Some("{\"ok\":\"failover\"}"),
        ),
        30,
    )
    .expect("insert failover row");
    insert_request_log_in_dir(
        dir.path(),
        mock_log_record(
            now - 1_000,
            shared_req_id,
            Some("cli_trace_gamma"),
            true,
            Some(200),
            "",
            "",
            None,
            Some("{\"ok\":\"latest\"}"),
        ),
        30,
    )
    .expect("insert latest row");

    let page = query_request_logs_in_dir(
        dir.path(),
        &RequestLogQuery {
            page: 1,
            page_size: 20,
            ..Default::default()
        },
    )
    .expect("query");
    assert_eq!(page.total, 3);
    // 倒序返回：[0] 最新成功、[1] 故障转移、[2] 早期失败
    let latest_row = &page.items[0];
    let failover_row = &page.items[1];
    let failed_row = &page.items[2];
    assert_ne!(failed_row.id, latest_row.id);

    let failed_detail = get_request_detail_by_id_in_dir(dir.path(), failed_row.id)
        .expect("detail failed")
        .expect("some failed");
    assert_eq!(failed_detail.log.id, failed_row.id);
    assert!(!failed_detail.log.success);
    assert_eq!(failed_detail.log.error_category, "http_502");
    assert_eq!(failed_detail.log.error_message, "upstream bad gateway");
    assert_eq!(
        failed_detail.response_payload.as_deref(),
        Some("{\"error\":\"bad gateway\"}")
    );
    assert_eq!(
        failed_detail.log.client_request_id.as_deref(),
        Some("cli_trace_gamma")
    );

    let failover_detail = get_request_detail_by_id_in_dir(dir.path(), failover_row.id)
        .expect("detail failover")
        .expect("some failover");
    assert_eq!(
        failover_detail.log.fallback_note.as_deref(),
        Some("故障转移（第 2 次尝试）")
    );
    assert_eq!(
        failover_detail.response_payload.as_deref(),
        Some("{\"ok\":\"failover\"}")
    );

    let latest_detail = get_request_detail_by_id_in_dir(dir.path(), latest_row.id)
        .expect("detail latest")
        .expect("some latest");
    assert!(latest_detail.log.success);
    assert_eq!(
        latest_detail.response_payload.as_deref(),
        Some("{\"ok\":\"latest\"}")
    );

    // 兜底按 request_id 查询保持向后兼容（返回最新一条）
    let fallback_by_req_id = get_request_detail_in_dir(dir.path(), shared_req_id)
        .expect("detail by req id")
        .expect("some by req id");
    assert_eq!(fallback_by_req_id.log.id, latest_row.id);

    // 关键词搜索支持 session_id、thread_id、client_request_id
    for keyword in ["sess_search_alpha", "thread_search_beta", "cli_trace_gamma"] {
        let found = query_request_logs_in_dir(
            dir.path(),
            &RequestLogQuery {
                search: Some(keyword.to_string()),
                ..Default::default()
            },
        )
        .expect("search query");
        assert_eq!(found.total, 3, "keyword {keyword} should match all 3 logs");
    }
}

#[test]
fn legacy_request_logs_table_migrates_client_request_id_column() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("codex_service_logs.sqlite");
    let now = now_ms();

    // 手动创建不含 client_request_id 列的旧版 request_logs 表并写入一条历史数据
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open legacy db");
        conn.execute_batch(
            r#"
            CREATE TABLE request_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp INTEGER NOT NULL,
                request_id TEXT NOT NULL,
                account_id TEXT NOT NULL DEFAULT '',
                account_alias TEXT NOT NULL DEFAULT '',
                account_email TEXT NOT NULL DEFAULT '',
                api_key_id TEXT NOT NULL DEFAULT '',
                api_key_label TEXT NOT NULL DEFAULT '',
                client_protocol TEXT NOT NULL DEFAULT 'responses',
                upstream_protocol TEXT NOT NULL DEFAULT 'responses',
                model_id TEXT NOT NULL DEFAULT '',
                requested_model TEXT NOT NULL DEFAULT '',
                upstream_model TEXT NOT NULL DEFAULT '',
                request_kind TEXT NOT NULL DEFAULT 'text',
                reasoning_effort TEXT,
                success INTEGER NOT NULL DEFAULT 0,
                http_status INTEGER,
                error_category TEXT NOT NULL DEFAULT '',
                error_message TEXT NOT NULL DEFAULT '',
                latency_ms INTEGER NOT NULL DEFAULT 0,
                first_response_ms INTEGER,
                output_generation_ms INTEGER,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                total_tokens INTEGER NOT NULL DEFAULT 0,
                cached_tokens INTEGER NOT NULL DEFAULT 0,
                reasoning_tokens INTEGER NOT NULL DEFAULT 0,
                estimated_cost_usd REAL NOT NULL DEFAULT 0.0,
                session_id TEXT,
                thread_id TEXT,
                peer_ip TEXT NOT NULL DEFAULT '127.0.0.1',
                fallback_note TEXT,
                request_payload TEXT,
                response_payload TEXT,
                attempts_json TEXT
            );
            "#,
        )
        .expect("create legacy table");
        conn.execute(
            "INSERT INTO request_logs (timestamp, request_id, success, http_status, error_message) VALUES (?1, ?2, 1, 200, '')",
            rusqlite::params![now - 5_000, "legacy_req_001"],
        )
        .expect("insert legacy row");
    }

    // 首次查询应自动补齐 client_request_id 列且无损读取旧行
    let page = query_request_logs_in_dir(dir.path(), &RequestLogQuery::default())
        .expect("query after migrate");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].request_id, "legacy_req_001");
    assert_eq!(page.items[0].client_request_id, None);

    // 迁移后可正常写入并检索 client_request_id
    insert_request_log_in_dir(
        dir.path(),
        mock_log_record(
            now,
            "req_new_unique_002",
            Some("client_hdr_migrated"),
            true,
            Some(200),
            "",
            "",
            None,
            None,
        ),
        30,
    )
    .expect("insert migrated row");
    let matched = query_request_logs_in_dir(
        dir.path(),
        &RequestLogQuery {
            search: Some("client_hdr_migrated".to_string()),
            ..Default::default()
        },
    )
    .expect("search migrated row");
    assert_eq!(matched.total, 1);
    assert_eq!(matched.items[0].request_id, "req_new_unique_002");
    assert_eq!(
        matched.items[0].client_request_id.as_deref(),
        Some("client_hdr_migrated")
    );

    // 校验物理表结构确实包含 client_request_id 列
    let conn = rusqlite::Connection::open(&db_path).expect("reopen db");
    let mut stmt = conn
        .prepare("PRAGMA table_info(request_logs)")
        .expect("pragma");
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("query cols")
        .filter_map(Result::ok)
        .collect();
    assert!(cols.iter().any(|c| c == "client_request_id"));
}

#[test]
fn observed_response_reader_distinguishes_client_abort_from_completed_stream() {
    use super::gateway::{ClientProtocol, ObservedResponseReader};
    use super::routing::acquire_connection;
    use std::io::Read;

    /// 每次 read 仅吐出预置切片中的一块，便于模拟在到达 EOF 前客户端提前 drop。
    struct ChunkedReader {
        chunks: Vec<Vec<u8>>,
        index: usize,
    }
    impl Read for ChunkedReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.index >= self.chunks.len() {
                return Ok(0);
            }
            let data = &self.chunks[self.index];
            let n = data.len().min(buf.len());
            buf[..n].copy_from_slice(&data[..n]);
            if n == data.len() {
                self.index += 1;
            } else {
                self.chunks[self.index].drain(..n);
            }
            Ok(n)
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load col");
    let api_key = col.api_keys[0].clone();
    let suffix = uuid::Uuid::new_v4().simple().to_string();

    let acc_abort = format!("obs_abort_{suffix}");
    let acc_done_usage = format!("obs_done_usage_{suffix}");
    let acc_done_marker = format!("obs_done_marker_{suffix}");
    let acc_eof = format!("obs_eof_{suffix}");
    let acc_http_err = format!("obs_http_err_{suffix}");
    col.account_ids = vec![
        acc_abort.clone(),
        acc_done_usage.clone(),
        acc_done_marker.clone(),
        acc_eof.clone(),
        acc_http_err.clone(),
    ];
    let profiles = vec![
        mock_quota_profile(&acc_abort, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_done_usage, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_done_marker, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_eof, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_http_err, "plus", Some(90), Some(90), false),
    ];

    // 1. 仅读取部分 delta、未达 EOF 且无完成事件/token 即被 drop -> client_aborted，既不记成功也不冷却账号
    {
        let mut reader = ObservedResponseReader::new_for_test(
            Box::new(ChunkedReader {
                chunks: vec![
                    b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"hel\"}\n\n".to_vec(),
                    b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"lo\"}\n\n".to_vec(),
                ],
                index: 0,
            }),
            dir.path().to_path_buf(),
            col.clone(),
            api_key.clone(),
            profiles[0].clone(),
            acquire_connection(&acc_abort, false),
            ClientProtocol::Responses,
            "req_case_abort".to_string(),
            Some("cli_abort_hdr".to_string()),
            200,
            None,
        );
        let mut buf = [0u8; 4096];
        let n = reader.read(&mut buf).expect("read first chunk");
        assert!(n > 0);
        // 故意不继续读到 Ok(0)，模拟客户端提前断开连接
    }

    // 2. 未达 EOF，但已观测到 response.completed 与有效 token 用量后被 drop -> 判为正常成功
    {
        let mut reader = ObservedResponseReader::new_for_test(
            Box::new(ChunkedReader {
                chunks: vec![
                    b"data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":100,\"output_tokens\":20,\"total_tokens\":120}}}\n\n".to_vec(),
                    b": trailing keepalive\n\n".to_vec(),
                ],
                index: 0,
            }),
            dir.path().to_path_buf(),
            col.clone(),
            api_key.clone(),
            profiles[1].clone(),
            acquire_connection(&acc_done_usage, false),
            ClientProtocol::Responses,
            "req_case_completed_usage".to_string(),
            None,
            200,
            None,
        );
        let mut buf = [0u8; 4096];
        let _ = reader.read(&mut buf).expect("read completed chunk");
    }

    // 3. 未达 EOF、无 token，但已观测到 data: [DONE] 后被 drop -> 判为正常成功
    {
        let mut reader = ObservedResponseReader::new_for_test(
            Box::new(ChunkedReader {
                chunks: vec![b"data: [DONE]\n\n".to_vec(), b"\n".to_vec()],
                index: 0,
            }),
            dir.path().to_path_buf(),
            col.clone(),
            api_key.clone(),
            profiles[2].clone(),
            acquire_connection(&acc_done_marker, false),
            ClientProtocol::ChatCompletions,
            "req_case_done_marker".to_string(),
            None,
            200,
            None,
        );
        let mut buf = [0u8; 4096];
        let _ = reader.read(&mut buf).expect("read done marker");
    }

    // 4. 正常读到 Ok(0) EOF（即使无 usage/完成事件）-> 判为正常成功
    {
        let mut reader = ObservedResponseReader::new_for_test(
            Box::new(ChunkedReader {
                chunks: vec![
                    b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n".to_vec(),
                ],
                index: 0,
            }),
            dir.path().to_path_buf(),
            col.clone(),
            api_key.clone(),
            profiles[3].clone(),
            acquire_connection(&acc_eof, false),
            ClientProtocol::Responses,
            "req_case_eof".to_string(),
            None,
            200,
            None,
        );
        let mut out = Vec::new();
        reader.read_to_end(&mut out).expect("read to eof");
    }

    // 5. HTTP 502 错误响应未读到 EOF 就被 drop -> 保持 http_502，不被 client_aborted 覆盖
    {
        let _reader = ObservedResponseReader::new_for_test(
            Box::new(ChunkedReader {
                chunks: vec![b"{\"error\":\"bad gateway\"}".to_vec()],
                index: 0,
            }),
            dir.path().to_path_buf(),
            col.clone(),
            api_key,
            profiles[4].clone(),
            acquire_connection(&acc_http_err, false),
            ClientProtocol::Responses,
            "req_case_http_502".to_string(),
            None,
            502,
            Some("上游返回 502".to_string()),
        );
    }

    let abort_log = get_request_detail_in_dir(dir.path(), "req_case_abort")
        .expect("query abort")
        .expect("abort row")
        .log;
    assert!(!abort_log.success);
    assert_eq!(abort_log.error_category, "client_aborted");
    assert_eq!(abort_log.error_message, "客户端提前断开连接，响应流未完成");
    assert_eq!(abort_log.client_request_id.as_deref(), Some("cli_abort_hdr"));

    let done_usage_log = get_request_detail_in_dir(dir.path(), "req_case_completed_usage")
        .expect("query done usage")
        .expect("done usage row")
        .log;
    assert!(done_usage_log.success);
    assert!(done_usage_log.error_category.is_empty());
    assert_eq!(done_usage_log.total_tokens, 120);

    let done_marker_log = get_request_detail_in_dir(dir.path(), "req_case_done_marker")
        .expect("query done marker")
        .expect("done marker row")
        .log;
    assert!(done_marker_log.success);
    assert!(done_marker_log.error_category.is_empty());

    let eof_log = get_request_detail_in_dir(dir.path(), "req_case_eof")
        .expect("query eof")
        .expect("eof row")
        .log;
    assert!(eof_log.success);
    assert!(eof_log.error_category.is_empty());

    let http_err_log = get_request_detail_in_dir(dir.path(), "req_case_http_502")
        .expect("query 502")
        .expect("502 row")
        .log;
    assert!(!http_err_log.success);
    assert_eq!(http_err_log.error_category, "http_502");
    assert_eq!(http_err_log.error_message, "上游返回 502");

    // 校验账号健康状态：client_aborted 既不 mark_account_success，也不冷却/惩罚账号
    let health = build_account_health_list(&col, &profiles);
    let h_abort = health
        .iter()
        .find(|h| h.account_id == acc_abort)
        .expect("abort health");
    assert!(h_abort.available);
    assert_eq!(h_abort.last_success_at, None);
    assert_eq!(h_abort.consecutive_failures, 0);
    assert_eq!(h_abort.cooldown_remaining_ms, 0);

    let h_done = health
        .iter()
        .find(|h| h.account_id == acc_done_usage)
        .expect("done health");
    assert!(h_done.last_success_at.is_some());
}

#[test]
fn proxy_failure_respects_request_payload_logging_flag() {
    use super::gateway::{ClientProtocol, ProxyFailure, build_proxy_failure_log_record};

    let dir = tempfile::tempdir().expect("tempdir");
    let col = load_collection_in_dir(dir.path()).expect("load col");
    let api_key = &col.api_keys[0];
    let raw_body = br#"{"model":"gpt-5.4","input":"sensitive prompt"}"#;
    let make_failure = || ProxyFailure {
        status: 503,
        category: "no_available_account".to_string(),
        message: "没有可用的上游账号".to_string(),
        account_id: String::new(),
        account_alias: String::new(),
        account_email: String::new(),
        requested_model: "gpt-5.4".to_string(),
        upstream_model: "gpt-5.4".to_string(),
        session_id: Some("sess_fail".to_string()),
        thread_id: Some("thread_fail".to_string()),
        attempts_json: None,
    };

    let disabled = build_proxy_failure_log_record(
        now_ms(),
        "req_fail_off".to_string(),
        Some("cli_fail_hdr".to_string()),
        api_key,
        ClientProtocol::Responses,
        "127.0.0.1".to_string(),
        12,
        false,
        raw_body,
        make_failure(),
    );
    assert!(!disabled.success);
    assert_eq!(disabled.error_message, "没有可用的上游账号");
    assert_eq!(disabled.client_request_id.as_deref(), Some("cli_fail_hdr"));
    assert_eq!(disabled.request_payload, None);
    assert_eq!(disabled.response_payload, None);

    let enabled = build_proxy_failure_log_record(
        now_ms(),
        "req_fail_on".to_string(),
        Some("cli_fail_hdr".to_string()),
        api_key,
        ClientProtocol::Responses,
        "127.0.0.1".to_string(),
        12,
        true,
        raw_body,
        make_failure(),
    );
    assert_eq!(enabled.error_message, "没有可用的上游账号");
    assert_eq!(
        enabled.request_payload.as_deref(),
        Some("{\"model\":\"gpt-5.4\",\"input\":\"sensitive prompt\"}")
    );
    assert_eq!(enabled.response_payload.as_deref(), Some("没有可用的上游账号"));
}

#[test]
fn affinity_account_retries_same_account_once_on_network_error() {
    use super::gateway::should_retry_same_affinity_account_on_network_error;
    assert!(should_retry_same_affinity_account_on_network_error(
        "acc-1",
        Some("acc-1"),
        None,
        false,
        0,
    ));
    assert!(should_retry_same_affinity_account_on_network_error(
        "acc-1",
        None,
        Some("acc-1"),
        false,
        0,
    ));
    // 已在原账号重试过一次后应允许故障转移到备用账号
    assert!(!should_retry_same_affinity_account_on_network_error(
        "acc-1",
        Some("acc-1"),
        None,
        false,
        1,
    ));
    // 非亲和账号或已切过其他账号时不触发原号优先重试
    assert!(!should_retry_same_affinity_account_on_network_error(
        "acc-2",
        Some("acc-1"),
        None,
        false,
        0,
    ));
    assert!(!should_retry_same_affinity_account_on_network_error(
        "acc-1",
        Some("acc-1"),
        None,
        true,
        0,
    ));
}

#[test]
fn estimate_request_input_tokens_and_abort_hint_work() {
    use super::gateway::{
        ClientProtocol, ObservedResponseReader, estimate_request_input_tokens,
    };
    use super::routing::acquire_connection;

    let huge_b64 = "A".repeat(400_000);
    let body = format!(
        r#"{{"model":"gpt-6.2-sol","input":[{{"type":"input_text","text":"{}"}},{{"type":"input_image","image_url":"data:image/png;base64,{}"}}]}}"#,
        "hello world ".repeat(100),
        huge_b64
    );
    let est = estimate_request_input_tokens(body.as_bytes()).expect("estimated tokens");
    // 图片按 1,200 tokens 估算，不会被 400KB base64 拉到 80,000+
    assert!(est >= 1_300 && est < 3_000, "unexpected estimate: {est}");

    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load col");
    let api_key = col.api_keys[0].clone();
    let acc_id = format!("test-abort-hint-{}", uuid::Uuid::new_v4().simple());
    col.account_ids = vec![acc_id.clone()];
    let profile = mock_quota_profile(&acc_id, "plus", Some(90), Some(90), false);
    {
        let mut r = ObservedResponseReader::new_for_test_with_estimated_input(
            Box::new(std::io::Cursor::new(
                b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n".to_vec(),
            )),
            dir.path().to_path_buf(),
            col.clone(),
            api_key,
            profile,
            acquire_connection(&acc_id, false),
            ClientProtocol::Responses,
            "req_case_abort_hint".to_string(),
            None,
            Some(128_000),
            200,
            None,
        );
        let mut buf = [0u8; 16];
        let _ = std::io::Read::read(&mut r, &mut buf);
    }
    let row = get_request_detail_in_dir(dir.path(), "req_case_abort_hint")
        .expect("query")
        .expect("row")
        .log;
    assert_eq!(row.error_category, "client_aborted");
    assert!(row.error_message.contains("客户端提前断开连接，响应流未完成"));
    assert!(row.error_message.contains("~128000"));
}

#[test]
fn gpt6_default_pricing_matches_models_dev_seed() {
    let list = default_model_pricing_presets();
    let find = |id: &str| list.iter().find(|m| m.model_id == id).expect(id);
    let astra = find("gpt-6-astra");
    assert_eq!(astra.input_usd_per_million, 10.0);
    assert_eq!(astra.output_usd_per_million, 50.0);
    assert_eq!(astra.cached_input_usd_per_million, Some(1.0));
    let sol = find("gpt-6.2-sol");
    assert_eq!(sol.input_usd_per_million, 2.0);
    assert_eq!(sol.output_usd_per_million, 10.0);
    assert_eq!(sol.cached_input_usd_per_million, Some(0.10));
    let astra62 = find("gpt-6.2-astra");
    assert_eq!(astra62.input_usd_per_million, 8.0);
    assert_eq!(astra62.cached_input_usd_per_million, Some(0.40));
    let terra = find("gpt-6.1-terra");
    assert_eq!(terra.input_usd_per_million, 1.0);
    assert_eq!(terra.cached_input_usd_per_million, Some(0.05));
}

#[test]
fn classify_stream_error_failure_handles_overload_rate_limit_quota_and_client_errors() {
    use super::gateway::{classify_stream_error_failure, classify_upstream_failure_cooldown};

    let now = 1_796_820_905_000_i64;
    let overloaded_body = br#"{"code":"server_is_overloaded","message":"Our servers are currently overloaded. Please try again later."}"#;
    let raw_opts = classify_upstream_failure_cooldown(429, None, overloaded_body, now);
    assert!(raw_opts.transient_rate_limit);
    assert!(!raw_opts.confirmed_quota);

    let (status, category, opts) =
        classify_stream_error_failure(Some(overloaded_body), "", now).expect("overloaded");
    assert_eq!(status, 503);
    assert_eq!(category, "upstream_overloaded");
    assert!(opts.transient_rate_limit);

    let (cap_status, cap_category, _) = classify_stream_error_failure(
        None,
        "Selected model is at capacity. Please try a different model.",
        now,
    )
    .expect("at capacity");
    assert_eq!(cap_status, 503);
    assert_eq!(cap_category, "upstream_overloaded");

    let rl_body = br#"{"code":"rate_limit_exceeded","message":"Too many requests","resets_in_seconds":12}"#;
    let (rl_status, rl_category, rl_opts) =
        classify_stream_error_failure(Some(rl_body), "Too many requests", now).expect("rate limit");
    assert_eq!(rl_status, 429);
    assert_eq!(rl_category, "rate_limited");
    assert_eq!(rl_opts.retry_after_ms, Some(12_000));

    let quota_body = br#"{"code":"usage_limit_reached","message":"You hit your usage limit"}"#;
    let (q_status, q_category, q_opts) =
        classify_stream_error_failure(Some(quota_body), "", now).expect("quota");
    assert_eq!(q_status, 429);
    assert_eq!(q_category, "quota_exhausted");
    assert!(q_opts.confirmed_quota);

    let invalid_body = br#"{"code":"invalid_request_error","message":"Unsupported parameter"}"#;
    assert!(classify_stream_error_failure(Some(invalid_body), "Unsupported parameter", now).is_none());
}

#[test]
fn stream_overload_and_empty_200_cool_and_clear_owned_session_affinity() {
    use super::gateway::{ClientProtocol, ObservedResponseReader};
    use super::routing::{acquire_connection, bind_session_affinity, lookup_session_affinity};
    use super::store::{load_session_affinity_in_dir, now_ms, save_session_affinity_in_dir};
    use std::io::Read;

    struct FailingReader;
    impl Read for FailingReader {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "connection reset by peer",
            ))
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load col");
    let api_key = col.api_keys[0].clone();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let acc_overloaded = format!("acc-sse-overloaded-{suffix}");
    let acc_empty = format!("acc-sse-empty-{suffix}");
    let acc_other = format!("acc-sse-other-{suffix}");
    let acc_invalid = format!("acc-sse-invalid-{suffix}");
    let acc_io = format!("acc-sse-io-{suffix}");
    col.account_ids = vec![
        acc_overloaded.clone(),
        acc_empty.clone(),
        acc_other.clone(),
        acc_invalid.clone(),
        acc_io.clone(),
    ];
    let profiles = vec![
        mock_quota_profile(&acc_overloaded, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_empty, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_other, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_invalid, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_io, "plus", Some(90), Some(90), false),
    ];

    let bind = |sess: &str, acc: &str| {
        let exp = bind_session_affinity(Some(sess), acc, 3_600_000).expect("bind");
        save_session_affinity_in_dir(dir.path(), sess, acc, exp);
    };

    // 1. HTTP 200 SSE 下发 server_is_overloaded -> 冷却账号（503）并解除当前会话亲和
    let sess_overloaded = format!("sess-overloaded-{suffix}");
    bind(&sess_overloaded, &acc_overloaded);
    {
        let payload = b"event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"code\":\"server_is_overloaded\",\"message\":\"Our servers are currently overloaded. Please try again later.\"}}}\n\n";
        let mut r = ObservedResponseReader::new_for_test(
            Box::new(std::io::Cursor::new(payload.to_vec())),
            dir.path().to_path_buf(),
            col.clone(),
            api_key.clone(),
            profiles[0].clone(),
            acquire_connection(&acc_overloaded, false),
            ClientProtocol::Responses,
            format!("req-overloaded-{suffix}"),
            None,
            200,
            None,
        )
        .with_test_session_id(&sess_overloaded);
        let mut out = Vec::new();
        r.read_to_end(&mut out).expect("read overloaded sse");
    }
    assert_eq!(lookup_session_affinity(Some(&sess_overloaded)), None);
    assert_eq!(load_session_affinity_in_dir(dir.path(), &sess_overloaded, now_ms()), None);
    let log_overloaded = get_request_detail_in_dir(dir.path(), &format!("req-overloaded-{suffix}"))
        .expect("query")
        .expect("row")
        .log;
    assert!(!log_overloaded.success);
    assert_eq!(log_overloaded.error_category, "stream_error");

    // 2. 空 200 同样冷却账号并解绑；若会话已切到新账号，则不得误清
    let sess_empty = format!("sess-empty-{suffix}");
    let sess_rebound = format!("sess-rebound-{suffix}");
    bind(&sess_empty, &acc_empty);
    bind(&sess_rebound, &acc_other);
    for (sess, req_id) in [
        (sess_empty.as_str(), format!("req-empty-{suffix}")),
        (sess_rebound.as_str(), format!("req-rebound-{suffix}")),
    ] {
        let mut r = ObservedResponseReader::new_for_test(
            Box::new(std::io::Cursor::new(Vec::new())),
            dir.path().to_path_buf(),
            col.clone(),
            api_key.clone(),
            profiles[1].clone(),
            acquire_connection(&acc_empty, false),
            ClientProtocol::Responses,
            req_id,
            None,
            200,
            None,
        )
        .with_test_session_id(sess);
        let mut out = Vec::new();
        r.read_to_end(&mut out).expect("read empty sse");
    }
    assert_eq!(lookup_session_affinity(Some(&sess_empty)), None);
    assert_eq!(load_session_affinity_in_dir(dir.path(), &sess_empty, now_ms()), None);
    assert_eq!(
        lookup_session_affinity(Some(&sess_rebound)).as_deref(),
        Some(acc_other.as_str())
    );
    assert_eq!(
        load_session_affinity_in_dir(dir.path(), &sess_rebound, now_ms()).map(|v| v.0),
        Some(acc_other.clone())
    );

    // 3. 普通客户端参数错误（invalid_request_error）与传输层 io_error 不冷却账号、不清除亲和
    let sess_invalid = format!("sess-invalid-{suffix}");
    bind(&sess_invalid, &acc_invalid);
    {
        let payload = b"data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"invalid_request_error\",\"message\":\"Bad input\"}}}\n\n";
        let mut r = ObservedResponseReader::new_for_test(
            Box::new(std::io::Cursor::new(payload.to_vec())),
            dir.path().to_path_buf(),
            col.clone(),
            api_key.clone(),
            profiles[3].clone(),
            acquire_connection(&acc_invalid, false),
            ClientProtocol::Responses,
            format!("req-invalid-{suffix}"),
            None,
            200,
            None,
        )
        .with_test_session_id(&sess_invalid);
        let mut out = Vec::new();
        r.read_to_end(&mut out).expect("read invalid sse");
    }
    let sess_io = format!("sess-io-{suffix}");
    bind(&sess_io, &acc_io);
    {
        let mut r = ObservedResponseReader::new_for_test(
            Box::new(FailingReader),
            dir.path().to_path_buf(),
            col.clone(),
            api_key,
            profiles[4].clone(),
            acquire_connection(&acc_io, false),
            ClientProtocol::Responses,
            format!("req-io-{suffix}"),
            None,
            200,
            None,
        )
        .with_test_session_id(&sess_io);
        let mut out = Vec::new();
        assert!(r.read_to_end(&mut out).is_err());
    }
    assert_eq!(
        lookup_session_affinity(Some(&sess_invalid)).as_deref(),
        Some(acc_invalid.as_str())
    );
    assert_eq!(
        lookup_session_affinity(Some(&sess_io)).as_deref(),
        Some(acc_io.as_str())
    );

    let health = build_account_health_list(&col, &profiles);
    let find_health = |id: &str| health.iter().find(|h| h.account_id == id).expect(id);
    let overloaded_health = find_health(&acc_overloaded);
    assert!(!overloaded_health.available);
    assert_eq!(overloaded_health.last_failure_status, Some(503));
    assert_eq!(
        overloaded_health.last_failure_category.as_deref(),
        Some("upstream_overloaded")
    );
    assert_eq!(
        overloaded_health.last_failure_message.as_deref(),
        Some("Our servers are currently overloaded. Please try again later.")
    );
    assert!(!find_health(&acc_empty).available);
    assert!(find_health(&acc_invalid).available);
    assert!(find_health(&acc_io).available);
}

#[test]
fn peek_upstream_sse_and_nested_retry_after_headers_work() {
    use super::gateway::{SsePeekOutcome, peek_upstream_sse_before_commit};
    use super::protocol::StreamUsageProbe;
    use super::routing::mark_account_failure;
    use std::io::{Cursor, Read};

    let now = 1_796_824_900_000_i64;
    // 1. 复现 OpenAI 真实 SSE：event: error 含 nested headers.retry-after-ms，紧跟的 response.failed 不含 headers
    let overloaded_stream = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n",
        "event: response.in_progress\n",
        "data: {\"type\":\"response.in_progress\",\"sequence_number\":1,\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n",
        "event: response.metadata\n",
        "data: {\"type\":\"response.metadata\",\"sequence_number\":2}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"reasoning\",\"summary\":[]}}\n\n",
        "event: error\n",
        "data: {\"type\":\"error\",\"sequence_number\":3,\"error\":{\"message\":\"Our servers are currently overloaded. Please try again later.\",\"type\":\"service_unavailable_error\",\"code\":\"server_is_overloaded\",\"headers\":{\"retry-after\":\"323\",\"retry-after-ms\":\"323000\"}}}\n\n",
        "event: response.failed\n",
        "data: {\"type\":\"response.failed\",\"sequence_number\":4,\"response\":{\"status\":\"failed\",\"error\":{\"code\":\"server_is_overloaded\",\"message\":\"Our servers are currently overloaded. Please try again later.\"}}}\n\n",
    );

    // 验证 StreamUsageProbe 不会用无 headers 的 response.failed 覆盖前面 event: error 的冷却载荷
    let mut probe = StreamUsageProbe::new(std::time::Instant::now(), false);
    probe.observe(overloaded_stream.as_bytes());
    probe.finish();
    let payload_str = String::from_utf8(probe.error_payload.expect("error payload")).expect("utf8");
    assert!(payload_str.contains("323000"), "lost retry-after-ms: {payload_str}");

    let mut cur = Cursor::new(overloaded_stream.as_bytes());
    match peek_upstream_sse_before_commit(&mut cur, std::time::Instant::now(), || now) {
        SsePeekOutcome::RetryableFailure {
            status,
            category,
            cooldown_opts,
            ..
        } => {
            assert_eq!(status, 503);
            assert_eq!(category, "upstream_overloaded");
            assert_eq!(cooldown_opts.retry_after_ms, Some(323_000));

            let dir = tempfile::tempdir().expect("tempdir");
            let mut col = load_collection_in_dir(dir.path()).expect("load col");
            assert_eq!(col.transient_cooldown_ms, DEFAULT_TRANSIENT_COOLDOWN_MS);
            let acc_id = format!("acc-retry-after-{}", uuid::Uuid::new_v4().simple());
            col.account_ids = vec![acc_id.clone()];
            let profile = mock_quota_profile(&acc_id, "plus", Some(90), Some(90), false);
            // 严格对齐 cockpit-tools：503 过载走 [3s, 8s, 15s, 30s] 阶梯并受 transient_cooldown_ms 上限约束，
            // 绝不再被上游 323s retry-after 在首次过载时一击打满。
            let expected_steps = [3_000u64, 8_000, 15_000, 30_000];
            for expected in expected_steps {
                assert!(mark_account_failure(
                    &acc_id,
                    Some(status),
                    category,
                    "Our servers are currently overloaded. Please try again later.",
                    false,
                    col.transient_cooldown_ms,
                    cooldown_opts,
                ));
                let health = build_account_health_list(&col, &[profile.clone()]);
                let remaining = health[0].cooldown_remaining_ms;
                assert!(
                    remaining >= expected.saturating_sub(1_500) && remaining <= expected + 500,
                    "expected ~{expected}ms stepped cooldown, got {remaining}ms"
                );
            }

            // 自定义较短上限 5s 时，即使连续多次过载也受 5s 上限约束
            let custom_acc_id = format!("acc-retry-after-custom-{}", uuid::Uuid::new_v4().simple());
            col.account_ids = vec![custom_acc_id.clone()];
            let custom_profile = mock_quota_profile(&custom_acc_id, "plus", Some(90), Some(90), false);
            for _ in 0..4 {
                assert!(mark_account_failure(
                    &custom_acc_id,
                    Some(status),
                    category,
                    "Our servers are currently overloaded. Please try again later.",
                    false,
                    5_000,
                    cooldown_opts,
                ));
            }
            let custom_health = build_account_health_list(&col, &[custom_profile]);
            let custom_remaining = custom_health[0].cooldown_remaining_ms;
            assert!(
                custom_remaining >= 3_500 && custom_remaining <= 5_500,
                "expected ~5s custom cap cooldown, got {custom_remaining}ms"
            );
        }
        _ => panic!("expected retryable failure for overloaded SSE"),
    }

    // 2. 正常响应流命中非 reasoning output_item.added 时立刻放行，且字节无损
    let ok_stream = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\"}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"message\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"OK\"}\n\n",
    );
    let mut ok_cur = Cursor::new(ok_stream.as_bytes());
    match peek_upstream_sse_before_commit(&mut ok_cur, std::time::Instant::now(), || now) {
        SsePeekOutcome::Ready { mut prefix, .. } => {
            ok_cur.read_to_end(&mut prefix).expect("drain remainder");
            assert_eq!(prefix, ok_stream.as_bytes());
        }
        _ => panic!("unexpected outcome for healthy stream"),
    }

    // 3. 空 200 EOF 触发 empty_completion 透明故障转移
    let mut empty_cur = Cursor::new(Vec::<u8>::new());
    match peek_upstream_sse_before_commit(&mut empty_cur, std::time::Instant::now(), || now) {
        SsePeekOutcome::RetryableFailure {
            status, category, ..
        } => {
            assert_eq!(status, 502);
            assert_eq!(category, "empty_completion");
        }
        _ => panic!("expected failover for empty 200 SSE"),
    }

    // 4. 非重试客户端错误原样放行；预读阶段 IO 错误返回 TransportError 供网关驱逐坏连接并重试
    let invalid_stream = b"data: {\"type\":\"error\",\"error\":{\"code\":\"invalid_request_error\",\"message\":\"bad\"}}\n\n";
    let mut inv_cur = Cursor::new(invalid_stream.as_slice());
    assert!(matches!(
        peek_upstream_sse_before_commit(&mut inv_cur, std::time::Instant::now(), || now),
        SsePeekOutcome::Ready {
            reason: "non_retryable_error",
            ..
        }
    ));

    struct ResetReader;
    impl Read for ResetReader {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset"))
        }
    }
    let mut err_reader = ResetReader;
    assert!(matches!(
        peek_upstream_sse_before_commit(&mut err_reader, std::time::Instant::now(), || now),
        SsePeekOutcome::TransportError(msg) if msg.contains("reset")
    ));
}

#[test]
fn chunked_stream_flushes_terminator_immediately_on_midstream_read_error() {
    use super::gateway::stream_chunked_response_flushed;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::{Duration, Instant};

    struct FailAfterFirstChunk {
        step: u8,
    }
    impl Read for FailAfterFirstChunk {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.step {
                0 => {
                    self.step = 1;
                    let data = b"event: response.created\ndata: {\"type\":\"response.created\"}\n\n";
                    buf[..data.len()].copy_from_slice(data);
                    Ok(data.len())
                }
                _ => Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "request or response body error",
                )),
            }
        }
    }

    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind loopback");
    let addr = server.server_addr().to_ip().expect("ip addr");
    let handle = std::thread::spawn(move || {
        // 请求 1：中途 Read 返回 Err，必须立刻 flush `0\r\n\r\n` 而不是挂死 keep-alive
        let req1 = server.recv().expect("recv req1");
        let resp1 = tiny_http::Response::new(
            tiny_http::StatusCode(200),
            vec![tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/event-stream"[..]).unwrap()],
            Box::new(FailAfterFirstChunk { step: 0 }) as Box<dyn Read + Send>,
            None,
            None,
        );
        stream_chunked_response_flushed(req1, resp1);

        // 请求 2：复用同一条 keep-alive TCP 连接，验证帧边界未错位
        let req2 = server.recv().expect("recv req2");
        let resp2 = tiny_http::Response::new(
            tiny_http::StatusCode(200),
            vec![tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/plain"[..]).unwrap()],
            Box::new(std::io::Cursor::new(b"OK".to_vec())) as Box<dyn Read + Send>,
            None,
            None,
        );
        stream_chunked_response_flushed(req2, resp2);
    });

    let mut sock = TcpStream::connect(addr).expect("connect");
    sock.set_read_timeout(Some(Duration::from_secs(2))).expect("timeout");
    let started = Instant::now();
    sock.write_all(b"POST /v1/responses HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n")
        .expect("write req1");
    let mut received1 = Vec::new();
    let mut tmp = [0u8; 1024];
    while !received1.windows(5).any(|w| w == b"0\r\n\r\n") {
        let n = sock.read(&mut tmp).expect("must flush terminator without timeout");
        assert!(n > 0, "unexpected EOF before terminator");
        received1.extend_from_slice(&tmp[..n]);
    }
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "terminator took too long: {:?}",
        started.elapsed()
    );
    let text1 = String::from_utf8_lossy(&received1);
    assert!(text1.contains("event: response.created"));

    // 同一 keep-alive 连接立刻发第 2 个请求验证帧同步完好
    sock.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .expect("write req2");
    let mut received2 = Vec::new();
    sock.read_to_end(&mut received2).expect("read req2");
    let text2 = String::from_utf8_lossy(&received2);
    assert!(text2.contains("HTTP/1.1 200 OK"), "req2={text2}");
    assert!(text2.contains("2\r\nOK\r\n0\r\n\r\n"), "req2={text2}");
    handle.join().expect("server thread");
}

#[test]
fn idle_guarded_sse_reader_emits_boundary_keepalive_and_enforces_idle_timeout() {
    use super::gateway::{
        IdleGuardedSseReader, SSE_KEEPALIVE_FRAME, format_error_chain,
        is_probable_h2_transport_error,
    };
    use std::io::Read;
    use std::time::Duration;

    struct SlowBoundaryReader {
        step: u8,
    }
    impl Read for SlowBoundaryReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.step {
                0 => {
                    self.step = 1;
                    let s = b"data: {\"a\":1}\n\n";
                    buf[..s.len()].copy_from_slice(s);
                    Ok(s.len())
                }
                1 => {
                    self.step = 2;
                    std::thread::sleep(Duration::from_millis(70));
                    let s = b"data: {\"partial\":";
                    buf[..s.len()].copy_from_slice(s);
                    Ok(s.len())
                }
                _ => {
                    std::thread::sleep(Duration::from_millis(500));
                    Ok(0)
                }
            }
        }
    }

    let mut guarded = IdleGuardedSseReader::wrap(
        Box::new(SlowBoundaryReader { step: 0 }),
        Duration::from_millis(25),
        Duration::from_millis(160),
    );
    let mut buf = [0u8; 256];
    let n1 = guarded.read(&mut buf).expect("chunk 1");
    assert_eq!(&buf[..n1], b"data: {\"a\":1}\n\n");

    let n2 = guarded.read(&mut buf).expect("keepalive on boundary");
    assert_eq!(&buf[..n2], SSE_KEEPALIVE_FRAME);

    // 收到半截事件后等待超时期间绝不插入 keepalive 破坏 JSON，并最终触发 TimedOut
    let mut saw_partial = false;
    loop {
        match guarded.read(&mut buf) {
            Ok(n) if &buf[..n] == SSE_KEEPALIVE_FRAME => {
                assert!(!saw_partial, "keepalive injected mid-event!");
            }
            Ok(n) if &buf[..n] == b"data: {\"partial\":" => {
                saw_partial = true;
            }
            Ok(other) => panic!("unexpected chunk len {other}"),
            Err(err) => {
                assert!(saw_partial);
                assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
                assert!(err.to_string().contains("空闲超时"));
                break;
            }
        }
    }

    let inner = std::io::Error::new(
        std::io::ErrorKind::ConnectionReset,
        "stream error received: INTERNAL_ERROR",
    );
    let outer = std::io::Error::new(std::io::ErrorKind::Other, inner);
    assert!(format_error_chain(&outer).contains("INTERNAL_ERROR"));
    assert!(is_probable_h2_transport_error("request or response body error"));
    assert!(is_probable_h2_transport_error("unexpected eof"));
}

#[test]
fn transient_cooldown_setting_defaults_to_30s_supports_zero_and_clamps_active_overload_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load col");
    assert_eq!(col.transient_cooldown_ms, 30_000);

    // 旧配置文件不含 transientCooldownMs 字段时自动兼容为 30s
    let path = dir.path().join("codex_service.json");
    let mut legacy = serde_json::to_value(&col).expect("serialize");
    legacy
        .as_object_mut()
        .expect("object")
        .remove("transientCooldownMs");
    std::fs::write(&path, serde_json::to_vec(&legacy).expect("vec")).expect("write");
    let reloaded = load_collection_in_dir(dir.path()).expect("reload legacy");
    assert_eq!(reloaded.transient_cooldown_ms, 30_000);

    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let acc_overload = format!("acc-cap-overload-{suffix}");
    let acc_rl = format!("acc-cap-transient-429-{suffix}");
    let acc_quota = format!("acc-cap-quota-{suffix}");
    let acc_auth = format!("acc-cap-auth-{suffix}");
    col.account_ids = vec![
        acc_overload.clone(),
        acc_rl.clone(),
        acc_quota.clone(),
        acc_auth.clone(),
    ];
    let profiles = vec![
        mock_quota_profile(&acc_overload, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_rl, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_quota, "plus", Some(90), Some(90), false),
        mock_quota_profile(&acc_auth, "plus", Some(90), Some(90), false),
    ];
    let t0 = 1_900_010_000_000_i64;

    // 设为 0 时，503 过载与瞬时 429 均不写入冷却；但确认额度耗尽与 401 鉴权失败仍正常冷却
    assert!(!mark_account_failure_at(
        &acc_overload,
        Some(503),
        "upstream_overloaded",
        "Our servers are currently overloaded. Please try again later.",
        false,
        0,
        FailureCooldownOptions {
            retry_after_ms: Some(323_000),
            confirmed_quota: false,
            transient_rate_limit: true,
        },
        t0,
    ));
    assert!(!mark_account_failure_at(
        &acc_rl,
        Some(429),
        "rate_limited",
        "Our servers are currently overloaded.",
        false,
        0,
        FailureCooldownOptions {
            retry_after_ms: Some(323_000),
            confirmed_quota: false,
            transient_rate_limit: true,
        },
        t0,
    ));

    // 连续 4 次 503 让阶梯升至 30s，同时写入瞬时 429（250s）、额度硬冷却（600s）和 401 鉴权（60s）
    for _ in 0..4 {
        assert!(mark_account_failure_at(
            &acc_overload,
            Some(503),
            "upstream_overloaded",
            "Our servers are currently overloaded. Please try again later.",
            false,
            300_000,
            FailureCooldownOptions {
                retry_after_ms: Some(323_000),
                confirmed_quota: false,
                transient_rate_limit: true,
            },
            t0,
        ));
    }
    assert!(mark_account_failure_at(
        &acc_rl,
        Some(429),
        "rate_limited",
        "Too many requests",
        false,
        300_000,
        FailureCooldownOptions {
            retry_after_ms: Some(250_000),
            confirmed_quota: false,
            transient_rate_limit: true,
        },
        t0,
    ));
    assert!(mark_account_failure_at(
        &acc_quota,
        Some(429),
        "quota_exhausted",
        "usage limit reached",
        false,
        300_000,
        FailureCooldownOptions {
            retry_after_ms: Some(600_000),
            confirmed_quota: true,
            transient_rate_limit: false,
        },
        t0,
    ));
    assert!(mark_account_failure_at(
        &acc_auth,
        Some(401),
        "auth_error",
        "unauthorized",
        false,
        300_000,
        FailureCooldownOptions::default(),
        t0,
    ));

    // 调低上限为 20s：仅收敛过载与瞬时 429 至 20s，额度硬冷却与 401 鉴权冷却保持不变
    let clamped = clamp_active_transient_cooldowns_at(20_000, t0 + 1_000);
    assert!(clamped >= 2);
    let list_20s = build_account_health_list_at(&col, &profiles, t0 + 1_000);
    fn find<'a>(list: &'a [AccountHealthState], id: &str) -> &'a AccountHealthState {
        list.iter().find(|h| h.account_id == id).expect(id)
    }
    assert_eq!(find(&list_20s, &acc_overload).cooldown_remaining_ms, 20_000);
    assert_eq!(find(&list_20s, &acc_rl).cooldown_remaining_ms, 20_000);
    assert_eq!(find(&list_20s, &acc_quota).cooldown_remaining_ms, 599_000);
    assert_eq!(find(&list_20s, &acc_auth).cooldown_remaining_ms, 59_000);

    // 调整上限为 0s：立即释放过载与瞬时 429，保留额度硬冷却与 401 鉴权冷却
    let cleared = clamp_active_transient_cooldowns_at(0, t0 + 2_000);
    assert!(cleared >= 2);
    let list_0s = build_account_health_list_at(&col, &profiles, t0 + 2_000);
    assert!(find(&list_0s, &acc_overload).available);
    assert!(find(&list_0s, &acc_rl).available);
    assert!(!find(&list_0s, &acc_quota).available);
    assert!(!find(&list_0s, &acc_auth).available);

    recover_accounts(&[acc_overload, acc_rl, acc_quota, acc_auth]);
}

#[test]
fn overload_demotion_prevents_high_quota_throttled_accounts_from_blocking_healthy_pool() {
    use super::gateway::resolve_preferred_turn_state_account;
    use super::routing::{
        OVERLOAD_HYDRATE_WINDOW_MS, demote_turn_state_owners_for_account,
        demote_turn_state_owners_other_than, hydrate_recent_health_events_at,
        lookup_turn_state_owner, lookup_turn_state_owner_status, mark_account_success,
        record_turn_state_owner,
    };
    use super::store::{NewRequestLogRecord, insert_request_log_in_dir, load_recent_health_events_in_dir};
    use std::collections::HashSet;

    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("load col");
    col.routing_strategy = RoutingStrategy::Auto;
    col.transient_cooldown_ms = 30_000;

    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let acc_throttled = format!("acc-ov-throttled-{suffix}");
    let acc_throttled_zero = format!("acc-ov-zero-{suffix}");
    let acc_healthy = format!("acc-ov-healthy-{suffix}");
    let acc_recovered = format!("acc-ov-recovered-{suffix}");
    col.account_ids = vec![
        acc_throttled.clone(),
        acc_throttled_zero.clone(),
        acc_healthy.clone(),
        acc_recovered.clone(),
    ];
    // 复现真实死循环场景：受限账号因持续失败不扣额度而保持 99% 周额度，健康账号因持续干活周额度降至 60%
    let profiles = vec![
        mock_quota_profile(&acc_throttled, "plus", Some(99), Some(99), false),
        mock_quota_profile(&acc_throttled_zero, "plus", Some(98), Some(98), false),
        mock_quota_profile(&acc_healthy, "plus", Some(90), Some(60), false),
        mock_quota_profile(&acc_recovered, "plus", Some(95), Some(70), false),
    ];

    let t0 = 1_900_020_000_000_i64;
    let ov_opts = FailureCooldownOptions {
        retry_after_ms: Some(330_000),
        confirmed_quota: false,
        transient_rate_limit: true,
    };
    // 1. 正常 30s 冷却写入 + 0s 不冷却写入均应记录过载降权，且 30s 冷却到期后仍保持降权优先级低于健康号
    assert!(mark_account_failure_at(
        &acc_throttled,
        Some(503),
        "upstream_overloaded",
        "Our servers are currently overloaded. Please try again later.",
        false,
        30_000,
        ov_opts,
        t0,
    ));
    assert!(!mark_account_failure_at(
        &acc_throttled_zero,
        Some(503),
        "upstream_overloaded",
        "Our servers are currently overloaded. Please try again later.",
        false,
        0,
        ov_opts,
        t0,
    ));

    // t0 + 35s：30s UI 冷却已自然结束（账号恢复可用不锁池），但仍在 330s 过载降权缓冲窗内
    let t_after_30s = t0 + 35_000;
    let health_after_30s = build_account_health_list_at(&col, &profiles, t_after_30s);
    assert!(
        health_after_30s
            .iter()
            .find(|h| h.account_id == acc_throttled)
            .expect("throttled")
            .available
    );
    assert!(
        health_after_30s
            .iter()
            .find(|h| h.account_id == acc_throttled_zero)
            .expect("throttled_zero")
            .available
    );

    let empty_attempted = HashSet::new();
    let picked = select_upstream_account_at(
        &col,
        &col.api_keys[0],
        &profiles,
        "gpt-6.3-astra",
        None,
        None,
        &empty_attempted,
        false,
        t_after_30s,
    )
    .expect("pick healthy");
    assert_eq!(
        picked.id, acc_recovered,
        "healthy lower-quota account must outrank 99% overload-demoted accounts"
    );

    // 2. 故障转移时（attempted 非空），若存在近期已验证成功的健康号，应优先跳向已验证健康号而非未验证高额度号
    mark_account_success(&acc_healthy);
    let mut failover_attempted = HashSet::new();
    failover_attempted.insert(acc_throttled.clone());
    let rescued = select_upstream_account_at(
        &col,
        &col.api_keys[0],
        &profiles,
        "gpt-6.3-astra",
        None,
        None,
        &failover_attempted,
        false,
        t_after_30s,
    )
    .expect("rescue healthy");
    assert_eq!(rescued.id, acc_healthy);

    // 3. 若所有健康号都已尝试完毕，仍允许兜底调度过载降权号，绝不锁死返回 503
    let mut all_healthy_tried = HashSet::new();
    all_healthy_tried.insert(acc_healthy.clone());
    all_healthy_tried.insert(acc_recovered.clone());
    let fallback_pick = select_upstream_account_at(
        &col,
        &col.api_keys[0],
        &profiles,
        "gpt-6.3-astra",
        None,
        None,
        &all_healthy_tried,
        false,
        t_after_30s,
    )
    .expect("fallback demoted account");
    assert!(fallback_pick.id == acc_throttled || fallback_pick.id == acc_throttled_zero);

    // 4. 手动恢复立即解除过载降权，99% 账号重回队列首位
    recover_accounts(&[acc_throttled.clone()]);
    let picked_after_recover = select_upstream_account_at(
        &col,
        &col.api_keys[0],
        &profiles,
        "gpt-6.3-astra",
        None,
        None,
        &empty_attempted,
        false,
        t_after_30s,
    )
    .expect("picked after recover");
    assert_eq!(picked_after_recover.id, acc_throttled);

    // 5. x-codex-turn-state 故障降级：保留归属用于跨号剥离，但不再把已迁移到健康号的会话拉回异常号
    let ts_tok = format!("ts-hijack-{suffix}");
    record_turn_state_owner(&ts_tok, &acc_throttled);
    assert_eq!(
        lookup_turn_state_owner_status(&ts_tok),
        Some((acc_throttled.clone(), true))
    );
    assert_eq!(
        resolve_preferred_turn_state_account(Some(&acc_throttled), true, Some(&acc_healthy)),
        None
    );
    demote_turn_state_owners_for_account(&[ts_tok.clone()], &acc_throttled);
    assert_eq!(lookup_turn_state_owner(&ts_tok).as_deref(), Some(acc_throttled.as_str()));
    assert_eq!(
        lookup_turn_state_owner_status(&ts_tok),
        Some((acc_throttled.clone(), false))
    );
    assert_eq!(
        resolve_preferred_turn_state_account(Some(&acc_throttled), false, None),
        None
    );

    let ts_tok2 = format!("ts-migrated-{suffix}");
    record_turn_state_owner(&ts_tok2, &acc_throttled);
    demote_turn_state_owners_other_than(&[ts_tok2.clone()], &acc_healthy);
    assert_eq!(
        lookup_turn_state_owner_status(&ts_tok2),
        Some((acc_throttled.clone(), false))
    );

    // 6. SQLite 近期日志预热：重启后立即识别刚过载的账号并降权，同时已后续成功的账号保持健康、不产生 UI 冷却
    let acc_hyd_bad = format!("acc-hyd-bad-{suffix}");
    let acc_hyd_ok = format!("acc-hyd-ok-{suffix}");
    let acc_hyd_healed = format!("acc-hyd-healed-{suffix}");
    let now = now_ms();
    let base_record = |req_id: &str, ts: i64, acc: &str, success: bool, err: &str, attempts: serde_json::Value| {
        NewRequestLogRecord {
            timestamp: ts,
            request_id: req_id.to_string(),
            account_id: acc.to_string(),
            account_alias: acc.to_string(),
            account_email: String::new(),
            api_key_id: col.api_keys[0].id.clone(),
            api_key_label: col.api_keys[0].label.clone(),
            client_protocol: "responses".to_string(),
            upstream_protocol: "codex_oauth_responses".to_string(),
            model_id: "gpt-6.3-astra".to_string(),
            requested_model: "gpt-6.3-astra".to_string(),
            upstream_model: "gpt-6.3-astra".to_string(),
            request_kind: RequestKind::Text,
            reasoning_effort: Some("max".to_string()),
            success,
            http_status: Some(200),
            error_category: if success { String::new() } else { "stream_error".to_string() },
            error_message: err.to_string(),
            latency_ms: 8000,
            first_response_ms: Some(7000),
            output_generation_ms: None,
            input_tokens: 1000,
            output_tokens: 100,
            total_tokens: 1100,
            cached_tokens: 0,
            reasoning_tokens: 0,
            estimated_cost_usd: 0.0,
            session_id: None,
            thread_id: None,
            peer_ip: "127.0.0.1".to_string(),
            fallback_note: None,
            client_request_id: None,
            request_payload: None,
            response_payload: None,
            attempts_json: Some(attempts.to_string()),
        }
    };
    insert_request_log_in_dir(
        dir.path(),
        base_record(
            &format!("hyd-1-{suffix}"),
            now - 120_000,
            &acc_hyd_ok,
            true,
            "",
            json!([
                { "accountId": acc_hyd_bad, "status": 503, "cooldownMs": 350_000, "success": false, "error": "Our servers are currently overloaded. Please try again later." },
                { "accountId": acc_hyd_healed, "status": 503, "cooldownMs": 340_000, "success": false, "error": "Our servers are currently overloaded. Please try again later." },
                { "accountId": acc_hyd_ok, "status": 200, "success": true }
            ]),
        ),
        30,
    )
    .expect("insert log 1");
    insert_request_log_in_dir(
        dir.path(),
        base_record(
            &format!("hyd-2-{suffix}"),
            now - 30_000,
            &acc_hyd_healed,
            true,
            "",
            json!([{ "accountId": acc_hyd_healed, "status": 200, "success": true }]),
        ),
        30,
    )
    .expect("insert log 2");

    let events = load_recent_health_events_in_dir(dir.path(), OVERLOAD_HYDRATE_WINDOW_MS, now);
    assert!(hydrate_recent_health_events_at(&events, now) >= 3);

    col.account_ids = vec![acc_hyd_bad.clone(), acc_hyd_ok.clone(), acc_hyd_healed.clone()];
    let hyd_profiles = vec![
        mock_quota_profile(&acc_hyd_bad, "plus", Some(100), Some(100), false),
        mock_quota_profile(&acc_hyd_ok, "plus", Some(90), Some(60), false),
        mock_quota_profile(&acc_hyd_healed, "plus", Some(90), Some(75), false),
    ];
    let hyd_health = build_account_health_list_at(&col, &hyd_profiles, now);
    // 预热不产生虚假 UI 冷却
    assert!(hyd_health.iter().all(|h| h.available && h.cooldown_remaining_ms == 0));
    let picked_hyd = select_upstream_account_at(
        &col,
        &col.api_keys[0],
        &hyd_profiles,
        "gpt-6.3-astra",
        None,
        None,
        &empty_attempted,
        false,
        now,
    )
    .expect("pick hydrated");
    assert_eq!(
        picked_hyd.id, acc_hyd_healed,
        "hydrated healthy/healed account must beat 100% recently-overloaded account"
    );

    recover_accounts(&[
        acc_throttled,
        acc_throttled_zero,
        acc_healthy,
        acc_recovered,
        acc_hyd_bad,
        acc_hyd_ok,
        acc_hyd_healed,
    ]);
}

#[test]
fn account_installation_and_session_identity_mapping_isolate_cross_account_requests() {
    use super::identity::{
        account_identity_owner, apply_account_installation_id, map_session_identity_at,
        resolve_account_installation_id_at, rewrite_session_identities_with,
        strip_cross_account_state_anchors,
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("codex_service_identity.sqlite");
    let acc_a = mock_quota_profile("acc-iso-a", "plus", Some(90), Some(90), false);
    let acc_b = mock_quota_profile("acc-iso-b", "plus", Some(90), Some(90), false);

    // 1. 每个账号获得独立持久化 UUIDv4 installation_id，重复查询完全稳定，跨账号互不相同
    let inst_a1 = resolve_account_installation_id_at(&db_path, &acc_a).expect("inst a1");
    let inst_a2 = resolve_account_installation_id_at(&db_path, &acc_a).expect("inst a2");
    let inst_b = resolve_account_installation_id_at(&db_path, &acc_b).expect("inst b");
    assert_eq!(inst_a1, inst_a2);
    assert_ne!(inst_a1, inst_b);
    assert!(uuid::Uuid::parse_str(&inst_a1).is_ok());

    // 2. 同一账号内映射稳定保持 Prompt Cache，跨号映射完全隔离
    let owner_a = account_identity_owner(&acc_a);
    let owner_b = account_identity_owner(&acc_b);
    let map_a1 = map_session_identity_at(&db_path, "primary", &owner_a, "sess-shared-1").expect("a1");
    let map_a2 = map_session_identity_at(&db_path, "primary", &owner_a, "sess-shared-1").expect("a2");
    let map_b = map_session_identity_at(&db_path, "primary", &owner_b, "sess-shared-1").expect("b");
    assert_eq!(map_a1, map_a2);
    assert_ne!(map_a1, "sess-shared-1");
    assert_ne!(map_a1, map_b);

    // 3. 完整覆写请求头、client_metadata 与嵌套 turn-metadata，并保留 window_id `:0` 序号后缀
    let mut headers = vec![
        ("session-id".to_string(), "sess-shared-1".to_string()),
        ("thread-id".to_string(), "thread-shared-1".to_string()),
        ("x-client-request-id".to_string(), "thread-shared-1".to_string()),
        ("x-codex-window-id".to_string(), "thread-shared-1:2".to_string()),
        ("x-codex-installation-id".to_string(), "client-raw-install".to_string()),
        ("x-codex-turn-state".to_string(), "stale-turn-state".to_string()),
        (
            "x-codex-turn-metadata".to_string(),
            json!({
                "session_id": "sess-shared-1",
                "thread_id": "thread-shared-1",
                "window_id": "thread-shared-1:2",
                "prompt_cache_key": "sess-shared-1",
                "installation_id": "client-raw-install",
                "parent_response_id": "resp_old_owner",
                "x-codex-turn-state": "stale-turn-state"
            })
            .to_string(),
        ),
    ];
    let mut body = json!({
        "model": "gpt-6.3-astra",
        "prompt_cache_key": "sess-shared-1",
        "previous_response_id": "resp_old_owner",
        "conversation_id": "conv_old_owner",
        "installation_id": "client-raw-install",
        "client_metadata": {
            "session_id": "sess-shared-1",
            "thread_id": "thread-shared-1",
            "x-codex-window-id": "thread-shared-1:2",
            "installation_id": "client-raw-install",
            "parent_response_id": "resp_old_owner",
            "x-codex-turn-metadata": json!({
                "session_id": "sess-shared-1",
                "window_id": "thread-shared-1:2",
                "installation_id": "client-raw-install",
                "parent_response_id": "resp_old_owner"
            }).to_string()
        }
    });

    strip_cross_account_state_anchors(&mut headers, &mut body);
    rewrite_session_identities_with(&mut headers, &mut body, |orig| {
        map_session_identity_at(&db_path, "primary", &owner_b, orig).expect("map")
    });
    apply_account_installation_id(&inst_b, &mut headers, &mut body);

    let find = |k: &str| headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(find("x-codex-turn-state"), None);
    assert!(body.get("previous_response_id").is_none());
    assert!(body.get("conversation_id").is_none());
    assert!(body["client_metadata"].get("parent_response_id").is_none());
    assert_eq!(find("x-codex-installation-id"), Some(inst_b.as_str()));
    assert_eq!(body["installation_id"], inst_b);
    assert_eq!(body["client_metadata"]["installation_id"], inst_b);
    assert_eq!(find("session-id"), Some(map_b.as_str()));
    assert_eq!(body["prompt_cache_key"], map_b);
    let mapped_thread = map_session_identity_at(&db_path, "primary", &owner_b, "thread-shared-1").expect("t");
    assert_eq!(find("thread-id"), Some(mapped_thread.as_str()));
    assert_eq!(find("x-codex-window-id"), Some(format!("{mapped_thread}:2").as_str()));
    let hdr_meta: serde_json::Value =
        serde_json::from_str(find("x-codex-turn-metadata").expect("hdr meta")).expect("json");
    assert_eq!(hdr_meta["installation_id"], inst_b);
    assert_eq!(hdr_meta["session_id"], map_b);
    assert_eq!(hdr_meta["window_id"], format!("{mapped_thread}:2"));
    assert!(hdr_meta.get("parent_response_id").is_none());
    assert!(hdr_meta.get("x-codex-turn-state").is_none());
}

#[test]
fn codex_wire_normalization_strips_default_service_tier_and_compresses_large_zstd_bodies() {
    use super::gateway::{
        ClientProtocol, extract_request_identities, maybe_compress_codex_request_body,
        prepare_codex_oauth_upstream_request,
    };
    use std::io::Read as _;

    let long_id = format!("fc_{}", "a".repeat(80));
    let long_call = format!("call_{}", "b".repeat(80));
    let body = json!({
        "model": "gpt-6.3-astra",
        "service_tier": "default",
        "temperature": 0.7,
        "top_p": 0.9,
        "max_completion_tokens": 4096,
        "truncation": "auto",
        "user": "local-user",
        "safety_identifier": "sec-1",
        "generate": true,
        "stream_options": { "include_usage": true, "reasoning_summary_delivery": "concise" },
        "tools": [{ "type": "web_search_preview" }],
        "input": [
            {
                "type": "message",
                "role": "system",
                "content": [{ "type": "input_text", "text": "rule", "prompt_cache_breakpoint": true }]
            },
            {
                "type": "function_call",
                "id": long_id,
                "call_id": long_call,
                "name": "exec_command",
                "arguments": "{}"
            },
            {
                "type": "function_call_output",
                "call_id": long_call,
                "output": "ok"
            }
        ],
        "stream": true
    });
    let ids = extract_request_identities(&[], &body);
    let (out_headers, out_body, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &body,
        &[],
        &ids,
        "primary",
        "acc-1",
        "gpt-6.3-astra",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("prepare");

    // 根因验证：service_tier: "default" 必须被彻底移除，routing hint 绝不含 `;tier=default`
    assert!(out_body.get("service_tier").is_none());
    let hint = out_headers
        .iter()
        .find(|(k, _)| k == "x-codex-routing-hint")
        .map(|(_, v)| v.as_str());
    assert_eq!(hint, Some("model=gpt-6.3-astra"));

    // 非 ChatGPT 后端字段被剥离，官方字段被规范化
    for stripped in [
        "temperature",
        "top_p",
        "max_completion_tokens",
        "truncation",
        "user",
        "safety_identifier",
        "generate",
    ] {
        assert!(out_body.get(stripped).is_none(), "{stripped} should be stripped");
    }
    assert_eq!(out_body["include"], json!(["reasoning.encrypted_content"]));
    assert_eq!(out_body["parallel_tool_calls"], json!(true));
    assert_eq!(out_body["stream_options"], json!({ "reasoning_summary_delivery": "concise" }));
    assert_eq!(out_body["tools"][0]["type"], "web_search");
    assert_eq!(out_body["input"][0]["role"], "developer");
    assert!(out_body["input"][0]["content"][0].get("prompt_cache_breakpoint").is_none());
    let norm_id = out_body["input"][1]["id"].as_str().expect("id");
    let norm_call_1 = out_body["input"][1]["call_id"].as_str().expect("call 1");
    let norm_call_2 = out_body["input"][2]["call_id"].as_str().expect("call 2");
    assert!(norm_id.chars().count() <= 64);
    assert!(norm_call_1.len() <= 64);
    assert_eq!(norm_call_1, norm_call_2);

    // 大上下文请求体自动做 zstd 压缩且无损还原；重复内联图片跳过压缩
    let large_body = json!({
        "model": "gpt-6.3-astra",
        "input": [{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hello world ".repeat(400) }] }]
    });
    let plain = serde_json::to_vec(&large_body).expect("plain");
    let compressed = maybe_compress_codex_request_body(&large_body, &plain).expect("compressed");
    assert!(compressed.len() < plain.len());
    let mut decoded = Vec::new();
    zstd::stream::read::Decoder::new(compressed.as_slice())
        .expect("decoder")
        .read_to_end(&mut decoded)
        .expect("decode");
    assert_eq!(decoded, plain);

    let dup_img_body = json!({
        "model": "gpt-6.3-astra",
        "input": [{
            "type": "message",
            "role": "user",
            "content": [
                { "type": "input_image", "image_url": format!("data:image/png;base64,{}", "A".repeat(2048)) },
                { "type": "input_image", "image_url": format!("data:image/png;base64,{}", "A".repeat(2048)) }
            ]
        }]
    });
    let dup_plain = serde_json::to_vec(&dup_img_body).expect("dup plain");
    assert!(maybe_compress_codex_request_body(&dup_img_body, &dup_plain).is_none());
}

#[test]
fn model_scoped_overload_cooldown_and_backoff_recovery_do_not_block_other_models() {
    use super::gateway::{
        OVERLOAD_RECOVERY_WINDOW_MS, compute_overload_recovery_delay_ms,
        effective_max_credential_attempts,
    };
    use super::routing::{mark_account_model_failure_at, mark_account_model_success};

    let dir = tempfile::tempdir().expect("tempdir");
    let mut col = load_collection_in_dir(dir.path()).expect("col");
    assert!(col.session_identity_mapping);
    assert_eq!(col.max_retry_credentials, 0);
    assert_eq!(effective_max_credential_attempts(0, 19), 19);
    assert_eq!(effective_max_credential_attempts(6, 19), 7);

    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let acc_a = format!("acc-model-iso-a-{suffix}");
    let acc_b = format!("acc-model-iso-b-{suffix}");
    col.account_ids = vec![acc_a.clone(), acc_b.clone()];
    let profiles = vec![
        mock_quota_profile(&acc_a, "plus", Some(95), Some(95), false),
        mock_quota_profile(&acc_b, "plus", Some(80), Some(70), false),
    ];
    let t0 = 1_900_050_000_000_i64;

    // 账号 A 在 gpt-6.3-astra 上触发 503 过载：仅对 gpt-6.3-astra 记 3s 软冷却与降权
    assert!(mark_account_model_failure_at(
        &acc_a,
        Some("gpt-6.3-astra"),
        Some(503),
        "upstream_overloaded",
        "Our servers are currently overloaded. Please try again later.",
        false,
        30_000,
        FailureCooldownOptions {
            retry_after_ms: Some(330_000),
            confirmed_quota: false,
            transient_rate_limit: true,
        },
        t0,
    ));

    let empty = std::collections::HashSet::new();
    // 路由 gpt-6.3-astra 时跳过过载的 A，选择健康的 B
    let picked_astra = select_upstream_account_at(
        &col,
        &col.api_keys[0],
        &profiles,
        "gpt-6.3-astra",
        None,
        None,
        &empty,
        false,
        t0 + 1_000,
    )
    .expect("pick astra");
    assert_eq!(picked_astra.id, acc_b);

    // 路由 gpt-6.2-sol 时，A 未受影响且额度更高，依然可直接命中 A！
    let picked_sol = select_upstream_account_at(
        &col,
        &col.api_keys[0],
        &profiles,
        "gpt-6.2-sol",
        None,
        None,
        &empty,
        false,
        t0 + 1_000,
    )
    .expect("pick sol");
    assert_eq!(picked_sol.id, acc_a);

    // A 在 gpt-6.3-astra 成功一次后即刻恢复健康
    mark_account_model_success(&acc_a, Some("gpt-6.3-astra"));
    let health = build_account_health_list_at(&col, &profiles, t0 + 1_500);
    assert!(health.iter().all(|h| h.available && h.cooldown_remaining_ms == 0));

    // 25s 过载退避恢复窗口：3 轮指数退避 + 抖动，超轮次或超窗口停止
    let d0 = compute_overload_recovery_delay_ms(0, 0, 50).expect("r0");
    let d1 = compute_overload_recovery_delay_ms(1, 2_000, 50).expect("r1");
    let d2 = compute_overload_recovery_delay_ms(2, 6_000, 50).expect("r2");
    assert_eq!(d0, 1_050);
    assert_eq!(d1, 2_050);
    assert_eq!(d2, 4_050);
    assert!(compute_overload_recovery_delay_ms(3, 10_000, 0).is_none());
    assert!(compute_overload_recovery_delay_ms(0, OVERLOAD_RECOVERY_WINDOW_MS - 500, 0).is_none());

    recover_accounts(&[acc_a, acc_b]);
}

#[test]
fn codex_responses_lite_forces_parallel_tool_calls_false_and_filters_tools() {
    use super::gateway::{
        ClientProtocol, extract_request_identities, prepare_codex_oauth_upstream_request,
    };

    // 场景 1：携带 Responses-Lite 头且无 tools（客户端传 false 或未传），绝不能删除 parallel_tool_calls
    let lite_headers = vec![(
        "X-OpenAI-Internal-Codex-Responses-Lite".to_string(),
        "true".to_string(),
    )];
    let no_tools_body = json!({
        "model": "gpt-6.3-astra",
        "input": [{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }],
        "parallel_tool_calls": false,
        "stream": true
    });
    let ids = extract_request_identities(&lite_headers, &no_tools_body);
    let (_, out_no_tools, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &no_tools_body,
        &lite_headers,
        &ids,
        "primary",
        "acc-1",
        "gpt-6.3-astra",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("prepare lite without tools");
    assert_eq!(out_no_tools["parallel_tool_calls"], json!(false));

    // 场景 2：携带 Responses-Lite 头且有混合 tools（含 true），必须强制 false 并过滤非 Lite 托管工具
    let mixed_tools_body = json!({
        "model": "gpt-6.3-astra",
        "parallel_tool_calls": true,
        "tools": [
            { "type": "web_search_preview" },
            { "type": "tool_search", "execution": "server" },
            { "type": "tool_search", "execution": "client" },
            { "type": "function", "name": "read_file", "parameters": { "type": "object", "properties": {} } }
        ],
        "tool_choice": { "type": "web_search_preview" },
        "input": [
            { "type": "additional_tools", "tools": [{ "type": "web_search" }] },
            { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "inspect" }] }
        ],
        "stream": true
    });
    let (_, out_mixed, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &mixed_tools_body,
        &lite_headers,
        &ids,
        "primary",
        "acc-1",
        "gpt-6.3-astra",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("prepare lite with mixed tools");
    assert_eq!(out_mixed["parallel_tool_calls"], json!(false));
    assert!(out_mixed.get("tool_choice").is_none());
    let tools = out_mixed["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["type"], "tool_search");
    assert_eq!(tools[0]["execution"], "client");
    assert_eq!(tools[1]["type"], "function");
    assert_eq!(out_mixed["input"].as_array().expect("input").len(), 1);

    // 场景 3：未传 Lite 头但 client_metadata 启用了 Lite（支持字符串 " True "），自动补齐头并强制 false
    let meta_lite_body = json!({
        "model": "gpt-6.3-astra",
        "client_metadata": {
            "ws_request_header_x_openai_internal_codex_responses_lite": " True "
        },
        "tools": [
            { "type": "web_search" },
            { "type": "function", "name": "ping", "parameters": { "type": "object", "properties": {} } }
        ],
        "input": [],
        "stream": true
    });
    let meta_ids = extract_request_identities(&[], &meta_lite_body);
    let (out_meta_headers, out_meta_body, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &meta_lite_body,
        &[],
        &meta_ids,
        "primary",
        "acc-1",
        "gpt-6.3-astra",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("prepare metadata lite");
    assert_eq!(out_meta_body["parallel_tool_calls"], json!(false));
    assert_eq!(out_meta_body["tools"].as_array().expect("tools").len(), 1);
    assert!(
        out_meta_headers
            .iter()
            .any(|(k, v)| k == "x-openai-internal-codex-responses-lite" && v == "true")
    );

    // 场景 4：Lite + image_gen 命名空间工具：保留工具且 parallel_tool_calls 仍为 false
    let image_lite_body = json!({
        "model": "gpt-6.3-astra",
        "tools": [
            { "type": "namespace", "name": "image_gen", "tools": [{ "name": "imagegen" }] },
            { "type": "web_search" }
        ],
        "input": [],
        "stream": true
    });
    let (_, out_img_lite, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &image_lite_body,
        &lite_headers,
        &ids,
        "primary",
        "acc-1",
        "gpt-6.3-astra",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("prepare image lite");
    assert_eq!(out_img_lite["parallel_tool_calls"], json!(false));
    assert_eq!(out_img_lite["tools"].as_array().expect("tools").len(), 2);

    // 场景 5：普通非 Lite 且无 tools 的请求，仍然移除 parallel_tool_calls
    let (_, out_plain_no_tools, _) = prepare_codex_oauth_upstream_request(
        ClientProtocol::Responses,
        &no_tools_body,
        &[],
        &meta_ids,
        "primary",
        "acc-1",
        "gpt-6.2-sol",
        AccountSpeedTier::Standard,
        false,
    )
    .expect("prepare non-lite without tools");
    assert!(out_plain_no_tools.get("parallel_tool_calls").is_none());
}
