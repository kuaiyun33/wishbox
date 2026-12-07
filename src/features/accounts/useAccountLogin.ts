import { Message } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { computed, onMounted, onScopeDispose, ref, shallowRef, type Ref } from "vue";
import type { OAuthLoginStartResponse, OAuthPendingSession, StoreView } from "../../types/accounts";
import type { AccountsController } from "./useAccounts";

/**
 * 管理单个添加弹窗的 OAuth 生命周期
 *
 * @param controller 账号页控制器
 * @param alias 用户填写的别名
 * @param done 授权保存完成回调
 * @returns 授权会话、状态和操作
 */
export function useAccountLogin(
  controller: AccountsController,
  alias: Ref<string>,
  joinApi: Ref<boolean>,
  done: () => void,
) {
  const session = shallowRef<OAuthLoginStartResponse | null>(null);
  const state = ref("idle");
  const error = ref("");
  const callback = ref("");
  const now = ref(Date.now());
  const remaining = computed(() => session.value ? Math.max(0, Math.ceil((Date.parse(session.value.expiresAt) - now.value) / 1000)) : 0);
  let disposed = false;
  let revision = 0;
  let completing = false;
  const unlisteners: UnlistenFn[] = [];

  async function cancel(): Promise<void> {
    revision++;
    const id = session.value?.loginId;
    session.value = null;
    state.value = "idle";
    error.value = "";
    callback.value = "";
    if (id) {
      try { await invoke("accounts_codex_oauth_login_cancel", { loginId: id }); }
      catch { if (!disposed) Message.warning("授权会话取消失败，请稍后重试"); }
    }
  }

  /** 仅获取链接时不打开默认浏览器，供用户在独立或无痕窗口授权 */
  async function start(openBrowser = true): Promise<void> {
    if (state.value === "starting" || completing) return;
    await cancel();
    const version = revision;
    state.value = "starting";
    try {
      const next = await invoke<OAuthLoginStartResponse>("accounts_codex_oauth_login_start", { openBrowser });
      if (disposed || version !== revision) {
        await invoke("accounts_codex_oauth_login_cancel", { loginId: next.loginId });
        return;
      }
      session.value = next;
      state.value = "waiting";
    } catch (cause) {
      if (!disposed && version === revision) { error.value = String(cause); state.value = "error"; }
    }
  }

  async function complete(id = session.value?.loginId): Promise<void> {
    if (!id || session.value?.loginId !== id || completing || disposed) return;
    completing = true;
    state.value = "exchanging";
    const version = revision;
    try {
      const before = controller.snapshotProfileVersions();
      await invoke<StoreView>("accounts_codex_oauth_login_complete", { loginId: id, alias: alias.value.trim() || null });
      if (disposed || version !== revision) return;
      session.value = null;
      controller.reauthProfile = null;
      await controller.refresh();
      const joinedCount = joinApi.value ? await controller.appendImportedToApiPool(before) : 0;
      Message.success(joinedCount > 0 ? "授权账号已保存并加入 API 账号池" : "授权账号已保存");
      done();
    } catch (cause) {
      if (!disposed && version === revision) { error.value = String(cause); state.value = "error"; }
    } finally { completing = false; }
  }

  async function submitCallback(): Promise<void> {
    if (!session.value || !callback.value.trim()) return;
    try {
      await invoke("accounts_codex_oauth_submit_callback_url", { loginId: session.value.loginId, callbackUrl: callback.value.trim() });
      await complete();
    } catch (cause) { error.value = String(cause); state.value = "error"; }
  }

  async function copyUrl(): Promise<void> {
    try { if (session.value) await navigator.clipboard.writeText(session.value.authUrl); Message.success("授权链接已复制"); }
    catch { Message.error("复制失败"); }
  }

  async function openUrl(): Promise<void> {
    try { if (session.value) await invoke("accounts_codex_oauth_open_auth_url", { loginId: session.value.loginId }); }
    catch (cause) { error.value = String(cause); }
  }

  let timer: ReturnType<typeof setInterval> | undefined;
  onMounted(async () => {
    timer = setInterval(() => {
      now.value = Date.now();
      if (session.value && remaining.value === 0 && state.value === "waiting") { state.value = "timeout"; error.value = "授权已超时，请取消后重新开始"; }
    }, 1000);
    try {
      for (const name of ["codex-oauth-login-completed", "codex-oauth-login-timeout"]) {
        const off = await listen<{ loginId: string }>(name, event => {
          if (event.payload.loginId !== session.value?.loginId) return;
          if (name.endsWith("completed")) void complete(event.payload.loginId);
          else { state.value = "timeout"; error.value = "授权已超时，请重新开始"; }
        });
        if (disposed) off(); else unlisteners.push(off);
      }
      const pending = await invoke<OAuthPendingSession | null>("accounts_codex_oauth_pending");
      if (!disposed && pending) {
        session.value = pending.session;
        state.value = "waiting";
        if (pending.callbackReceived) await complete(pending.session.loginId);
      } else if (controller.reauthProfile && !disposed) await start();
    } catch (cause) { if (!disposed) error.value = String(cause); }
  });
  onScopeDispose(() => {
    disposed = true;
    clearInterval(timer);
    unlisteners.forEach(off => off());
    void cancel();
  });
  return { session, state, error, callback, remaining, start, cancel, complete, submitCallback, copyUrl, openUrl };
}
