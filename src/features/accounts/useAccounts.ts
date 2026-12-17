import { Message } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { storeToRefs } from "pinia";
import { computed, onMounted, onScopeDispose, shallowRef, ref, watch, type UnwrapNestedRefs } from "vue";
import { useRouter } from "vue-router";
import { useAccountsStore } from "../../stores/accounts";
import { useAutoLoginStore } from "../../stores/autoLogin";
import { useCodexServiceStore } from "../../stores/codexService";
import { confirmAction } from "../../components/app-dialog-state";
import { autoLoginPath } from "../registry";
import {
  describeAutoLoginButtonState,
  findActiveAutoLoginJob,
  findSavedAutoLogin,
  type AutoLoginButtonState,
} from "./auto-login-match";
import { accountState, authSummariesMatch, formatSubscriptionValidity, isCooling, labels, profileNeedsReauthorization, profileScore, quotaSummary, subscriptionExpiryState, tokenState } from "./profile-format";
import type { OAuthPendingSession, AccountProfileView, StoreView } from "../../types/accounts";
import type { AutoLoginJob, SavedLoginRow } from "../../types/autoLogin";

/** 登录状态筛选 */
export const statusOptions = [
  { value: "all", label: "全部登录状态" }, { value: "available", label: "可用" },
  { value: "relogin", label: "需要重新登录" }, { value: "disabled", label: "已禁用" },
  { value: "cooling", label: "冷却中" }, { value: "expired", label: "已过期" }, { value: "error", label: "探测失败" },
];

/**
 * 管理账号页的数据、筛选与受确认保护的操作
 *
 * @returns 页面控制器
 */
