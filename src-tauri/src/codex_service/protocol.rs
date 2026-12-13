//! Codex 服务多协议转换层（OpenAI Responses / Chat Completions / Anthropic Messages / Gemini / Ollama 目录）与流式用量探针。

use super::model_catalog::{AccountCatalogs, account_model_ids};
use super::models::{CodexServiceCollection, ServiceApiKey};
use super::routing::{account_allows_model, scoped_account_ids_for_key};
use crate::accounts::AccountProfile;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::time::Instant;
use uuid::Uuid;

/// 通配符匹配（支持 `*` 匹配任意长度字符，大小写不敏感）。
pub(crate) fn matches_model_pattern(pattern: &str, model: &str) -> bool {
    let p = pattern.trim().to_ascii_lowercase();
    let m = model.trim().to_ascii_lowercase();
    if p.is_empty() {
        return false;
    }
    if p == "*" {
        return true;
    }
    if !p.contains('*') {
        return p == m;
    }
    let parts: Vec<&str> = p.split('*').collect();
    let mut pos = 0usize;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 && !p.starts_with('*') {
            if !m.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if idx == parts.len() - 1 && !p.ends_with('*') {
            return m[pos..].ends_with(part);
        } else if let Some(found) = m[pos..].find(part) {
            pos += found + part.len();
        } else {
            return false;
        }
    }
    true
}

pub(crate) fn matches_any_pattern(patterns: &[String], model: &str) -> bool {
    patterns.iter().any(|pat| matches_model_pattern(pat, model))
}

/// 汇总指定账号范围内的上游模型，应用账号规则、全局别名及客户端 Key 策略。
pub(crate) fn effective_model_catalog(
    collection: &CodexServiceCollection,
    profiles: &[AccountProfile],
    catalogs: &AccountCatalogs,
    api_key: Option<&ServiceApiKey>,
) -> Vec<String> {
    effective_models(collection, profiles, catalogs, api_key)
        .into_iter()
        .map(|model| model.id)
        .collect()
}

struct CatalogModel<'a> {
    id: String,
    details: Option<&'a Map<String, Value>>,
    aliased: bool,
}

fn effective_models<'a>(
    collection: &CodexServiceCollection,
    profiles: &[AccountProfile],
    catalogs: &'a AccountCatalogs,
    api_key: Option<&ServiceApiKey>,
) -> Vec<CatalogModel<'a>> {
    let member_ids = api_key.map_or(collection.account_ids.as_slice(), |key| {
        scoped_account_ids_for_key(collection, key)
    });
    let member_set: HashSet<&str> = member_ids.iter().map(String::as_str).collect();
    let mut base_models: Vec<CatalogModel<'a>> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();

    for profile in profiles {
        if !member_set.contains(profile.id.as_str())
            || !profile.enabled
            || collection.paused_account_ids.contains(&profile.id)
        {
            continue;
        }
        for id in account_model_ids(profile, catalogs).iter().map(|id| id.trim()) {
            if id.is_empty() || !account_allows_model(collection, &profile.id, id) {
                continue;
            }
            let normalized = id.to_ascii_lowercase();
            let details = catalogs
                .get(&profile.id)
                .and_then(|entry| entry.model_details.as_ref())
                .and_then(|details| details.get(&normalized));
            let index = seen.entry(normalized).or_insert_with(|| {
                let index = base_models.len();
                base_models.push(CatalogModel {
                    id: id.to_owned(),
                    details,
                    aliased: false,
                });
                index
            });
            if base_models[*index].details.is_none() {
                base_models[*index].details = details;
            }
        }
    }

    // 应用模型别名：非 fork 别名替换原模型，fork 别名同时保留原模型与别名
    let mut aliased: Vec<CatalogModel<'a>> = Vec::new();
    let mut aliased_seen: HashSet<String> = HashSet::new();
    let mut push_aliased = |id: &str, source: &CatalogModel<'a>| {
        let id = id.trim();
        if !id.is_empty() && aliased_seen.insert(id.to_ascii_lowercase()) {
            aliased.push(CatalogModel {
                id: id.to_owned(),
                details: source.details,
                aliased: id != source.id,
            });
        }
    };

    for model in &base_models {
        let matching_rules: Vec<_> = collection
            .model_aliases
            .iter()
            .filter(|rule| rule.source_model.eq_ignore_ascii_case(&model.id))
            .collect();
        if matching_rules.is_empty() {
            push_aliased(&model.id, model);
        } else {
            let keep_source = matching_rules.iter().any(|r| r.fork);
            if keep_source {
                push_aliased(&model.id, model);
            }
            for rule in matching_rules {
                push_aliased(&rule.alias, model);
            }
        }
    }
    // 全局隐藏模型过滤
    aliased.retain(|model| !matches_any_pattern(&collection.excluded_models, &model.id));

    // API Key 级过滤与前缀
    if let Some(key) = api_key {
        let prefix = key
            .model_prefix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        aliased.retain(|model| {
            if !key.allowed_models.is_empty() && !matches_any_pattern(&key.allowed_models, &model.id) {
                return false;
            }
            if matches_any_pattern(&key.excluded_models, &model.id) {
                return false;
            }
            true
        });
        if let Some(prefix) = prefix {
            for model in &mut aliased {
                model.id.insert_str(0, prefix);
            }
        }
    }

    aliased
}

