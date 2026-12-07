/**
 * 全系统模型定价类型定义与工具函数（严格对齐 Rust camelCase 契约）。
 *
 * 所有账号管理（Codex 账号 / Codex 服务 / Antigravity 会话用量）与系统设置共用此价目。
 */

export interface ModelPricingItem {
  modelId: string;
  displayName: string;
  inputCostPerMillion: string;
  outputCostPerMillion: string;
  cacheReadCostPerMillion: string;
  cacheCreationCostPerMillion: string;
  builtin: boolean;
  updatedAtMs: number;
}

export interface ModelPricingSaveInput {
  modelId: string;
  displayName: string;
  inputCostPerMillion: string;
  outputCostPerMillion: string;
  cacheReadCostPerMillion: string;
  cacheCreationCostPerMillion: string;
}

export interface ModelPricingListResult {
  items: ModelPricingItem[];
  total: number;
  refreshIntervalMinutes: number;
  lastSyncedAtMs: number | null;
  lastSyncSource: string | null;
}

export interface ModelPricingSyncResult {
  source: string;
  updated: number;
  added: number;
  skippedCustom: number;
  unchanged: number;
  total: number;
  syncedAtMs: number;
  codexLogsRepriced: number;
}

export interface ModelPricingRefreshIntervalResult {
  refreshIntervalMinutes: number;
  message: string;
}

/** 自动拉价间隔候选（分钟），与 pchat-sand 保持一致。 */
export const PRICING_REFRESH_INTERVAL_MINUTES = [5, 10, 15, 30, 60, 120, 180, 360, 720] as const;

/** 默认每 3 小时自动刷新一次。 */
export const PRICING_REFRESH_INTERVAL_DEFAULT = 180;

export const EMPTY_PRICING_FORM: ModelPricingSaveInput = {
  modelId: "",
  displayName: "",
  inputCostPerMillion: "0",
  outputCostPerMillion: "0",
  cacheReadCostPerMillion: "0",
  cacheCreationCostPerMillion: "0",
};

/** 将任意数字吸附到合法的候选间隔分钟数。 */
export function snapPricingRefreshIntervalMinutes(value?: number | null): number {
  const n = Math.floor(Number(value));
  if (!Number.isFinite(n) || n <= 0) return PRICING_REFRESH_INTERVAL_DEFAULT;
  const min = PRICING_REFRESH_INTERVAL_MINUTES[0];
  const max = PRICING_REFRESH_INTERVAL_MINUTES[PRICING_REFRESH_INTERVAL_MINUTES.length - 1];
  const clamped = Math.min(max, Math.max(min, n));
  let best: number = PRICING_REFRESH_INTERVAL_MINUTES[0];
  for (const opt of PRICING_REFRESH_INTERVAL_MINUTES) {
    if (Math.abs(opt - clamped) < Math.abs(best - clamped)) best = opt;
  }
  return best;
}

/** 生成自动刷新间隔下拉文案（如「每15分钟刷新」/「每3小时刷新」）。 */
export function pricingRefreshIntervalLabel(minutes: number): string {
  const n = snapPricingRefreshIntervalMinutes(minutes);
  if (n % 60 === 0) return `每${n / 60}小时刷新`;
  return `每${n}分钟刷新`;
}

/** 生成一键同步价目后的结果提示文案。 */
export function describePricingSync(result: ModelPricingSyncResult): string {
  const parts: string[] = [];
  if (result.updated) parts.push(`更新 ${result.updated} 条`);
  if (result.added) parts.push(`新增 ${result.added} 条`);
  if (result.skippedCustom) parts.push(`${result.skippedCustom} 条自定义未改`);
  if (!parts.length) return `价目已是最新（${result.source}）`;
  return `已从 ${result.source} ${parts.join("，")}`;
}

