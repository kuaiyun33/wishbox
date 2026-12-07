/**
 * Antigravity 账号配额解析、模型命名映射与 Token 用量格式化工具。
 */

import type {
  AntigravityAccountView,
  AntigravityModelQuota,
  AntigravityQuotaData,
  ConversationKind,
  DataSourceKind,
} from "../../types/antigravity";
import { formatChineseDuration } from "../shared/duration-format.ts";

export type TierKind = "ULTRA" | "PRO" | "FREE" | "UNKNOWN";
export type QuotaTone = "high" | "medium" | "low";

export interface QuotaDisplayItem {
  key: string;
  rawIds?: string[];
  label: string;
  shortLabel: string;
  percentage: number;
  resetTime: string;
  stale?: boolean;
  blockedByWeekly?: boolean;
}

export interface ModelQuotaGroup {
  id: string;
  title: string;
  items: QuotaDisplayItem[];
}

export interface DetailedResetDisplay {
  /** 主展示文案：例如 `11/27 02:04 · 3时27分后` 或 `12/03 15:04 · 6天16时20分后` */
  combined: string;
  /** 仅具体时间，如 `11/27 02:04` */
  absolute: string;
  /** 完整日期时间（用于 tooltip），如 `2026-11-27 02:04:00` */
  fullDateTime: string;
  /** 仅倒计时，如 `3时27分后`、`6天0时15分后`、`1分钟内` */
  countdown: string;
  /** 是否处于满额待激活冷却态 */
  waitingActivation: boolean;
}

interface CanonicalModel {
  id: string;
  displayName: string;
  modelConstant: string | null;
  aliases: string[];
}

