import { invoke } from "@tauri-apps/api/core";
import { acceptHMRUpdate, defineStore } from "pinia";
import { computed, ref } from "vue";
import type {
  AntigravityAccountView,
  AntigravityAccountsSnapshot,
  AntigravityActivityEvent,
  AntigravityImportResult,
  AntigravityImportSources,
  AntigravityOAuthSession,
  AntigravityRefreshStats,
  AntigravityRehydrateStatus,
  AntigravitySettings,
  AntigravitySwitchResult,
  ConversationDetailResponse,
  ConversationSortField,
  DashboardBundleResponse,
  DashboardQueryRequest,
  DatePreset,
  SortDirection,
  TimeGranularity,
} from "../types/antigravity";
import { extractErrorMessage, getOverallQuotaScore } from "../features/antigravity/format";

export type AntigravityTab = "accounts" | "usage";

const PRIVACY_KEY = "ziyong.antigravity.privacy";

function readPrivacyPreference(): boolean {
  try {
    return localStorage.getItem(PRIVACY_KEY) === "1";
  } catch {
    return false;
  }
}

function defaultImportSources(): AntigravityImportSources {
  return {
    cockpitToolsAvailable: false,
    cockpitToolsAccountCount: 0,
    localDesktopAvailable: false,
    localIdeAvailable: false,
    appInstalled: false,
    ideInstalled: false,
  };
}

function defaultSettings(): AntigravitySettings {
  return {
    autoRefreshEnabled: true,
    autoRefreshIntervalMins: 15,
    autoSyncUsage: false,
    restartAppOnSwitch: true,
    confirmBeforeSwitch: true,
    lowQuotaThreshold: 20,
  };
}