/// 保留上游的模型能力描述，并使用客户端请求时应发送的模型 ID。
pub(super) fn build_codex_model_catalog(
    collection: &CodexServiceCollection,
    profiles: &[AccountProfile],
    catalogs: &AccountCatalogs,
    key: &ServiceApiKey,
) -> Value {
    let models: Vec<_> = effective_models(collection, profiles, catalogs, Some(key))
        .into_iter()
        .map(|model| {
            let mut entry = model.details.cloned().unwrap_or_default();
            // Codex 会拒绝含有不完整条目的整个目录，因此补齐客户端必填字段。
            for (field, default) in [
                ("shell_type", json!("unified_exec")),
                ("supported_reasoning_levels", json!([])),
                ("priority", json!(i32::MAX)),
                ("support_verbosity", json!(false)),
                ("truncation_policy", json!({ "mode": "tokens", "limit": 10_000 })),
                ("experimental_supported_tools", json!([])),
                ("input_modalities", json!(["text"])),
            ] {
                if entry.get(field).is_none_or(Value::is_null) {
                    entry.insert(field.to_owned(), default);
                }
            }
            if entry.get("base_instructions").and_then(Value::as_str).is_none()
                && entry
                    .get("model_messages")
                    .and_then(|messages| messages.get("instructions_template"))
                    .and_then(Value::as_str)
                    .is_none()
            {
                entry.insert("base_instructions".into(), json!(""));
            }
            if model.aliased || entry.get("display_name").and_then(Value::as_str).is_none() {
                entry.insert("display_name".into(), json!(&model.id));
            }
            entry.insert("slug".into(), json!(model.id));
            entry.insert("visibility".into(), json!("list"));
            entry.insert("supported_in_api".into(), json!(true));
            entry
        })
        .collect();
    json!({ "models": models })
}

/// 解析客户端请求中的模型：校验 Key 前缀/白名单/黑名单 -> 解析别名 -> 返回 (规范请求模型, 上游源模型)。
pub(crate) fn resolve_requested_model(
    collection: &CodexServiceCollection,
    api_key: &ServiceApiKey,
    raw_model: &str,
) -> Result<(String, String), String> {
    let raw = raw_model.trim();
    if raw.is_empty() {
        return Err("请求体缺少 model 字段".to_string());
    }
    let stripped = if let Some(prefix) = api_key
        .model_prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        raw.strip_prefix(prefix)
            .ok_or_else(|| format!("该 API Key 要求模型前缀「{prefix}」"))?
            .to_string()
    } else {
        raw.to_string()
    };

    if matches_any_pattern(&collection.excluded_models, &stripped) {
        return Err(format!("模型「{stripped}」已被全局规则隐藏"));
    }
    if !api_key.allowed_models.is_empty()
        && !matches_any_pattern(&api_key.allowed_models, &stripped)
    {
        return Err(format!("当前 API Key 未授权访问模型「{stripped}」"));
    }
    if matches_any_pattern(&api_key.excluded_models, &stripped) {
        return Err(format!("当前 API Key 已禁止访问模型「{stripped}」"));
    }

    // 反向匹配别名到源模型
    let upstream = collection
        .model_aliases
        .iter()
        .find(|rule| rule.alias.eq_ignore_ascii_case(&stripped))
        .map(|rule| rule.source_model.clone())
        .unwrap_or_else(|| stripped.clone());

    Ok((stripped, upstream))
}

/// 根据 API Key 最大思考强度上限裁剪 reasoning effort。
pub(crate) fn clamp_reasoning_effort(
    requested: Option<&str>,
    ceiling: Option<&str>,
) -> Option<String> {
    let rank = |value: &str| -> Option<u8> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" => Some(0),
            "minimal" => Some(1),
            "low" => Some(2),
            "medium" => Some(3),
            "high" => Some(4),
            "xhigh" => Some(5),
            "max" => Some(6),
            _ => None,
        }
    };
    let req = requested.map(str::trim).filter(|s| !s.is_empty());
    let ceil = ceiling.map(str::trim).filter(|s| !s.is_empty());
    match (req, ceil) {
        (Some(r), Some(c)) => match (rank(r), rank(c)) {
            (Some(rr), Some(cc)) if rr > cc => Some(c.to_ascii_lowercase()),
            _ => Some(r.to_string()),
        },
        (Some(r), None) => Some(r.to_string()),
        (None, _) => None,
    }
}

/// 生成 OpenAI `/v1/models` 响应 JSON。
pub(crate) fn build_openai_models_json(models: &[String]) -> Value {
    let created = chrono::Utc::now().timestamp();
    let data: Vec<Value> = models
        .iter()
        .map(|id| {
            json!({
                "id": id,
                "object": "model",
                "created": created,
                "owned_by": "wishbox-codex-service"
            })
        })
        .collect();
    json!({
        "object": "list",
        "data": data
    })
}

/// 生成 Gemini `/v1beta/models` 响应 JSON。
pub(crate) fn build_gemini_models_json(models: &[String]) -> Value {
    let items: Vec<Value> = models
        .iter()
        .map(|id| {
            json!({
                "name": format!("models/{id}"),
                "displayName": id,
                "supportedGenerationMethods": ["generateContent", "streamGenerateContent"]
            })
        })
        .collect();
    json!({ "models": items })
}

/// 生成 Ollama `/api/tags` 响应 JSON。
pub(crate) fn build_ollama_tags_json(models: &[String]) -> Value {
    let now = chrono::Utc::now().to_rfc3339();
    let items: Vec<Value> = models
        .iter()
        .map(|id| {
            json!({
                "name": id,
                "model": id,
                "modified_at": now,
                "size": 0
            })
        })
        .collect();
    json!({ "models": items })
}

// ───────────────────────────── Chat Completions <-> Responses ─────────────────────────────

