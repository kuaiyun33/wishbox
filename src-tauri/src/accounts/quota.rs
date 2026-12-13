use super::*;

const RESET_REMAINING_THRESHOLD_PERCENT: u32 = 10;
const CODEX_WINDOWS: [(&str, &str); 2] = [
    ("primary_window", "primary"),
    ("secondary_window", "secondary"),
];

/// 重置券只以 Codex 主额度窗口为准，缺少真实比例时不使用估算值
fn reset_lowest_remaining_percent(body: &Value) -> Option<u32> {
    let rate_limit = body.get("rate_limit")?.as_object()?;
    let mut lowest: Option<u32> = None;
    for (key, _) in CODEX_WINDOWS {
        let window = rate_limit.get(key)?;
        if window.is_null() {
            continue;
        }
        let used = pick_u32(window.as_object()?, &["used_percent"]).filter(|used| *used <= 100)?;
        let remaining = 100 - used;
        lowest = Some(lowest.map_or(remaining, |value| value.min(remaining)));
    }
    lowest
}

/// 前端禁用提示和原生命令提交校验共享同一防误操作规则（仅最低剩余额度低于 10% 时允许重置）
pub(crate) fn usage_reset_safety(usage: &UsageStats) -> UsageResetSafety {
    let threshold_percent = RESET_REMAINING_THRESHOLD_PERCENT;
    let lowest_remaining_percent = usage.reset_lowest_remaining_percent;
    let blocked_reason = if usage.available_reset_count.unwrap_or_default() <= 0 {
        Some("没有可用的额度重置券".to_string())
    } else {
        match lowest_remaining_percent {
            None => Some("无法确认当前剩余额度，请先探测额度".to_string()),
            Some(remaining) if remaining >= threshold_percent => Some(format!(
                "最低剩余额度为 {remaining}%，未低于 {threshold_percent}%，不能使用重置券"
            )),
            Some(_) => None,
        }
    };
    UsageResetSafety {
        threshold_percent,
        lowest_remaining_percent,
        blocked_reason,
    }
}

#[cfg(test)]
mod reset_safety_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reset_credit_requires_below_ten_percent_and_a_known_credit() {
        for (remaining, credits, allowed) in [
            (Some(0), Some(1), true),
            (Some(9), Some(1), true),
            (Some(10), Some(1), false),
            (Some(11), Some(1), false),
            (None, Some(1), false),
            (Some(0), None, false),
            (Some(0), Some(0), false),
            (Some(9), Some(0), false),
        ] {
            let usage = UsageStats {
                available_reset_count: credits,
                reset_lowest_remaining_percent: remaining,
                ..UsageStats::default()
            };
            assert_eq!(
                usage_reset_safety(&usage).blocked_reason.is_none(),
                allowed,
                "remaining={remaining:?}, credits={credits:?}",
            );
        }

        let blocked = usage_reset_safety(&UsageStats {
            available_reset_count: Some(1),
            reset_lowest_remaining_percent: Some(10),
            ..UsageStats::default()
        });
        assert_eq!(
            blocked.blocked_reason.as_deref(),
            Some("最低剩余额度为 10%，未低于 10%，不能使用重置券"),
        );
    }

    #[test]
    fn reset_safety_uses_the_lowest_main_window_not_reserve_or_estimates() {
        let mut body = json!({
            "rate_limit": {
                "primary_window": { "used_percent": 61 },
                "secondary_window": { "used_percent": 91 }
            },
            "additional_rate_limits": [{
                "rate_limit": { "primary_window": { "used_percent": 100 } }
            }]
        });
        assert_eq!(reset_lowest_remaining_percent(&body), Some(9));
        body["rate_limit"]["secondary_window"] = json!({"used_percent": "90"});
        assert_eq!(reset_lowest_remaining_percent(&body), Some(10));
        body["rate_limit"]["secondary_window"] = json!({"remaining": 50});
        assert_eq!(reset_lowest_remaining_percent(&body), None);
        body["rate_limit"]["secondary_window"] = json!(null);
        assert_eq!(reset_lowest_remaining_percent(&body), Some(39));
        body["rate_limit"]
            .as_object_mut()
            .unwrap()
            .remove("secondary_window");
        assert_eq!(reset_lowest_remaining_percent(&body), None);
        assert_eq!(reset_lowest_remaining_percent(&json!({})), None);
    }
}

