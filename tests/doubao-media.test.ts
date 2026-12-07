import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  arkKeyBadge,
  doubaoAccountBadge,
  formatBytes,
  formatCooldown,
  parseBatchArkKeys,
  strategyLabel,
  workerStatusMeta,
} from "../src/features/doubao-media/format.ts";
import {
  AGENT_INSTALL_TARGETS,
  AGENT_RULES_SNIPPET,
  MCP_SERVER_META,
  MCP_TOOLS_CATALOG,
  buildAgentAutoInstallPrompt,
  buildClaudeCliCommand,
  buildCodexToml,
  buildManualMcpJson,
  buildMcpSmokeCommand,
  buildVsCodeMcpJson,
} from "../src/features/doubao-media/mcpCatalog.ts";
import {
  listSfxPresets,
  resolvePresetFromPrompt,
  synthesizeLocalSfx,
} from "../src-tauri/resources/doubao-media/sfx_synth.mjs";

test("doubao-media formatCooldown and formatBytes format cleanly", () => {
  assert.equal(formatCooldown(0), "");
  assert.equal(formatCooldown(45), "45s");
  assert.equal(formatCooldown(120), "2m");
  assert.equal(formatCooldown(195), "3m15s");
  assert.equal(formatCooldown(3600 * 6), "6h");
  assert.equal(formatCooldown(3600 * 2 + 60 * 15), "2h15m");

  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(2048), "2.0 KB");
  assert.equal(formatBytes(1024 * 1024 * 1.5), "1.50 MB");
  assert.equal(strategyLabel("random"), "随机调度");
  assert.equal(strategyLabel("round-robin"), "顺序轮询");
  assert.equal(strategyLabel("least-used"), "最少调用均衡");
});

test("doubao-media workerStatusMeta reflects headless, login and stopped states", () => {
  assert.deepEqual(workerStatusMeta(null), {
    type: "default",
    text: "工位未启动",
    modeText: "已停止",
    needsLogin: false,
  });

  const needLogin = workerStatusMeta({
    running: true,
    cdpAlive: true,
    loggedIn: false,
    mode: "headless",
    port: 9226,
    cdpUrl: "http://127.0.0.1:9226",
    href: "https://www.doubao.com/chat/",
    workerProcessCount: 5,
    visibleWindowCount: 0,
    personalDoubaoCount: 2,
    error: null,
  });
  assert.equal(needLogin.type, "warning");
  assert.equal(needLogin.needsLogin, true);
  assert.equal(needLogin.modeText, "无头静默");

  const ready = workerStatusMeta({
    running: true,
    cdpAlive: true,
    loggedIn: true,
    mode: "headless",
    port: 9226,
    cdpUrl: "http://127.0.0.1:9226",
    href: "https://www.doubao.com/chat/",
    workerProcessCount: 5,
    visibleWindowCount: 0,
    personalDoubaoCount: 0,
    error: null,
  });
  assert.equal(ready.type, "success");
  assert.equal(ready.needsLogin, false);
});

test("doubao-media parseBatchArkKeys splits and deduplicates keys", () => {
  const items = parseBatchArkKeys("ak-1\nak-2, ak-1; ak-3\r\n", "备用");
  assert.deepEqual(items, [
    { label: "备用 #1", apiKey: "ak-1" },
    { label: "备用 #2", apiKey: "ak-2" },
    { label: "备用 #3", apiKey: "ak-3" },
  ]);

  const single = parseBatchArkKeys("ak-only", "主密钥");
  assert.deepEqual(single, [{ label: "主密钥", apiKey: "ak-only" }]);
});

test("doubao-media arkKeyBadge covers disabled, exhausted, rate_limited and healthy", () => {
  const base = {
    id: "ark_1",
    label: "主密钥",
    maskedKey: "ak-123****7890",
    enabled: true,
    status: "healthy",
    cooldownRemainingSec: 0,
    successCount: 1,
    failCount: 0,
    consecutiveFails: 0,
    lastUsedAt: "",
    lastError: "",
    lastHttpStatus: 0,
    createdAt: "",
  };
  assert.equal(arkKeyBadge(base).color, "green");
  assert.equal(arkKeyBadge({ ...base, enabled: false }).color, "neutral");
  assert.equal(arkKeyBadge({ ...base, status: "exhausted", cooldownRemainingSec: 7200 }).text, "额度耗尽 · 2h");
  assert.equal(arkKeyBadge({ ...base, status: "rate_limited", cooldownRemainingSec: 90 }).text, "限流冷却 · 1m30s");
  assert.equal(arkKeyBadge({ ...base, status: "invalid" }).color, "red");
});

