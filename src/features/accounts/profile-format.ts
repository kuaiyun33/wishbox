import type { AuthSummary, DetectedLimit, AccountProfileView } from "../../types/accounts";
import { formatChineseDuration } from "../shared/duration-format.ts";
/** 账号状态与额度文案 */
export const labels = {
  authInvalid: "认证失效",
  available: "可用",
  cooling: "冷却",
  disabled: "禁用",
  expired: "已过期",
  fiveHours: "5小时",
  keepaliveFailed: "保活失败",
  keptAlive: "已保活",
  noParsedQuota: "暂无可解析额度数据",
  normal: "正常",
  oneWeek: "1周",
  pendingPlan: "待探测",
  probeFailed: "探测失败",
  reloginRequired: "需重登",
  reloginRequiredHint: "登录凭证已失效，请重新授权该账号",
  remaining: "剩余",
  resetExpiresAt: "重置到期",
  resetExpiryUnknown: "暂无重置到期信息",
  tokenInvalidatedHint: "认证已失效，需要重新登录该账号",
  unlimited: "不限",
  usageResets: "可用重置",
  used: "已用",
  validityExpired: "已过期",
};
type I18n = typeof labels;
const messages = { "zh-CN": labels };



/**
 * 格式化已用量与上限
 *
 * @param used 已使用额度，可为空
 * @param limit 额度上限，可为空
 * @param t 当前界面的状态与额度文案
 * @returns 用量与上限文案
 */
export function formatUsage(used?: number | null, limit?: number | null, t: I18n = messages["zh-CN"]) {
  const shownUsed = used ?? 0;
  const shownLimit = limit && limit > 0 ? String(limit) : t.unlimited;
  return `${shownUsed}/${shownLimit}`;
}

/**
 * 格式化单个额度窗口的摘要
 *
 * @param item 远端返回的单个额度窗口
 * @param t 当前界面的状态与额度文案
 * @returns 包含剩余额度与重置时间的摘要
 */
export function formatLimitChip(item: DetectedLimit, t: I18n = labels) {
  const label = localizedLimitLabel(item.label || item.window, t);
  if (item.remainingPercent != null) {
    return `${label}: ${t.remaining} ${item.remainingPercent}%${item.resetAt ? ` ${formatReset(item.resetAt)}` : ""}`;
  }
  if (item.usedPercent != null) {
    return `${label}: ${t.used} ${item.usedPercent}%${item.resetAt ? ` ${formatReset(item.resetAt)}` : ""}`;
  }
  return `${label}: ${formatUsage(item.used, item.limit, t)}`;
}

/**
 * 按上游的多种额度字段推导剩余百分比
 *
 * @param item 远端返回的单个额度窗口
 * @returns 截断至 0–100 的百分比，未知时为空
 */
export function limitRemainingPercent(item: DetectedLimit) {
  if (item.remainingPercent != null) return Math.max(0, Math.min(100, item.remainingPercent));
  if (item.usedPercent != null) return Math.max(0, Math.min(100, 100 - item.usedPercent));
  if (item.remaining != null && item.limit && item.limit > 0) {
    return Math.max(0, Math.min(100, Math.round((item.remaining / item.limit) * 100)));
  }
  if (item.used != null && item.limit && item.limit > 0) {
    return Math.max(0, Math.min(100, Math.round(((item.limit - item.used) / item.limit) * 100)));
  }
  return undefined;
}

/**
 * 生成账号套餐标签
 *
 * @param profile 账号摘要、用量和规则
 * @param t 当前界面的状态与额度文案
 * @returns 大写套餐名称或待探测文案
 */
export function planBadge(profile: AccountProfileView, t: I18n = labels) {
  const plan = profile.summary.plan?.trim();
  return plan ? plan.toUpperCase().replace(/_/g, " ") : t.pendingPlan;
}

export type PlanBadgeColor = "deepPurple" | "orange" | "cyan" | "purple" | "blue" | "neutral";

/**
 * 判断套餐字段是否代表非会员的 API Key 供应商标识
 *
 * @param planName 套餐原始名称，可为空
 * @returns 是否为 API Key 标识
 */
