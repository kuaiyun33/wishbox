//! Antigravity 本地会话 Token 用量 API 等效参考费估算器。
//!
//! 统一委托给全系统模型定价引擎（`crate::model_pricing`）：
//! - 通过接口自动拉取（`models.dev` / `LiteLLM`）并支持用户自定义修改、新增与删除；
//! - `output_tokens` 已剔除 `thinking_tokens`，此处合并两者按输出单价计费，不重复统计。

use super::types::ExactTokenTotals;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPricingRate {
    pub input_usd_per_million: f64,
    pub output_usd_per_million: f64,
    pub cache_read_usd_per_million: f64,
    pub cache_write_usd_per_million: f64,
}

/// 从全系统统一模型价目表解析指定模型的单价（美元 / 1M Token）。
#[allow(dead_code)]
pub fn resolve_model_pricing(model_id: &str) -> Option<ModelPricingRate> {
    crate::model_pricing::find_model_pricing(model_id).map(|rate| ModelPricingRate {
        input_usd_per_million: rate.input,
        output_usd_per_million: rate.output,
        cache_read_usd_per_million: rate.cache_read,
        cache_write_usd_per_million: rate.cache_creation,
    })
}

#[inline]
fn round_usd(val: f64) -> f64 {
    if !val.is_finite() || val <= 0.0 {
        0.0
    } else {
        (val * 10_000.0).round() / 10_000.0
    }
}

/// 计算精确 API Token 对应的 `(参考费 USD, 缓存节省 USD)`。
pub fn estimate_exact_cost_usd(model_id: &str, exact: &ExactTokenTotals) -> (f64, f64) {
    let cost = crate::model_pricing::estimate_antigravity_cost(
        model_id,
        exact.input_tokens,
        exact.output_tokens,
        exact.thinking_tokens,
        exact.cache_read_tokens,
        exact.cache_write_tokens,
    );
    (round_usd(cost.total), round_usd(cost.cache_savings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculates_cost_and_cache_savings_without_double_counting_thinking() {
        let exact = ExactTokenTotals {
            input_tokens: 100_000,
            output_tokens: 20_000,
            thinking_tokens: 10_000,
            cache_read_tokens: 400_000,
            cache_write_tokens: 0,
            total_tokens: 530_000,
        };
        let (cost, savings) = estimate_exact_cost_usd("gemini-4-hydrogen-xhigh", &exact);
        // 输入：0.1 * 0.50 = 0.05
        // 输出 + 思考：0.03 * 3.00 = 0.09
        // 缓存读取：0.4 * 0.05 = 0.02
        // 合计 = 0.16，缓存节省 = 0.4 * 0.45 = 0.18
        assert_eq!(cost, 0.16);
        assert_eq!(savings, 0.18);
    }

    #[test]
    fn resolves_claude_thinking_and_gemini_tiered_variants_from_global_pricing() {
        let sonnet = resolve_model_pricing("claude-sonnet-4-5-thinking").expect("sonnet");
        assert_eq!(sonnet.input_usd_per_million, 3.0);
        assert_eq!(sonnet.output_usd_per_million, 15.0);

        let gemini = resolve_model_pricing("gemini-3.8-flash-tiered").expect("gemini");
        assert_eq!(gemini.input_usd_per_million, 0.3);
        assert_eq!(gemini.output_usd_per_million, 2.5);
    }
}