test("doubao-media zero-dependency sfx_synth generates valid stereo WAV", () => {
  const presets = listSfxPresets();
  assert.equal(presets.length, 15);
  const matched = resolvePresetFromPrompt("清脆短促的隐藏款 SSR 大奖声");
  assert.equal(matched.presetId, "rarity_secret");
  assert.ok(matched.pitchMul > 1.0);
  assert.ok(matched.durMul < 1.0);

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "wishbox-sfx-test-"));
  try {
    const outWav = path.join(tmpDir, "click.wav");
    const meta = synthesizeLocalSfx({ preset: "ui_click", out: outWav, seed: 7 });
    assert.equal(meta.ok, true);
    assert.equal(meta.sampleRate, 44100);
    assert.equal(meta.channels, 2);
    const buf = fs.readFileSync(outWav);
    assert.equal(buf.toString("ascii", 0, 4), "RIFF");
    assert.equal(buf.toString("ascii", 8, 12), "WAVE");
    assert.ok(buf.length > 44);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("doubao-media mcpCatalog matches live mcp_server.mjs initialize & tools/list schema", () => {
  const scriptPath = fileURLToPath(
    new URL("../src-tauri/resources/doubao-media/mcp_server.mjs", import.meta.url),
  );
  const tmpData = fs.mkdtempSync(path.join(os.tmpdir(), "wishbox-mcp-smoke-"));
  try {
    const reqs = [
      JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "initialize",
        params: {
          protocolVersion: MCP_SERVER_META.defaultProtocolVersion,
          capabilities: {},
          clientInfo: { name: "unit-test", version: "1.0" },
        },
      }),
      JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }),
    ].join("\n") + "\n";

    const stdout = execFileSync(process.execPath, [scriptPath], {
      input: reqs,
      encoding: "utf8",
      env: { ...process.env, DOUBAO_MEDIA_DATA_DIR: tmpData },
      timeout: 8000,
    });
    const lines = stdout
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean)
      .map((l) => JSON.parse(l));
    assert.equal(lines.length, 2);
    assert.equal(lines[0].result.serverInfo.name, MCP_SERVER_META.name);
    assert.equal(lines[0].result.serverInfo.version, MCP_SERVER_META.version);

    const liveTools = lines[1].result.tools as Array<{
      name: string;
      inputSchema?: { properties?: Record<string, unknown>; required?: string[] };
    }>;
    assert.equal(liveTools.length, MCP_SERVER_META.toolCount);
    assert.deepEqual(
      MCP_TOOLS_CATALOG.map((t) => t.name),
      liveTools.map((t) => t.name),
    );

    for (const live of liveTools) {
      const doc = MCP_TOOLS_CATALOG.find((t) => t.name === live.name);
      assert.ok(doc, `missing doc for ${live.name}`);
      const liveProps = Object.keys(live.inputSchema?.properties ?? {}).sort();
      const docProps = doc.params.map((p) => p.name).sort();
      assert.deepEqual(docProps, liveProps, `params mismatch for ${live.name}`);
      const liveReq = [...(live.inputSchema?.required ?? [])].sort();
      const docReq = doc.params.filter((p) => p.required).map((p) => p.name).sort();
      assert.deepEqual(docReq, liveReq, `required mismatch for ${live.name}`);
    }
  } finally {
    fs.rmSync(tmpData, { recursive: true, force: true });
  }
});