export function isApiKeyPlan(planName?: string | null): boolean {
  const normalized = planName?.trim().toLowerCase() ?? "";
  return normalized === "api_key" || normalized === "api key";
}

/**
 * 根据会员套餐名称返回对应的标签状态色
 *
 * @param planName 套餐原始名称，可为空
 * @returns VueUI Tag 语义色名
 */
export function planNameBadgeColor(planName?: string | null): PlanBadgeColor {
  const plan = planName?.trim().toLowerCase() ?? "";
  if (plan.includes("enterprise")) return "deepPurple";
  if (plan.includes("pro")) return "orange";
  if (plan.includes("team") || plan.includes("business")) return "cyan";
  if (plan.includes("plus")) return "purple";
  if (plan.includes("edu") || plan.includes("go")) return "blue";
  if (plan.includes("free")) return "neutral";
  return "neutral";
}

/**
 * 根据会员套餐类型返回对应的标签状态色
 *
 * @param profile 账号摘要、用量和规则
 * @returns VueUI Tag 语义色名
 */
export function planBadgeColor(profile: AccountProfileView): PlanBadgeColor {
  return planNameBadgeColor(profile.summary.plan);
}

/** 订阅有效期视觉状态：正常 / 3天内临期 / 已过期 / 未知 */
export type SubscriptionValidityTone = "ok" | "warning" | "expired" | "unknown";

/** 订阅临期预警阈值（3 天） */
const SUBSCRIPTION_WARNING_SECONDS = 3 * 86400;

/**
 * 计算订阅剩余秒数、过期状态与语义色阶
 *
 * @param profile 账号摘要、用量和规则
 * @param nowMs 当前毫秒时间戳，默认取系统当前时间
 * @returns 有效的到期时间、剩余秒数、过期标记与展示色阶
 */
export function subscriptionExpiryState(profile: AccountProfileView, nowMs: number = Date.now()) {
  const expiresAt = profile.summary.subscriptionActiveUntil
    ? Math.floor(new Date(profile.summary.subscriptionActiveUntil).getTime() / 1000)
    : undefined;
  const validExpiresAt = expiresAt != null && Number.isFinite(expiresAt) ? expiresAt : undefined;
  const remainingSeconds = validExpiresAt == null ? undefined : validExpiresAt - Math.floor(nowMs / 1000);
  const expired = remainingSeconds != null && remainingSeconds <= 0;
  const tone: SubscriptionValidityTone =
    remainingSeconds == null
      ? "unknown"
      : expired
        ? "expired"
        : remainingSeconds <= SUBSCRIPTION_WARNING_SECONDS
          ? "warning"
          : "ok";
  return { expiresAt: validExpiresAt, remainingSeconds, expired, tone };
}

/**
 * 将订阅剩余时间展示为中文天、时、分（仅省略高位为 0 的单位）
 *
 * @param profile 账号摘要、用量和规则
 * @param t 当前界面的状态与额度文案
 * @param nowMs 当前毫秒时间戳，默认取系统当前时间
 * @returns 订阅有效期文案
 */
export function formatSubscriptionValidity(
  profile: AccountProfileView,
  t: I18n = labels,
  nowMs: number = Date.now(),
) {
  const { remainingSeconds, expired } = subscriptionExpiryState(profile, nowMs);
  if (remainingSeconds == null) return "-";
  if (expired) return t.validityExpired;
  return formatChineseDuration(remainingSeconds);
}

/**
 * 格式化可用额度重置次数的有效期
 *
 * @param profile 账号摘要、用量和规则
 * @param t 当前界面的状态与额度文案
 * @returns 重置次数的到期提示
 */
export function formatResetExpiry(profile: AccountProfileView, t: I18n = labels) {
  const expiresAt = profile.usage.availableResetExpiresAt;
  if (!expiresAt) return t.resetExpiryUnknown;
  return `${t.resetExpiresAt}: ${formatReset(expiresAt)}`;
}

/**
 * 汇总前两个额度窗口与可用重置次数
 *
 * @param profile 账号摘要、用量和规则
 * @param t 当前界面的状态与额度文案
 * @returns 列表和搜索使用的额度摘要
 */
