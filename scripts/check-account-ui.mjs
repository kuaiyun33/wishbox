import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { join, resolve, sep } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { setTimeout as wait } from "node:timers/promises";
// Only the local build is served. No native IPC, user account or OAuth endpoint is accessed.
const root = resolve(fileURLToPath(new URL("../dist/", import.meta.url)));
const server = createServer(async (req, res) => {
  const f = resolve(
    root,
    new URL(req.url, "http://localhost").pathname.slice(1) || "index.html",
  );
  if (!f.startsWith(root + sep)) {
    res.writeHead(404).end();
    return;
  }
  try {
    res.setHeader(
      "Content-Type",
      {
        js: "text/javascript",
        css: "text/css",
        html: "text/html",
        svg: "image/svg+xml",
        png: "image/png",
      }[f.split(".").at(-1)] || "application/octet-stream",
    );
    res.end(await readFile(f));
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const profile = await mkdtemp(join(tmpdir(), "wishbox-test-chrome-"));
const chrome = spawn(
  process.env.CHROME_BIN ||
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  [
    "--headless=new",
    "--remote-debugging-port=0",
    "--no-first-run",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--disable-extensions",
    "--user-data-dir=" + profile,
    "about:blank",
  ],
  { stdio: "ignore" },
);
const mock = () => {
  const day = "2026-12-04T00:00:00Z";
  const now = Date.now() / 1000;
  const profile = {
    id: "fixture-codex",
    alias: "合成 Codex 账号",
    note: "fixture note",
    enabled: true,
    priority: 10,
    cooldownUntil: null,
    quotaRule: { hourlyLimit: null, dailyLimit: null, cooldownMinutes: 10 },
    summary: {
      email: "codex-fixture@example.invalid",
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
    apiConfig: {
      providerId: "fixture",
      baseUrl: "https://example.invalid/v1",
      model: "fixture-model",
      wireApi: "responses",
    },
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
    routeHealth: {
      consecutiveFailures: 0,
      activeConnections: 0,
      lastRouteAt: null,
      lastStatus: null,
      lastError: null,
      cooldownReason: null,
    },
    createdAt: day,
    updatedAt: day,
  };
  const acSettings = {
    codexHome: null,
    currentProfileId: null,
    autoSwitchEnabled: false,
    probeProxy: { enabled: false, url: "" },
    autoTokenRefreshEnabled: false,
    autoRefreshIntervalSecs: 120,
    backgroundTokenRefreshEnabled: false,
    backgroundTokenRefreshIntervalSecs: 300,
    tokenRefreshThresholdSecs: 600,
    autoProbeEnabled: false,
    autoProbeIntervalSecs: 900,
    routing: {
      listenHost: "127.0.0.1",
      port: 15722,
      enabled: false,
      riskConfirmed: false,
      appliedToCodex: false,
      mode: "auto",
      fixedProfileId: null,
      stickyTtlSecs: 120,
      logRetentionDays: 2,
      encryptedAccessKey: null,
    },
  };
  const agSettings = {
    autoRefreshEnabled: true,
    autoRefreshIntervalMins: 15,
    autoSyncUsage: false,
    restartAppOnSwitch: false,
    confirmBeforeSwitch: true,
    lowQuotaThreshold: 20,
  };
  const agProfile = {
    id: "fixture-ag",
    email: "ag-fixture@example.invalid",
    name: "合成 AG 账号",
    tags: ["Fixture"],
    notes: null,
    hasRefreshToken: true,
    tokenExpiryTimestamp: now + 3600,
    projectId: null,
    isGcpTos: null,
    quota: null,
    quotaError: null,
    disabled: false,
    disabledReason: null,
    disabledAt: null,
    usageUpdatedAt: null,
    createdAt: now,
    lastUsed: now,
    lastSwitchedAt: null,
  };
  const accountStore = {
    profiles: [profile],
    settings: acSettings,
    events: [{ ts: day, level: "info", message: "合成操作记录" }],
  };
  const agStore = {
    accounts: [agProfile],
    currentAccountId: null,
    settings: agSettings,
    events: [
      {
        id: "sample",
        timestamp: now,
        action: "fixture",
        summary: "合成 AG 记录",
        level: "info",
      },
    ],
    lastAutoRefreshAt: null,
    nextAutoRefreshAt: null,
    dataDir: "/fictional/data",
    importSources: {
      cockpitToolsAvailable: true,
      cockpitToolsAccountCount: 1,
      localDesktopAvailable: false,
      localIdeAvailable: false,
      appInstalled: false,
      ideInstalled: false,
    },
  };
  const agUsage = {
    settings: {
      customDataDir: null,
      effectiveDataDir: "/fictional/data",
      defaultDataDir: "/fictional/data",
      isCustomDataDir: false,
      rehydrate: {
        enabled: false,
        scriptInstalled: false,
        pythonAvailable: false,
        pythonCommand: null,
        pythonVersion: null,
        hooksConfigPath: "/fictional/hooks",
        scriptPath: "/fictional/script",
      },
    },
    summary: {
      scan: {
        dataDir: "/fictional/data",
        dataDirExists: true,
        scannedAt: day,
        scanDurationMs: 2,
        totalDbFiles: 80,
        cacheHits: 0,
        cacheMisses: 0,
        rpcCacheSessionsFound: 0,
        brainDirsFound: 0,
        cliSessionsFound: 0,
        warnings: [],
      },
      filters: {
        preset: "30d",
        from: null,
        to: null,
        granularity: "day",
        model: "",
        workspace: "",
        kind: "",
        search: "",
        tzOffsetMinutes: 0,
      },
      catalog: { models: [], workspaces: [], minDate: null, maxDate: null },
      kpi: {
        exact: {
          inputTokens: 20,
          outputTokens: 30,
          thinkingTokens: 3,
          cacheReadTokens: 0,
          cacheWriteTokens: 0,
          totalTokens: 53,
        },
        estimated: {
          inputTokens: 0,
          outputTokens: 0,
          totalTokens: 0,
          estimatedTurnCount: 0,
        },
        totalConversations: 0,
        mainConversations: 0,
        swarmConversations: 0,
        subagentConversations: 0,
        desktopConversations: 0,
        cliConversations: 0,
        totalSteps: 0,
        totalTurns: 1,
        exactTurns: 1,
        estimatedTurns: 0,
        exactCoveragePercent: 100,
        activeDays: 1,
        avgExactTokensPerActiveDay: 53,
        avgExactTokensPerConversation: 0,
        estimatedCostUsd: 0,
        cacheSavingsUsd: 0,
      },
      timeSeries: [
        {
          bucketKey: "2026-12-04",
          label: "12/04",
          startDate: "2026-12-04",
          endDate: "2026-12-04",
          turnCount: 1,
          conversationCount: 1,
          exact: {
            inputTokens: 20,
            outputTokens: 30,
            thinkingTokens: 3,
            cacheReadTokens: 0,
            cacheWriteTokens: 0,
            totalTokens: 53,
          },
          estimatedTotalTokens: 0,
          estimatedCostUsd: 0,
        },
      ],
      heatmap: [],
      byModel: [],
      byWorkspace: [],
      byKind: [],
    },
    conversations: {
      items: [],
      totalItems: 85,
      page: 1,
      pageSize: 20,
      totalPages: 5,
      sort: "lastModifiedTime",
      order: "desc",
    },
  };
  const hotkeys = Object.fromEntries(
    ["capture", "recapture", "clipboard", "toggleResult"].map((slot) => [
      slot,
      { accelerator: null, registered: false, error: null },
    ]),
  );
  const settings = {
    hotkeys,
    snaptrans: null,
    warnings: [],
    loginItem: { enabled: false, status: "notRegistered", error: null },
    general: { showMenuBarIcon: true },
  };
  const browsers = [
    { bundleId: "test.browser.first", name: "合成浏览器甲", iconPngBase64: "" },
    {
      bundleId: "test.browser.second",
      name: "合成浏览器乙",
      iconPngBase64: "",
    },
  ];
  const browserBindings = {
    agreedBundleId: browsers[0].bundleId,
    httpsBundleId: browsers[0].bundleId,
    httpBundleId: browsers[0].bundleId,
    htmlBundleId: browsers[0].bundleId,
    htmlMismatch: false,
  };
  const nextIds = new Map();
  let next = 10;
  const cb = new Map();
  const listeners = new Map();
  const pendingNotices = [];
  const autoLoginState = {
    running: false,
    settings: {
      autoReauth: true,
      concurrency: 2,
      cooldownMinutes: 30,
      retryLimit: 5,
      joinApiPool: true,
      remindTwofaOnFirstLogin: true,
    },
    jobs: [],
    pending: [],
  };
  let autoLoginSaved = [
    {
      email: "saved-demo@example.invalid",
      profileId: "fixture-codex",
      enabled: true,
      hasPickupUrl: true,
      createdAt: Date.now() - 86400000,
      updatedAt: Date.now() - 3600000,
      lastLoginAt: Date.now() - 3600000,
      lastError: null,
      errorCode: null,
      failCount: 0,
      nextAttemptAt: null,
    },
    {
      email: "banned-saved@example.invalid",
      profileId: null,
      enabled: false,
      hasPickupUrl: false,
      createdAt: Date.now() - 86400000,
      updatedAt: Date.now() - 1800000,
      lastLoginAt: null,
      lastError: "账号已被删除、封禁或停用。该账号当前无法使用，请查看此前收到的通知，了解账号状态变更的时间和原因。" +
        "如果没有收到通知，请检查邮件是否被归类到其他文件夹。联系支持团队时，请提供遇到问题的时间、页面提示和相关的请求编号。" +
        "如果你认为这是错误，请通过我们的帮助中心 help.openai.com 联系我们。",
      errorCode: "banned",
      lastScreenshotPath: "/tmp/fixture-auto-login-banned.png",
      failCount: 3,
      nextAttemptAt: null,
    },
  ];
  window.__fixture = {
    calls: [],
    unknown: [],
    triggerAutoLoginPending(email = "batch-need@example.invalid") {
      const jobId = "job-pending-1";
      const req = {
        jobId,
        email,
        hasPickupUrl: false,
        reason: "需要邮箱验证码",
        requestedAt: Date.now(),
      };
      autoLoginState.running = true;
      autoLoginState.pending = [req];
      autoLoginState.jobs = [
        ...autoLoginState.jobs.filter((j) => j.id !== jobId),
        {
          id: jobId,
          email,
          reason: "manual",
          status: "pending",
          phase: "email-code",
          message: "需要邮箱验证码",
          error: null,
          errorCode: null,
          account: null,
          startedAt: Date.now(),
          finishedAt: null,
        },
      ];
      this.fire("codex-auto-login://state", structuredClone(autoLoginState));
      this.fire("codex-auto-login://pending", structuredClone(req));
    },
    triggerAutoLoginFailedWithScreenshot(email = "banned-demo@example.invalid") {
      const jobId = "job-failed-shot-1";
      const shotPath = "/tmp/fixture-auto-login-banned.png";
      autoLoginState.running = false;
      autoLoginState.jobs = [
        ...autoLoginState.jobs.filter((j) => j.id !== jobId),
        {
          id: jobId,
          email,
          reason: "manual",
          status: "failed",
          phase: "failed",
          message: "账号被封禁或停用",
          error: "账号已被删除、封禁或停用（account_deactivated）：身份验证错误 你没有账户，因为该账户已被删除或停用。如果你认为这是错误，请通过我们的帮助中心 help.openai.com 联系我们。",
          errorCode: "banned",
          screenshotPath: shotPath,
          diagnosticSummary: "error_code=account_deactivated · request_id=549c46f4-1700-48ee-870f-44afbe40f136",
          account: null,
          startedAt: Date.now() - 4000,
          finishedAt: Date.now(),
        },
      ];
      this.fire("codex-auto-login://state", structuredClone(autoLoginState));
    },
    postSnaptransNotice(message) {
      pendingNotices.push(message);
      this.fire("snaptrans://notice", null);
    },
    setAntigravityTier(tier) {
      agProfile.quota = tier
        ? { models: [], lastUpdated: now, isForbidden: false, subscriptionTier: tier, credits: [] }
        : null;
      this.fire("antigravity://accounts-updated", null);
    },
    setResetAllowance(remaining) {
      accountStore.profiles = accountStore.profiles.filter(item => item.id !== "fixture-reset");
      if (remaining !== "remove") {
        accountStore.profiles.push({
          ...profile,
          id: "fixture-reset",
          alias: "合成重置券账号",
          apiConfig: null,
          usage: {
            ...profile.usage,
            availableResetCount: 1,
            detectedLimits: [100, 2, 4].map((remainingPercent) => ({
              window: "1周", used: null, limit: null, remaining: null,
              usedPercent: null, remainingPercent, resetAt: day, label: null,
            })),
          },
          usageResetSafety: {
            thresholdPercent: 10,
            lowestRemainingPercent: remaining,
            blockedReason: remaining === null ? "无法确认当前剩余额度，请先探测额度" :
              remaining >= 10 ? `最低剩余额度为 ${remaining}%，未低于 10%，不能使用重置券` : null,
          },
        });
      }
      this.fire("accounts-updated", null);
    },
    setCodexCount(count) {
      accountStore.profiles = Array.from({ length: count }, (_, i) => ({
        ...profile,
        id: `footer-codex-${i + 1}`,
        alias: `分页测试账号 ${i + 1}`,
      }));
    },
    fire: (name, payload) => {
      for (const callback of listeners.get(name) || [])
        cb.get(callback)?.({ event: name, id: nextIds.get(callback), payload });
    },
  };
  const codexServiceEmptyUsage = {
    requestCount: 0,
    successCount: 0,
    failureCount: 0,
    totalLatencyMs: 0,
    totalFirstResponseMs: 0,
    firstResponseSamples: 0,
    totalOutputGenerationMs: 0,
    speedOutputTokens: 0,
    inputTokens: 0,
    outputTokens: 0,
    totalTokens: 0,
    cachedTokens: 0,
    reasoningTokens: 0,
    estimatedCostUsd: 0,
  };
  const codexServiceState = {
    collection: {
      enabled: false,
      port: 1455,
      apiKey: "sk-wb-mock-primary-key-0001",
      apiKeys: [
        {
          id: "primary",
          label: "默认密钥",
          key: "sk-wb-mock-primary-key-0001",
          inheritAccountPool: true,
          accountPoolId: null,
          accountIds: [],
          priorityAccountIds: [],
          modelPrefix: null,
          allowedModels: [],
          excludedModels: [],
          maxReasoningEffort: null,
          tokenLimit: null,
          tokenUsed: 0,
          enabled: true,
          createdAt: Date.now(),
          updatedAt: Date.now(),
          lastUsedAt: null,
        },
      ],
      accountPools: [],
      accessScope: "localhost",
      clientBaseUrlHost: "127.0.0.1",
      upstreamProxyUrl: null,
      routingStrategy: "auto",
      customRoutingRules: [],
      accountModelRules: [],
      accountQuotaFloors: {},
      accountSpeeds: {},
      accountConcurrencyLimits: {},
      modelAliases: [],
      excludedModels: [],
      modelPricingVersion: 1,
      modelPricings: [],
      debugLogs: false,
      requestPayloadLogging: false,
      immediateSseResponse: false,
      maxConcurrentImageRequests: 1,
      maxAccountConcurrency: 0,
      accountConcurrencyWaitMs: 0,
      sessionAffinity: true,
      sessionAffinityTtlMs: 3600000,
      maxRetryCredentials: 3,
      maxRetryIntervalMs: 500,
      timeouts: {
        upstreamConnectTimeoutMs: 20000,
        streamOpenTimeoutMs: 180000,
        streamIdleTimeoutMs: 180000,
        requestTimeoutMs: 600000,
      },
      activeTimeoutPresetId: "long_wait",
      disableCooling: false,
      restrictFreeAccounts: false,
      accountIds: [],
      pausedAccountIds: [],
      desktopCapsuleEnabled: true,
      restartCodexOnTakeover: true,
      logRetentionDays: 30,
      createdAt: Date.now(),
      updatedAt: Date.now(),
    },
    running: false,
    activeConnections: 0,
    baseUrl: "http://127.0.0.1:1455/v1",
    lanBaseUrl: null,
    modelIds: ["gpt-5.4", "gpt-5.4-mini", "gpt-5.3-codex"],
    modelIdsByKey: { primary: ["gpt-5.4", "gpt-5.4-mini", "gpt-5.3-codex"] },
    modelPricingPresets: [
      { modelId: "gpt-5.4", inputUsdPerMillion: 2.5, outputUsdPerMillion: 15.0, cachedInputUsdPerMillion: 0.25 },
    ],
    lastError: null,
    defaultProfile: {
      codexHome: "/tmp/.codex",
      attached: false,
      configAttached: false,
      authAttached: false,
      modelProvider: null,
      baseUrl: null,
      expectedBaseUrl: "http://127.0.0.1:1455/v1",
      hasBackup: false,
      diagnostics: ["config.toml 当前未指向 Wishbox Codex 服务"],
    },
    quotaOverview: {
      totalAccounts: 0,
      availableAccounts: 0,
      inactiveAccounts: 0,
      pausedAccounts: 0,
      quotaLimitedAccounts: 0,
      coolingAccounts: 0,
      abnormalAccounts: 0,
      fiveHourRemainingPercent: 86,
      weeklyRemainingPercent: 72,
      plans: [],
    },
    accountHealth: [],
    desktopCapsule: {
      enabled: true,
      serviceRunning: false,
      active: false,
      desktopInstalled: true,
      desktopAppPath: "/Applications/ChatGPT.app",
      desktopRunning: false,
      cdpPort: null,
      connectedTargets: 0,
      injected: false,
      needsCdpRelaunch: false,
      lastPushedAt: null,
      lastError: null,
      fiveHourPercent: 86,
      weeklyPercent: 72,
      tokensPerSecond: 64.2,
      cacheHitRate: 78.4,
      sampleRequests: 2,
      currentThreadId: null,
    },
    dailyStats: {
      since: 0,
      until: Date.now(),
      updatedAt: Date.now(),
      totals: { ...codexServiceEmptyUsage },
      accounts: [],
      models: [],
      apiKeys: [],
      trend: [],
      trendHourly: true,
    },
  };
  const modelPricingState = {
    items: [
      {
        modelId: "gpt-5.4",
        displayName: "GPT-5.4",
        inputCostPerMillion: "2.5",
        outputCostPerMillion: "15",
        cacheReadCostPerMillion: "0.25",
        cacheCreationCostPerMillion: "0",
        builtin: true,
        updatedAtMs: Date.now(),
      },
      {
        modelId: "claude-sonnet-4-5",
        displayName: "Claude Sonnet 4.5",
        inputCostPerMillion: "3",
        outputCostPerMillion: "15",
        cacheReadCostPerMillion: "0.3",
        cacheCreationCostPerMillion: "3.75",
        builtin: true,
        updatedAtMs: Date.now(),
      },
    ],
    refreshIntervalMinutes: 180,
    lastSyncedAtMs: null,
    lastSyncSource: null,
  };
  window.isTauri = true;
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { label: "main" },
    },
    transformCallback: (callback) => {
      const id = ++next;
      cb.set(id, callback);
      return id;
    },
    unregisterCallback: (id) => cb.delete(id),
    invoke: async (cmd, args) => {
      window.__fixture.calls.push([cmd, args]);
      switch (cmd) {
        case "plugin:event|listen": {
          const id = ++next;
          nextIds.set(args.handler, id);
          (
            listeners.get(args.event) ||
            listeners.set(args.event, []).get(args.event)
          ).push(args.handler);
          return id;
        }
        case "plugin:event|unlisten": {
          const ids = listeners.get(args.event) || [];
          listeners.set(
            args.event,
            ids.filter((id) => nextIds.get(id) !== args.eventId),
          );
          return null;
        }
        case "settings_load":
          return settings;
        case "nearby_settings":
          return { profile: null, receiveFolder: "" };
        case "doubao_media_get_alert":
          return {
            active: null, soundEnabled: false, totalAnomalyCount: 0,
            highestSeverity: null, summaryText: "", lastDismissReason: null, updatedAt: day,
          };
        case "settings_take_snaptrans_notices":
          return pendingNotices.splice(0);
        case "snaptrans_permission":
          return { granted: true };
        case "browser_read":
          return { browsers, bindings: { ...browserBindings } };
        case "browser_read_bindings":
          return { ...browserBindings };
        case "browser_select_default":
          Object.assign(browserBindings, {
            agreedBundleId: null,
            httpsBundleId: args.bundleId,
            httpBundleId: null,
            htmlBundleId: null,
            htmlMismatch: true,
          });
          return {
            requestedBundleId: args.bundleId,
            applied: false,
            bindings: { ...browserBindings },
            warning: null,
          };
        case "accounts_get_store":
          return structuredClone(accountStore);
        case "accounts_load_codex_config_files":
          return {
            codexHome: "/fictional/codex",
            authJson: { path: "/fictional/codex/auth.json", exists: true, content: "{}" },
            configToml: { path: "/fictional/codex/config.toml", exists: true, content: "# fixture" },
          };
        case "accounts_save_auto_settings":
          return null;
        case "accounts_scan_codex_home":
          return {
            codexHome: "/fictional/codex",
            exists: true,
            hasAuth: false,
            currentAuth: null,
            migratable: [],
            excluded: [],
          };
        case "accounts_codex_oauth_pending":
          return null;
        case "accounts_is_codex_process_running":
          return true;
        case "accounts_switch_profile":
          return { message: "合成账号已切换" };
        case "accounts_probe_usage":
          return { status: "ok", message: "合成额度已探测" };
        case "accounts_consume_usage_reset": {
          const target = accountStore.profiles.find(item => item.id === args.profileId);
          if (target?.id !== "fixture-reset" || target.usageResetSafety.blockedReason) {
            throw "测试拒绝不符合门槛的重置";
          }
          target.usage.availableResetCount = 0;
          return { outcome: "reset" };
        }
        case "accounts_add_auth_json_profile": {
          for (const [index, text] of args.documents.entries()) {
            accountStore.profiles.push({
              ...profile,
              id: `fixture-json-${index}`,
              alias: JSON.parse(text).name,
              apiConfig: null,
            });
          }
          return { added: args.documents.length, updated: 0 };
        }
        case "accounts_add_api_profile": {
          accountStore.profiles.push({
            ...profile,
            id: "fixture-2",
            alias: args.alias,
          });
          return { added: 1, updated: 0 };
        }
        case "accounts_update_profile_details": {
          const found = accountStore.profiles.find(
            (p) => p.id === args.profileId,
          );
          if (found)
            Object.assign(found, {
              alias: args.alias,
              note: args.note,
              enabled: args.enabled,
            });
          return null;
        }
        case "antigravity_accounts_snapshot":
          return structuredClone(agStore);
        case "antigravity_launch_app":
        case "antigravity_open_url":
          return null;
        case "antigravity_save_settings":
          Object.assign(agSettings, args.settings);
          return structuredClone(agSettings);
        case "antigravity_sync_token_usage":
        case "antigravity_query_token_usage": {
          const bundle = structuredClone(agUsage);
          bundle.conversations.page = args.query.page;
          return bundle;
        }
        case "antigravity_get_token_usage_settings":
          return agUsage.settings;
        case "antigravity_oauth_cancel":
          return null;
        case "antigravity_switch_account":
          agStore.currentAccountId = args.accountId;
          return {
            account: agProfile,
            restarted: args.restartApp,
            warning: null,
          };
        case "antigravity_clear_events":
          agStore.events = [];
          return null;
        case "antigravity_delete_accounts":
          agStore.accounts = [];
          return null;
        case "antigravity_update_account_meta":
          Object.assign(agProfile, {
            name: args.name,
            notes: args.notes,
            tags: args.tags,
          });
          return structuredClone(agProfile);
        case "codex_service_get_state":
          return structuredClone(codexServiceState);
        case "codex_service_toggle_enabled":
          codexServiceState.collection.enabled = Boolean(args.enabled);
          codexServiceState.running = Boolean(args.enabled);
          codexServiceState.desktopCapsule.serviceRunning = Boolean(args.enabled);
          codexServiceState.desktopCapsule.active = Boolean(args.enabled && codexServiceState.collection.desktopCapsuleEnabled);
          codexServiceState.desktopCapsule.injected = codexServiceState.desktopCapsule.active;
          return structuredClone(codexServiceState);
        case "codex_service_set_desktop_capsule":
          codexServiceState.collection.desktopCapsuleEnabled = Boolean(args.enabled);
          codexServiceState.desktopCapsule.enabled = Boolean(args.enabled);
          codexServiceState.desktopCapsule.active = Boolean(codexServiceState.running && args.enabled);
          codexServiceState.desktopCapsule.injected = codexServiceState.desktopCapsule.active;
          return structuredClone(codexServiceState);
        case "codex_service_set_restart_on_takeover":
          codexServiceState.collection.restartCodexOnTakeover = args.enabled;
          return null;
        case "codex_service_append_members": {
          const added = [];
          const skipped = [];
          for (const id of args.accountIds || []) {
            if (codexServiceState.collection.accountIds.includes(id)) {
              skipped.push(id);
            } else {
              codexServiceState.collection.accountIds.push(id);
              added.push(id);
            }
          }
          codexServiceState.quotaOverview.totalAccounts = codexServiceState.collection.accountIds.length;
          codexServiceState.quotaOverview.availableAccounts = codexServiceState.collection.accountIds.length;
          codexServiceState.quotaOverview.plans = codexServiceState.collection.accountIds.length > 0
            ? [{
                plan: "PLUS",
                count: codexServiceState.collection.accountIds.length,
                availableCount: codexServiceState.collection.accountIds.length,
                fiveHourRemainingPercent: 86,
                weeklyRemainingPercent: 72,
              }]
            : [];
          return {
            state: structuredClone(codexServiceState),
            addedAccountIds: added,
            skippedAccountIds: skipped,
            message: added.length ? `已将 ${added.length} 个账号加入 Codex 服务账号池` : "已在池中",
          };
        }
        case "codex_service_get_account_api_detail": {
          const inPool = codexServiceState.collection.accountIds.includes(args.accountId);
          return {
            accountId: args.accountId,
            inPool,
            paused: false,
            serviceRunning: codexServiceState.running,
            serviceBaseUrl: codexServiceState.baseUrl,
            health: inPool
              ? {
                  accountId: args.accountId,
                  alias: "合成账号",
                  email: "demo@example.invalid",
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
                  fiveHourRemainingPercent: 86,
                  weeklyRemainingPercent: 72,
                }
              : null,
            quotaFloors: { hourlyPercent: null, weeklyPercent: null },
            concurrencyLimit: null,
            speedTier: null,
            excludedModels: [],
            customRule: { accountId: args.accountId, priority: 100, weight: 100, isBackup: false, isPreferred: false },
            namedPoolLabels: [],
            scopedApiKeyLabels: ["默认密钥"],
            statsToday: { ...codexServiceEmptyUsage },
            statsAll: { ...codexServiceEmptyUsage },
            recentLogs: [],
          };
        }
        case "codex_service_preview_claude_code":
          return {
            path: "/tmp/.claude/settings.json",
            applied: false,
            hasBackup: false,
            baseUrl: "http://127.0.0.1:1455",
            apiKeyLabel: "默认密钥",
            changes: { ANTHROPIC_BASE_URL: "http://127.0.0.1:1455" },
          };
        case "codex_service_query_stats":
          return structuredClone(codexServiceState.dailyStats);
        case "codex_service_query_logs":
          return { items: [], total: 0, page: 1, pageSize: 20, totalPages: 1 };
        case "codex_service_create_api_key":
          codexServiceState.collection.apiKeys.push({
            id: "key_mock_" + (codexServiceState.collection.apiKeys.length + 1),
            label: args.label || "新密钥",
            key: "sk-wb-mock-generated-key",
            inheritAccountPool: true,
            accountPoolId: null,
            accountIds: [],
            priorityAccountIds: [],
            modelPrefix: null,
            allowedModels: [],
            excludedModels: [],
            maxReasoningEffort: null,
            tokenLimit: null,
            tokenUsed: 0,
            enabled: true,
            createdAt: Date.now(),
            updatedAt: Date.now(),
            lastUsedAt: null,
          });
          return structuredClone(codexServiceState);
        case "codex_service_reprice_logs":
          return 0;
        case "codex_service_update_default_speed":
          codexServiceState.collection.defaultSpeedTier = args.speedTier || "standard";
          return structuredClone(codexServiceState);
        case "codex_service_apply_codex_takeover":
          codexServiceState.collection.enabled = true;
          codexServiceState.running = true;
          codexServiceState.defaultProfile.attached = true;
          codexServiceState.defaultProfile.hasBackup = true;
          return structuredClone(codexServiceState);
        case "codex_service_restore_codex_takeover":
          codexServiceState.defaultProfile.attached = false;
          codexServiceState.defaultProfile.hasBackup = false;
          return structuredClone(codexServiceState);
        case "codex_service_save_members":
          codexServiceState.collection.accountIds = [...(args.accountIds || [])];
          if (args.restrictFreeAccounts != null) {
            codexServiceState.collection.restrictFreeAccounts = Boolean(args.restrictFreeAccounts);
          }
          codexServiceState.quotaOverview.totalAccounts = codexServiceState.collection.accountIds.length;
          codexServiceState.quotaOverview.availableAccounts = codexServiceState.collection.accountIds.length;
          return structuredClone(codexServiceState);
        case "codex_service_recover_accounts":
          return structuredClone(codexServiceState);
        case "codex_service_launch_cli":
          return {
            command: `OPENAI_BASE_URL='${codexServiceState.baseUrl}' OPENAI_API_KEY='${codexServiceState.collection.apiKey}' codex`,
            baseUrl: codexServiceState.baseUrl,
            workingDir: args.input?.workingDir || "/tmp",
            keyLabel: "默认密钥",
            launched: Boolean(args.input?.openTerminal),
          };
        case "model_pricing_list": {
          const sorted = [...modelPricingState.items].sort((a, b) =>
            Number(a.builtin) - Number(b.builtin) || a.modelId.localeCompare(b.modelId),
          );
          return {
            items: structuredClone(sorted),
            total: sorted.length,
            refreshIntervalMinutes: modelPricingState.refreshIntervalMinutes,
            lastSyncedAtMs: modelPricingState.lastSyncedAtMs,
            lastSyncSource: modelPricingState.lastSyncSource,
          };
        }
        case "model_pricing_save": {
          const input = args.input;
          const id = String(input.modelId || "").trim().toLowerCase();
          const row = {
            modelId: id,
            displayName: String(input.displayName || id).trim() || id,
            inputCostPerMillion: String(input.inputCostPerMillion ?? "0"),
            outputCostPerMillion: String(input.outputCostPerMillion ?? "0"),
            cacheReadCostPerMillion: String(input.cacheReadCostPerMillion ?? "0"),
            cacheCreationCostPerMillion: String(input.cacheCreationCostPerMillion ?? "0"),
            builtin: false,
            updatedAtMs: Date.now(),
          };
          const idx = modelPricingState.items.findIndex((i) => i.modelId === id);
          if (idx >= 0) modelPricingState.items[idx] = row;
          else modelPricingState.items.push(row);
          window.__fixture.fire("model-pricing://updated", null);
          return structuredClone(row);
        }
        case "model_pricing_delete": {
          const id = String(args.modelId || "").trim().toLowerCase();
          modelPricingState.items = modelPricingState.items.filter((i) => i.modelId !== id);
          window.__fixture.fire("model-pricing://updated", null);
          return true;
        }
        case "model_pricing_sync_catalog": {
          const syncedAtMs = Date.now();
          let added = 0;
          if (!modelPricingState.items.some((i) => i.modelId === "gemini-3.1-pro-preview")) {
            modelPricingState.items.push({
              modelId: "gemini-3.1-pro-preview",
              displayName: "Gemini 3.1 Pro Preview",
              inputCostPerMillion: "2",
              outputCostPerMillion: "12",
              cacheReadCostPerMillion: "0.2",
              cacheCreationCostPerMillion: "0",
              builtin: true,
              updatedAtMs: syncedAtMs,
            });
            added = 1;
          }
          modelPricingState.lastSyncedAtMs = syncedAtMs;
          modelPricingState.lastSyncSource = "models.dev";
          window.__fixture.fire("model-pricing://updated", null);
          return {
            source: "models.dev",
            updated: 0,
            added,
            skippedCustom: modelPricingState.items.filter((i) => !i.builtin).length,
            unchanged: modelPricingState.items.length - added,
            total: modelPricingState.items.length,
            syncedAtMs,
            codexLogsRepriced: 0,
          };
        }
        case "model_pricing_set_refresh_interval": {
          modelPricingState.refreshIntervalMinutes = Number(args.minutes) || 180;
          window.__fixture.fire("model-pricing://updated", null);
          return {
            refreshIntervalMinutes: modelPricingState.refreshIntervalMinutes,
            message: `已设为每${modelPricingState.refreshIntervalMinutes}分钟刷新`,
          };
        }
        case "accounts_auto_login_state":
          return structuredClone(autoLoginState);
        case "accounts_auto_login_saved_list":
          return structuredClone(autoLoginSaved);
        case "accounts_auto_login_save_batch":
        case "accounts_auto_login_batch": {
          const saveOnly = cmd === "accounts_auto_login_save_batch";
          const lines = String(args.text || "")
            .split(/\r?\n/)
            .map((l) => l.trim())
            .filter((l) => l && !l.startsWith("#"));
          const emails = lines.map((line, i) => line.split("----")[0] || `auto${i}@example.invalid`);
          for (const email of emails) {
            if ((saveOnly || args.save !== false) && !autoLoginSaved.some((r) => r.email === email)) {
              autoLoginSaved.unshift({
                email,
                profileId: null,
                enabled: !saveOnly,
                hasPickupUrl: false,
                createdAt: Date.now(),
                updatedAt: Date.now(),
                lastLoginAt: null,
                lastError: null,
                errorCode: null,
                failCount: 0,
                nextAttemptAt: null,
              });
            }
            if (saveOnly) continue;
            const savedRow = autoLoginSaved.find((row) => row.email === email);
            const twofaReminder = autoLoginState.settings.remindTwofaOnFirstLogin && !savedRow?.lastLoginAt;
            if (savedRow) savedRow.lastLoginAt = Date.now();
            autoLoginState.jobs.push({
              id: `job-${Date.now()}-${email}`,
              email,
              twofaReminder,
              reason: "manual",
              status: "success",
              phase: "done",
              message: `已保存到随心百宝：${email}`,
              error: null,
              errorCode: null,
              account: {
                profileId: `pid-${email}`,
                email,
                plan: "plus",
                hourlyRemaining: 96,
                weeklyRemaining: 84,
                joinedApiPool: args.joinApiPool !== false,
              },
              startedAt: Date.now(),
              finishedAt: Date.now(),
            });
          }
          if (!saveOnly) window.__fixture.fire("codex-auto-login://state", structuredClone(autoLoginState));
          return {
            saved: saveOnly || args.save !== false ? emails.length : 0,
            queued: saveOnly ? 0 : emails.length,
            errors: [],
            duplicates: [],
          };
        }
        case "accounts_auto_login_start_saved":
        case "accounts_auto_login_reauth": {
          autoLoginState.jobs.push({
            id: `job-reauth-${Date.now()}`,
            email: args.email,
            reason: cmd === "accounts_auto_login_reauth" ? "reauth" : "manual",
            status: "running",
            phase: "browser",
            message: "正在启动无痕登录窗口",
            error: null,
            errorCode: null,
            account: null,
            startedAt: Date.now(),
            finishedAt: null,
          });
          autoLoginState.running = true;
          window.__fixture.fire("codex-auto-login://state", structuredClone(autoLoginState));
          return structuredClone(autoLoginState);
        }
        case "accounts_auto_login_provide_code": {
          autoLoginState.pending = autoLoginState.pending.filter(
            (p) => p.email.toLowerCase() !== String(args.email || "").toLowerCase(),
          );
          autoLoginState.running = false;
          for (const job of autoLoginState.jobs) {
            if (job.email.toLowerCase() === String(args.email || "").toLowerCase() && job.status === "pending") {
              job.status = "success";
              job.phase = "done";
              job.message = `已保存到随心百宝：${job.email}`;
              job.account = {
                profileId: "pid-verified",
                email: job.email,
                plan: "plus",
                hourlyRemaining: 100,
                weeklyRemaining: 92,
                joinedApiPool: true,
              };
              job.finishedAt = Date.now();
            }
          }
          window.__fixture.fire("codex-auto-login://state", structuredClone(autoLoginState));
          return structuredClone(autoLoginState);
        }
        case "accounts_auto_login_cancel": {
          autoLoginState.running = false;
          autoLoginState.pending = [];
          for (const job of autoLoginState.jobs) {
            if (job.status === "running" || job.status === "queued" || job.status === "pending") {
              job.status = "failed";
              job.phase = "failed";
              job.error = "已取消";
              job.errorCode = "cancelled";
              job.finishedAt = Date.now();
            }
          }
          window.__fixture.fire("codex-auto-login://state", structuredClone(autoLoginState));
          return structuredClone(autoLoginState);
        }
        case "accounts_auto_login_remove": {
          autoLoginSaved = autoLoginSaved.filter((r) => r.email !== args.email);
          return structuredClone(autoLoginSaved);
        }
        case "accounts_auto_login_set_enabled": {
          const row = autoLoginSaved.find((r) => r.email === args.email);
          if (row) row.enabled = Boolean(args.enabled);
          return structuredClone(autoLoginSaved);
        }
        case "accounts_auto_login_save_settings": {
          Object.assign(autoLoginState.settings, args.settings || {});
          window.__fixture.fire("codex-auto-login://state", structuredClone(autoLoginState));
          return structuredClone(autoLoginState);
        }
        case "accounts_auto_login_read_screenshot":
          return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        case "accounts_auto_login_open_screenshot":
        case "accounts_auto_login_open_screenshots_dir":
          return null;
        case "doubao_media_get_state": {
          if (!window.__dmState) {
            window.__dmState = {
              config: {
                gatewayPort: 8787,
                cdpPort: 9226,
                enabled: false,
                stopOnExit: true,
                browserBin: "",
                nodeBin: "",
                pythonBin: "",
                ffmpegBin: "",
                defaultProjectRoot: "",
                arkBaseUrl: "https://ark.cn-beijing.volces.com/api/v3",
                arkAudioModel: "doubao-seed-audio-1-5-261128",
                arkImageModel: "doubao-seedream-5-5-261028",
                arkImageEnabled: false,
              },
              voiceCredentials: {
                hasVoiceApiKey: false,
                maskedVoiceApiKey: "",
                hasAppId: false,
                maskedAppId: "",
                hasAccessKey: false,
                maskedAccessKey: "",
                configured: false,
              },
              env: {
                engineDir: "/mock/resources/doubao-media",
                engineReady: true,
                dataDir: "/mock/doubao-media",
                profileDir: "/mock/doubao-media/chrome-profile",
                nodeBin: "/opt/homebrew/bin/node",
                nodeVersion: "v26.0.0",
                nodeReady: true,
                browserBin: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                browserName: "Google Chrome",
                browserReady: true,
                detectedBrowsers: [
                  { name: "Google Chrome", path: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" },
                ],
                pythonBin: "/usr/bin/python3",
                pythonPillowReady: true,
                ffmpegBin: "",
                ffmpegReady: false,
              },
              worker: {
                running: false,
                cdpAlive: false,
                loggedIn: null,
                mode: "stopped",
                port: 9226,
                cdpUrl: "http://127.0.0.1:9226",
                href: "",
                workerProcessCount: 0,
                visibleWindowCount: 0,
                personalDoubaoCount: 1,
                error: null,
              },
              gateway: {
                running: false,
                port: 8787,
                baseUrl: "http://127.0.0.1:8787",
                doubaoPending: 0,
                imageReady: false,
                imageRecoveryHint: null,
                defaultImageProvider: "doubao-cdp",
                defaultAudioProvider: "ark",
                defaultSpeechProvider: "ark",
                voicePresetCount: 14,
                sfxPresetCount: 15,
                stats: { startedAt: "", imagesOk: 3, audioOk: 2, speechOk: 1, errors: 0 },
              },
              arkPool: {
                strategy: "random",
                summary: { total: 1, enabled: 1, healthy: 1, coolingDown: 0, exhausted: 0, invalid: 0 },
                keys: [
                  {
                    id: "ark_mock01",
                    label: "主密钥 #1",
                    maskedKey: "ak-mock****00001",
                    enabled: true,
                    status: "healthy",
                    cooldownRemainingSec: 0,
                    successCount: 12,
                    failCount: 0,
                    consecutiveFails: 0,
                    lastUsedAt: "2026-12-06T10:00:00.000Z",
                    lastError: "",
                    lastHttpStatus: 200,
                    createdAt: "2026-12-01T00:00:00.000Z",
                  },
                ],
              },
              autostartEnabled: false,
              autostartPlistPath: "/Users/mock/Library/LaunchAgents/app.wishbox.doubao-media.plist",
              mcpClients: [
                { id: "antigravity", name: "Antigravity", serverName: "doubao-media", configPath: "~/.gemini/config/mcp_config.json", configExists: true, installed: false, pointsToCurrent: false, hasBackup: false },
                { id: "codex", name: "Codex", serverName: "doubao_media", configPath: "~/.codex/config.toml", configExists: true, installed: true, pointsToCurrent: true, hasBackup: true },
                { id: "claude_code", name: "Claude Code", serverName: "doubao-media", configPath: "~/.claude.json", configExists: false, installed: false, pointsToCurrent: false, hasBackup: false },
                { id: "claude_desktop", name: "Claude Desktop", serverName: "doubao-media", configPath: "~/Library/Application Support/Claude/claude_desktop_config.json", configExists: false, installed: false, pointsToCurrent: false, hasBackup: false },
                { id: "cursor", name: "Cursor", serverName: "doubao-media", configPath: "~/.cursor/mcp.json", configExists: false, installed: false, pointsToCurrent: false, hasBackup: false },
                { id: "vscode", name: "VS Code", serverName: "doubao-media", configPath: "~/Library/Application Support/Code/User/mcp.json", configExists: false, installed: false, pointsToCurrent: false, hasBackup: false },
              ],
              mcpCommand: "/opt/homebrew/bin/node /mock/resources/doubao-media/mcp_server.mjs",
              mcpScriptPath: "/mock/resources/doubao-media/mcp_server.mjs",
              cliScriptPath: "/mock/resources/doubao-media/media_cli.mjs",
              lastError: null,
              updatedAt: "2026-12-06T10:00:00.000Z",
            };
          }
          return structuredClone(window.__dmState);
        }
        case "doubao_media_start_all":
          window.__dmState.gateway.running = true;
          window.__dmState.gateway.imageReady = true;
          window.__dmState.worker.running = true;
          window.__dmState.worker.cdpAlive = true;
          window.__dmState.worker.loggedIn = true;
          window.__dmState.worker.mode = "headless";
          window.__dmState.worker.workerProcessCount = 5;
          return structuredClone(window.__dmState);
        case "doubao_media_stop_all":
          window.__dmState.gateway.running = false;
          window.__dmState.gateway.imageReady = false;
          window.__dmState.worker.running = false;
          window.__dmState.worker.cdpAlive = false;
          window.__dmState.worker.loggedIn = null;
          window.__dmState.worker.mode = "stopped";
          window.__dmState.worker.workerProcessCount = 0;
          return structuredClone(window.__dmState);
        case "doubao_media_start_worker":
        case "doubao_media_restart_worker":
        case "doubao_media_stop_worker":
        case "doubao_media_login_worker":
        case "doubao_media_show_worker":
        case "doubao_media_start_gateway":
        case "doubao_media_stop_gateway":
        case "doubao_media_restart_gateway":
        case "doubao_media_kill_port":
        case "doubao_media_change_random_port":
        case "doubao_media_update_config":
        case "doubao_media_update_credentials":
          return structuredClone(window.__dmState);
        case "doubao_media_set_autostart":
          window.__dmState.autostartEnabled = Boolean(args.enabled);
          return structuredClone(window.__dmState);
        case "doubao_media_install_mcp": {
          const item = window.__dmState.mcpClients.find((c) => c.id === args.clientId);
          if (item) { item.installed = true; item.pointsToCurrent = true; item.hasBackup = true; }
          return structuredClone(window.__dmState);
        }
        case "doubao_media_uninstall_mcp": {
          const item = window.__dmState.mcpClients.find((c) => c.id === args.clientId);
          if (item) { item.installed = false; item.pointsToCurrent = false; }
          return structuredClone(window.__dmState);
        }
        case "doubao_media_check_isolation":
          return {
            workerMode: window.__dmState.worker.mode,
            workerProcessCount: window.__dmState.worker.workerProcessCount,
            visibleWindowCount: 0,
            personalDoubaoCount: 1,
            personalBrowserCount: 1,
            profileDir: "/mock/doubao-media/chrome-profile",
            cdpPort: 9226,
            gatewayRunning: window.__dmState.gateway.running,
            summary: "隔离自检通过：主桌面可见窗口 0 个，个人豆包不受影响。",
          };
        case "doubao_media_run_health_check":
          return { ok: true, imageReady: window.__dmState.gateway.imageReady };
        case "doubao_media_ark_keys_strategy":
          window.__dmState.arkPool.strategy = String(args.strategy || "random");
          return { ok: true, strategy: window.__dmState.arkPool.strategy };
        case "doubao_media_ark_keys_add":
          return { ok: true, added: args.items || [], skipped: [] };
        case "doubao_media_ark_keys_update":
        case "doubao_media_ark_keys_delete":
        case "doubao_media_ark_keys_reset":
          return { ok: true };
        case "doubao_media_ark_keys_test":
          return { ok: true, results: [{ id: "ark_mock01", ok: true, latencyMs: 120 }] };
        case "doubao_media_list_voices":
          return {
            ok: true,
            voices: {
              atelier_host: { name: "工坊店主·小桃", speakerId: "zh_female_tianmeitaozi_uranus_bigtts", defaultEmotion: "温暖甜美" },
              boxling_cute: { name: "软萌系盒灵", speakerId: "zh_female_tuanzi_uranus_bigtts", defaultEmotion: "软萌开心" },
            },
          };
        case "doubao_media_list_sfx_presets":
          return {
            ok: true,
            presets: [
              { id: "ui_click", description: "UI 轻脆按钮点击声" },
              { id: "box_open_pop", description: "开盒弹跳噗滋开启声" },
            ],
          };
        case "doubao_media_list_conversations":
          return {
            ok: true,
            count: 1,
            liveSidebarIncluded: false,
            conversations: [
              {
                conversationId: "9988776655",
                title: "可颂柴犬透明底立绘",
                lastPrompt: "可爱的焦糖色可颂柴犬盲盒公仔，透明背景",
                ratio: "3:4",
                transparent: true,
                turnCount: 2,
                updatedAt: "2026-12-06T10:12:00.000Z",
              },
            ],
          };
        case "doubao_media_read_conversation":
          return {
            ok: true,
            conversationId: String(args.conversationId || "9988776655"),
            conversationTitle: "可颂柴犬透明底立绘",
            messages: [
              { role: "user", text: "画一个可颂柴犬透明底盲盒", imageCount: 0 },
              { role: "assistant", text: "已为您生成透明背景手办立绘！", imageCount: 1 },
            ],
          };
        case "doubao_media_generate_audio":
          return {
            ok: true,
            provider: "local-sfx",
            model: "wonderbox-sfx-synth-v1",
            seconds: 0.02,
            data: [{ file: "/mock/doubao-media/api_out/sfx.wav", duration_seconds: 0.28 }],
            meta: { absFile: "/mock/doubao-media/api_out/sfx.wav" },
          };
        case "doubao_media_generate_image":
        case "doubao_media_continue_conversation":
        case "doubao_media_generate_voice":
          return { ok: true, seconds: 1.2, conversationId: "9988776655", assistantReply: "已生成" };
        case "doubao_media_read_preview_file":
          return {
            file: String(args.filePath || ""),
            mime: "image/png",
            bytes: 68,
            dataUrl: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
          };
        case "doubao_media_read_logs":
          return {
            activity: [{ ts: "2026-12-06T10:00:00.000Z", level: "success", source: "gateway", message: "本地媒体网关已启动", detail: { port: 8787 } }],
            requests: [{ ts: "2026-12-06T10:05:00.000Z", level: "success", source: "gateway", message: "生图成功 · doubao-seedream-5-5 · 8.4s · 透明通道", detail: { event: "image_ok" } }],
            boot: ["[2026-12-06 10:00:00] 本地媒体网关已启动（http://127.0.0.1:8787）"],
          };
        case "doubao_media_clear_logs":
        case "doubao_media_open_target":
          return null;
        default:
          window.__fixture.unknown.push(cmd);
          throw "Mock 禁止非预期 IPC " + cmd;
      }
    },
  };
};
let ws;
const chromeExited = new Promise((resolve) => {
  chrome.once("exit", resolve);
  chrome.once("error", resolve);
});
const failures = [];
try {
  let port;
  for (let i = 0; i < 130 && !port; i++) {
    try {
      port = (
        await readFile(join(profile, "DevToolsActivePort"), "utf8")
      ).split("\n")[0];
    } catch {
      await wait(45);
    }
  }
  const [tab] = await (
    await fetch("http://127.0.0.1:" + port + "/json/list")
  ).json();
  ws = new WebSocket(tab.webSocketDebuggerUrl);
  await new Promise((r, j) => {
    ws.onopen = r;
    ws.onerror = j;
  });
  let seq = 0;
  const q = new Map(),
    exceptions = [],
    consoleWarn = [];
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    if (m.method === "Runtime.exceptionThrown")
      exceptions.push(m.params.exceptionDetails);
    if (
      m.method === "Runtime.consoleAPICalled" &&
      ["warning", "error"].includes(m.params.type)
    )
      consoleWarn.push(m.params.args.map((x) => x.value || x.description));
    if (!m.id) return;
    const [r, j] = q.get(m.id) || [];
    q.delete(m.id);
    m.error ? j?.(m.error) : r?.(m.result);
  };
  const cmd = (method, params = {}) =>
    new Promise((r, j) => {
      const id = ++seq;
      q.set(id, [r, j]);
      ws.send(JSON.stringify({ id, method, params }));
    });
  const ev = async (expression) => {
    const v = await cmd("Runtime.evaluate", {
      expression,
      returnByValue: true,
    });
    if (v.exceptionDetails) throw Error(JSON.stringify(v.exceptionDetails));
    return v.result.value;
  };
  const waitFor = async (predicate) => {
    for (let i = 0; i < 70; i++) {
      if (await ev(predicate)) return;
      await wait(45);
    }
    throw Error(
      "Timed out: " +
        predicate +
        "\n" +
        JSON.stringify(
          await ev(
            "({text:document.body.innerText,calls:window.__fixture?.calls,unknown:window.__fixture?.unknown})",
          ),
        ),
    );
  };
  const byText = (selector, text) =>
    [...document.querySelectorAll(selector)].find(
      (x) => x.textContent.trim() === text,
    );
  const clickText = (selector, text) =>
    ev(
      `(${byText})(${JSON.stringify(selector)},${JSON.stringify(text)}).click()`,
    );
  const input = (selector, value) =>
    ev(
      `(()=>{const e=document.querySelector(${JSON.stringify(selector)});e.value=${JSON.stringify(value)};e.dispatchEvent(new InputEvent('input',{bubbles:true}));})()`,
    );
  /** 检查文字、图标顺序及 SVG 符号是否实际加载。 */
  async function assertMenuIcons(selector, expected) {
    const items = `[...document.querySelectorAll(${JSON.stringify(selector)})]`;
    await waitFor(`${items}.length === ${expected.length} && ${items}.every(item => {
      const href = item.querySelector("svg use")?.getAttribute("xlink:href");
      return href && document.getElementById(href.slice(1))?.localName === "symbol";
    })`);
    assert.deepEqual(
      await ev(`${items}.map(item => [
      item.textContent.trim(),
      item.querySelector("svg use").getAttribute("xlink:href"),
    ])`),
      expected,
    );
  }
  const dropdownItems =
    ".vui-dropdown-menu__panel:not(.vui-dropdown-menu__panel--leaving) .vui-dropdown-menu__item";
  // An app-level outline must not double the VueUI field's own focus border.
  async function assertVueUiFieldFocus(selector) {
    await cmd("Input.dispatchKeyEvent", {
      type: "keyDown",
      key: "Tab",
      code: "Tab",
      windowsVirtualKeyCode: 9,
    });
    await cmd("Input.dispatchKeyEvent", {
      type: "keyUp",
      key: "Tab",
      code: "Tab",
      windowsVirtualKeyCode: 9,
    });
    await waitFor(`(() => {
      const field = document.querySelector(${JSON.stringify(selector)});
      if (field?.getClientRects().length && !field.closest("[inert]")) field.focus();
      return field !== null && document.activeElement === field && field.matches(":focus-visible");
    })()`);
    const style = await ev(`(() => {
      const field = document.querySelector(${JSON.stringify(selector)});
      const box = field.closest(".vui-input-wrap,.vui-input-number") ?? field;
      const sample = document.createElement("span");
      sample.style.color = "var(--vui-color-brand-default)";
      box.parentElement.append(sample);
      const brand = getComputedStyle(sample).color;
      sample.remove();
      const visibleOutline = (element) => {
        const computed = getComputedStyle(element);
        return computed.outlineStyle === "none" ? "0px" : computed.outlineWidth;
      };
      return {
        fieldOutline: visibleOutline(field),
        boxOutline: visibleOutline(box),
        brand,
      };
    })()`);
    assert.equal(
      style.fieldOutline,
      "0px",
      selector + " has an extra field outline",
    );
    assert.equal(
      style.boxOutline,
      "0px",
      selector + " has an extra wrapper outline",
    );
    await waitFor(`(() => {
      const field = document.querySelector(${JSON.stringify(selector)});
      const box = field.closest(".vui-input-wrap,.vui-input-number") ?? field;
      return getComputedStyle(box).borderTopColor === ${JSON.stringify(style.brand)};
    })()`);
  }
  // Measure the visible text itself, not just the hitbox: the text can overflow a fixed-height button.
  const readActionGeometry = (selector, boundsSelector) =>
    ev(`[...document.querySelectorAll(${JSON.stringify(selector)})].map(button => {
      const box = button.getBoundingClientRect();
      const area = button.closest(${JSON.stringify(boundsSelector)});
      const areaBox = area.getBoundingClientRect();
      const info = area.querySelector(".ag-migrate-card__info")?.getBoundingClientRect();
      const label = document.createRange();
      label.selectNodeContents(button.querySelector(".vui-button__body"));
      const lines = [...label.getClientRects()].filter(rect => rect.width > 1);
      return {
        width: box.width, height: box.height, y: box.y, areaWidth: areaBox.width,
        lines: new Set(lines.map(rect => Math.round(rect.top))).size,
        contained: box.left >= areaBox.left && box.right <= areaBox.right + 1 &&
          lines.every(rect => rect.left >= box.left - 1 && rect.right <= box.right + 1 &&
            rect.top >= box.top - 1 && rect.bottom <= box.bottom + 1),
        belowInfo: info ? box.top >= info.bottom - 1 : null,
      };
    })`);
  const resize = (width, height = 720) =>
    cmd("Emulation.setDeviceMetricsOverride", {
      width,
      height,
      deviceScaleFactor: 1,
      mobile: false,
    });
  // Compare the visible pagination controls, rather than their full-width shell.
  const footerGeometry = (footer, left, right) =>
    ev(`(() => {
    const row = document.querySelector(${JSON.stringify(footer)});
    const a = row?.querySelector(${JSON.stringify(left)});
    const b = row?.querySelector(${JSON.stringify(right)});
    if (!a || !b) return null;
    const [bounds, start, end] = [row, a, b].map(element => element.getBoundingClientRect());
    const appearance = getComputedStyle(b);
    return {
      sameRow: Math.abs(start.y + start.height / 2 - end.y - end.height / 2) < 2,
      split: start.right <= end.left + 1 && Math.abs(bounds.right - end.right) < 2,
      plain: appearance.borderTopWidth === "0px" && appearance.backgroundColor === "rgba(0, 0, 0, 0)",
    };
  })()`);

  async function assertFooterColumns(
    footer,
    left,
    right,
    expectsPlain = false,
  ) {
    for (const width of [1040, 840]) {
      await resize(width);
      const geometry = await footerGeometry(footer, left, right);
      assert.ok(
        geometry?.sameRow && geometry.split,
        `${footer} must have an aligned left/right layout at ${width}px (${JSON.stringify(geometry)})`,
      );
      if (expectsPlain)
        assert.equal(
          geometry.plain,
          true,
          "refresh status should not look like a tag",
        );
    }
    await resize(1040);
  }
  async function assertMemberBadgeIcon(selector) {
    const info = await ev(`(() => {
      const tag = document.querySelector(${JSON.stringify(selector)});
      if (!tag) return { found: false };
      const svg = tag.querySelector('.vui-tag__icon svg[data-icon="member"]');
      const path = svg?.querySelector('path');
      const label = tag.querySelector('.vui-tag__label');
      if (!svg || !path || !label) return { found: true, hasIcon: false };
      const tagColor = getComputedStyle(tag).color;
      const svgColor = getComputedStyle(svg).color;
      const pathFill = getComputedStyle(path).fill;
      const svgRect = svg.getBoundingClientRect();
      const labelRect = label.getBoundingClientRect();
      return {
        found: true,
        hasIcon: true,
        tagColor,
        svgColor,
        pathFill,
        iconVisible: svgRect.width > 0 && svgRect.height > 0,
        iconBeforeLabel: svgRect.right <= labelRect.left + 1,
      };
    })()`);
    assert.equal(info.found, true, `member badge not found: ${selector}`);
    assert.equal(info.hasIcon, true, `member icon missing in: ${selector}`);
    assert.equal(info.iconVisible, true, `member icon not visible in: ${selector}`);
    assert.equal(info.iconBeforeLabel, true, `member icon must appear before label in: ${selector}`);
    assert.equal(info.svgColor, info.tagColor, `member icon color must match tag color: ${selector} (${JSON.stringify(info)})`);
    assert.equal(info.pathFill, info.tagColor, `member icon path fill must match tag color: ${selector} (${JSON.stringify(info)})`);
  }
  const drawer = '[role="dialog"]';
  const drawerFooter = drawer + " .vui-drawer-footer";
  const drawerBody = drawer + " .vui-drawer-body";
  async function assertInlineDrawerActions(section, expected) {
    const actual = await ev(`(() => {
      const expected = ${JSON.stringify(expected)};
      const labels = [...document.querySelectorAll(${JSON.stringify(section + " button")})]
        .map(button => button.textContent.trim())
        .filter(label => expected.includes(label));
      return { labels, hasFooter: !!document.querySelector(${JSON.stringify(drawerFooter)}) };
    })()`);
    assert.deepEqual(actual, { labels: expected, hasFooter: false });
  }
  async function assertDrawerFooter(expected) {
    const actual = await ev(`(() => {
      const footer = document.querySelector(${JSON.stringify(drawerFooter)});
      if (!footer) return null;
      const buttons = [...footer.querySelectorAll("button")];
      const box = footer.getBoundingClientRect();
      const [first] = buttons;
      const start = box.left + parseFloat(getComputedStyle(footer).paddingLeft);
      return {
        buttons: buttons.map(button => button.textContent.trim()),
        left: !!first && Math.abs(first.getBoundingClientRect().left - start) < 1,
        pinned: footer.previousElementSibling?.classList.contains("vui-drawer-body") &&
          Math.abs(box.bottom - footer.parentElement.getBoundingClientRect().bottom) < 1,
      };
    })()`);
    assert.deepEqual(actual, { buttons: expected, left: true, pinned: true });
  }
  const key = (key, code) =>
    cmd("Input.dispatchKeyEvent", {
      type: "keyDown",
      key,
      code,
      windowsVirtualKeyCode: key === "Escape" ? 27 : 0,
    });
  const mode = async (appearance) => {
    await ev(`(() => {
      if (document.documentElement.dataset.appearance !== ${JSON.stringify(appearance)}) {
        document.querySelector('[aria-label="深色模式"]').click();
      }
    })()`);
    await waitFor(`document.documentElement.dataset.appearance === ${JSON.stringify(appearance)}`);
  };
  const captureTheme = async (name) => {
    const directory = process.env.WISHBOX_UI_SCREENSHOTS;
    if (!directory) return;
    await cmd("Runtime.evaluate", {
      expression: `Promise.all([
        document.fonts.ready,
        ...document.querySelector('[aria-label="深色模式"]').getAnimations({ subtree: true }).map(animation => animation.finished.catch(() => {})),
      ])`,
      awaitPromise: true,
    });
    await mkdir(directory, { recursive: true });
    // Suppress earlier fixture notifications only while taking the preview.
    await ev(`(() => {
      const style = document.createElement("style");
      style.id = "fixture-preview-style";
      style.textContent = ".vui-message-wrapper { visibility: hidden; }";
      document.head.append(style);
    })()`);
    try {
      const { data } = await cmd("Page.captureScreenshot", { format: "png" });
      await writeFile(join(directory, name + ".png"), Buffer.from(data, "base64"));
    } finally {
      await ev('document.getElementById("fixture-preview-style")?.remove()');
    }
  };
  await cmd("Runtime.enable");
  await cmd("Page.enable");
  await cmd("Emulation.setDeviceMetricsOverride", {
    width: 1040,
    height: 720,
    deviceScaleFactor: 1,
    mobile: false,
  });
  await cmd("Page.addScriptToEvaluateOnNewDocument", {
    source: "(" + mock + ")()",
  });
  const origin = "http://127.0.0.1:" + server.address().port;
  await cmd("Page.navigate", { url: origin + "/#/accounts" });
  try {
    await waitFor('document.querySelector("main")?.innerText.includes("合成 Codex 账号")');
    await resize(840, 560);
    await ev(`document.querySelector('main button[aria-label="账号设置"]').click()`);
    await waitFor(`!!document.querySelector('[role="dialog"][aria-label="Codex 账号设置"]')`);
    await mode("dark");
    await ev(`(() => {
      const body = document.querySelector(${JSON.stringify(drawerBody)});
      body.scrollTop = body.scrollHeight;
    })()`);
    await captureTheme("codex-settings-drawer");
    await assertDrawerFooter(["保存自动设置", "立即保活其他账号", "同步当前 Token", "打开日志目录"]);
    assert.equal(await ev(`(() => {
      const body = document.querySelector(${JSON.stringify(drawerBody)});
      const footer = document.querySelector(${JSON.stringify(drawerFooter)});
      const before = footer.getBoundingClientRect().top;
      body.scrollTop = 0;
      const start = footer.getBoundingClientRect().top;
      body.scrollTop = body.scrollHeight;
      return body.scrollTop > 0 && before === start && start === footer.getBoundingClientRect().top;
    })()`), true);
    assert.ok(await ev(`document.querySelector(${JSON.stringify(drawerBody)}).textContent.includes("测试代理")`));
    await resize(360, 560);
    await waitFor("innerWidth === 360");
    await assertDrawerFooter(["保存自动设置", "立即保活其他账号", "同步当前 Token", "打开日志目录"]);
    const narrowActions = await readActionGeometry(drawerFooter + " button", ".vui-drawer-footer");
    assert.ok(new Set(narrowActions.map(action => action.y)).size > 1);
    assert.ok(narrowActions.every(action => action.contained && action.lines === 1));
    await clickText(drawerFooter + " button", "保存自动设置");
    await waitFor('__fixture.calls.some(([cmd]) => cmd === "accounts_save_auto_settings")');
    console.log("Codex settings footer stays left-aligned and pinned while scrolling PASS");
  } catch (e) {
    failures.push("Codex settings footer: " + e.message);
  } finally {
    await mode("light");
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    await resize(1040);
  }
  try {
    await waitFor(
      'document.querySelector("main")?.innerText.includes("合成 Codex 账号")',
    );
    console.log("Codex route fixture PASS");
    const switchModal = '.vui-modal[aria-label="切换账号"]';
    const noticeModal = '.vui-modal[aria-label="截图翻译"]';
    const openSwitch = () =>
      ev(
        "document.querySelector('main button[aria-label=\"切换到此账号\"]').click()",
      );
    await openSwitch();
    await waitFor(
      `document.querySelector(${JSON.stringify(switchModal)})?.innerText.includes("切换并重启")`,
    );
    assert.equal(
      await ev(`(() => {
      const modal = document.querySelector(${JSON.stringify(switchModal)});
      return document.getElementById(modal.getAttribute("aria-describedby"))?.textContent.includes("关闭客户端");
    })()`),
      true,
    );
    const noticeText = "合成结果 <em>纯文本</em>\n第二行";
    await ev(`__fixture.postSnaptransNotice(${JSON.stringify(noticeText)})`);
    await waitFor(
      `__fixture.calls.filter(([cmd]) => cmd === "settings_take_snaptrans_notices").length >= 2`,
    );
    assert.equal(
      await ev(`!!document.querySelector(${JSON.stringify(noticeModal)})`),
      false,
    );
    await key("Escape", "Escape");
    await waitFor(
      `document.querySelector(${JSON.stringify(noticeModal)})?.querySelector(".app-dialog-message")?.textContent === ${JSON.stringify(noticeText)}`,
    );
    assert.equal(
      await ev(
        '__fixture.calls.some(([cmd]) => cmd === "accounts_switch_profile")',
      ),
      false,
    );
    assert.equal(
      await ev(
        `!!document.querySelector(${JSON.stringify(noticeModal)} + " em")`,
      ),
      false,
    );
    await clickText(noticeModal + " button", "知道了");
    await waitFor(`!document.querySelector(${JSON.stringify(noticeModal)})`);
    await openSwitch();
    await waitFor(`!!document.querySelector(${JSON.stringify(switchModal)})`);
    await clickText(switchModal + " button", "切换并重启");
    await waitFor(
      '__fixture.calls.some(([cmd,args]) => cmd === "accounts_switch_profile" && args.force === true && args.profileId === "fixture-codex")',
    );
    await waitFor(`!document.querySelector(${JSON.stringify(switchModal)})`);
    const configOpener = 'document.querySelector(\'main button[aria-label="Codex 配置"]\')';
    const enter = async () => {
      const event = { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 };
      await cmd("Input.dispatchKeyEvent", { type: "keyDown", text: "\r", ...event });
      await cmd("Input.dispatchKeyEvent", { type: "keyUp", ...event });
    };
    await waitFor(`(() => {
      const trigger = ${configOpener};
      trigger.focus();
      return document.activeElement === trigger;
    })()`);
    await enter();
    await waitFor('!!document.querySelector(".accounts-config")');
    assert.equal(await ev(`!!document.querySelector(${JSON.stringify(drawerFooter)})`), false);
    await clickText(".accounts-config button", "恢复最近备份");
    const restoreModal = '.vui-modal[aria-label="恢复最近凭据备份"]';
    await waitFor(`!!document.querySelector(${JSON.stringify(restoreModal)})`);
    await waitFor(`(() => {
      const modal = document.querySelector(${JSON.stringify(restoreModal)});
      const box = modal.getBoundingClientRect();
      return modal.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
    })()`);
    await key("Escape", "Escape");
    await waitFor(`!document.querySelector(${JSON.stringify(restoreModal)})`);
    assert.equal(
      await ev('!!document.querySelector(".accounts-config")'),
      true,
    );
    assert.equal(
      await ev(
        '__fixture.calls.some(([cmd]) => cmd === "accounts_restore_backup")',
      ),
      false,
    );
    await clickText(drawerBody + " button", "读取配置");
    await waitFor('!!document.querySelector(".accounts-config .cm-editor")');
    await assertDrawerFooter(["保存配置", "格式化"]);
    await clickText(drawerFooter + " button", "保存配置");
    const saveConfigModal = '.vui-modal[aria-label="保存 Codex 配置"]';
    await waitFor(`!!document.querySelector(${JSON.stringify(saveConfigModal)})`);
    await clickText(saveConfigModal + " button", "取消");
    await waitFor(`!document.querySelector(${JSON.stringify(saveConfigModal)})`);
    assert.equal(await ev('__fixture.calls.some(([cmd]) => cmd === "accounts_save_codex_config_file")'), false);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector(".accounts-config")');
    assert.equal(await ev(`document.activeElement === ${configOpener}`), true);
    await enter();
    await waitFor('document.querySelector(".accounts-config")?.innerText.includes("点击读取后编辑")');
    assert.equal(await ev(`!!document.querySelector(${JSON.stringify(drawerFooter)})`), false);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector(".accounts-config")');
    console.log(
      "VueUI confirmation, queued notice and nested drawer cancellation PASS",
    );
    const resetSelector = ".accounts-card__foot .accounts-actions button";
    const resetClick = () => clickText(resetSelector, "重置卡");
    const resetButton = `(${byText})(${JSON.stringify(resetSelector)}, "重置卡")`;
    const resetCalls = '__fixture.calls.filter(([cmd]) => cmd === "accounts_consume_usage_reset").length';
    const resetFirst = '.vui-modal[aria-label="使用额度重置券？"]';
    const resetLast = '.vui-modal[aria-label="再次确认：消耗 1 张重置券"]';
    await ev("__fixture.setResetAllowance(10)");
    await waitFor(`${resetButton}?.getAttribute("aria-description")?.includes("未低于 10%")`);
    await resetClick();
    assert.equal(await ev(`!!document.querySelector(${JSON.stringify(resetFirst)})`), false);
    await ev("__fixture.setResetAllowance(null)");
    await waitFor(`${resetButton}?.getAttribute("aria-description")?.includes("无法确认")`);
    await resetClick();
    assert.equal(await ev(resetCalls), 0);
    await ev("__fixture.setResetAllowance(0)");
    await waitFor(`!!${resetButton} && !${resetButton}.hasAttribute("aria-disabled")`);
    await ev("__fixture.setResetAllowance(9)");
    await waitFor(`!!${resetButton} && !${resetButton}.hasAttribute("aria-disabled")`);
    for (const width of [840, 1040, 1400]) {
      await resize(width);
      await wait(50);
      const bars = await ev(`(() => {
        const card = ${resetButton}.closest(".accounts-card");
        const main = card.closest("main");
        return {
          overflow: main.scrollWidth - main.clientWidth,
          limits: [...card.querySelectorAll(".accounts-limit")].map(limit => {
            const row = limit.getBoundingClientRect();
            const bar = limit.querySelector('.vui-usage-segments[role="progressbar"]');
            const track = bar.getBoundingClientRect();
            const percent = Math.round(Number(bar.getAttribute("aria-valuenow")));
            const segments = Number(bar.style.getPropertyValue("--vui-usage-segments-count"));
            const filled = Number(bar.style.getPropertyValue("--vui-usage-segments-filled"));
            return {
              fit: Math.abs(row.left - track.left) < 1 && Math.abs(row.right - track.right) < 1,
              percent,
              segmentsOk: segments >= 20 && filled === Math.floor(percent * segments / 100),
            };
          }),
        };
      })()`);
      assert.deepEqual(bars, {
        overflow: 0,
        limits: [100, 2, 4].map(percent => ({ fit: true, percent, segmentsOk: true })),
      }, `quota segmented bar must fit the card at ${width}px`);
    }
    await resize(1040);
    console.log("Codex quota tracks fit within cards at 840/1040/1400px PASS");
    await ev(`(() => {
      const reset = ${resetButton};
      const probe = reset.closest(".accounts-card").querySelector('button[aria-label="探测额度"]');
      if (reset.querySelector("use").getAttribute("xlink:href") !== "#v-rotate-ccw") throw Error("重置卡使用重置图标");
      if (probe.querySelector("use").getAttribute("xlink:href") !== "#v-refresh-cw") throw Error("探测额度保留刷新图标");
      if (reset.parentElement !== probe.closest(".accounts-actions")) throw Error("重置卡与探测额度应位于卡片底部操作区");
      if (reset.closest(".accounts-card").querySelector(".accounts-card__meta").textContent.includes("重置卡")) throw Error("状态区不得保留重置卡按钮");
      probe.click();
    })()`);
    await waitFor('__fixture.calls.some(([cmd, args]) => cmd === "accounts_probe_usage" && args.profileId === "fixture-reset")');
    assert.equal(await ev(resetCalls), 0);
    await waitFor(`!${resetButton}.hasAttribute("aria-disabled")`);
    const reviewReset = async () => {
      await resetClick();
      await waitFor(`!!document.querySelector(${JSON.stringify(resetFirst)})`);
      assert.equal(await ev(`document.querySelector(${JSON.stringify(resetFirst)}).textContent.includes("未低于 10%")`), true);
      await clickText(resetFirst + " button", "继续确认");
      await waitFor(`!!document.querySelector(${JSON.stringify(resetLast)})`);
    };
    await reviewReset();
    const finalResetButton = `(${byText})(${JSON.stringify(resetLast + " button")}, "消耗 1 张并重置")`;
    const acknowledgment = `document.querySelector(${JSON.stringify(resetLast + ' input[type="checkbox"]')})`;
    const acknowledgeReset = async () => {
      await ev(acknowledgment + ".click()");
      await waitFor(`!${finalResetButton}.disabled`);
    };
    assert.equal(await ev(`${finalResetButton}.disabled`), true);
    await clickText(resetLast + " button", "消耗 1 张并重置");
    assert.equal(await ev(resetCalls), 0);
    await acknowledgeReset();
    await clickText(resetLast + " button", "取消");
    await waitFor(`!document.querySelector(${JSON.stringify(resetLast)})`);
    assert.equal(await ev(resetCalls), 0);
    await reviewReset();
    assert.equal(await ev(acknowledgment + ".checked"), false);
    assert.equal(await ev(`${finalResetButton}.disabled`), true);
    await acknowledgeReset();
    await clickText(resetLast + " button", "消耗 1 张并重置");
    await waitFor(`${resetCalls} === 1 && !${resetButton}`);
    await ev('__fixture.setResetAllowance("remove")');
    await waitFor('!document.querySelector("main")?.innerText.includes("合成重置券账号")');
    console.log("Codex reset card footer placement, 9/10 percent guard and double confirmation PASS");
    assert.equal(
      await ev(`(() => {
      const actions = [...document.querySelectorAll(".account-view-actions button")];
      return actions.length === 4 && actions.every(button => getComputedStyle(button).minWidth === "0px") &&
        actions.slice(0, 2).every(button => button.offsetWidth === button.offsetHeight) &&
        actions[3].offsetWidth > actions[2].offsetWidth;
    })()`),
      true,
      "Codex toolbar follows button content",
    );
    await clickText("main button", "添加账号");
    await waitFor("!!document.querySelector(" + JSON.stringify(drawer) + ")");
    await mode("dark");
    await captureTheme("codex-add-oauth");
    await mode("light");
    const codexAddForm = drawerBody + " form";
    await assertInlineDrawerActions(codexAddForm, ["开始 OAuth 登录", "仅获取授权链接"]);
    await assertVueUiFieldFocus(drawer + " input.vui-input");
    const globalOutline = await ev(`[...document.styleSheets].some(sheet =>
      [...sheet.cssRules].some(rule =>
        rule.selectorText === ":focus-visible" && Boolean(rule.style?.outline)))`);
    assert.equal(
      globalOutline,
      false,
      "the app must not add a global focus outline",
    );
    console.log(
      "Codex tabs",
      await ev(
        `[...document.querySelectorAll('${drawer} .vui-tabs__item')].map(n=>[n.innerText,n.getAttribute("aria-selected")])`,
      ),
    );
    await clickText(drawer + " .vui-tabs__item", "Token / JSON");
    await waitFor('document.body.innerText.includes("选择 JSON 文件")');
    await assertInlineDrawerActions(codexAddForm, ["导入账号"]);
    await clickText(drawer + " .vui-tabs__item", "导入账号");
    await assertInlineDrawerActions(codexAddForm, ["导入当前登录", "导入 CodexSwitcher 账号"]);
    await clickText(drawer + " .vui-tabs__item", "API Key");
    await waitFor(
      "!!document.querySelector('input[placeholder=\"模型名称\"]')",
    );
    await assertInlineDrawerActions(codexAddForm, ["添加 API 账号"]);
    console.log("Codex add drawer actions stay with their active tab content PASS");
    await assertVueUiFieldFocus(drawer + " input[type=password]");
    await input('input[placeholder="模型名称"]', "review-model");
    await input(drawer + " input[type=password]", "fixture-not-a-real-api-key");
    await clickText(codexAddForm + " button", "添加 API 账号");
    await waitFor(
      "__fixture.calls.some(([c,a])=>c==='accounts_add_api_profile'&&a.model==='review-model')",
    );
    await waitFor(
      'document.querySelector("main")?.innerText.includes("review-model") && !document.querySelector(' +
        JSON.stringify(drawer) +
        ")",
    );
    await ev(
      "document.querySelector('main button[aria-label=\"编辑账号\"]').click()",
    );
    await waitFor("!!document.querySelector('[role=dialog] form')");
    await assertDrawerFooter(["保存", "取消"]);
    assert.equal(await ev(`document.querySelector(${JSON.stringify(drawerFooter + " button")}).form === document.querySelector(${JSON.stringify(drawerBody + " form")})`), true);
    await input(drawer + " form input", "已编辑的合成 Codex 账号");
    await clickText(drawerFooter + " button", "保存");
    await waitFor(
      "__fixture.calls.some(([c,a])=>c==='accounts_update_profile_details'&&a.alias==='已编辑的合成 Codex 账号')",
    );
    await waitFor(
      'document.querySelector("main")?.innerText.includes("已编辑的合成 Codex 账号") && !document.querySelector(' +
        JSON.stringify(drawer) +
        ")",
    );
    await ev(
      "document.querySelector('main button[aria-label=\"更多账号操作\"]').click()",
    );
    await assertMenuIcons(dropdownItems, [
      ["探测全部额度", "#v-refresh-cw"],
      ["自动选择可用账号", "#v-sparkles"],
      ["导入与导出", "#v-arrow-left-right"],
      ["操作记录", "#v-clipboard-list"],
    ]);
    console.log("Codex drawers, submitted API + edit, menu PASS");
    const readsBefore = await ev(
      "__fixture.calls.filter(([c])=>c==='accounts_get_store').length",
    );
    await ev("__fixture.fire('accounts-updated',null)");
    await waitFor(
      "__fixture.calls.filter(([c])=>c==='accounts_get_store').length>" +
        readsBefore,
    );
    await clickText(".vui-dropdown-menu__panel *", "操作记录");
    await waitFor(
      'document.querySelector("[role=dialog]")?.innerText.includes("合成操作记录")',
    );
    assert.equal(await ev(`!!document.querySelector(${JSON.stringify(drawerFooter)})`), false);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    await ev(`document.querySelector('main button[aria-label="更多账号操作"]').click()`);
    await clickText(dropdownItems, "导入与导出");
    await waitFor(`!!document.querySelector('[role="dialog"][aria-label="账号导入与导出"]')`);
    await assertDrawerFooter(["导出所选账号"]);
    await clickText(drawer + " .vui-tabs__item", "导入账号包");
    await assertDrawerFooter(["确认导入"]);
    assert.equal(await ev(`document.querySelector(${JSON.stringify(drawerFooter + " button")}).disabled`), true);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    console.log("Codex events drawer and update event PASS");
    await ev(
      "__fixture.setCodexCount(13); __fixture.fire('accounts-updated',null)",
    );
    await waitFor(
      'document.querySelector(".accounts-footer")?.innerText.includes("共 13 个账号")',
    );
    await assertFooterColumns(
      ".accounts-footer",
      "span",
      ".vui-pagination__navigation,.vui-pagination__input-navigation",
    );
    assert.equal(await ev('document.querySelector(".accounts-grid").childElementCount'), 10);
    await ev(
      `document.querySelector('.accounts-footer button[aria-label="下一页"]').click()`,
    );
    await waitFor(
      'document.querySelector(".accounts-grid")?.innerText.includes("分页测试账号 13")',
    );
    assert.equal(await ev('document.querySelector(".accounts-grid").childElementCount'), 5);
    console.log("Codex count and functional pagination share one row PASS");
    // 校验左侧菜单顺序：Codex 账号 -> Codex 服务 -> Codex 登录 -> Antigravity
    const navOrder = await ev(
      `[...document.querySelectorAll('.wishbox-nav .wishbox-nav__item')].map(el => el.getAttribute('aria-label'))`,
    );
    assert.equal(navOrder.indexOf("Codex 服务"), navOrder.indexOf("Codex 账号") + 1);
    assert.equal(navOrder.indexOf("Codex 登录"), navOrder.indexOf("Codex 服务") + 1);
    assert.equal(navOrder.indexOf("Antigravity"), navOrder.indexOf("Codex 登录") + 1);
    // 校验账号卡顶部按钮与会员标识：无底部按钮行、无独立详情按钮；顶部保留带状态色的会员标识与「加入 API」->「API」，点击「API」开 API 详情，点击卡片开账号详情
    assert.equal(
      await ev(`document.querySelector('.accounts-card .accounts-card__api-row')`),
      null,
    );
    assert.equal(
      await ev(`document.querySelector('.accounts-card [data-testid="account-detail-btn"]')`),
      null,
    );
    assert.equal(
      await ev(`document.querySelector('.accounts-card .accounts-card__badges [data-testid="account-plan-badge"]')?.innerText.trim()`),
      "PLUS",
    );
    assert.ok(
      await ev(`document.querySelector('.accounts-card .accounts-card__badges [data-testid="account-plan-badge"]')?.style.getPropertyValue('--vui-tag-background').includes('purple')`),
    );
    await assertMemberBadgeIcon('.accounts-card .accounts-card__badges [data-testid="account-plan-badge"]');
    assert.equal(
      await ev(`document.querySelector('.accounts-card .accounts-card__badges [data-testid="account-join-api-btn"]')?.innerText.trim()`),
      "加入 API",
    );
    await ev(`document.querySelector('.accounts-card .accounts-card__badges [data-testid="account-join-api-btn"]').click()`);
    await waitFor(
      `document.querySelector('.accounts-card .accounts-card__badges [data-testid="account-api-detail-btn"]')?.innerText.trim() === 'API'`,
    );
    assert.equal(await ev(`document.querySelector('[role="dialog"]')`), null);
    await ev(`document.querySelector('.accounts-card .accounts-card__badges [data-testid="account-api-detail-btn"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label')?.startsWith('API 详情 ·')`);
    const apiDetailText = await ev(`document.querySelector('[role="dialog"]')?.innerText || ''`);
    assert.ok(apiDetailText.includes("Codex 服务池状态") && apiDetailText.includes("API 调用统计"));
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    await ev(`document.querySelector('.accounts-card').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label')?.startsWith('账号详情 ·')`);
    await assertMemberBadgeIcon('[role="dialog"] [data-testid="account-detail-plan-badge"]');
    const detailText = await ev(`document.querySelector('[role="dialog"]')?.innerText || ''`);
    assert.ok(
      detailText.includes("身份与状态")
      && (detailText.includes("订阅与 Token 状态") || detailText.includes("API Provider 配置"))
      && detailText.includes("账号规则与本地记录"),
    );
    assert.notEqual(apiDetailText, detailText);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    console.log("Codex account card top join-API/API action, colored plan badge and card-click detail drawer PASS");

    // 校验置顶 API 服务卡片：永远排在第一个，支持额度池、健康详情、成员管理、服务面板、CLI 快速启动、切换接管与启停
    assert.equal(
      await ev(`document.querySelector('.accounts-grid')?.firstElementChild?.getAttribute('data-testid')`),
      "api-service-card",
    );
    await ev(`document.querySelector('[data-testid="api-service-card"] .api-card__pool-pill')?.click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === 'API 服务额度池'`);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');

    await ev(`document.querySelector('[data-testid="api-service-health-btn"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '账号池状态详情'`);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');

    await ev(`document.querySelector('[data-testid="api-card-cli-btn"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === 'CLI 快速启动'`);
    assert.ok(
      await ev(`(document.querySelector('[role="dialog"] .api-cli-preview code')?.innerText || '').includes('OPENAI_BASE_URL=')`),
    );
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');

    await ev(`document.querySelector('[data-testid="api-card-members-btn"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '管理 API 账号池成员'`);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');

    await ev(`document.querySelector('[data-testid="api-card-panel-btn"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === 'API 服务快捷面板'`);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');

    // 速度档位与启停开关 + 切换接管
    await ev(`document.querySelector('[data-testid="api-service-card"] .api-card__speed-btn:nth-child(2)').click()`);
    await waitFor(`document.querySelector('[data-testid="api-service-card"] .api-card__speed-btn:nth-child(2)')?.classList.contains('is-active')`);

    await ev(`document.querySelector('[data-testid="api-card-activate-btn"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '切换到 API 服务'`);
    const launchSwitch = "document.querySelector('.api-launch-switch-row [role=switch]')";
    assert.equal(await ev(`${launchSwitch}.getAttribute('aria-checked')`), "true");
    await ev(`${launchSwitch}.click()`);
    await waitFor(`${launchSwitch}?.getAttribute('aria-checked') === 'false' && !${launchSwitch}.disabled`);
    assert.ok(await ev("__fixture.calls.some(([c, a]) => c === 'codex_service_set_restart_on_takeover' && a.enabled === false)"));
    await clickText('[role="dialog"] button', "取消");
    await waitFor('!document.querySelector("[role=dialog]")');
    await ev(`document.querySelector('[data-testid="api-card-activate-btn"]').click()`);
    await waitFor(`${launchSwitch}?.getAttribute('aria-checked') === 'false'`);
    await clickText('[role="dialog"] button', "启用并切换到 API 服务");
    await waitFor('!document.querySelector("[role=dialog]")');
    assert.ok(await ev("__fixture.calls.some(([c, a]) => c === 'codex_service_apply_codex_takeover' && !('restartCodex' in a))"));
    await waitFor(`document.querySelector('[data-testid="api-service-current-tag"]')?.innerText.trim() === '当前'`);
    await waitFor(`document.querySelector('[data-testid="api-service-status-tag"]')?.innerText.trim() === '运行中'`);
    // 停用服务恢复初始态以便后续 Codex 服务页测试继续验证“启动服务”
    await ev(`document.querySelector('[data-testid="api-card-power-btn"]').click()`);
    await waitFor(`document.querySelector('[data-testid="api-service-status-tag"]')?.innerText.trim() === '已停用'`);
    console.log("Codex pinned first API service card and all quick dialogs/actions PASS");

    // 校验 Codex 服务页面路由、5 个页签、弹窗/抽屉分层交互与启停
    await cmd("Page.navigate", { url: origin + "/#/codex-service" });
    await waitFor(`document.querySelector('.cs-hero')?.innerText.includes('Codex 服务')`);
    await assertMemberBadgeIcon('[data-testid="cs-overview-plan-badge"]');
    await clickText(".cs-hero button", "启动服务");
    await waitFor(`document.querySelector('.cs-hero')?.innerText.includes('运行中')`);
    await clickText(".cs-hero button", "在线测试");
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '在线接口与对话测试'`);
    await waitFor(`document.querySelector('[role="dialog"]')?.innerText.includes('gpt-5.4')`);
    await clickText('[role="dialog"] button', "关闭");
    await waitFor('!document.querySelector("[role=dialog]")');
    await clickText("main button", "网络配置");
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '网络与端口配置'`);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    await clickText("main button", "接入指南");
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '多协议兼容与客户端接入指南'`);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');

    const clickCsTab = (label) => ev(`[...document.querySelectorAll('.vui-tabs__item, [role="tab"]')].find(el => el.innerText.includes(${JSON.stringify(label)})).click()`);
    await clickCsTab("客户端 Key");
    await waitFor(`document.querySelector('.cs-key-card')?.innerText.includes('默认密钥')`);
    await clickText("main button", "新建 Key");
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '新建客户端 API Key'`);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    await clickText("main button", "配置策略");
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label')?.startsWith('客户端 Key 策略')`);
    await clickText('[role="dialog"] button', "取消");
    await waitFor('!document.querySelector("[role=dialog]")');

    await clickCsTab("账号池与调度");
    await waitFor(`document.querySelector('main')?.innerText.includes('调度策略')`);
    for (const width of [1040, 840, 830]) {
      await resize(width);
      await waitFor(`(() => {
        const grid = document.querySelector(".cs-member-grid");
        const cards = [...document.querySelectorAll(".cs-member-card")];
        if (!grid || cards.length !== 1) return false;
        const cols = getComputedStyle(grid).gridTemplateColumns.trim().split(/\\s+/).length;
        return cols >= 2 && cards[0].getBoundingClientRect().width < grid.getBoundingClientRect().width * 0.6;
      })()`);
    }
    await resize(1040);
    await clickText("main button", "调度设置");
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '调度策略与高级运行选项'`);
    await clickText('[role="dialog"] button', "取消");
    await waitFor('!document.querySelector("[role=dialog]")');

    await clickCsTab("模型与定价");
    for (const width of [840, 1040]) {
      await resize(width);
      await waitFor(`(() => {
        const toolbar = document.querySelector('.cs-model-toolbar');
        const search = toolbar?.querySelector('.cs-model-search')?.getBoundingClientRect();
        const buttons = toolbar?.querySelectorAll('button.vui-button');
        if (!search?.width || buttons.length !== 4) return false;
        const bounds = toolbar.getBoundingClientRect();
        return [...buttons].every(button => {
          const box = button.getBoundingClientRect();
          return box.top === search.top && box.height === search.height &&
            box.left >= search.right && box.right <= bounds.right + 1;
        });
      })()`);
    }
    await input('.cs-model-search input', '5.3-codex');
    await waitFor(`document.querySelectorAll('.cs-model-card').length === 1 &&
      document.querySelector('.cs-model-card strong')?.textContent === 'gpt-5.3-codex'`);
    await input('.cs-model-search input', '');
    await clickText("main button", "别名与过滤");
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '模型别名与过滤规则'`);
    await clickText('[role="dialog"] button', "取消");
    await waitFor('!document.querySelector("[role=dialog]")');
    await clickText("main button", "模型单价表");
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label')?.startsWith('模型单价表')`);
    await waitFor(`document.querySelector('[role="dialog"]')?.innerText.includes('GPT-5.4')`);
    await ev(`document.querySelector('[role="dialog"] [data-testid="pricing-sync-btn"]').click()`);
    await waitFor(`__fixture.calls.some(([c]) => c === 'model_pricing_sync_catalog')`);
    await waitFor(`document.querySelector('[role="dialog"]')?.innerText.includes('Gemini 3.1 Pro Preview')`);
    await ev(`document.querySelector('[role="dialog"] [data-testid="pricing-add-btn"]').click()`);
    await waitFor(`!!document.querySelector('.vui-modal[aria-label="新增模型定价"] input[placeholder*="claude-sonnet"]')`);
    await input('.vui-modal[aria-label="新增模型定价"] input[placeholder*="claude-sonnet"]', "my-custom-model");
    await clickText('.vui-modal[aria-label="新增模型定价"] button', "保存定价");
    await waitFor(`__fixture.calls.some(([c, a]) => c === 'model_pricing_save' && a.input.modelId === 'my-custom-model')`);
    await waitFor(`!document.querySelector('.vui-modal[aria-label="新增模型定价"]')`);
    await waitFor(`document.querySelector('[role="dialog"]')?.innerText.includes('my-custom-model')`);
    await clickText('[role="dialog"] button', "关闭");
    await waitFor('!document.querySelector("[role=dialog]")');

    await clickCsTab("统计与日志");
    await waitFor(`document.querySelector('main')?.innerText.includes('服务调用统计')`);
    await clickText(".cs-hero button", "停止服务");
    await waitFor(`document.querySelector('.cs-hero')?.innerText.includes('已停止')`);
    console.log("Codex Service page tabs, modals/drawers, start/stop and capsule toggle PASS");
  } catch (e) {
    failures.push("Codex: " + e.message);
  }
  try {
    await ev('__fixture.setCodexCount(1)');
    await resize(840, 560);
    await cmd("Page.navigate", { url: origin + "/#/accounts" });
    await waitFor('!!document.querySelector(".accounts-grid")');
    await clickText("main button", "添加账号");
    await waitFor(`!!document.querySelector('[role="dialog"] .vui-tabs__item')`);
    await clickText(drawer + " .vui-tabs__item", "Token / JSON");
    await waitFor(`!!document.querySelector('.accounts-file-input[multiple]')`);
    await ev(`(() => {
      const input = document.querySelector(".accounts-file-input");
      const files = new DataTransfer();
      for (const name of ["Alpha", "Beta", "Gamma"]) {
        files.items.add(new File([JSON.stringify({ name })], name + ".json", { type: "application/json" }));
      }
      input.files = files.files;
      input.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await waitFor(`document.querySelector(".cm-content")?.innerText.includes("Alpha") &&
      document.querySelector(".accounts-import-file")?.innerText.includes("已选 3 个文件")`);
    await wait(350);
    await captureTheme("codex-import-files");
    await ev('document.querySelector(".accounts-import-file .vui-select").click()');
    await waitFor('document.querySelectorAll(".vui-select__option").length === 3');
    await clickText(".vui-select__option", "2. Beta.json");
    await waitFor('document.querySelector(".cm-content")?.innerText.includes("Beta")');
    await clickText(".accounts-import-file button", "移除当前文件");
    await waitFor('document.querySelector(".cm-content")?.innerText.includes("Gamma")');
    await clickText(drawerBody + " button", "导入全部 2 个文件");
    await waitFor('!document.querySelector("[role=dialog]") && document.querySelector(".accounts-grid")?.innerText.includes("Gamma")');
    assert.deepEqual(await ev(`__fixture.calls
      .filter(([cmd]) => cmd === "accounts_add_auth_json_profile")
      .map(([, args]) => [args.alias, args.documents.map(text => JSON.parse(text).name)])`),
      [[null, ["Alpha", "Gamma"]]]);
    assert.deepEqual(await ev(`__fixture.calls.filter(([cmd]) => cmd === "codex_service_append_members").at(-1)[1].accountIds`),
      ["fixture-json-0", "fixture-json-1"]);
    console.log("Codex multi-file selection, preview, removal and single batch import PASS");
  } catch (e) {
    failures.push("Codex JSON import: " + e.message);
  } finally {
    await resize(1040, 720);
  }
  try {
    await cmd("Page.navigate", { url: origin + "/#/doubao-media" });
    await waitFor(`document.querySelector('.dm-hero h1')?.textContent?.trim() === '豆包媒体网关'`);
    await waitFor(`document.querySelector('.wishbox-nav .wishbox-nav__item[aria-label="豆包媒体网关"]')?.textContent?.trim() === '豆包媒体网关'`);
    await captureTheme("doubao-media-light");
    // 一键启动 -> 状态变为网关运行中 + 工位已登录
    await ev(`document.querySelector('[data-testid="dm-toggle-all"]').click()`);
    await waitFor(`document.querySelector('.dm-hero')?.innerText.includes('网关运行中')`);
    await waitFor(`document.querySelector('.dm-hero')?.innerText.includes('工位已登录')`);
    // 校验 1040px 与 840px 零横向溢出
    for (const width of [1040, 840]) {
      await resize(width);
      await waitFor(`(() => {
        const el = document.querySelector(".wishbox-content");
        return el && el.scrollWidth - el.clientWidth <= 0;
      })()`);
    }
    await resize(1040);
    // 切换 4 个标签页
    const clickDmTab = async (label) => {
      await ev(`(() => {
        const tabs = [...document.querySelectorAll('.dm-view [role="tab"]')];
        const target = tabs.find((el) => (el.innerText || '').replace(/\\s+/g, '').includes(${JSON.stringify(label)}));
        if (!target) throw new Error('Tab not found: ' + ${JSON.stringify(label)});
        target.click();
      })()`);
    };
    const clickDmSeg = async (label, scopeSel = ".dm-view") => {
      await ev(`(() => {
        const btns = [...document.querySelectorAll(${JSON.stringify(scopeSel + " .dm-seg button")})];
        const target = btns.find((el) => (el.innerText || '').includes(${JSON.stringify(label)}));
        if (!target) throw new Error('Seg not found: ' + ${JSON.stringify(label)});
        target.click();
      })()`);
    };
    await clickDmTab("方舟密钥池");
    await waitFor(`document.querySelector('main')?.innerText.includes('主密钥 #1')`);
    await clickDmTab("会话与预设");
    await waitFor(`document.querySelector('main')?.innerText.includes('可颂柴犬透明底立绘')`);
    await clickDmSeg("角色音色");
    await waitFor(`document.querySelector('main')?.innerText.includes('工坊店主·小桃')`);
    await clickDmSeg("本地音效");
    await waitFor(`document.querySelector('main')?.innerText.includes('box_open_pop')`);
    await clickDmTab("运行日志");
    await waitFor(`document.querySelector('main')?.innerText.includes('本地媒体网关已启动')`);
    // 切换新增的「MCP 教程」标签页并检查全部子视图 + 双宽度零溢出
    await clickDmTab("MCP教程");
    await waitFor(`document.querySelector('[data-testid="dm-mcp-tab"]')?.innerText.includes('支持一键接入的 AI 客户端')`);
    await captureTheme("doubao-media-mcp-setup");
    for (const width of [1040, 840]) {
      await resize(width);
      await waitFor(`(() => {
        const el = document.querySelector(".wishbox-content");
        return el && el.scrollWidth - el.clientWidth <= 0;
      })()`);
    }
    await resize(1040);
    await clickDmSeg("Agent 提示词");
    await waitFor(`document.querySelector('[data-testid="dm-mcp-tab"]')?.innerText.includes('.wishbox.backup')`);
    await clickText('[data-testid="dm-mcp-tab"] .dm-pill-bar button', "Codex");
    await waitFor(`document.querySelector('[data-testid="dm-mcp-tab"] pre')?.innerText.includes('[mcp_servers.doubao_media]')`);
    await captureTheme("doubao-media-mcp-prompt");
    await clickDmSeg("工具清单");
    await waitFor(`document.querySelector('[data-testid="dm-mcp-tab"]')?.innerText.includes('doubao_generate_image')`);
    await captureTheme("doubao-media-mcp-tools");
    await clickText('[data-testid="dm-mcp-tab"] button', "参数与示例");
    await waitFor(`document.querySelector('[role="dialog"]')?.innerText.includes('JSON 参数调用示例')`);
    await key("Escape", "Escape");
    await waitFor(`!document.querySelector('[role="dialog"]')`);
    await clickDmSeg("实战教程");
    await waitFor(`document.querySelector('[data-testid="dm-mcp-tab"]')?.innerText.includes('透明底素材生产')`);
    await clickDmSeg("API 与排障");
    await waitFor(`document.querySelector('[data-testid="dm-mcp-tab"]')?.innerText.includes('REF_IMAGE_NOT_RECEIVED')`);
    for (const width of [1040, 840]) {
      await resize(width);
      await waitFor(`(() => {
        const el = document.querySelector(".wishbox-content");
        return el && el.scrollWidth - el.clientWidth <= 0;
      })()`);
    }
    await resize(1040);
    await clickDmTab("服务概览");
    // 打开 MCP 接入弹窗并一键安装 Antigravity
    await clickText("main button", "MCP 接入");
    await waitFor(`document.querySelector('.vui-modal[aria-label="MCP 与 API 接入指南"]')?.innerText.includes('Antigravity')`);
    await clickText('.vui-modal[aria-label="MCP 与 API 接入指南"] button', "一键安装");
    await waitFor(`__fixture.calls.some(([c, a]) => c === 'doubao_media_install_mcp' && a.clientId === 'antigravity')`);
    await clickText('.vui-modal[aria-label="MCP 与 API 接入指南"] button', "完成");
    await waitFor(`!document.querySelector('.vui-modal[aria-label="MCP 与 API 接入指南"]')`);
    // 打开创作测试台抽屉并测试本地 SFX
    await ev(`document.querySelector('[data-testid="dm-open-studio"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.innerText.includes('Seedream 生图')`);
    await clickDmSeg("本地 SFX", '[role="dialog"]');
    await ev(`document.querySelector('[data-testid="dm-studio-run"]').click()`);
    await waitFor(`__fixture.calls.some(([c]) => c === 'doubao_media_generate_audio')`);
    await clickText('[role="dialog"] button', "关闭");
    await waitFor(`!document.querySelector('[role="dialog"]')`);
    // 全部停止恢复初始态
    await ev(`document.querySelector('[data-testid="dm-toggle-all"]').click()`);
    await waitFor(`document.querySelector('.dm-hero')?.innerText.includes('网关已停止')`);
    console.log("Doubao Media page tabs, modals/drawer, start/stop, MCP install and overflow PASS");
  } catch (e) {
    failures.push("DoubaoMedia: " + e.message);
  }
  try {
    await cmd("Page.navigate", { url: origin + "/#/antigravity" });
    await waitFor(
      'document.querySelector("main")?.innerText.includes("合成 AG 账号")',
    );
    console.log("AG route fixture PASS");
    await ev(
      "document.querySelector('main button[aria-label=\"更多账号操作\"]').click()",
    );
    await assertMenuIcons(dropdownItems, [
      ["探测全部配额", "#v-refresh-cw"],
      ["自动选择最佳可用账号", "#v-sparkles"],
      ["从 Cockpit Tools 同步（1）", "#v-folder-sync"],
      ["导入本机当前登录", "#v-download"],
      ["导出全部账号 JSON", "#v-upload"],
      ["操作记录", "#v-clipboard-list"],
    ]);
    await key("Escape", "Escape");
    console.log("AG more-menu icons PASS");
    for (const width of [1040, 840]) {
      await resize(width);
      await waitFor(`(() => {
        const bar = document.querySelector(".ag-view > .vui-tabs > .vui-tabs__bar");
        const tab = bar.querySelector("[role=tab]");
        const buttons = [...bar.querySelectorAll(".vui-tabs__extra button")];
        const viewport = bar.getBoundingClientRect();
        const tabBox = tab.getBoundingClientRect();
        return buttons.length === 6 && buttons.every(button => {
          const box = button.getBoundingClientRect();
          return box.left >= viewport.left && box.right <= viewport.right + 1 &&
            Math.abs((box.top + box.height / 2) - (tabBox.top + tabBox.height / 2)) < 8;
        }) && buttons.slice(0, 4).every(button => button.offsetWidth === button.offsetHeight) &&
          buttons[5].offsetWidth > buttons[4].offsetWidth;
      })()`);
    }
    // 包含 830px 以覆盖 macOS WKWebView 在 840px 最小窗口下预留 17px 滚动条槽后的真实可用宽度
    for (const width of [1040, 840, 830]) {
      await resize(width);
      await waitFor(`(() => {
        const grid = document.querySelector(".ag-accounts-grid");
        const cards = [...document.querySelectorAll(".ag-card")];
        if (!grid || cards.length !== 1) return false;
        const cols = getComputedStyle(grid).gridTemplateColumns.trim().split(/\\s+/).length;
        return cols >= 2 && cards[0].getBoundingClientRect().width < grid.getBoundingClientRect().width * 0.6;
      })()`);
    }
    await resize(1040);
    console.log("AG single account card does not span full row at 830/840/1040px PASS");
    // 校验 Antigravity 账号卡不同套餐状态色、底栏左右单行布局与点击卡片直接打开详情抽屉
    await ev(`__fixture.setAntigravityTier("g1-ultra-tier")`);
    await waitFor(`document.querySelector('.ag-card [data-testid="ag-tier-badge"]')?.innerText.trim() === 'ULTRA'`);
    assert.ok(
      await ev(`document.querySelector('.ag-card [data-testid="ag-tier-badge"]')?.style.getPropertyValue('--vui-tag-background').includes('purple')`),
    );
    await assertMemberBadgeIcon('.ag-card [data-testid="ag-tier-badge"]');
    for (const width of [1080, 1040, 840, 830]) {
      await resize(width);
      await waitFor(`(() => {
        const foot = document.querySelector(".ag-card__foot");
        const label = foot?.querySelector(":scope > small");
        const actions = foot?.querySelector(".ag-card__actions");
        if (!foot || !label || !actions) return false;
        const buttons = [...actions.querySelectorAll("button")];
        if (!/^探测：\\d{2}:\\d{2}$/.test(label.textContent.trim())) return false;
        const footBox = foot.getBoundingClientRect();
        const labelBox = label.getBoundingClientRect();
        const actionsBox = actions.getBoundingClientRect();
        const labelMid = labelBox.top + labelBox.height / 2;
        const actionsMid = actionsBox.top + actionsBox.height / 2;
        return label.scrollWidth <= label.clientWidth + 1 &&
          labelBox.left >= footBox.left - 1 &&
          labelBox.right <= actionsBox.left + 1 &&
          actionsBox.right <= footBox.right + 1 &&
          Math.abs(labelMid - actionsMid) < 4 &&
          buttons.length === 5 &&
          buttons.every(button => {
            const box = button.getBoundingClientRect();
            return Math.abs((box.top + box.height / 2) - actionsMid) < 4 &&
              box.right <= footBox.right + 1;
          });
      })()`);
    }
    await resize(1040);
    console.log("AG account card footer keeps Codex-style left-right single-row layout at 830/840/1040/1080px PASS");
    await ev(`__fixture.setAntigravityTier("g1-pro-tier")`);
    await waitFor(`document.querySelector('.ag-card [data-testid="ag-tier-badge"]')?.innerText.trim() === 'PRO'`);
    assert.ok(
      await ev(`document.querySelector('.ag-card [data-testid="ag-tier-badge"]')?.style.getPropertyValue('--vui-tag-background').includes('orange')`),
    );
    await assertMemberBadgeIcon('.ag-card [data-testid="ag-tier-badge"]');
    await ev(`document.querySelector('.ag-card').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label')?.startsWith('模型配额明细 ·')`);
    await assertMemberBadgeIcon('[role="dialog"] [data-testid="ag-detail-tier-badge"]');
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    await ev(`__fixture.setAntigravityTier(null)`);
    await waitFor(`document.querySelector('.ag-card [data-testid="ag-tier-badge"]')?.innerText.trim() === '待探测'`);
    await assertMemberBadgeIcon('.ag-card [data-testid="ag-tier-badge"]');
    console.log("AG account card colored tier badges and card-click detail drawer PASS");
    const privacy =
      "document.querySelector('.ag-view .vui-tabs__extra button[aria-label=\"邮箱隐私模式\"]')";
    const privacyBefore = await ev(privacy + '.getAttribute("aria-pressed")');
    await ev(privacy + ".click()");
    await waitFor(
      privacy +
        '.getAttribute("aria-pressed") !== ' +
        JSON.stringify(privacyBefore),
    );
    await ev(privacy + ".click()");
    console.log(
      "AG Tabs extra actions fit on one line at 840 and 1040 pixels PASS",
    );
    await clickText("main button", "添加账号");
    await waitFor("!!document.querySelector(" + JSON.stringify(drawer) + ")");
    const agAddSection = drawerBody + " .ag-drawer-section";
    const readDrawerActions = () =>
      readActionGeometry(
        agAddSection + " button.vui-button",
        ".ag-drawer-section",
      );
    await waitFor(`document.querySelector(${JSON.stringify(agAddSection)})?.textContent.includes("打开浏览器授权")`);
    await assertInlineDrawerActions(agAddSection, ["打开浏览器授权", "仅生成授权链接"]);
    const oauthActions = await readDrawerActions();
    assert.equal(oauthActions.length, 2);
    for (const action of oauthActions) {
      assert.ok(
        action.width < action.areaWidth - 16,
        "OAuth action must not fill the drawer",
      );
      assert.equal(action.lines, 1);
      assert.equal(action.contained, true);
      assert.equal(action.height, oauthActions[0].height);
      assert.equal(action.y, oauthActions[0].y);
    }
    await clickText(drawer + " .vui-tabs__item", "Token / JSON");
    await waitFor(
      "!!document.querySelector(" + JSON.stringify(drawer + " textarea") + ")",
    );
    await assertVueUiFieldFocus(drawer + " textarea");
    await assertInlineDrawerActions(agAddSection, ["校验并导入账号"]);
    console.log("Antigravity add drawer actions stay next to their OAuth and Token content PASS");
    const [bulkAction] = await readDrawerActions();
    assert.ok(
      bulkAction.width < bulkAction.areaWidth - 16,
      "Token import button must not fill the drawer",
    );
    for (const width of [360, 1040]) {
      await resize(width);
      await waitFor(`(() => {
        const field = document.querySelector('[role="dialog"] textarea');
        const area = field.closest(".ag-drawer-section").getBoundingClientRect();
        const box = field.getBoundingClientRect();
        return box.left >= area.left && Math.abs(box.right - area.right) < 2;
      })()`);
    }
    await clickText(drawer + " .vui-tabs__item", "一键迁移");
    await waitFor(
      'document.body.innerText.includes("从 Cockpit Tools 只读同步")',
    );
    assert.equal(await ev(`!!document.querySelector(${JSON.stringify(drawerFooter)})`), false);
    const readMigrationActions = () =>
      readActionGeometry(
        drawer + " .ag-migrate-card button.vui-button",
        ".ag-migrate-card",
      );
    for (const width of [1040, 360]) {
      await resize(width);
      const actions = await readMigrationActions();
      assert.equal(actions.length, 2);
      for (const action of actions) {
        assert.equal(
          action.lines,
          1,
          "Migration action title must stay on one line",
        );
        assert.equal(
          action.contained,
          true,
          "Migration action and label must fit inside the card",
        );
        assert.equal(
          action.belowInfo,
          width === 360,
          "Migration actions should move below their descriptions in narrow drawers",
        );
      }
    }
    await resize(1040);
    console.log("AG action widths, single-line labels and narrow drawer PASS");

    await key("Escape", "Escape");
    await waitFor("!document.querySelector(" + JSON.stringify(drawer) + ")");
    await ev(
      "document.querySelector('main button[aria-label=\"账号设置\"]').click()",
    );
    await waitFor(`!!document.querySelector(${JSON.stringify(drawerBody)})?.textContent.includes("后台定时自动刷新")`);
    await assertDrawerFooter(["保存设置"]);
    assert.equal(await ev(`(() => {
      const body = document.querySelector(${JSON.stringify(drawerBody)});
      const labels = [...body.querySelectorAll("button")].map(button => button.textContent.trim());
      return !labels.includes("保存 OAuth 客户端") && labels.includes("立即探测全部配额");
    })()`), true);
    await clickText(drawerFooter + " button", "保存设置");
    await waitFor(
      "__fixture.calls.some(([c])=>c==='antigravity_save_settings')",
    );
    await waitFor("!document.querySelector(" + JSON.stringify(drawer) + ")");
    await ev(
      'document.querySelector(".ag-view [role=tab][aria-selected=true]").focus()',
    );
    await key("ArrowRight", "ArrowRight");
    await waitFor('document.activeElement?.textContent.trim() === "会话用量"');
    await key("Enter", "Enter");
    await waitFor(
      "__fixture.calls.some(([c])=>c==='antigravity_sync_token_usage') && document.body.innerText.includes('API 等效参考费')",
    );
    await waitFor(
      'Array.from(document.querySelectorAll("main canvas")).some(canvas=>canvas.width>0 && canvas.height>0)',
    );
    await waitFor(
      '!!document.querySelector(".agu-table-foot .vui-pagination")',
    );
    await assertFooterColumns(
      ".agu-table-foot",
      "button",
      ".vui-pagination__navigation,.vui-pagination__input-navigation",
    );
    await ev(
      `document.querySelector('.agu-table-foot button[aria-label="下一页"]').click()`,
    );
    await waitFor(
      "__fixture.calls.some(([c,a])=>c==='antigravity_query_token_usage' && a.query.page===2)",
    );
    await waitFor(
      '!!document.querySelector(".agu-table-foot button:not(.vui-pagination button)")',
    );
    await ev('document.querySelector(".agu-table-foot button").click()');

    await waitFor(
      'document.body.innerText.includes("/fictional/data") && !!document.querySelector(' +
        JSON.stringify(drawer) +
        ")",
    );
    assert.equal(await ev(`!!document.querySelector(${JSON.stringify(drawerFooter)})`), false);
    assert.ok(await ev(`document.querySelector(${JSON.stringify(drawerBody)}).textContent.includes("切换目录")`));
    console.log(
      "AG add drawer tabs, settings save, usage dashboard/settings PASS",
    );
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    // 校验 Antigravity 会话用量页顶栏「模型单价」抽屉与全系统单价表实时共享
    await ev(`document.querySelector('.ag-view .vui-tabs__extra button[aria-label="模型单价表"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label')?.startsWith('模型单价表')`);
    await waitFor(`document.querySelector('[role="dialog"]')?.innerText.includes('my-custom-model')`);
    await clickText('[role="dialog"] button', "关闭");
    await waitFor('!document.querySelector("[role=dialog]")');
    // 校验系统设置页「模型定价」页签（编辑、自定义删除）
    await ev(`document.querySelector('a[aria-label="通用设置"]').click()`);
    await waitFor(`!!document.querySelector('section[aria-label="系统设置"] .vui-tabs__item')`);
    await clickText('section[aria-label="系统设置"] .vui-tabs__item', "模型定价");
    await waitFor(`document.querySelector('main')?.innerText.includes('my-custom-model')`);
    await ev(`document.querySelector('main button[aria-label="编辑 my-custom-model"]').click()`);
    await waitFor(`!!document.querySelector('.vui-modal[aria-label="编辑模型定价"] input[placeholder="例如 2.5"]')`);
    await input('.vui-modal[aria-label="编辑模型定价"] input[placeholder="例如 2.5"]', "9.9");
    await clickText('.vui-modal[aria-label="编辑模型定价"] button', "保存定价");
    await waitFor(`!document.querySelector('.vui-modal[aria-label="编辑模型定价"]')`);
    await waitFor(`document.querySelector('main')?.innerText.includes('$9.9')`);
    await ev(`document.querySelector('main button[aria-label="删除 my-custom-model"]').click()`);
    await waitFor(`!!document.querySelector('.vui-modal[aria-label="删除自定义定价"]')`);
    await clickText('.vui-modal[aria-label="删除自定义定价"] button', "删除");
    await waitFor(`__fixture.calls.some(([c, a]) => c === 'model_pricing_delete' && a.modelId === 'my-custom-model')`);
    await waitFor(`!document.querySelector('main')?.innerText.includes('my-custom-model')`);
    console.log("System settings model pricing tab edit and delete PASS");
    await ev(`document.querySelector('a[aria-label="Antigravity"]').click()`);
    await waitFor('!!document.querySelector(".ag-view .vui-tabs__item")');
    await ev('document.querySelector(".ag-view .vui-tabs__item").click()');
    await waitFor('document.querySelector("main")?.innerText.includes("合成 AG 账号")');
    await waitFor(
      'document.querySelector("main")?.innerText.includes("合成 AG 账号")',
    );
    await ev(`document.querySelector('main button[aria-label="编辑账号"]').click()`);
    await waitFor(`!!document.querySelector('[role="dialog"][aria-label="编辑账号信息"]')`);
    await assertDrawerFooter(["保存", "取消"]);
    await clickText(drawerFooter + " button", "取消");
    await waitFor('!document.querySelector("[role=dialog]")');
    const readsBefore = await ev(
      "__fixture.calls.filter(([c])=>c==='antigravity_accounts_snapshot').length",
    );
    await ev("__fixture.fire('antigravity://accounts-updated',null)");
    await waitFor(
      "__fixture.calls.filter(([c])=>c==='antigravity_accounts_snapshot').length>" +
        readsBefore,
    );
    await ev(`(() => {
      const button = document.querySelector('button[aria-label="切换到此账号"]');
      const { left, bottom } = button.getBoundingClientRect();
      button.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: left, clientY: bottom }));
    })()`);
    await assertMenuIcons(".vui-context-menu__item", [
      ["切换并重启 Antigravity", "#v-rotate-ccw"],
      ["仅写入凭据（不重启）", "#v-save"],
    ]);
    await clickText(".vui-context-menu__item", "仅写入凭据（不重启）");
    await waitFor(
      'document.body.innerText.includes("确认切换 Antigravity 账号？")',
    );
    await clickText("button", "取消");
    await waitFor(
      '!document.body.innerText.includes("确认切换 Antigravity 账号？")',
    );
    assert.equal(
      await ev(
        "__fixture.calls.filter(([c])=>c==='antigravity_switch_account').length",
      ),
      0,
    );
    await ev(
      "document.querySelector('button[aria-label=\"切换到此账号\"]').click()",
    );
    await waitFor(
      'document.body.innerText.includes("确认切换 Antigravity 账号？")',
    );
    await clickText("button", "仅写入凭据");
    await waitFor(
      "__fixture.calls.some(([c,a])=>c==='antigravity_switch_account'&&a.accountId==='fixture-ag'&&!a.restartApp)",
    );
    await ev(
      "document.querySelector('button[aria-label=\"删除账号\"]').click()",
    );
    await waitFor('document.body.innerText.includes("确认移除该账号？")');
    await clickText("button", "移除");
    await waitFor(
      "__fixture.calls.some(([c,a])=>c==='antigravity_delete_accounts'&&a.accountIds[0]==='fixture-ag')",
    );
    await waitFor(
      'document.querySelector(".ag-accounts-empty")?.innerText.includes("添加一个 Antigravity 账号开始使用")',
    );
    await assertFooterColumns(".ag-accounts-footer", "span", "button", true);
    await ev('document.querySelector(".ag-accounts-footer button").click()');
    await waitFor(
      'document.querySelector("[role=dialog]")?.innerText.includes("后台定时自动刷新")',
    );
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    console.log(
      "AG empty account count and plain refresh action share one row PASS",
    );

    assert.equal(
      await ev('document.querySelectorAll(".ag-accounts-empty button").length'),
      0,
    );
    assert.equal(
      await ev(
        '[...document.querySelectorAll(".ag-view button")].filter(button => button.textContent.trim() === "添加账号").length',
      ),
      1,
    );
    await clickText(".ag-view .vui-tabs__extra button", "添加账号");
    await waitFor(
      'document.querySelector("[role=dialog]")?.innerText.includes("Google OAuth")',
    );
    await clickText(drawer + " .vui-tabs__item", "一键迁移");
    await waitFor(
      'document.body.innerText.includes("从 Cockpit Tools 只读同步") && document.body.innerText.includes("导入本机客户端登录")',
    );
    await clickText(drawer + " .vui-tabs__item", "Token / JSON");
    await waitFor('!!document.querySelector("[role=dialog] textarea")');
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    console.log(
      "AG empty state has no duplicate button; toolbar retains all add paths PASS",
    );
    console.log("AG update event, safe confirm/cancel switch and remove PASS");
  } catch (e) {
    failures.push("Antigravity: " + e.message);
  }
  try {
    await cmd("Page.navigate", { url: origin + "/#/browser" });
    await waitFor(
      'document.querySelector(".browser-item .vui-status--success")?.textContent.trim() === "当前默认"',
    );
    await waitFor(
      '!!document.getElementById("v-lock-keyhole") && !!document.getElementById("status-success")',
    );
    const bindings =
      await ev(`[...document.querySelectorAll(".browser-current__bindings .vui-tag")].map(tag => ({
      label: tag.textContent.trim(), color: getComputedStyle(tag).backgroundColor, icon: tag.querySelector("use")?.getAttribute("xlink:href"),
    }))`);
    assert.deepEqual(
      bindings.map((tag) => tag.label),
      ["HTTPS", "HTTP", "HTML"],
    );
    assert.deepEqual(
      bindings.map((tag) => tag.icon),
      ["#v-lock-keyhole", "#v-globe", "#v-code"],
    );
    assert.equal(new Set(bindings.map((tag) => tag.color)).size, 3);
    assert.equal(
      await ev(
        'document.querySelector(".browser-item .vui-status use")?.getAttribute("xlink:href")',
      ),
      "#status-success",
    );
    const actionButtons =
      await ev(`[...document.querySelectorAll(".browser-item button[aria-label]")].map(button => ({
      normal: button.classList.contains("vui-button--normal"), variant: button.dataset.variant ?? null,
    }))`);
    assert.deepEqual(actionButtons, [{ normal: true, variant: null }]);
    await mode("light");
    await captureTheme("browser-light");
    await mode("dark");
    await captureTheme("browser-dark");
    const edges = await ev(`(() => {
      const canvas = document.createElement("canvas");
      const ctx = canvas.getContext("2d");
      function sample(background, foreground) {
        ctx.clearRect(0, 0, 1, 1);
        ctx.fillStyle = background;
        ctx.fillRect(0, 0, 1, 1);
        const before = ctx.getImageData(0, 0, 1, 1).data;
        ctx.fillStyle = foreground;
        ctx.fillRect(0, 0, 1, 1);
        const after = ctx.getImageData(0, 0, 1, 1).data;
        return Math.max(...[0, 1, 2].map(channel => Math.abs(before[channel] - after[channel])));
      }
      const panel = getComputedStyle(document.querySelector(".settings-group__list"));
      const row = getComputedStyle(document.querySelector(".browser-item + .browser-item"));
      const shell = getComputedStyle(document.querySelector(".wishbox-sidebar"));
      const bar = getComputedStyle(document.querySelector(".wishbox-windowbar"));
      const title = getComputedStyle(document.querySelector(".browser-current__name"));
      return {
        panel: sample(panel.backgroundColor, panel.borderTopColor),
        row: sample(panel.backgroundColor, row.borderTopColor),
        sidebar: sample(shell.backgroundColor, shell.borderRightColor),
        titlebar: sample(bar.backgroundColor, bar.borderBottomColor),
        text: sample(panel.backgroundColor, title.color),
        surface: sample(getComputedStyle(document.body).backgroundColor, panel.backgroundColor),
      };
    })()`);
    assert.ok(edges.panel > 0 && edges.panel <= 20, JSON.stringify(edges));
    assert.ok(edges.row > 0 && edges.row < edges.panel, JSON.stringify(edges));
    assert.equal(edges.sidebar, 0);
    assert.equal(edges.titlebar, 0);
    assert.ok(edges.text > 140 && edges.surface >= 8, JSON.stringify(edges));
    console.log("Dark browser surface, outlines and chrome PASS", edges);
    await mode("light");
    await clickText(".browser-item button", "设为默认");
    await waitFor(
      'document.querySelector(".browser-current__name")?.textContent.trim() === "绑定不一致"',
    );
    assert.equal(
      await ev('document.querySelectorAll(".browser-item .vui-status").length'),
      0,
    );
    assert.deepEqual(
      await ev(
        '[...document.querySelectorAll(".browser-current__bindings .vui-tag")].map(tag => tag.textContent.trim())',
      ),
      ["HTTPS：合成浏览器乙", "HTTP：未设置", "HTML：角色绑定不一致"],
    );
    console.log(
      "Browser normal action, association tags, icon status and mixed bindings PASS",
    );
  } catch (e) {
    failures.push("Browser: " + e.message);
  }
  try {
    await cmd("Page.navigate", { url: origin + "/#/twofa" });
    await waitFor('!!document.querySelector(".twofa-entry input")');
    await mode("light");
    await captureTheme("sidebar-light");
    const geometry = `(() => {
      const sidebar = document.querySelector(".wishbox-sidebar");
      const toggle = sidebar.querySelector(".wishbox-sidebar__toggle");
      const center = (box) => [box.left + box.width / 2, box.top + box.height / 2];
      const [side, button, icon] = [sidebar, toggle, toggle.querySelector("svg")].map(element => element.getBoundingClientRect());
      const theme = sidebar.querySelector(".wishbox-theme");
      const themeSwitch = theme.querySelector('[role="switch"]');
      const track = themeSwitch.querySelector(".vui-switch__track").getBoundingClientRect();
      const row = theme.getBoundingClientRect();
      return { boundary: center(button)[0] - side.right, middle: center(button)[1] - center(side)[1],
        iconX: center(icon)[0] - center(button)[0], iconY: center(icon)[1] - center(button)[1],
        switchSize: themeSwitch.dataset.size, switchWidth: track.width, switchHeight: track.height,
        switchFits: track.left >= row.left && track.right <= row.right && track.top >= row.top && track.bottom <= row.bottom };
    })()`;
    const measurements = [];
    const selector = ".wishbox-sidebar__toggle";
    for (const [width, height] of [[840, 560], [1040, 720], [1400, 900]]) {
      await resize(width, height);
      await waitFor(`innerWidth === ${width} && innerHeight === ${height}`);
      for (const folded of [false, true]) {
        await waitFor(`document.querySelector("${selector}").getAttribute("aria-expanded") === "${!folded}"`);
        measurements.push({ width, height, folded, ...(await ev(geometry)) });
        await ev(`document.querySelector("${selector}").click()`);
      }
    }
    assert.ok(
      measurements.every(({ boundary, middle, iconX, iconY }) =>
        [boundary, middle, iconX, iconY].every(delta => Math.abs(delta) <= 1),
      ),
      JSON.stringify(measurements),
    );
    console.log("Sidebar toggle stays centered in expanded and collapsed layouts PASS", measurements);
    assert.ok(
      measurements.every(({ switchSize, switchWidth, switchHeight, switchFits }) =>
        switchSize === "medium" && switchWidth === 34 && switchHeight === 20 && switchFits,
      ),
      "Sidebar theme switch must use the standard 34×20 track and fit in both sidebar layouts",
    );
    console.log("Sidebar theme switch uses standard size in expanded and collapsed layouts PASS");
  } catch (e) {
    failures.push("Sidebar toggle: " + e.message);
  } finally {
    await resize(1040);
  }
  try {
    await cmd("Page.navigate", { url: origin + "/#/twofa" });
    await waitFor('!!document.querySelector(".twofa-entry input")');
    await mode("dark");
    await captureTheme("twofa-dark");
    await assertVueUiFieldFocus(".twofa-entry input");
    await mode("light");
    console.log("Dark 2FA VueUI keyboard focus PASS");
  } catch (e) {
    failures.push("Dark 2FA UI: " + e.message);
  }
  try {
    await cmd("Page.navigate", { url: origin + "/#/snaptrans" });
    await waitFor(
      '!!document.querySelector(".snaptrans-hotkey .vui-dropdown-menu")',
    );
    const captureActions = ".capture-page .settings-group__actions button";
    assert.deepEqual(
      await ev(`[...document.querySelectorAll(${JSON.stringify(captureActions)})]
      .map(button => button.textContent.trim())`),
      ["开始截图", "刷新"],
    );
    await waitFor(`(() => {
      const button = document.querySelectorAll(${JSON.stringify(captureActions)})[1];
      return button.querySelector(".vui-icon--v-refresh-cw") &&
        button.offsetWidth > button.offsetHeight && parseFloat(getComputedStyle(button).borderTopWidth) > 0;
    })()`);
    assert.ok(
      await ev(
        'document.querySelector(".snaptrans-hotkey")?.textContent.includes("开始截图")',
      ),
    );
    const refreshCalls = (name) =>
      `__fixture.calls.filter(([cmd]) => cmd === ${JSON.stringify(name)}).length`;
    const permissionReads = await ev(refreshCalls("snaptrans_permission"));
    const settingsReads = await ev(refreshCalls("settings_load"));
    await clickText(captureActions, "刷新");
    await waitFor(`${refreshCalls("snaptrans_permission")} > ${permissionReads} &&
      ${refreshCalls("settings_load")} > ${settingsReads}`);
    console.log(
      "Capture toolbar offers capture and refresh, re-reads settings and permission PASS",
    );
    await ev(
      'document.querySelector(".snaptrans-hotkey .wishbox-hotkey-menu-icon").click()',
    );
    await assertMenuIcons(dropdownItems, [
      ["修改快捷键", "#v-keyboard"],
      ["清空", "#v-trash"],
      ["恢复默认", "#v-rotate-ccw"],
    ]);
    await key("Escape", "Escape");
    console.log("Capture hotkey menu icons PASS");

    await cmd("Emulation.setDeviceMetricsOverride", {
      width: 1040,
      height: 280,
      deviceScaleFactor: 1,
      mobile: false,
    });
    const readScrollbar = () =>
      ev(`(() => {
      const main = document.querySelector(".wishbox-content");
      const bar = getComputedStyle(main, "::-webkit-scrollbar");
      const thumb = getComputedStyle(main, "::-webkit-scrollbar-thumb");
      const track = getComputedStyle(main, "::-webkit-scrollbar-track");
      return { width: bar.width, height: bar.height, color: thumb.backgroundColor,
        radius: thumb.borderTopLeftRadius, track: track.backgroundColor };
    })()`);
    const readNeutral = () =>
      ev(`(() => {
      const html = document.documentElement;
      const root = getComputedStyle(html);
      const body = getComputedStyle(document.body);
      const pairs = [
        ["--app-bg", "--vui-color-bg-page"],
        ["--app-sidebar", "--vui-color-bg-subtle"],
        ["--app-surface", "--vui-color-bg-base"],
        ["--app-border", "--vui-color-border-structure"],
        ["--app-divider", "--vui-color-border-shallow"],
        ["--app-text", "--vui-color-text-base"],
        ["--app-text-2", "--vui-color-text-secondary"],
      ];
      const sample = document.createElement("span");
      sample.style.backgroundColor = "var(--vui-color-fill-scrollbar)";
      document.body.append(sample);
      const thumb = getComputedStyle(sample).backgroundColor;
      sample.remove();
      return {
        customPalette: [...html.style].filter(name => name.startsWith("--vui-theme-neutral-")),
        mismatches: pairs.filter(([app, library]) =>
          body.getPropertyValue(app).trim() !== root.getPropertyValue(library).trim()
        ),
        thumb,
        dark: html.classList.contains("dark"),
      };
    })()`);
    await mode("light");
    const lightNeutral = await readNeutral();
    assert.deepEqual(lightNeutral.customPalette, []);
    assert.deepEqual(lightNeutral.mismatches, []);
    assert.equal(lightNeutral.dark, false);
    await waitFor(`(() => {
      const main = document.querySelector(".wishbox-content");
      main.scrollTop = 48;
      return main.scrollTop > 0;
    })()`);
    const light = await readScrollbar();
    assert.equal(light.width, "10px");
    assert.equal(light.height, "10px");
    assert.equal(light.track, "rgba(0, 0, 0, 0)");
    assert.equal(light.radius, "999px");
    assert.notEqual(light.color, light.track);
    assert.equal(light.color, lightNeutral.thumb);
    await mode("dark");
    const darkNeutral = await readNeutral();
    assert.deepEqual(darkNeutral.customPalette, []);
    assert.deepEqual(darkNeutral.mismatches, []);
    assert.equal(darkNeutral.dark, true);
    const dark = await readScrollbar();
    assert.deepEqual({ ...dark, color: light.color }, light);
    assert.notEqual(dark.color, light.color);
    assert.equal(dark.color, darkNeutral.thumb);
    await mode("light");
    assert.deepEqual(await readNeutral(), lightNeutral);
    console.log(
      "Default VueUI neutral surfaces and scrollbar colors in light→dark→light PASS",
    );
  } catch (e) {
    failures.push("Capture UI: " + e.message);
  }
  try {
    await resize(1040, 720);
    await mode("light");
    await ev(`document.querySelector('.wishbox-nav .wishbox-nav__item[aria-label="Codex 登录"]').click()`);
    await waitFor('document.querySelector(".al-hero h1")?.textContent.trim() === "Codex 登录"');
    await waitFor('document.querySelector(\'[data-testid="auto-login-saved-list"]\')?.innerText.includes("saved-demo@example.invalid")');
    const savedRow = 'document.querySelector(\'[data-testid="auto-login-saved-list"] li\')';
    /** 按邮箱打开对应行的菜单，等待 VueUI 将可选项挂载到浮层。 */
    async function openSavedMenu(email) {
      const trigger = `[data-testid="auto-login-saved-list"] .vui-menu-trigger-text[aria-label="更多操作，${email}"]`;
      await ev(`document.querySelector(${JSON.stringify(trigger)}).click()`);
      await waitFor(`!!document.querySelector(${JSON.stringify(dropdownItems)})`);
    }
    await waitFor(`${savedRow}.querySelectorAll(".al-row-card__meta .vui-tag__icon svg use").length === 2`);
    const tagColors = await ev(`[...${savedRow}.querySelectorAll(".al-row-card__meta .vui-tag")].map(tag => getComputedStyle(tag).color)`);
    assert.equal(new Set(tagColors).size, 2);
    assert.match(await ev(`${savedRow}.querySelector("time.al-row-card__time").innerText`), /^\d{2}\/\d{2}\s+\d{2}:\d{2}$/);
    assert.equal(await ev(`${savedRow}.nextElementSibling.querySelector(".al-row-card__time").innerText`), "尚未完成首次登录");
    // 长错误提示使用 VueUI Typography 默认折叠 2 行并支持展开/收起
    await waitFor(`document.querySelector('[data-testid="auto-login-saved-list"] .al-row-card__error.vui-typography .vui-typography__expand')?.textContent?.trim() === '展开'`);
    const collapsedErrHeight = await ev(`document.querySelector('[data-testid="auto-login-saved-list"] .al-row-card__error').getBoundingClientRect().height`);
    assert.ok(collapsedErrHeight <= 40, `Collapsed 2-line error height expected <= 40px, got ${collapsedErrHeight}`);
    await captureTheme("auto-login-light");
    await ev(`document.querySelector('[data-testid="auto-login-saved-list"] .al-row-card__error .vui-typography__expand').click()`);
    await waitFor(`document.querySelector('[data-testid="auto-login-saved-list"] .al-row-card__error .vui-typography__expand')?.textContent?.trim() === '收起'`);
    await waitFor(`document.querySelector('[data-testid="auto-login-saved-list"] .al-row-card__error')?.innerText.includes('help.openai.com')`);
    const expandedErrHeight = await ev(`document.querySelector('[data-testid="auto-login-saved-list"] .al-row-card__error').getBoundingClientRect().height`);
    assert.ok(expandedErrHeight > collapsedErrHeight, `Expanded error height (${expandedErrHeight}) must exceed collapsed height (${collapsedErrHeight})`);
    await captureTheme("auto-login-light-expanded");
    await ev(`document.querySelector('[data-testid="auto-login-saved-list"] .al-row-card__error .vui-typography__expand').click()`);
    await waitFor(`document.querySelector('[data-testid="auto-login-saved-list"] .al-row-card__error .vui-typography__expand')?.textContent?.trim() === '展开'`);
    await mode("dark");
    await captureTheme("auto-login-dark");
    await mode("light");
    for (const width of [1040, 840]) {
      await resize(width, 720);
      await wait(40);
      assert.ok(await ev(`[...document.querySelectorAll('[data-testid="auto-login-saved-list"] li')].every(row => {
        const actions = row.querySelector(".al-row-card__actions .vui-menu-trigger-text");
        const time = row.querySelector(".al-row-card__time");
        const trigger = actions.getBoundingClientRect();
        const stamp = time.getBoundingClientRect();
        const style = getComputedStyle(actions);
        return row.querySelectorAll(".al-row-card__actions button").length === 1
          && actions.textContent.trim() === "更多操作" && style.opacity === "1" && style.pointerEvents === "auto"
          && getComputedStyle(time).position === "absolute" && !time.closest(".vui-tag")
          && Math.abs(trigger.right - stamp.right) < 1 && trigger.bottom <= stamp.top
          && row.querySelector("strong").getBoundingClientRect().right < trigger.left
          && [...row.querySelectorAll(".al-row-card__meta .vui-tag")].every(tag => tag.getBoundingClientRect().right < stamp.left);
      })`), `已存密钥串应仅显示更多操作入口，与时间靠右对齐且不遮挡正文（${width}px）`);
      assert.equal(
        await ev('document.querySelector(".wishbox-content").scrollWidth - document.querySelector(".wishbox-content").clientWidth'),
        0,
        `Auto-login page must not overflow horizontally at ${width}px`,
      );
    }
    await openSavedMenu("saved-demo@example.invalid");
    await assertMenuIcons(dropdownItems, [
      ["重新授权", "#v-refresh-cw"],
      ["更换 2FA", "#v-key-round"],
      ["停用", "#v-power"],
      ["删除", "#v-trash"],
    ]);
    await captureTheme("auto-login-saved-menu");
    await clickText(dropdownItems, "更换 2FA");
    const twofaModal = '.vui-modal[aria-label="更换 ChatGPT 2FA"]';
    await waitFor(`document.querySelector(${JSON.stringify(twofaModal)})?.innerText.includes("saved-demo@example.invalid")`);
    await clickText(twofaModal + " button", "取消");
    await waitFor(`!document.querySelector(${JSON.stringify(twofaModal)})`);
    await openSavedMenu("banned-saved@example.invalid");
    await assertMenuIcons(dropdownItems, [
      ["错误截图", "#v-image"],
      ["立即登录", "#v-play"],
      ["更换 2FA", "#v-key-round"],
      ["启用", "#v-power"],
      ["删除", "#v-trash"],
    ]);
    await clickText(dropdownItems, "错误截图");
    await waitFor(`document.querySelector('[data-testid="auto-login-screenshot-drawer"]')?.innerText.includes("banned-saved@example.invalid")`);
    await clickText('[role="dialog"] button', "关闭");
    await waitFor('!document.querySelector("[role=dialog]")');
    await resize(1040, 720);
    // 批量自动登录抽屉
    await ev(`document.querySelector('[data-testid="auto-login-open-batch-btn"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '批量自动登录'`);
    await wait(350);
    await captureTheme("auto-login-batch-drawer");
    const reminderSwitch = `document.querySelector('[aria-label="首次登录成功后提醒更换 2FA"]')`;
    assert.equal(await ev(`${reminderSwitch}.getAttribute("aria-checked")`), "true");
    await resize(840, 560);
    await wait(120);
    assert.ok(await ev(`${reminderSwitch}.getBoundingClientRect().bottom <=
      document.querySelector(".vui-drawer-footer").getBoundingClientRect().top`), "小窗口中首次登录提醒开关应完整可见");
    await captureTheme("auto-login-batch-compact");
    await resize(1040, 720);
    await assertDrawerFooter(["开始批量登录", "清空", "取消", "只保存信息"]);
    assert.ok(await ev(`(() => {
      const button = document.querySelector('[data-testid="auto-login-save-only-btn"]');
      const footer = button.closest(".vui-drawer-footer");
      const right = footer.getBoundingClientRect().right - parseFloat(getComputedStyle(footer).paddingRight);
      return button.disabled && Math.abs(button.getBoundingClientRect().right - right) < 1;
    })()`), "无输入时只保存信息按钮应禁用并靠右对齐");
    await input('[aria-label="批量密钥账号串输入框"]', 'batch-one@example.invalid----Pass#1----JBSWY3DPEHPK3PXP\nsaved-demo@example.invalid----Pass#2----KRSXG5CTMVRXEZLU');
    await ev(`document.querySelector('[data-testid="auto-login-start-btn"]').click()`);
    await waitFor('__fixture.calls.some(([c]) => c === "accounts_auto_login_batch")');
    await waitFor('!document.querySelector("[role=dialog]")');
    await waitFor('document.querySelector(\'[data-testid="auto-login-job-list"]\')?.innerText.includes("batch-one@example.invalid")');
    await assertMemberBadgeIcon('[data-testid="auto-login-job-list"] [data-testid="al-job-plan-badge"]');
    await wait(200);
    await captureTheme("auto-login-queue-tab");
    assert.deepEqual(await ev(`[...document.querySelectorAll(".al-job-reminder")].map(el =>
      el.closest("li").querySelector("strong").innerText)`), ["batch-one@example.invalid"]);
    const securityCalls = `__fixture.calls.filter(([cmd, args]) => cmd === "antigravity_open_url"
      && args.url === "https://chatgpt.com/settings/security")`;
    assert.equal(await ev(`${securityCalls}.length`), 0);
    await clickText(".al-job-reminder button", "打开安全设置");
    await waitFor(`${securityCalls}.length === 1`);
    assert.deepEqual(await ev(`${securityCalls}[0][1]`), { url: "https://chatgpt.com/settings/security" });
    assert.equal(await ev(`__fixture.calls.some(([cmd]) => cmd === "accounts_auto_login_change_twofa")`), false);
    // 从登录队列打开抽屉，关闭随登录保存的选项后仍可单独保存
    await ev(`document.querySelector('[data-testid="auto-login-open-batch-btn"]').click()`);
    await waitFor(`!!document.querySelector('[data-testid="auto-login-save-only-btn"]')`);
    assert.equal(await ev(`${reminderSwitch}.getAttribute("aria-checked")`), "true");
    await ev(`${reminderSwitch}.click()`);
    await waitFor(`${reminderSwitch}?.getAttribute("aria-checked") === "false" && !${reminderSwitch}.disabled`);
    assert.deepEqual(await ev(`__fixture.calls.findLast(([cmd]) => cmd === "accounts_auto_login_save_settings")[1]`),
      { settings: { remindTwofaOnFirstLogin: false } });
    await clickText('[role="dialog"] button', "取消");
    await waitFor('!document.querySelector("[role=dialog]")');
    await ev(`document.querySelector('[data-testid="auto-login-open-batch-btn"]').click()`);
    await waitFor(`${reminderSwitch}?.getAttribute("aria-checked") === "false"`);
    await ev(`document.querySelector('[aria-label="批量登录时加密保存到本机"]').click()`);
    await input('[aria-label="批量密钥账号串输入框"]', "save-only@example.invalid----fixture----JBSWY3DPEHPK3PXP");
    await ev(`document.querySelector('[data-testid="auto-login-save-only-btn"]').click()`);
    await waitFor('!document.querySelector("[role=dialog]")');
    await waitFor(`document.querySelector('[data-testid="auto-login-saved-list"]')?.innerText.includes("save-only@example.invalid")`);
    assert.deepEqual(await ev(`__fixture.calls
      .filter(([cmd]) => ["accounts_auto_login_batch", "accounts_auto_login_save_batch"].includes(cmd))
      .map(([cmd, args]) => [cmd, Object.keys(args).sort()])`), [
      ["accounts_auto_login_batch", ["joinApiPool", "save", "text"]],
      ["accounts_auto_login_save_batch", ["text"]],
    ]);
    assert.ok(await ev(`[...document.querySelectorAll('.al-row-card')].some(row =>
      row.innerText.includes('save-only@example.invalid') && row.innerText.includes('仅手动登录'))`));
    await openSavedMenu("save-only@example.invalid");
    await clickText(dropdownItems, "立即登录");
    await waitFor('__fixture.calls.some(([c, a]) => c === "accounts_auto_login_start_saved" && a.email === "save-only@example.invalid")');
    // 邮箱验证码补录抽屉
    await ev('__fixture.triggerAutoLoginPending("batch-need@example.invalid")');
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '补录邮箱验证码'`);
    await wait(350);
    await captureTheme("auto-login-code-drawer");
    await input('[aria-label="输入邮箱验证码"]', '654321');
    await clickText('[role="dialog"] button', '提交验证');
    await waitFor('__fixture.calls.some(([c, a]) => c === "accounts_auto_login_provide_code" && a.code === "654321")');
    await waitFor('!document.querySelector("[role=dialog]")');
    // 失败现场截图与诊断预览抽屉
    await ev('__fixture.triggerAutoLoginFailedWithScreenshot("banned-demo@example.invalid")');
    await waitFor('!!document.querySelector(\'[data-testid="auto-login-view-screenshot-btn"]\')');
    assert.equal(
      await ev(`(() => {
        const errCard = document.querySelector('[data-testid="auto-login-job-list"] .al-row-card.is-abnormal');
        const okCard = document.querySelector('[data-testid="auto-login-job-list"] .al-row-card:not(.is-abnormal)');
        if (!errCard || !okCard) return false;
        return getComputedStyle(errCard).backgroundColor !== getComputedStyle(okCard).backgroundColor;
      })()`),
      true,
      "Abnormal auto-login job card must have a subtle tinted error background",
    );
    await ev(`document.querySelector('[data-testid="auto-login-view-screenshot-btn"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '自动登录失败现场截图'`);
    await waitFor('__fixture.calls.some(([c]) => c === "accounts_auto_login_read_screenshot")');
    await waitFor('!!document.querySelector(\'[data-testid="auto-login-screenshot-img"]\')');
    await clickText('[role="dialog"] button', '关闭');
    await waitFor('!document.querySelector("[role=dialog]")');
    // 自动重授权设置抽屉
    await ev(`document.querySelector('button[aria-label="自动登录设置"]').click()`);
    await waitFor(`document.querySelector('[role="dialog"]')?.getAttribute('aria-label') === '自动登录与重授权设置'`);
    await wait(350);
    await captureTheme("auto-login-settings-drawer");
    await ev(`document.querySelector('[data-testid="auto-login-save-settings-btn"]').click()`);
    await waitFor('__fixture.calls.some(([c, args]) => c === "accounts_auto_login_save_settings" && "autoReauth" in args.settings)');
    await waitFor('!document.querySelector("[role=dialog]")');
    // 已存密钥串的重授权、启停与删除均应作用于所选账号。
    await ev(`[...document.querySelectorAll('.vui-tabs__item, [role="tab"]')].find(el => el.innerText.includes('已存密钥串')).click()`);
    await waitFor('!!document.querySelector(\'[data-testid="auto-login-saved-list"]\')');
    await openSavedMenu("saved-demo@example.invalid");
    await clickText(dropdownItems, "重新授权");
    await waitFor('__fixture.calls.some(([c, a]) => c === "accounts_auto_login_reauth" && a.email === "saved-demo@example.invalid")');
    await waitFor('!!document.querySelector(\'[data-testid="auto-login-job-list"]\')');
    await ev(`[...document.querySelectorAll('.vui-tabs__item, [role="tab"]')].find(el => el.innerText.includes('已存密钥串')).click()`);
    await waitFor('!!document.querySelector(\'[data-testid="auto-login-saved-list"]\')');
    for (const enabled of [false, true]) {
      await openSavedMenu("saved-demo@example.invalid");
      await clickText(dropdownItems, enabled ? "启用" : "停用");
      await waitFor(`__fixture.calls.some(([c, a]) => c === "accounts_auto_login_set_enabled" && a.email === "saved-demo@example.invalid" && a.enabled === ${enabled})`);
    }
    await openSavedMenu("saved-demo@example.invalid");
    await clickText(dropdownItems, "删除");
    const delModal = '.vui-modal[aria-label="删除本地密钥串"]';
    await waitFor(`!!document.querySelector(${JSON.stringify(delModal)})`);
    await clickText(delModal + ' button', '删除');
    await waitFor('__fixture.calls.some(([c, a]) => c === "accounts_auto_login_remove" && a.email === "saved-demo@example.invalid")');
    await waitFor(`!document.querySelector(${JSON.stringify(delModal)})`);
    console.log("Auto-login standalone menu, tabs, batch/settings/code drawers and saved credential management PASS");
  } catch (e) {
    failures.push("Auto-login UI: " + e.message);
  }
  console.log(
    JSON.stringify({
      consoleWarn,
      exceptions: exceptions.map((e) => e.exception?.description || e.text),
      state: await ev(
        "({calls:__fixture.calls.map(([m])=>m),unknown:__fixture.unknown})",
      ),
    }),
  );
  assert.deepEqual(failures, []);
  assert.deepEqual(consoleWarn, []);
  assert.deepEqual(exceptions, []);
  assert.deepEqual(await ev("__fixture.unknown"), []);
} finally {
  ws?.close();
  chrome.kill("SIGTERM");
  server.close();
  await chromeExited;
  await rm(profile, { recursive: true, force: true, maxRetries: 3 });
}
