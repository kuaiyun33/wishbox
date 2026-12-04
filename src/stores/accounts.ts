import { invoke } from "@tauri-apps/api/core";
import { acceptHMRUpdate, defineStore } from "pinia";
import { shallowRef } from "vue";
import type { CodexHomeScan, StoreView } from "../types/accounts";

/** 账号库与当前 Codex 登录的读回数据，不在前端保存密钥 */
export const useAccountsStore = defineStore("accounts", () => {
  const store = shallowRef<StoreView | null>(null);
  const scan = shallowRef<CodexHomeScan | null>(null);
  let revision = 0;

  /**
   * 依次读回账号库和该账号库指定目录的登录摘要
   *
   * @returns 读回完成后更新的响应式数据
   */
  async function reload(): Promise<void> {
    const version = ++revision;
    const next = await invoke<StoreView>("accounts_get_store");
    const current = await invoke<CodexHomeScan>("accounts_scan_codex_home", { codexHome: next.settings.codexHome || null });
    if (version !== revision) return;
    store.value = next;
    scan.value = current;
  }

  return { store, scan, reload };
});

if (import.meta.hot) import.meta.hot.accept(acceptHMRUpdate(useAccountsStore, import.meta.hot));