fn extract_text_from_content(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| {
                item.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| item.as_str())
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// 将 OpenAI Chat Completions 请求转换为 Codex Responses API 请求体。
pub(crate) fn chat_request_to_responses(body: &Value, upstream_model: &str) -> Result<Value, String> {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| "Chat Completions 请求缺少 messages 数组".to_string())?;

    let mut instructions_parts: Vec<String> = Vec::new();
    let mut input_items: Vec<Value> = Vec::new();

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        match role {
            "system" | "developer" => {
                let text = msg
                    .get("content")
                    .map(extract_text_from_content)
                    .unwrap_or_default();
                if !text.trim().is_empty() {
                    instructions_parts.push(text);
                }
            }
            "tool" => {
                let call_id = msg
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("call_0");
                let output = msg
                    .get("content")
                    .map(extract_text_from_content)
                    .unwrap_or_default();
                input_items.push(json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": output
                }));
            }
            "assistant" => {
                if let Some(content) = msg.get("content") {
                    let text = extract_text_from_content(content);
                    if !text.is_empty() {
                        input_items.push(json!({
                            "type": "message",
                            "role": "assistant",
                            "content": [{ "type": "output_text", "text": text }]
                        }));
                    }
                }
                if let Some(tool_calls) = msg.get("tool_calls").and_then(Value::as_array) {
                    for tc in tool_calls {
                        let call_id = tc
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("call_0");
                        let name = tc
                            .pointer("/function/name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        let arguments = tc
                            .pointer("/function/arguments")
                            .and_then(Value::as_str)
                            .unwrap_or("{}");
                        input_items.push(json!({
                            "type": "function_call",
                            "call_id": call_id,
                            "name": name,
                            "arguments": arguments
                        }));
                    }
                }
            }
            _ => {
                let mut content_parts: Vec<Value> = Vec::new();
                match msg.get("content") {
                    Some(Value::String(text)) => {
                        content_parts.push(json!({ "type": "input_text", "text": text }));
                    }
                    Some(Value::Array(parts)) => {
                        for part in parts {
                            let kind = part.get("type").and_then(Value::as_str).unwrap_or("text");
                            if kind == "image_url" {
                                if let Some(url) = part
                                    .pointer("/image_url/url")
                                    .and_then(Value::as_str)
                                    .or_else(|| part.get("image_url").and_then(Value::as_str))
                                {
                                    content_parts.push(json!({
                                        "type": "input_image",
                                        "image_url": url
                                    }));
                                }
                            } else if let Some(text) = part.get("text").and_then(Value::as_str) {
                                content_parts.push(json!({ "type": "input_text", "text": text }));
                            }
                        }
                    }
                    _ => {}
                }
                if content_parts.is_empty() {
                    content_parts.push(json!({ "type": "input_text", "text": "" }));
                }
                input_items.push(json!({
                    "type": "message",
                    "role": "user",
                    "content": content_parts
                }));
            }
        }
    }

    let mut out = Map::new();
    out.insert("model".into(), Value::String(upstream_model.to_string()));
    out.insert(
        "instructions".into(),
        Value::String(if instructions_parts.is_empty() {
            "You are a helpful assistant.".to_string()
        } else {
            instructions_parts.join("\n\n")
        }),
    );
    out.insert("input".into(), Value::Array(input_items));
    out.insert("store".into(), Value::Bool(false));
    // ChatGPT Codex 后端强制要求 stream: true，非流式客户端由网关聚合后转 JSON 返回
    out.insert("stream".into(), Value::Bool(true));

    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let converted: Vec<Value> = tools
            .iter()
            .filter_map(|tool| {
                let func = tool.get("function")?;
                Some(json!({
                    "type": "function",
                    "name": func.get("name")?.as_str()?,
                    "description": func.get("description").and_then(Value::as_str).unwrap_or(""),
                    "parameters": func.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}}))
                }))
            })
            .collect();
        if !converted.is_empty() {
            out.insert("tools".into(), Value::Array(converted));
        }
    }
    if let Some(effort) = body.get("reasoning_effort").and_then(Value::as_str) {
        out.insert("reasoning".into(), json!({ "effort": effort }));
    }
    if let Some(tier) = body.get("service_tier").and_then(Value::as_str) {
        out.insert("service_tier".into(), Value::String(tier.to_string()));
    }
    if let Some(cache_key) = body
        .get("prompt_cache_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.insert("prompt_cache_key".into(), Value::String(cache_key.to_string()));
    }

    Ok(Value::Object(out))
}

/// 将 Anthropic `/v1/messages` 请求转换为 Codex Responses API 请求体。
pub(crate) fn anthropic_request_to_responses(
    body: &Value,
    upstream_model: &str,
) -> Result<Value, String> {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| "Anthropic Messages 请求缺少 messages 数组".to_string())?;

    let instructions = match body.get("system") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => "You are a helpful assistant.".to_string(),
    };

    let mut input_items: Vec<Value> = Vec::new();
    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        match msg.get("content") {
            Some(Value::String(text)) => {
                let part_type = if role == "assistant" {
                    "output_text"
                } else {
                    "input_text"
                };
                input_items.push(json!({
                    "type": "message",
                    "role": role,
                    "content": [{ "type": part_type, "text": text }]
                }));
            }
            Some(Value::Array(blocks)) => {
                let mut msg_parts: Vec<Value> = Vec::new();
                for block in blocks {
                    let btype = block.get("type").and_then(Value::as_str).unwrap_or("text");
                    match btype {
                        "text" => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                let part_type = if role == "assistant" {
                                    "output_text"
                                } else {
                                    "input_text"
                                };
                                msg_parts.push(json!({ "type": part_type, "text": text }));
                            }
                        }
                        "tool_use" => {
                            if !msg_parts.is_empty() {
                                input_items.push(json!({
                                    "type": "message",
                                    "role": role,
                                    "content": std::mem::take(&mut msg_parts)
                                }));
                            }
                            let call_id = block.get("id").and_then(Value::as_str).unwrap_or("toolu_0");
                            let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let args = block
                                .get("input")
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "{}".to_string());
                            input_items.push(json!({
                                "type": "function_call",
                                "call_id": call_id,
                                "name": name,
                                "arguments": args
                            }));
                        }
                        "tool_result" => {
                            if !msg_parts.is_empty() {
                                input_items.push(json!({
                                    "type": "message",
                                    "role": role,
                                    "content": std::mem::take(&mut msg_parts)
                                }));
                            }
                            let call_id = block
                                .get("tool_use_id")
                                .and_then(Value::as_str)
                                .unwrap_or("toolu_0");
                            let output = block
                                .get("content")
                                .map(extract_text_from_content)
                                .unwrap_or_default();
                            input_items.push(json!({
                                "type": "function_call_output",
                                "call_id": call_id,
                                "output": output
                            }));
                        }
                        _ => {}
                    }
                }
                if !msg_parts.is_empty() {
                    input_items.push(json!({
                        "type": "message",
                        "role": role,
                        "content": msg_parts
                    }));
                }
            }
            _ => {}
        }
    }

    let mut out = Map::new();
    out.insert("model".into(), Value::String(upstream_model.to_string()));
    out.insert("instructions".into(), Value::String(instructions));
    out.insert("input".into(), Value::Array(input_items));
    out.insert("store".into(), Value::Bool(false));
    out.insert("stream".into(), Value::Bool(true));

    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let converted: Vec<Value> = tools
            .iter()
            .filter_map(|tool| {
                Some(json!({
                    "type": "function",
                    "name": tool.get("name")?.as_str()?,
                    "description": tool.get("description").and_then(Value::as_str).unwrap_or(""),
                    "parameters": tool.get("input_schema").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}}))
                }))
            })
            .collect();
        if !converted.is_empty() {
            out.insert("tools".into(), Value::Array(converted));
        }
    }
    if let Some(cache_key) = body
        .get("prompt_cache_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.insert("prompt_cache_key".into(), Value::String(cache_key.to_string()));
    }

    Ok(Value::Object(out))
}

