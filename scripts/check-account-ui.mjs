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
  let googleOAuthConfigured = true;
  let googleOAuthStatusGate = null;
  window.__fixture = {
    calls: [],
    unknown: [],
    setGoogleOAuthConfigured(value) {
      googleOAuthConfigured = value;
    },
    holdGoogleOAuthStatus() {
      googleOAuthStatusGate = Promise.withResolvers();
    },
    releaseGoogleOAuthStatus(fail = false) {
      googleOAuthStatusGate.resolve(fail);
      googleOAuthStatusGate = null;
    },
    setAntigravityAppInstalled(value) {
      agStore.importSources.appInstalled = value;
      this.fire("antigravity://accounts-updated", null);
    },
    postSnaptransNotice(message) {
      pendingNotices.push(message);
      this.fire("snaptrans://notice", null);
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
              remaining < 10 ? `最低剩余额度为 ${remaining}%，低于 10%，不能使用重置券` : null,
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
        case "antigravity_oauth_status":
          if (googleOAuthStatusGate && await googleOAuthStatusGate.promise) {
            throw "合成的 OAuth 状态读取失败";
          }
          return googleOAuthConfigured ? "managed" : "unconfigured";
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
    await ev("__fixture.setResetAllowance(9)");
    await waitFor(`${resetButton}?.getAttribute("aria-description")?.includes("低于 10%")`);
    await resetClick();
    assert.equal(await ev(`!!document.querySelector(${JSON.stringify(resetFirst)})`), false);
    await ev("__fixture.setResetAllowance(null)");
    await waitFor(`${resetButton}?.getAttribute("aria-description")?.includes("无法确认")`);
    await resetClick();
    assert.equal(await ev(resetCalls), 0);
    await ev("__fixture.setResetAllowance(10)");
    await waitFor(`!!${resetButton} && !${resetButton}.hasAttribute("aria-disabled")`);
    for (const width of [840, 1040, 1400]) {
      await resize(width);
      const bars = await ev(`(() => {
        const card = ${resetButton}.closest(".accounts-card");
        const main = card.closest("main");
        return {
          overflow: main.scrollWidth - main.clientWidth,
          limits: [...card.querySelectorAll(".accounts-limit")].map(limit => {
            const row = limit.getBoundingClientRect();
            const track = limit.querySelector(".vui-progress__track").getBoundingClientRect();
            const fill = limit.querySelector(".vui-progress__bar").getBoundingClientRect();
            return {
              fit: Math.abs(row.left - track.left) < 1 && Math.abs(row.right - track.right) < 1,
              percent: Math.round(fill.width / track.width * 100),
            };
          }),
        };
      })()`);
      assert.deepEqual(bars, {
        overflow: 0,
        limits: [100, 2, 4].map(percent => ({ fit: true, percent })),
      }, `quota track and fill must fit the card at ${width}px`);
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
    await ev(
      `document.querySelector('.accounts-footer button[aria-label="下一页"]').click()`,
    );
    await waitFor(
      'document.querySelector(".accounts-grid")?.innerText.includes("分页测试账号 13")',
    );
    console.log("Codex count and functional pagination share one row PASS");
  } catch (e) {
    failures.push("Codex: " + e.message);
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
    await resize(1040);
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
    await ev("__fixture.holdGoogleOAuthStatus()");
    await ev(
      "document.querySelector('main button[aria-label=\"账号设置\"]').click()",
    );
    await waitFor(`!!document.querySelector(${JSON.stringify(drawerBody)})?.textContent.includes("后台定时自动刷新")`);
    const assertNoManualOAuthInputs = async () => {
      assert.equal(await ev(`document.querySelector(${JSON.stringify(drawerBody)})?.textContent.includes("保存 OAuth 客户端")`), false);
    };
    await assertNoManualOAuthInputs();
    await ev("__fixture.releaseGoogleOAuthStatus()");
    await waitFor(
      `!!document.querySelector(${JSON.stringify(drawerBody)})?.textContent.includes("发布方已配置")`,
    );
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
    await ev("document.querySelector('main .vui-tabs__item').click()");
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
    await ev("__fixture.setGoogleOAuthConfigured(false); __fixture.setAntigravityAppInstalled(true)");
    await clickText(".ag-view .vui-tabs__extra button", "添加账号");
    await waitFor(`!!(${byText})(${JSON.stringify(drawer + " .vui-tabs__item")}, "Google OAuth")`);
    await clickText(drawer + " .vui-tabs__item", "Google OAuth");
    await waitFor(`!!document.querySelector(${JSON.stringify(agAddSection)})`);
    const officialButton = `${agAddSection} button`;
    await waitFor(`!!(${byText})(${JSON.stringify(officialButton)}, "打开官方 Antigravity")`);
    await assertInlineDrawerActions(agAddSection, ["打开官方 Antigravity"]);
    await waitFor(`Math.abs(document.querySelector(${JSON.stringify(drawer)}).getBoundingClientRect().right - innerWidth) < 0.5`);
    await captureTheme("antigravity-official-login");
    await clickText(officialButton, "打开官方 Antigravity");
    await waitFor('__fixture.calls.some(([cmd]) => cmd === "antigravity_launch_app")');
    assert.equal(await ev('__fixture.calls.some(([cmd]) => cmd === "antigravity_oauth_start" || cmd === "antigravity_import_local_client" || cmd === "antigravity_import_from_cockpit_tools")'), false);
    assert.equal(await ev(`document.querySelector(${JSON.stringify(agAddSection)})?.textContent.includes("不会把账号添加到随心百宝")`), true);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    await ev("__fixture.setAntigravityAppInstalled(false)");
    await clickText(".ag-view .vui-tabs__extra button", "添加账号");
    await waitFor(`!!(${byText})(${JSON.stringify(officialButton)}, "打开官方下载页")`);
    await clickText(officialButton, "打开官方下载页");
    await waitFor('__fixture.calls.some(([cmd, args]) => cmd === "antigravity_open_url" && args.url === "https://antigravity.google/download")');
    assert.equal(await ev('__fixture.calls.filter(([cmd]) => cmd === "antigravity_launch_app").length'), 1);
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    await ev("__fixture.holdGoogleOAuthStatus()");
    await ev(`document.querySelector('main button[aria-label="账号设置"]').click()`);
    await waitFor(`!!document.querySelector(${JSON.stringify(drawerBody)})?.textContent.includes("正在检查")`);
    await ev("__fixture.releaseGoogleOAuthStatus(true)");
    await waitFor(`!!document.querySelector(${JSON.stringify(drawerBody)})?.textContent.includes("暂时无法读取")`);
    await assertNoManualOAuthInputs();
    await key("Escape", "Escape");
    await waitFor('!document.querySelector("[role=dialog]")');
    console.log("Antigravity settings hide manual OAuth fields while checking or when status cannot be read PASS");
    console.log("Unconfigured Antigravity opens only the official app or its download page PASS");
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
      ["刷新"],
    );
    await waitFor(`(() => {
      const button = document.querySelector(${JSON.stringify(captureActions)});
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
      "Capture toolbar keeps only a labeled refresh button and re-reads settings and permission PASS",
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