test("doubao-media MCP snippet & Agent auto-install prompt builders handle paths safely", () => {
  const sample = {
    nodeBin: "/opt/homebrew/bin/node",
    mcpScriptPath: "/Applications/Wishbox App/Resources/mcp_server.mjs",
    cliScriptPath: "/Applications/Wishbox App/Resources/media_cli.mjs",
    dataDir: "/Users/demo/Library/Application Support/app.wishbox.desktop/doubao-media",
    baseUrl: "http://127.0.0.1:23078",
    gatewayPort: 23078,
    cdpPort: 9226,
  };

  const jsonParsed = JSON.parse(buildManualMcpJson(sample));
  assert.equal(jsonParsed.mcpServers["doubao-media"].command, sample.nodeBin);
  assert.deepEqual(jsonParsed.mcpServers["doubao-media"].args, [sample.mcpScriptPath]);
  assert.equal(jsonParsed.mcpServers["doubao-media"].env.DOUBAO_MEDIA_DATA_DIR, sample.dataDir);

  const vscodeParsed = JSON.parse(buildVsCodeMcpJson(sample));
  assert.equal(vscodeParsed.servers["doubao-media"].type, "stdio");

  const toml = buildCodexToml(sample);
  assert.ok(toml.includes("[mcp_servers.doubao_media]"));
  assert.ok(toml.includes(JSON.stringify(sample.mcpScriptPath)));

  const cliCmd = buildClaudeCliCommand(sample);
  assert.ok(cliCmd.includes("claude mcp add doubao-media -s user"));
  assert.ok(cliCmd.includes(sample.dataDir));

  const smoke = buildMcpSmokeCommand(sample);
  assert.ok(smoke.includes('"method":"initialize"'));
  assert.ok(smoke.includes('"method":"tools/list"'));

  const autoPrompt = buildAgentAutoInstallPrompt(sample, { target: "auto", includeUsageRules: false });
  assert.ok(autoPrompt.includes(sample.mcpScriptPath));
  assert.ok(autoPrompt.includes(".wishbox.backup"));
  assert.ok(autoPrompt.includes("[mcp_servers.doubao_media]"));
  assert.ok(autoPrompt.includes("23078"));
  assert.ok(!autoPrompt.includes(AGENT_RULES_SNIPPET));

  const codexPromptWithRules = buildAgentAutoInstallPrompt(sample, {
    target: "codex",
    configPathOverride: "/Users/demo/.codex/config.toml",
    includeUsageRules: true,
  });
  assert.ok(codexPromptWithRules.includes("Codex"));
  assert.ok(codexPromptWithRules.includes("/Users/demo/.codex/config.toml"));
  assert.ok(codexPromptWithRules.includes("doubao_media"));
  assert.ok(codexPromptWithRules.includes(AGENT_RULES_SNIPPET));
  assert.equal(AGENT_INSTALL_TARGETS.length, 7);
});

test("doubao-media resolveBrowserExe never silently falls back to system Chrome on macOS", async () => {
  if (process.platform !== "darwin") return;
  const { resolveBrowserExe } = await import("../src-tauri/resources/doubao-media/env_loader.mjs");
  const tmpData = fs.mkdtempSync(path.join(os.tmpdir(), "wishbox-env-test-"));
  const prevData = process.env.DOUBAO_MEDIA_DATA_DIR;
  const prevBin = process.env.DOUBAO_BROWSER_BIN;
  const prevApp = process.env.DOUBAO_APP_EXE;
  try {
    process.env.DOUBAO_MEDIA_DATA_DIR = tmpData;
    delete process.env.DOUBAO_BROWSER_BIN;
    delete process.env.DOUBAO_APP_EXE;
    assert.equal(resolveBrowserExe(), "");

    process.env.DOUBAO_BROWSER_BIN = "embedded";
    assert.equal(resolveBrowserExe(), "");

    // 显式指定存在的外部路径时应原样返回
    const fakeBin = path.join(tmpData, "fake-browser");
    fs.writeFileSync(fakeBin, "#!/bin/sh\n");
    process.env.DOUBAO_BROWSER_BIN = fakeBin;
    assert.equal(resolveBrowserExe(), fakeBin);
  } finally {
    if (prevData === undefined) delete process.env.DOUBAO_MEDIA_DATA_DIR;
    else process.env.DOUBAO_MEDIA_DATA_DIR = prevData;
    if (prevBin === undefined) delete process.env.DOUBAO_BROWSER_BIN;
    else process.env.DOUBAO_BROWSER_BIN = prevBin;
    if (prevApp === undefined) delete process.env.DOUBAO_APP_EXE;
    else process.env.DOUBAO_APP_EXE = prevApp;
    fs.rmSync(tmpData, { recursive: true, force: true });
  }
});

