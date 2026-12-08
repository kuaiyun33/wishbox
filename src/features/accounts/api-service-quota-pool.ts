import type { AccountProfileView } from "../../types/accounts.ts";
import type {
  AccountHealthState,
  CodexServiceCollection,
  CodexServiceState,
} from "../../types/codexService.ts";
import {
  accountState,
  isCooling,
  labels,
  limitRemainingPercent,
  localizedLimitLabel,
  planBadge,
  planNameBadgeColor,
  profileNeedsReauthorization,
  type PlanBadgeColor,
} from "./profile-format.ts";

/** API 服务运行状态枚举（对齐 cockpit-tools 的三态语义）。 */
export type ApiServiceRuntimeStatus = "disabled" | "running" | "stopped";

/** 地址显示类型：本机或局域网。 */
export type ApiServiceAddressKind = "local" | "lan";

/** 单个套餐下某一时间窗口的聚合配额信息。 */
export interface ApiServiceQuotaPoolWindow {
  key: string;
  label: string;
  /** 同套餐所有成员在该窗口的剩余百分比之和（与 cockpit-tools 额度池累加口径一致）。 */
  totalPercent: number;
  /** 平均剩余百分比。 */
  averagePercent: number;
  /** 贡献该窗口数据的成员数。 */
  accountCount: number;
  /** 窗口排序权重（分钟）。 */
  windowMinutes: number;
}

/** 按套餐聚合的额度池分组项。 */
export interface ApiServiceQuotaPoolPlanItem {
  key: string;
  label: string;
  isApiKey: boolean;
  badgeColor: PlanBadgeColor;
  count: number;
  availableCount: number;
  windows: ApiServiceQuotaPoolWindow[];
  members: Array<{
    accountId: string;
    alias: string;
    email: string;
    available: boolean;
    paused: boolean;
    windows: Array<{ key: string; label: string; percent: number }>;
  }>;
}

/** 账号池聚合额度总览。 */
export interface ApiServiceQuotaPoolSummary {
  totalMembers: number;
  allWindows: ApiServiceQuotaPoolWindow[];
  visiblePlans: ApiServiceQuotaPoolPlanItem[];
}

/** 账号池健康问题分类。 */
export type ApiServiceHealthIssueKind =
  | "missing"
  | "paused"
  | "cooldown"
  | "auth"
  | "quota"
  | "unavailable";

/** 账号池单条异常/冷却/暂停明细。 */
export interface ApiServiceHealthIssue {
  accountId: string;
  displayName: string;
  email: string;
  planLabel: string;
  planColor: PlanBadgeColor;
  isApiKey: boolean;
  kind: ApiServiceHealthIssueKind;
  kindLabel: string;
  detailText: string;
  recoverable: boolean;
  needsReauthorize: boolean;
  paused: boolean;
  cooldownRemainingMs: number;
  consecutiveFailures: number;
  quotas: Array<{ key: string; label: string; percent: number }>;
}

/** 账号池健康状态汇总。 */
export interface ApiServicePoolHealthSummary {
  total: number;
  available: number;
  abnormal: number;
  cooldown: number;
  paused: number;
  missing: number;
  authError: number;
  quotaLimited: number;
  hasIssue: boolean;
  issues: ApiServiceHealthIssue[];
}

const PLAN_PRIORITY: Record<string, number> = {
  ENTERPRISE: 0,
  PRO: 1,
  TEAM: 2,
  BUSINESS: 3,
  PLUS: 4,
  EDU: 5,
  GO: 6,
  FREE: 7,
  CHATGPT: 8,
  API_KEY: 9,
};

/** 判定 API 服务的对外展示运行态：先看启用开关，再看底层监听进程。 */
export function resolveApiServiceRuntimeStatus(
  collection: Pick<CodexServiceCollection, "enabled"> | null | undefined,
  state: Pick<CodexServiceState, "running"> | null | undefined,
): ApiServiceRuntimeStatus {
  if (!collection?.enabled) return "disabled";
  return state?.running ? "running" : "stopped";
}

/** 返回运行态对应的中文文案。 */
export function apiServiceStatusLabel(status: ApiServiceRuntimeStatus): string {
  if (status === "running") return "运行中";
  if (status === "stopped") return "未运行";
  return "已停用";
}

/** 规范化地址类型值。 */
export function normalizeAddressKind(value: string | null | undefined): ApiServiceAddressKind {
  return value === "lan" ? "lan" : "local";
}

