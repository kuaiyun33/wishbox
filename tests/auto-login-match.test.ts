import assert from "node:assert/strict";
import test from "node:test";
import type { AutoLoginJob, SavedLoginRow } from "../src/types/autoLogin.ts";
import {
  describeAutoLoginButtonState,
  findActiveAutoLoginJob,
  findSavedAutoLogin,
} from "../src/features/accounts/auto-login-match.ts";

function makeSaved(overrides: Partial<SavedLoginRow> & { email: string }): SavedLoginRow {
  const { email, ...rest } = overrides;
  return {
    email,
    profileId: null,
    enabled: true,
    hasPickupUrl: true,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_000_000,
    lastLoginAt: null,
    lastError: null,
    errorCode: null,
    failCount: 0,
    nextAttemptAt: null,
    ...rest,
  };
}

function makeJob(overrides: Partial<AutoLoginJob> & { id: string; email: string }): AutoLoginJob {
  const { id, email, ...rest } = overrides;
  return {
    id,
    email,
    reason: "reauth",
    status: "running",
    phase: "login",
    message: "正在填写密码",
    error: null,
    errorCode: null,
    account: null,
    queuedAt: 1_700_000_000_000,
    startedAt: 1_700_000_001_000,
    finishedAt: null,
    ...rest,
  };
}

test("findSavedAutoLogin 优先匹配 profileId，其次忽略大小写匹配邮箱，且跳过 API 源账号", () => {
  const rows = [
    makeSaved({ email: "Alice@iCloud.com", profileId: "prof-1" }),
    makeSaved({ email: "bob@example.com", profileId: null, enabled: false }),
  ];

  assert.equal(
    findSavedAutoLogin({ accountId: "prof-1", email: "other@example.com" }, rows)?.email,
    "Alice@iCloud.com",
  );
  assert.equal(
    findSavedAutoLogin({ accountId: "prof-2", email: "  BOB@EXAMPLE.COM " }, rows)?.email,
    "bob@example.com",
  );
  assert.equal(
    findSavedAutoLogin({ accountId: "prof-1", email: "Alice@iCloud.com", isApiKey: true }, rows),
    null,
  );
  assert.equal(
    findSavedAutoLogin({ accountId: "prof-9", email: "missing@example.com" }, rows),
    null,
  );
});

test("findActiveAutoLoginJob 与 describeAutoLoginButtonState 正确区分空闲、进行中与等待验证码", () => {
  const saved = makeSaved({ email: "user@icloud.com", profileId: "p-1" });
  const jobs = [
    makeJob({ id: "j-1", email: "user@icloud.com", status: "failed", message: "旧失败" }),
    makeJob({ id: "j-2", email: "USER@ICLOUD.COM", status: "running", message: "正在提交密码" }),
  ];

  const running = findActiveAutoLoginJob("user@icloud.com", jobs);
  assert.equal(running?.id, "j-2");
  const runningState = describeAutoLoginButtonState(running, saved);
  assert.equal(runningState.mode, "running");
  assert.equal(runningState.compactLabel, "登录中");
  assert.match(runningState.tooltip, /正在提交密码/);

  const pendingJob = makeJob({ id: "j-3", email: "user@icloud.com", status: "pending", message: "等待验证码" });
  const pendingState = describeAutoLoginButtonState(pendingJob, saved);
  assert.equal(pendingState.mode, "pending");
  assert.equal(pendingState.label, "补录验证码");

  const finishedOnly = [makeJob({ id: "j-4", email: "user@icloud.com", status: "success" })];
  assert.equal(findActiveAutoLoginJob("user@icloud.com", finishedOnly), null);
  const idleState = describeAutoLoginButtonState(null, saved);
  assert.equal(idleState.mode, "idle");
  assert.equal(idleState.label, "一键重新登录");
  assert.match(idleState.tooltip, /user@icloud\.com/);
});