export function useAccounts() {
  const router = useRouter();
  const accounts = useAccountsStore();
  const autoLogin = useAutoLoginStore();
  const codexService = useCodexServiceStore();
  const { store, scan } = storeToRefs(accounts);
  const now = ref(Date.now());
  const busy = ref(false);
  const loaded = ref(false);
  const error = ref("");
  const search = ref("");
  const expiry = ref("all");
  const status = ref("all");
  const page = ref(1);
  /** 每页账号数，另为固定的 API 服务卡片预留一格 */
  const pageSize = 9;
  const addVisible = ref(false);
  const editProfile = shallowRef<AccountProfileView | null>(null);
  const detailProfile = shallowRef<AccountProfileView | null>(null);
  const apiDetailProfile = shallowRef<AccountProfileView | null>(null);
  const addingApiProfileId = ref<string | null>(null);
  const reloginProfileId = ref<string | null>(null);
  const reauthProfile = shallowRef<AccountProfileView | null>(null);
  const settingsVisible = ref(false);
  const configVisible = ref(false);
  const transferVisible = ref(false);
  const eventsVisible = ref(false);
  const apiServiceRunning = computed(() => Boolean(codexService.state?.running));
  const apiServiceAttached = computed(() => Boolean(codexService.state?.defaultProfile.attached));
  const apiUnauthorizedIdSet = computed(() => {
    const set = new Set<string>();
    for (const item of codexService.state?.accountHealth ?? []) {
      if (item.schedulerReason === "unauthorized" || item.lastFailureStatus === 401) {
        set.add(item.accountId);
      }
    }
    return set;
  });

  function isInApiPool(profileId: string): boolean {
    return codexService.isAccountInPool(profileId);
  }

  function isApiPaused(profileId: string): boolean {
    return codexService.isAccountPaused(profileId);
  }

  function needsReauthorization(profile: AccountProfileView): boolean {
    if (profile.apiConfig) return false;
    return profileNeedsReauthorization(profile) || apiUnauthorizedIdSet.value.has(profile.id);
  }

  function findSavedLogin(profile: AccountProfileView): SavedLoginRow | null {
    return findSavedAutoLogin(
      {
        accountId: profile.id,
        email: profile.summary.email,
        isApiKey: Boolean(profile.apiConfig),
      },
      autoLogin.saved,
    );
  }

  function findActiveLoginJob(profile: AccountProfileView): AutoLoginJob | null {
    const saved = findSavedLogin(profile);
    if (!saved) return null;
    return findActiveAutoLoginJob(saved.email, autoLogin.state.jobs);
  }

  function quickReloginState(profile: AccountProfileView): AutoLoginButtonState | null {
    const saved = findSavedLogin(profile);
    if (!saved) return null;
    const activeJob = findActiveAutoLoginJob(saved.email, autoLogin.state.jobs);
    return describeAutoLoginButtonState(activeJob, saved);
  }

  function openAutoLoginQueue(): void {
    void router.push(autoLoginPath);
  }

  async function quickRelogin(profile: AccountProfileView): Promise<boolean> {
    const saved = findSavedLogin(profile);
    if (!saved) {
      reauthorize(profile);
      return false;
    }
    const activeJob = findActiveAutoLoginJob(saved.email, autoLogin.state.jobs);
    if (activeJob) {
      openAutoLoginQueue();
      return true;
    }
    if (reloginProfileId.value) return false;
    reloginProfileId.value = profile.id;
    try {
      await autoLogin.reauth(saved.email);
      Message.info(`已发起后台重新登录：${saved.email}，完成后将自动更新账号状态`);
      return true;
    } catch (cause) {
      Message.error(cause instanceof Error ? cause.message : String(cause));
      return false;
    } finally {
      reloginProfileId.value = null;
    }
  }

  async function addToApiPool(profile: AccountProfileView): Promise<void> {
    if (addingApiProfileId.value) return;
    addingApiProfileId.value = profile.id;
    try {
      const result = await codexService.appendMembers([profile.id]);
      if (result.addedAccountIds.length > 0) {
        Message.success(`「${profile.alias}」已加入 Codex 服务账号池`);
      } else {
        Message.info(result.message);
      }
    } catch (cause) {
      Message.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      addingApiProfileId.value = null;
    }
  }

  /** 记录导入或添加前各账号的更新时间，用于识别本次新增或更新的账号。 */
  function snapshotProfileVersions(): Map<string, string> {
    const map = new Map<string, string>();
    for (const p of store.value?.profiles ?? []) {
      map.set(p.id, p.updatedAt);
    }
    return map;
  }

  /** 将本次导入或添加受影响的账号批量加入 Codex 服务 API 账号池，返回实际新加入数量。 */
  async function appendImportedToApiPool(
    beforeVersions: Map<string, string>,
    fallbackIds: string[] = [],
  ): Promise<number> {
    const profiles = store.value?.profiles ?? [];
    const affected = profiles
      .filter((p) => !beforeVersions.has(p.id) || beforeVersions.get(p.id) !== p.updatedAt)
      .map((p) => p.id);
    const candidates = affected.length > 0 ? affected : fallbackIds.filter(Boolean);
    const unique = [...new Set(candidates)].filter((id) => !codexService.isAccountInPool(id));
    if (!unique.length) return 0;
    const result = await codexService.appendMembers(unique);
    return result.addedAccountIds.length;
  }

  function openApiDetail(profile: AccountProfileView): void {
    detailProfile.value = null;
    apiDetailProfile.value = profile;
  }

  function openProfileDetail(profile: AccountProfileView): void {
    apiDetailProfile.value = null;
    detailProfile.value = profile;
  }
  const currentId = computed(() => {
    if (apiServiceAttached.value) return undefined;
    const routing = store.value?.settings.routing;
    if (routing?.appliedToCodex && routing.fixedProfileId) return routing.fixedProfileId;
    const configured = store.value?.profiles.find(p => p.id === store.value?.settings.currentProfileId);
    if (configured?.apiConfig) return configured.id;
    const auth = scan.value?.currentAuth;
    return (auth && store.value?.profiles.find(p => authSummariesMatch(p.summary, auth))?.id) || configured?.id;
  });
  const filtered = computed(() => {
    // 冷却与凭据到期独立于网络探测；沿用原版三秒状态更新频率。
    void now.value;
    const query = search.value.trim().toLowerCase();
    const usable = (p: AccountProfileView) => accountState(p) === labels.available && tokenState(p) !== labels.expired;
    const expired = (p: AccountProfileView) => subscriptionExpiryState(p).expired || tokenState(p) === labels.expired;
    return (store.value?.profiles || []).map((profile, index) => ({ profile, index }))
      .sort((a, b) => Number(usable(b.profile) && !expired(b.profile)) - Number(usable(a.profile) && !expired(a.profile)) || Number(expired(a.profile)) - Number(expired(b.profile)) || a.index - b.index)
      .map(item => item.profile).filter(p => {
        if (expiry.value === "valid" && expired(p) || expiry.value === "expired" && !expired(p)) return false;
        const state = accountState(p);
        const token = tokenState(p);
        const matches = status.value === "all" ||
          status.value === "available" && usable(p) ||
          status.value === "relogin" && (needsReauthorization(p) || token === labels.reloginRequired || token === labels.authInvalid) ||
          status.value === "disabled" && !p.enabled || status.value === "cooling" && isCooling(p) ||
          status.value === "expired" && expired(p) || status.value === "error" && (!!p.usage.lastError || token === labels.keepaliveFailed || state === labels.probeFailed);
        if (!matches) return false;
        return !query || [p.alias, p.note, p.summary.email, p.summary.accountId, p.summary.plan, p.summary.authMode,
          state, token, formatSubscriptionValidity(p), quotaSummary(p), currentId.value === p.id ? "当前" : ""].some(value => String(value || "").toLowerCase().includes(query));
      });
  });
  const paged = computed(() => filtered.value.slice((page.value - 1) * pageSize, page.value * pageSize));

  async function reload(): Promise<void> {
    const tasks: Array<Promise<unknown>> = [accounts.reload(), codexService.reload(true)];
    if (!autoLogin.loaded) {
      tasks.push(autoLogin.reload(true).catch(() => {}));
    }
    await Promise.all(tasks);
    loaded.value = true;
  }

  async function execute<T>(operation: () => Promise<T>, success?: string): Promise<T | null> {
    if (busy.value) return null;
    busy.value = true;
    error.value = "";
    try {
      const result = await operation();
      if (success) Message.success(success);
      return result;
    } catch (cause) {
      error.value = cause instanceof Error ? cause.message : String(cause);
      Message.error({ content: error.value, duration: 5000 });
      return null;
    } finally {
      busy.value = false;
    }
  }

  async function refresh(): Promise<void> {
    await execute(reload);
  }

  async function probe(profile: AccountProfileView): Promise<void> {
    await execute(async () => {
      const result = await invoke<{ status: string; message: string }>("accounts_probe_usage", { profileId: profile.id });
      await reload();
      if (result.status === "ok") Message.success("额度已更新");
      else Message.warning(result.message);
    });
  }

  async function probeAll(): Promise<void> {
    await execute(async () => {
      let failed = 0;
      // 手动探测全部额度不跳过冷却中的账号，探测确认可用后自动解除冷却
      for (const profile of store.value?.profiles.filter(p => p.enabled && !p.apiConfig && !profileNeedsReauthorization(p)) || []) {
        try {
          const result = await invoke<{ status: string }>("accounts_probe_usage", { profileId: profile.id });
          if (result.status !== "ok") failed++;
        } catch { failed++; }
      }
      await reload();
      if (failed) Message.warning(`${failed} 个账号未完成探测，请查看账号状态`);
      else Message.success("额度已更新");
    });
  }

  async function switchProfile(profile: AccountProfileView): Promise<void> {
    await execute(async () => {
      const running = await invoke<boolean>("accounts_is_codex_process_running");
      const serviceAttached = Boolean(codexService.state?.defaultProfile.attached);
      if (profile.apiConfig && profile.apiConfig.wireApi !== "responses") {
        if (running && !await confirmAction({
          title: "固定账号到协议转换服务",
          content: `检测到 Codex 正在运行。将为「${profile.alias}」应用协议转换配置并重新启动 Codex，是否继续？`,
          okText: "应用并重启",
        })) return;
        if (serviceAttached) await codexService.restoreCodexTakeover();
        await invoke("accounts_routing_save_settings", { input: { listenHost: "127.0.0.1", port: store.value?.settings.routing.port || 15722, enabled: true, mode: "fixed", fixedProfileId: profile.id, stickyTtlSecs: 3600 } });
        await invoke("accounts_routing_apply_codex_config", { restartCodex: running });
        Message.success("账号已应用，协议转换已就绪");
      } else {
        if (serviceAttached) {
          if (!await confirmAction({
            title: "退出 API 服务接管并切换",
            content: `当前本机 Codex 正由 API 服务接管。继续将先恢复接管前配置，再切换到「${profile.alias}」。是否继续？`,
            okText: "恢复并切换",
          })) return;
        } else if (store.value?.settings.routing.appliedToCodex) {
          if (!await confirmAction({
            title: "恢复配置并切换",
            content: "当前 Codex 正在使用协议转换配置。继续将先恢复接管前配置，再切换到所选账号。若要保留接管，请使用“固定到协议转换服务”。",
            okText: "恢复并切换",
          })) return;
        }
        let confirmedForce = false;
        if (running) {
          confirmedForce = await confirmAction({
            title: "切换账号",
            content: `检测到 Codex 正在运行。继续将关闭客户端、保存当前最新凭据、切换到「${profile.alias}」并重新打开。`,
            okText: "切换并重启",
          });
          if (!confirmedForce) return;
        }
        if (serviceAttached) await codexService.restoreCodexTakeover();
        if (store.value?.settings.routing.appliedToCodex) await invoke("accounts_routing_restore_codex_config");
        const result = await invoke<{ message: string }>("accounts_switch_profile", { profileId: profile.id, codexHome: store.value?.settings.codexHome || null, force: confirmedForce });
        Message.info({ content: result.message, duration: 5000 });
      }
      await reload();
    });
  }

  async function autoSelect(): Promise<void> {
    const candidate = store.value?.profiles.filter(p => p.enabled && !isCooling(p)).sort((a, b) => profileScore(b) - profileScore(a))[0];
    if (candidate) await switchProfile(candidate);
    else Message.warning("没有可用账号");
  }

  /** 保持当前协议转换接管，只更换固定的上游账号 */
  async function fixToRouting(profile: AccountProfileView): Promise<void> {
    await execute(async () => {
      await invoke("accounts_routing_save_settings", { input: { listenHost: "127.0.0.1", port: store.value?.settings.routing.port || 15722,
        enabled: store.value?.settings.routing.enabled ?? false, mode: "fixed", fixedProfileId: profile.id, stickyTtlSecs: store.value?.settings.routing.stickyTtlSecs || 3600 } });
      await reload();
    }, "已固定到协议转换服务");
  }

  async function remove(profile: AccountProfileView): Promise<void> {
    if (!await confirmAction({
      title: "删除账号",
      content: `${profile.id === currentId.value ? "这是当前账号。删除仅移除本工具中的保存记录，不会退出 Codex。" : "删除后将移除此账号的本地保存记录。"}\n\n${profile.alias}`,
      okText: "删除",
      danger: true,
    })) return;
    await execute(async () => {
      store.value = await invoke<StoreView>("accounts_delete_profile", { profileId: profile.id });
    }, "账号已删除");
  }

  async function resetUsage(profile: AccountProfileView): Promise<void> {
    const safety = profile.usageResetSafety;
    if (!safety || safety.blockedReason) {
      Message.warning(safety?.blockedReason ?? "无法确认当前剩余额度，请先探测额度");
      return;
    }
    const account = profile.alias;
    await execute(async () => {
      if (!await confirmAction({
        title: "使用额度重置券？",
        content: `账号：${account}\n最近探测的最低剩余额度：${safety.lowestRemainingPercent}%\n\n这不是额度探测。提交时会实时检查，未低于 ${safety.thresholdPercent}% 不会执行。`,
        okText: "继续确认",
      })) return;
      if (!await confirmAction({
        title: "再次确认：消耗 1 张重置券",
        content: `将为「${account}」消耗 1 张额度重置券。成功后不可撤销。`,
        okText: "消耗 1 张并重置",
        danger: true,
        acknowledgment: "我确认要消耗 1 张重置券",
      })) return;
      try {
        await invoke("accounts_consume_usage_reset", { profileId: profile.id });
      } finally {
        // 刷新按钮状态，保留原生命令返回的错误
        await reload().catch(() => undefined);
      }
      Message.success("额度已重置");
    });
  }

  async function copyIdentity(profile: AccountProfileView): Promise<void> {
    try {
      await navigator.clipboard.writeText(profile.summary.email || profile.summary.accountId || profile.apiConfig?.baseUrl || "");
      Message.success("账号信息已复制");
    } catch { Message.error("复制失败"); }
  }

  function reauthorize(profile: AccountProfileView): void {
    reauthProfile.value = profile;
    addVisible.value = true;
  }

  watch([search, status, expiry], () => { page.value = 1; });
  watch(filtered, values => { page.value = Math.min(page.value, Math.max(1, Math.ceil(values.length / pageSize))); });
  let disposed = false;
  let unlisten: UnlistenFn | undefined;
  let unlistenService: UnlistenFn | undefined;
  let clock: ReturnType<typeof setInterval> | undefined;
  let removeVisibilityListener: (() => void) | undefined;
  let polling = false;
  const pollNow = async () => {
    now.value = Date.now();
    if (document.hidden || busy.value || polling || disposed) return;
    polling = true;
    try {
      await Promise.all([accounts.reload(), codexService.reload(true)]);
    } catch { /* 原版的三秒本地读回失败时，保留界面并在下一轮重试 */ }
    finally { polling = false; }
  };
  onMounted(async () => {
    const handleVisibility = () => {
      if (!document.hidden && !disposed) void pollNow();
    };
    document.addEventListener("visibilitychange", handleVisibility);
    removeVisibilityListener = () => document.removeEventListener("visibilitychange", handleVisibility);
    clock = setInterval(() => {
      if (!document.hidden) void pollNow();
    }, 3000);
    // refresh() 内部已通过 reload() 并发调用 accounts.reload() 与 codexService.reload(true)
    await refresh();
    try {
      if (await invoke<OAuthPendingSession | null>("accounts_codex_oauth_pending")) addVisible.value = true;
    } catch { /* 普通账号操作不依赖待完成的授权会话 */ }
    try {
      const off = await listen("accounts-updated", () => { if (!busy.value && !disposed) void refresh(); });
      if (disposed) off(); else unlisten = off;
    } catch { /* 页面操作仍可手动刷新 */ }
    try {
      const offSvc = await listen("codex-service://updated", () => { if (!disposed) void codexService.reload(true); });
      if (disposed) offSvc(); else unlistenService = offSvc;
    } catch { /* 静默跳过 */ }
  });
  onScopeDispose(() => { disposed = true; removeVisibilityListener?.(); unlisten?.(); unlistenService?.(); clearInterval(clock); });

  return { store, scan, now, busy, loaded, error, search, expiry, status, page, pageSize, addVisible, editProfile, detailProfile, apiDetailProfile, addingApiProfileId, reloginProfileId, reauthProfile,
    settingsVisible, configVisible, transferVisible, eventsVisible, currentId, apiServiceRunning, apiServiceAttached, isInApiPool, isApiPaused, needsReauthorization, findSavedLogin, findActiveLoginJob, quickReloginState, quickRelogin, openAutoLoginQueue, addToApiPool, snapshotProfileVersions, appendImportedToApiPool, openApiDetail, openProfileDetail,
    filtered, paged, reload, execute, refresh, probe, probeAll, switchProfile, fixToRouting, autoSelect, remove, resetUsage, copyIdentity, reauthorize };
}

/** 账号页共享控制器 */
export type AccountsController = UnwrapNestedRefs<ReturnType<typeof useAccounts>>;
