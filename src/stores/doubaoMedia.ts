import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { acceptHMRUpdate, defineStore } from "pinia";
import { ref } from "vue";
import type {
  AddArkKeyItem,
  ArkKeyStrategy,
  ConversationDetail,
  ConversationItem,
  DoubaoAccountStrategy,
  DoubaoAlertState,
  DoubaoAlertType,
  DoubaoLogsResponse,
  DoubaoMediaState,
  IsolationReport,
  LegacyImportResult,
  PreviewFileResponse,
  SfxPresetItem,
  UpdateConfigInput,
  UpdateCredentialsInput,
  VoicePresetItem,
} from "../types/doubaoMedia";

function createEmptyAlertState(): DoubaoAlertState {
  return {
    active: null,
    soundEnabled: true,
    totalAnomalyCount: 0,
    highestSeverity: null,
    summaryText: "",
    lastDismissReason: null,
    updatedAt: "",
  };
}

export type DoubaoMediaTab = "overview" | "accounts" | "keys" | "sessions" | "logs" | "mcp";

function errText(cause: unknown): string {
  if (typeof cause === "string") return cause;
  if (cause instanceof Error) return cause.message;
  if (cause && typeof cause === "object" && "message" in cause) {
    return String((cause as { message: unknown }).message);
  }
  return String(cause ?? "未知错误");
}

function normalizeVoices(raw: unknown): VoicePresetItem[] {
  if (!raw || typeof raw !== "object") return [];
  const data = raw as { voices?: unknown };
  const source = data.voices ?? raw;
  if (Array.isArray(source)) {
    return source
      .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
      .map((item) => ({
        id: String(item.id ?? item.presetId ?? ""),
        name: String(item.name ?? ""),
        speakerId: String(item.speakerId ?? ""),
        v3VoiceId: item.v3VoiceId ? String(item.v3VoiceId) : undefined,
        persona: item.persona ? String(item.persona) : undefined,
        defaultEmotion: String(item.defaultEmotion ?? ""),
      }))
      .filter((item) => item.id.length > 0);
  }
  if (source && typeof source === "object") {
    return Object.entries(source as Record<string, Record<string, unknown>>).map(([id, v]) => ({
      id,
      name: String(v?.name ?? id),
      speakerId: String(v?.speakerId ?? ""),
      v3VoiceId: v?.v3VoiceId ? String(v.v3VoiceId) : undefined,
      persona: v?.persona ? String(v.persona) : undefined,
      defaultEmotion: String(v?.defaultEmotion ?? ""),
    }));
  }
  return [];
}

function normalizeSfxPresets(raw: unknown): SfxPresetItem[] {
  if (!raw || typeof raw !== "object") return [];
  const data = raw as { presets?: unknown };
  const source = data.presets;
  if (Array.isArray(source)) {
    return source
      .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
      .map((item) => ({
        id: String(item.id ?? ""),
        description: String(item.description ?? ""),
      }))
      .filter((item) => item.id.length > 0);
  }
  if (source && typeof source === "object") {
    return Object.entries(source as Record<string, unknown>).map(([id, desc]) => ({
      id,
      description: String(desc ?? ""),
    }));
  }
  return [];
}