/** 格式化最近同步时间。 */
export function formatPricingSyncedAt(ms: number | null): string {
  if (!ms || ms <= 0) return "尚未联网同步";
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

const PLACEHOLDER_MODELS = new Set(["", "unknown", "null", "none"]);
const EFFORT_AND_TIER_SUFFIXES = [
  "-minimal",
  "-low",
  "-medium",
  "-high",
  "-xhigh",
  "-thinking",
  "-tiered",
];
const NAMESPACE_MARKERS = ["openai.", "anthropic.", "google.", "vertex_ai.", "bedrock."];
const ONE_M_CONTEXT_MARKER = "[1m]";

function cleanModelId(modelId: string): string {
  const raw = String(modelId || "");
  const afterSlash = raw.includes("/") ? raw.slice(raw.lastIndexOf("/") + 1) : raw;
  const beforeColon = afterSlash.split(":")[0] || afterSlash;
  const lowered = beforeColon.trim().replace(/@/g, "-").toLowerCase();
  return lowered.endsWith(ONE_M_CONTEXT_MARKER)
    ? lowered.slice(0, -ONE_M_CONTEXT_MARKER.length).trim()
    : lowered;
}

/** 与后端 lookup.rs 保持同款的逐层剥壳候选生成器。 */
export function modelPricingCandidates(modelId: string): string[] {
  const cleaned = cleanModelId(modelId);
  if (PLACEHOLDER_MODELS.has(cleaned)) return [];

  const candidates: string[] = [];
  const queue: string[] = [cleaned];
  while (queue.length) {
    const candidate = queue.pop()!;
    if (!candidate || candidates.includes(candidate)) continue;
    candidates.push(candidate);

    const claudeAt = candidate.lastIndexOf("claude-");
    if (claudeAt > 0) queue.push(candidate.slice(claudeAt));
    for (const marker of NAMESPACE_MARKERS) {
      const at = candidate.indexOf(marker);
      if (at >= 0) {
        const rest = candidate.slice(at + marker.length);
        if (rest) queue.push(rest);
      }
    }

    const verMatch = /^(.*)-v\d+$/.exec(candidate);
    if (verMatch?.[1]) queue.push(verMatch[1]);

    const dateMatch = /^(.*)-\d{8}$/.exec(candidate);
    if (dateMatch?.[1]) queue.push(dateMatch[1]);

    for (const suffix of EFFORT_AND_TIER_SUFFIXES) {
      if (candidate.endsWith(suffix) && candidate.length > suffix.length) {
        queue.push(candidate.slice(0, -suffix.length));
      }
    }

    if (candidate.startsWith("claude-") && candidate.includes(".")) {
      queue.push(candidate.replace(/\./g, "-"));
    }
  }
  return candidates;
}

function canPrefixMatch(value: string): boolean {
  return value.length >= 6 && value.includes("-");
}

/** 在前端价目列表中按后端同款规则查价（供模型目录卡片展示单价）。 */
export function resolvePricingFromItems(
  items: readonly ModelPricingItem[],
  modelId: string,
): ModelPricingItem | null {
  const candidates = modelPricingCandidates(modelId);
  if (!candidates.length || !items.length) return null;

  const byId = new Map<string, ModelPricingItem>();
  for (const item of items) {
    if (item.modelId) byId.set(item.modelId.toLowerCase(), item);
  }

  for (const candidate of candidates) {
    const hit = byId.get(candidate);
    if (hit) return hit;
  }

  const byLenAsc = [...byId.values()].sort((a, b) => a.modelId.length - b.modelId.length);
  for (const candidate of candidates) {
    if (!canPrefixMatch(candidate)) continue;
    const prefix = `${candidate}-`;
    const hit = byLenAsc.find((row) => row.modelId.toLowerCase().startsWith(prefix));
    if (hit) return hit;
  }

  const byLenDesc = [...byId.values()]
    .filter((row) => canPrefixMatch(row.modelId))
    .sort((a, b) => b.modelId.length - a.modelId.length);
  for (const candidate of candidates) {
    const hit = byLenDesc.find((row) => {
      const id = row.modelId.toLowerCase();
      return candidate.startsWith(`${id}-`);
    });
    if (hit) return hit;
  }

  return null;
}

/** 将异常对象整理为中文可读消息。 */
export function extractPricingError(cause: unknown, fallback = "操作失败"): string {
  if (typeof cause === "string" && cause.trim()) return cause.trim();
  if (cause instanceof Error && cause.message.trim()) return cause.message.trim();
  if (cause && typeof cause === "object" && "message" in cause) {
    const msg = String((cause as { message: unknown }).message || "").trim();
    if (msg) return msg;
  }
  return fallback;
}
