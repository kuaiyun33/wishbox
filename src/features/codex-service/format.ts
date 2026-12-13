import type { AccountSpeedTier, ModelAliasRule, RoutingStrategy, ServiceTimeouts, UsageStatsSummary } from "../../types/codexService";

export const ROUTING_STRATEGY_OPTIONS: Array<{ value: RoutingStrategy; label: string; desc: string }> = [
  { value: "auto", label: "智能均衡", desc: "优先调度连接较少、周额度充裕的账号，5h 紧张时降权，同档账号轮换" },
  { value: "random", label: "随机分配", desc: "在可用账号池中随机打散请求（保留会话亲和）" },
  { value: "single_account", label: "单账号优先", desc: "优先使用首选账号或池中第一个可用账号" },
  { value: "quota_high_first", label: "高剩余额度优先", desc: "按已知窗口中最少的可用额度从高到低调度，未知额度兜底" },
  { value: "quota_low_first", label: "低剩余额度优先", desc: "按已知窗口中最少的可用额度从低到高调度，未知额度兜底" },
  { value: "plan_high_first", label: "高套餐优先", desc: "按 Enterprise > Pro > Team > Plus > Free 优先" },
  { value: "plan_low_first", label: "低套餐优先", desc: "优先消耗低等级套餐账号" },
  { value: "expiry_soon_first", label: "即将到期优先", desc: "优先使用订阅到期时间最近的账号" },
  { value: "five_hour_reset_soon_first", label: "5h 最快重置优先", desc: "优先使用 5h 额度即将重置的账号，仅周限账号可兜底" },
  { value: "custom", label: "自定义规则", desc: "严格按每个账号的优先级、权重、首选与备用规则调度" },
];

export const SPEED_TIER_OPTIONS: Array<{ value: AccountSpeedTier | ""; label: string }> = [
  { value: "", label: "跟随默认" },
  { value: "standard", label: "标准（Standard）" },
  { value: "fast", label: "快速（Fast）" },
  { value: "ultrafast", label: "极速（Ultrafast）" },
];

export const REASONING_EFFORT_OPTIONS = [
  { value: "", label: "不限制" },
  { value: "none", label: "none（关闭思考）" },
  { value: "minimal", label: "minimal" },
  { value: "low", label: "low" },
  { value: "medium", label: "medium" },
  { value: "high", label: "high" },
  { value: "xhigh", label: "xhigh" },
  { value: "max", label: "max" },
];

export const TIMEOUT_PRESETS: Record<string, { label: string; timeouts: ServiceTimeouts }> = {
  long_wait: {
    label: "长等待（推荐复杂推理）",
    timeouts: {
      upstreamConnectTimeoutMs: 20_000,
      streamOpenTimeoutMs: 180_000,
      streamIdleTimeoutMs: 180_000,
      requestTimeoutMs: 600_000,
    },
  },
  short_wait: {
    label: "短等待（快速故障切换）",
    timeouts: {
      upstreamConnectTimeoutMs: 10_000,
      streamOpenTimeoutMs: 45_000,
      streamIdleTimeoutMs: 60_000,
      requestTimeoutMs: 180_000,
    },
  },
};

export const CLAUDE_CODE_ALIAS_PRESET: ModelAliasRule[] = [
  { sourceModel: "gpt-5.4", alias: "claude-opus-4-6", fork: true },
  { sourceModel: "gpt-5.4", alias: "claude-sonnet-4-6", fork: true },
  { sourceModel: "gpt-5.4-mini", alias: "claude-haiku-4-5", fork: true },
];

export function formatCompactNumber(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return "0";
  if (value >= 1_000_000_000) return `${(value / 1_000_000_000).toFixed(2)}B`;
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(2)}M`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}K`;
  return Math.round(value).toLocaleString("zh-CN");
}

export function formatLatencyMs(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value) || value <= 0) return "—";
  if (value >= 1000) return `${(value / 1000).toFixed(2)} s`;
  return `${Math.round(value)} ms`;
}