/// 从上游 Responses SSE/JSON 聚合出的统一响应结果，便于转回 Chat / Anthropic / Responses 非流式 JSON。
#[derive(Debug, Clone, Default)]
pub(crate) struct AggregatedResponse {
    pub(crate) id: String,
    pub(crate) model: String,
    pub(crate) text: String,
    pub(crate) reasoning: String,
    pub(crate) tool_calls: Vec<AggregatedToolCall>,
    pub(crate) usage: ObservedUsage,
    pub(crate) raw_response_obj: Option<Value>,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct AggregatedToolCall {
    pub(crate) call_id: String,
    pub(crate) name: String,
    pub(crate) arguments: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ObservedUsage {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) total_tokens: u64,
    pub(crate) cached_tokens: u64,
    pub(crate) reasoning_tokens: u64,
}

impl ObservedUsage {
    pub(crate) fn merge_from_value(&mut self, usage: &Value) {
        let input = usage
            .get("input_tokens")
            .or_else(|| usage.get("prompt_tokens"))
            .and_then(Value::as_u64);
        let output = usage
            .get("output_tokens")
            .or_else(|| usage.get("completion_tokens"))
            .and_then(Value::as_u64);
        let total = usage.get("total_tokens").and_then(Value::as_u64);
        let cached = usage
            .pointer("/input_tokens_details/cached_tokens")
            .or_else(|| usage.pointer("/prompt_tokens_details/cached_tokens"))
            .or_else(|| usage.get("cache_read_input_tokens"))
            .and_then(Value::as_u64);
        let reasoning = usage
            .pointer("/output_tokens_details/reasoning_tokens")
            .or_else(|| usage.pointer("/completion_tokens_details/reasoning_tokens"))
            .and_then(Value::as_u64);

        if let Some(v) = input {
            self.input_tokens = v;
        }
        if let Some(v) = output {
            self.output_tokens = v;
        }
        if let Some(v) = cached {
            self.cached_tokens = v;
        }
        if let Some(v) = reasoning {
            self.reasoning_tokens = v;
        }
        self.total_tokens = total.unwrap_or_else(|| self.input_tokens.saturating_add(self.output_tokens));
    }
}

/// 聚合上游 Responses SSE 或 JSON 响应。
pub(crate) fn aggregate_responses_bytes(bytes: &[u8], fallback_model: &str) -> AggregatedResponse {
    let mut agg = AggregatedResponse {
        id: format!("resp_{}", Uuid::new_v4().simple()),
        model: fallback_model.to_string(),
        ..Default::default()
    };

    if let Ok(json_val) = serde_json::from_slice::<Value>(bytes) {
        extract_from_response_object(&json_val, &mut agg);
        agg.raw_response_obj = Some(json_val);
        return agg;
    }

    let text = String::from_utf8_lossy(bytes);
    let mut tool_map: Vec<AggregatedToolCall> = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        match event_type {
            "response.output_text.delta" => {
                if let Some(delta) = val.get("delta").and_then(Value::as_str) {
                    agg.text.push_str(delta);
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = val.get("delta").and_then(Value::as_str) {
                    agg.reasoning.push_str(delta);
                }
            }
            "response.output_item.added" | "response.output_item.done" => {
                if let Some(item) = val.get("item")
                    && item.get("type").and_then(Value::as_str) == Some("function_call")
                {
                    let call_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("call_0")
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let arguments = item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if let Some(existing) = tool_map.iter_mut().find(|t| t.call_id == call_id) {
                        if !name.is_empty() {
                            existing.name = name;
                        }
                        if !arguments.is_empty() {
                            existing.arguments = arguments;
                        }
                    } else {
                        tool_map.push(AggregatedToolCall {
                            call_id,
                            name,
                            arguments,
                        });
                    }
                }
            }
            "response.function_call_arguments.delta" => {
                let delta = val.get("delta").and_then(Value::as_str).unwrap_or("");
                if let Some(last) = tool_map.last_mut() {
                    last.arguments.push_str(delta);
                }
            }
            "response.completed" | "response.done" => {
                if let Some(resp) = val.get("response") {
                    extract_from_response_object(resp, &mut agg);
                    agg.raw_response_obj = Some(resp.clone());
                }
            }
            "error" | "response.failed" => {
                agg.error = val
                    .pointer("/error/message")
                    .or_else(|| val.pointer("/response/error/message"))
                    .or_else(|| val.get("message"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .or_else(|| Some("上游响应返回错误".to_string()));
            }
            _ => {
                if let Some(usage) = val.get("usage").or_else(|| val.pointer("/response/usage")) {
                    agg.usage.merge_from_value(usage);
                }
            }
        }
    }
    if agg.tool_calls.is_empty() && !tool_map.is_empty() {
        agg.tool_calls = tool_map;
    }
    agg
}

fn extract_from_response_object(resp: &Value, agg: &mut AggregatedResponse) {
    if let Some(id) = resp.get("id").and_then(Value::as_str) {
        agg.id = id.to_string();
    }
    if let Some(model) = resp.get("model").and_then(Value::as_str) {
        agg.model = model.to_string();
    }
    if let Some(usage) = resp.get("usage") {
        agg.usage.merge_from_value(usage);
    }
    if let Some(err) = resp.pointer("/error/message").and_then(Value::as_str) {
        agg.error = Some(err.to_string());
    }
    // 仅当流式 delta 尚未拼接出文本时从 output 中补全
    if agg.text.is_empty()
        && let Some(outputs) = resp.get("output").and_then(Value::as_array)
    {
        for item in outputs {
            match item.get("type").and_then(Value::as_str).unwrap_or("") {
                "message" => {
                    if let Some(parts) = item.get("content").and_then(Value::as_array) {
                        for part in parts {
                            if let Some(text) = part.get("text").and_then(Value::as_str) {
                                agg.text.push_str(text);
                            }
                        }
                    }
                }
                "function_call" => {
                    let call_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("call_0")
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let arguments = item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}")
                        .to_string();
                    if !agg.tool_calls.iter().any(|t| t.call_id == call_id) {
                        agg.tool_calls.push(AggregatedToolCall {
                            call_id,
                            name,
                            arguments,
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

/// 将聚合响应格式化为标准 OpenAI Chat Completions JSON。
pub(crate) fn aggregated_to_chat_json(agg: &AggregatedResponse, response_model: &str) -> Value {
    let created = chrono::Utc::now().timestamp();
    let mut message = Map::new();
    message.insert("role".into(), Value::String("assistant".to_string()));
    if agg.text.is_empty() && !agg.tool_calls.is_empty() {
        message.insert("content".into(), Value::Null);
    } else {
        message.insert("content".into(), Value::String(agg.text.clone()));
    }
    if !agg.reasoning.is_empty() {
        message.insert("reasoning_content".into(), Value::String(agg.reasoning.clone()));
    }
    if !agg.tool_calls.is_empty() {
        let calls: Vec<Value> = agg
            .tool_calls
            .iter()
            .map(|tc| {
                json!({
                    "id": tc.call_id,
                    "type": "function",
                    "function": {
                        "name": tc.name,
                        "arguments": tc.arguments
                    }
                })
            })
            .collect();
        message.insert("tool_calls".into(), Value::Array(calls));
    }

    let finish_reason = if agg.tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };

    json!({
        "id": format!("chatcmpl-{}", agg.id.trim_start_matches("resp_")),
        "object": "chat.completion",
        "created": created,
        "model": response_model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason
        }],
        "usage": {
            "prompt_tokens": agg.usage.input_tokens,
            "completion_tokens": agg.usage.output_tokens,
            "total_tokens": agg.usage.total_tokens,
            "prompt_tokens_details": {
                "cached_tokens": agg.usage.cached_tokens
            },
            "completion_tokens_details": {
                "reasoning_tokens": agg.usage.reasoning_tokens
            }
        }
    })
}

/// 将聚合响应格式化为标准 Anthropic Messages JSON。
pub(crate) fn aggregated_to_anthropic_json(agg: &AggregatedResponse, response_model: &str) -> Value {
    let mut content: Vec<Value> = Vec::new();
    if !agg.reasoning.is_empty() {
        content.push(json!({
            "type": "thinking",
            "thinking": agg.reasoning
        }));
    }
    if !agg.text.is_empty() || agg.tool_calls.is_empty() {
        content.push(json!({
            "type": "text",
            "text": agg.text
        }));
    }
    for tc in &agg.tool_calls {
        let input_val: Value = serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
        content.push(json!({
            "type": "tool_use",
            "id": tc.call_id,
            "name": tc.name,
            "input": input_val
        }));
    }
    let stop_reason = if agg.tool_calls.is_empty() {
        "end_turn"
    } else {
        "tool_use"
    };
    json!({
        "id": format!("msg_{}", agg.id.trim_start_matches("resp_")),
        "type": "message",
        "role": "assistant",
        "model": response_model,
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": {
            "input_tokens": agg.usage.input_tokens.saturating_sub(agg.usage.cached_tokens),
            "cache_read_input_tokens": agg.usage.cached_tokens,
            "output_tokens": agg.usage.output_tokens
        }
    })
}

/// 将上游 Responses SSE 流实时转换为 OpenAI Chat Completions SSE 流。
pub(crate) struct ResponsesToChatSseReader {
    inner: Box<dyn Read + Send>,
    pending_in: Vec<u8>,
    pending_out: Vec<u8>,
    out_offset: usize,
    chat_id: String,
    model: String,
    created: i64,
    sent_role: bool,
    sent_done: bool,
    tool_index: usize,
    eof: bool,
}

impl ResponsesToChatSseReader {
    pub(crate) fn new(inner: Box<dyn Read + Send>, model: String) -> Self {
        Self {
            inner,
            pending_in: Vec::new(),
            pending_out: Vec::new(),
            out_offset: 0,
            chat_id: format!("chatcmpl-{}", Uuid::new_v4().simple()),
            model,
            created: chrono::Utc::now().timestamp(),
            sent_role: false,
            sent_done: false,
            tool_index: 0,
            eof: false,
        }
    }

    fn push_chunk(&mut self, value: &Value) {
        if let Ok(text) = serde_json::to_string(value) {
            self.pending_out.extend_from_slice(b"data: ");
            self.pending_out.extend_from_slice(text.as_bytes());
            self.pending_out.extend_from_slice(b"\n\n");
        }
    }

    fn process_line(&mut self, line: &str) {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:").map(str::trim) else {
            return;
        };
        if data.is_empty() || data == "[DONE]" {
            return;
        }
        let Ok(val) = serde_json::from_str::<Value>(data) else {
            return;
        };
        let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        match event_type {
            "response.output_text.delta" => {
                if let Some(delta) = val.get("delta").and_then(Value::as_str) {
                    let mut delta_obj = Map::new();
                    if !self.sent_role {
                        delta_obj.insert("role".into(), Value::String("assistant".into()));
                        self.sent_role = true;
                    }
                    delta_obj.insert("content".into(), Value::String(delta.to_string()));
                    self.push_chunk(&json!({
                        "id": self.chat_id,
                        "object": "chat.completion.chunk",
                        "created": self.created,
                        "model": self.model,
                        "choices": [{ "index": 0, "delta": Value::Object(delta_obj), "finish_reason": null }]
                    }));
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = val.get("delta").and_then(Value::as_str) {
                    let mut delta_obj = Map::new();
                    if !self.sent_role {
                        delta_obj.insert("role".into(), Value::String("assistant".into()));
                        self.sent_role = true;
                    }
                    delta_obj.insert("reasoning_content".into(), Value::String(delta.to_string()));
                    self.push_chunk(&json!({
                        "id": self.chat_id,
                        "object": "chat.completion.chunk",
                        "created": self.created,
                        "model": self.model,
                        "choices": [{ "index": 0, "delta": Value::Object(delta_obj), "finish_reason": null }]
                    }));
                }
            }
            "response.output_item.added" => {
                if let Some(item) = val.get("item")
                    && item.get("type").and_then(Value::as_str) == Some("function_call")
                {
                    let idx = self.tool_index;
                    self.tool_index += 1;
                    let call_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("call_0");
                    let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                    let mut delta_obj = Map::new();
                    if !self.sent_role {
                        delta_obj.insert("role".into(), Value::String("assistant".into()));
                        self.sent_role = true;
                    }
                    delta_obj.insert(
                        "tool_calls".into(),
                        json!([{
                            "index": idx,
                            "id": call_id,
                            "type": "function",
                            "function": { "name": name, "arguments": "" }
                        }]),
                    );
                    self.push_chunk(&json!({
                        "id": self.chat_id,
                        "object": "chat.completion.chunk",
                        "created": self.created,
                        "model": self.model,
                        "choices": [{ "index": 0, "delta": Value::Object(delta_obj), "finish_reason": null }]
                    }));
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(delta) = val.get("delta").and_then(Value::as_str) {
                    let idx = self.tool_index.saturating_sub(1);
                    self.push_chunk(&json!({
                        "id": self.chat_id,
                        "object": "chat.completion.chunk",
                        "created": self.created,
                        "model": self.model,
                        "choices": [{
                            "index": 0,
                            "delta": {
                                "tool_calls": [{
                                    "index": idx,
                                    "function": { "arguments": delta }
                                }]
                            },
                            "finish_reason": null
                        }]
                    }));
                }
            }
            "response.completed" | "response.done" => {
                let mut usage = ObservedUsage::default();
                if let Some(u) = val.pointer("/response/usage") {
                    usage.merge_from_value(u);
                }
                let finish_reason = if self.tool_index > 0 { "tool_calls" } else { "stop" };
                self.push_chunk(&json!({
                    "id": self.chat_id,
                    "object": "chat.completion.chunk",
                    "created": self.created,
                    "model": self.model,
                    "choices": [{ "index": 0, "delta": {}, "finish_reason": finish_reason }],
                    "usage": {
                        "prompt_tokens": usage.input_tokens,
                        "completion_tokens": usage.output_tokens,
                        "total_tokens": usage.total_tokens,
                        "prompt_tokens_details": { "cached_tokens": usage.cached_tokens },
                        "completion_tokens_details": { "reasoning_tokens": usage.reasoning_tokens }
                    }
                }));
                self.pending_out.extend_from_slice(b"data: [DONE]\n\n");
                self.sent_done = true;
            }
            _ => {}
        }
    }
}

impl Read for ResponsesToChatSseReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.out_offset < self.pending_out.len() {
                let avail = &self.pending_out[self.out_offset..];
                let count = avail.len().min(buf.len());
                buf[..count].copy_from_slice(&avail[..count]);
                self.out_offset += count;
                if self.out_offset >= self.pending_out.len() {
                    self.pending_out.clear();
                    self.out_offset = 0;
                }
                return Ok(count);
            }
            if self.eof {
                return Ok(0);
            }
            let mut chunk = [0u8; 4096];
            let n = self.inner.read(&mut chunk)?;
            if n == 0 {
                self.eof = true;
                if !self.pending_in.is_empty() {
                    let rest = String::from_utf8_lossy(&self.pending_in).into_owned();
                    self.pending_in.clear();
                    self.process_line(&rest);
                }
                if !self.sent_done {
                    self.pending_out.extend_from_slice(b"data: [DONE]\n\n");
                    self.sent_done = true;
                }
                continue;
            }
            self.pending_in.extend_from_slice(&chunk[..n]);
            while let Some(pos) = self.pending_in.iter().position(|b| *b == b'\n') {
                let raw: Vec<u8> = self.pending_in.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&raw);
                self.process_line(&line);
            }
        }
    }
}

/// 将上游 Responses SSE 流实时转换为 Anthropic Messages SSE 流。
pub(crate) struct ResponsesToAnthropicSseReader {
    inner: Box<dyn Read + Send>,
    pending_in: Vec<u8>,
    pending_out: Vec<u8>,
    out_offset: usize,
    msg_id: String,
    model: String,
    started: bool,
    text_block_open: bool,
    block_index: usize,
    sent_stop: bool,
    eof: bool,
}

impl ResponsesToAnthropicSseReader {
    pub(crate) fn new(inner: Box<dyn Read + Send>, model: String) -> Self {
        Self {
            inner,
            pending_in: Vec::new(),
            pending_out: Vec::new(),
            out_offset: 0,
            msg_id: format!("msg_{}", Uuid::new_v4().simple()),
            model,
            started: false,
            text_block_open: false,
            block_index: 0,
            sent_stop: false,
            eof: false,
        }
    }

    fn push_event(&mut self, event: &str, payload: &Value) {
        if let Ok(text) = serde_json::to_string(payload) {
            self.pending_out.extend_from_slice(b"event: ");
            self.pending_out.extend_from_slice(event.as_bytes());
            self.pending_out.extend_from_slice(b"\ndata: ");
            self.pending_out.extend_from_slice(text.as_bytes());
            self.pending_out.extend_from_slice(b"\n\n");
        }
    }

    fn ensure_started(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        self.push_event(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": self.msg_id,
                    "type": "message",
                    "role": "assistant",
                    "model": self.model,
                    "content": [],
                    "stop_reason": null,
                    "stop_sequence": null,
                    "usage": { "input_tokens": 0, "output_tokens": 0 }
                }
            }),
        );
    }

