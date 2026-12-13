//! Codex 服务在线连通性与多协议对话测试。

use super::gateway::{is_running, start_gateway};
use super::model_catalog;
use super::models::*;
use super::protocol::effective_model_catalog;
use super::store::load_collection;
use crate::accounts::load_store;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tauri::AppHandle;

pub(crate) fn run_service_test(
    app: &AppHandle,
    input: ServiceTestRequest,
) -> Result<ServiceTestResult, String> {
    let collection = load_collection(app)?;
    let api_key = collection
        .api_keys
        .iter()
        .find(|key| key.enabled && input.api_key_id.as_deref().is_none_or(|id| key.id == id))
        .ok_or_else(|| "没有可用的 API Key".to_string())?;

    let protocol = input
        .protocol
        .as_deref()
        .unwrap_or("chat_completions")
        .trim()
        .to_ascii_lowercase();
    let model = if let Some(model) = input
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        model.to_owned()
    } else {
        let store = load_store(app)?;
        effective_model_catalog(
            &collection,
            &store.profiles,
            &model_catalog::read(app),
            Some(api_key),
        )
        .into_iter()
        .next()
        .ok_or_else(|| "所选 API Key 暂无可用模型".to_string())?
    };
    if !is_running() {
        start_gateway(app, &collection)?;
    }
    let prompt = input
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Reply with exactly: OK")
        .to_string();

    let host = "127.0.0.1";
    let port = collection.port;
    let client = Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| format!("创建测试客户端失败：{e}"))?;

    let started = Instant::now();
    let (url, body, use_anthropic_header) = match protocol.as_str() {
        "responses" => (
            format!("http://{host}:{port}/v1/responses"),
            json!({
                "model": model,
                "input": prompt,
                "stream": false,
                "store": false
            }),
            false,
        ),
        "anthropic_messages" | "anthropic" => (
            format!("http://{host}:{port}/v1/messages"),
            json!({
                "model": model,
                "max_tokens": 256,
                "messages": [{ "role": "user", "content": prompt }],
                "stream": false
            }),
            true,
        ),
        _ => (
            format!("http://{host}:{port}/v1/chat/completions"),
            json!({
                "model": model,
                "messages": [{ "role": "user", "content": prompt }],
                "stream": false
            }),
            false,
        ),
    };

    let mut req = client.post(&url).json(&body);
    req = if use_anthropic_header {
        req.header("x-api-key", &api_key.key)
            .header("anthropic-version", "2023-06-01")
    } else {
        req.bearer_auth(&api_key.key)
    };

    let response = match req.send() {
        Ok(r) => r,
        Err(err) => {
            return Ok(ServiceTestResult {
                ok: false,
                protocol,
                model_id: model,
                http_status: None,
                latency_ms: started.elapsed().as_millis() as u64,
                account_id: None,
                account_alias: None,
                output: None,
                input_tokens: 0,
                output_tokens: 0,
                cached_tokens: 0,
                error: Some(format!("测试请求连接失败：{err}")),
            });
        }
    };

    let status = response.status().as_u16();
    let account_id = response
        .headers()
        .get("x-wishbox-account-id")
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string);
    let account_alias = response
        .headers()
        .get("x-wishbox-account-alias")
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string);
    let latency_ms = started.elapsed().as_millis() as u64;
    let body_text = response.text().unwrap_or_default();
    let val = serde_json::from_str::<Value>(&body_text).ok();

    if status >= 400 {
        let err_msg = val
            .as_ref()
            .and_then(|v| {
                v.pointer("/error/message")
                    .or_else(|| v.get("message"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            })
            .unwrap_or_else(|| {
                if body_text.trim().is_empty() {
                    format!("HTTP {status}")
                } else {
                    body_text.chars().take(320).collect()
                }
            });
        return Ok(ServiceTestResult {
            ok: false,
            protocol,
            model_id: model,
            http_status: Some(status),
            latency_ms,
            account_id,
            account_alias,
            output: None,
            input_tokens: 0,
            output_tokens: 0,
            cached_tokens: 0,
            error: Some(err_msg),
        });
    }

    let mut output = None;
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cached_tokens = 0u64;

    if let Some(v) = &val {
        output = v
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .or_else(|| {
                v.pointer("/content/0/text")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            })
            .or_else(|| {
                v.get("output")
                    .and_then(Value::as_array)
                    .and_then(|arr| {
                        let mut parts = Vec::new();
                        for item in arr {
                            if let Some(content) = item.get("content").and_then(Value::as_array) {
                                for c in content {
                                    if let Some(t) = c.get("text").and_then(Value::as_str) {
                                        parts.push(t.to_string());
                                    }
                                }
                            }
                        }
                        (!parts.is_empty()).then(|| parts.join("\n"))
                    })
            });

        if let Some(usage) = v.get("usage") {
            input_tokens = usage
                .get("input_tokens")
                .or_else(|| usage.get("prompt_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            output_tokens = usage
                .get("output_tokens")
                .or_else(|| usage.get("completion_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            cached_tokens = usage
                .pointer("/input_tokens_details/cached_tokens")
                .or_else(|| usage.pointer("/prompt_tokens_details/cached_tokens"))
                .or_else(|| usage.get("cache_read_input_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
        }
    }

    Ok(ServiceTestResult {
        ok: true,
        protocol,
        model_id: model,
        http_status: Some(status),
        latency_ms,
        account_id,
        account_alias,
        output: output.or_else(|| Some(body_text.chars().take(320).collect())),
        input_tokens,
        output_tokens,
        cached_tokens,
        error: None,
    })
}