pub(crate) fn apply_usage_probe_body(profile: &mut AccountProfile, body: &Value) {
    if let Some(plan_type) = body
        .get("plan_type")
        .or_else(|| body.get("planType"))
        .and_then(Value::as_str)
    {
        profile.summary.plan = Some(plan_type.to_string());
    }
    profile.usage.available_reset_count = body
        .pointer("/rate_limit_reset_credits/available_count")
        .or_else(|| body.pointer("/rateLimitResetCredits/availableCount"))
        .and_then(Value::as_i64);
    profile.usage.available_reset_expires_at = pick_reset_credit_expires_at(body);
    profile.usage.reset_lowest_remaining_percent = reset_lowest_remaining_percent(body);
    let detected = detect_usage_limits(body);
    if detected.is_empty() {
        profile.usage.detected_summary = Some(summarize_usage_body(body));
        return;
    }

    for item in &detected {
        if is_hour_window(&item.window) {
            if let Some(used) = item.used {
                profile.usage.hourly_used = used;
            } else if let (Some(limit), Some(remaining)) = (item.limit, item.remaining) {
                profile.usage.hourly_used = limit.saturating_sub(remaining);
            }
            if item.limit.is_some() {
                profile.quota_rule.hourly_limit = item.limit;
            }
        }

        if is_day_window(&item.window) {
            if let Some(used) = item.used {
                profile.usage.daily_used = used;
            } else if let (Some(limit), Some(remaining)) = (item.limit, item.remaining) {
                profile.usage.daily_used = limit.saturating_sub(remaining);
            }
            if item.limit.is_some() {
                profile.quota_rule.daily_limit = item.limit;
            }
        }

        if profile.usage.estimated_reset_at.is_none() {
            profile.usage.estimated_reset_at = item.reset_at.clone();
        }
    }

    profile.usage.detected_summary = Some(format_detected_limits(&detected));
    profile.usage.detected_limits = detected;
}

pub(crate) fn detect_usage_limits(body: &Value) -> Vec<DetectedLimit> {
    let mut out = Vec::new();
    collect_codex_rate_limit_windows(body, &mut out);
    collect_usage_limits(body, "", &mut out);
    dedupe_detected_limits(out)
}

pub(crate) fn collect_codex_rate_limit_windows(body: &Value, out: &mut Vec<DetectedLimit>) {
    let Some(rate_limit) = body.get("rate_limit").and_then(Value::as_object) else {
        collect_additional_rate_limit_windows(body, out);
        return;
    };

    collect_rate_limit_windows(rate_limit, None, out);
    collect_additional_rate_limit_windows(body, out);
}

pub(crate) fn collect_additional_rate_limit_windows(body: &Value, out: &mut Vec<DetectedLimit>) {
    let Some(additional) = body.get("additional_rate_limits").and_then(Value::as_array) else {
        return;
    };
    for item in additional {
        let Some(item) = item.as_object() else {
            continue;
        };
        let Some(rate_limit) = item.get("rate_limit").and_then(Value::as_object) else {
            continue;
        };
        let limit_name = ["limit_name", "metered_feature"]
            .into_iter()
            .filter_map(|key| pick_string(item, &[key]))
            .find(|name| !name.trim().is_empty());
        collect_rate_limit_windows(
            rate_limit,
            Some(limit_name.as_deref().map(str::trim).unwrap_or("专项额度")),
            out,
        );
    }
}

