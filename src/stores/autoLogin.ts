import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { acceptHMRUpdate, defineStore } from "pinia";
import { ref, shallowRef } from "vue";
import type {
  AutoLoginBatchResult,
  AutoLoginJob,
  AutoLoginSettings,
  AutoLoginSettingsPatch,
  AutoLoginState,
  PendingEmailRequest,
  SavedLoginRow,
} from "../types/autoLogin";

export const DEFAULT_AUTO_LOGIN_SETTINGS: AutoLoginSettings = {
  autoReauth: true,
  concurrency: 2,
  cooldownMinutes: 30,
  retryLimit: 5,
  joinApiPool: true,
  remindTwofaOnFirstLogin: true,
};

function createEmptyState(): AutoLoginState {
  return {
    running: false,
    settings: { ...DEFAULT_AUTO_LOGIN_SETTINGS },
    jobs: [],
    pending: [],
  };
}

/** 管理 Codex 自动登录队列、本机加密密钥串摘要与实时事件订阅 */
export const useAutoLoginStore = defineStore("autoLogin", () => {
  const state = shallowRef<AutoLoginState>(createEmptyState());
  const saved = shallowRef<SavedLoginRow[]>([]);
  const loaded = ref(false);
  const loading = ref(false);
  const error = ref("");
  let stateUnlisten: UnlistenFn | null = null;
  let pendingUnlisten: UnlistenFn | null = null;
  let pendingCallback: ((request: PendingEmailRequest) => void) | null = null;
  let finishedCallback: ((job: AutoLoginJob) => void) | null = null;
  let listenersStarted = false;
  let listenGeneration = 0;
  let lastSuccessCount = 0;
  let lastFailedCount = 0;
  const knownJobStatuses = new Map<string, AutoLoginJob["status"]>();

  function syncJobStatuses(jobs: readonly AutoLoginJob[], notifyTransitions: boolean): void {
    const activeIds = new Set<string>();
    for (const job of jobs) {
      activeIds.add(job.id);
      const prev = knownJobStatuses.get(job.id);
      if (
        notifyTransitions &&
        prev &&
        prev !== "success" &&
        prev !== "failed" &&
        (job.status === "success" || job.status === "failed")
      ) {
        finishedCallback?.(job);
      }
      knownJobStatuses.set(job.id, job.status);
    }
    for (const id of knownJobStatuses.keys()) {
      if (!activeIds.has(id)) {
        knownJobStatuses.delete(id);
      }
    }
  }

  async function reload(silent = false): Promise<void> {
    if (!silent) loading.value = true;
    error.value = "";
    try {
      const [nextState, nextSaved] = await Promise.all([
        invoke<AutoLoginState>("accounts_auto_login_state"),
        invoke<SavedLoginRow[]>("accounts_auto_login_saved_list"),
      ]);
      state.value = nextState;
      saved.value = nextSaved;
      syncJobStatuses(nextState.jobs, false);
      lastSuccessCount = nextState.jobs.filter((job) => job.status === "success").length;
      lastFailedCount = nextState.jobs.filter((job) => job.status === "failed").length;
      loaded.value = true;
    } catch (cause) {
      error.value = cause instanceof Error ? cause.message : String(cause);
      if (!silent) throw cause;
    } finally {
      if (!silent) loading.value = false;
    }
  }

  async function reloadSaved(): Promise<void> {
    saved.value = await invoke<SavedLoginRow[]>("accounts_auto_login_saved_list");
  }

  /**
   * 批量加密保存并刷新本机密钥串列表
   *
   * @param text 多行密钥账号串
   * @returns 保存数量、重复项和解析错误
   */
  async function saveBatch(text: string): Promise<AutoLoginBatchResult> {
    const result = await invoke<AutoLoginBatchResult>("accounts_auto_login_save_batch", { text });
    await reloadSaved();
    return result;
  }

  async function startBatch(
    text: string,
    save: boolean,
    joinApiPool: boolean,
  ): Promise<AutoLoginBatchResult> {
    const result = await invoke<AutoLoginBatchResult>("accounts_auto_login_batch", {
      text,
      save,
      joinApiPool,
    });
    await reload(true);
    return result;
  }

  async function startSaved(email: string, joinApiPool?: boolean): Promise<AutoLoginState> {
    const next = await invoke<AutoLoginState>("accounts_auto_login_start_saved", {
      email,
      joinApiPool: joinApiPool ?? null,
    });
    state.value = next;
    syncJobStatuses(next.jobs, false);
    return next;
  }

  async function reauth(email: string): Promise<AutoLoginState> {
    const next = await invoke<AutoLoginState>("accounts_auto_login_reauth", { email });
    state.value = next;
    syncJobStatuses(next.jobs, false);
    return next;
  }

  async function provideEmailCode(payload: {
    email: string;
    url?: string;
    code?: string;
  }): Promise<AutoLoginState> {
    const next = await invoke<AutoLoginState>("accounts_auto_login_provide_code", {
      email: payload.email,
      url: payload.url?.trim() || null,
      code: payload.code?.trim() || null,
    });
    state.value = next;
    return next;
  }

  async function cancelAll(): Promise<AutoLoginState> {
    const next = await invoke<AutoLoginState>("accounts_auto_login_cancel");
    state.value = next;
    return next;
  }

  async function removeSaved(email: string): Promise<SavedLoginRow[]> {
    const next = await invoke<SavedLoginRow[]>("accounts_auto_login_remove", { email });
    saved.value = next;
    return next;
  }

  async function setSavedEnabled(email: string, enabled: boolean): Promise<SavedLoginRow[]> {
    const next = await invoke<SavedLoginRow[]>("accounts_auto_login_set_enabled", {
      email,
      enabled,
    });
    saved.value = next;
    return next;
  }

  async function saveSettings(patch: AutoLoginSettingsPatch): Promise<AutoLoginState> {
    const next = await invoke<AutoLoginState>("accounts_auto_login_save_settings", {
      settings: patch,
    });
    state.value = next;
    return next;
  }

  async function readScreenshot(path: string): Promise<string> {
    return invoke<string>("accounts_auto_login_read_screenshot", { path });
  }

  async function openScreenshot(path: string, reveal = false): Promise<void> {
    await invoke<void>("accounts_auto_login_open_screenshot", { path, reveal });
  }

  async function openScreenshotsDir(): Promise<void> {
    await invoke<void>("accounts_auto_login_open_screenshots_dir");
  }

  /** 启动全局事件监听，实时同步后端登录进度与验证码补录提示 */
  async function ensureListening(
    onPending?: (request: PendingEmailRequest) => void,
    onJobFinished?: (job: AutoLoginJob) => void,
  ): Promise<void> {
    // 即使监听已启动，后续传入的新回调也必须更新，避免子页面先无参调用吞掉全局回调
    if (onPending) {
      pendingCallback = onPending;
    }
    if (onJobFinished) {
      finishedCallback = onJobFinished;
    }
    if (listenersStarted) return;
    listenersStarted = true;
    const gen = ++listenGeneration;
    try {
      const offState = await listen<AutoLoginState>("codex-auto-login://state", (event) => {
        const next = event.payload;
        state.value = next;
        loaded.value = true;
        syncJobStatuses(next.jobs, true);
        const successCount = next.jobs.filter((job) => job.status === "success").length;
        const failedCount = next.jobs.filter((job) => job.status === "failed").length;
        if (successCount !== lastSuccessCount || failedCount !== lastFailedCount) {
          lastSuccessCount = successCount;
          lastFailedCount = failedCount;
          void reloadSaved().catch(() => {});
        }
      });
      if (!listenersStarted || gen !== listenGeneration) {
        offState();
        return;
      }
      stateUnlisten = offState;

      const offPending = await listen<PendingEmailRequest>("codex-auto-login://pending", (event) => {
        pendingCallback?.(event.payload);
      });
      if (!listenersStarted || gen !== listenGeneration) {
        offPending();
        return;
      }
      pendingUnlisten = offPending;
    } catch {
      if (gen === listenGeneration) {
        stateUnlisten?.();
        pendingUnlisten?.();
        stateUnlisten = null;
        pendingUnlisten = null;
        listenersStarted = false;
      }
    }
  }

  function stopListening(): void {
    listenGeneration += 1;
    stateUnlisten?.();
    pendingUnlisten?.();
    stateUnlisten = null;
    pendingUnlisten = null;
    pendingCallback = null;
    finishedCallback = null;
    listenersStarted = false;
  }

  return {
    state,
    saved,
    loaded,
    loading,
    error,
    reload,
    reloadSaved,
    saveBatch,
    startBatch,
    startSaved,
    reauth,
    provideEmailCode,
    cancelAll,
    removeSaved,
    setSavedEnabled,
    saveSettings,
    readScreenshot,
    openScreenshot,
    openScreenshotsDir,
    ensureListening,
    stopListening,
  };
});

if (import.meta.hot) {
  import.meta.hot.accept(acceptHMRUpdate(useAutoLoginStore, import.meta.hot));
}