/** 根据当前配置与用户选择的地址类型解析展示用 Base URL。 */
export function resolveApiServiceBaseUrl(
  state: Pick<CodexServiceState, "baseUrl" | "lanBaseUrl" | "collection"> | null | undefined,
  kind: ApiServiceAddressKind,
): string {
  if (kind === "lan" && state?.lanBaseUrl) {
    return state.lanBaseUrl;
  }
  if (state?.baseUrl) return state.baseUrl;
  const host = state?.collection?.clientBaseUrlHost ?? "127.0.0.1";
  const port = state?.collection?.port ?? 1455;
  return `http://${host}:${port}/v1`;
}

/** 格式化额度池百分比（累加值可能大于 100%）。 */
export function formatQuotaPoolPercent(value: number): string {
  return `${Math.max(0, Math.round(value))}%`;
}

function normalizeQuotaWindow(rawLabel: string | null | undefined, rawWindow: string | null | undefined): {
  key: string;
  label: string;
  windowMinutes: number;
} {
  const localized = localizedLimitLabel(rawLabel || rawWindow || "");
  const lower = (rawLabel || rawWindow || "").trim().toLowerCase().replace(/\s+/g, "");
  if (
    localized === labels.fiveHours ||
    lower === "5h" ||
    lower.includes("5hour") ||
    lower.includes("5-hour") ||
    lower.includes("5小时")
  ) {
    return { key: "5h", label: "5h", windowMinutes: 5 * 60 };
  }
  if (
    localized === labels.oneWeek ||
    lower === "1w" ||
    lower === "7d" ||
    lower.includes("week") ||
    lower.includes("7day") ||
    lower.includes("1周")
  ) {
    return { key: "weekly", label: "周", windowMinutes: 7 * 24 * 60 };
  }
  const compact = lower.match(/^(\d+)(m|h|d|w)$/);
  if (compact) {
    const amount = Number.parseInt(compact[1], 10);
    const unit = compact[2];
    const mult = unit === "m" ? 1 : unit === "h" ? 60 : unit === "d" ? 24 * 60 : 7 * 24 * 60;
    return {
      key: `${amount}${unit}`,
      label: localized || `${amount}${unit}`,
      windowMinutes: Number.isFinite(amount) ? amount * mult : 24 * 60,
    };
  }
  return {
    key: (localized || rawWindow || "window").toLowerCase(),
    label: localized || rawWindow || "额度",
    windowMinutes: 14 * 24 * 60,
  };
}

function resolveProfilePlanBucket(profile: AccountProfileView): {
  key: string;
  label: string;
  isApiKey: boolean;
  badgeColor: PlanBadgeColor;
} {
  if (profile.apiConfig) {
    return { key: "API_KEY", label: "API 源", isApiKey: true, badgeColor: "cyan" };
  }
  const raw = (profile.summary.plan || "").trim().toUpperCase().replace(/_/g, " ");
  if (!raw) {
    return { key: "CHATGPT", label: "CHATGPT", isApiKey: false, badgeColor: "neutral" };
  }
  const normalizedKey = raw.replace(/\s+/g, "_");
  return {
    key: normalizedKey,
    label: raw,
    isApiKey: false,
    badgeColor: planNameBadgeColor(raw),
  };
}

function extractMemberWindows(
  profile: AccountProfileView,
  health?: AccountHealthState,
): Array<{ key: string; label: string; percent: number; windowMinutes: number }> {
  if (profile.apiConfig) return [];
  const list: Array<{ key: string; label: string; percent: number; windowMinutes: number }> = [];
  const seen = new Set<string>();

  for (const limit of profile.usage.detectedLimits ?? []) {
    const remaining = limitRemainingPercent(limit);
    if (remaining == null) continue;
    const norm = normalizeQuotaWindow(limit.label, limit.window);
    if (seen.has(norm.key)) continue;
    seen.add(norm.key);
    list.push({
      key: norm.key,
      label: norm.label,
      percent: remaining,
      windowMinutes: norm.windowMinutes,
    });
  }

  // 如果账号尚未探测 detectedLimits，但后端健康快照有剩余百分比，作为补充
  if (list.length === 0 && health) {
    if (health.fiveHourRemainingPercent != null) {
      list.push({
        key: "5h",
        label: "5h",
        percent: Math.max(0, Math.min(100, health.fiveHourRemainingPercent)),
        windowMinutes: 5 * 60,
      });
    }
    if (health.weeklyRemainingPercent != null) {
      list.push({
        key: "weekly",
        label: "周",
        percent: Math.max(0, Math.min(100, health.weeklyRemainingPercent)),
        windowMinutes: 7 * 24 * 60,
      });
    }
  }

  return list.sort((a, b) => a.windowMinutes - b.windowMinutes || a.label.localeCompare(b.label));
}