pub(crate) fn collect_rate_limit_windows(
    rate_limit: &serde_json::Map<String, Value>,
    limit_name: Option<&str>,
    out: &mut Vec<DetectedLimit>,
) {
    for (key, label) in CODEX_WINDOWS {
        let Some(window) = rate_limit.get(key).and_then(Value::as_object) else {
            continue;
        };
        let window_seconds = pick_u32(window, &["limit_window_seconds"]);
        let used_percent = pick_u32(window, &["used_percent"]);
        let remaining_percent = used_percent.map(|value| 100_u32.saturating_sub(value.min(100)));
        let reset_at = pick_reset_at(window);
        let window_name = window_seconds
            .map(window_name_from_seconds)
            .unwrap_or_else(|| label.to_string());

        let display_label = match limit_name {
            Some(name) if name.eq_ignore_ascii_case("gpt-reserve") => {
                if window_name == "1周" {
                    "GPT reserve Weekly".to_string()
                } else {
                    format!("GPT reserve {window_name}")
                }
            }
            Some(name) => format!("{name} {window_name}"),
            None => window_name.clone(),
        };
        out.push(DetectedLimit {
            label: Some(display_label),
            window: window_name,
            used: None,
            limit: None,
            remaining: None,
            used_percent,
            remaining_percent,
            reset_at,
        });
    }
}

pub(crate) fn collect_usage_limits(value: &Value, path: &str, out: &mut Vec<DetectedLimit>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_usage_limits(item, path, out);
            }
        }
        Value::Object(map) => {
            let window = detect_window_name(map, path);
            let limit = pick_u32(
                map,
                &["limit", "quota", "max", "total", "cap", "limit_amount"],
            );
            let remaining = pick_u32(map, &["remaining", "available", "left", "remaining_amount"]);
            let used = pick_u32(
                map,
                &[
                    "used",
                    "usage",
                    "consumed",
                    "current",
                    "count",
                    "used_amount",
                ],
            )
            .or_else(|| {
                limit
                    .zip(remaining)
                    .map(|(limit, remaining)| limit.saturating_sub(remaining))
            });
            let reset_at = pick_string(
                map,
                &[
                    "reset_at",
                    "resets_at",
                    "resetAfter",
                    "reset_after",
                    "next_reset_at",
                ],
            );
            let label = pick_string(
                map,
                &["name", "label", "type", "bucket", "model", "category"],
            );

            if let Some(window) =
                window.filter(|_| limit.is_some() || remaining.is_some() || used.is_some())
            {
                out.push(DetectedLimit {
                    window,
                    used,
                    limit,
                    remaining,
                    used_percent: pick_u32(map, &["used_percent", "usage_percent"]),
                    remaining_percent: pick_u32(map, &["remaining_percent", "available_percent"]),
                    reset_at,
                    label,
                });
            }

            for (key, child) in map {
                // 附加窗口由专用解析保留来源，避免通用扫描生成无标记的重复额度。
                if path.is_empty() && key == "additional_rate_limits" {
                    continue;
                }
                let next_path = if path.is_empty() {
                    key.to_string()
                } else {
                    format!("{path}.{key}")
                };
                collect_usage_limits(child, &next_path, out);
            }
        }
        _ => {}
    }
}

pub(crate) fn detect_window_name(
    map: &serde_json::Map<String, Value>,
    path: &str,
) -> Option<String> {
    for key in [
        "window",
        "period",
        "bucket",
        "duration",
        "interval",
        "reset_period",
        "timeframe",
    ] {
        if let Some(value) = map.get(key).and_then(Value::as_str) {
            return Some(normalize_window(value));
        }
    }

    let haystack = path.to_ascii_lowercase();
    if haystack.contains("hour") || haystack.contains("3h") || haystack.contains("3_h") {
        return Some("hour".to_string());
    }
    if haystack.contains("day") || haystack.contains("daily") || haystack.contains("24h") {
        return Some("day".to_string());
    }
    if haystack.contains("week") || haystack.contains("7d") {
        return Some("week".to_string());
    }
    None
}

pub(crate) fn normalize_window(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.contains("hour") || lower.contains("3h") || lower == "h" {
        "hour".to_string()
    } else if lower.contains("day") || lower.contains("24h") || lower == "d" {
        "day".to_string()
    } else if lower.contains("week") || lower.contains("7d") || lower == "w" {
        "week".to_string()
    } else {
        lower
    }
}

pub(crate) fn window_name_from_seconds(seconds: u32) -> String {
    match seconds {
        0..=5400 => format!("{}分钟", (seconds / 60).max(1)),
        5401..=172800 => {
            let hours = ((seconds as f64) / 3600.0).round() as u32;
            format!("{hours}小时")
        }
        172801..=1_209_600 => {
            let days = ((seconds as f64) / 86_400.0).round() as u32;
            if days == 7 {
                "1周".to_string()
            } else {
                format!("{days}天")
            }
        }
        _ => format!("{}天", (seconds / 86_400).max(1)),
    }
}

