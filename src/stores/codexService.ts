import { invoke } from "@tauri-apps/api/core";
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import type {
  AccessScope,
  AccountApiDetail,
  AccountQuotaFloors,
  AccountSpeedTier,
  AppendMembersResult,
  ClaudeCodeSettingsPreview,
  CliLaunchPlan,
  ClientBaseUrlHost,
  CodexModelRefreshReport,
  CodexServiceState,
  CustomRoutingRule,
  ModelAliasRule,
  ModelPricing,
  RequestLogPage,
  RequestLogQuery,
  RoutingStrategy,
  ServiceRequestDetail,
  ServiceStatsWindow,
  ServiceTestRequest,
  ServiceTestResult,
  ServiceTimeouts,
} from "../types/codexService";

export type CodexServiceTab = "overview" | "keys" | "accounts" | "models" | "logs";

export const useCodexServiceStore = defineStore("codexService", () => {
  const state = ref<CodexServiceState | null>(null);
  const loaded = ref(false);
  const loading = ref(false);
  const refreshingModels = ref(false);
  const error = ref("");
  const activeTab = ref<CodexServiceTab>("overview");
  const focusAccountId = ref<string | null>(null);

  const memberIdSet = computed(() => new Set(state.value?.collection.accountIds ?? []));
  const pausedIdSet = computed(() => new Set(state.value?.collection.pausedAccountIds ?? []));

  function isAccountInPool(accountId: string): boolean {
    return memberIdSet.value.has(accountId);
  }

  function isAccountPaused(accountId: string): boolean {
    return pausedIdSet.value.has(accountId);
  }

  type ReloadOutcome =
    | { ok: true; data: CodexServiceState }
    | { ok: false; message: string };
  let inflightReload: Promise<ReloadOutcome> | null = null;
  let pendingVisibleReloads = 0;

  /** 刷新账号模型，并等待共享状态读到刷新后的目录。 */
  async function refreshModels(): Promise<CodexModelRefreshReport> {
    refreshingModels.value = true;
    try {
      const result = await invoke<CodexModelRefreshReport>("codex_service_refresh_models");
      await inflightReload;
      await reload(true);
      return result;
    } finally {
      refreshingModels.value = false;
    }
  }

  async function reload(silent = false): Promise<CodexServiceState | null> {
    // 复用在飞状态拉取，同时通过计数器保持 silent=false 的 loading 与 error 语义
    if (!silent) {
      pendingVisibleReloads += 1;
      loading.value = true;
    }
    let task = inflightReload;
    if (!task) {
      const nextTask: Promise<ReloadOutcome> = invoke<CodexServiceState>("codex_service_get_state")
        .then((next): ReloadOutcome => {
          state.value = next;
          loaded.value = true;
          error.value = "";
          return { ok: true, data: next };
        })
        .catch((cause): ReloadOutcome => ({
          ok: false,
          message: cause instanceof Error ? cause.message : String(cause),
        }))
        .finally(() => {
          if (inflightReload === nextTask) {
            inflightReload = null;
          }
        });
      inflightReload = nextTask;
      task = nextTask;
    }
    try {
      const result = await task;
      if (result.ok) {
        return result.data;
      }
      if (!silent) {
        error.value = result.message;
      }
      return null;
    } finally {
      if (!silent) {
        pendingVisibleReloads = Math.max(0, pendingVisibleReloads - 1);
        if (pendingVisibleReloads === 0) {
          loading.value = false;
        }
      }
    }
  }

  async function toggleEnabled(enabled: boolean): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_toggle_enabled", { enabled });
    state.value = next;
    loaded.value = true;
    return next;
  }

  async function restart(): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_restart");
    state.value = next;
    return next;
  }

  async function updatePort(port: number): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_port", { port });
    state.value = next;
    return next;
  }

  async function killPort(): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_kill_port");
    state.value = next;
    return next;
  }

  async function changeRandomPort(): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_change_random_port");
    state.value = next;
    return next;
  }

  async function updateNetwork(input: {
    accessScope: AccessScope;
    clientBaseUrlHost: ClientBaseUrlHost;
    upstreamProxyUrl: string | null;
  }): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_network", { input });
    state.value = next;
    return next;
  }

  async function updateTimeouts(
    timeouts: ServiceTimeouts,
    activePresetId?: string,
  ): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_timeouts", {
      timeouts,
      activePresetId: activePresetId ?? null,
    });
    state.value = next;
    return next;
  }

  async function setDesktopCapsule(enabled: boolean): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_set_desktop_capsule", { enabled });
    state.value = next;
    return next;
  }

  /** 写入接管偏好，并同步当前页面共享的配置。 */
  async function setRestartOnTakeover(enabled: boolean): Promise<void> {
    await invoke("codex_service_set_restart_on_takeover", { enabled });
    await inflightReload;
    if (state.value) state.value.collection.restartCodexOnTakeover = enabled;
  }

  async function launchCodexDesktop(relaunchIfRunning = true): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_launch_codex_desktop", {
      relaunchIfRunning,
    });
    state.value = next;
    return next;
  }

  async function applyCodexTakeover(
    keyId?: string | null,
  ): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_apply_codex_takeover", {
      keyId: keyId ?? null,
    });
    state.value = next;
    return next;
  }

  async function restoreCodexTakeover(): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_restore_codex_takeover");
    state.value = next;
    return next;
  }

  async function previewClaudeCode(keyId?: string | null): Promise<ClaudeCodeSettingsPreview> {
    return await invoke<ClaudeCodeSettingsPreview>("codex_service_preview_claude_code", {
      keyId: keyId ?? null,
    });
  }

  async function applyClaudeCode(keyId?: string | null): Promise<ClaudeCodeSettingsPreview> {
    return await invoke<ClaudeCodeSettingsPreview>("codex_service_apply_claude_code", {
      keyId: keyId ?? null,
    });
  }

  async function restoreClaudeCode(): Promise<ClaudeCodeSettingsPreview> {
    return await invoke<ClaudeCodeSettingsPreview>("codex_service_restore_claude_code");
  }

  async function saveMembers(
    accountIds: string[],
    restrictFreeAccounts?: boolean,
  ): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_save_members", {
      accountIds,
      restrictFreeAccounts: restrictFreeAccounts ?? null,
    });
    state.value = next;
    return next;
  }

  async function appendMembers(accountIds: string[]): Promise<AppendMembersResult> {
    const result = await invoke<AppendMembersResult>("codex_service_append_members", { accountIds });
    state.value = result.state;
    loaded.value = true;
    return result;
  }

  async function removeMember(accountId: string): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_remove_member", { accountId });
    state.value = next;
    return next;
  }

  async function toggleMemberPaused(accountId: string, paused: boolean): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_toggle_member_paused", {
      accountId,
      paused,
    });
    state.value = next;
    return next;
  }

  async function recoverAccounts(accountIds: string[] = []): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_recover_accounts", { accountIds });
    state.value = next;
    return next;
  }

  async function updateMemberPolicy(input: {
    accountId: string;
    quotaFloors?: AccountQuotaFloors | null;
    concurrencyLimit?: number | null;
    speedTier?: AccountSpeedTier | null;
    excludedModels?: string[] | null;
    customRule?: CustomRoutingRule | null;
  }): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_member_policy", { input });
    state.value = next;
    return next;
  }

  async function getAccountApiDetail(accountId: string): Promise<AccountApiDetail> {
    return await invoke<AccountApiDetail>("codex_service_get_account_api_detail", { accountId });
  }

  async function updateRouting(input: {
    routingStrategy: RoutingStrategy;
    sessionAffinity: boolean;
    sessionAffinityTtlMs: number;
    sessionIdentityMapping?: boolean;
    maxRetryCredentials: number;
    maxRetryIntervalMs: number;
    disableCooling: boolean;
    transientCooldownMs: number;
    restrictFreeAccounts: boolean;
    immediateSseResponse: boolean;
    maxConcurrentImageRequests: number;
    maxAccountConcurrency: number;
    accountConcurrencyWaitMs: number;
    debugLogs: boolean;
    requestPayloadLogging: boolean;
    logRetentionDays: number;
  }): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_routing", { input });
    state.value = next;
    return next;
  }

  /** 仅更新上游过载/瞬时故障软冷却上限（毫秒），其余调度选项保持不变。 */
  async function updateTransientCooldown(transientCooldownMs: number): Promise<CodexServiceState> {
    const col = state.value?.collection;
    if (!col) {
      throw new Error("Codex 服务配置尚未加载");
    }
    const clampedMs = Math.max(0, Math.min(3_600_000, Math.round(transientCooldownMs)));
    return await updateRouting({
      routingStrategy: col.routingStrategy,
      sessionAffinity: col.sessionAffinity,
      sessionAffinityTtlMs: col.sessionAffinityTtlMs,
      sessionIdentityMapping: col.sessionIdentityMapping ?? true,
      maxRetryCredentials: col.maxRetryCredentials,
      maxRetryIntervalMs: col.maxRetryIntervalMs,
      disableCooling: col.disableCooling,
      transientCooldownMs: clampedMs,
      restrictFreeAccounts: col.restrictFreeAccounts,
      immediateSseResponse: col.immediateSseResponse,
      maxConcurrentImageRequests: col.maxConcurrentImageRequests,
      maxAccountConcurrency: col.maxAccountConcurrency,
      accountConcurrencyWaitMs: col.accountConcurrencyWaitMs,
      debugLogs: col.debugLogs,
      requestPayloadLogging: col.requestPayloadLogging,
      logRetentionDays: col.logRetentionDays,
    });
  }

  async function saveNamedPool(
    label: string,
    accountIds: string[],
    id?: string | null,
  ): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_save_named_pool", {
      id: id ?? null,
      label,
      accountIds,
    });
    state.value = next;
    return next;
  }

  async function deleteNamedPool(poolId: string): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_delete_named_pool", { poolId });
    state.value = next;
    return next;
  }

  async function createApiKey(
    label?: string | null,
    accountPoolId?: string | null,
  ): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_create_api_key", {
      label: label ?? null,
      accountPoolId: accountPoolId ?? null,
    });
    state.value = next;
    return next;
  }

  async function updateApiKey(input: {
    id: string;
    label?: string | null;
    enabled?: boolean | null;
    inheritAccountPool?: boolean | null;
    accountPoolId?: string | null;
    accountIds?: string[] | null;
    priorityAccountIds?: string[] | null;
    modelPrefix?: string | null;
    allowedModels?: string[] | null;
    excludedModels?: string[] | null;
    maxReasoningEffort?: string | null;
    tokenLimit?: number | null;
  }): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_api_key", { input });
    state.value = next;
    return next;
  }

  async function rotateApiKey(keyId: string): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_rotate_api_key", { keyId });
    state.value = next;
    return next;
  }

  async function resetApiKeyUsage(keyId: string): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_reset_api_key_usage", { keyId });
    state.value = next;
    return next;
  }

  async function deleteApiKey(keyId: string): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_delete_api_key", { keyId });
    state.value = next;
    return next;
  }

  async function updateModelRules(
    modelAliases: ModelAliasRule[],
    excludedModels: string[],
  ): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_model_rules", {
      modelAliases,
      excludedModels,
    });
    state.value = next;
    return next;
  }

  async function updateModelPricings(modelPricings: ModelPricing[]): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_model_pricings", {
      modelPricings,
    });
    state.value = next;
    return next;
  }

  async function repriceLogs(): Promise<number> {
    return await invoke<number>("codex_service_reprice_logs");
  }

  async function queryStats(startAt: number, endAt: number): Promise<ServiceStatsWindow> {
    return await invoke<ServiceStatsWindow>("codex_service_query_stats", { startAt, endAt });
  }

  async function queryLogs(query: RequestLogQuery): Promise<RequestLogPage> {
    return await invoke<RequestLogPage>("codex_service_query_logs", { query });
  }

  async function getLogDetail(idOrRequestId: number | string): Promise<ServiceRequestDetail | null> {
    if (typeof idOrRequestId === "number") {
      return await invoke<ServiceRequestDetail | null>("codex_service_get_log_detail", {
        id: idOrRequestId,
        requestId: null,
      });
    }
    return await invoke<ServiceRequestDetail | null>("codex_service_get_log_detail", {
      id: null,
      requestId: idOrRequestId,
    });
  }

  async function clearStats(): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_clear_stats");
    state.value = next;
    return next;
  }

  async function clearPayloads(): Promise<number> {
    return await invoke<number>("codex_service_clear_payloads");
  }

  async function testService(input: ServiceTestRequest): Promise<ServiceTestResult> {
    return await invoke<ServiceTestResult>("codex_service_test", { input });
  }

  async function updateDefaultSpeed(speedTier: AccountSpeedTier): Promise<CodexServiceState> {
    const next = await invoke<CodexServiceState>("codex_service_update_default_speed", {
      speedTier,
    });
    state.value = next;
    loaded.value = true;
    return next;
  }

  async function launchCli(input: {
    keyId?: string | null;
    workingDir?: string | null;
    customCommand?: string | null;
    openTerminal?: boolean;
  }): Promise<CliLaunchPlan> {
    const plan = await invoke<CliLaunchPlan>("codex_service_launch_cli", {
      input: {
        keyId: input.keyId ?? null,
        workingDir: input.workingDir ?? null,
        customCommand: input.customCommand ?? null,
        openTerminal: Boolean(input.openTerminal),
      },
    });
    if (input.openTerminal) {
      void reload(true);
    }
    return plan;
  }

  return {
    state,
    loaded,
    loading,
    refreshingModels,
    error,
    activeTab,
    focusAccountId,
    memberIdSet,
    pausedIdSet,
    isAccountInPool,
    isAccountPaused,
    reload,
    refreshModels,
    toggleEnabled,
    restart,
    updatePort,
    killPort,
    changeRandomPort,
    updateNetwork,
    updateTimeouts,
    setDesktopCapsule,
    setRestartOnTakeover,
    launchCodexDesktop,
    applyCodexTakeover,
    restoreCodexTakeover,
    previewClaudeCode,
    applyClaudeCode,
    restoreClaudeCode,
    saveMembers,
    appendMembers,
    removeMember,
    toggleMemberPaused,
    recoverAccounts,
    updateMemberPolicy,
    getAccountApiDetail,
    updateRouting,
    updateTransientCooldown,
    saveNamedPool,
    deleteNamedPool,
    createApiKey,
    updateApiKey,
    rotateApiKey,
    resetApiKeyUsage,
    deleteApiKey,
    updateModelRules,
    updateModelPricings,
    repriceLogs,
    queryStats,
    queryLogs,
    getLogDetail,
    clearStats,
    clearPayloads,
    testService,
    updateDefaultSpeed,
    launchCli,
  };
});
