import { invoke, isTauri } from "@tauri-apps/api/core";
import { computed, onMounted, onScopeDispose, ref, shallowRef } from "vue";
import { toMessage } from "../../stores/settings";
import { notify } from "../../utils/notify";
import type { BrowserApp, BrowserBindings, BrowserSelection, BrowserSnapshot } from "./types";

/** 浏览器页仅持有最近一次系统快照；设置结果不能由按钮乐观推断。 */
export function useBrowsers() {
  const desktop = isTauri();
  const snapshot = shallowRef<BrowserSnapshot | null>(null);
  const loading = ref(false);
  const switching = ref<string | null>(null);
  const opening = ref<string | null>(null);
  const error = ref("");
  const warning = ref("");
  let disposed = false;
  let changeId = 0;
  let readingBindings = false;

  const bindings = computed(() => snapshot.value?.bindings ?? null);
  const browsers = computed(() => snapshot.value?.browsers ?? []);
  const installedById = computed(() => new Map(browsers.value.map((item) => [item.bundleId, item])));
  const current = computed(() => installedById.value.get(bindings.value?.agreedBundleId ?? ""));

  function nameOf(bundleId: string | null): string {
    return bundleId ? (installedById.value.get(bundleId)?.name ?? bundleId) : "未设置";
  }

  function applyBindings(next: BrowserBindings): void {
    if (snapshot.value) snapshot.value = { ...snapshot.value, bindings: next };
  }

  /** 重新发现应用并读取系统绑定；刷新期间保留上一份结果。 */
  async function reload(): Promise<void> {
    if (!desktop || loading.value || switching.value) return;
    ++changeId;
    loading.value = true;
    error.value = "";
    warning.value = "";
    try {
      const next = await invoke<BrowserSnapshot>("browser_read");
      if (!disposed) snapshot.value = next;
    } catch (cause) {
      if (!disposed) error.value = toMessage(cause, "无法读取本机浏览器");
    } finally {
      loading.value = false;
    }
  }

  /** 当前窗口重新获得焦点时，只核对绑定，避免反复生成应用图标。 */
  async function checkBindings(): Promise<void> {
    if (!desktop || !snapshot.value || loading.value || switching.value || readingBindings) return;
    const version = changeId;
    readingBindings = true;
    try {
      const next = await invoke<BrowserBindings>("browser_read_bindings");
      if (!disposed && version === changeId) applyBindings(next);
    } catch {
      // 背景读回失败时保留已知状态；手动刷新会显示具体原因。
    } finally {
      readingBindings = false;
    }
  }

  async function select(browser: BrowserApp): Promise<void> {
    if (loading.value || switching.value || bindings.value?.agreedBundleId === browser.bundleId) return;
    ++changeId;
    switching.value = browser.bundleId;
    error.value = "";
    warning.value = "";
    try {
      const result = await invoke<BrowserSelection>("browser_select_default", { bundleId: browser.bundleId });
      if (disposed) return;
      applyBindings(result.bindings);
      if (result.applied) notify.success(`已设为默认浏览器：${browser.name}`);
      else warning.value = result.warning ?? "未全部生效，请核对下方的系统读回。";
    } catch (cause) {
      if (!disposed) error.value = toMessage(cause, "无法更改默认浏览器");
    } finally {
      switching.value = null;
    }
  }

  async function launch(browser: BrowserApp): Promise<void> {
    if (opening.value !== null) return;
    opening.value = browser.bundleId;
    try {
      await invoke("browser_launch", { bundleId: browser.bundleId });
    } catch (cause) {
      if (!disposed) notify.error(toMessage(cause, `无法打开 ${browser.name}`));
    } finally {
      opening.value = null;
    }
  }

  onMounted(() => {
    if (!desktop) return;
    window.addEventListener("focus", checkBindings);
    void reload();
  });

  onScopeDispose(() => {
    disposed = true;
    window.removeEventListener("focus", checkBindings);
  });

  return { bindings, browsers, current, desktop, error, launch, loading, nameOf, opening, reload, select, switching, warning };
}