function pushWindowMetric(
  target: ApiServiceQuotaPoolWindow[],
  win: { key: string; label: string; percent: number; windowMinutes: number },
): void {
  let item = target.find((entry) => entry.key === win.key);
  if (!item) {
    item = {
      key: win.key,
      label: win.label,
      totalPercent: 0,
      averagePercent: 0,
      accountCount: 0,
      windowMinutes: win.windowMinutes,
    };
    target.push(item);
  }
  item.totalPercent += win.percent;
  item.accountCount += 1;
  item.averagePercent = item.totalPercent / item.accountCount;
  item.windowMinutes = Math.min(item.windowMinutes, win.windowMinutes);
}

function planSortRank(key: string): number {
  if (key in PLAN_PRIORITY) return PLAN_PRIORITY[key];
  const upper = key.toUpperCase();
  if (upper.includes("ENTERPRISE")) return PLAN_PRIORITY.ENTERPRISE;
  if (upper.includes("PRO")) return PLAN_PRIORITY.PRO;
  if (upper.includes("TEAM")) return PLAN_PRIORITY.TEAM;
  if (upper.includes("BUSINESS")) return PLAN_PRIORITY.BUSINESS;
  if (upper.includes("PLUS")) return PLAN_PRIORITY.PLUS;
  if (upper.includes("EDU")) return PLAN_PRIORITY.EDU;
  if (upper.includes("GO")) return PLAN_PRIORITY.GO;
  if (upper.includes("FREE")) return PLAN_PRIORITY.FREE;
  return 50;
}

/**
 * 按套餐汇总 API 账号池的聚合额度（对标 cockpit-tools `summarizeCodexQuotaPool`）。
 */
export function summarizeApiServiceQuotaPool(
  profiles: readonly AccountProfileView[],
  accountIds: readonly string[],
  healthList: readonly AccountHealthState[] = [],
  pausedAccountIds: readonly string[] = [],
): ApiServiceQuotaPoolSummary {
  const profileMap = new Map(profiles.map((item) => [item.id, item]));
  const healthMap = new Map(healthList.map((item) => [item.accountId, item]));
  const pausedSet = new Set(pausedAccountIds);
  const seen = new Set<string>();
  const allWindows: ApiServiceQuotaPoolWindow[] = [];
  const planMap = new Map<string, ApiServiceQuotaPoolPlanItem>();

  for (const id of accountIds) {
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const profile = profileMap.get(id);
    if (!profile) continue;

    const health = healthMap.get(id);
    const paused = pausedSet.has(id) || Boolean(health?.paused);
    const available = health ? health.available : (profile.enabled && !paused && !isCooling(profile));
    const bucketMeta = resolveProfilePlanBucket(profile);
    let planItem = planMap.get(bucketMeta.key);
    if (!planItem) {
      planItem = {
        key: bucketMeta.key,
        label: bucketMeta.label,
        isApiKey: bucketMeta.isApiKey,
        badgeColor: bucketMeta.badgeColor,
        count: 0,
        availableCount: 0,
        windows: [],
        members: [],
      };
      planMap.set(bucketMeta.key, planItem);
    }

    planItem.count += 1;
    if (available) planItem.availableCount += 1;

    const windows = extractMemberWindows(profile, health);
    for (const win of windows) {
      pushWindowMetric(allWindows, win);
      pushWindowMetric(planItem.windows, win);
    }

    planItem.members.push({
      accountId: profile.id,
      alias: profile.alias,
      email: profile.summary.email || profile.apiConfig?.baseUrl || "",
      available,
      paused,
      windows: windows.map(({ key, label, percent }) => ({ key, label, percent })),
    });
  }

  const sortWindows = (list: ApiServiceQuotaPoolWindow[]) =>
    list.sort((a, b) => a.windowMinutes - b.windowMinutes || a.label.localeCompare(b.label));
  sortWindows(allWindows);

  const visiblePlans = [...planMap.values()]
    .map((plan) => {
      sortWindows(plan.windows);
      return plan;
    })
    .sort((a, b) => planSortRank(a.key) - planSortRank(b.key) || a.label.localeCompare(b.label));

  return {
    totalMembers: seen.size,
    allWindows,
    visiblePlans,
  };
}

