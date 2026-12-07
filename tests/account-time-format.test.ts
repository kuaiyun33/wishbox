import assert from "node:assert/strict";
import test from "node:test";
import {
  buildResetTimeDisplay,
  formatChineseDuration,
  getChineseDurationParts,
} from "../src/features/shared/duration-format.ts";
import {
  formatSubscriptionValidity,
  isProfileAbnormal,
  localizedLimitLabel,
  subscriptionExpiryState,
} from "../src/features/accounts/profile-format.ts";
import {
  formatResetCountdown,
  formatResetDetailed,
  formatTokenHealth,
  getQuotaPoolItems,
} from "../src/features/antigravity/format.ts";
import type { AccountProfileView } from "../src/types/accounts.ts";
import type { AntigravityAccountView } from "../src/types/antigravity.ts";

const NOW_MS = Date.parse("2026-12-06T06:00:00.000Z");

function makeCodexProfile(subscriptionActiveUntil: string | null): AccountProfileView {
  return {
    id: "p1",
    alias: "测试账号",
    note: "",
    enabled: true,
    priority: 1,
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
    cooldownUntil: null,
    summary: {
      email: "user@example.com",
      plan: "plus",
      subscriptionActiveStart: null,
      subscriptionActiveUntil,
      subscriptionLastChecked: null,
      accountId: null,
      userId: null,
      organizationId: null,
      accessTokenExp: null,
      idTokenExp: null,
      authMode: null,
    },
    quotaRule: { hourlyLimit: null, dailyLimit: null, cooldownMinutes: 5 },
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
      availableResetCount: null,
      availableResetExpiresAt: null,
    },
    routeHealth: {
      consecutiveFailures: 0,
      activeConnections: 0,
      lastRouteAt: null,
      lastStatus: null,
      lastError: null,
      cooldownReason: null,
    },
    apiConfig: null,
  } as AccountProfileView;
}

function makeAntigravityAccount(overrides: Partial<AntigravityAccountView> = {}): AntigravityAccountView {
  return {
    id: "ag1",
    email: "ag@example.com",
    name: "AG 测试",
    tags: [],
    notes: null,
    projectId: null,
    disabled: false,
    disabledReason: null,
    disabledAt: null,
    hasRefreshToken: true,
    tokenExpiryTimestamp: Math.floor((NOW_MS + 25 * 60_000) / 1000),
    createdAt: 0,
    lastUsed: 0,
    quota: {
      models: [
        {
          name: "gemini:5h",
          displayName: null,
          percentage: 80,
          resetTime: new Date(NOW_MS + 3 * 3600_000).toISOString(),
        },
        {
          name: "claude:5h",
          displayName: null,
          percentage: 90,
          resetTime: new Date(NOW_MS + 25 * 60_000).toISOString(),
        },
      ],
      lastUpdated: Math.floor(NOW_MS / 1000),
      quotaSummaryStale: false,
      isForbidden: false,
      subscriptionTier: "PRO",
      credits: [],
      tierId: null,
      isGcpTos: null,
      projectId: null,
    },
    quotaError: null,
    ...overrides,
  } as AntigravityAccountView;
}

test("中文时长格式化：按最高非零单位展示并保留后续的时与分", () => {
  assert.equal(formatChineseDuration(0), "");
  assert.equal(formatChineseDuration(-10), "");
  assert.equal(formatChineseDuration(1), "不足1分钟");
  assert.equal(formatChineseDuration(59), "不足1分钟");
  assert.equal(formatChineseDuration(60), "1分钟");
  assert.equal(formatChineseDuration(25 * 60 + 40), "25分钟");
  assert.equal(formatChineseDuration(3600), "1时0分");
  assert.equal(formatChineseDuration(4 * 3600 + 30), "4时0分");
  assert.equal(formatChineseDuration(3 * 3600 + 27 * 60), "3时27分");
  assert.equal(formatChineseDuration(18 * 86400), "18天0时0分");
  assert.equal(formatChineseDuration(18 * 86400 + 22 * 60), "18天0时22分");
  assert.equal(formatChineseDuration(24 * 86400 + 4 * 3600 + 15 * 60), "24天4时15分");
});

