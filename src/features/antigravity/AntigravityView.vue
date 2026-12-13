<script setup lang="ts">
import { VuiButton as Button, VuiTabs, VuiTooltip as Tooltip } from "vueui";
import { Message } from "../shared/account-controls";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { BadgeDollarSign } from "@lucide/vue";
import { computed, defineAsyncComponent, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useAntigravityStore } from "../../stores/antigravity";
import { extractErrorMessage } from "./format";
import ModelPricingDrawer from "../pricing/ModelPricingDrawer.vue";
import AntigravityAccountsTab from "./AntigravityAccountsTab.vue";
import AntigravityAddDrawer from "./AntigravityAddDrawer.vue";
import AntigravitySettingsDrawer from "./AntigravitySettingsDrawer.vue";
import AntigravityEventsDrawer from "./AntigravityEventsDrawer.vue";
import AntigravityUsageSettingsDrawer from "./AntigravityUsageSettingsDrawer.vue";
import "../shared/account-layout.css";
import "./antigravity.less";

const AntigravityUsageTab = defineAsyncComponent(() => import("./AntigravityUsageTab.vue"));
const store = useAntigravityStore();
const tabs = computed(() => [
  { value: "accounts", label: "账号总览", ...(store.accounts.length > 0 ? { count: store.accounts.length } : {}) },
  { value: "usage", label: "会话用量" },
]);
const addDrawerVisible = ref(false);
const settingsDrawerVisible = ref(false);
const eventsDrawerVisible = ref(false);
const usageSettingsDrawerVisible = ref(false);
const pricingDrawerVisible = ref(false);
const launchingApp = ref(false);

let clockTimer: ReturnType<typeof setInterval> | null = null;
let removeVisibilityListener: (() => void) | null = null;
let unlistenUpdated: UnlistenFn | null = null;
let unlistenPricing: UnlistenFn | null = null;
let disposed = false;

