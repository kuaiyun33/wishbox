import assert from "node:assert/strict";
import test from "node:test";
import type { AccountProfileView } from "../src/types/accounts.ts";
import type { AccountHealthState } from "../src/types/codexService.ts";
import {
  apiServiceStatusLabel,
  buildApiServiceCliCommand,
  formatQuotaPoolPercent,
  resolveApiServiceBaseUrl,
  resolveApiServiceRuntimeStatus,
  summarizeApiServicePoolHealth,
  summarizeApiServiceQuotaPool,
} from "../src/features/accounts/api-service-quota-pool.ts";

function makeProfile(overrides: Partial<AccountProfileView> & { id: string; alias: string }): AccountProfileView {
  const { id, alias, ...rest } = overrides;
  return {
    id,
    alias,
    note: "",
    enabled: true,
    priority: 10,
    cooldownUntil: null,
    quotaRule: { hourlyLimit: null, dailyLimit: null, cooldownMinutes: 10 },
    summary: {
      email: `${id}@example.com`,
      plan: "plus",
      subscriptionActiveStart: null,
      subscriptionActiveUntil: null,
      subscriptionLastChecked: null,
      accountId: null,
      userId: null,
      organizationId: null,
      accessTokenExp: null,
      idTokenExp: null,
      authMode: "chatgpt",
    },
    apiConfig: null,
    usage: {
      hourlyUsed: 0,
      dailyUsed: 0,
      detectedLimits: [],
      detectedSummary: null,
      lastProbeAt: null,
      lastProbeStatus: null,
      lastError: null,
      lastUsedAt: null,
      estimatedResetAt: null,
      lastTokenRefreshAt: null,
      lastTokenRefreshStatus: null,
      lastTokenRefreshError: null,
      availableResetCount: 0,
      availableResetExpiresAt: null,
    },
    usageResetSafety: {
      thresholdPercent: 20,
      lowestRemainingPercent: null,
      blockedReason: null,
    },
    routeHealth: {
      consecutiveFailures: 0,
      activeConnections: 0,
      lastRouteAt: null,
      lastStatus: null,
      lastError: null,
      cooldownReason: null,
    },
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
    ...rest,
  };
}

function makeHealth(overrides: Partial<AccountHealthState> & { accountId: string }): AccountHealthState {
  const { accountId, ...rest } = overrides;
  return {
    accountId,
    alias: accountId,
    email: `${accountId}@example.com`,
    available: true,
    paused: false,
    activeConnections: 0,
    consecutiveFailures: 0,
    lastSuccessAt: null,
    lastFailureAt: null,
    lastFailureStatus: null,
    lastFailureCategory: null,
    lastFailureMessage: null,
    cooldownUntil: null,
    cooldownRemainingMs: 0,
    schedulerReason: null,
    fiveHourRemainingPercent: null,
    weeklyRemainingPercent: null,
    ...rest,
  };
}

test("运行态与 Base URL 解析严格对齐启用开关和地址类型", () => {
  assert.equal(resolveApiServiceRuntimeStatus({ enabled: false }, { running: true }), "disabled");
  assert.equal(resolveApiServiceRuntimeStatus({ enabled: true }, { running: true }), "running");
  assert.equal(resolveApiServiceRuntimeStatus({ enabled: true }, { running: false }), "stopped");
  assert.equal(apiServiceStatusLabel("running"), "运行中");
  assert.equal(apiServiceStatusLabel("stopped"), "未运行");
  assert.equal(apiServiceStatusLabel("disabled"), "已停用");

  const state = {
    baseUrl: "http://127.0.0.1:1455/v1",
    lanBaseUrl: "http://192.168.1.20:1455/v1",
    collection: { clientBaseUrlHost: "127.0.0.1" as const, port: 1455 },
  };
  assert.equal(resolveApiServiceBaseUrl(state, "local"), "http://127.0.0.1:1455/v1");
  assert.equal(resolveApiServiceBaseUrl(state, "lan"), "http://192.168.1.20:1455/v1");
  assert.equal(
    resolveApiServiceBaseUrl({ ...state, lanBaseUrl: null }, "lan"),
    "http://127.0.0.1:1455/v1",
  );
});