/** 格式化冷却/预计重置的剩余中文时长。 */
export function formatCooldownRemaining(ms: number): string {
  const secs = Math.max(1, Math.ceil(ms / 1000));
  if (secs < 60) return `${secs} 秒`;
  const mins = Math.floor(secs / 60);
  const remSecs = secs % 60;
  if (mins < 60) return remSecs > 0 ? `${mins} 分 ${remSecs} 秒` : `${mins} 分钟`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  if (hours < 24) return remMins > 0 ? `${hours} 小时 ${remMins} 分` : `${hours} 小时`;
  const days = Math.floor(hours / 24);
  const remHours = hours % 24;
  return remHours > 0 ? `${days} 天 ${remHours} 小时` : `${days} 天`;
}

function isProfileCoolingAt(profile: AccountProfileView, nowMs: number): boolean {
  if (!profile.cooldownUntil) return false;
  const parsed = Date.parse(profile.cooldownUntil);
  return Number.isFinite(parsed) && parsed > nowMs;
}

function profileCooldownRemainingMs(profile: AccountProfileView, nowMs: number): number {
  if (!profile.cooldownUntil) return 0;
  const parsed = Date.parse(profile.cooldownUntil);
  return Number.isFinite(parsed) && parsed > nowMs ? parsed - nowMs : 0;
}

function resolveCooldownRemainingMs(
  profile: AccountProfileView,
  health: AccountHealthState | undefined,
  nowMs: number,
): number {
  let remaining = profileCooldownRemainingMs(profile, nowMs);
  if (health) {
    if (health.cooldownUntil != null && Number.isFinite(health.cooldownUntil)) {
      remaining = Math.max(remaining, Math.max(0, health.cooldownUntil - nowMs));
    } else if (health.cooldownRemainingMs > 0) {
      remaining = Math.max(remaining, health.cooldownRemainingMs);
    }
  }
  return remaining;
}

function isQuotaCooldownReason(reason: string): boolean {
  return (
    reason === "quota_exhausted" ||
    reason === "hourly_quota_floor" ||
    reason === "weekly_quota_floor"
  );
}

function isRuntimeCoolingReason(reason: string): boolean {
  return reason === "cooling" || reason === "account_cooling";
}

function hasCooldownExpiredByClock(
  health: AccountHealthState | undefined,
  nowMs: number,
): boolean {
  return Boolean(
    health &&
      health.cooldownUntil != null &&
      Number.isFinite(health.cooldownUntil) &&
      health.cooldownUntil <= nowMs,
  );
}