const CANONICAL_MODELS: CanonicalModel[] = [
  { id: "gemini-4-carbon", displayName: "Gemini 4 Carbon", modelConstant: null, aliases: [] },
  { id: "gemini-4-carbon-high", displayName: "Gemini 4 Carbon (High)", modelConstant: null, aliases: [] },
  { id: "gemini-4-carbon-medium", displayName: "Gemini 4 Carbon (Medium)", modelConstant: null, aliases: [] },
  { id: "gemini-4-carbon-low", displayName: "Gemini 4 Carbon (Low)", modelConstant: null, aliases: [] },
  { id: "gemini-4-hydrogen", displayName: "Gemini 4 Hydrogen", modelConstant: null, aliases: [] },
  {
    id: "gemini-4-hydrogen-xhigh",
    displayName: "Gemini 4 Hydrogen (XHigh)",
    modelConstant: "MODEL_PLACEHOLDER_M528",
    aliases: ["gemini-4-hydrogen-extra-high", "MODEL_PLACEHOLDER_M531", "Gemini 4 Hydrogen (Extra High)"],
  },
  { id: "gemini-4-hydrogen-high", displayName: "Gemini 4 Hydrogen (High)", modelConstant: "MODEL_PLACEHOLDER_M525", aliases: [] },
  { id: "gemini-4-hydrogen-medium", displayName: "Gemini 4 Hydrogen (Medium)", modelConstant: "MODEL_PLACEHOLDER_M526", aliases: [] },
  { id: "gemini-4-hydrogen-low", displayName: "Gemini 4 Hydrogen (Low)", modelConstant: "MODEL_PLACEHOLDER_M527", aliases: [] },
  { id: "gemini-3.8-flash", displayName: "Gemini 3.8 Flash", modelConstant: null, aliases: [] },
  { id: "gemini-3.8-flash-high", displayName: "Gemini 3.8 Flash (High)", modelConstant: "MODEL_PLACEHOLDER_M318", aliases: [] },
  { id: "gemini-3.8-flash-medium", displayName: "Gemini 3.8 Flash (Medium)", modelConstant: "MODEL_PLACEHOLDER_M319", aliases: [] },
  { id: "gemini-3.8-flash-low", displayName: "Gemini 3.8 Flash (Low)", modelConstant: "MODEL_PLACEHOLDER_M320", aliases: [] },
  { id: "claude-opus-5-5", displayName: "Claude Opus 5.5", modelConstant: null, aliases: [] },
  { id: "claude-opus-5-5-high", displayName: "Claude Opus 5.5 (High)", modelConstant: "MODEL_PLACEHOLDER_M402", aliases: [] },
  { id: "claude-opus-5-5-medium", displayName: "Claude Opus 5.5 (Medium)", modelConstant: "MODEL_PLACEHOLDER_M401", aliases: [] },
  { id: "claude-opus-5-5-low", displayName: "Claude Opus 5.5 (Low)", modelConstant: "MODEL_PLACEHOLDER_M400", aliases: [] },
  { id: "claude-sonnet-5-5", displayName: "Claude Sonnet 5.5", modelConstant: null, aliases: [] },
  { id: "claude-sonnet-5-5-high", displayName: "Claude Sonnet 5.5 (High)", modelConstant: "MODEL_PLACEHOLDER_M405", aliases: [] },
  { id: "claude-sonnet-5-5-medium", displayName: "Claude Sonnet 5.5 (Medium)", modelConstant: "MODEL_PLACEHOLDER_M404", aliases: [] },
  { id: "claude-sonnet-5-5-low", displayName: "Claude Sonnet 5.5 (Low)", modelConstant: "MODEL_PLACEHOLDER_M403", aliases: [] },
  {
    id: "gemini-3.1-pro-high",
    displayName: "Gemini 3.1 Pro (High)",
    modelConstant: "MODEL_PLACEHOLDER_M37",
    aliases: ["gemini-3-pro-high", "MODEL_PLACEHOLDER_M8"],
  },
  {
    id: "gemini-3.1-pro-low",
    displayName: "Gemini 3.1 Pro (Low)",
    modelConstant: "MODEL_PLACEHOLDER_M36",
    aliases: ["gemini-3-pro-low", "MODEL_PLACEHOLDER_M7"],
  },
  { id: "gemini-3-flash", displayName: "Gemini 3 Flash", modelConstant: "MODEL_PLACEHOLDER_M18", aliases: [] },
  {
    id: "claude-sonnet-4-6",
    displayName: "Claude Sonnet 4.6 (Thinking)",
    modelConstant: "MODEL_PLACEHOLDER_M35",
    aliases: ["claude-sonnet-4-6-thinking", "claude-sonnet-4-5", "claude-sonnet-4-5-thinking"],
  },
  {
    id: "claude-opus-4-6-thinking",
    displayName: "Claude Opus 4.6 (Thinking)",
    modelConstant: "MODEL_PLACEHOLDER_M26",
    aliases: ["claude-opus-4-6", "claude-opus-4-5-thinking", "MODEL_PLACEHOLDER_M12"],
  },
  {
    id: "gpt-oss-120b-medium",
    displayName: "GPT-OSS 120B (Medium)",
    modelConstant: "MODEL_OPENAI_GPT_OSS_120B_MEDIUM",
    aliases: [],
  },
];

const normalizeKey = (value?: string | null): string =>
  (value ?? "")
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]/g, "");

const CANONICAL_BY_ALIAS = (() => {
  const map = new Map<string, CanonicalModel>();
  for (const item of CANONICAL_MODELS) {
    const keys = [
      item.id,
      item.modelConstant,
      item.modelConstant?.replace(/^MODEL_/, ""),
      item.displayName,
      ...item.aliases,
    ];
    for (const raw of keys) {
      const key = normalizeKey(raw);
      if (key && !map.has(key)) {
        map.set(key, item);
      }
    }
  }
  return map;
})();

const CANONICAL_RANK = new Map<string, number>(
  CANONICAL_MODELS.map((item, idx) => [item.id, idx]),
);

const QUOTA_WINDOW_IDS = new Set([
  "3p-5h",
  "3p-weekly",
  "claude:5h",
  "claude:weekly",
  "gemini-5h",
  "gemini-weekly",
  "gemini:5h",
  "gemini:weekly",
  "gemini-argon-5h",
  "argon:5h",
  "argon:weekly",
  "carbon:weekly",
  "gemini-carbon-wtu-weekly",
]);

/** 解析订阅等级分类 */
export function getSubscriptionTier(quota?: Pick<AntigravityQuotaData, "subscriptionTier"> | null): TierKind {
  const raw = quota?.subscriptionTier?.trim();
  if (!raw || raw.toLowerCase() === "unknown") return "UNKNOWN";
  const lower = raw.toLowerCase();
  if (lower.includes("ultra")) return "ULTRA";
  if (lower.includes("pro")) return "PRO";
  return "FREE";
}