export function quotaSummary(profile: AccountProfileView, t: I18n = labels) {
  const items = profile.usage.detectedLimits || [];
  if (items.length > 0) {
    const limits = items
      .slice(0, 2)
      .map((item) => {
        const label = localizedLimitLabel(item.label || item.window, t);
        if (item.remainingPercent != null) return `${label} ${item.remainingPercent}%`;
        if (item.usedPercent != null) return `${label} ${t.used}${item.usedPercent}%`;
        return `${label} ${formatUsage(item.used, item.limit, t)}`;
      })
      .join(" / ");
    if (profile.usage.availableResetCount == null) return limits;
    const resets = `${t.usageResets} ${profile.usage.availableResetCount}`;
    return profile.usage.availableResetCount > 0
      ? `${limits} · ${resets} · ${formatResetExpiry(profile, t)}`
      : `${limits} · ${resets}`;
  }
  if (profile.usage.detectedSummary) return localizeDetectedText(profile.usage.detectedSummary.replace(/^unparsed:\s*/, ""), t).slice(0, 36);
  return `${formatUsage(profile.usage.hourlyUsed, profile.quotaRule.hourlyLimit, t)} / ${formatUsage(profile.usage.dailyUsed, profile.quotaRule.dailyLimit, t)}`;
}

/**
 * 判断迁移包路径是否属于会话或历史数据
 *
 * @param path 迁移包中的相对路径
 * @returns 是否需要按会话恢复选项处理
 */
export function isConversationFile(path: string) {
  const first = path.split("/")[0];
  return [
    "sessions",
    "session_index.jsonl",
    "logs_2.sqlite",
    "logs_2.sqlite-shm",
    "logs_2.sqlite-wal",
    "state_5.sqlite",
    "state_5.sqlite-shm",
    "state_5.sqlite-wal"
  ].includes(first);
}

/**
 * 把表单文本转换为正数限额
 *
 * @param value 待转换的数值或日期
 * @returns 正数，留空或无效时为空
 */
export function parseOptionalNumber(value: string) {
  if (value === "") return undefined;
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : undefined;
}

/**
 * 将非正数限额转换为空值
 *
 * @param value 待转换的数值或日期
 * @returns 有效正数或空值
 */
export function normalizeNumber(value?: number | null) {
  return value && value > 0 ? value : undefined;
}

/**
 * 判断账号是否仍在冷却期
 *
 * @param profile 账号摘要、用量和规则
 * @returns 冷却截止时间是否晚于当前时间
 */
export function isCooling(profile: AccountProfileView) {
  if (!profile.cooldownUntil) return false;
  return new Date(profile.cooldownUntil).getTime() > Date.now();
}

/**
 * 按禁用、冷却、重登和探测失败的顺序显示账号状态
 *
 * @param profile 账号摘要、用量和规则
 * @param t 当前界面的状态与额度文案
 * @returns 账号状态文案
 */
export function accountState(profile: AccountProfileView, t: I18n = labels) {
  if (!profile.enabled) return t.disabled;
  if (isCooling(profile)) return t.cooling;
  if (profileNeedsReauthorization(profile)) return t.reloginRequired;
  if (profile.usage.lastError) return t.probeFailed;
  return t.available;
}

function refreshErrorRequiresRelogin(error: string) {
  const normalized = error.toLowerCase();
  return normalized.includes("refresh_token_invalidated")
    || normalized.includes("token_invalidated")
    || normalized.includes("refresh_token_reused")
    || normalized.includes("invalid_grant")
    || normalized.includes("invalid_refresh_token")
    || normalized.includes("invalid refresh token");
}

/**
 * 根据凭据有效期和最近保活结果显示 Token 状态
 *
 * @param profile 账号摘要、用量和规则
 * @param t 当前界面的状态与额度文案
 * @returns Token 状态文案
 */