export const useDoubaoMediaStore = defineStore("doubaoMedia", () => {
  const state = ref<DoubaoMediaState | null>(null);
  const loaded = ref(false);
  const loading = ref(false);
  const error = ref<string | null>(null);
  const activeTab = ref<DoubaoMediaTab>("overview");

  const voices = ref<VoicePresetItem[]>([]);
  const sfxPresets = ref<SfxPresetItem[]>([]);
  const conversations = ref<ConversationItem[]>([]);
  const conversationsNote = ref<string>("");
  const logs = ref<DoubaoLogsResponse>({ activity: [], requests: [], boot: [] });
  const alertState = ref<DoubaoAlertState>(createEmptyAlertState());

  let inflight: Promise<DoubaoMediaState | null> | null = null;
  let alertUnlisten: UnlistenFn | null = null;
  let alertListening = false;
  let lastLogLimit = 150;

  async function reload(silent = false): Promise<DoubaoMediaState | null> {
    if (inflight) return inflight;
    if (!silent) loading.value = true;
    inflight = (async () => {
      try {
        const next = await invoke<DoubaoMediaState>("doubao_media_get_state");
        state.value = next;
        loaded.value = true;
        error.value = null;
        return next;
      } catch (cause) {
        if (!silent || !loaded.value) {
          error.value = errText(cause);
        }
        return null;
      } finally {
        loading.value = false;
        inflight = null;
      }
    })();
    return inflight;
  }

  async function applyStateCommand(command: string, args?: Record<string, unknown>): Promise<DoubaoMediaState> {
    const next = await invoke<DoubaoMediaState>(command, args);
    state.value = next;
    loaded.value = true;
    error.value = null;
    return next;
  }

  async function startAll(): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_start_all");
  }

  async function stopAll(): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_stop_all");
  }

  async function startWorker(accountId?: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_start_worker", accountId ? { accountId } : { accountId: null });
  }

  async function stopWorker(accountId?: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_stop_worker", accountId ? { accountId } : { accountId: null });
  }

  async function restartWorker(accountId?: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_restart_worker", accountId ? { accountId } : { accountId: null });
  }

  async function loginWorker(accountId?: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_login_worker", accountId ? { accountId } : { accountId: null });
  }

  async function showWorker(accountId?: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_show_worker", accountId ? { accountId } : { accountId: null });
  }

  async function hideWorker(accountId?: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_hide_worker", accountId ? { accountId } : { accountId: null });
  }

  async function addDoubaoAccount(input: { label: string; cdpPort?: number | null; autoLogin?: boolean }): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_accounts_add", {
      label: input.label,
      cdpPort: input.cdpPort ?? null,
      autoLogin: input.autoLogin ?? false,
    });
  }

  async function updateDoubaoAccount(
    id: string,
    patch: {
      label?: string;
      enabled?: boolean;
      cdpPort?: number | null;
      dailyQuotaLimit?: number | null;
      resetDailyUsed?: boolean;
    },
  ): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_accounts_update", {
      id,
      label: patch.label ?? null,
      enabled: patch.enabled ?? null,
      cdpPort: patch.cdpPort ?? null,
      dailyQuotaLimit:
        patch.dailyQuotaLimit === undefined
          ? null
          : patch.dailyQuotaLimit === null
            ? -1
            : patch.dailyQuotaLimit,
      resetDailyUsed: patch.resetDailyUsed ?? null,
    });
  }

  async function deleteDoubaoAccount(id: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_accounts_delete", { id });
  }

  async function setDoubaoAccountStrategy(strategy: DoubaoAccountStrategy): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_accounts_strategy", { strategy });
  }

  async function resetDoubaoAccounts(id?: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_accounts_reset", { id: id ?? null });
  }

  async function refreshDoubaoAccounts(id?: string): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_accounts_refresh", { id: id ?? null });
    await reload(true);
    return res;
  }

  async function setDoubaoAccountsAutoRefresh(intervalSec: number): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_accounts_set_refresh", { intervalSec });
  }

  async function startGateway(): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_start_gateway");
  }

  async function stopGateway(): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_stop_gateway");
  }

  async function restartGateway(): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_restart_gateway");
  }

  async function killPort(): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_kill_port");
  }

  async function changeRandomPort(): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_change_random_port");
  }

  async function updateConfig(input: UpdateConfigInput): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_update_config", { input });
  }

  async function updateCredentials(input: UpdateCredentialsInput): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_update_credentials", { input });
  }

  async function importLegacy(sourceDir: string): Promise<LegacyImportResult> {
    const res = await invoke<LegacyImportResult>("doubao_media_import_legacy", { sourceDir });
    await reload(true);
    return res;
  }

  async function setAutostart(enabled: boolean): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_set_autostart", { enabled });
  }

  async function checkIsolation(): Promise<IsolationReport> {
    return await invoke<IsolationReport>("doubao_media_check_isolation");
  }

  async function runHealthCheck(): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_run_health_check");
    await reload(true);
    return res;
  }

  async function addArkKeys(items: AddArkKeyItem[]): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_ark_keys_add", { items });
    await reload(true);
    return res;
  }

  async function updateArkKey(
    id: string,
    patch: {
      label?: string;
      enabled?: boolean;
      volcAccessKey?: string;
      volcSecretKey?: string;
      volcRegion?: string;
      clearBillingCreds?: boolean;
      manualLimits?: Record<string, { total: number; unit: string } | null>;
      resetLocalUsage?: boolean;
    },
  ): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_ark_keys_update", {
      id,
      label: patch.label ?? null,
      enabled: patch.enabled ?? null,
      volcAccessKey: patch.volcAccessKey ?? null,
      volcSecretKey: patch.volcSecretKey ?? null,
      volcRegion: patch.volcRegion ?? null,
      clearBillingCreds: patch.clearBillingCreds ?? null,
      manualLimits: patch.manualLimits ?? null,
      resetLocalUsage: patch.resetLocalUsage ?? null,
    });
    await reload(true);
    return res;
  }

  async function deleteArkKey(id: string): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_ark_keys_delete", { id });
    await reload(true);
    return res;
  }

  async function setArkStrategy(strategy: ArkKeyStrategy): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_ark_keys_strategy", { strategy });
    await reload(true);
    return res;
  }

  async function resetArkKeys(id?: string): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_ark_keys_reset", { id: id ?? null });
    await reload(true);
    return res;
  }

  async function testArkKeys(id?: string): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_ark_keys_test", { id: id ?? null });
    await reload(true);
    return res;
  }

  async function queryArkKeysQuota(id?: string): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_ark_keys_query_quota", { id: id ?? null });
    await reload(true);
    return res;
  }

  async function setArkAutoRefresh(intervalSec: number): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_ark_keys_set_refresh", { intervalSec });
    await reload(true);
    return res;
  }

  async function loadPresets(force = false): Promise<void> {
    if (!force && voices.value.length > 0 && sfxPresets.value.length > 0) return;
    const [vRaw, sRaw] = await Promise.all([
      invoke<unknown>("doubao_media_list_voices").catch(() => null),
      invoke<unknown>("doubao_media_list_sfx_presets").catch(() => null),
    ]);
    if (vRaw) voices.value = normalizeVoices(vRaw);
    if (sRaw) sfxPresets.value = normalizeSfxPresets(sRaw);
  }

  async function loadConversations(limit = 50, live = true, accountId?: string): Promise<ConversationItem[]> {
    const raw = await invoke<{
      conversations?: ConversationItem[];
      liveNote?: string;
    }>("doubao_media_list_conversations", { limit, live, accountId: accountId || null });
    conversations.value = Array.isArray(raw?.conversations) ? raw.conversations : [];
    conversationsNote.value = raw?.liveNote ?? "";
    return conversations.value;
  }

  async function readConversation(conversationId: string, turns = 8, accountId?: string): Promise<ConversationDetail> {
    return await invoke<ConversationDetail>("doubao_media_read_conversation", {
      conversationId,
      turns,
      accountId: accountId || null,
    });
  }

  async function generateImage(payload: Record<string, unknown>): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_generate_image", { payload });
    void reload(true);
    return res;
  }

  async function generateVideo(payload: Record<string, unknown>): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_generate_video", { payload });
    void reload(true);
    return res;
  }

  async function continueConversation(payload: Record<string, unknown>): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_continue_conversation", { payload });
    void reload(true);
    return res;
  }

  async function generateAudio(payload: Record<string, unknown>): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_generate_audio", { payload });
    void reload(true);
    return res;
  }

  async function generateVoice(payload: Record<string, unknown>): Promise<Record<string, unknown>> {
    const res = await invoke<Record<string, unknown>>("doubao_media_generate_voice", { payload });
    void reload(true);
    return res;
  }

  async function readPreviewFile(filePath: string): Promise<PreviewFileResponse> {
    return await invoke<PreviewFileResponse>("doubao_media_read_preview_file", { filePath });
  }

  async function loadLogs(limit = 150): Promise<DoubaoLogsResponse> {
    lastLogLimit = limit;
    const res = await invoke<DoubaoLogsResponse>("doubao_media_read_logs", { limit });
    logs.value = res;
    return res;
  }

  async function clearLogs(scope: "activity" | "requests" | "boot" | "all"): Promise<void> {
    await invoke<void>("doubao_media_clear_logs", { scope });
    await loadLogs(lastLogLimit);
  }

  async function installMcp(clientId: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_install_mcp", { clientId });
  }

  async function uninstallMcp(clientId: string): Promise<DoubaoMediaState> {
    return await applyStateCommand("doubao_media_uninstall_mcp", { clientId });
  }

  async function openTarget(kind: "data" | "profile" | "outputs" | "dashboard" | "reveal", pathOverride?: string): Promise<void> {
    await invoke<void>("doubao_media_open_target", { kind, pathOverride: pathOverride ?? null });
  }

  async function loadAlertState(): Promise<DoubaoAlertState> {
    const next = await invoke<DoubaoAlertState>("doubao_media_get_alert");
    alertState.value = next;
    return next;
  }

  async function ensureAlertListening(): Promise<void> {
    if (alertListening) {
      await loadAlertState().catch(() => {});
      return;
    }
    alertListening = true;
    try {
      const off = await listen<DoubaoAlertState>("doubao-media://alert", (event) => {
        if (event.payload) {
          alertState.value = event.payload;
        }
      });
      if (!alertListening) {
        off();
        return;
      }
      alertUnlisten = off;
      await loadAlertState().catch(() => {});
    } catch {
      alertListening = false;
    }
  }

  function stopAlertListening(): void {
    alertListening = false;
    alertUnlisten?.();
    alertUnlisten = null;
  }

  async function dismissAlert(reason = "manual"): Promise<DoubaoAlertState> {
    const next = await invoke<DoubaoAlertState>("doubao_media_dismiss_alert", { reason });
    alertState.value = next;
    return next;
  }

  async function previewAlertSound(alertType: DoubaoAlertType | string): Promise<string> {
    return await invoke<string>("doubao_media_preview_alert_sound", { alertType });
  }

  async function stopAlertSound(): Promise<void> {
    await invoke<void>("doubao_media_stop_alert_sound");
  }

  return {
    state,
    loaded,
    loading,
    error,
    activeTab,
    voices,
    sfxPresets,
    conversations,
    conversationsNote,
    logs,
    alertState,
    reload,
    startAll,
    stopAll,
    startWorker,
    stopWorker,
    restartWorker,
    loginWorker,
    showWorker,
    hideWorker,
    addDoubaoAccount,
    updateDoubaoAccount,
    deleteDoubaoAccount,
    setDoubaoAccountStrategy,
    resetDoubaoAccounts,
    refreshDoubaoAccounts,
    setDoubaoAccountsAutoRefresh,
    startGateway,
    stopGateway,
    restartGateway,
    killPort,
    changeRandomPort,
    updateConfig,
    updateCredentials,
    importLegacy,
    setAutostart,
    checkIsolation,
    runHealthCheck,
    addArkKeys,
    updateArkKey,
    deleteArkKey,
    setArkStrategy,
    resetArkKeys,
    testArkKeys,
    queryArkKeysQuota,
    setArkAutoRefresh,
    loadPresets,
    loadConversations,
    readConversation,
    generateImage,
    generateVideo,
    continueConversation,
    generateAudio,
    generateVoice,
    readPreviewFile,
    loadLogs,
    clearLogs,
    installMcp,
    uninstallMcp,
    openTarget,
    loadAlertState,
    ensureAlertListening,
    stopAlertListening,
    dismissAlert,
    previewAlertSound,
    stopAlertSound,
  };
});

if (import.meta.hot) {
  import.meta.hot.accept(acceptHMRUpdate(useDoubaoMediaStore, import.meta.hot));
}