/** 获取用于界面展示的等级徽章信息 */
export function getTierBadge(quota?: Pick<AntigravityQuotaData, "subscriptionTier"> | null): {
  tier: TierKind;
  label: string;
  tone: "ultra" | "pro" | "free" | "unknown";
  color: "purple" | "orange" | "neutral";
} {
  const tier = getSubscriptionTier(quota);
  const raw = quota?.subscriptionTier?.trim();
  const display = raw && raw.toLowerCase() !== "unknown" ? raw : "待探测";
  const label =
    tier === "ULTRA"
      ? "ULTRA"
      : tier === "PRO"
        ? "PRO"
        : tier === "FREE"
          ? "FREE"
          : display;
  const color =
    tier === "ULTRA"
      ? "purple"
      : tier === "PRO"
        ? "orange"
        : "neutral";
  return {
    tier,
    label,
    tone: tier.toLowerCase() as "ultra" | "pro" | "free" | "unknown",
    color,
  };
}

/** 判定账号是否需要重新验证 / 重新授权 */
export function isAccountNeedsReauth(account: AntigravityAccountView): boolean {
  const reason = account.disabledReason ?? "";
  if (reason === "verification_required" || reason.startsWith("invalid_grant")) {
    return true;
  }
  const err = account.quotaError;
  if (!err) return false;
  if (err.reason === "VALIDATION_REQUIRED" || Boolean(err.validationUrl)) {
    return true;
  }
  return (
    err.message.includes("Verify your account") ||
    err.message.includes("VALIDATION_REQUIRED") ||
    err.message.includes("invalid_grant")
  );
}

/** 提取可用 AI 积分文案 */
export function formatAccountCredits(account: AntigravityAccountView): string | null {
  const credits = account.quota?.credits ?? [];
  if (credits.length === 0) return null;
  const aiCredit = credits.find((c) => c.creditType.toUpperCase().includes("AI")) ?? credits[0];
  const amount = Number(aiCredit?.creditAmount ?? "");
  if (!Number.isFinite(amount)) return aiCredit?.creditAmount ?? null;
  return new Intl.NumberFormat("zh-CN").format(amount);
}

/** Token 凭据状态（对齐 Codex 卡片的 Token 提示） */
export function formatTokenHealth(
  account: AntigravityAccountView,
  nowMs: number = Date.now(),
): { label: string; expired: boolean } {
  if (!account.hasRefreshToken) {
    return { label: "缺少凭据", expired: true };
  }
  if (isAccountNeedsReauth(account)) {
    return { label: "需重登", expired: true };
  }
  const expMs = account.tokenExpiryTimestamp * 1000;
  if (!Number.isFinite(expMs) || expMs <= 0) {
    return { label: "正常", expired: false };
  }
  const diffMin = Math.floor((expMs - nowMs) / 60_000);
  if (diffMin <= 0) {
    return { label: "待自动续期", expired: false };
  }
  if (diffMin < 60) {
    return { label: `正常（${diffMin}分钟后续期）`, expired: false };
  }
  return { label: "正常", expired: false };
}

