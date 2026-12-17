<script setup lang="ts">
import { VuiButton as Button, VuiStatus as Status, VuiSwitch as Switch, VuiTabs, VuiTooltip as Tooltip } from "vueui";
import { Alert, Doption, Dropdown, Message, Skeleton, SkeletonLine } from "../shared/account-controls";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Check, Copy, Monitor, Server } from "@lucide/vue";
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useAccountsStore } from "../../stores/accounts";
import { useAutoLoginStore } from "../../stores/autoLogin";
import { useCodexServiceStore, type CodexServiceTab } from "../../stores/codexService";
import { confirmAction } from "../../components/app-dialog-state";
import CodexServiceOverviewTab from "./CodexServiceOverviewTab.vue";
import CodexServiceKeysTab from "./CodexServiceKeysTab.vue";
import CodexServiceAccountsTab from "./CodexServiceAccountsTab.vue";
import CodexServiceModelsTab from "./CodexServiceModelsTab.vue";
import CodexServiceLogsTab from "./CodexServiceLogsTab.vue";
import CodexServiceNetworkModal from "./CodexServiceNetworkModal.vue";
import CodexServiceConnectModal from "./CodexServiceConnectModal.vue";
import CodexServiceTestDrawer from "./CodexServiceTestDrawer.vue";
import CodexServiceTimeoutsDrawer from "./CodexServiceTimeoutsDrawer.vue";
import { extractErrorMessage } from "./format";
import "./codex-service.less";

const serviceStore = useCodexServiceStore();
const accountsStore = useAccountsStore();
const autoLoginStore = useAutoLoginStore();

const busy = ref(false);
const copiedBaseUrl = ref(false);
const networkModalVisible = ref(false);
const connectModalVisible = ref(false);
const testDrawerVisible = ref(false);
const timeoutsDrawerVisible = ref(false);
const accountsTabRef = ref<InstanceType<typeof CodexServiceAccountsTab> | null>(null);
let copiedResetTimer: ReturnType<typeof setTimeout> | null = null;
let memberDrawerTimer: ReturnType<typeof setTimeout> | null = null;

const state = computed(() => serviceStore.state);
const col = computed(() => state.value?.collection ?? null);

const tabs = computed(() => [
  { value: "overview", label: "服务概览" },
  {
    value: "keys",
    label: "客户端 Key",
    ...(col.value?.apiKeys.length ? { count: col.value.apiKeys.length } : {}),
  },
  {
    value: "accounts",
    label: "账号池与调度",
    ...(state.value?.quotaOverview.totalAccounts ? { count: state.value.quotaOverview.totalAccounts } : {}),
  },
  {
    value: "models",
    label: "模型与定价",
    ...(state.value?.modelIds.length ? { count: state.value.modelIds.length } : {}),
  },
  { value: "logs", label: "统计与日志" },
]);

function handleTabChange(next: string): void {
  const valid: CodexServiceTab[] = ["overview", "keys", "accounts", "models", "logs"];
  serviceStore.activeTab = valid.includes(next as CodexServiceTab)
    ? (next as CodexServiceTab)
    : "overview";
}

async function copyBaseUrl(): Promise<void> {
  const url = state.value?.baseUrl;
  if (!url) return;
  try {
    await navigator.clipboard.writeText(url);
    if (disposed) return;
    copiedBaseUrl.value = true;
    if (copiedResetTimer) clearTimeout(copiedResetTimer);
    copiedResetTimer = setTimeout(() => {
      copiedBaseUrl.value = false;
      copiedResetTimer = null;
    }, 1600);
    Message.success("Base URL 已复制");
  } catch {
    Message.error("复制失败");
  }
}

async function handleRefresh(): Promise<void> {
  await Promise.all([serviceStore.reload(), accountsStore.reload()]);
}

