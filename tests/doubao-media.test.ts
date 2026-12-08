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
  formatQuotaNumber,
  formatRefreshInterval,
  parseBatchArkKeys,
  strategyLabel,
  summarizeArkModelQuota,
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

    // 模型偶发/工具栏/普通提示：不惩罚也不冷却账号，但仍允许新对话跨号兜底重试
    for (const code of ["GENERATION_FAILED", "TOAST_ERROR", "TOOLBAR_SWITCH_FAILED"]) {
      const cls = poolMod.classifyDoubaoAccountFailure(code, "临时波动");
      assert.equal(cls.affectsAccount, false, `${code} must NOT cool down account`);
      assert.equal(cls.failoverNewChat, true, `${code} should still allow new-chat failover`);
    }
    // 真正的断连与连续超时才影响账号状态，且允许新对话跨号接管
    for (const code of ["TIMEOUT", "NETWORK_ERROR"]) {
      const cls = poolMod.classifyDoubaoAccountFailure(code, "连接/超时故障");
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
    assert.equal(bridgeMod.classifyDoubaoReplyError("图片生成失败，请稍后再试").errorCode, "GENERATION_FAILED");

    // 豆包纯文字说明能力边界并改给精修提示词（正文含「超时/网络异常/验证码」等 UI 规范字样）绝不能误判为 GENERATION_FAILED 或触发冷却！
    const capabilityReply =
      "很抱歉，我没办法直接对这张参考图做精准的局部像素级精修、图标替换、排版对齐这类图像编辑操作哦。" +
      "我可以帮你整理一份可直接喂给 AI 绘图工具的精修版完整提示词，严格按照你这 5 项修改要求撰写：\n" +
      "精修提示词：16:9 横版 UI 规范图集，包含网络异常弹窗、请求超时重试按钮、请输入验证码输入框、额度不足提示框。";
    assert.equal(bridgeMod.classifyDoubaoReplyError(capabilityReply).errorCode, "TEXT_ONLY_REPLY");
    const prevAcc3Fails = poolMod.getAccountPoolPublicState().accounts.find((a: { id: string }) => a.id === added3.account.id).failCount;
    const nonAcctCls = poolMod.recordAccountFailure(added3.account.id, {
      errorCode: "TEXT_ONLY_REPLY",
      errorMessage: `豆包未出图（豆包回复：${capabilityReply}）`,
    });
    assert.equal(nonAcctCls.affectsAccount, false);
    const acc3AfterText = poolMod.getAccountPoolPublicState().accounts.find((a: { id: string }) => a.id === added3.account.id);
    assert.equal(acc3AfterText.status, "healthy");
    assert.equal(acc3AfterText.failCount, prevAcc3Fails);
    assert.equal(acc3AfterText.cooldownRemainingSec, 0);

    // 版权/安全拒答、工具栏未命中、偶发生成失败、普通 Toast 均非账号故障：绝不计失败、绝不冷却！（但新对话仍允许换号兜底）
    for (const [code, msg, expectFailover] of [
      ["POLICY_REFUSED", "涉及版权保护无法为您生成（含验证码测试词）", false],
      ["NEEDS_CLARIFICATION", "请问您想选 1 还是 2？", false],
      ["REF_IMAGE_NOT_RECEIVED", "未收到参考图，请重新上传", false],
      ["TOOLBAR_SWITCH_FAILED", "未能成功开启豆包「透明背景」开关，当前工具栏: []", true],
      ["GENERATION_FAILED", "豆包服务端临时生成失败（豆包回复：图片生成失败，请稍后再试）", true],
      ["TOAST_ERROR", "页面提示请稍后重试", true],
    ] as const) {
      const c = poolMod.recordAccountFailure(added3.account.id, { errorCode: code, errorMessage: msg });
      assert.equal(c.affectsAccount, false, `${code} must NOT cool down or penalize account`);
      assert.equal(c.failoverNewChat, expectFailover, `${code} failoverNewChat mismatch`);
    }
    const acc3AfterNonAcct = poolMod.getAccountPoolPublicState().accounts.find((a: { id: string }) => a.id === added3.account.id);
    assert.equal(acc3AfterNonAcct.status, "healthy");
    assert.equal(acc3AfterNonAcct.failCount, prevAcc3Fails);
    assert.equal(acc3AfterNonAcct.cooldownRemainingSec, 0);

    // 真实日志中的「不能直接调用画图 / 已生成代码」均归类为 TEXT_ONLY_REPLY
    assert.equal(
      bridgeMod.classifyDoubaoReplyError("很抱歉，我当前不能直接调用画图功能生成这张图片。").errorCode,
      "TEXT_ONLY_REPLY",
    );
    assert.equal(
      bridgeMod.classifyDoubaoReplyError("已生成代码\n已按你的全部规格生成 UI 设计稿").errorCode,
      "TEXT_ONLY_REPLY",
    );

    // TIMEOUT 整页卡死：单次不冷却（允许换号兜底），连续 2 次才短暂冷却；到期后自动清除残留红字
    poolMod.recordAccountFailure(added3.account.id, {
      errorCode: "TIMEOUT",
      errorMessage: "等待豆包响应超时（180s）",
    });
    const acc3AfterOneTimeout = poolMod.getAccountPoolPublicState().accounts.find((a: { id: string }) => a.id === added3.account.id);
    assert.equal(acc3AfterOneTimeout.status, "healthy", "single TIMEOUT should not cool down account");
    assert.equal(acc3AfterOneTimeout.cooldownRemainingSec, 0);

    poolMod.recordAccountFailure(added3.account.id, {
      errorCode: "TIMEOUT",
      errorMessage: "等待豆包响应超时（180s）",
    });
    const acc3AfterTwoTimeouts = poolMod.getAccountPoolPublicState().accounts.find((a: { id: string }) => a.id === added3.account.id);
    assert.equal(acc3AfterTwoTimeouts.status, "error");
    assert.ok(acc3AfterTwoTimeouts.cooldownRemainingSec > 0);
    const poolExpiredCheck = poolMod.loadAccountPool();
    poolMod.refreshExpiredAccountCooldowns(poolExpiredCheck, Date.now() + 120 * 1000);
    const acc3Recovered = poolExpiredCheck.accounts.find((a: { id: string }) => a.id === added3.account.id);
    assert.equal(acc3Recovered.status, "healthy");
    assert.equal(acc3Recovered.lastError, "");
    poolMod.resetAccountCooldown({ id: added3.account.id });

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

test("doubao-media ark_key_pool per-model quota, autoPaused isolation, manual disable guard and SigV4", async () => {
  const arkPool = await import("../src-tauri/resources/doubao-media/ark_key_pool.mjs");
  const tmpData = fs.mkdtempSync(path.join(os.tmpdir(), "wishbox-ark-quota-test-"));
  const prevData = process.env.DOUBAO_MEDIA_DATA_DIR;
  try {
    process.env.DOUBAO_MEDIA_DATA_DIR = tmpData;

    // 1. 火山引擎 HMAC-SHA256 V4 签名（严格无 AWS4/volc 前缀，可复现）
    const signed = arkPool.signVolcengineRequest({
      method: "GET",
      host: "open.volcengineapi.com",
      pathname: "/",
      query: { Version: "2022-01-01", Action: "QueryBalanceAcct" },
      accessKeyId: "AKLT_DEMO_123",
      secretKey: "SK_DEMO_SECRET",
      region: "cn-beijing",
      service: "billing",
      now: new Date("2026-12-07T08:00:00.000Z"),
    });
    assert.ok(signed.url.includes("Action=QueryBalanceAcct&Version=2022-01-01"));
    assert.equal(signed.headers["X-Date"], "20261207T080000Z");
    assert.match(
      signed.headers.Authorization,
      /^HMAC-SHA256 Credential=AKLT_DEMO_123\/20261207\/cn-beijing\/billing\/request, SignedHeaders=host;x-content-sha256;x-date, Signature=[0-9a-f]{64}$/,
    );

    // 2. 资源包模型归类 & 方舟 ListModelActivations / ListResourcePackages / speech_saas_prod TTS 免费包解析与去重
    assert.equal(arkPool.classifyResourcePackageModel({ Spec: "Seed-Audio-1.5 音频生成包" }), "audio");
    assert.equal(arkPool.classifyResourcePackageModel({ Spec: "Seedream-5.5 生图资源包" }), "image");
    assert.equal(arkPool.classifyResourcePackageModel({ ConfigurationName: "豆包语音合成 2.0 免费字数包" }), "tts");
    assert.equal(arkPool.classifyResourcePackageModel({ ResourceID: "seed-tts-2.0" }), "tts");
    assert.equal(arkPool.classifyResourcePackageModel({ Product: "火山方舟大模型 Token 包" }), "ark");

    const arkSigned = arkPool.signVolcengineRequest({
      method: "POST",
      host: "ark.cn-beijing.volcengineapi.com",
      pathname: "/",
      query: { Action: "ListModelActivations", Version: "2024-01-01" },
      headers: { "Content-Type": "application/json; charset=UTF-8" },
      body: JSON.stringify({ PageNumber: 1, PageSize: 100, WithFreeUsage: true }),
      accessKeyId: "AKLT_DEMO_123",
      secretKey: "SK_DEMO_SECRET",
      region: "cn-beijing",
      service: "ark",
      now: new Date("2026-12-07T08:00:00.000Z"),
    });
    assert.match(
      arkSigned.headers.Authorization,
      /^HMAC-SHA256 Credential=AKLT_DEMO_123\/20261207\/cn-beijing\/ark\/request, SignedHeaders=content-type;host;x-content-sha256;x-date, Signature=[0-9a-f]{64}$/,
    );

    const reconciled = arkPool.reconcileArkModelQuotas({
      activationItems: [
        {
          FoundationModelName: "doubao-seed-audio-1-5",
          DisplayName: "Doubao-Seed-Audio-1.5",
          State: "Available",
          VendorName: "字节跳动",
          ChargeItems: [{ Price: 1, UnitCode: "分钟", Type: "AudioCompletion" }],
          InitialInferenceFreeUsage: { Total: 10000, Consumed: 10000 },
          FreeResourcePackItems: [
            { Total: 3590000, Consumed: 589919, Reclaimed: 0, Type: "FreeInference", SyncTime: "2026-12-07T00:01:10+08:00" },
          ],
        },
        {
          FoundationModelName: "doubao-seedream-5-5",
          DisplayName: "Doubao-Seedream-5.5",
          State: "Unavailable",
          VendorName: "字节跳动",
          ChargeItems: [{ Price: 0.13, UnitCode: "张", Type: "ToICompletion" }],
          FreeResourcePackItems: [],
        },
        {
          FoundationModelName: "doubao-seedream-5-0",
          DisplayName: "Doubao-Seedream-5.0-lite",
          State: "Unavailable",
          VendorName: "字节跳动",
          ChargeItems: [{ Price: 0.22, UnitCode: "张", Type: "T2ICompletion" }],
          InitialInferenceFreeUsage: { Total: 50, Consumed: 0 },
          FreeResourcePackItems: [],
        },
      ],
      billingPackages: [
        arkPool.parseResourcePackageRow({
          InstanceNo: "rpi-20261205012000-pg9hj",
          Product: "Doubao-SeedAudio",
          ConfigurationCode: "Doubao-SeedAudio-1.5_API_Package_Free_Trial",
          ConfigurationName: "Doubao-SeedAudio-1.5-时长包-免费体验",
          TotalAmount: "3590000",
          AvailableAmount: "3000080",
          Unit: "ms",
          ExpiryTime: "2028-12-04T15:59:59Z",
          Status: "Effective",
        }),
      ],
      modelIds: { audio: "doubao-seed-audio-1-5-261128", image: "doubao-seedream-5-5-261028" },
      hasActivationData: true,
    });
    // 10000 ms + 3590000 ms = 3600000 ms = 60.00 分钟；绝不重复叠加 billing 同源 3590000 ms 包！
    assert.equal(reconciled.models.audio.activated, true);
    assert.equal(reconciled.models.audio.unit, "min");
    assert.equal(reconciled.models.audio.total, 60);
    assert.equal(reconciled.models.audio.remaining, 50);
    assert.equal(reconciled.models.audio.used, 10);
    assert.equal(reconciled.models.audio.expireTime, "2028-12-04T15:59:59Z");
    // doubao-seedream-5-5 未开通且无免费包，绝不能把 doubao-seedream-5-0 的 50 张误算进来！
    assert.equal(reconciled.models.image.activated, false);
    assert.equal(reconciled.models.image.total, null);
    assert.equal(reconciled.packageSummary.some((p: { spec: string; remaining: number }) => p.spec.includes("5.0-lite") && p.remaining === 50), true);

    const minSummary = summarizeArkModelQuota(
      {
        modelKey: "audio",
        modelId: "doubao-seed-audio-1-5-261128",
        label: "音频 Seed-Audio",
        status: "available",
        listed: true,
        source: "openapi",
        unit: "min",
        total: 60,
        used: 10,
        remaining: 50,
        localCalls: 0,
        localUsedUnits: 0,
        expireTime: "2028-12-04T15:59:59Z",
        packageCount: 2,
        autoPaused: false,
        lastError: "",
        updatedAt: "",
      },
      "audio",
    );
    assert.equal(minSummary.text, "50.00 / 60.00 分钟");
    assert.equal(minSummary.percent, 83);
    assert.equal(formatQuotaNumber(500, "ktoken"), "500K");
    assert.equal(formatQuotaNumber(2.5, "mtoken"), "2.5M");
    assert.equal(formatQuotaNumber(20000, "char"), "2万");

    // 2.5 豆包语音 speech_saas_prod:ResourcePacksStatus 解析（TTS 2.0 volc.seedtts.default 字数 + TTS 3.0 volc.seedtts3.default 万字数 + 过滤并发包 + billing 去重）
    const speechPacks = arkPool.parseSpeechResourcePacks({
      Packs: [
        {
          InstanceNumber: "",
          ResourceID: "volc.seedtts.default",
          ConfigurationCode: "Free_API_Package_20000_text_words_volc.seedtts.default",
          Type: "字数包",
          PurchasedAmount: "20,000 字数",
          CurrentUsage: "5,982 字数",
          Expires: "-",
          State: "active",
          Harvest: { Unit: "字数", PurchasedAmount: 20000, CurrentUsage: 5982, ResourceID: "volc.seedtts.default", CropType: "text_words" },
        },
        {
          InstanceNumber: "",
          ResourceID: "volc.seedtts3.default",
          ConfigurationCode: "Free_API_Package_20000_text_words_volc.seedtts3.default",
          Type: "字数包",
          PurchasedAmount: "2 万字数",
          CurrentUsage: "0 万字数",
          Expires: "-",
          State: "active",
          Harvest: { Unit: "万字数", PurchasedAmount: 2, CurrentUsage: 0, ResourceID: "volc.seedtts3.default", CropType: "text_words" },
        },
        {
          InstanceNumber: "sp-qps-002",
          ResourceID: "volc.seedtts.default",
          Type: "并发包",
          PurchasedAmount: "10 并发",
          CurrentUsage: "0 并发",
          State: "active",
          Harvest: { Unit: "并发", PurchasedAmount: 10, CurrentUsage: 0, ResourceID: "volc.seedtts.default", CropType: "qps" },
        },
      ],
    });
    assert.equal(speechPacks.length, 2, "QPS concurrency pack must not be counted as char quota");
    assert.equal(speechPacks[0].spec, "TTS 2.0 免费字数包");
    assert.equal(speechPacks[0].remaining, 14018);
    assert.equal(speechPacks[1].spec, "TTS 3.0 免费字数包");
    assert.equal(speechPacks[1].total, 20000);
    assert.equal(speechPacks[1].remaining, 20000);

    const ttsReconciled = arkPool.reconcileArkModelQuotas({
      speechPacks,
      speechActiveIds: ["volc.seedtts.default", "volc.seedtts3.default"],
      billingPackages: [
        arkPool.parseResourcePackageRow({
          InstanceNo: "sp-tts-001",
          Product: "speech_saas_prod",
          ConfigurationCode: "Free_API_Package_20000_text_words_volc.seedtts.default",
          ConfigurationName: "语音合成免费字数包",
          TotalAmount: "2",
          AvailableAmount: "1.4018",
          Unit: "万字",
          Status: "Effective",
        }),
      ],
      hasSpeechData: true,
    });
    assert.equal(ttsReconciled.models.tts.activated, true);
    assert.equal(ttsReconciled.models.tts.total, 40000, "2.0 + 3.0 must sum to 40000 while duplicate billing pack is deduplicated");
    assert.equal(ttsReconciled.models.tts.remaining, 34018);
    assert.equal(ttsReconciled.models.tts.unit, "char");

    const ttsSummary = summarizeArkModelQuota(
      {
        modelKey: "tts",
        modelId: "seed-tts-2.0 / 3.0",
        label: "TTS 语音合成",
        status: "available",
        listed: true,
        source: "openapi",
        unit: "char",
        total: 20000,
        used: 5982,
        remaining: 14018,
        localCalls: 0,
        localUsedUnits: 0,
        expireTime: "2027-06-01",
        packageCount: 1,
        autoPaused: false,
        lastError: "",
        updatedAt: "",
      },
      "tts",
    );
    assert.equal(ttsSummary.text, "1.4万 / 2万字");
    assert.equal(ttsSummary.percent, 70);

    // 2.6 Ark 403 内容安全/版权拒答绝不误熔断密钥
    const arkSensitive = arkPool.classifyArkFailure({
      httpStatus: 403,
      errorCode: "InputTextSensitiveContentDetected",
      errorMessage: "请求内容触发安全审核或版权限制",
    });
    assert.equal(arkSensitive.category, "client_error");
    assert.equal(arkSensitive.cooldownMs, 0);
    assert.equal(arkSensitive.failover, false);

    // 3. 添加 2 把 Key，配置 AK/SK 绝不明文回显
    const addRes = arkPool.addArkKeys([
      { label: "密钥 A", apiKey: "ark-test-aaa-000001" },
      { label: "密钥 B", apiKey: "ark-test-bbb-000002" },
    ]);
    const idA = addRes.added[0].id;
    const idB = addRes.added[1].id;
    arkPool.setArkStrategy("round-robin");
    arkPool.setArkAutoRefreshInterval(300);
    assert.equal(arkPool.getArkPoolPublicState().autoRefreshIntervalSec, 300);

    arkPool.updateArkKey({
      id: idA,
      volcAccessKey: "AKLT_SECRET_ACCESS_KEY_1234",
      volcSecretKey: "VERY_SECRET_SK_VALUE_9999",
      manualLimits: {
        audio: { total: 30, unit: "sec" },
        image: { total: 2, unit: "count" },
      },
    });
    const pubAfterCred = arkPool.getArkPoolPublicState();
    const rawPub = JSON.stringify(pubAfterCred);
    assert.ok(!rawPub.includes("VERY_SECRET_SK_VALUE_9999"), "SK must never leak");
    assert.ok(!rawPub.includes("AKLT_SECRET_ACCESS_KEY_1234"), "AK must never leak in plain");
    const pubA = pubAfterCred.keys.find((k: { id: string }) => k.id === idA);
    assert.equal(pubA.hasBillingCreds, true);
    assert.equal(pubA.modelQuotas.audio.remaining, 30);
    assert.equal(pubA.modelQuotas.image.remaining, 2);

    // 4. 按模型独立扣减与暂停：耗尽 A 的 audio 手动额度后，audio 自动暂停且调度转给 B，但 A 的 image 仍可用！
    await arkPool.executeWithArkKeyPool(async () => ({ ok: true, dur: 30 }), {
      modelKey: "audio",
      extractUsage: () => 30,
    });
    const afterAudioDrain = arkPool.getArkPoolPublicState();
    const aAfter = afterAudioDrain.keys.find((k: { id: string }) => k.id === idA);
    assert.equal(aAfter.enabled, true, "auto pause must never alter manual enabled switch");
    assert.equal(aAfter.modelQuotas.audio.autoPaused, true);
    assert.equal(aAfter.modelQuotas.audio.remaining, 0);
    assert.equal(aAfter.modelQuotas.image.autoPaused, false);
    assert.equal(aAfter.autoPaused, false, "image still has quota so key is not globally paused");

    const audioCands = arkPool.selectCandidateKeys(arkPool.loadArkKeyPool(), { modelKey: "audio" });
    assert.deepEqual(audioCands.map((k: { id: string }) => k.id), [idB]);
    const imageCands = arkPool.selectCandidateKeys(arkPool.loadArkKeyPool(), { modelKey: "image" });
    assert.ok(imageCands.some((k: { id: string }) => k.id === idA));

    // 5. 耗尽 A 的 image 额度后，整把 Key 自动临时暂停（enabled 依然为 true）
    arkPool.updateArkKey({ id: idB, enabled: false }); // 手动关闭 B！
    await arkPool.executeWithArkKeyPool(async () => ({ ok: true }), {
      modelKey: "image",
      extractUsage: () => 2,
    });
    const bothPaused = arkPool.getArkPoolPublicState();
    assert.equal(bothPaused.keys.find((k: { id: string }) => k.id === idA).autoPaused, true);
    assert.equal(bothPaused.keys.find((k: { id: string }) => k.id === idA).enabled, true);
    assert.equal(bothPaused.keys.find((k: { id: string }) => k.id === idB).enabled, false);
    assert.equal(bothPaused.summary.autoPaused, 1);
    assert.equal(bothPaused.summary.manualDisabled, 1);

    // 6. 重置冷却与调大额度：A 自动恢复可用；手动关闭的 B 绝不被自动启用！
    arkPool.resetArkKeyCooldown({ all: true });
    arkPool.updateArkKey({ id: idA, manualLimits: { audio: { total: 120, unit: "sec" }, image: { total: 10, unit: "count" } } });
    const afterRestore = arkPool.getArkPoolPublicState();
    assert.equal(afterRestore.keys.find((k: { id: string }) => k.id === idA).autoPaused, false);
    assert.equal(afterRestore.keys.find((k: { id: string }) => k.id === idA).healthyNow, true);
    assert.equal(afterRestore.keys.find((k: { id: string }) => k.id === idB).enabled, false, "manually disabled key must stay disabled");

    // 7. 格式化函数校验
    assert.equal(formatRefreshInterval(0), "手动");
    assert.equal(formatRefreshInterval(600), "10m");
    assert.equal(formatRefreshInterval(3600), "1h");
    assert.equal(formatQuotaNumber(120, "sec"), "2m");
    assert.equal(formatQuotaNumber(12.5, "cny"), "¥12.50");
    const mqSummary = summarizeArkModelQuota(afterRestore.keys.find((k: { id: string }) => k.id === idA).modelQuotas.audio, "audio");
    assert.equal(mqSummary.tone, "ok");
    assert.equal(mqSummary.percent, 75);
  } finally {
    if (prevData === undefined) delete process.env.DOUBAO_MEDIA_DATA_DIR;
    else process.env.DOUBAO_MEDIA_DATA_DIR = prevData;
    fs.rmSync(tmpData, { recursive: true, force: true });
  }
});

test("doubao-media account pool daily quota auto-pause, next-day recovery and manual disable guard", async () => {
  const poolMod = await import("../src-tauri/resources/doubao-media/doubao_account_pool.mjs");
  const tmpData = fs.mkdtempSync(path.join(os.tmpdir(), "wishbox-acc-quota-test-"));
  const prevData = process.env.DOUBAO_MEDIA_DATA_DIR;
  try {
    process.env.DOUBAO_MEDIA_DATA_DIR = tmpData;
    const acc2 = poolMod.addDoubaoAccount({ label: "二号", cdpPort: 9260 }).account;
    poolMod.setAccountAutoRefreshInterval(300);
    assert.equal(poolMod.getAccountPoolPublicState().autoRefreshIntervalSec, 300);

    // 设置主号每日参考上限 2 张，手动关闭二号
    poolMod.updateDoubaoAccount({ id: "default", dailyQuotaLimit: 2 });
    poolMod.updateDoubaoAccount({ id: acc2.id, enabled: false });

    // 纯文字续接不扣每日生图额度
    poolMod.recordAccountSuccess("default", { countAsImage: false });
    assert.equal(poolMod.getAccountPoolPublicState().accounts[0].dailyQuota.usedToday, 0);

    // 连续成功 2 次生图 -> 自动临时暂停（enabled 保持 true）
    poolMod.recordAccountSuccess("default", { countAsImage: true });
    poolMod.recordAccountSuccess("default", { countAsImage: true });
    const paused = poolMod.getAccountPoolPublicState();
    assert.equal(paused.accounts[0].enabled, true);
    assert.equal(paused.accounts[0].autoPaused, true);
    assert.equal(paused.accounts[0].status, "exhausted");
    assert.equal(paused.summary.autoPaused, 1);
    assert.equal(paused.summary.manualDisabled, 1);

    // 模拟跨天（+26 小时）-> 主号自动恢复可用，但手动关闭的二号绝不自动启用！
    const tomorrow = Date.now() + 26 * 3600 * 1000;
    const sel = poolMod.selectCandidateAccounts({ advanceCursor: false, now: tomorrow });
    assert.deepEqual(sel.candidates.map((c: { id: string }) => c.id), ["default"]);
    const afterTomorrow = poolMod.getAccountPoolPublicState();
    assert.equal(afterTomorrow.accounts.find((a: { id: string }) => a.id === acc2.id).enabled, false);
  } finally {
    if (prevData === undefined) delete process.env.DOUBAO_MEDIA_DATA_DIR;
    else process.env.DOUBAO_MEDIA_DATA_DIR = prevData;
    fs.rmSync(tmpData, { recursive: true, force: true });
  }
});

test("doubao-media submit waits for upload unlock, verifies dispatch, fails fast with SEND_FAILED and stops on verification", async () => {
  const poolMod = await import("../src-tauri/resources/doubao-media/doubao_account_pool.mjs");
  const { DoubaoBridge } = await import("../src-tauri/resources/doubao-media/lib/bridge.mjs");

  // 1. SEND_FAILED / UPLOAD_TIMEOUT 属于非账号故障，不冷却，但全新对话允许换号兜底
  for (const code of ["SEND_FAILED", "UPLOAD_TIMEOUT"]) {
    const cls = poolMod.classifyDoubaoAccountFailure(code, "模拟发送或上传异常");
    assert.equal(cls.affectsAccount, false, `${code} must not penalize account`);
    assert.equal(cls.failoverNewChat, true, `${code} should allow new-chat failover`);
    assert.equal(cls.cooldownMs, 0);
  }

  const baseState = {
    href: "https://www.doubao.com/chat/",
    hidden: true,
    hasEditor: true,
    textLen: 24,
    cardCount: 1,
    uploadingCards: 0,
    failedCards: 0,
    hasBtn: true,
    btnX: 1236,
    btnY: 712,
    disabled: false,
    disableToSend: false,
    spinners: 0,
    uploadingText: false,
    isGenerating: false,
    sendCount: 0,
    toast: "",
    ready: true,
  };

  // 2. 附件前 2 次仍在上传（disableToSend=true），第 3 次解锁后 DOM 点击成功且不重复发送
  {
    const bridge = new DoubaoBridge({ port: 9991, autoLaunch: false });
    let stateCalls = 0;
    let domClicks = 0;
    let sent = false;
    bridge.detectVerificationChallenge = async () => false;
    bridge.getComposerSendState = async () => {
      stateCalls++;
      if (sent) {
        return { ...baseState, href: "https://www.doubao.com/chat/local_12345", textLen: 0, cardCount: 0, sendCount: 1, isGenerating: true };
      }
      if (stateCalls <= 2) {
        return { ...baseState, uploadingCards: 1, disabled: true, disableToSend: true, ready: false };
      }
      return { ...baseState };
    };
    bridge.session = {
      evaluate: async () => {
        domClicks++;
        sent = true;
        return { clicked: true, via: "dom_click" };
      },
      send: async () => ({}),
    };
    const res = await bridge.submit({ readyTimeoutMs: 200, retryReadyMs: 50, settleWaitMs: 40, pollIntervalMs: 5 });
    assert.equal(res.ok, true);
    assert.equal(res.method, "button_dom_click");
    assert.equal(domClicks, 1);
  }

  // 3. 4 轮递进发送后仍未发出时快速抛出 SEND_FAILED（附带诊断信息，绝不静默返回死等 180s）
  {
    const bridge = new DoubaoBridge({ port: 9992, autoLaunch: false });
    const sentCdpMethods: string[] = [];
    bridge.detectVerificationChallenge = async () => false;
    bridge.getComposerSendState = async () => ({ ...baseState });
    bridge.session = {
      evaluate: async () => ({ clicked: true, via: "dom_click" }),
      send: async (method: string) => {
        sentCdpMethods.push(method);
        return {};
      },
    };
    await assert.rejects(
      () => bridge.submit({ readyTimeoutMs: 40, retryReadyMs: 40, settleWaitMs: 25, pollIntervalMs: 5 }),
      (err: { errorCode?: string; message?: string }) =>
        err?.errorCode === "SEND_FAILED" && /btn=enabled/.test(String(err?.message || "")) && /cards=1/.test(String(err?.message || "")),
    );
    assert.ok(sentCdpMethods.includes("Input.dispatchMouseEvent"));
    assert.ok(sentCdpMethods.includes("Input.dispatchKeyEvent"));
  }

  // 4. 发送期间触发安全验证弹窗时立即中止并抛出 VERIFICATION_REQUIRED（绝不继续点击重试）
  {
    const bridge = new DoubaoBridge({ port: 9993, autoLaunch: false });
    let evalCalls = 0;
    bridge.detectVerificationChallenge = async () => true;
    bridge.getComposerSendState = async () => ({ ...baseState });
    bridge.session = {
      evaluate: async () => {
        evalCalls++;
        return { clicked: true, via: "dom_click" };
      },
      send: async () => ({}),
    };
    await assert.rejects(
      () => bridge.submit({ readyTimeoutMs: 40, retryReadyMs: 40, settleWaitMs: 25, pollIntervalMs: 5 }),
      (err: { errorCode?: string; retryable?: boolean }) =>
        err?.errorCode === "VERIFICATION_REQUIRED" && err?.retryable === false,
    );
    assert.equal(evalCalls, 0);
  }
});

test("doubao-media video parameter normalizers and text matcher prevent substring collisions", async () => {
  const {
    VIDEO_MODELS,
    matchVideoModelFromText,
    normalizeVideoDuration,
    normalizeVideoModel,
    normalizeVideoRatio,
  } = await import("../src-tauri/resources/doubao-media/doubao_media.mjs");

  assert.equal(VIDEO_MODELS.length, 5);
  assert.equal(normalizeVideoModel("").id, "auto");
  assert.equal(normalizeVideoModel("auto").id, "auto");
  assert.equal(normalizeVideoModel("mini").id, "seedance-2.0-mini");
  assert.equal(normalizeVideoModel("Seedance 2.0 Fast").id, "seedance-2.0-fast");
  assert.equal(normalizeVideoModel("doubao-seedance-2-0").id, "seedance-2.0");
  assert.equal(normalizeVideoModel("2.5-flash").id, "seedance-2.5-flash");
  assert.equal(normalizeVideoModel("Seedance 2.5").id, "seedance-2.5");
  assert.throws(
    () => normalizeVideoModel("sora-9"),
    (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "INVALID_ARGUMENT",
  );

  // 确保 2.0 不会误匹配 2.0 Mini / Fast，2.5 不会误匹配 2.5 Flash
  assert.equal(matchVideoModelFromText("模型 Seedance 2.0 Mini")?.id, "seedance-2.0-mini");
  assert.equal(matchVideoModelFromText("Seedance 2.0 Fast 快速出片选择")?.id, "seedance-2.0-fast");
  assert.equal(matchVideoModelFromText("Seedance 2.0 升级 进阶画面表现")?.id, "seedance-2.0");
  assert.equal(matchVideoModelFromText("Seedance 2.5 Flash 升级 旗舰高性价比视频")?.id, "seedance-2.5-flash");
  assert.equal(matchVideoModelFromText("Seedance 2.5 升级 旗舰视频标杆")?.id, "seedance-2.5");

  assert.equal(normalizeVideoRatio(""), "");
  assert.equal(normalizeVideoRatio("自动"), "auto");
  assert.equal(normalizeVideoRatio("16：9"), "16:9");
  assert.equal(normalizeVideoRatio("21:9"), "21:9");
  assert.throws(
    () => normalizeVideoRatio("5:4"),
    (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "INVALID_ARGUMENT",
  );

  assert.equal(normalizeVideoDuration(undefined), null);
  assert.equal(normalizeVideoDuration("4s"), 4);
  assert.equal(normalizeVideoDuration("10秒"), 10);
  assert.equal(normalizeVideoDuration(15), 15);
  assert.throws(
    () => normalizeVideoDuration(3),
    (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "INVALID_ARGUMENT",
  );
  assert.throws(
    () => normalizeVideoDuration(16),
    (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "INVALID_ARGUMENT",
  );
});

test("doubao-media videoKey, pickBestVideoCandidate and parseMp4Metadata handle real MP4 atoms", async () => {
  const {
    parseMp4Metadata,
    pickBestVideoCandidate,
    videoKey,
  } = await import("../src-tauri/resources/doubao-media/lib/bridge.mjs");

  assert.equal(videoKey({ videoId: "v0269abc", url: "https://example.com/a.mp4" }), "vid:v0269abc");
  assert.equal(videoKey({ creationId: "63974168" }), "cid:63974168");
  assert.equal(
    videoKey("https://v26-vdl.doubao.com/sig/video/tos/cn/tos-cn-v-9ecd54/osLc6aFE/?a=1&x-signature=foo"),
    "tos:osLc6aFE",
  );

  const wmUrl = "https://v11-vdl.doubao.com/a/tos-cn-v-9ecd54/wm/?lr=video_gen_watermark_dyn&download=true";
  const unwmUrl = "https://v26-vdl.doubao.com/b/tos-cn-v-9ecd54/unwm/?lr=unwatermarked&download=true";
  const pickedUnwm = pickBestVideoCandidate(
    [
      { url: wmUrl, priority: 60, width: 1280, height: 720 },
      { url: unwmUrl, priority: 100, width: 1280, height: 720 },
    ],
    { preferUnwatermarked: true },
  );
  assert.equal(pickedUnwm?.url, unwmUrl);
  assert.equal(pickedUnwm?.unwatermarked, true);

  // 构造最小合法 MP4 moov(mvhd + trak(tkhd)) 缓冲区校验 1280x720 / 4.065s 解析
  const box = (type: string, body: Buffer) => {
    const h = Buffer.alloc(8);
    h.writeUInt32BE(8 + body.length, 0);
    h.write(type, 4, 4, "ascii");
    return Buffer.concat([h, body]);
  };
  const mvhd = Buffer.alloc(100);
  mvhd.writeUInt8(0, 0);
  mvhd.writeUInt32BE(1000, 12); // timescale
  mvhd.writeUInt32BE(4065, 16); // duration -> 4.065s
  const tkhd = Buffer.alloc(84);
  tkhd.writeUInt8(0, 0);
  tkhd.writeUInt32BE(1280 * 65536, 76);
  tkhd.writeUInt32BE(720 * 65536, 80);
  const ftyp = box("ftyp", Buffer.from("isom\x00\x00\x02\x00isom", "latin1"));
  const moov = box("moov", Buffer.concat([box("mvhd", mvhd), box("trak", box("tkhd", tkhd))]));
  const parsed = parseMp4Metadata(Buffer.concat([ftyp, moov]));
  assert.deepEqual(parsed, { width: 1280, height: 720, durationSec: 4.065 });
  assert.deepEqual(parseMp4Metadata(Buffer.from("not-a-video")), { width: 0, height: 0, durationSec: null });
});

test("doubao-media video reply/account failure classifiers and async 3-stage waitForVideoTurnResult", async () => {
  const { DoubaoBridge, classifyDoubaoReplyError } = await import("../src-tauri/resources/doubao-media/lib/bridge.mjs");
  const { classifyDoubaoAccountFailure } = await import("../src-tauri/resources/doubao-media/doubao_account_pool.mjs");

  const confirmCls = classifyDoubaoReplyError(
    "我将为你生成一条秋日水面短片。视频生成参数确认 模型：Seedance 2.0 Mini 时长：4 秒 比例：16:9 确认后我再开始生成视频。",
    { mediaType: "video" },
  );
  assert.equal(confirmCls.errorCode, "NEEDS_CONFIRMATION");
  assert.equal(confirmCls.retryable, false);

  const upgAcct = classifyDoubaoAccountFailure("MODEL_UPGRADE_REQUIRED", "需升级会员");
  assert.equal(upgAcct.affectsAccount, false);
  assert.equal(upgAcct.failoverNewChat, true);
  assert.equal(upgAcct.cooldownMs, 0);

  for (const code of ["NEEDS_CONFIRMATION", "NO_VIDEO_RETURNED", "VIDEO_DOWNLOAD_FAILED"]) {
    const r = classifyDoubaoAccountFailure(code, "video message");
    assert.equal(r.affectsAccount, false, `${code} must not penalize account`);
    assert.equal(r.cooldownMs, 0);
  }

  // 验证异步三阶段：pending 消息（isGenerating=false）绝不误判为 TEXT_ONLY_REPLY，直到推送新视频
  const bridge = new DoubaoBridge({ port: 9994, autoLaunch: false });
  let tick = 0;
  const fakeVideo = {
    key: "vid:v0269test",
    videoId: "v0269test",
    url: "https://v26-vdl.doubao.com/x/tos-cn-v-9ecd54/test/?lr=unwatermarked&download=true",
    unwatermarked: true,
    unwatermarkedUrl: "https://v26-vdl.doubao.com/x/tos-cn-v-9ecd54/test/?lr=unwatermarked&download=true",
    watermarkedUrl: "",
    width: 1280,
    height: 720,
    durationSec: 4.065,
    candidates: [],
  };
  bridge.collectVideos = async () => (tick >= 5 ? [fakeVideo] : []);
  bridge.getTurnSnapshot = async () => {
    tick++;
    if (tick < 5) {
      return {
        receiveCount: 2,
        sendCount: 2,
        isGenerating: false,
        hasActionBar: false,
        latestReply: "本次使用 Seedance 2.0 Mini 生成，大约需要 1-3 分钟。视频生成好后，我会主动发送给你。",
        hasImageContent: false,
        hasLoadedGenImage: false,
        hasImageSkeleton: false,
        hasVideoPending: true,
        hasVideoConfirmPrompt: false,
        hasVerification: false,
        toastError: "",
        conversationId: "38459018149090050",
        conversationTitle: "秋叶落水",
      };
    }
    return {
      receiveCount: 3,
      sendCount: 2,
      isGenerating: false,
      hasActionBar: false,
      latestReply: "你的视频生成好了。",
      hasImageContent: false,
      hasLoadedGenImage: false,
      hasImageSkeleton: false,
      hasVideoPending: false,
      hasVideoConfirmPrompt: false,
      hasVerification: false,
      toastError: "",
      conversationId: "38459018149090050",
      conversationTitle: "秋叶落水",
    };
  };
  const res = await bridge.waitForVideoTurnResult([], 1, { timeoutMs: 10000, pollMs: 10 });
  assert.equal(res.ok, true);
  assert.equal(res.kind, "video");
  assert.equal(res.video.videoId, "v0269test");
  assert.equal(res.video.unwatermarked, true);
  assert.ok(res.pendingReply.includes("大约需要 1-3 分钟"));
});

test("doubao-media sanitizeConversationTitle, resolveVideoModelLabel and failoverCount preservation", async () => {
  const { sanitizeConversationTitle } = await import("../src-tauri/resources/doubao-media/lib/bridge.mjs");
  const {
    resolveVideoModelLabel,
    runDoubaoVideo,
  } = await import("../src-tauri/resources/doubao-media/doubao_media.mjs");

  // 过滤豆包首页默认占位标题并剥离 "- 豆包" 后缀
  assert.equal(sanitizeConversationTitle("豆包"), "");
  assert.equal(sanitizeConversationTitle("豆包 - 字节跳动旗下 AI 智能助手"), "");
  assert.equal(sanitizeConversationTitle("Doubao"), "");
  assert.equal(sanitizeConversationTitle("   "), "");
  assert.equal(sanitizeConversationTitle("可颂盲盒公仔视频生成 - 豆包"), "可颂盲盒公仔视频生成");
  assert.equal(sanitizeConversationTitle("秋叶落水动画"), "秋叶落水动画");

  // 友好展示模型名映射（修复确认续接分支返回 model ID 的问题）
  assert.equal(resolveVideoModelLabel("seedance-2.0-fast"), "Seedance 2.0 Fast");
  assert.equal(resolveVideoModelLabel("seedance-2.0-mini"), "Seedance 2.0 Mini");
  assert.equal(resolveVideoModelLabel("seedance-2.5"), "Seedance 2.5");
  assert.equal(resolveVideoModelLabel("auto"), "Seedance 2.0 Mini");
  assert.equal(resolveVideoModelLabel(""), "Seedance 2.0 Mini");

  // downloadExisting=true 时不要求 prompt，但必校验 conversationId
  await assert.rejects(
    () => runDoubaoVideo({ downloadExisting: true }),
    (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "MISSING_CONVERSATION_ID",
  );
});

test("doubao-media async isDoubaoProcessRunning and local boot log timestamp format", async () => {
  const { isDoubaoProcessRunning } = await import("../src-tauri/resources/doubao-media/lib/bridge.mjs");
  const { formatLocalTimestamp } = await import("../src-tauri/resources/doubao-media/service_manager.mjs");

  const pending = isDoubaoProcessRunning(65432, "/nonexistent/wishbox-isolated-profile-xyz");
  assert.ok(pending instanceof Promise, "isDoubaoProcessRunning 必须为异步函数并返回 Promise");
  const running = await pending;
  assert.equal(running, false);

  const sample = new Date(2026, 11, 8, 9, 5, 7);
  assert.equal(formatLocalTimestamp(sample), "2026-12-08 09:05:07");
});

test("doubao-media blocks paused accounts before CDP in mode A/B and skips queued paused accounts in mode C", async () => {
  const poolMod = await import("../src-tauri/resources/doubao-media/doubao_account_pool.mjs");
  const mediaMod = await import("../src-tauri/resources/doubao-media/doubao_media.mjs");
  const tmpData = fs.mkdtempSync(path.join(os.tmpdir(), "wishbox-pause-guard-test-"));
  const prevData = process.env.DOUBAO_MEDIA_DATA_DIR;
  const prevPort = process.env.DOUBAO_CDP_PORT;
  try {
    process.env.DOUBAO_MEDIA_DATA_DIR = tmpData;
    // 使用未占用的冷门端口，避免命中本机正在运行的真实 9226 工位导致候选过滤偏移
    process.env.DOUBAO_CDP_PORT = "59226";
    const acc2 = poolMod.addDoubaoAccount({ label: "二号工位", cdpPort: 59227 }).account;

    // 绑定会话到 default 并将其标为 needs_verify
    mediaMod.upsertSessionLedger({
      conversationId: "conv_paused_verify_1",
      title: "验证拦截测试",
      accountId: "default",
      accountLabel: "主账号 #1",
      cdpPort: 59226,
    });
    poolMod.recordAccountFailure("default", {
      errorCode: "VERIFICATION_REQUIRED",
      errorMessage: "安全验证弹窗",
    });
    const failsBefore = poolMod.getAccountById("default").failCount;

    // 模式 A（续接图 / 续接纯文字 / 回捞视频）：连 CDP 前直接快速抛出 VERIFICATION_REQUIRED，且不重复累加 failCount
    await assert.rejects(
      () => mediaMod.runDoubaoImage({ prompt: "继续修图", conversationId: "conv_paused_verify_1" }),
      (err: { structured?: { errorCode?: string; accountId?: string } }) =>
        err?.structured?.errorCode === "VERIFICATION_REQUIRED" && err?.structured?.accountId === "default",
    );
    await assert.rejects(
      () => mediaMod.continueDoubaoConversation({ conversationId: "conv_paused_verify_1", prompt: "纯文字", expectImage: false }),
      (err: { structured?: { errorCode?: string; accountId?: string } }) =>
        err?.structured?.errorCode === "VERIFICATION_REQUIRED" && err?.structured?.accountId === "default",
    );
    await assert.rejects(
      () => mediaMod.runDoubaoVideo({ prompt: "继续视频", conversationId: "conv_paused_verify_1" }),
      (err: { structured?: { errorCode?: string; accountId?: string } }) =>
        err?.structured?.errorCode === "VERIFICATION_REQUIRED" && err?.structured?.accountId === "default",
    );
    await assert.rejects(
      () => mediaMod.fetchDoubaoVideo({ conversationId: "conv_paused_verify_1" }),
      (err: { structured?: { errorCode?: string; accountId?: string } }) =>
        err?.structured?.errorCode === "VERIFICATION_REQUIRED" && err?.structured?.accountId === "default",
    );

    // 模式 B（显式 accountId / sameChat）：同样在连 CDP 前拦截 needs_verify、login_required 与 disabled
    await assert.rejects(
      () => mediaMod.runDoubaoImage({ prompt: "测试", accountId: "default" }),
      (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "VERIFICATION_REQUIRED",
    );
    await assert.rejects(
      () => mediaMod.runDoubaoImage({ prompt: "测试", sameChat: true }),
      (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "VERIFICATION_REQUIRED",
    );
    assert.equal(poolMod.getAccountById("default").failCount, failsBefore, "前置拦截不应重复累加 failCount");

    poolMod.recordAccountFailure(acc2.id, { errorCode: "LOGIN_REQUIRED", errorMessage: "未登录" });
    await assert.rejects(
      () => mediaMod.runDoubaoImage({ prompt: "测试", accountId: acc2.id }),
      (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "LOGIN_REQUIRED",
    );
    poolMod.updateDoubaoAccount({ id: acc2.id, enabled: false });
    await assert.rejects(
      () => mediaMod.runDoubaoVideo({ prompt: "测试", accountId: acc2.id }),
      (err: { structured?: { errorCode?: string } }) => err?.structured?.errorCode === "ACCOUNT_DISABLED",
    );

    // 模式 C：排队等待期间账号被前序任务标为 needs_verify 时，execCore 复查并无缝 failover 到下一候选，不撞 CDP
    poolMod.updateDoubaoAccount({ id: acc2.id, enabled: true });
    poolMod.resetAccountCooldown({ all: true });
    const attempted: string[] = [];
    await assert.rejects(
      () =>
        mediaMod.runDoubaoImage({
          prompt: "自动池排队复查",
          out: path.join(tmpData, "out.png"),
          runInAccountQueue: async (accId: string, fn: () => Promise<unknown>) => {
            attempted.push(accId);
            // 模拟在排队期间前序任务将当前账号标为 needs_verify
            poolMod.recordAccountFailure(accId, {
              errorCode: "VERIFICATION_REQUIRED",
              errorMessage: "排队期间触发验证",
            });
            return await fn();
          },
        }),
      (err: { structured?: { errorCode?: string; failoverCount?: number } }) =>
        err?.structured?.errorCode === "VERIFICATION_REQUIRED" && err?.structured?.failoverCount === 2,
    );
    assert.equal(attempted.length, 2, "首个账号排队期间暂停后应无缝切到第二个候选复查");
    assert.deepEqual([...attempted].sort(), ["default", acc2.id].sort());
  } finally {
    if (prevData === undefined) delete process.env.DOUBAO_MEDIA_DATA_DIR;
    else process.env.DOUBAO_MEDIA_DATA_DIR = prevData;
    if (prevPort === undefined) delete process.env.DOUBAO_CDP_PORT;
    else process.env.DOUBAO_CDP_PORT = prevPort;
    fs.rmSync(tmpData, { recursive: true, force: true });
  }
});