export function tokenState(profile: AccountProfileView, t: I18n = labels) {
  const error = profile.usage.lastTokenRefreshError || profile.usage.lastError || "";
  const accessTokenExpired = !!profile.summary.accessTokenExp && profile.summary.accessTokenExp * 1000 <= Date.now();
  const accessTokenValid = !!profile.summary.accessTokenExp && !accessTokenExpired;
  if (
    profile.usage.lastTokenRefreshStatus === "relogin_required" ||
    refreshErrorRequiresRelogin(error)
  ) return t.reloginRequired;
  if (error.includes("token_invalidated")) return t.authInvalid;
  if (profile.usage.lastTokenRefreshStatus === "ok") return t.keptAlive;
  if (accessTokenExpired) return t.expired;
  if (profile.usage.lastTokenRefreshStatus === "error" && !accessTokenValid) return t.keepaliveFailed;
  return t.normal;
}

/**
 * 识别无法继续刷新的凭据或认证失败
 *
 * @param profile 账号摘要、用量和规则
 * @returns 是否需要用户重新授权
 */
export function profileNeedsReauthorization(profile: AccountProfileView) {
  if (profile.apiConfig) return false;
  const error = profile.usage.lastTokenRefreshError || profile.usage.lastError || "";
  const normalizedError = error.toLowerCase();
  const accessTokenExpired = !!profile.summary.accessTokenExp && profile.summary.accessTokenExp * 1000 <= Date.now();
  return (
    profile.usage.lastTokenRefreshStatus === "relogin_required" ||
    (profile.usage.lastTokenRefreshStatus === "error" && accessTokenExpired) ||
    refreshErrorRequiresRelogin(error) ||
    profile.usage.lastProbeStatus === "401" ||
    /\b401\b|unauthorized|authentication required/.test(normalizedError)
  );
}

/**
 * 选择账号最近的额度或凭据错误
 *
 * @param profile 账号摘要、用量和规则
 * @returns 错误内容，成功时为空字符串
 */
export function profileUsageError(profile: AccountProfileView) {
  const error = profile.usage.lastError || profile.usage.lastTokenRefreshError;
  if (error) return error;
  if (profile.usage.lastProbeStatus && /^[45]\d\d$/.test(profile.usage.lastProbeStatus)) {
    return `HTTP ${profile.usage.lastProbeStatus}`;
  }
  return "";
}

/**
 * 判断账号是否处于认证失效、探测报错、Token 异常或订阅过期等异常状态
 *
 * @param profile 账号摘要、用量和规则
 * @param nowMs 当前毫秒时间戳，默认取系统当前时间
 * @returns 是否应以柔和浅错误底色高亮该账号卡片
 */
export function isProfileAbnormal(profile: AccountProfileView, nowMs: number = Date.now()): boolean {
  if (profileUsageError(profile)) return true;
  if (profileNeedsReauthorization(profile)) return true;
  const state = accountState(profile);
  if (state === labels.reloginRequired || state === labels.probeFailed) return true;
  const token = tokenState(profile);
  if (
    token === labels.reloginRequired ||
    token === labels.authInvalid ||
    token === labels.keepaliveFailed ||
    token === labels.expired
  ) {
    return true;
  }
  if (!profile.apiConfig && subscriptionExpiryState(profile, nowMs).expired) {
    return true;
  }
  return false;
}

/**
 * 按账号 ID、用户 ID 或邮箱匹配界面中的当前身份
 *
 * @param left 保存的账号身份摘要
 * @param right 当前登录身份摘要
 * @returns 两个摘要是否属于相同身份
 */
export function authSummariesMatch(left: AuthSummary, right: AuthSummary) {
  if (left.accountId && right.accountId && left.accountId === right.accountId) return true;
  if (left.userId && right.userId && left.userId === right.userId) return true;
  if (left.email && right.email && left.email.toLowerCase() === right.email.toLowerCase()) return true;
  return false;
}

/**
 * 将额度探测结果转换为可读提示
 *
 * @param profile 账号摘要、用量和规则
 * @param t 当前界面的状态与额度文案
 * @returns 额度或认证错误的摘要
 */