async function handleRefreshAll(): Promise<void> {
  if (store.accounts.length === 0) {
    await store.loadAccounts();
    return;
  }
  try {
    const stats = await store.refreshAllQuotas();
    if (stats.failed === 0) {
      Message.success(`已刷新 ${stats.success} 个账号的配额`);
    } else {
      Message.warning(`刷新完成：成功 ${stats.success} 个，失败 ${stats.failed} 个`);
    }
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleLaunchApp(): Promise<void> {
  launchingApp.value = true;
  try {
    await store.launchApp();
    Message.success("已启动 Antigravity 客户端");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  } finally {
    launchingApp.value = false;
  }
}

async function handleUsageSync(rebuild: boolean): Promise<void> {
  try {
    await store.syncUsage(rebuild);
    Message.success(rebuild ? "全量重扫完成" : "增量同步完成");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

watch(
  () => store.activeTab,
  (tab) => {
    if (tab === "usage" && !store.usageBundle && !store.usageSyncing && !store.usageLoading) {
      void store.syncUsage(false);
    }
  },
);

onMounted(async () => {
  if (!store.accountsLoaded) {
    void store.loadAccounts();
  }
  if (store.activeTab === "usage" && !store.usageBundle) {
    void store.syncUsage(false);
  }

  const handleVisibility = () => {
    if (!disposed && !document.hidden) {
      store.tickNow();
    }
  };
  document.addEventListener("visibilitychange", handleVisibility);
  removeVisibilityListener = () => document.removeEventListener("visibilitychange", handleVisibility);

  // 每 15 秒推动共享时钟（页面隐藏时暂停，回到前台立刻对齐），让重置倒计时与自动刷新倒计时持续更新
  clockTimer = setInterval(() => {
    if (!document.hidden) {
      store.tickNow();
    }
  }, 15_000);

  // 订阅后台自动刷新、设置更新与全局模型定价更新事件
  try {
    const off = await listen("antigravity://accounts-updated", () => {
      if (!disposed) void store.loadAccounts(true);
    });
    if (disposed) off(); else unlistenUpdated = off;

    const offPricing = await listen("model-pricing://updated", () => {
      if (disposed) return;
      if (store.usageBundle) {
        void store.queryUsage();
      }
      if (store.detailOpen && store.detailConversationId) {
        void store.openConversationDetail(store.detailConversationId);
      }
    });
    if (disposed) offPricing(); else unlistenPricing = offPricing;
  } catch {
    // 非 Tauri 预览环境下静默跳过
  }
});

onBeforeUnmount(() => {
  disposed = true;
  removeVisibilityListener?.();
  removeVisibilityListener = null;
  if (clockTimer) {
    clearInterval(clockTimer);
    clockTimer = null;
  }
  if (unlistenUpdated) {
    unlistenUpdated();
    unlistenUpdated = null;
  }
  if (unlistenPricing) {
    unlistenPricing();
    unlistenPricing = null;
  }
});
</script>

<template>
  <section class="ag-view" aria-label="Antigravity">
    <VuiTabs
      :active-name="store.activeTab"
      :options="tabs"
      @update:active-name="tab => store.activeTab = tab === 'usage' ? 'usage' : 'accounts'"
    >
      <template #extra="{ activeName }">
        <template v-if="activeName === 'accounts'">
          <Tooltip content="账号与自动刷新设置">
            <Button
              variant="soft" tone="neutral" icon="v-settings-2"
              aria-label="账号设置"
              @click="settingsDrawerVisible = true"
            />
          </Tooltip>
          <Tooltip content="操作记录">
            <Button
              variant="soft" tone="neutral" icon="v-list"
              aria-label="操作记录"
              @click="eventsDrawerVisible = true"
            />
          </Tooltip>
          <Tooltip :content="store.privacyMode ? '显示完整邮箱' : '隐藏邮箱（隐私模式）'">
            <Button
              variant="soft" tone="neutral"
              :icon="store.privacyMode ? 'v-eye-off' : 'v-eye'"
              aria-label="邮箱隐私模式"
              :aria-pressed="store.privacyMode"
              @click="store.setPrivacyMode(!store.privacyMode)"
            />
          </Tooltip>
          <Tooltip content="启动 Antigravity 客户端">
            <Button
              variant="soft" tone="neutral" icon="v-rocket"
              aria-label="启动 Antigravity 客户端"
              :loading="launchingApp"
              @click="handleLaunchApp"
            />
          </Tooltip>
          <Button
            icon-before="v-refresh-cw"
            :loading="store.refreshingAll || store.loadingAccounts"
            @click="handleRefreshAll"
          >
            刷新
          </Button>
          <Button type="primary" icon-before="v-plus" @click="addDrawerVisible = true">添加账号</Button>
        </template>

        <template v-else-if="activeName === 'usage'">
          <Tooltip content="管理模型单价表（支持接口一键更新与自定义）">
            <Button
              variant="soft" tone="neutral"
              aria-label="模型单价表"
              @click="pricingDrawerVisible = true"
            >
              <template #icon-before><BadgeDollarSign :size="14" /></template>
              模型单价
            </Button>
          </Tooltip>
          <Tooltip content="数据目录、恢复钩子与扫描信息">
            <Button
              variant="soft" tone="neutral" icon="v-settings-2"
              aria-label="用量设置"
              @click="usageSettingsDrawerVisible = true"
            />
          </Tooltip>
          <Tooltip content="全量重新扫描所有数据库">
            <Button
              variant="soft" tone="neutral" icon="v-rotate-ccw"
              aria-label="全量重扫"
              :loading="store.usageSyncing"
              @click="handleUsageSync(true)"
            />
          </Tooltip>
          <Button
            icon-before="v-refresh-cw"
            :loading="store.usageSyncing || store.usageLoading"
            @click="handleUsageSync(false)"
          >
            同步
          </Button>
        </template>
      </template>

      <template #content="{ value }">
        <AntigravityAccountsTab
          v-if="value === 'accounts'"
          @open-settings="settingsDrawerVisible = true"
          @open-events="eventsDrawerVisible = true"
        />
        <AntigravityUsageTab
          v-else
          @open-settings="usageSettingsDrawerVisible = true"
          @open-pricing="pricingDrawerVisible = true"
        />
      </template>
    </VuiTabs>

    <AntigravityAddDrawer v-model:visible="addDrawerVisible" />
    <AntigravitySettingsDrawer v-model:visible="settingsDrawerVisible" />
    <AntigravityEventsDrawer v-model:visible="eventsDrawerVisible" />
    <AntigravityUsageSettingsDrawer
      v-model:visible="usageSettingsDrawerVisible"
      @open-pricing="usageSettingsDrawerVisible = false; pricingDrawerVisible = true"
    />
    <ModelPricingDrawer v-model:visible="pricingDrawerVisible" />
  </section>
</template>