    fn process_line(&mut self, line: &str) {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:").map(str::trim) else {
            return;
        };
        if data.is_empty() || data == "[DONE]" {
            return;
        }
        let Ok(val) = serde_json::from_str::<Value>(data) else {
            return;
        };
        let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        match event_type {
            "response.output_text.delta" => {
                if let Some(delta) = val.get("delta").and_then(Value::as_str) {
                    self.ensure_started();
                    if !self.text_block_open {
                        let idx = self.block_index;
                        self.push_event(
                            "content_block_start",
                            &json!({
                                "type": "content_block_start",
                                "index": idx,
                                "content_block": { "type": "text", "text": "" }
                            }),
                        );
                        self.text_block_open = true;
                    }
                    let idx = self.block_index;
                    self.push_event(
                        "content_block_delta",
                        &json!({
                            "type": "content_block_delta",
                            "index": idx,
                            "delta": { "type": "text_delta", "text": delta }
                        }),
                    );
                }
            }
            "response.completed" | "response.done" => {
                self.ensure_started();
                if self.text_block_open {
                    let idx = self.block_index;
                    self.push_event(
                        "content_block_stop",
                        &json!({ "type": "content_block_stop", "index": idx }),
                    );
                    self.text_block_open = false;
                    self.block_index += 1;
                }
                let mut usage = ObservedUsage::default();
                if let Some(u) = val.pointer("/response/usage") {
                    usage.merge_from_value(u);
                }
                self.push_event(
                    "message_delta",
                    &json!({
                        "type": "message_delta",
                        "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                        "usage": {
                            "input_tokens": usage.input_tokens.saturating_sub(usage.cached_tokens),
                            "cache_read_input_tokens": usage.cached_tokens,
                            "output_tokens": usage.output_tokens
                        }
                    }),
                );
                self.push_event("message_stop", &json!({ "type": "message_stop" }));
                self.sent_stop = true;
            }
            _ => {}
        }
    }
}

impl Read for ResponsesToAnthropicSseReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.out_offset < self.pending_out.len() {
                let avail = &self.pending_out[self.out_offset..];
                let count = avail.len().min(buf.len());
                buf[..count].copy_from_slice(&avail[..count]);
                self.out_offset += count;
                if self.out_offset >= self.pending_out.len() {
                    self.pending_out.clear();
                    self.out_offset = 0;
                }
                return Ok(count);
            }
            if self.eof {
                return Ok(0);
            }
            let mut chunk = [0u8; 4096];
            let n = self.inner.read(&mut chunk)?;
            if n == 0 {
                self.eof = true;
                if !self.pending_in.is_empty() {
                    let rest = String::from_utf8_lossy(&self.pending_in).into_owned();
                    self.pending_in.clear();
                    self.process_line(&rest);
                }
                if !self.sent_stop {
                    self.ensure_started();
                    if self.text_block_open {
                        let idx = self.block_index;
                        self.push_event(
                            "content_block_stop",
                            &json!({ "type": "content_block_stop", "index": idx }),
                        );
                        self.text_block_open = false;
                    }
                    self.push_event("message_stop", &json!({ "type": "message_stop" }));
                    self.sent_stop = true;
                }
                continue;
            }
            self.pending_in.extend_from_slice(&chunk[..n]);
            while let Some(pos) = self.pending_in.iter().position(|b| *b == b'\n') {
                let raw: Vec<u8> = self.pending_in.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&raw);
                self.process_line(&line);
            }
        }
    }
}