export function friendlyProbeSummary(profile: AccountProfileView | undefined, t: I18n = labels) {
  if (!profile) return t.noParsedQuota;
  if (profile.usage.detectedLimits?.length) {
    return profile.usage.detectedLimits.slice(0, 2).map((item) => formatLimitChip(item, t)).join("; ");
  }
  const summary = localizeDetectedText(profile.usage.detectedSummary || "", t);
  const error = profile.usage.lastError || profile.usage.lastTokenRefreshError || "";
  if (
    profile.usage.lastTokenRefreshStatus === "relogin_required" ||
    refreshErrorRequiresRelogin(summary) ||
    refreshErrorRequiresRelogin(error)
  ) {
    return t.reloginRequiredHint;
  }
  if (summary.includes("token_invalidated") || error.includes("token_invalidated")) {
    return t.tokenInvalidatedHint;
  }
  return summary || t.noParsedQuota;
}

/**
 * 统一五小时和一周额度窗口的显示名称
 *
 * @param label 额度窗口原始名称
 * @param t 当前界面的状态与额度文案
 * @returns 本地化窗口名或原始名称
 */
export function localizedLimitLabel(label: string | null, t: I18n = labels) {
  const normalized = (label || "").toLowerCase().replace(/\s+/g, "");
  if (normalized.includes("gptreserve") || normalized.includes("gpt-reserve")) {
    return label || "";
  }
  if (
    normalized.includes("5小时") ||
    normalized.includes("5小時") ||
    normalized.includes("5hour") ||
    normalized.includes("5-hour") ||
    normalized === "5h"
  ) {
    return t.fiveHours;
  }
  if (
    normalized.includes("1周") ||
    normalized.includes("1週") ||
    normalized.includes("week") ||
    normalized.includes("7day") ||
    normalized === "1w" ||
    normalized === "7d"
  ) {
    return t.oneWeek;
  }
  const compactDuration = normalized.match(/^(\d+)(d|h|m|w)$/);
  if (compactDuration) {
    const [, amount, unit] = compactDuration;
    const unitMap: Record<string, string> = { d: "天", h: "小时", m: "分钟", w: "周" };
    return `${amount}${unitMap[unit]}`;
  }
  return label || "";
}

/**
 * 统一探测摘要中的时间窗口和额度词汇
 *
 * @param text 远端探测摘要
 * @param t 当前界面的状态与额度文案
 * @returns 本地化后的探测摘要
 */
export function localizeDetectedText(text: string, t: I18n = labels) {
  return text
    .replace(/5小时|5小時|5h/gi, t.fiveHours)
    .replace(/1周|1週|1w/gi, t.oneWeek)
    .replace(/剩余|剩餘|remaining/gi, t.remaining)
    .replace(/已用|used/gi, t.used);
}

/**
 * 按剩余本地限额、优先级与上次使用时间为账号评分
 *
 * @param profile 账号摘要、用量和规则
 * @returns 用于自动选择的分数
 */
export function profileScore(profile: AccountProfileView) {
  const hourlyRemaining = profile.quotaRule.hourlyLimit
    ? profile.quotaRule.hourlyLimit - profile.usage.hourlyUsed
    : 10000;
  const dailyRemaining = profile.quotaRule.dailyLimit
    ? profile.quotaRule.dailyLimit - profile.usage.dailyUsed
    : 10000;
  const lastUsedPenalty = profile.usage.lastUsedAt ? new Date(profile.usage.lastUsedAt).getTime() / 1000000000 : 0;
  return Math.min(hourlyRemaining, dailyRemaining) * 10 + profile.priority - lastUsedPenalty;
}

/**
 * 按本机时间格式显示完整日期
 *
 * @param value 待转换的数值或日期
 * @returns 本地化日期或原始文本
 */
export function formatDate(value?: string | null) {
  if (!value) return "-";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString();
}

/**
 * 简写额度重置或探测时间
 *
 * @param value 待转换的数值或日期
 * @returns 适合列表显示的时间
 */
export function formatReset(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  const now = new Date();
  const sameDay = date.toDateString() === now.toDateString();
  return sameDay
    ? date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : date.toLocaleDateString([], { month: "numeric", day: "numeric" });
}

/**
 * 格式化远端重置时间戳或日期
 *
 * @param value 待转换的数值或日期
 * @returns 重置时间文案
 */
export function formatResetDateTime(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString([], {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}
