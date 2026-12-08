import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { acceptHMRUpdate, defineStore } from "pinia";
import { computed, ref } from "vue";
import {
  PRICING_REFRESH_INTERVAL_DEFAULT,
  extractPricingError,
  resolvePricingFromItems,
  snapPricingRefreshIntervalMinutes,
  type ModelPricingItem,
  type ModelPricingListResult,
  type ModelPricingRefreshIntervalResult,
  type ModelPricingSaveInput,
  type ModelPricingSyncResult,
} from "../types/modelPricing";

/** 全系统模型定价状态管理：被通用设置、Codex 服务、Codex 账号与 Antigravity 共享。 */
export const useModelPricingStore = defineStore("modelPricing", () => {
  const items = ref<ModelPricingItem[]>([]);
  const total = ref(0);
  const refreshIntervalMinutes = ref<number>(PRICING_REFRESH_INTERVAL_DEFAULT);
  const lastSyncedAtMs = ref<number | null>(null);
  const lastSyncSource = ref<string | null>(null);

  const loaded = ref(false);
  const loading = ref(false);
  const syncing = ref(false);
  const busy = ref(false);
  const error = ref("");

  let listening = false;
  let listenGeneration = 0;
  let unlistenUpdated: UnlistenFn | null = null;
  let inFlightLoad: Promise<ModelPricingListResult | null> | null = null;

  const customCount = computed(() => items.value.filter((item) => !item.builtin).length);

  async function ensureEventListening(): Promise<void> {
    if (listening || !("__TAURI_INTERNALS__" in window)) return;
    listening = true;
    const gen = ++listenGeneration;
    try {
      const off = await listen("model-pricing://updated", () => {
        void load(true);
      });
      if (!listening || gen !== listenGeneration) {
        off();
        return;
      }
      unlistenUpdated = off;
    } catch {
      if (gen === listenGeneration) {
        listening = false;
      }
    }
  }

  async function load(silent = false): Promise<ModelPricingListResult | null> {
    void ensureEventListening();
    if (inFlightLoad) return inFlightLoad;
    if (!silent) {
      loading.value = true;
      error.value = "";
    }
    inFlightLoad = (async () => {
      try {
        const result = await invoke<ModelPricingListResult>("model_pricing_list", {
          query: { limit: 2000, offset: 0 },
        });
        items.value = result.items ?? [];
        total.value = Number(result.total) || items.value.length;
        refreshIntervalMinutes.value = snapPricingRefreshIntervalMinutes(result.refreshIntervalMinutes);
        lastSyncedAtMs.value = result.lastSyncedAtMs ?? null;
        lastSyncSource.value = result.lastSyncSource ?? null;
        loaded.value = true;
        error.value = "";
        return result;
      } catch (cause) {
        if (!silent) {
          error.value = extractPricingError(cause, "读取模型定价失败");
        }
        return null;
      } finally {
        if (!silent) loading.value = false;
        inFlightLoad = null;
      }
    })();
    return inFlightLoad;
  }

  function ensureLoaded(): void {
    if (!loaded.value && !loading.value) {
      void load();
    } else {
      void ensureEventListening();
    }
  }

  async function save(input: ModelPricingSaveInput): Promise<ModelPricingItem> {
    busy.value = true;
    try {
      const saved = await invoke<ModelPricingItem>("model_pricing_save", { input });
      await load(true);
      return saved;
    } finally {
      busy.value = false;
    }
  }

  async function remove(modelId: string): Promise<boolean> {
    busy.value = true;
    try {
      const deleted = await invoke<boolean>("model_pricing_delete", { modelId });
      await load(true);
      return deleted;
    } finally {
      busy.value = false;
    }
  }

  async function syncCatalog(): Promise<ModelPricingSyncResult> {
    syncing.value = true;
    try {
      const result = await invoke<ModelPricingSyncResult>("model_pricing_sync_catalog");
      await load(true);
      return result;
    } finally {
      syncing.value = false;
    }
  }

  async function setRefreshInterval(minutes: number): Promise<ModelPricingRefreshIntervalResult> {
    const snapped = snapPricingRefreshIntervalMinutes(minutes);
    const prev = refreshIntervalMinutes.value;
    refreshIntervalMinutes.value = snapped;
    try {
      const result = await invoke<ModelPricingRefreshIntervalResult>(
        "model_pricing_set_refresh_interval",
        { minutes: snapped },
      );
      refreshIntervalMinutes.value = snapPricingRefreshIntervalMinutes(result.refreshIntervalMinutes);
      return result;
    } catch (cause) {
      refreshIntervalMinutes.value = prev;
      throw cause;
    }
  }

  function resolveModel(modelId: string): ModelPricingItem | null {
    return resolvePricingFromItems(items.value, modelId);
  }

  function disposeListener(): void {
    listenGeneration += 1;
    if (unlistenUpdated) {
      unlistenUpdated();
      unlistenUpdated = null;
    }
    listening = false;
  }

  return {
    items,
    total,
    customCount,
    refreshIntervalMinutes,
    lastSyncedAtMs,
    lastSyncSource,
    loaded,
    loading,
    syncing,
    busy,
    error,
    load,
    ensureLoaded,
    save,
    remove,
    syncCatalog,
    setRefreshInterval,
    resolveModel,
    disposeListener,
  };
});

if (import.meta.hot) {
  import.meta.hot.accept(acceptHMRUpdate(useModelPricingStore, import.meta.hot));
}