// ───────────────────────────── 流式与非流式用量/速度探针 ─────────────────────────────

/// 单行 SSE 事件解析缓冲上限（16MB），避免含大型 encrypted_content 的 response.completed 被截断丢失缓存/用量统计。
const MAX_PROBE_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_PROBE_TURN_STATES: usize = 8;

fn json_value_has_retry_hint(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    for key in [
        "retry_after_ms",
        "retry-after-ms",
        "retry_after_seconds",
        "retry_after",
        "retry-after",
        "resets_in_seconds",
        "resets_at",
        "reset_at",
    ] {
        if obj.get(key).is_some_and(|v| !v.is_null()) {
            return true;
        }
    }
    obj.get("headers")
        .and_then(Value::as_object)
        .is_some_and(|hdrs| {
            hdrs.keys().any(|k| {
                k.eq_ignore_ascii_case("retry-after") || k.eq_ignore_ascii_case("retry-after-ms")
            })
        })
}

/// 实时观测客户端响应流，提取首字延迟、流式输出时长、Token 用量、错误事件与 `x-codex-turn-state`。
#[derive(Debug)]
pub(crate) struct StreamUsageProbe {
    started: Instant,
    first_response_at: Option<Instant>,
    first_output_at: Option<Instant>,
    last_output_at: Option<Instant>,
    output_started: bool,
    pending: Vec<u8>,
    skipping_oversized_line: bool,
    pub(crate) usage: ObservedUsage,
    pub(crate) error: Option<String>,
    pub(crate) error_payload: Option<Vec<u8>>,
    pub(crate) observed_turn_states: Vec<String>,
    pub(crate) capture_payload: bool,
    pub(crate) payload_buf: Vec<u8>,
}

impl StreamUsageProbe {
    pub(crate) fn new(started: Instant, capture_payload: bool) -> Self {
        Self {
            started,
            first_response_at: None,
            first_output_at: None,
            last_output_at: None,
            output_started: false,
            pending: Vec::new(),
            skipping_oversized_line: false,
            usage: ObservedUsage::default(),
            error: None,
            error_payload: None,
            observed_turn_states: Vec::new(),
            capture_payload,
            payload_buf: Vec::new(),
        }
    }