test("按套餐聚合额度池：按等级排序并累加同窗口剩余百分比", () => {
  const plusA = makeProfile({
    id: "plus-a",
    alias: "Plus A",
    usage: {
      ...makeProfile({ id: "plus-a", alias: "Plus A" }).usage,
      detectedLimits: [
        { window: "5h", label: "5小时", used: null, limit: null, remaining: null, usedPercent: null, remainingPercent: 80, resetAt: null },
        { window: "1w", label: "1周", used: null, limit: null, remaining: null, usedPercent: null, remainingPercent: 100, resetAt: null },
      ],
    },
  });
  const plusB = makeProfile({
    id: "plus-b",
    alias: "Plus B",
    usage: {
      ...makeProfile({ id: "plus-b", alias: "Plus B" }).usage,
      detectedLimits: [
        { window: "5h", label: "5小时", used: null, limit: null, remaining: null, usedPercent: null, remainingPercent: 60, resetAt: null },
        { window: "1w", label: "1周", used: null, limit: null, remaining: null, usedPercent: null, remainingPercent: 22, resetAt: null },
      ],
    },
  });
  const proA = makeProfile({
    id: "pro-a",
    alias: "Pro A",
    summary: { ...makeProfile({ id: "pro-a", alias: "Pro A" }).summary, plan: "pro" },
    usage: {
      ...makeProfile({ id: "pro-a", alias: "Pro A" }).usage,
      detectedLimits: [
        { window: "1w", label: "1周", used: null, limit: null, remaining: null, usedPercent: null, remainingPercent: 95, resetAt: null },
      ],
    },
  });
  const apiSource = makeProfile({
    id: "api-a",
    alias: "外部源",
    apiConfig: { providerId: "ext", baseUrl: "https://api.example.com/v1", model: "gpt-5.4", wireApi: "responses" },
  });

  const summary = summarizeApiServiceQuotaPool(
    [plusA, plusB, proA, apiSource],
    ["plus-a", "plus-b", "plus-a", "pro-a", "api-a", "missing-id"],
  );

  assert.equal(summary.totalMembers, 4);
  assert.deepEqual(
    summary.visiblePlans.map((item) => item.label),
    ["PRO", "PLUS", "API 源"],
  );

  const plusPlan = summary.visiblePlans[1];
  assert.equal(plusPlan.count, 2);
  assert.equal(plusPlan.windows.length, 2);
  assert.equal(plusPlan.windows[0].label, "5h");
  assert.equal(formatQuotaPoolPercent(plusPlan.windows[0].totalPercent), "140%");
  assert.equal(formatQuotaPoolPercent(plusPlan.windows[0].averagePercent), "70%");
  assert.equal(plusPlan.windows[1].label, "周");
  assert.equal(formatQuotaPoolPercent(plusPlan.windows[1].totalPercent), "122%");
});

test("健康统计跳过残留成员，并分别计算额度受限、冷却和真实账号异常", () => {
  const okAcc = makeProfile({ id: "ok", alias: "正常号" });
  const coolAcc = makeProfile({ id: "cool", alias: "冷却号" });
  const authAcc = makeProfile({
    id: "auth",
    alias: "重登号",
    usage: {
      ...makeProfile({ id: "auth", alias: "重登号" }).usage,
      lastTokenRefreshStatus: "relogin_required",
      lastTokenRefreshError: "refresh_token_invalidated",
    },
  });
  const quotaAcc = makeProfile({ id: "quota", alias: "额度号" });
  const pausedAcc = makeProfile({ id: "paused", alias: "暂停号" });
  const disabledAcc = makeProfile({ id: "disabled", alias: "禁用号", enabled: false });

  const healthList: AccountHealthState[] = [
    makeHealth({ accountId: "ok", available: true }),
    makeHealth({
      accountId: "cool",
      available: false,
      cooldownRemainingMs: 90_000,
      schedulerReason: "cooling",
      consecutiveFailures: 2,
      lastFailureStatus: 429,
      lastFailureMessage: "短期限流",
    }),
    makeHealth({
      accountId: "auth",
      available: false,
      schedulerReason: "unauthorized",
      lastFailureStatus: 401,
    }),
    makeHealth({
      accountId: "quota",
      available: false,
      schedulerReason: "weekly_quota_floor",
    }),
    makeHealth({
      accountId: "paused",
      available: false,
      paused: true,
      schedulerReason: "paused",
    }),
  ];

  const summary = summarizeApiServicePoolHealth(
    [okAcc, coolAcc, authAcc, quotaAcc, pausedAcc, disabledAcc],
    ["ok", "cool", "auth", "quota", "paused", "disabled", "missing-id", "ok"],
    healthList,
    ["paused"],
  );

  assert.equal(summary.total, 6);
  assert.equal(summary.available, 1);
  assert.equal(summary.cooldown, 1);
  assert.equal(summary.paused, 1);
  assert.equal(summary.abnormal, 1);
  assert.equal(summary.inactive, 1);
  assert.equal(summary.authError, 1);
  assert.equal(summary.quotaLimited, 1);
  assert.equal(summary.hasIssue, true);

  const authIssue = summary.issues.find((item) => item.accountId === "auth");
  assert.equal(authIssue?.needsReauthorize, true);
  assert.equal(authIssue?.recoverable, false);

  const coolIssue = summary.issues.find((item) => item.accountId === "cool");
  assert.equal(coolIssue?.recoverable, true);
  assert.match(coolIssue?.detailText ?? "", /剩余冷却/);

  const quotaIssue = summary.issues.find((item) => item.accountId === "quota");
  assert.equal(quotaIssue?.kind, "quota");
  assert.equal(quotaIssue?.kindLabel, "额度受限");
  assert.equal(quotaIssue?.recoverable, false);
});

