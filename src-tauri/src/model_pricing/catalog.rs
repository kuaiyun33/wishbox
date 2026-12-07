//! 从开源价目接口拉取官方模型单价（美元 / 每百万 Token）。
//!
//! 说明：
//! - 主源为 `models.dev/api.json`（已经是每百万 Token 美元，包含缓存读写单价）；
//! - 主源失败时自动回落至 LiteLLM 的 `model_prices_and_context_window.json`（按单 Token 价格换算）；
//! - 仅收录官方模型实验室，跳过 OpenRouter / Azure / Bedrock 等转售网关重复条目。

use std::collections::HashSet;
use std::time::Duration;

use serde_json::Value;

use super::constants::{
    CATALOG_PROVIDERS, FETCH_TIMEOUT_SECS, LITELLM_PROVIDERS, LITELLM_URL, MILLION, MODELS_DEV_URL,
};
use super::types::{CatalogPricingRow, FetchedCatalog};

/// 将每百万 Token 美元单价格式化为干净的非负十进制字符串（最多 6 位小数，无浮点尾巴与科学计数法）。
pub(crate) fn format_million(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return "0".to_string();
    }
    let scaled = (value * 1_000_000.0).round();
    if !scaled.is_finite() || scaled <= 0.0 {
        return "0".to_string();
    }
    let micro = scaled as u128;
    let integer_part = micro / 1_000_000;
    let frac_part = micro % 1_000_000;
    if frac_part == 0 {
        return integer_part.to_string();
    }
    let frac = format!("{frac_part:06}");
    let trimmed = frac.trim_end_matches('0');
    format!("{integer_part}.{trimmed}")
}

/// 剥离供应商路径并将 `@` 替换为 `-` 后转小写。
pub(crate) fn bare_model_id(raw_id: &str) -> String {
    let text = raw_id.trim().replace('@', "-");
    let last = match text.rfind('/') {
        Some(idx) => &text[idx + 1..],
        None => text.as_str(),
    };
    last.trim().to_ascii_lowercase()
}

fn json_number(value: Option<&Value>) -> Option<f64> {
    let v = value?;
    if let Some(n) = v.as_f64() {
        return n.is_finite().then_some(n);
    }
    if let Some(s) = v.as_str() {
        let parsed = s.trim().parse::<f64>().ok()?;
        return parsed.is_finite().then_some(parsed);
    }
    None
}

fn has_text_output(model: &Value) -> bool {
    let Some(output) = model
        .get("modalities")
        .and_then(|m| m.get("output"))
        .and_then(|o| o.as_array())
    else {
        return true;
    };
    if output.is_empty() {
        return true;
    }
    output
        .iter()
        .any(|item| item.as_str().is_some_and(|s| s.eq_ignore_ascii_case("text")))
}