test("doubao-media doubaoAccountBadge covers all lifecycle states", () => {
  const base = {
    id: "default",
    label: "主账号",
    cdpPort: 9226,
    cdpUrl: "http://127.0.0.1:9226",
    sessionId: "doubao-media",
    profileDirName: "chrome-profile",
    profileDir: "/tmp/chrome-profile",
    isDefault: true,
    enabled: true,
    status: "healthy" as const,
    healthyNow: true,
    running: true,
    cdpAlive: true,
    loggedIn: true as boolean | null,
    hasVerification: false,
    mode: "headless",
    href: "https://www.doubao.com/chat/",
    pending: 0,
    sessionCount: 0,
    cooldownUntil: 0,
    cooldownRemainingSec: 0,
    successCount: 2,
    failCount: 0,
    consecutiveFails: 0,
    lastUsedAt: "",
    lastError: "",
    lastErrorCode: "",
    accountHint: "",
    createdAt: "",
  };

  assert.deepEqual(doubaoAccountBadge(base), { type: "success", text: "正常可用" });
  assert.deepEqual(doubaoAccountBadge({ ...base, enabled: false }), { type: "default", text: "已停用" });
  assert.deepEqual(doubaoAccountBadge({ ...base, mode: "logging_in" }), { type: "info", text: "登录中" });
  assert.deepEqual(doubaoAccountBadge({ ...base, status: "needs_verify" }), { type: "error", text: "需手动验证" });
  assert.deepEqual(doubaoAccountBadge({ ...base, hasVerification: true }), { type: "error", text: "需手动验证" });
  assert.deepEqual(doubaoAccountBadge({ ...base, status: "exhausted", cooldownRemainingSec: 3600 }), {
    type: "error",
    text: "额度耗尽 · 1h",
  });
  assert.deepEqual(doubaoAccountBadge({ ...base, status: "rate_limited", cooldownRemainingSec: 75 }), {
    type: "warning",
    text: "限流 · 1m15s",
  });
  assert.deepEqual(doubaoAccountBadge({ ...base, running: false, cdpAlive: false }), {
    type: "default",
    text: "未启动",
  });
  assert.deepEqual(doubaoAccountBadge({ ...base, loggedIn: false }), { type: "warning", text: "待登录" });
  assert.deepEqual(doubaoAccountBadge({ ...base, mode: "visible", loggedIn: true }), {
    type: "info",
    text: "前台已登录",
  });
});