    pub(crate) fn observe(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        let now = Instant::now();
        if self.first_response_at.is_none() {
            self.first_response_at = Some(now);
        }
        if self.capture_payload && self.payload_buf.len() < 32 * 1024 {
            let take = (32 * 1024 - self.payload_buf.len()).min(chunk.len());
            self.payload_buf.extend_from_slice(&chunk[..take]);
        }
        let mut slice = chunk;
        while !slice.is_empty() {
            if self.skipping_oversized_line {
                if let Some(pos) = slice.iter().position(|b| *b == b'\n') {
                    self.skipping_oversized_line = false;
                    slice = &slice[pos + 1..];
                } else {
                    break;
                }
                continue;
            }
            if let Some(pos) = slice.iter().position(|b| *b == b'\n') {
                let segment = &slice[..pos];
                if self.pending.is_empty() {
                    if segment.len() <= MAX_PROBE_LINE_BYTES {
                        self.observe_line(segment, now);
                    }
                } else if self.pending.len().saturating_add(segment.len()) <= MAX_PROBE_LINE_BYTES {
                    self.pending.extend_from_slice(segment);
                    let line = std::mem::take(&mut self.pending);
                    self.observe_line(&line, now);
                } else {
                    self.pending.clear();
                }
                slice = &slice[pos + 1..];
            } else {
                if self.pending.len().saturating_add(slice.len()) > MAX_PROBE_LINE_BYTES {
                    self.pending.clear();
                    self.skipping_oversized_line = true;
                } else {
                    self.pending.extend_from_slice(slice);
                }
                break;
            }
        }
    }

    /// 取出当前新观测到的 `x-codex-turn-state` 令牌（供流式读取期间即时登记归属账号）。
    pub(crate) fn take_observed_turn_states(&mut self) -> Vec<String> {
        std::mem::take(&mut self.observed_turn_states)
    }

    pub(crate) fn finish(&mut self) {
        if self.skipping_oversized_line {
            self.pending.clear();
            self.skipping_oversized_line = false;
            return;
        }
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            let now = Instant::now();
            // 可能是单行 JSON 非流式响应
            if let Ok(val) = serde_json::from_slice::<Value>(&rest) {
                self.observe_json(&val, now);
            } else {
                self.observe_line(&rest, now);
            }
        }
    }

    fn observe_line(&mut self, raw: &[u8], now: Instant) {
        let line = std::str::from_utf8(raw).unwrap_or_default().trim();
        if line.is_empty() || line.starts_with(':') || line.starts_with("event:") {
            return;
        }
        let data = line.strip_prefix("data:").map(str::trim).unwrap_or(line);
        if data.is_empty() || data == "[DONE]" {
            return;
        }
        if let Ok(val) = serde_json::from_str::<Value>(data) {
            self.observe_json(&val, now);
        }
    }

    fn observe_json(&mut self, val: &Value, now: Instant) {
        let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        // 捕获 SSE response.metadata 中下发的 x-codex-turn-state（用于跨账号切号隔离与归属路由）
        if event_type == "response.metadata"
            && let Some(headers) = val.get("headers").and_then(Value::as_object)
        {
            for (name, value) in headers {
                if name.eq_ignore_ascii_case("x-codex-turn-state")
                    && let Some(token) = value.as_str().map(str::trim).filter(|s| !s.is_empty())
                    && self.observed_turn_states.len() < MAX_PROBE_TURN_STATES
                    && !self.observed_turn_states.iter().any(|item| item == token)
                {
                    self.observed_turn_states.push(token.to_string());
                }
            }
        }
        let is_output_delta = matches!(
            event_type,
            "response.output_text.delta"
                | "response.reasoning_summary_text.delta"
                | "response.reasoning_text.delta"
                | "response.function_call_arguments.delta"
                | "content_block_delta"
        ) || val
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
            || val
                .pointer("/choices/0/delta/reasoning_content")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());

        if is_output_delta {
            if self.first_output_at.is_none() {
                self.first_output_at = Some(now);
            }
            self.last_output_at = Some(now);
            self.output_started = true;
        } else if matches!(
            event_type,
            "response.content_part.added"
                | "response.completed"
                | "response.done"
                | "content_block_start"
                | "message_stop"
        ) || (event_type == "response.output_item.added"
            && val.pointer("/item/type").and_then(Value::as_str) != Some("reasoning"))
        {
            self.output_started = true;
        }

        if let Some(usage) = val
            .get("usage")
            .or_else(|| val.pointer("/response/usage"))
            .or_else(|| val.pointer("/message/usage"))
        {
            self.usage.merge_from_value(usage);
        }

        if matches!(event_type, "error" | "response.failed" | "response.incomplete")
            || val.get("error").is_some_and(|v| !v.is_null())
            || val.pointer("/response/error").is_some_and(|v| !v.is_null())
        {
            let msg_opt = val
                .pointer("/error/message")
                .or_else(|| val.pointer("/response/error/message"))
                .and_then(Value::as_str)
                .map(ToString::to_string);
            if let Some(msg) = msg_opt {
                self.error = Some(msg);
            } else if self.error.is_none() {
                self.error = Some("上游响应流返回错误事件".to_string());
            }
            let err_val = val
                .pointer("/error")
                .filter(|v| v.is_object())
                .or_else(|| val.pointer("/response/error").filter(|v| v.is_object()))
                .or_else(|| (event_type == "error").then_some(val));
            // 避免后续不带 headers.retry-after 的 response.failed 覆盖前面 event: error 中的精确冷却载荷
            if self.error_payload.is_none() || err_val.is_some_and(json_value_has_retry_hint) {
                self.error_payload = err_val.and_then(|v| serde_json::to_vec(v).ok());
            }
        }
    }

    /// 是否已观测到实际输出开始（输出增量、非 reasoning 输出项或完成事件），用于提交 HTTP 200 前的 SSE 预读判定。
    pub(crate) fn has_started_output(&self) -> bool {
        self.output_started
    }

    /// 是否观测到任何有效输出增量（文本/推理/工具参数）。
    /// 用于区分“上游真的产出了内容但没给 usage”和“HTTP 200 空流”。
    pub(crate) fn has_output(&self) -> bool {
        self.first_output_at.is_some()
    }

    pub(crate) fn first_response_ms(&self) -> Option<u64> {
        self.first_response_at
            .map(|t| t.saturating_duration_since(self.started).as_millis() as u64)
    }

    pub(crate) fn output_generation_ms(&self) -> Option<u64> {
        match (self.first_output_at, self.last_output_at) {
            (Some(first), Some(last)) => {
                let delta = last.saturating_duration_since(first).as_millis() as u64;
                if delta >= 50 {
                    Some(delta)
                } else {
                    Some(
                        Instant::now()
                            .saturating_duration_since(first)
                            .as_millis()
                            .max(50) as u64,
                    )
                }
            }
            _ => None,
        }
    }
}