test("Codex 订阅有效期与窗口标签均使用中文单位", () => {
  assert.equal(formatSubscriptionValidity(makeCodexProfile(null), undefined, NOW_MS), "-");
  assert.equal(
    formatSubscriptionValidity(makeCodexProfile(new Date(NOW_MS - 1000).toISOString()), undefined, NOW_MS),
    "已过期",
  );
  assert.equal(
    formatSubscriptionValidity(makeCodexProfile(new Date(NOW_MS + 18 * 86400_000 + 20 * 60_000).toISOString()), undefined, NOW_MS),
    "18天0时20分",
  );
  assert.equal(
    formatSubscriptionValidity(makeCodexProfile(new Date(NOW_MS + 24 * 86400_000 + 4 * 3600_000 + 17 * 60_000).toISOString()), undefined, NOW_MS),
    "24天4时17分",
  );
  assert.equal(
    formatSubscriptionValidity(makeCodexProfile(new Date(NOW_MS + 3 * 3600_000).toISOString()), undefined, NOW_MS),
    "3时0分",
  );
  assert.equal(
    formatSubscriptionValidity(makeCodexProfile(new Date(NOW_MS + 3 * 3600_000 + 15 * 60_000).toISOString()), undefined, NOW_MS),
    "3时15分",
  );
  assert.equal(
    formatSubscriptionValidity(makeCodexProfile(new Date(NOW_MS + 42 * 60_000).toISOString()), undefined, NOW_MS),
    "42分钟",
  );
  assert.equal(
    formatSubscriptionValidity(makeCodexProfile(new Date(NOW_MS + 30_000).toISOString()), undefined, NOW_MS),
    "不足1分钟",
  );

  assert.equal(localizedLimitLabel("5h"), "5小时");
  assert.equal(localizedLimitLabel("7d"), "1周");
  assert.equal(localizedLimitLabel("3h"), "3小时");
  assert.equal(localizedLimitLabel("30d"), "30天");
  assert.equal(localizedLimitLabel("15m"), "15分钟");
});

test("Antigravity 重置倒计时、续期提示与窗口短标签均使用规范中文单位", () => {
  assert.equal(formatResetCountdown(new Date(NOW_MS + 6 * 86400_000).toISOString(), NOW_MS), "6天0时0分");
  assert.equal(formatResetCountdown(new Date(NOW_MS + 6 * 86400_000 + 16 * 3600_000 + 20 * 60_000).toISOString(), NOW_MS), "6天16时20分");
  assert.equal(formatResetCountdown(new Date(NOW_MS + 3 * 3600_000).toISOString(), NOW_MS), "3时0分");
  assert.equal(formatResetCountdown(new Date(NOW_MS + 3 * 3600_000 + 27 * 60_000).toISOString(), NOW_MS), "3时27分");
  assert.equal(formatResetCountdown(new Date(NOW_MS + 25 * 60_000).toISOString(), NOW_MS), "25分钟");
  assert.equal(formatResetCountdown(new Date(NOW_MS + 30_000).toISOString(), NOW_MS), "不足1分钟");
  assert.equal(formatResetCountdown(new Date(NOW_MS - 1000).toISOString(), NOW_MS), "已到重置点");

  assert.equal(formatResetDetailed(new Date(NOW_MS + 6 * 86400_000 + 15 * 60_000).toISOString(), NOW_MS).countdown, "6天0时15分后");
  assert.equal(formatResetDetailed(new Date(NOW_MS + 3 * 3600_000).toISOString(), NOW_MS).countdown, "3时0分后");
  assert.equal(formatResetDetailed(new Date(NOW_MS + 30_000).toISOString(), NOW_MS).countdown, "1分钟内");

  const account = makeAntigravityAccount();
  assert.equal(formatTokenHealth(account, NOW_MS).label, "正常（25分钟后续期）");

  const pools = getQuotaPoolItems(account);
  assert.deepEqual(
    pools.map((item) => item.shortLabel),
    ["Gemini 5小时", "Claude 5小时"],
  );
});