export function formatUsd(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value) || value <= 0) return "$0.00";
  if (value < 0.00001) return "<$0.00001";
  if (value < 0.01) return `$${value.toFixed(5)}`;
  if (value < 1) return `$${value.toFixed(4)}`;
  return `$${value.toFixed(2)}`;
}

export function formatPercent(value: number | null | undefined, digits = 0): string {
  if (value == null || !Number.isFinite(value)) return "—";
  return `${digits > 0 ? value.toFixed(digits) : Math.round(value)}%`;
}

export function formatSpeed(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value) || value <= 0) return "—";
  return `${value.toFixed(1)} tok/s`;
}

export function computeAvgSpeed(usage?: UsageStatsSummary | null): number | null {
  if (!usage || usage.speedOutputTokens <= 0 || usage.totalOutputGenerationMs <= 0) return null;
  return usage.speedOutputTokens / (usage.totalOutputGenerationMs / 1000);
}

export function computeCacheRate(usage?: UsageStatsSummary | null): number | null {
  if (!usage || usage.inputTokens <= 0) return null;
  const clamped = Math.min(usage.cachedTokens, usage.inputTokens);
  return Math.floor((clamped * 1000) / usage.inputTokens) / 10;
}

export function computeSuccessRate(usage?: UsageStatsSummary | null): number | null {
  if (!usage || usage.requestCount <= 0) return null;
  return (usage.successCount / usage.requestCount) * 100;
}

export function formatDateTimeMs(value: number | null | undefined): string {
  if (!value || !Number.isFinite(value) || value <= 0) return "—";
  return new Intl.DateTimeFormat("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  }).format(new Date(value));
}

export function maskSecretKey(key: string, visible: boolean): string {
  if (!key) return "—";
  if (visible) return key;
  if (key.length <= 14) return `${key.slice(0, 6)}••••••`;
  return `${key.slice(0, 10)}••••••••••${key.slice(-4)}`;
}

export function serializeAliasRules(rules: ModelAliasRule[]): string {
  return rules
    .map((r) => `${r.sourceModel} => ${r.alias}${r.fork ? " +" : ""}`)
    .join("\n");
}

export function parseAliasRules(text: string): ModelAliasRule[] {
  const result: ModelAliasRule[] = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    const match = line.match(/^([^\s=>]+)\s*=>\s*([^\s+]+)\s*(\+)?$/);
    if (!match) continue;
    result.push({
      sourceModel: match[1].trim(),
      alias: match[2].trim(),
      fork: Boolean(match[3]),
    });
  }
  return result;
}

export function parseLinesList(text: string): string[] {
  return text
    .split(/[\r\n,]+/)
    .map((item) => item.trim())
    .filter(Boolean);
}

export function schedulerReasonLabel(reason: string | null | undefined): string {
  const map: Record<string, string> = {
    disabled: "账号已禁用",
    paused: "已暂停调度",
    free_restricted: "Free 账号已限制",
    subscription_expired: "订阅已过期",
    cooling: "请求失败冷却中",
    account_cooling: "账号冷却中",
    hourly_quota_floor: "触发 5h 额度下限",
    weekly_quota_floor: "触发周额度下限",
    quota_exhausted: "额度已耗尽",
    model_excluded: "模型已禁用",
    concurrency_limit: "已达并发上限",
    image_concurrency_limit: "图片并发已满",
  };
  return reason ? map[reason] || reason : "可用";
}

export function protocolLabel(protocol: string): string {
  const map: Record<string, string> = {
    responses: "Responses",
    responses_compact: "Responses Compact",
    chat_completions: "Chat Completions",
    anthropic_messages: "Anthropic Messages",
    image_generation: "图片生成",
    image_edit: "图片编辑",
  };
  return map[protocol] || protocol;
}

export function extractErrorMessage(cause: unknown): string {
  if (cause instanceof Error) return cause.message;
  return String(cause || "操作失败");
}