test("doubao-media multi-account pool bootstrap, round-robin scheduling and needs_verify protection", async () => {
  const poolMod = await import("../src-tauri/resources/doubao-media/doubao_account_pool.mjs");
  const bridgeMod = await import("../src-tauri/resources/doubao-media/lib/bridge.mjs");
  const tmpData = fs.mkdtempSync(path.join(os.tmpdir(), "wishbox-pool-test-"));
  const prevData = process.env.DOUBAO_MEDIA_DATA_DIR;
  const prevPort = process.env.DOUBAO_CDP_PORT;
  try {
    process.env.DOUBAO_MEDIA_DATA_DIR = tmpData;
    process.env.DOUBAO_CDP_PORT = "9226";

    // 零迁移引导默认主账号（复用原 doubao-media 分舱与 chrome-profile 目录）
    const init = poolMod.getAccountPoolPublicState();
    assert.equal(init.strategy, "round-robin");
    assert.equal(init.accounts.length, 1);
    assert.equal(init.accounts[0].id, "default");
    assert.equal(init.accounts[0].sessionId, "doubao-media");
    assert.equal(init.accounts[0].profileDirName, "chrome-profile");
    assert.equal(init.accounts[0].cdpPort, 9226);

    // 新增账号自动分配递增端口，端口冲突与删除主账号均应拒绝
    const added2 = poolMod.addDoubaoAccount({ label: "备用号 A" });
    const added3 = poolMod.addDoubaoAccount({ label: "备用号 B" });
    assert.equal(added2.account.cdpPort, 9227);
    assert.equal(added3.account.cdpPort, 9228);
    assert.throws(() => poolMod.addDoubaoAccount({ label: "冲突号", cdpPort: 9227 }), /占用/);
    assert.throws(() => poolMod.deleteDoubaoAccount("default"), /不可删除/);

    // 锁文件按账号隔离
    assert.ok(poolMod.getAccountLockFile("default").endsWith("doubao-media.lock"));
    assert.ok(poolMod.getAccountLockFile(added2.account.id).endsWith(`doubao-media-${added2.account.id}.lock`));

    // round-robin 连续轮询顺序应依次命中 3 个账号
    const firstOrder = [
      poolMod.selectCandidateAccounts({ advanceCursor: true }).candidates[0].id,
      poolMod.selectCandidateAccounts({ advanceCursor: true }).candidates[0].id,
      poolMod.selectCandidateAccounts({ advanceCursor: true }).candidates[0].id,
      poolMod.selectCandidateAccounts({ advanceCursor: true }).candidates[0].id,
    ];
    assert.deepEqual(firstOrder, ["default", added2.account.id, added3.account.id, "default"]);

    // 故障分类：人机验证禁止新对话自动故障转移绕过，提示词拒答不影响账号健康度
    const verifyCls = poolMod.classifyDoubaoAccountFailure("VERIFICATION_REQUIRED", "请完成人机验证");
    assert.equal(verifyCls.status, "needs_verify");
    assert.equal(verifyCls.affectsAccount, true);
    assert.equal(verifyCls.failoverNewChat, false);

    const policyCls = poolMod.classifyDoubaoAccountFailure("POLICY_REFUSED", "涉及敏感内容");
    assert.equal(policyCls.affectsAccount, false);
    assert.equal(policyCls.failoverNewChat, false);

    // 瞬时页面/服务端/断连异常允许新对话跨号接管
    for (const code of ["GENERATION_FAILED", "TOAST_ERROR", "TOOLBAR_SWITCH_FAILED", "TIMEOUT", "NETWORK_ERROR"]) {
      const cls = poolMod.classifyDoubaoAccountFailure(code, "临时故障");
      assert.equal(cls.affectsAccount, true, `${code} should affect account`);
      assert.equal(cls.failoverNewChat, true, `${code} should allow new-chat failover`);
    }

    // 探活自愈：offline / login_required 在线登录后自动恢复 healthy，但 needs_verify 绝不自动解除
    poolMod.recordAccountFailure(added3.account.id, { errorCode: "LOGIN_REQUIRED", errorMessage: "尚未登录" });
    assert.equal(
      poolMod.syncAccountLiveProbe(added3.account.id, { cdpAlive: true, loggedIn: true, hasVerification: false, accountHint: "小豆包3" }),
      true,
    );
    const healed = poolMod.getAccountPoolPublicState().accounts.find((a: { id: string }) => a.id === added3.account.id);
    assert.equal(healed.status, "healthy");
    assert.equal(healed.accountHint, "小豆包3");

    // 探活提前止损：检测到人机验证主动标为 needs_verify，后续即便 hasVerification=false 也不自动解封
    assert.equal(
      poolMod.syncAccountLiveProbe(added3.account.id, { cdpAlive: true, loggedIn: true, hasVerification: true }),
      true,
    );
    assert.equal(
      poolMod.syncAccountLiveProbe(added3.account.id, { cdpAlive: true, loggedIn: true, hasVerification: false }),
      false,
    );
    assert.equal(
      poolMod.getAccountPoolPublicState().accounts.find((a: { id: string }) => a.id === added3.account.id).status,
      "needs_verify",
    );
    poolMod.resetAccountCooldown({ id: added3.account.id });

    // markRoundRobinCursor 对齐游标到实际承接账号
    poolMod.markRoundRobinCursor(added2.account.id);
    assert.equal(poolMod.selectCandidateAccounts({ advanceCursor: false }).candidates[0].id, added3.account.id);

    assert.equal(bridgeMod.classifyDoubaoReplyError("请先完成安全验证后继续").errorCode, "VERIFICATION_REQUIRED");
    assert.equal(bridgeMod.classifyDoubaoReplyError("请求过于频繁，请稍后再试").errorCode, "RATE_LIMITED");

    // 标记 added2 为 needs_verify：即使时间推进 24 小时也不会自动解封
    poolMod.recordAccountFailure(added2.account.id, {
      errorCode: "VERIFICATION_REQUIRED",
      errorMessage: "检测到安全验证弹窗",
    });
    const futureNow = Date.now() + 24 * 3600 * 1000;
    const afterVerify = poolMod.selectCandidateAccounts({ advanceCursor: false, now: futureNow });
    assert.deepEqual(
      afterVerify.candidates.map((c: { id: string }) => c.id).sort(),
      [added3.account.id, "default"].sort(),
    );
    assert.equal(afterVerify.blocked.length, 1);
    assert.equal(afterVerify.blocked[0].id, added2.account.id);
    assert.equal(afterVerify.blocked[0].status, "needs_verify");

    // 额度耗尽与限流应进入冷却，重置后全部恢复 healthy
    poolMod.recordAccountFailure(added3.account.id, { errorCode: "RATE_LIMITED", errorMessage: "发送太快" });
    const midState = poolMod.getAccountPoolPublicState();
    assert.equal(midState.summary.needsVerify, 1);
    assert.equal(midState.summary.coolingDown, 1);

    poolMod.resetAccountCooldown({ all: true });
    const resetState = poolMod.getAccountPoolPublicState();
    assert.equal(resetState.summary.needsVerify, 0);
    assert.equal(resetState.summary.coolingDown, 0);
    assert.equal(resetState.summary.healthy, 3);

    // 切换调度策略 & 删除非默认账号
    poolMod.setAccountPoolStrategy("least-used");
    assert.equal(poolMod.getAccountPoolPublicState().strategy, "least-used");
    poolMod.deleteDoubaoAccount(added3.account.id);
    assert.equal(poolMod.getAccountPoolPublicState().accounts.length, 2);
  } finally {
    if (prevData === undefined) delete process.env.DOUBAO_MEDIA_DATA_DIR;
    else process.env.DOUBAO_MEDIA_DATA_DIR = prevData;
    if (prevPort === undefined) delete process.env.DOUBAO_CDP_PORT;
    else process.env.DOUBAO_CDP_PORT = prevPort;
    fs.rmSync(tmpData, { recursive: true, force: true });
  }
});

