//! 全系统模型查价与成本计算引擎。
//!
//! 说明：
//! - 网关与本地会话日志中的模型名可能携带供应商路径、命名空间、日期后缀、思考/档位后缀或 `[1m]` 标记；
//! - 查价时先逐层剥壳生成从具体到宽泛的候选串列表，先精确匹配，再做安全边界下的前缀匹配；
//! - 同时支持 OpenAI/Codex（`cache_inclusive = true`，input 含缓存）与 Antigravity/Anthropic（`cache_inclusive = false`）两种计费口径。

use std::collections::HashMap;

use super::constants::MILLION;
use super::types::{CostBreakdown, ModelPricingRates};

/// 剥壳后无意义的占位模型名。
const PLACEHOLDER_MODELS: &[&str] = &["", "unknown", "null", "none"];

/// 思考等级与档位后缀（Codex / GPT / Antigravity 模型常见后缀）。
const EFFORT_AND_TIER_SUFFIXES: &[&str] = &[
    "-minimal",
    "-low",
    "-medium",
    "-high",
    "-xhigh",
    "-thinking",
    "-tiered",
];

/// 常见供应商命名空间前缀。
const NAMESPACE_MARKERS: &[&str] = &[
    "openai.",
    "anthropic.",
    "google.",
    "vertex_ai.",
    "bedrock.",
];

/// Claude 长上下文标记，查价时剥除。
const ONE_M_CONTEXT_MARKER: &str = "[1m]";

/// 判断是否为无意义占位模型名。
pub(crate) fn is_placeholder_model(model_id: &str) -> bool {
    let lower = model_id.trim().to_ascii_lowercase();
    PLACEHOLDER_MODELS.contains(&lower.as_str())
}

/// 归一化模型名：去 `/` 前路径、去 `:` 后缀、`@` 换 `-`、去 `[1m]` 标记、转小写。
pub(crate) fn clean_model_id(model_id: &str) -> String {
    let raw = model_id.trim();
    let after_slash = match raw.rfind('/') {
        Some(idx) => &raw[idx + 1..],
        None => raw,
    };
    let before_colon = after_slash.split(':').next().unwrap_or(after_slash);
    let lowered = before_colon.trim().replace('@', "-").to_ascii_lowercase();
    if let Some(stripped) = lowered.strip_suffix(ONE_M_CONTEXT_MARKER) {
        stripped.trim().to_string()
    } else {
        lowered
    }
}