test("冷却到期按实时时钟自动解除，且历史 lastFailureStatus 不误报为异常", () => {
  const now = 1_800_000_000_000;
  const recoveredAuth = makeProfile({ id: "rec-auth", alias: "已恢复鉴权号" });
  const recovered429 = makeProfile({ id: "rec-429", alias: "已恢复限流号" });
  const expiredCool = makeProfile({ id: "exp-cool", alias: "到期冷却号" });
  const expiredQuota = makeProfile({ id: "exp-quota", alias: "到期重置号" });
  const activeQuota = makeProfile({ id: "act-quota", alias: "等待重置号" });

  const healthList: AccountHealthState[] = [
    makeHealth({
      accountId: "rec-auth",
      available: true,
      lastFailureStatus: 401,
      lastFailureCategory: "auth_error",
    }),
    makeHealth({
      accountId: "rec-429",
      available: true,
      lastFailureStatus: 429,
      lastFailureCategory: "quota_exhausted",
    }),
    makeHealth({
      accountId: "exp-cool",
      available: false,
      schedulerReason: "cooling",
      cooldownUntil: now - 1_000,
      cooldownRemainingMs: 1_000,
    }),
    makeHealth({
      accountId: "exp-quota",
      available: false,
      schedulerReason: "quota_exhausted",
      cooldownUntil: now - 500,
      cooldownRemainingMs: 500,
    }),
    makeHealth({
      accountId: "act-quota",
      available: false,
      schedulerReason: "quota_exhausted",
      cooldownUntil: now + 3 * 24 * 3600 * 1000 + 2 * 3600 * 1000,
      cooldownRemainingMs: 3 * 24 * 3600 * 1000 + 2 * 3600 * 1000,
    }),
  ];

  const summary = summarizeApiServicePoolHealth(
    [recoveredAuth, recovered429, expiredCool, expiredQuota, activeQuota],
    ["rec-auth", "rec-429", "exp-cool", "exp-quota", "act-quota"],
    healthList,
    [],
    now,
  );

  assert.equal(summary.total, 5);
  assert.equal(summary.available, 4);
  assert.equal(summary.cooldown, 0);
  assert.equal(summary.quotaLimited, 1);
  assert.equal(summary.abnormal, 0);
  assert.equal(summary.issues[0]?.kindLabel, "额度耗尽");
  assert.match(summary.issues[0]?.detailText ?? "", /3 天 2 小时/);

  const quotaSummary = summarizeApiServiceQuotaPool(
    [expiredQuota, activeQuota],
    ["exp-quota", "act-quota", "missing-id"],
    healthList,
    [],
    now,
  );
  assert.equal(quotaSummary.totalMembers, 2);
  assert.equal(quotaSummary.visiblePlans[0].availableCount, 1);
  assert.deepEqual(quotaSummary.visiblePlans[0].members.map((item) => item.issue), [
    null,
    { kind: "quota", kindLabel: "额度耗尽" },
  ]);
});

test("CLI 启动命令正确执行单引号转义并包含目录与环境变量", () => {
  const cmd = buildApiServiceCliCommand({
    baseUrl: "http://127.0.0.1:1455/v1",
    apiKey: "sk-wb-a'b",
    workingDir: "/Users/admin/my project",
    customCommand: "codex --model gpt-5.4",
  });
  assert.equal(
    cmd,
    "cd '/Users/admin/my project' && OPENAI_BASE_URL='http://127.0.0.1:1455/v1' OPENAI_API_KEY='sk-wb-a'\\''b' CODEX_API_KEY='sk-wb-a'\\''b' codex --model gpt-5.4",
  );
});