pub(crate) fn is_hour_window(window: &str) -> bool {
    let lower = window.to_ascii_lowercase();
    lower.contains("hour") || lower.contains("3h") || lower == "h" || lower.contains("小时")
}

pub(crate) fn is_day_window(window: &str) -> bool {
    let lower = window.to_ascii_lowercase();
    lower.contains("day") || lower.contains("24h") || lower == "d" || lower.contains("天")
}

pub(crate) fn pick_u32(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<u32> {
    for expected in keys {
        for (key, value) in map {
            if key.eq_ignore_ascii_case(expected) {
                if let Some(parsed) = value_to_u32(value) {
                    return Some(parsed);
                }
            }
        }
    }
    None
}

pub(crate) fn value_to_u32(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .or_else(|| value.as_str().and_then(|v| v.parse::<u32>().ok()))
}

pub(crate) fn pick_string(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for expected in keys {
        for (key, value) in map {
            if key.eq_ignore_ascii_case(expected) {
                if let Some(text) = value.as_str() {
                    return Some(text.to_string());
                }
                if value.is_number() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

pub(crate) fn pick_reset_at(map: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(text) = pick_string(
        map,
        &[
            "reset_at",
            "resets_at",
            "resetAfter",
            "reset_after",
            "next_reset_at",
        ],
    ) {
        if let Ok(epoch) = text.parse::<i64>() {
            return Utc
                .timestamp_opt(epoch, 0)
                .single()
                .map(|dt| dt.to_rfc3339());
        }
        return Some(text);
    }
    None
}

pub(crate) fn pick_reset_credit_expires_at(body: &Value) -> Option<String> {
    let credits = body
        .pointer("/rate_limit_reset_credits")
        .or_else(|| body.pointer("/rateLimitResetCredits"))?;
    let map = credits.as_object()?;
    let text = pick_string(
        map,
        &[
            "expires_at",
            "expiresAt",
            "expire_at",
            "expireAt",
            "expiration",
            "expiration_at",
            "expirationAt",
            "valid_until",
            "validUntil",
            "reset_expires_at",
            "resetExpiresAt",
        ],
    )?;
    if let Ok(epoch) = text.parse::<i64>() {
        return Utc
            .timestamp_opt(epoch, 0)
            .single()
            .map(|dt| dt.to_rfc3339());
    }
    Some(text)
}

pub(crate) fn dedupe_detected_limits(items: Vec<DetectedLimit>) -> Vec<DetectedLimit> {
    let mut deduped: Vec<DetectedLimit> = Vec::new();
    for item in items {
        let exists = deduped.iter().any(|existing| {
            existing.window == item.window
                && existing.label == item.label
                && existing.limit == item.limit
                && existing.used == item.used
                && existing.remaining == item.remaining
                && existing.used_percent == item.used_percent
                && existing.remaining_percent == item.remaining_percent
        });
        if !exists {
            deduped.push(item);
        }
    }
    deduped
}

pub(crate) fn format_detected_limits(items: &[DetectedLimit]) -> String {
    items
        .iter()
        .map(|item| {
            let label = item.label.as_deref().unwrap_or(&item.window);
            if let Some(remaining_percent) = item.remaining_percent {
                let reset = item
                    .reset_at
                    .as_deref()
                    .map(format_short_time)
                    .unwrap_or_else(|| "-".to_string());
                format!("{label}: 剩余 {remaining_percent}% · {reset}")
            } else {
                let used = item
                    .used
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "?".to_string());
                let limit = item
                    .limit
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "?".to_string());
                format!("{label}: {used}/{limit}")
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

pub(crate) fn format_short_time(value: &str) -> String {
    parse_time(value)
        .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_else(|| value.to_string())
}

pub(crate) fn summarize_usage_body(body: &Value) -> String {
    let text = serde_json::to_string(body).unwrap_or_default();
    if text.chars().count() > 240 {
        format!(
            "unparsed: {}...",
            text.chars().take(240).collect::<String>()
        )
    } else {
        format!("unparsed: {text}")
    }
}