test("结构化时长分段、订阅临期色阶与统一重置时间模型", () => {
  assert.deepEqual(getChineseDurationParts(18 * 86400 + 22 * 60), {
    segments: [
      { value: "18", unit: "天" },
      { value: "0", unit: "时" },
      { value: "22", unit: "分" },
    ],
    text: "18天0时22分",
  });
  assert.deepEqual(getChineseDurationParts(3 * 3600 + 27 * 60).segments, [
    { value: "3", unit: "时" },
    { value: "27", unit: "分" },
  ]);
  assert.deepEqual(getChineseDurationParts(25 * 60).segments, [{ value: "25", unit: "分钟" }]);
  assert.deepEqual(getChineseDurationParts(30), { segments: [], text: "不足1分钟" });

  assert.equal(subscriptionExpiryState(makeCodexProfile(null), NOW_MS).tone, "unknown");
  assert.equal(
    subscriptionExpiryState(makeCodexProfile(new Date(NOW_MS - 1000).toISOString()), NOW_MS).tone,
    "expired",
  );
  assert.equal(
    subscriptionExpiryState(makeCodexProfile(new Date(NOW_MS + 2 * 86400_000).toISOString()), NOW_MS).tone,
    "warning",
  );
  assert.equal(
    subscriptionExpiryState(makeCodexProfile(new Date(NOW_MS + 18 * 86400_000).toISOString()), NOW_MS).tone,
    "ok",
  );

  const upcoming = buildResetTimeDisplay(new Date(NOW_MS + 6 * 86400_000 + 16 * 3600_000 + 20 * 60_000).toISOString(), NOW_MS);
  assert.equal(upcoming.state, "upcoming");
  assert.equal(upcoming.countdownText, "6天16时20分后");
  assert.ok(upcoming.remainingSeconds && upcoming.remainingSeconds > 0);

  const ready = buildResetTimeDisplay(new Date(NOW_MS - 5000).toISOString(), NOW_MS);
  assert.equal(ready.state, "ready");
  assert.equal(ready.remainingSeconds, null);
  assert.equal(ready.countdownText, "已到重置点");

  const underMinute = buildResetTimeDisplay(new Date(NOW_MS + 20_000).toISOString(), NOW_MS);
  assert.equal(underMinute.state, "upcoming");
  assert.equal(underMinute.remainingSeconds, null);
  assert.equal(underMinute.countdownText, "1分钟内");
});

test("账号异常态判定准确区分正常、401 需重登、探测失败与订阅过期", () => {
  const normal = makeCodexProfile(new Date(NOW_MS + 10 * 86400_000).toISOString());
  assert.equal(isProfileAbnormal(normal, NOW_MS), false);

  const http401 = makeCodexProfile(new Date(NOW_MS + 10 * 86400_000).toISOString());
  http401.usage.lastProbeStatus = "401";
  assert.equal(isProfileAbnormal(http401, NOW_MS), true);

  const probeErr = makeCodexProfile(new Date(NOW_MS + 10 * 86400_000).toISOString());
  probeErr.usage.lastError = "network timeout";
  assert.equal(isProfileAbnormal(probeErr, NOW_MS), true);

  const relogin = makeCodexProfile(new Date(NOW_MS + 10 * 86400_000).toISOString());
  relogin.usage.lastTokenRefreshStatus = "relogin_required";
  assert.equal(isProfileAbnormal(relogin, NOW_MS), true);

  const expiredSub = makeCodexProfile(new Date(NOW_MS - 1000).toISOString());
  assert.equal(isProfileAbnormal(expiredSub, NOW_MS), true);
});