/// 解析 `models.dev/api.json` 响应体。
pub(crate) fn parse_models_dev(json: &Value) -> Result<Vec<CatalogPricingRow>, String> {
    let Some(root) = json.as_object() else {
        return Err("models.dev 价目格式不对".to_string());
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut rows: Vec<CatalogPricingRow> = Vec::new();

    for &provider_id in CATALOG_PROVIDERS {
        let Some(models) = root
            .get(provider_id)
            .and_then(|p| p.get("models"))
            .and_then(|m| m.as_object())
        else {
            continue;
        };
        for (raw_id, model) in models {
            if !model.is_object() || !has_text_output(model) {
                continue;
            }
            let Some(cost) = model.get("cost").and_then(|c| c.as_object()) else {
                continue;
            };
            let Some(input) = json_number(cost.get("input")) else {
                continue;
            };
            let Some(output) = json_number(cost.get("output")) else {
                continue;
            };
            if input < 0.0 || output < 0.0 || (input == 0.0 && output == 0.0) {
                continue;
            }
            let candidate_id = model
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or(raw_id.as_str());
            let model_id = bare_model_id(candidate_id);
            if model_id.is_empty() || !seen.insert(model_id.clone()) {
                continue;
            }
            let display_name = model
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(model_id.as_str())
                .to_string();
            let cache_read = json_number(cost.get("cache_read")).unwrap_or(0.0);
            let cache_write = json_number(cost.get("cache_write")).unwrap_or(0.0);
            rows.push(CatalogPricingRow {
                model_id,
                display_name,
                input_cost_per_million: format_million(input),
                output_cost_per_million: format_million(output),
                cache_read_cost_per_million: format_million(cache_read),
                cache_creation_cost_per_million: format_million(cache_write),
            });
        }
    }

    Ok(rows)
}

fn is_chat_mode(mode: Option<&str>) -> bool {
    match mode {
        None | Some("") => true,
        Some(m) => m.eq_ignore_ascii_case("chat") || m.eq_ignore_ascii_case("completion"),
    }
}

/// 解析 LiteLLM `model_prices_and_context_window.json` 响应体。
pub(crate) fn parse_litellm(json: &Value) -> Result<Vec<CatalogPricingRow>, String> {
    let Some(root) = json.as_object() else {
        return Err("LiteLLM 价目格式不对".to_string());
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut rows: Vec<CatalogPricingRow> = Vec::new();

    for (raw_id, spec) in root {
        if raw_id == "sample_spec" || !spec.is_object() {
            continue;
        }
        if raw_id.contains('/') {
            continue;
        }
        let mode = spec.get("mode").and_then(|v| v.as_str());
        if !is_chat_mode(mode) {
            continue;
        }
        let provider = spec
            .get("litellm_provider")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if !provider.is_empty() && !LITELLM_PROVIDERS.contains(&provider.as_str()) {
            continue;
        }
        let Some(input_per_token) = json_number(spec.get("input_cost_per_token")) else {
            continue;
        };
        let Some(output_per_token) = json_number(spec.get("output_cost_per_token")) else {
            continue;
        };
        let input = input_per_token * MILLION;
        let output = output_per_token * MILLION;
        if input < 0.0 || output < 0.0 || (input == 0.0 && output == 0.0) {
            continue;
        }
        let model_id = bare_model_id(raw_id);
        if model_id.is_empty() || !seen.insert(model_id.clone()) {
            continue;
        }
        let display_name = spec
            .get("display_name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(model_id.as_str())
            .to_string();
        let cache_read = json_number(spec.get("cache_read_input_token_cost"))
            .map(|v| v * MILLION)
            .unwrap_or(0.0);
        let cache_write = json_number(spec.get("cache_creation_input_token_cost"))
            .map(|v| v * MILLION)
            .unwrap_or(0.0);
        rows.push(CatalogPricingRow {
            model_id,
            display_name,
            input_cost_per_million: format_million(input),
            output_cost_per_million: format_million(output),
            cache_read_cost_per_million: format_million(cache_read),
            cache_creation_cost_per_million: format_million(cache_write),
        });
    }

    Ok(rows)
}

fn build_http_client(proxy_url: Option<&str>) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .connect_timeout(Duration::from_secs(15))
        .user_agent("wishbox/0.1.0");
    if let Some(raw_proxy) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(proxy) = reqwest::Proxy::all(raw_proxy) {
            builder = builder.proxy(proxy);
        }
    }
    builder
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))
}

fn get_json(client: &reqwest::blocking::Client, url: &str) -> Result<Value, String> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .map_err(|e| format!("请求失败：{e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {} {}", status.as_u16(), url));
    }
    let data: Value = response
        .json()
        .map_err(|e| format!("解析 JSON 失败：{e}"))?;
    if !data.is_object() {
        return Err("返回的不是 JSON 对象".to_string());
    }
    Ok(data)
}

/// 从远程开源价目拉取官方单价：先尝试 `models.dev`，失败再自动回落到 `LiteLLM`。
pub(crate) fn fetch_catalog(proxy_url: Option<&str>) -> Result<FetchedCatalog, String> {
    let client = build_http_client(proxy_url)?;
    let mut errors: Vec<String> = Vec::new();

    type ParserFn = fn(&Value) -> Result<Vec<CatalogPricingRow>, String>;
    let sources: [(&str, &str, ParserFn); 2] = [
        ("models.dev", MODELS_DEV_URL, parse_models_dev),
        ("LiteLLM", LITELLM_URL, parse_litellm),
    ];

    for (name, url, parser) in sources {
        match get_json(&client, url).and_then(|json| parser(&json)) {
            Ok(rows) if !rows.is_empty() => {
                return Ok(FetchedCatalog {
                    source: name.to_string(),
                    rows,
                });
            }
            Ok(_) => {
                errors.push(format!("{name}：没有可用的聊天模型单价"));
            }
            Err(err) => {
                errors.push(format!("{name}：{err}"));
            }
        }
    }

    Err(format!("拉取价目失败。{}", errors.join("；")))
}