/** 计算账号核心配额池展示项（与 Cockpit Tools 算法一致） */
export function getQuotaPoolItems(account: AntigravityAccountView): QuotaDisplayItem[] {
  const models = account.quota?.models ?? [];
  if (models.length === 0) return [];
  const tier = getSubscriptionTier(account.quota);
  const isFree = tier === "FREE";
  const stale = account.quota?.quotaSummaryStale || undefined;
  const legacyModels = !stale && account.quota?.quotaSummaryUpdatedAt == null ? models : [];
  const result: QuotaDisplayItem[] = [];

  const isSharedGemini = (rawName: string) => {
    const name = rawName.toLowerCase();
    return name.includes("gemini") && !name.includes("argon") && !name.includes("carbon");
  };

  let claude5h: AntigravityModelQuota | undefined;
  let claudeWeekly: AntigravityModelQuota | undefined;
  let gemini5h: AntigravityModelQuota | undefined;
  let geminiWeekly: AntigravityModelQuota | undefined;
  const carbonWeekly = models.find(
    ({ name }) => name === "carbon:weekly" || name === "gemini-carbon-wtu-weekly",
  );

  if (isFree) {
    claudeWeekly =
      models.find((m) => m.name === "3p-weekly" || m.name === "claude:weekly") ||
      legacyModels.find((m) => m.name.toLowerCase().includes("claude"));
    geminiWeekly =
      models.find((m) => m.name === "gemini-weekly" || m.name === "gemini:weekly") ||
      legacyModels.find((m) => isSharedGemini(m.name));
  } else {
    claude5h =
      models.find((m) => m.name === "3p-5h" || m.name === "claude:5h") ||
      legacyModels.find((m) => {
        const name = m.name.toLowerCase();
        return name.includes("claude") && (name.includes("high") || !name.includes("low"));
      }) ||
      legacyModels.find((m) => m.name.toLowerCase().includes("claude"));

    claudeWeekly =
      models.find((m) => m.name === "3p-weekly" || m.name === "claude:weekly") ||
      legacyModels.find((m) => {
        const name = m.name.toLowerCase();
        return name.includes("claude") && name.includes("low");
      });

    gemini5h =
      models.find((m) => m.name === "gemini-5h" || m.name === "gemini:5h") ||
      legacyModels.find((m) => {
        const name = m.name.toLowerCase();
        return isSharedGemini(name) && name.includes("pro") && name.includes("high");
      }) ||
      legacyModels.find((m) => isSharedGemini(m.name) && m.name.toLowerCase().includes("high")) ||
      legacyModels.find((m) => isSharedGemini(m.name) && m.name.toLowerCase().includes("flash")) ||
      legacyModels.find((m) => isSharedGemini(m.name) && !m.name.toLowerCase().includes("low")) ||
      legacyModels.find((m) => isSharedGemini(m.name));

    geminiWeekly =
      models.find((m) => m.name === "gemini-weekly" || m.name === "gemini:weekly") ||
      legacyModels.find((m) => {
        const name = m.name.toLowerCase();
        return isSharedGemini(name) && name.includes("pro") && name.includes("low");
      }) ||
      legacyModels.find((m) => isSharedGemini(m.name) && m.name.toLowerCase().includes("low"));
  }

  const claudeWeeklyResetAt = Date.parse(claudeWeekly?.resetTime ?? "");
  const claude5hBlocked =
    !isFree &&
    !stale &&
    claudeWeekly?.summaryExhausted === true &&
    (Number.isNaN(claudeWeeklyResetAt) || claudeWeeklyResetAt > Date.now());

  if (gemini5h) {
    result.push({
      key: "gemini:5h",
      label: "Gemini 5小时窗口",
      shortLabel: "Gemini 5小时",
      percentage: gemini5h.percentage,
      resetTime: gemini5h.resetTime,
      stale,
    });
  }
  if (geminiWeekly) {
    result.push({
      key: "gemini:weekly",
      label: "Gemini 周窗口",
      shortLabel: "Gemini 周",
      percentage: geminiWeekly.percentage,
      resetTime: geminiWeekly.resetTime,
      stale,
    });
  }
  if (claude5h || claude5hBlocked) {
    result.push({
      key: "claude:5h",
      label: "Claude 5小时窗口",
      shortLabel: "Claude 5小时",
      percentage: claude5h?.percentage ?? 0,
      resetTime: claude5h?.resetTime ?? "",
      stale,
      blockedByWeekly: claude5hBlocked,
    });
  }
  if (claudeWeekly) {
    result.push({
      key: "claude:weekly",
      label: "Claude 周窗口",
      shortLabel: "Claude 周",
      percentage: claudeWeekly.percentage,
      resetTime: claudeWeekly.resetTime,
      stale,
    });
  }
  if (carbonWeekly) {
    result.push({
      key: "carbon:weekly",
      label: "Gemini 4 Carbon 周",
      shortLabel: "Carbon 周",
      percentage: carbonWeekly.percentage,
      resetTime: carbonWeekly.resetTime,
      stale,
    });
  }

  return result;
}

