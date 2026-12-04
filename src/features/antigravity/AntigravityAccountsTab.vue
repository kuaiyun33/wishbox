<script setup lang="ts">
import { VuiButton as Button, VuiEmpty as Empty, VuiInput as Input, VuiSelect as Select } from "vueui";
import { Alert, Dropdown, Doption, Message, Pagination, Skeleton, SkeletonLine } from "../shared/account-controls";
import { Search } from "@lucide/vue";
import { computed, ref, watch } from "vue";
import { confirmAction } from "../../components/app-dialog-state";
import { useAntigravityStore } from "../../stores/antigravity";
import type { AntigravityAccountView } from "../../types/antigravity";
import {
  extractErrorMessage,
  formatNextAutoRefresh,
  getOverallQuotaScore,
  getQuotaPoolItems,
  getSubscriptionTier,
  isAccountNeedsReauth,
  maskEmail,
} from "./format";
import AntigravityAccountCard from "./AntigravityAccountCard.vue";
import AntigravityEditDrawer from "./AntigravityEditDrawer.vue";
import AntigravityQuotaDetailDrawer from "./AntigravityQuotaDetailDrawer.vue";

const emit = defineEmits<{
  openSettings: [];
  openEvents: [];
}>();

const store = useAntigravityStore();

type TierFilter = "all" | "ULTRA" | "PRO" | "FREE";
type StatusFilter = "all" | "healthy" | "low" | "alert";

const tierFilter = ref<TierFilter>("all");
const statusFilter = ref<StatusFilter>("all");
const search = ref("");
const page = ref(1);
const pageSize = 12;

const editingAccount = ref<AntigravityAccountView | null>(null);
const quotaDetailAccountId = ref<string | null>(null);

const quotaDetailAccount = computed<AntigravityAccountView | null>(() => {
  if (!quotaDetailAccountId.value) return null;
  return store.accounts.find((a) => a.id === quotaDetailAccountId.value) ?? null;
});

const tierOptions = [
  { value: "all", label: "全部套餐" },
  { value: "ULTRA", label: "ULTRA" },
  { value: "PRO", label: "PRO" },
  { value: "FREE", label: "FREE" },
];

const statusOptions = [
  { value: "all", label: "全部状态" },
  { value: "healthy", label: "正常可用" },
  { value: "low", label: "低配额预警" },
  { value: "alert", label: "需验证/异常" },
];

function isAlertAccount(acc: AntigravityAccountView): boolean {
  return isAccountNeedsReauth(acc) || Boolean(acc.quota?.isForbidden) || acc.disabled;
}

function isLowQuotaAccount(acc: AntigravityAccountView): boolean {
  const threshold = store.settings.lowQuotaThreshold;
  const pools = getQuotaPoolItems(acc);
  return pools.some((p) => p.blockedByWeekly || p.percentage <= threshold);
}

const filteredAccounts = computed(() => {
  const q = search.value.trim().toLowerCase();
  const list = store.accounts.filter((acc) => {
    if (tierFilter.value !== "all" && getSubscriptionTier(acc.quota) !== tierFilter.value) {
      return false;
    }
    if (statusFilter.value === "healthy" && isAlertAccount(acc)) {
      return false;
    }
    if (statusFilter.value === "low" && !isLowQuotaAccount(acc)) {
      return false;
    }
    if (statusFilter.value === "alert" && !isAlertAccount(acc)) {
      return false;
    }
    if (!q) return true;
    const hay = [
      acc.email,
      acc.name ?? "",
      acc.notes ?? "",
      acc.projectId ?? "",
      ...acc.tags,
    ]
      .join(" ")
      .toLowerCase();
    return hay.includes(q);
  });

  return [...list].sort((a, b) => {
    const aCur = a.id === store.currentAccountId ? 1 : 0;
    const bCur = b.id === store.currentAccountId ? 1 : 0;
    if (aCur !== bCur) return bCur - aCur;
    const scoreDiff = getOverallQuotaScore(b) - getOverallQuotaScore(a);
    if (scoreDiff !== 0) return scoreDiff;
    return a.email.localeCompare(b.email);
  });
});

const pagedAccounts = computed(() => {
  const start = (page.value - 1) * pageSize;
  return filteredAccounts.value.slice(start, start + pageSize);
});

const hasFilter = computed(
  () => Boolean(search.value.trim()) || tierFilter.value !== "all" || statusFilter.value !== "all",
);