/** Antigravity 账号总览与会话 Token 用量状态管理 */
export const useAntigravityStore = defineStore("antigravity", () => {
  const activeTab = ref<AntigravityTab>("accounts");
  const privacyMode = ref<boolean>(readPrivacyPreference());
  /** 共享响应式当前时间（毫秒），驱动倒计时实时跳动 */
  const nowMs = ref<number>(Date.now());

  // ---------- 账号总览与设置状态 ----------
  const accounts = ref<AntigravityAccountView[]>([]);
  const currentAccountId = ref<string | null>(null);
  const importSources = ref<AntigravityImportSources>(defaultImportSources());
  const settings = ref<AntigravitySettings>(defaultSettings());
  const events = ref<AntigravityActivityEvent[]>([]);
  const lastAutoRefreshAt = ref<number | null>(null);
  const nextAutoRefreshAt = ref<number | null>(null);
  const dataDir = ref<string>("");

  const accountsLoaded = ref(false);
  const loadingAccounts = ref(false);
  const accountsError = ref<string | null>(null);
  const refreshingAll = ref(false);
  const refreshingIds = ref<string[]>([]);
  const switchingId = ref<string | null>(null);
  const importing = ref(false);
  const savingSettings = ref(false);

  // ---------- 会话用量完整仪表盘状态 ----------
  const usageBundle = ref<DashboardBundleResponse | null>(null);
  const usageLoading = ref(false);
  const usageSyncing = ref(false);
  const usageError = ref<string | null>(null);
  const rehydrateUpdating = ref(false);

  const preset = ref<DatePreset>("30d");
  const customFrom = ref<string | null>(null);
  const customTo = ref<string | null>(null);
  const granularity = ref<TimeGranularity>("day");
  const modelFilter = ref("");
  const workspaceFilter = ref("");
  const kindFilter = ref("");
  const searchKeyword = ref("");
  const sortField = ref<ConversationSortField>("lastModifiedTime");
  const sortOrder = ref<SortDirection>("desc");
  const page = ref(1);
  const pageSize = ref(20);
  let usageSeq = 0;

  // ---------- 单会话审计抽屉状态 ----------
  const detailOpen = ref(false);
  const detailLoading = ref(false);
  const detailError = ref<string | null>(null);
  const detail = ref<ConversationDetailResponse | null>(null);
  const detailConversationId = ref<string | null>(null);
  let detailSeq = 0;

  const currentAccount = computed<AntigravityAccountView | null>(() => {
    if (!currentAccountId.value) return null;
    return accounts.value.find((item) => item.id === currentAccountId.value) ?? null;
  });

  const selectedHeatmapDate = computed<string | null>(() => {
    if (preset.value === "custom" && customFrom.value && customFrom.value === customTo.value) {
      return customFrom.value;
    }
    return null;
  });

  function tickNow(): void {
    nowMs.value = Date.now();
  }

  function setPrivacyMode(enabled: boolean): void {
    privacyMode.value = enabled;
    try {
      localStorage.setItem(PRIVACY_KEY, enabled ? "1" : "0");
    } catch {
      // 忽略存储限制
    }
  }

  function applySnapshot(snapshot: AntigravityAccountsSnapshot): void {
    accounts.value = snapshot.accounts;
    currentAccountId.value = snapshot.currentAccountId;
    importSources.value = snapshot.importSources;
    settings.value = snapshot.settings ?? defaultSettings();
    events.value = snapshot.events ?? [];
    lastAutoRefreshAt.value = snapshot.lastAutoRefreshAt ?? null;
    nextAutoRefreshAt.value = snapshot.nextAutoRefreshAt ?? null;
    dataDir.value = snapshot.dataDir ?? "";
    accountsLoaded.value = true;
    nowMs.value = Date.now();
  }

  function upsertView(view: AntigravityAccountView): void {
    const idx = accounts.value.findIndex((item) => item.id === view.id);
    if (idx >= 0) {
      accounts.value[idx] = view;
    } else {
      accounts.value.unshift(view);
    }
  }

  // ---------- 账号总览动作 ----------

  let accountsLoadInflight: Promise<void> | null = null;
  let accountsLoadSeq = 0;

  async function loadAccounts(silent = false): Promise<void> {
    if (accountsLoadInflight) {
      return accountsLoadInflight;
    }
    accountsLoadSeq += 1;
    if (!silent) {
      loadingAccounts.value = true;
      accountsError.value = null;
    }
    accountsLoadInflight = (async () => {
      try {
        const snapshot = await invoke<AntigravityAccountsSnapshot>("antigravity_accounts_snapshot");
        applySnapshot(snapshot);
      } catch (err) {
        if (!silent) {
          accountsError.value = extractErrorMessage(err);
        }
      } finally {
        if (!silent) {
          loadingAccounts.value = false;
        }
        accountsLoadInflight = null;
      }
    })();
    return accountsLoadInflight;
  }

  async function saveSettings(next: AntigravitySettings): Promise<AntigravitySettings> {
    savingSettings.value = true;
    const seqBefore = accountsLoadSeq;
    try {
      const saved = await invoke<AntigravitySettings>("antigravity_save_settings", {
        settings: next,
      });
      settings.value = saved;
      // 后端会 emit `antigravity://accounts-updated`；若保存期间已由事件触发快照拉取则复用/等待，
      // 避免重复请求两次 snapshot；若视图未挂载（无监听）或仅存在保存前的旧请求，则主动拉取一次。
      if (accountsLoadSeq > seqBefore) {
        if (accountsLoadInflight) {
          await accountsLoadInflight;
        }
      } else {
        if (accountsLoadInflight) {
          await accountsLoadInflight;
        }
        if (accountsLoadSeq === seqBefore) {
          await loadAccounts(true);
        }
      }
      settings.value = saved;
      return saved;
    } finally {
      savingSettings.value = false;
    }
  }

  async function clearEvents(): Promise<void> {
    await invoke("antigravity_clear_events");
    events.value = [];
  }

  async function openDataDir(target: "accounts" | "usage" = "accounts"): Promise<void> {
    await invoke("antigravity_open_data_dir", { target });
  }

  async function refreshAccount(accountId: string): Promise<AntigravityAccountView> {
    if (!refreshingIds.value.includes(accountId)) {
      refreshingIds.value = [...refreshingIds.value, accountId];
    }
    try {
      const updated = await invoke<AntigravityAccountView>("antigravity_refresh_account_quota", {
        accountId,
      });
      upsertView(updated);
      void loadAccounts(true);
      return updated;
    } finally {
      refreshingIds.value = refreshingIds.value.filter((id) => id !== accountId);
    }
  }

  async function refreshAllQuotas(): Promise<AntigravityRefreshStats> {
    refreshingAll.value = true;
    try {
      const stats = await invoke<AntigravityRefreshStats>("antigravity_refresh_all_quotas");
      await loadAccounts(true);
      return stats;
    } finally {
      refreshingAll.value = false;
    }
  }

  async function switchAccount(
    accountId: string,
    restartApp?: boolean,
  ): Promise<AntigravitySwitchResult> {
    switchingId.value = accountId;
    try {
      const result = await invoke<AntigravitySwitchResult>("antigravity_switch_account", {
        accountId,
        restartApp: restartApp ?? settings.value.restartAppOnSwitch,
      });
      currentAccountId.value = result.account.id;
      upsertView(result.account);
      void loadAccounts(true);
      return result;
    } finally {
      switchingId.value = null;
    }
  }

  /** 按剩余配额综合分自动选出最佳可用账号 */
  function pickBestAvailableAccount(): AntigravityAccountView | null {
    const candidates = accounts.value
      .map((acc) => ({ acc, score: getOverallQuotaScore(acc) }))
      .filter((item) => item.score >= 0)
      .sort((a, b) => b.score - a.score);
    return candidates[0]?.acc ?? null;
  }

  async function launchApp(): Promise<void> {
    await invoke("antigravity_launch_app");
  }

  async function importFromCockpitTools(): Promise<AntigravityImportResult> {
    importing.value = true;
    try {
      const result = await invoke<AntigravityImportResult>(
        "antigravity_import_from_cockpit_tools",
      );
      await loadAccounts();
      return result;
    } finally {
      importing.value = false;
    }
  }

  async function importLocalClient(): Promise<AntigravityAccountView> {
    importing.value = true;
    try {
      const view = await invoke<AntigravityAccountView>("antigravity_import_local_client");
      upsertView(view);
      await loadAccounts(true);
      return view;
    } finally {
      importing.value = false;
    }
  }

  async function importTokensOrJson(input: string): Promise<AntigravityImportResult> {
    importing.value = true;
    try {
      const result = await invoke<AntigravityImportResult>(
        "antigravity_import_tokens_or_json",
        { input },
      );
      await loadAccounts();
      return result;
    } finally {
      importing.value = false;
    }
  }

  async function startOAuth(openBrowser = true): Promise<AntigravityOAuthSession> {
    return invoke<AntigravityOAuthSession>("antigravity_oauth_start", { openBrowser });
  }

  async function submitOAuthCallback(loginId: string, callbackUrl: string): Promise<void> {
    await invoke("antigravity_oauth_submit_callback", { loginId, callbackUrl });
  }

  async function completeOAuth(loginId: string): Promise<AntigravityAccountView> {
    const view = await invoke<AntigravityAccountView>("antigravity_oauth_complete", { loginId });
    upsertView(view);
    await loadAccounts(true);
    return view;
  }

  async function cancelOAuth(): Promise<void> {
    await invoke("antigravity_oauth_cancel");
  }

  async function openExternalUrl(url: string): Promise<void> {
    await invoke("antigravity_open_url", { url });
  }

  async function updateAccountMeta(payload: {
    accountId: string;
    name?: string | null;
    notes?: string | null;
    tags?: string[];
  }): Promise<AntigravityAccountView> {
    const updated = await invoke<AntigravityAccountView>("antigravity_update_account_meta", {
      accountId: payload.accountId,
      name: payload.name ?? null,
      notes: payload.notes ?? null,
      tags: payload.tags ?? null,
    });
    upsertView(updated);
    void loadAccounts(true);
    return updated;
  }

  async function deleteAccounts(accountIds: string[]): Promise<void> {
    await invoke("antigravity_delete_accounts", { accountIds });
    await loadAccounts();
  }

  async function exportAccountsJson(accountIds: string[] = []): Promise<string> {
    const json = await invoke<string>("antigravity_export_accounts", { accountIds });
    void loadAccounts(true);
    return json;
  }

  // ---------- 会话用量查询与同步 ----------

  function buildUsageQuery(): DashboardQueryRequest {
    return {
      preset: preset.value,
      from: preset.value === "custom" ? (customFrom.value ?? undefined) : undefined,
      to: preset.value === "custom" ? (customTo.value ?? undefined) : undefined,
      granularity: granularity.value,
      model: modelFilter.value || undefined,
      workspace: workspaceFilter.value || undefined,
      kind: kindFilter.value || undefined,
      search: searchKeyword.value.trim() || undefined,
      tzOffsetMinutes: -new Date().getTimezoneOffset(),
      sort: sortField.value,
      order: sortOrder.value,
      page: page.value,
      pageSize: pageSize.value,
    };
  }

  async function queryUsage(): Promise<void> {
    const seq = ++usageSeq;
    usageLoading.value = true;
    usageError.value = null;
    try {
      const bundle = await invoke<DashboardBundleResponse>("antigravity_query_token_usage", {
        query: buildUsageQuery(),
      });
      if (seq === usageSeq) {
        usageBundle.value = bundle;
      }
    } catch (err) {
      if (seq === usageSeq) {
        usageError.value = extractErrorMessage(err);
      }
    } finally {
      if (seq === usageSeq) {
        usageLoading.value = false;
      }
    }
  }

  async function syncUsage(rebuild = false): Promise<void> {
    const seq = ++usageSeq;
    usageSyncing.value = true;
    usageError.value = null;
    try {
      const bundle = await invoke<DashboardBundleResponse>("antigravity_sync_token_usage", {
        rebuild,
        query: buildUsageQuery(),
      });
      if (seq === usageSeq) {
        usageBundle.value = bundle;
      }
    } catch (err) {
      if (seq === usageSeq) {
        usageError.value = extractErrorMessage(err);
      }
    } finally {
      if (seq === usageSeq) {
        usageSyncing.value = false;
      }
    }
  }

  async function setUsageDataDir(customDir: string | null): Promise<void> {
    const seq = ++usageSeq;
    usageSyncing.value = true;
    usageError.value = null;
    try {
      const bundle = await invoke<DashboardBundleResponse>("antigravity_set_token_usage_data_dir", {
        customDir,
        query: buildUsageQuery(),
      });
      if (seq === usageSeq) {
        usageBundle.value = bundle;
      }
    } catch (err) {
      if (seq === usageSeq) {
        usageError.value = extractErrorMessage(err);
      }
      throw err;
    } finally {
      if (seq === usageSeq) {
        usageSyncing.value = false;
      }
    }
  }

  async function toggleRehydrate(enabled: boolean): Promise<AntigravityRehydrateStatus> {
    rehydrateUpdating.value = true;
    try {
      const status = await invoke<AntigravityRehydrateStatus>(
        "antigravity_set_rehydrate_enabled",
        { enabled },
      );
      if (usageBundle.value) {
        usageBundle.value = {
          ...usageBundle.value,
          settings: {
            ...usageBundle.value.settings,
            rehydrate: status,
          },
        };
      }
      return status;
    } finally {
      rehydrateUpdating.value = false;
    }
  }

  function applyPreset(next: DatePreset): void {
    preset.value = next;
    if (next !== "custom") {
      customFrom.value = null;
      customTo.value = null;
    }
    page.value = 1;
    void queryUsage();
  }

  function toggleHeatmapDate(date: string): void {
    if (selectedHeatmapDate.value === date) {
      preset.value = "30d";
      customFrom.value = null;
      customTo.value = null;
    } else {
      preset.value = "custom";
      customFrom.value = date;
      customTo.value = date;
    }
    page.value = 1;
    void queryUsage();
  }

  function toggleSort(field: ConversationSortField): void {
    if (sortField.value === field) {
      sortOrder.value = sortOrder.value === "desc" ? "asc" : "desc";
    } else {
      sortField.value = field;
      sortOrder.value = "desc";
    }
    page.value = 1;
    void queryUsage();
  }

  function resetUsageFilters(): void {
    preset.value = "30d";
    customFrom.value = null;
    customTo.value = null;
    granularity.value = "day";
    modelFilter.value = "";
    workspaceFilter.value = "";
    kindFilter.value = "";
    searchKeyword.value = "";
    page.value = 1;
    void queryUsage();
  }

  async function openConversationDetail(conversationId: string): Promise<void> {
    const seq = ++detailSeq;
    detailConversationId.value = conversationId;
    detailOpen.value = true;
    detailLoading.value = true;
    detailError.value = null;
    try {
      const res = await invoke<ConversationDetailResponse>(
        "antigravity_get_conversation_token_detail",
        { conversationId },
      );
      if (seq === detailSeq) {
        detail.value = res;
      }
    } catch (err) {
      if (seq === detailSeq) {
        detailError.value = extractErrorMessage(err);
      }
    } finally {
      if (seq === detailSeq) {
        detailLoading.value = false;
      }
    }
  }

  function closeConversationDetail(): void {
    detailOpen.value = false;
  }

  return {
    activeTab,
    privacyMode,
    setPrivacyMode,
    nowMs,
    tickNow,
    accounts,
    currentAccountId,
    currentAccount,
    importSources,
    settings,
    events,
    lastAutoRefreshAt,
    nextAutoRefreshAt,
    dataDir,
    accountsLoaded,
    loadingAccounts,
    accountsError,
    refreshingAll,
    refreshingIds,
    switchingId,
    importing,
    savingSettings,
    loadAccounts,
    saveSettings,
    clearEvents,
    openDataDir,
    refreshAccount,
    refreshAllQuotas,
    switchAccount,
    pickBestAvailableAccount,
    launchApp,
    importFromCockpitTools,
    importLocalClient,
    importTokensOrJson,
    startOAuth,
    submitOAuthCallback,
    completeOAuth,
    cancelOAuth,
    openExternalUrl,
    updateAccountMeta,
    deleteAccounts,
    exportAccountsJson,

    usageBundle,
    usageLoading,
    usageSyncing,
    usageError,
    rehydrateUpdating,
    preset,
    customFrom,
    customTo,
    selectedHeatmapDate,
    granularity,
    modelFilter,
    workspaceFilter,
    kindFilter,
    searchKeyword,
    sortField,
    sortOrder,
    page,
    pageSize,
    queryUsage,
    syncUsage,
    setUsageDataDir,
    toggleRehydrate,
    applyPreset,
    toggleHeatmapDate,
    toggleSort,
    resetUsageFilters,

    detailOpen,
    detailLoading,
    detailError,
    detail,
    detailConversationId,
    openConversationDetail,
    closeConversationDetail,
  };
});

if (import.meta.hot) {
  import.meta.hot.accept(acceptHMRUpdate(useAntigravityStore, import.meta.hot));
}