/** 获取单模型级别配额明细（自动规范化名称、合并重复别名并排序） */
export function getModelQuotaItems(account: AntigravityAccountView): QuotaDisplayItem[] {
  const models = account.quota?.models ?? [];
  const dedup = new Map<string, { rank: number; item: QuotaDisplayItem }>();

  for (const model of models) {
    if (
      QUOTA_WINDOW_IDS.has(model.name) ||
      (model.name.startsWith("gemini-argon-") && /-(weekly|5h)$/.test(model.name))
    ) {
      continue;
    }

    const canonical =
      CANONICAL_BY_ALIAS.get(normalizeKey(model.name)) ||
      CANONICAL_BY_ALIAS.get(normalizeKey(model.displayName));
    const label = (model.displayName || canonical?.displayName || model.name).trim();
    // 使用规范 ID 或归一化显示名去重，防止后端多个 placeholder 映射到同一个展示名导致列表重复
    const dedupKey = canonical?.id || normalizeKey(label) || model.name;
    const rank = canonical ? (CANONICAL_RANK.get(canonical.id) ?? 9999) : 9999;

    const existing = dedup.get(dedupKey);
    if (!existing) {
      dedup.set(dedupKey, {
        rank,
        item: {
          key: dedupKey,
          rawIds: [model.name],
          label,
          shortLabel: label,
          percentage: model.percentage,
          resetTime: model.resetTime,
        },
      });
    } else {
      existing.item.rawIds = [...(existing.item.rawIds ?? []), model.name];
      // 合并别名时优先保留更保守（较低）的剩余额度，以及非空的重置时间
      if (model.percentage < existing.item.percentage) {
        existing.item.percentage = model.percentage;
      }
      if (!existing.item.resetTime && model.resetTime) {
        existing.item.resetTime = model.resetTime;
      }
    }
  }

  return [...dedup.values()]
    .sort((a, b) => a.rank - b.rank || a.item.label.localeCompare(b.item.label))
    .map((entry) => entry.item);
}

/** 将去重后的单模型按家族自动分组（Claude / Gemini / 其他） */
export function getGroupedModelQuotaItems(account: AntigravityAccountView): ModelQuotaGroup[] {
  const items = getModelQuotaItems(account);
  const gemini: QuotaDisplayItem[] = [];
  const claude: QuotaDisplayItem[] = [];
  const others: QuotaDisplayItem[] = [];

  for (const item of items) {
    const lower = item.label.toLowerCase();
    if (lower.includes("claude")) {
      claude.push(item);
    } else if (lower.includes("gemini")) {
      gemini.push(item);
    } else {
      others.push(item);
    }
  }

  const groups: ModelQuotaGroup[] = [];
  if (gemini.length > 0) groups.push({ id: "gemini", title: "Gemini 系列", items: gemini });
  if (claude.length > 0) groups.push({ id: "claude", title: "Claude 系列", items: claude });
  if (others.length > 0) groups.push({ id: "other", title: "其他模型", items: others });
  return groups;
}

/** 计算账号综合健康百分比（用于排序和自动选择最佳账号） */
export function getOverallQuotaScore(account: AntigravityAccountView): number {
  if (account.disabled || account.quota?.isForbidden || isAccountNeedsReauth(account)) {
    return -2;
  }
  const pools = getQuotaPoolItems(account);
  if (pools.length === 0) return -1;
  const sum = pools.reduce((acc, item) => acc + (item.blockedByWeekly ? 0 : item.percentage), 0);
  return Math.round(sum / pools.length);
}