const autoRefreshHint = computed(() => {
  if (!store.settings.autoRefreshEnabled) {
    return "自动刷新已关闭";
  }
  const base = `每 ${store.settings.autoRefreshIntervalMins} 分钟自动刷新`;
  const nextText = formatNextAutoRefresh(store.nextAutoRefreshAt, store.nowMs);
  return nextText ? `${base}（下次 ${nextText}）` : base;
});

watch([tierFilter, statusFilter, search], () => {
  page.value = 1;
});

function displayEmail(email: string): string {
  return store.privacyMode ? maskEmail(email) : email;
}

async function handleSyncFromCockpitTools(): Promise<void> {
  try {
    const res = await store.importFromCockpitTools();
    if (res.imported.length > 0 && res.failed.length === 0) {
      Message.success(`已从 Cockpit Tools 导入 ${res.imported.length} 个账号`);
    } else if (res.imported.length > 0) {
      Message.warning(
        `已导入 ${res.imported.length} 个账号，跳过 ${res.failed.length} 条异常记录`,
      );
    } else {
      Message.info("未在 Cockpit Tools 中找到可导入的新账号");
    }
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleImportLocalClient(): Promise<void> {
  try {
    const acc = await store.importLocalClient();
    Message.success(`已导入本机账号：${displayEmail(acc.email)}`);
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleRefreshAccount(account: AntigravityAccountView): Promise<void> {
  try {
    await store.refreshAccount(account.id);
    Message.success(`已刷新 ${displayEmail(account.email)} 配额`);
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleRefreshAll(): Promise<void> {
  try {
    const stats = await store.refreshAllQuotas();
    if (stats.failed === 0) {
      Message.success(`已探测 ${stats.success} 个账号的配额`);
    } else {
      Message.warning(`探测完成：成功 ${stats.success} 个，失败 ${stats.failed} 个`);
    }
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function doSwitchAccount(
  account: AntigravityAccountView,
  restartApp: boolean,
): Promise<void> {
  try {
    const res = await store.switchAccount(account.id, restartApp);
    if (res.warning) {
      Message.warning(res.warning);
    } else if (res.restarted) {
      Message.success(`已切换至 ${displayEmail(account.email)} 并重启客户端`);
    } else {
      Message.success(`已将 ${displayEmail(account.email)} 凭据写入本机客户端`);
    }
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleSwitchAccount(
  account: AntigravityAccountView,
  restartApp?: boolean,
): Promise<void> {
  const shouldRestart = restartApp ?? store.settings.restartAppOnSwitch;
  if (store.settings.confirmBeforeSwitch && !await confirmAction({
    title: "确认切换 Antigravity 账号？",
    content: shouldRestart
      ? `将切换至 ${account.name || displayEmail(account.email)}，写入本机凭据并自动重启 Antigravity 客户端。`
      : `将把 ${account.name || displayEmail(account.email)} 的凭据写入本机客户端（不重启）。`,
    okText: shouldRestart ? "切换并重启" : "仅写入凭据",
  })) return;
  await doSwitchAccount(account, shouldRestart);
}

function handleAutoSelectBest(): void {
  const best = store.pickBestAvailableAccount();
  if (!best) {
    Message.warning("没有可用的健康账号");
    return;
  }
  if (best.id === store.currentAccountId) {
    Message.info(`当前账号 ${best.name || displayEmail(best.email)} 已是剩余配额最优账号`);
    return;
  }
  void handleSwitchAccount(best);
}

async function handleDeleteAccount(account: AntigravityAccountView): Promise<void> {
  if (!await confirmAction({
    title: "确认移除该账号？",
    content: `移除后仅会从本工具中删除 ${displayEmail(account.email)}，不影响 Google 账号或 Cockpit Tools 原数据。`,
    okText: "移除",
    danger: true,
  })) return;
  try {
    await store.deleteAccounts([account.id]);
    Message.success("已移除账号");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleOpenValidation(url: string): Promise<void> {
  try {
    await store.openExternalUrl(url);
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleExportJson(): Promise<void> {
  if (store.accounts.length === 0) {
    Message.info("当前没有可导出的账号");
    return;
  }
  try {
    const json = await store.exportAccountsJson([]);
    const blob = new Blob([json], { type: "application/json;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `antigravity-accounts-${new Date().toISOString().slice(0, 10)}.json`;
    document.body.appendChild(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(url);
    Message.success(`已导出 ${store.accounts.length} 个账号`);
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

function handleMoreAction(value: string | number | Record<string, unknown> | undefined): void {
  if (value === "probe") void handleRefreshAll();
  else if (value === "autoSelect") handleAutoSelectBest();
  else if (value === "cockpit") void handleSyncFromCockpitTools();
  else if (value === "local") void handleImportLocalClient();
  else if (value === "export") void handleExportJson();
  else if (value === "events") emit("openEvents");
}
</script>

<template>
  <div class="ag-accounts">
    <div class="ag-accounts-toolbar">
      <Select v-model:value="tierFilter" aria-label="套餐筛选" :options="tierOptions" />
      <Select v-model:value="statusFilter" aria-label="状态筛选" :options="statusOptions" />
      <Input
        v-model:value="search"
        placeholder="搜索账号、备注或标签"
        clearable
        aria-label="搜索账号、备注或标签"
      >
        <template #prefix><Search :size="14" /></template>
      </Input>
      <Dropdown @select="handleMoreAction">
        <Button icon="v-ellipsis" aria-label="更多账号操作" />
        <template #content>
          <Doption value="probe" label="探测全部配额" icon="v-refresh-cw" />
          <Doption value="autoSelect" label="自动选择最佳可用账号" icon="v-sparkles" />
          <Doption
            v-if="store.importSources.cockpitToolsAvailable"
            value="cockpit"
            :label="`从 Cockpit Tools 同步（${store.importSources.cockpitToolsAccountCount}）`"
            icon="v-folder-sync"
          />
          <Doption value="local" label="导入本机当前登录" icon="v-download" />
          <Doption value="export" label="导出全部账号 JSON" icon="v-upload" />
          <Doption value="events" label="操作记录" icon="v-clipboard-list" />
        </template>
      </Dropdown>
    </div>

    <Alert v-if="store.accountsError" type="error" closable>
      {{ store.accountsError }}
    </Alert>

    <Skeleton v-if="!store.accountsLoaded && store.loadingAccounts" animation>
      <SkeletonLine :rows="8" />
    </Skeleton>

    <Empty
      v-else-if="filteredAccounts.length === 0"
      class="ag-accounts-empty"
      :description="store.accounts.length > 0 ? '没有匹配的账号' : '添加一个 Antigravity 账号开始使用'"
    />

    <div v-else class="ag-accounts-grid">
      <AntigravityAccountCard
        v-for="account in pagedAccounts"
        :key="account.id"
        :account="account"
        :is-current="account.id === store.currentAccountId"
        :privacy-mode="store.privacyMode"
        :now-ms="store.nowMs"
        :low-threshold="store.settings.lowQuotaThreshold"
        :refreshing="store.refreshingIds.includes(account.id)"
        :switching="store.switchingId === account.id"
        @refresh="handleRefreshAccount(account)"
        @switch="(restart) => handleSwitchAccount(account, restart)"
        @edit="editingAccount = account"
        @quota-detail="quotaDetailAccountId = account.id"
        @delete="handleDeleteAccount(account)"
        @open-validation="handleOpenValidation"
      />
    </div>

    <footer v-if="store.accountsLoaded" class="ag-accounts-footer account-list-footer">
      <span class="account-list-footer__summary">
        {{ hasFilter ? `匹配 ${filteredAccounts.length} / ` : "" }}共
        {{ store.accounts.length }} 个账号
      </span>
      <div class="account-list-footer__end">
        <button
          type="button"
          class="account-list-footer__text-action"
          title="账号与自动刷新设置"
          @click="emit('openSettings')"
        >
          {{ autoRefreshHint }}
        </button>
        <div v-if="filteredAccounts.length > pageSize" class="account-list-footer__pagination">
          <Pagination
            v-model:current="page"
            :total="filteredAccounts.length"
            :page-size="pageSize"
          />
        </div>
      </div>
    </footer>

    <AntigravityEditDrawer
      :account="editingAccount"
      @close="editingAccount = null"
    />
    <AntigravityQuotaDetailDrawer
      :account="quotaDetailAccount"
      :privacy-mode="store.privacyMode"
      :now-ms="store.nowMs"
      :low-threshold="store.settings.lowQuotaThreshold"
      :refreshing="quotaDetailAccount ? store.refreshingIds.includes(quotaDetailAccount.id) : false"
      @refresh="quotaDetailAccount && handleRefreshAccount(quotaDetailAccount)"
      @close="quotaDetailAccountId = null"
    />
  </div>
</template>
