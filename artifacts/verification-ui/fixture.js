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
      lastError: "账号已被删除、封禁或停用：身份验证错误 你没有账户，因为该账户已被删除或停用。如果你认为这是错误，请通过我们的帮助中心 help.openai.com 联系我们。",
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
      logRetentionDays: 30,
      createdAt: Date.now(),
      updatedAt: Date.now(),
    },
    running: false,
    activeConnections: 0,
    baseUrl: "http://127.0.0.1:1455/v1",
    lanBaseUrl: null,
    modelIds: ["gpt-5.4", "gpt-5.4-mini", "gpt-5.3-codex"],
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
      pausedAccounts: 0,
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
        case "accounts_auto_login_batch": {
          const lines = String(args.text || "")
            .split(/\r?\n/)
            .map((l) => l.trim())
            .filter((l) => l && !l.startsWith("#"));
          const queuedEmails = lines.map((line, i) => line.split("----")[0] || `auto${i}@example.invalid`);
          for (const email of queuedEmails) {
            if (args.save !== false && !autoLoginSaved.some((r) => r.email === email)) {
              autoLoginSaved.unshift({
                email,
                profileId: null,
                enabled: true,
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
            autoLoginState.jobs.push({
              id: `job-${Date.now()}-${email}`,
              email,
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
          window.__fixture.fire("codex-auto-login://state", structuredClone(autoLoginState));
          return { queued: queuedEmails.length, errors: [], duplicates: [] };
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
mock();
location.hash = "/doubao-media";