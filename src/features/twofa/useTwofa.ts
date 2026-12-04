import { invoke, isTauri } from "@tauri-apps/api/core";
import { computed, onMounted, onScopeDispose, ref, shallowRef, watch } from "vue";
import { notify } from "../../utils/notify";
import { createTotpSession, getTotpWindow, type TotpSession } from "./totp";

/** 验证密钥与导入二维码只存在于当前页面内存。 */
export function useTwofa() {
  const input = ref("");
  const session = shallowRef<TotpSession | null>(null);
  const now = ref(Date.now());
  const error = ref("");
  const copying = ref(false);
  const qrLoading = ref(false);
  const qrSource = ref("");
  let revision = 0;
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const timeWindow = computed(() => getTotpWindow(now.value));
  const counter = computed(() => timeWindow.value.counter);
  const code = computed(() => session.value?.codeAt(counter.value) ?? "");
  const qrOpen = computed(() => Boolean(qrSource.value));

  /** 对齐本机秒边界；恢复焦点时立即校时。 */
  function tick(): void {
    clearTimeout(timer);
    if (disposed || !session.value) return;
    now.value = Date.now();
    timer = setTimeout(tick, 1_000 - (now.value % 1_000));
  }

  function clearResult(): void {
    revision += 1;
    clearTimeout(timer);
    session.value?.clear();
    session.value = null;
    qrSource.value = "";
    qrLoading.value = false;
    error.value = "";
  }

  function generate(): void {
    clearResult();
    try {
      session.value = createTotpSession(input.value);
      tick();
    } catch (cause) {
      error.value = cause instanceof Error ? cause.message : "无法读取双重验证密钥";
    }
  }

  /** 系统剪贴板只接收用户主动复制的六位验证码，不接触密钥。 */
  async function copy(): Promise<void> {
    if (copying.value || !session.value) return;
    tick();
    const active = revision;
    const value = code.value;
    copying.value = true;
    try {
      if (isTauri()) {
        const result = await invoke<{ applied: boolean }>("snaptrans_write_clipboard", { text: value });
        if (!result.applied) throw new Error("剪贴板未写入");
      } else {
        await navigator.clipboard.writeText(value);
      }
      if (!disposed && active === revision) notify.success("验证码已复制");
    } catch {
      if (!disposed && active === revision) notify.error("复制失败，请手动选中验证码复制");
    } finally {
      copying.value = false;
    }
  }

  async function showQr(): Promise<void> {
    const current = session.value;
    if (!current || qrLoading.value) return;
    const active = revision;
    qrLoading.value = true;
    try {
      const { toDataURL } = await import("qrcode");
      if (disposed || active !== revision) return;
      const image = await toDataURL(current.importUri(), { width: 256, margin: 4, errorCorrectionLevel: "M" });
      if (!disposed && active === revision) qrSource.value = image;
    } catch {
      if (!disposed && active === revision) notify.error("二维码生成失败，请重试");
    } finally {
      if (active === revision) qrLoading.value = false;
    }
  }

  function setQrOpen(open: boolean): void {
    if (!open) qrSource.value = "";
  }

  watch(input, clearResult, { flush: "sync" });
  onMounted(() => {
    window.addEventListener("focus", tick);
    document.addEventListener("visibilitychange", tick);
  });
  onScopeDispose(() => {
    disposed = true;
    clearResult();
    input.value = "";
    window.removeEventListener("focus", tick);
    document.removeEventListener("visibilitychange", tick);
  });

  return { input, code, timeWindow, error, copying, qrLoading, qrSource, qrOpen, generate, copy, showQr, setQrOpen };
}
