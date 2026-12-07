//! Codex 服务模块单元测试：覆盖存储、多协议转换、模型规则、流式探针、WebSocket 握手校验与胶囊脚本。

use super::cdp_ws::{is_safe_loopback_cdp_ws, websocket_accept_key};
use super::desktop_capsule::{build_cleanup_script, build_injection_script};
use super::models::*;
use super::protocol::*;
use super::routing::compute_pool_quota_overview;
use super::store::*;
use crate::accounts::{
    AccountProfile, ApiProviderConfig, AuthSummary, DetectedLimit, QuotaRule, RouteHealth,
    SecretEnvelope, UsageStats,
};
use serde_json::json;
use std::time::Instant;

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

    let catalog = effective_model_catalog(&col, &[], Some(&col.api_keys[0]));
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
            request_payload: None,
            response_payload: None,
            attempts_json: None,
        },
        30,
    )
    .expect("insert log");

    let page = query_request_logs_in_dir(dir.path(), &RequestLogQuery::default()).expect("query");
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

    let mut body = json!({
        "input": [
            {
                "type": "reasoning",
                "summary": [{ "type": "summary_text", "text": "kept" }],
                "content": [],
                "encrypted_content": "gAAAA_opaque"
            },
            {
                "type": "reasoning",
                "summary": [],
                "content": [{ "type": "reasoning_text", "text": "migrated thought" }]
            },
            {
                "type": "reasoning",
                "content": null
            }
        ]
    });
    sanitize_codex_oauth_reasoning(&mut body);
    // 空数组 content: [] 必须保持为 []，不能被改写成 null
    assert_eq!(body["input"][0]["content"], json!([]));
    assert_eq!(body["input"][0]["encrypted_content"], "gAAAA_opaque");
    // 非空 reasoning_text 在 summary 为空时迁移到 summary，再将 content 置为 []
    assert_eq!(body["input"][1]["summary"][0]["type"], "summary_text");
    assert_eq!(body["input"][1]["summary"][0]["text"], "migrated thought");
    assert_eq!(body["input"][1]["content"], json!([]));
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