function classifyIssue(
  profile: AccountProfileView | undefined,
  health: AccountHealthState | undefined,
  paused: boolean,
  nowMs: number,
): {
  kind: ApiServiceHealthIssueKind;
  kindLabel: string;
  detailText: string;
  recoverable: boolean;
  needsReauthorize: boolean;
  cooldownRemainingMs: number;
} | null {
  if (!profile) {
    return {
      kind: "missing",
      kindLabel: "账号缺失",
      detailText: "该成员已不在当前账号列表中，建议重新保存成员列表清理无效项。",
      recoverable: false,
      needsReauthorize: false,
      cooldownRemainingMs: 0,
    };
  }

  if (paused || health?.paused || health?.schedulerReason === "paused") {
    return {
      kind: "paused",
      kindLabel: "已暂停",
      detailText: "已手动暂停参与 API 调度，点击「恢复调度」即可重新启用。",
      recoverable: false,
      needsReauthorize: false,
      cooldownRemainingMs: 0,
    };
  }

  // 明确的账号级重登需求优先标为鉴权异常
  if (profileNeedsReauthorization(profile)) {
    return {
      kind: "auth",
      kindLabel: "鉴权异常",
      detailText:
        health?.lastFailureMessage?.trim() ||
        profile.usage.lastTokenRefreshError?.trim() ||
        "OAuth 授权已失效，需要重新授权后继续参与 API 调度。",
      recoverable: false,
      needsReauthorize: !profile.apiConfig,
      cooldownRemainingMs: 0,
    };
  }

  const reason = (health?.schedulerReason ?? "").toLowerCase();
  const failureCat = (health?.lastFailureCategory ?? "").toLowerCase();
  const profileCooling = isProfileCoolingAt(profile, nowMs);
  const cooldownMs = resolveCooldownRemainingMs(profile, health, nowMs);
  const expiredByClock = hasCooldownExpiredByClock(health, nowMs);
  const runtimeAvailable = health ? health.available : profile.enabled;

  // 额度耗尽 / 保留下限等待重置：重置时间一到立即自动解除；活跃期间归入“冷却”而非“异常”（对齐 cockpit-tools）。
  if (isQuotaCooldownReason(reason)) {
    if (expiredByClock && !profileCooling) {
      return null;
    }
    const baseText =
      reason === "hourly_quota_floor"
        ? "触发 5h 额度保留下限"
        : reason === "weekly_quota_floor"
          ? "触发周额度保留下限"
          : "账号额度已耗尽";
    const resetSuffix =
      cooldownMs > 0 ? `，预计 ${formatCooldownRemaining(cooldownMs)} 后自动恢复` : "，等待重置或探测刷新";
    const failNote = health?.lastFailureMessage?.trim();
    return {
      kind: "quota",
      kindLabel: "额度冷却",
      detailText: failNote ? `${baseText}${resetSuffix}（${failNote}）` : `${baseText}${resetSuffix}`,
      recoverable: (health?.consecutiveFailures ?? 0) > 0,
      needsReauthorize: false,
      cooldownRemainingMs: cooldownMs,
    };
  }

  // 运行时失败冷却 / 账号持久化冷却：cooldownUntil <= nowMs 时立即自动解除。
  if (isRuntimeCoolingReason(reason)) {
    if (cooldownMs <= 0 && (expiredByClock || !profileCooling)) {
      return null;
    }
    const failNote = health?.lastFailureMessage?.trim();
    const remainText = cooldownMs > 0 ? `剩余冷却约 ${formatCooldownRemaining(cooldownMs)}` : "当前处于冷却期";
    return {
      kind: "cooldown",
      kindLabel: "冷却中",
      detailText: failNote ? `${remainText}（${failNote}）` : remainText,
      recoverable: true,
      needsReauthorize: false,
      cooldownRemainingMs: cooldownMs,
    };
  }

  if (cooldownMs > 0 || profileCooling) {
    const failNote = health?.lastFailureMessage?.trim();
    const remainText = cooldownMs > 0 ? `剩余冷却约 ${formatCooldownRemaining(cooldownMs)}` : "当前处于冷却期";
    return {
      kind: "cooldown",
      kindLabel: "冷却中",
      detailText: failNote ? `${remainText}（${failNote}）` : remainText,
      recoverable: true,
      needsReauthorize: false,
      cooldownRemainingMs: cooldownMs,
    };
  }

  // 仅当账号当前确实不可用时才依据失败状态归类，避免冷却过期/恢复后因历史 lastFailureStatus 误报为异常。
  if (
    !runtimeAvailable &&
    (reason === "unauthorized" || failureCat.includes("auth") || health?.lastFailureStatus === 401)
  ) {
    return {
      kind: "auth",
      kindLabel: "鉴权异常",
      detailText:
        health?.lastFailureMessage?.trim() ||
        profile.usage.lastTokenRefreshError?.trim() ||
        "OAuth 授权已失效，需要重新授权后继续参与 API 调度。",
      recoverable: false,
      needsReauthorize: !profile.apiConfig,
      cooldownRemainingMs: 0,
    };
  }

  if (!runtimeAvailable && (failureCat.includes("quota") || health?.lastFailureStatus === 429)) {
    return {
      kind: "quota",
      kindLabel: "额度冷却",
      detailText: health?.lastFailureMessage?.trim() || "账号额度已耗尽或受限，等待重置或恢复",
      recoverable: (health?.consecutiveFailures ?? 0) > 0,
      needsReauthorize: false,
      cooldownRemainingMs: 0,
    };
  }

  const isUnavailable =
    health ? !health.available : (!profile.enabled || accountState(profile) !== labels.available);

  if (isUnavailable) {
    const reasonText =
      reason === "disabled" || !profile.enabled
        ? "账号已被禁用，请先在账号编辑中启用。"
        : reason === "free_restricted"
          ? "当前已开启「跳过 Free 账号」，该账号不参与调度。"
          : reason === "subscription_expired"
            ? "账号订阅已过期，无法参与 API 调度。"
            : health?.lastFailureMessage?.trim() ||
              profile.usage.lastError?.trim() ||
              "当前暂不可调度，可尝试恢复或检查账号状态。";
    const recoverable = !["disabled", "free_restricted", "subscription_expired"].includes(reason);
    return {
      kind: "unavailable",
      kindLabel: "暂不可用",
      detailText: reasonText,
      recoverable,
      needsReauthorize: false,
      cooldownRemainingMs: 0,
    };
  }

  return null;
}

