//! 全系统模型定价单元测试：覆盖 models.dev / LiteLLM 解析、剥壳查价、CRUD、一键同步保护自定义与自动间隔吸附。

use serde_json::json;

use super::catalog::{format_million, parse_litellm, parse_models_dev};
use super::constants::{catalog_refresh_interval_label, snap_catalog_refresh_interval_minutes};
use super::lookup::{calculate_cost, find_in_rows, model_pricing_candidates};
use super::store::{
    apply_fetched_catalog_at, delete_at, list_at, open_and_init_db_at, save_at,
    set_refresh_interval_minutes_at,
};
use super::types::{FetchedCatalog, ModelPricingListQuery, ModelPricingRates, ModelPricingSaveInput};

fn models_dev_fixture() -> serde_json::Value {
    json!({
        "anthropic": {
            "id": "anthropic",
            "models": {
                "claude-opus-5": {
                    "id": "claude-opus-5",
                    "name": "Claude Opus 5",
                    "modalities": { "output": ["text"] },
                    "cost": { "input": 5, "output": 25, "cache_read": 0.5, "cache_write": 6.25 }
                },
                "claude-sonnet-5": {
                    "id": "claude-sonnet-5",
                    "name": "Claude Sonnet 5",
                    "modalities": { "output": ["text"] },
                    "cost": { "input": 2, "output": 10, "cache_read": 0.2, "cache_write": 2.5 }
                }
            }
        },
        "openai": {
            "id": "openai",
            "models": {
                "gpt-5.6": {
                    "id": "gpt-5.6",
                    "name": "GPT-5.6 Sol",
                    "modalities": { "output": ["text"] },
                    "cost": { "input": 4, "output": 20, "cache_read": 0.4, "cache_write": 5 }
                },
                "brand-new-catalog-model": {
                    "id": "brand-new-catalog-model",
                    "name": "Brand New",
                    "modalities": { "output": ["text"] },
                    "cost": { "input": 1.5, "output": 6, "cache_read": 0.15 }
                },
                "skip-image": {
                    "name": "Image Only",
                    "modalities": { "output": ["image"] },
                    "cost": { "input": 1, "output": 2 }
                },
                "skip-free": {
                    "name": "Free",
                    "modalities": { "output": ["text"] },
                    "cost": { "input": 0, "output": 0 }
                }
            }
        },
        "openrouter": {
            "id": "openrouter",
            "models": {
                "should-skip-reseller": {
                    "name": "Reseller",
                    "modalities": { "output": ["text"] },
                    "cost": { "input": 1, "output": 2 }
                }
            }
        }
    })
}

#[test]
fn parses_models_dev_and_litellm_official_chat_models_only() {
    assert_eq!(format_million(2.5), "2.5");
    assert_eq!(format_million(0.0056), "0.0056");
    assert_eq!(format_million(0.0), "0");
    assert_eq!(format_million(15.0), "15");

    let rows = parse_models_dev(&models_dev_fixture()).expect("parse models.dev");
    let mut ids: Vec<&str> = rows.iter().map(|r| r.model_id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        vec![
            "brand-new-catalog-model",
            "claude-opus-5",
            "claude-sonnet-5",
            "gpt-5.6"
        ]
    );
    let gpt = rows.iter().find(|r| r.model_id == "gpt-5.6").unwrap();
    assert_eq!(gpt.input_cost_per_million, "4");
    assert_eq!(gpt.cache_creation_cost_per_million, "5");

    let lite = parse_litellm(&json!({
        "sample_spec": {},
        "gpt-4o": {
            "litellm_provider": "openai",
            "mode": "chat",
            "input_cost_per_token": 2.5e-6,
            "output_cost_per_token": 1e-5,
            "cache_read_input_token_cost": 1.25e-6
        },
        "azure/gpt-4o": {
            "litellm_provider": "azure",
            "mode": "chat",
            "input_cost_per_token": 2.5e-6,
            "output_cost_per_token": 1e-5
        }
    }))
    .expect("parse litellm");
    assert_eq!(lite.len(), 1);
    assert_eq!(lite[0].model_id, "gpt-4o");
    assert_eq!(lite[0].input_cost_per_million, "2.5");
    assert_eq!(lite[0].cache_read_cost_per_million, "1.25");
}