/** 百分比色阶（可接入用户配置的低配额预警阈值） */
export function getQuotaTone(
  percentage: number,
  blockedByWeekly?: boolean,
  lowThreshold = 20,
): QuotaTone {
  if (blockedByWeekly) return "low";
  if (percentage <= lowThreshold) return "low";
  if (percentage < 60) return "medium";
  return "high";
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

/** 格式化倒计时（不含后缀，如 `3时27分`、`6天16时20分`、`6天0时15分`、`不足1分钟`） */
export function formatResetCountdown(resetTime: string, nowMs: number = Date.now()): string {
  if (!resetTime) return "";
  const ts = Date.parse(resetTime);
  if (Number.isNaN(ts)) return "";
  const diffMs = ts - nowMs;
  if (diffMs <= 0) return "已到重置点";
  return formatChineseDuration(diffMs / 1000);
}

/** 格式化绝对重置时间（MM/DD HH:mm） */
export function formatResetAbsolute(resetTime: string): string {
  if (!resetTime) return "";
  const date = new Date(resetTime);
  if (Number.isNaN(date.getTime())) return "";
  return `${pad2(date.getMonth() + 1)}/${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

/** 格式化完整年月日时分秒 */
export function formatDateTimeFull(value: string | number): string {
  const date = typeof value === "number" ? new Date(value * 1000) : new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

/**
 * 同时生成「详细具体时间 + 实时倒计时」展示结构
 *
 * 例如：`今天 23:40 · 1时2分后`、`11/27 02:04 · 3时27分后`、`12/03 15:04 · 6天16时20分后`、`12/03 15:04 · 6天0时15分后`
 */
export function formatResetDetailed(
  resetTime: string,
  nowMs: number = Date.now(),
  percentage?: number,
  blockedByWeekly?: boolean,
): DetailedResetDisplay {
  if (blockedByWeekly) {
    return {
      combined: "周配额耗尽 · 暂不可用",
      absolute: "",
      fullDateTime: "",
      countdown: "",
      waitingActivation: false,
    };
  }
  if (!resetTime) {
    if (percentage != null && percentage >= 100) {
      return {
        combined: "满额 · 使用后开始计时",
        absolute: "",
        fullDateTime: "当前窗口满额，产生请求后才会启动重置倒计时",
        countdown: "",
        waitingActivation: true,
      };
    }
    return {
      combined: "重置时间未知",
      absolute: "",
      fullDateTime: "",
      countdown: "",
      waitingActivation: false,
    };
  }

  const ts = Date.parse(resetTime);
  if (Number.isNaN(ts)) {
    return {
      combined: resetTime,
      absolute: resetTime,
      fullDateTime: resetTime,
      countdown: "",
      waitingActivation: false,
    };
  }

  const resetDate = new Date(ts);
  const nowDate = new Date(nowMs);
  const sameDay =
    resetDate.getFullYear() === nowDate.getFullYear() &&
    resetDate.getMonth() === nowDate.getMonth() &&
    resetDate.getDate() === nowDate.getDate();

  const timeHm = `${pad2(resetDate.getHours())}:${pad2(resetDate.getMinutes())}`;
  const absolute = sameDay
    ? `今天 ${timeHm}`
    : `${pad2(resetDate.getMonth() + 1)}/${pad2(resetDate.getDate())} ${timeHm}`;
  const fullDateTime = formatDateTimeFull(resetTime);

  const diffMs = ts - nowMs;
  if (diffMs <= 0) {
    return {
      combined: `${absolute} · 已到重置点`,
      absolute,
      fullDateTime,
      countdown: "已到重置点",
      waitingActivation: false,
    };
  }

  const rawCountdown = formatResetCountdown(resetTime, nowMs);
  const countdown = rawCountdown === "不足1分钟" ? "1分钟内" : `${rawCountdown}后`;
  return {
    combined: `${absolute} · ${countdown}`,
    absolute,
    fullDateTime,
    countdown,
    waitingActivation: false,
  };
}

/** 简写 Unix 秒级时间戳（当天显示 HH:mm，跨天显示 M/D），与 Codex 账号卡探测时间对齐 */
export function formatUnixSecondsShort(
  ts: number | null | undefined,
  nowMs: number = Date.now(),
): string {
  if (!ts || ts <= 0) return "";
  const date = new Date(ts * 1000);
  if (Number.isNaN(date.getTime())) return "";
  const nowDate = new Date(nowMs);
  const sameDay =
    date.getFullYear() === nowDate.getFullYear() &&
    date.getMonth() === nowDate.getMonth() &&
    date.getDate() === nowDate.getDate();
  return sameDay
    ? `${pad2(date.getHours())}:${pad2(date.getMinutes())}`
    : `${date.getMonth() + 1}/${date.getDate()}`;
}

/** 格式化 Unix 秒级时间戳为「具体时刻 · 相对时间」（如 `22:28 · 7分钟前`） */
export function formatUnixSecondsDetailed(
  ts: number | null | undefined,
  nowMs: number = Date.now(),
): string {
  if (!ts || ts <= 0) return "从未";
  const date = new Date(ts * 1000);
  if (Number.isNaN(date.getTime())) return "从未";
  const nowDate = new Date(nowMs);
  const sameDay =
    date.getFullYear() === nowDate.getFullYear() &&
    date.getMonth() === nowDate.getMonth() &&
    date.getDate() === nowDate.getDate();
  const abs = sameDay
    ? `${pad2(date.getHours())}:${pad2(date.getMinutes())}`
    : `${pad2(date.getMonth() + 1)}/${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;

  const diffSec = Math.floor((nowMs - date.getTime()) / 1000);
  if (diffSec < 60 && diffSec >= 0) return `${abs} · 刚刚`;
  if (diffSec < 3600 && diffSec >= 0) return `${abs} · ${Math.floor(diffSec / 60)}分钟前`;
  if (diffSec < 86400 && diffSec >= 0) return `${abs} · ${Math.floor(diffSec / 3600)}小时前`;
  return abs;
}

/** 格式化下一次自动刷新计划时间（具体时间 + 倒计时） */
export function formatNextAutoRefresh(
  nextTsSec: number | null | undefined,
  nowMs: number = Date.now(),
): string {
  if (!nextTsSec || nextTsSec <= 0) return "";
  const iso = new Date(nextTsSec * 1000).toISOString();
  const detail = formatResetDetailed(iso, nowMs);
  return detail.combined;
}

/** 兼容旧调用的相对时间格式化 */
export function formatUnixSeconds(ts: number | null | undefined): string {
  return formatUnixSecondsDetailed(ts);
}

/** 邮箱隐私脱敏 */
export function maskEmail(email: string): string {
  const parts = email.split("@");
  if (parts.length !== 2) return email;
  const [user, domain] = parts;
  if (user.length <= 2) return `${user[0] ?? "*"}***@${domain}`;
  return `${user.slice(0, 2)}***${user.slice(-1)}@${domain}`;
}

/** 紧凑 Token 格式化（K / M / B） */
export function formatCompactTokens(value: number | null | undefined): string {
  const n = Number(value ?? 0);
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(n >= 10_000_000_000 ? 1 : 2)}B`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 100_000_000 ? 1 : 2)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 100_000 ? 0 : 1)}K`;
  return String(Math.round(n));
}

/** 精确千分位整数 */
export function formatFullNumber(value: number | null | undefined): string {
  const n = Number(value ?? 0);
  if (!Number.isFinite(n)) return "0";
  return new Intl.NumberFormat("zh-CN").format(Math.round(n));
}

/** USD 费用格式化 */
export function formatUsd(value: number | null | undefined): string {
  const n = Number(value ?? 0);
  if (!Number.isFinite(n) || n <= 0) return "$0.00";
  if (n < 0.01) return `$${n.toFixed(4)}`;
  if (n < 10) return `$${n.toFixed(2)}`;
  return `$${new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(n)}`;
}

/** 百分比格式化 */
export function formatPercent(value: number | null | undefined, digits = 1): string {
  const n = Number(value ?? 0);
  if (!Number.isFinite(n)) return "0%";
  return `${n.toFixed(digits)}%`;
}

/** ISO 字符串简短日期时间 */
export function formatIsoShort(iso: string | null | undefined): string {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return `${pad2(date.getMonth() + 1)}/${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

/** ISO 字符串含时分秒 */
export function formatIsoTime(iso: string | null | undefined): string {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

/** 会话类型中文标签 */
export function conversationKindLabel(kind: ConversationKind): string {
  switch (kind) {
    case "main":
      return "主会话";
    case "swarm":
      return "Swarm";
    case "subagent":
      return "子代理";
  }
}

/** 数据来源中文标签 */
export function dataSourceLabel(source: DataSourceKind): string {
  switch (source) {
    case "sqlite_db":
      return "SQLite DB";
    case "rpc_cache":
      return "RPC 缓存";
    case "transcript_jsonl":
      return "Transcript";
    case "summary_only":
      return "仅摘要";
  }
}

/** 安全转义 HTML（用于 ECharts tooltip formatter，防止外部模型名/日期注入） */
export function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

/** 从错误对象提取清晰中文错误文案 */
export function extractErrorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object" && "message" in err) {
    return String((err as { message: unknown }).message);
  }
  return String(err ?? "操作失败");
}