/**
 * 汇总 API 账号池健康状态与逐条问题明细（对标 cockpit-tools `summarizeAccountPoolHealth` + `CodexAccountPoolHealthModal`）。
 */
export function summarizeApiServicePoolHealth(
  profiles: readonly AccountProfileView[],
  accountIds: readonly string[],
  healthList: readonly AccountHealthState[] = [],
  pausedAccountIds: readonly string[] = [],
  nowMs: number = Date.now(),
): ApiServicePoolHealthSummary {
  const profileMap = new Map(profiles.map((item) => [item.id, item]));
  const healthMap = new Map(healthList.map((item) => [item.accountId, item]));
  const pausedSet = new Set(pausedAccountIds);
  const uniqueIds = [...new Set(accountIds.filter(Boolean))];

  let available = 0;
  let abnormal = 0;
  let cooldown = 0;
  let paused = 0;
  let missing = 0;
  let authError = 0;
  let quotaLimited = 0;
  const issues: ApiServiceHealthIssue[] = [];

  for (const id of uniqueIds) {
    const profile = profileMap.get(id);
    const health = healthMap.get(id);
    const isPaused = pausedSet.has(id) || Boolean(health?.paused);
    const issue = classifyIssue(profile, health, isPaused, nowMs);

    if (!issue) {
      available += 1;
      continue;
    }

    if (issue.kind === "paused") {
      paused += 1;
    } else if (issue.kind === "cooldown" || issue.kind === "quota") {
      // 对齐 cockpit-tools：运行时冷却与额度耗尽/保留下限等待重置均归入“冷却”，不误计入“异常”。
      cooldown += 1;
      if (issue.kind === "quota") quotaLimited += 1;
    } else {
      abnormal += 1;
      if (issue.kind === "missing") missing += 1;
      if (issue.kind === "auth") authError += 1;
    }

    const bucket = profile ? resolveProfilePlanBucket(profile) : null;
    const windows = profile ? extractMemberWindows(profile, health) : [];
    issues.push({
      accountId: id,
      displayName: profile?.alias || health?.alias || id,
      email: profile?.summary.email || health?.email || profile?.apiConfig?.baseUrl || "",
      planLabel: profile ? (profile.apiConfig ? "API 源" : planBadge(profile)) : "未知",
      planColor: bucket?.badgeColor ?? "neutral",
      isApiKey: Boolean(profile?.apiConfig),
      kind: issue.kind,
      kindLabel: issue.kindLabel,
      detailText: issue.detailText,
      recoverable: issue.recoverable,
      needsReauthorize: issue.needsReauthorize,
      paused: issue.kind === "paused",
      cooldownRemainingMs: issue.cooldownRemainingMs,
      consecutiveFailures: health?.consecutiveFailures ?? 0,
      quotas: windows.map(({ key, label, percent }) => ({ key, label, percent })),
    });
  }

  const total = uniqueIds.length;
  const hasIssue = available < total || abnormal > 0 || cooldown > 0 || paused > 0;

  return {
    total,
    available,
    abnormal,
    cooldown,
    paused,
    missing,
    authError,
    quotaLimited,
    hasIssue,
    issues,
  };
}

/** 使用 POSIX 单引号安全转义 shell 参数（与后端 `shell_single_quote` 一致）。 */
export function shellSingleQuote(raw: string): string {
  return `'${raw.replace(/'/g, "'\\''")}'`;
}

/** 构造前端即时预览用的 Codex CLI 启动命令。 */
export function buildApiServiceCliCommand(options: {
  baseUrl: string;
  apiKey: string;
  workingDir?: string | null;
  customCommand?: string | null;
}): string {
  const dir = (options.workingDir ?? "").trim();
  const dirPrefix = dir ? `cd ${shellSingleQuote(dir)} && ` : "";
  const launch = (options.customCommand ?? "").trim() || "codex";
  return `${dirPrefix}OPENAI_BASE_URL=${shellSingleQuote(options.baseUrl)} OPENAI_API_KEY=${shellSingleQuote(options.apiKey)} CODEX_API_KEY=${shellSingleQuote(options.apiKey)} ${launch}`;
}