#[test]
fn strips_namespace_date_effort_and_thinking_suffixes_and_calculates_both_modes() {
    let candidates = model_pricing_candidates("anthropic/claude-sonnet-4-5-20250929[1m]");
    assert!(candidates.contains(&"claude-sonnet-4-5-20250929".to_string()));
    assert!(candidates.contains(&"claude-sonnet-4-5".to_string()));

    let rows = vec![
        ModelPricingRates {
            model_id: "claude-sonnet-4-5".to_string(),
            display_name: "Claude Sonnet 4.5".to_string(),
            input: 3.0,
            output: 15.0,
            cache_read: 0.3,
            cache_creation: 3.75,
            builtin: true,
        },
        ModelPricingRates {
            model_id: "gpt-5.4".to_string(),
            display_name: "GPT-5.4".to_string(),
            input: 2.5,
            output: 15.0,
            cache_read: 0.25,
            cache_creation: 0.0,
            builtin: true,
        },
        ModelPricingRates {
            model_id: "o3-mini".to_string(),
            display_name: "OpenAI o3-mini".to_string(),
            input: 0.55,
            output: 2.2,
            cache_read: 0.55,
            cache_creation: 0.0,
            builtin: true,
        },
    ];
    let by_id = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.model_id.clone(), i))
        .collect();

    assert_eq!(
        find_in_rows(&rows, &by_id, "claude-sonnet-4-5-thinking")
            .unwrap()
            .input,
        3.0
    );
    assert_eq!(find_in_rows(&rows, &by_id, "gpt-5.4-high").unwrap().input, 2.5);
    // 短模型名 o3 不得误命中 o3-mini
    assert!(find_in_rows(&rows, &by_id, "o3").is_none());

    // OpenAI / Codex 口径：input 已含缓存，需先扣减
    let codex_cost = calculate_cost(true, 1_000_000, 100_000, 400_000, 0, Some(&rows[1]));
    assert!(codex_cost.priced);
    // billable_input = 600_000 * 2.5 / 1e6 = 1.5; cache_read = 400_000 * 0.25 / 1e6 = 0.1; output = 100_000 * 15 / 1e6 = 1.5
    assert!((codex_cost.total - 3.1).abs() < 1e-9);

    // Antigravity / Anthropic 口径：input 不含缓存
    let ag_cost = calculate_cost(false, 1_000_000, 100_000, 400_000, 200_000, Some(&rows[0]));
    assert!(ag_cost.priced);
    // input = 3.0; output = 1.5; cache_read = 0.12; cache_write = 0.75 => 5.37
    assert!((ag_cost.total - 5.37).abs() < 1e-9);
}

#[test]
fn sync_updates_builtin_preserves_custom_and_survives_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("model_pricing.sqlite");

    // 1. 保存自定义价格覆盖内置模型
    save_at(
        &db_path,
        &ModelPricingSaveInput {
            model_id: "claude-sonnet-5".to_string(),
            display_name: "我改过的 Sonnet".to_string(),
            input_cost_per_million: "99".to_string(),
            output_cost_per_million: "88".to_string(),
            cache_read_cost_per_million: "1".to_string(),
            cache_creation_cost_per_million: "2".to_string(),
        },
    )
    .expect("save custom");

    // 2. 应用远程价目表
    let pulled = FetchedCatalog {
        source: "models.dev".to_string(),
        rows: parse_models_dev(&models_dev_fixture()).expect("parse"),
    };
    let res = apply_fetched_catalog_at(&db_path, &pulled).expect("apply catalog");
    assert_eq!(res.source, "models.dev");
    assert_eq!(res.skipped_custom, 1);
    assert!(res.added >= 1);
    assert!(res.updated >= 1);

    // 3. 验证自定义行未被覆盖、远程行已更新、新模型已加入
    let list = list_at(&db_path, Some(&ModelPricingListQuery::default())).expect("list");
    let custom = list
        .items
        .iter()
        .find(|i| i.model_id == "claude-sonnet-5")
        .unwrap();
    assert!(!custom.builtin);
    assert_eq!(custom.input_cost_per_million, "99");

    let gpt = list.items.iter().find(|i| i.model_id == "gpt-5.6").unwrap();
    assert!(gpt.builtin);
    assert_eq!(gpt.input_cost_per_million, "4");

    let added = list
        .items
        .iter()
        .find(|i| i.model_id == "brand-new-catalog-model")
        .unwrap();
    assert_eq!(added.display_name, "Brand New");
    assert!(list.last_synced_at_ms.is_some());
    assert_eq!(list.last_sync_source.as_deref(), Some("models.dev"));

    // 4. 模拟重启重新打开 DB：种子只补缺，不把拉到的新价盖回
    let _conn = open_and_init_db_at(&db_path).expect("reopen");
    let after_reopen = list_at(&db_path, None).expect("list after reopen");
    let gpt_again = after_reopen
        .items
        .iter()
        .find(|i| i.model_id == "gpt-5.6")
        .unwrap();
    assert_eq!(gpt_again.input_cost_per_million, "4");
    let custom_again = after_reopen
        .items
        .iter()
        .find(|i| i.model_id == "claude-sonnet-5")
        .unwrap();
    assert_eq!(custom_again.input_cost_per_million, "99");

    // 5. 删除自定义行与修改自动刷新间隔
    assert!(delete_at(&db_path, "claude-sonnet-5").expect("delete"));
    assert_eq!(snap_catalog_refresh_interval_minutes(1), 5);
    assert_eq!(catalog_refresh_interval_label(180), "每3小时刷新");
    let interval = set_refresh_interval_minutes_at(&db_path, 30).expect("set interval");
    assert_eq!(interval.refresh_interval_minutes, 30);
    assert_eq!(interval.message, "已设为每30分钟刷新");
    let listed = list_at(&db_path, None).expect("list interval");
    assert_eq!(listed.refresh_interval_minutes, 30);
}
