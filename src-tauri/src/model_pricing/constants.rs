//! 全系统模型定价常量与自动刷新间隔工具。
//!
//! 说明：
//! - OpenAI / Codex 口径的 `input_tokens` 已包含缓存命中部分，计费前需扣减；
//! - Antigravity / Anthropic 口径的 `input_tokens` 为新增输入，不重复扣减。

/// 每百万 Token 计价分母。
pub(crate) const MILLION: f64 = 1_000_000.0;

/// 主开源价目接口（models.dev，与 OpenCode / pchat-sand 同源，单位为美元 / 1M Token）。
pub(crate) const MODELS_DEV_URL: &str = "https://models.dev/api.json";

/// 回落开源价目接口（LiteLLM 社区维护价目，单位为美元 / Token）。
pub(crate) const LITELLM_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

/// 拉取远程价目请求超时（秒）。
pub(crate) const FETCH_TIMEOUT_SECS: u64 = 45;

/// 上次从远程成功同步价目的时间戳（毫秒）设置键。
pub(crate) const CATALOG_SYNCED_AT_KEY: &str = "pricingCatalogSyncedAt";

/// 上次从远程成功同步价目的来源名称设置键。
pub(crate) const CATALOG_SOURCE_KEY: &str = "pricingCatalogSource";

/// 自动拉价间隔（分钟）设置键。
pub(crate) const CATALOG_REFRESH_INTERVAL_KEY: &str = "pricingCatalogRefreshMinutes";

/// 是否已完成旧版 Codex 局部自定义单价迁移的标记键。
pub(crate) const MIGRATED_LEGACY_CODEX_KEY: &str = "migratedLegacyCodexPricing";

/// 自动拉价间隔候选列表（分钟）。
pub(crate) const CATALOG_REFRESH_INTERVAL_MINUTES: &[u32] =
    &[5, 10, 15, 30, 60, 120, 180, 360, 720];

/// 默认每 3 小时自动刷新一次价目。
pub(crate) const CATALOG_REFRESH_INTERVAL_DEFAULT: u32 = 180;

/// 启动时若从未拉取或已到期，先延迟 15 秒再自动拉取，避免与开机初始化抢占带宽。
pub(crate) const CATALOG_AUTO_FIRST_DELAY_SECS: u64 = 15;

/// models.dev 只收官方实验室，跳过转售网关（如 OpenRouter / Azure / Bedrock）重复行。
pub(crate) const CATALOG_PROVIDERS: &[&str] = &[
    "anthropic",
    "openai",
    "xai",
    "google",
    "deepseek",
    "moonshotai",
    "zhipuai",
    "mistral",
    "alibaba",
    "minimax",
    "meta",
    "cohere",
    "perplexity",
];

/// LiteLLM 回落解析时同样只收官方实验室。
pub(crate) const LITELLM_PROVIDERS: &[&str] = &[
    "openai",
    "anthropic",
    "xai",
    "gemini",
    "google",
    "deepseek",
    "mistral",
    "mistral_ai",
    "moonshot",
    "moonshotai",
    "zhipu",
    "zhipuai",
    "dashscope",
    "cohere",
    "perplexity",
];

/// 将任意分钟值吸附到合法的候选刷新间隔。
pub(crate) fn snap_catalog_refresh_interval_minutes(value: u32) -> u32 {
    if value == 0 {
        return CATALOG_REFRESH_INTERVAL_DEFAULT;
    }
    let min = CATALOG_REFRESH_INTERVAL_MINUTES[0];
    let max = *CATALOG_REFRESH_INTERVAL_MINUTES
        .last()
        .unwrap_or(&CATALOG_REFRESH_INTERVAL_DEFAULT);
    let clamped = value.clamp(min, max);
    let mut best = min;
    for &opt in CATALOG_REFRESH_INTERVAL_MINUTES {
        if opt.abs_diff(clamped) < best.abs_diff(clamped) {
            best = opt;
        }
    }
    best
}

/// 生成刷新间隔中文文案（如「每15分钟刷新」/「每3小时刷新」）。
pub(crate) fn catalog_refresh_interval_label(minutes: u32) -> String {
    let n = snap_catalog_refresh_interval_minutes(minutes);
    if n % 60 == 0 {
        format!("每{}小时刷新", n / 60)
    } else {
        format!("每{n}分钟刷新")
    }
}