test("doubao-media resolveConversationAccount enforces strict session affinity", async () => {
  const poolMod = await import("../src-tauri/resources/doubao-media/doubao_account_pool.mjs");
  const mediaMod = await import("../src-tauri/resources/doubao-media/doubao_media.mjs");
  const tmpData = fs.mkdtempSync(path.join(os.tmpdir(), "wishbox-affinity-test-"));
  const prevData = process.env.DOUBAO_MEDIA_DATA_DIR;
  try {
    process.env.DOUBAO_MEDIA_DATA_DIR = tmpData;
    const acc2 = poolMod.addDoubaoAccount({ label: "二号工位", cdpPort: 9240 }).account;

    // 1. 已绑定到 acc2 的会话应强路由到 acc2
    mediaMod.upsertSessionLedger({
      conversationId: "38458871997114114",
      title: "UI-15 天命星盘",
      accountId: acc2.id,
      accountLabel: acc2.label,
      cdpPort: acc2.cdpPort,
    });
    const hit = await mediaMod.resolveConversationAccount("38458871997114114", { allowLiveProbe: false });
    assert.equal(hit.account.id, acc2.id);
    assert.equal(hit.source, "ledger");

    // 2. 传入冲突 accountId 必须报 ACCOUNT_MISMATCH，绝不跨号串话
    await assert.rejects(
      () =>
        mediaMod.resolveConversationAccount("38458871997114114", {
          accountId: "default",
          allowLiveProbe: false,
        }),
      (err: { structured?: { errorCode?: string; accountId?: string } }) =>
        err?.structured?.errorCode === "ACCOUNT_MISMATCH" && err?.structured?.accountId === acc2.id,
    );

    // 3. 升级前无 accountId 的旧账本记录应平滑回退到 default
    mediaMod.upsertSessionLedger({
      conversationId: "legacy_conv_001",
      title: "旧版单工位会话",
    });
    const legacyHit = await mediaMod.resolveConversationAccount("legacy_conv_001", { allowLiveProbe: false });
    assert.equal(legacyHit.account.id, "default");

    // 4. 多账号下完全未知会话且不探测在线侧栏时应报 CONVERSATION_OWNER_UNKNOWN
    await assert.rejects(
      () => mediaMod.resolveConversationAccount("unknown_conv_999", { allowLiveProbe: false }),
      (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "CONVERSATION_OWNER_UNKNOWN",
    );

    // 5. 绑定账号被删除后应报 BOUND_ACCOUNT_NOT_FOUND
    poolMod.deleteDoubaoAccount(acc2.id);
    await assert.rejects(
      () => mediaMod.resolveConversationAccount("38458871997114114", { allowLiveProbe: false }),
      (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "BOUND_ACCOUNT_NOT_FOUND",
    );
  } finally {
    if (prevData === undefined) delete process.env.DOUBAO_MEDIA_DATA_DIR;
    else process.env.DOUBAO_MEDIA_DATA_DIR = prevData;
    fs.rmSync(tmpData, { recursive: true, force: true });
  }
});