fn strip_namespace(model_id: &str) -> Option<String> {
    if let Some(idx) = model_id.rfind("claude-") {
        if idx > 0 {
            return Some(model_id[idx..].to_string());
        }
    }
    for &marker in NAMESPACE_MARKERS {
        if let Some(idx) = model_id.find(marker) {
            let rest = &model_id[idx + marker.len()..];
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    None
}

/// `claude-sonnet-4-5-20250929` → `claude-sonnet-4-5`
fn strip_date_suffix(model_id: &str) -> Option<String> {
    if model_id.len() <= 9 {
        return None;
    }
    let split_at = model_id.len() - 9;
    let bytes = model_id.as_bytes();
    if bytes[split_at] == b'-' && bytes[split_at + 1..].iter().all(|b| b.is_ascii_digit()) {
        return Some(model_id[..split_at].to_string());
    }
    None
}

/// 剥离 Bedrock 的 `-v1` / `-v2` 版本尾巴（冒号已在 `clean_model_id` 中去除）。
fn strip_bedrock_version(model_id: &str) -> Option<String> {
    let idx = model_id.rfind("-v")?;
    if idx == 0 {
        return None;
    }
    let ver = &model_id[idx + 2..];
    if !ver.is_empty() && ver.bytes().all(|b| b.is_ascii_digit()) {
        return Some(model_id[..idx].to_string());
    }
    None
}

fn strip_effort_suffix(model_id: &str) -> Option<String> {
    for &suffix in EFFORT_AND_TIER_SUFFIXES {
        if let Some(prefix) = model_id.strip_suffix(suffix) {
            if !prefix.is_empty() {
                return Some(prefix.to_string());
            }
        }
    }
    None
}

/// 生成从具体到宽泛的查价候选串列表。
pub(crate) fn model_pricing_candidates(model_id: &str) -> Vec<String> {
    let cleaned = clean_model_id(model_id);
    if is_placeholder_model(&cleaned) {
        return Vec::new();
    }

    let mut candidates: Vec<String> = Vec::new();
    let mut queue: Vec<String> = vec![cleaned];

    while let Some(candidate) = queue.pop() {
        if candidate.is_empty() || candidates.contains(&candidate) {
            continue;
        }
        candidates.push(candidate.clone());

        for next in [
            strip_namespace(&candidate),
            strip_bedrock_version(&candidate),
            strip_date_suffix(&candidate),
            strip_effort_suffix(&candidate),
        ]
        .into_iter()
        .flatten()
        {
            if !next.is_empty() && !candidates.contains(&next) {
                queue.push(next);
            }
        }

        if candidate.starts_with("claude-") && candidate.contains('.') {
            let hyphenated = candidate.replace('.', "-");
            if !candidates.contains(&hyphenated) {
                queue.push(hyphenated);
            }
        }
    }

    candidates
}

/// 过短的候选串走前缀匹配容易误命中（如 `o3` 撞上 `o3-mini`），只放行长度 ≥ 6 且含 `-` 的串。
fn can_prefix_match(value: &str) -> bool {
    value.len() >= 6 && value.contains('-')
}

/// 在已加载的价目表快照中查找匹配模型定价。
pub(crate) fn find_in_rows(
    rows: &[ModelPricingRates],
    by_id: &HashMap<String, usize>,
    model_id: &str,
) -> Option<ModelPricingRates> {
    let candidates = model_pricing_candidates(model_id);
    if candidates.is_empty() || rows.is_empty() {
        return None;
    }

    // 1. 精确命中（优先级最高）
    for candidate in &candidates {
        if let Some(&idx) = by_id.get(candidate.as_str()) {
            return rows.get(idx).cloned();
        }
    }

    // 2. 正向前缀匹配（如 `claude-sonnet-4-5` 命中 `claude-sonnet-4-5-20250929`，选最短 model_id）
    let mut by_len_asc: Vec<&ModelPricingRates> = rows.iter().collect();
    by_len_asc.sort_by_key(|row| row.model_id.len());
    for candidate in &candidates {
        if !can_prefix_match(candidate) {
            continue;
        }
        let prefix = format!("{candidate}-");
        if let Some(hit) = by_len_asc
            .iter()
            .find(|row| row.model_id.starts_with(&prefix))
        {
            return Some((*hit).clone());
        }
    }

    // 3. 反向前缀匹配兜底（如 `gemini-4-hydrogen-extra-high` 命中 `gemini-4-hydrogen`，选最长 model_id）
    let mut by_len_desc: Vec<&ModelPricingRates> = rows
        .iter()
        .filter(|row| can_prefix_match(&row.model_id))
        .collect();
    by_len_desc.sort_by(|a, b| b.model_id.len().cmp(&a.model_id.len()));
    for candidate in &candidates {
        if let Some(hit) = by_len_desc.iter().find(|row| {
            candidate.len() > row.model_id.len()
                && candidate.starts_with(row.model_id.as_str())
                && candidate.as_bytes()[row.model_id.len()] == b'-'
        }) {
            return Some((*hit).clone());
        }
    }

    None
}

/// 按统一口径计算一次请求的成本明细。
///
/// - `cache_inclusive == true`（Codex / OpenAI 口径）：`input_tokens` 已包含缓存，按输入价计费前先扣除缓存读写；
/// - `cache_inclusive == false`（Antigravity / Anthropic 口径）：`input_tokens` 已是新增输入，直接计费。
pub(crate) fn calculate_cost(
    cache_inclusive: bool,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_creation_tokens: u64,
    pricing: Option<&ModelPricingRates>,
) -> CostBreakdown {
    let Some(rate) = pricing else {
        return CostBreakdown::default();
    };
    let billable_input = if cache_inclusive {
        input_tokens.saturating_sub(cache_read_tokens.saturating_add(cache_creation_tokens))
    } else {
        input_tokens
    };

    let input = (billable_input as f64) * rate.input / MILLION;
    let output = (output_tokens as f64) * rate.output / MILLION;
    let cache_read = (cache_read_tokens as f64) * rate.cache_read / MILLION;
    let cache_creation = (cache_creation_tokens as f64) * rate.cache_creation / MILLION;
    let total = input + output + cache_read + cache_creation;
    let cache_savings =
        (cache_read_tokens as f64) * (rate.input - rate.cache_read).max(0.0) / MILLION;

    CostBreakdown {
        input,
        output,
        cache_read,
        cache_creation,
        total,
        cache_savings,
        priced: true,
    }
}