async function handleToggleService(): Promise<void> {
  if (!col.value || busy.value) return;
  const target = !state.value?.running;
  busy.value = true;
  try {
    await serviceStore.toggleEnabled(target);
    Message.success(target ? "Codex 服务已启动" : "Codex 服务已停止，桌面端底栏胶囊已隐藏");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleRestart(): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await serviceStore.restart();
    Message.success("Codex 服务已重启");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleToggleCapsule(next: boolean): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await serviceStore.setDesktopCapsule(next);
    Message.success(next ? "已开启 Codex 桌面端底栏状态胶囊" : "已关闭并隐藏桌面端底栏状态胶囊");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleToggleTakeover(): Promise<void> {
  if (!state.value || busy.value) return;
  const attached = state.value.defaultProfile.attached;
  if (attached) {
    if (
      !(await confirmAction({
        title: "恢复本机 Codex 原配置",
        content: "将还原接管前备份的 ~/.codex/config.toml 和 auth.json，是否继续？",
        okText: "恢复配置",
      }))
    ) {
      return;
    }
    busy.value = true;
    try {
      await serviceStore.restoreCodexTakeover();
      Message.success("已恢复接管前的本机 Codex 配置");
    } catch (cause) {
      Message.error(extractErrorMessage(cause));
    } finally {
      busy.value = false;
    }
    return;
  }

  const { collection, desktopCapsule } = state.value;
  if (collection.restartCodexOnTakeover && desktopCapsule.desktopInstalled) {
    const action = desktopCapsule.desktopRunning ? "重启" : "启动";
    const confirmed = await confirmAction({
      title: "接管本机 Codex 到本地服务",
      content: `将备份 ~/.codex 配置并切换到本地 Codex 服务，随后${action} Codex 桌面端使配置生效。是否继续？`,
      okText: `接管并${action} Codex`,
    });
    if (!confirmed) return;
  }

  busy.value = true;
  try {
    await serviceStore.applyCodexTakeover();
    Message.success("已接管本机 Codex 配置并启动本地服务");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function handleMoreMenu(action: string): void {
  if (action === "network") networkModalVisible.value = true;
  else if (action === "connect") connectModalVisible.value = true;
  else if (action === "timeouts") timeoutsDrawerVisible.value = true;
  else if (action === "takeover") void handleToggleTakeover();
  else if (action === "restart") void handleRestart();
  else if (action === "refresh") void handleRefresh();
}

async function handleKillPort(): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.killPort();
    Message.success("已尝试释放端口并重新启动服务");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleRandomPort(): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.changeRandomPort();
    Message.success("已切换至随机空闲端口");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function handleManageMembers(): void {
  serviceStore.activeTab = "accounts";
  if (memberDrawerTimer) clearTimeout(memberDrawerTimer);
  memberDrawerTimer = setTimeout(() => {
    memberDrawerTimer = null;
    if (!disposed) {
      accountsTabRef.value?.openMemberDrawer();
    }
  }, 60);
}

let unlisten: UnlistenFn | null = null;
let unlistenPricing: UnlistenFn | null = null;
let removeVisibilityListener: (() => void) | null = null;
let timer: ReturnType<typeof setInterval> | null = null;
let disposed = false;

onMounted(async () => {
  await Promise.all([
    serviceStore.reload(),
    accountsStore.reload(),
    autoLoginStore.loaded ? Promise.resolve() : autoLoginStore.reload(true).catch(() => {}),
  ]);
  if (disposed) return;
  try {
    const off = await listen("codex-service://updated", () => {
      if (!disposed) void serviceStore.reload(true);
    });
    if (disposed) {
      off();
      return;
    }
    unlisten = off;

    const offPricing = await listen("model-pricing://updated", () => {
      if (!disposed) void serviceStore.reload(true);
    });
    if (disposed) {
      offPricing();
      return;
    }
    unlistenPricing = offPricing;
  } catch {
    // 非桌面预览环境静默跳过
  }
  if (disposed) return;
  const handleVisibility = () => {
    if (!disposed && !document.hidden && !busy.value) {
      void serviceStore.reload(true);
    }
  };
  document.addEventListener("visibilitychange", handleVisibility);
  removeVisibilityListener = () => document.removeEventListener("visibilitychange", handleVisibility);
  timer = setInterval(() => {
    if (!disposed && !document.hidden && !busy.value) {
      void serviceStore.reload(true);
    }
  }, 4000);
});

onBeforeUnmount(() => {
  disposed = true;
  removeVisibilityListener?.();
  removeVisibilityListener = null;
  unlisten?.();
  unlisten = null;
  unlistenPricing?.();
  unlistenPricing = null;
  if (timer) {
    clearInterval(timer);
    timer = null;
  }
  if (copiedResetTimer) {
    clearTimeout(copiedResetTimer);
    copiedResetTimer = null;
  }
  if (memberDrawerTimer) {
    clearTimeout(memberDrawerTimer);
    memberDrawerTimer = null;
  }
});
</script>

<template>
  <section class="cs-view" aria-label="Codex 服务">
    <!-- 顶部无边框立体雕塑光影服务主控卡片 -->
    <header class="cs-hero" :class="{ 'is-running': state?.running }">
      <!-- 多层复合艺术背景：3D 丝绸玻璃雕塑材质 + 精密微点阵与运行态光纤微流 + 可读性柔罩 -->
      <div class="cs-hero__backdrop" aria-hidden="true">
        <div class="cs-hero__art" />
        <svg class="cs-hero__fx" viewBox="0 0 960 220" preserveAspectRatio="xMaxYMid slice">
          <defs>
            <pattern id="cs-hero-dots" width="18" height="18" patternUnits="userSpaceOnUse">
              <circle cx="2" cy="2" r="0.9" fill="currentColor" />
            </pattern>
            <radialGradient id="cs-hero-dot-fade" cx="76%" cy="46%" r="44%">
              <stop offset="0%" stop-color="#ffffff" stop-opacity="0.85" />
              <stop offset="62%" stop-color="#ffffff" stop-opacity="0.28" />
              <stop offset="100%" stop-color="#ffffff" stop-opacity="0" />
            </radialGradient>
            <mask id="cs-hero-dot-mask">
              <rect width="960" height="220" fill="url(#cs-hero-dot-fade)" />
            </mask>
            <linearGradient id="cs-hero-flow-primary" x1="36%" y1="100%" x2="100%" y2="0%">
              <stop offset="0%" stop-color="var(--cs-hero-flow-a)" stop-opacity="0" />
              <stop offset="46%" stop-color="var(--cs-hero-flow-a)" stop-opacity="0.85" />
              <stop offset="100%" stop-color="var(--cs-hero-flow-b)" stop-opacity="0" />
            </linearGradient>
            <linearGradient id="cs-hero-flow-secondary" x1="48%" y1="100%" x2="100%" y2="18%">
              <stop offset="0%" stop-color="var(--cs-hero-flow-b)" stop-opacity="0" />
              <stop offset="52%" stop-color="var(--cs-hero-flow-b)" stop-opacity="0.72" />
              <stop offset="100%" stop-color="var(--cs-hero-flow-a)" stop-opacity="0" />
            </linearGradient>
          </defs>

          <rect
            class="cs-hero__dots"
            width="960"
            height="220"
            fill="url(#cs-hero-dots)"
            mask="url(#cs-hero-dot-mask)"
          />

          <path
            class="cs-hero__stream cs-hero__stream--primary"
            d="M 380 228 C 510 156, 610 124, 725 82 C 818 48, 892 22, 976 -12"
            fill="none"
            stroke="url(#cs-hero-flow-primary)"
            stroke-width="1.4"
            stroke-linecap="round"
          />
          <path
            class="cs-hero__stream cs-hero__stream--secondary"
            d="M 488 232 C 600 184, 706 154, 810 112 C 882 82, 932 54, 984 20"
            fill="none"
            stroke="url(#cs-hero-flow-secondary)"
            stroke-width="1.15"
            stroke-linecap="round"
          />
        </svg>
        <div class="cs-hero__scrim" />
      </div>

      <div class="cs-hero__content">
        <div class="cs-hero__top">
          <div class="cs-hero__identity">
            <div class="cs-hero__title-row">
              <Server
                :size="20"
                :stroke-width="1.9"
                class="cs-hero__mark"
                :class="{ 'is-running': state?.running }"
                aria-hidden="true"
              />
              <h1>Codex 服务</h1>
              <Status
                class="cs-hero__status"
                size="small"
                icon
                :type="state?.running ? 'success' : 'default'"
                :text="state?.running ? '运行中' : '已停止'"
              />
              <Status
                v-if="state?.defaultProfile.attached"
                class="cs-hero__status"
                size="small"
                icon
                type="info"
                text="已接管 Codex"
              />
            </div>
            <p v-if="state" class="cs-hero__subtitle">
              <span class="cs-hero__pool-meta">
                账号池 <strong>{{ state.quotaOverview.availableAccounts }}/{{ state.quotaOverview.totalAccounts }}</strong> 可用
              </span>
            </p>
          </div>

          <div class="cs-hero__endpoint">
            <span class="cs-hero__bar-label">服务地址</span>
            <button
              v-if="state?.baseUrl"
              type="button"
              class="cs-endpoint-chip"
              :class="{ 'is-copied': copiedBaseUrl }"
              title="点击复制 Base URL"
              @click="copyBaseUrl"
            >
              <code>{{ state.baseUrl }}</code>
              <Check v-if="copiedBaseUrl" :size="13" class="cs-endpoint-chip__icon is-ok" />
              <Copy v-else :size="13" class="cs-endpoint-chip__icon" />
            </button>
            <span v-else class="cs-hint">—</span>
          </div>
        </div>

        <div class="cs-hero__bar">
          <div class="cs-hero__actions">
            <Button
              class="cs-hero__btn"
              :class="state?.running ? 'cs-hero__btn--stop' : 'cs-hero__btn--start'"
              size="small"
              :type="state?.running ? 'danger' : 'primary'"
              :loading="busy"
              :disabled="!col"
              @click="handleToggleService"
            >
              {{ state?.running ? "停止服务" : "启动服务" }}
            </Button>

            <Button
              class="cs-hero__btn cs-hero__btn--ghost"
              size="small"
              variant="text"
              tone="neutral"
              icon-before="v-shield-check"
              :disabled="busy || !col"
              @click="testDrawerVisible = true"
            >
              在线测试
            </Button>

            <Dropdown @select="handleMoreMenu">
              <Button
                class="cs-hero__btn cs-hero__btn--ghost cs-hero__btn--icon"
                size="small"
                variant="text"
                tone="neutral"
                icon="v-ellipsis"
                aria-label="更多服务操作"
              />
              <template #content>
                <Doption value="network" label="网络与端口配置" icon="v-settings-2" />
                <Doption value="connect" label="客户端接入指南" icon="v-file-code" />
                <Doption value="timeouts" label="超时与重试配置" icon="v-sliders-horizontal" />
                <Doption
                  value="takeover"
                  :label="state?.defaultProfile.attached ? '恢复本机 Codex 原配置' : '接管本机 Codex'"
                  icon="v-arrow-left-right"
                />
                <Doption value="restart" label="重启本地网关" icon="v-refresh-cw" />
                <Doption value="refresh" label="刷新运行状态" icon="v-sparkles" />
              </template>
            </Dropdown>
          </div>

          <Tooltip content="开启后 API 运行时自动在 Codex 桌面端底栏显示 5h/周额度、tok/s 与缓存命中率">
            <div class="cs-hero__capsule">
              <Monitor :size="14" class="cs-hero__capsule-icon" />
              <span class="cs-hero__capsule-label">底栏胶囊</span>
              <Status
                class="cs-hero__capsule-status"
                size="small"
                icon
                :type="
                  state?.desktopCapsule.injected
                    ? 'success'
                    : state?.running && col?.desktopCapsuleEnabled
                      ? 'info'
                      : 'default'
                "
                :text="
                  state?.desktopCapsule.injected
                    ? '已生效'
                    : state?.running && col?.desktopCapsuleEnabled
                      ? '待连接'
                      : '未启用'
                "
              />
              <Switch
                :checked="Boolean(col?.desktopCapsuleEnabled)"
                :disabled="busy || !col"
                aria-label="底栏状态胶囊开关"
                @change="handleToggleCapsule"
              />
            </div>
          </Tooltip>
        </div>
      </div>
    </header>

    <Alert v-if="serviceStore.error" type="error" closable>{{ serviceStore.error }}</Alert>
    <Alert v-if="state?.lastError" type="warning">
      <div class="cs-panel__head" style="width: 100%;">
        <span>{{ state.lastError }}</span>
        <div class="cs-panel__actions">
          <Button size="small" :loading="busy" @click="handleKillPort">释放占用端口</Button>
          <Button size="small" :loading="busy" @click="handleRandomPort">切换随机端口</Button>
        </div>
      </div>
    </Alert>

    <Skeleton v-if="!serviceStore.loaded && !serviceStore.error" animation>
      <SkeletonLine :rows="8" />
    </Skeleton>

    <VuiTabs
      v-else
      :active-name="serviceStore.activeTab"
      :options="tabs"
      @update:active-name="handleTabChange"
    >
      <template #content="{ value }">
        <CodexServiceOverviewTab
          v-if="value === 'overview'"
          @open-network="networkModalVisible = true"
          @open-connect="connectModalVisible = true"
          @open-timeouts="timeoutsDrawerVisible = true"
          @toggle-takeover="handleToggleTakeover"
          @manage-members="handleManageMembers"
        />
        <CodexServiceKeysTab v-else-if="value === 'keys'" />
        <CodexServiceAccountsTab v-else-if="value === 'accounts'" ref="accountsTabRef" />
        <CodexServiceModelsTab v-else-if="value === 'models'" />
        <CodexServiceLogsTab v-else />
      </template>
    </VuiTabs>

    <!-- 弹窗与抽屉：所有重型表单、接入向导与测试按需呼出 -->
    <CodexServiceNetworkModal v-model:visible="networkModalVisible" />
    <CodexServiceConnectModal v-model:visible="connectModalVisible" />
    <CodexServiceTestDrawer v-model:visible="testDrawerVisible" />
    <CodexServiceTimeoutsDrawer v-model:visible="timeoutsDrawerVisible" />
  </section>
</template>
