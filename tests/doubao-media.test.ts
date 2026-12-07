import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  arkKeyBadge,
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
