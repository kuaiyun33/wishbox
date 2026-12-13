<script setup lang="ts">
import {
  VuiButton as Button,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
} from "vueui";
import { Message } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import {
  Check,
  CircleAlert,
  Copy,
  Database,
  ExternalLink,
  Eye,
  EyeOff,
  FolderPlus,
  Play,
  Power,
  RefreshCw,
  Server,
  Terminal,
  Wrench,
} from "@lucide/vue";
import { computed, onBeforeUnmount, ref } from "vue";
import { useRouter } from "vue-router";
import { codexServicePath } from "../registry";
import { useCodexServiceStore } from "../../stores/codexService";
import type { AccountSpeedTier } from "../../types/codexService";
import type { AccountsController } from "./useAccounts";
import { profileNeedsReauthorization } from "./profile-format";
import { extractErrorMessage, maskSecretKey } from "../codex-service/format";
import {
  apiServiceStatusLabel,
  formatQuotaPoolPercent,
  normalizeAddressKind,
  resolveApiServiceBaseUrl,
  resolveApiServiceRuntimeStatus,
  summarizeApiServicePoolHealth,
  summarizeApiServiceQuotaPool,
  type ApiServiceAddressKind,
} from "./api-service-quota-pool";
import ApiServiceCliModal from "./ApiServiceCliModal.vue";
import ApiServiceHealthModal from "./ApiServiceHealthModal.vue";
import ApiServiceLaunchModal from "./ApiServiceLaunchModal.vue";
import ApiServiceMembersDrawer from "./ApiServiceMembersDrawer.vue";
import ApiServicePanelDrawer from "./ApiServicePanelDrawer.vue";
import ApiServicePortModal from "./ApiServicePortModal.vue";
import ApiServiceQuotaModal from "./ApiServiceQuotaModal.vue";

const ADDRESS_KIND_STORAGE_KEY = "wishbox.codexApiCard.addressKind";

const props = defineProps<{
  controller: AccountsController;
}>();

const router = useRouter();
const serviceStore = useCodexServiceStore();

const savedKind = (() => {
  try {
    return normalizeAddressKind(window.localStorage.getItem(ADDRESS_KIND_STORAGE_KEY));
  } catch {
    return "local" as ApiServiceAddressKind;
  }
})();

const addressKind = ref<ApiServiceAddressKind>(savedKind);
const keyVisible = ref(false);
const copiedField = ref<"baseUrl" | "apiKey" | "error" | null>(null);
const togglingEnabled = ref(false);
const refreshingQuota = ref(false);
const savingSpeed = ref(false);

// 各类快捷弹窗/抽屉开关
const quotaModalVisible = ref(false);
const healthModalVisible = ref(false);
const portModalVisible = ref(false);
const cliModalVisible = ref(false);
const launchModalVisible = ref(false);
const membersDrawerVisible = ref(false);
const panelDrawerVisible = ref(false);
const errorDetailVisible = ref(false);

let copiedTimer: ReturnType<typeof setTimeout> | null = null;

const state = computed(() => serviceStore.state);
const col = computed(() => state.value?.collection ?? null);
const allProfiles = computed(() => props.controller.store?.profiles ?? []);
const memberIds = computed(() => col.value?.accountIds ?? []);
const pausedIds = computed(() => col.value?.pausedAccountIds ?? []);

const runtimeStatus = computed(() => resolveApiServiceRuntimeStatus(col.value, state.value));
const statusLabel = computed(() => apiServiceStatusLabel(runtimeStatus.value));
const statusTagColor = computed<"green" | "red" | "neutral">(() => {
  if (runtimeStatus.value === "running") return "green";
  if (runtimeStatus.value === "stopped") return "red";
  return "neutral";
});

const isCurrent = computed(() => Boolean(state.value?.defaultProfile.attached));
const hasLanBaseUrl = computed(() => Boolean(state.value?.lanBaseUrl));
const selectedAddressKind = computed<ApiServiceAddressKind>(() =>
  addressKind.value === "lan" && hasLanBaseUrl.value ? "lan" : "local",
);
const baseUrl = computed(() => resolveApiServiceBaseUrl(state.value, selectedAddressKind.value));
const maskedApiKey = computed(() =>
  col.value ? maskSecretKey(col.value.apiKey, keyVisible.value) : "sk-wb-••••••••••••",
);
const scopeLabel = computed(() =>
  col.value?.accessScope === "lan" ? "本机+局域网" : "仅本机",
);

const defaultSpeedTier = computed<AccountSpeedTier>(
  () => col.value?.defaultSpeedTier ?? "standard",
);
const speedOptions: Array<{ value: AccountSpeedTier; label: string; tip: string }> = [
  { value: "standard", label: "标准", tip: "默认标准速度档位（Standard）" },
  { value: "fast", label: "快速", tip: "优先速度档位（Fast / priority）" },
  { value: "ultrafast", label: "极速", tip: "极速档位（Ultrafast / priority）" },
];

const quotaPoolSummary = computed(() => {
  return summarizeApiServiceQuotaPool(
    allProfiles.value,
    memberIds.value,
    state.value?.accountHealth ?? [],
    pausedIds.value,
    props.controller.now,
  );
});
const quotaPreviewPlans = computed(() => quotaPoolSummary.value.visiblePlans.slice(0, 3));
const quotaHiddenCount = computed(() =>
  Math.max(0, quotaPoolSummary.value.visiblePlans.length - quotaPreviewPlans.value.length),
);

const healthSummary = computed(() => {
  return summarizeApiServicePoolHealth(
    allProfiles.value,
    memberIds.value,
    state.value?.accountHealth ?? [],
    pausedIds.value,
    props.controller.now,
  );
});

const healthTooltip = computed(() => {
  const s = healthSummary.value;
  const inactive = s.inactive > 0 ? `，暂未就绪 ${s.inactive}` : "";
  return `可用 ${s.available}/${s.total}，异常 ${s.abnormal}，额度受限 ${s.quotaLimited}，冷却 ${s.cooldown}，已暂停 ${s.paused}${inactive}`;
});

const lastErrorSummary = computed(() => {
  const raw = state.value?.lastError?.trim() || "";
  if (!raw) return "";
  const firstLine = raw.split(/\r?\n/)[0] || raw;
  return firstLine.length > 96 ? `${firstLine.slice(0, 96)}…` : firstLine;
});
const lastErrorIsVerbose = computed(() => {
  const raw = state.value?.lastError?.trim() || "";
  return raw.length > 96 || raw.includes("\n");
});

const actionBusy = computed(
  () => togglingEnabled.value || refreshingQuota.value || savingSpeed.value,
);

function setAddressKind(next: ApiServiceAddressKind): void {
  addressKind.value = next;
  try {
    window.localStorage.setItem(ADDRESS_KIND_STORAGE_KEY, next);
  } catch {
    // 忽略受限存储环境
  }
}

function toggleAddressKind(): void {
  if (!hasLanBaseUrl.value) return;
  setAddressKind(selectedAddressKind.value === "lan" ? "local" : "lan");
}

async function copyValue(
  field: "baseUrl" | "apiKey" | "error",
  value: string,
  label: string,
): Promise<void> {
  if (!value) return;
  try {
    await navigator.clipboard.writeText(value);
    copiedField.value = field;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copiedField.value = null;
      copiedTimer = null;
    }, 1400);
    Message.success(`${label}已复制`);
  } catch {
    Message.error("复制失败，请手动复制");
  }
}

async function handleToggleEnabled(): Promise<void> {
  if (!col.value || actionBusy.value) return;
  const next = !col.value.enabled;
  togglingEnabled.value = true;
  try {
    await serviceStore.toggleEnabled(next);
    Message.success(next ? "API 服务已启用" : "API 服务已停用");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    togglingEnabled.value = false;
  }
}

async function handleChangeSpeed(tier: AccountSpeedTier): Promise<void> {
  if (!col.value || actionBusy.value || defaultSpeedTier.value === tier) return;
  savingSpeed.value = true;
  try {
    await serviceStore.updateDefaultSpeed(tier);
    Message.success("API 服务默认速度档位已更新");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    savingSpeed.value = false;
  }
}

/** 批量探测账号池内可探测成员的最新配额（对标 cockpit-tools `handleQuickRefreshLocalAccessQuota`）。 */
async function handleRefreshPoolQuota(): Promise<void> {
  if (!col.value || actionBusy.value) return;
  const profileMap = new Map(allProfiles.value.map((item) => [item.id, item]));
  const targets = memberIds.value
    .map((id) => profileMap.get(id))
    .filter((p): p is NonNullable<typeof p> =>
      // 手动刷新配额不跳过冷却中的账号，探测确认有额度后后端会自动解除冷却
      Boolean(p && p.enabled && !p.apiConfig && !profileNeedsReauthorization(p)),
    );

  if (!targets.length) {
    Message.warning(memberIds.value.length ? "账号池内暂无可探测额度的 OAuth 账号" : "账号池尚未添加成员");
    return;
  }

  refreshingQuota.value = true;
  try {
    let success = 0;
    for (const profile of targets) {
      try {
        const result = await invoke<{ status: string }>("accounts_probe_usage", {
          profileId: profile.id,
        });
        if (result.status === "ok") success += 1;
      } catch {
        // 单个探测失败继续其余成员
      }
    }
    await Promise.all([props.controller.reload(), serviceStore.reload(true)]);
    if (success === targets.length) {
      Message.success(`已刷新账号池 ${success} 个账号的配额`);
    } else if (success > 0) {
      Message.warning(`账号池配额刷新部分完成：成功 ${success} / ${targets.length}`);
    } else {
      Message.error("账号池配额刷新失败，请检查网络或账号状态");
    }
  } finally {
    refreshingQuota.value = false;
  }
}

function handleOpenFullPage(): void {
  void router.push(codexServicePath);
}

function handleReauthorizeFromHealth(accountId: string): void {
  const target = allProfiles.value.find((item) => item.id === accountId);
  if (target) {
    props.controller.reauthorize(target);
  }
}

async function handleSwitched(): Promise<void> {
  await Promise.all([props.controller.reload(), serviceStore.reload(true)]);
}

onBeforeUnmount(() => {
  if (copiedTimer) clearTimeout(copiedTimer);
});
</script>

<template>
  <article
    class="accounts-api-service-card"
    :class="{ 'is-current': isCurrent }"
    data-testid="api-service-card"
  >
    <!-- 顶部标题与状态徽标 -->
    <div class="api-card__head">
      <div class="api-card__title-group">
        <span class="api-card__icon" :class="{ 'is-running': runtimeStatus === 'running' }" aria-hidden="true">
          <Server :size="14" />
        </span>
        <strong class="api-card__title">API 服务</strong>
        <span class="api-card__count">{{ healthSummary.total }} 账号</span>
      </div>
      <div class="api-card__badges">
        <Tag v-if="isCurrent" color="green" size="small" data-testid="api-service-current-tag">当前</Tag>
        <Tag :color="statusTagColor" size="small" data-testid="api-service-status-tag">{{ statusLabel }}</Tag>
      </div>
    </div>

    <!-- 地址与主密钥信息区 -->
    <div class="api-card__meta">
      <div class="api-card__row">
        <Tooltip :content="hasLanBaseUrl ? '点击切换本机 / 局域网地址' : '当前监听仅本机'">
          <button
            type="button"
            class="api-card__addr-kind"
            :class="{ 'is-clickable': hasLanBaseUrl }"
            :disabled="!hasLanBaseUrl"
            @click="toggleAddressKind"
          >
            {{ selectedAddressKind === "lan" ? "局域网" : "本机" }}
          </button>
        </Tooltip>
        <code class="api-card__code" :title="baseUrl" data-testid="api-service-base-url">{{ baseUrl }}</code>
        <div class="api-card__row-actions">
          <Tooltip content="复制地址">
            <Button
              size="small"
              variant="text"
              tone="neutral"
              aria-label="复制 API 地址"
              :disabled="!baseUrl"
              @click="copyValue('baseUrl', baseUrl, 'API 地址')"
            >
              <Check v-if="copiedField === 'baseUrl'" :size="13" />
              <Copy v-else :size="13" />
            </Button>
          </Tooltip>
        </div>
      </div>

      <div class="api-card__row">
        <span class="api-card__label">密钥</span>
        <code
          class="api-card__code"
          :title="keyVisible ? col?.apiKey : '点击眼睛图标查看完整密钥'"
          data-testid="api-service-api-key"
        >
          {{ maskedApiKey }}
        </code>
        <div class="api-card__row-actions">
          <Tooltip :content="keyVisible ? '隐藏密钥' : '显示密钥'">
            <Button
              size="small"
              variant="text"
              tone="neutral"
              :aria-label="keyVisible ? '隐藏密钥' : '显示密钥'"
              :disabled="!col"
              @click="keyVisible = !keyVisible"
            >
              <EyeOff v-if="keyVisible" :size="13" />
              <Eye v-else :size="13" />
            </Button>
          </Tooltip>
          <Tooltip content="复制密钥">
            <Button
              size="small"
              variant="text"
              tone="neutral"
              aria-label="复制 API 密钥"
              :disabled="!col?.apiKey"
              @click="copyValue('apiKey', col?.apiKey || '', 'API 密钥')"
            >
              <Check v-if="copiedField === 'apiKey'" :size="13" />
              <Copy v-else :size="13" />
            </Button>
          </Tooltip>
        </div>
      </div>
    </div>

    <!-- 套餐聚合额度池 / 空成员引导 -->
    <div v-if="quotaPreviewPlans.length > 0" class="api-card__pool" aria-label="API 服务额度池">
      <button
        v-for="item in quotaPreviewPlans"
        :key="item.key"
        type="button"
        class="api-card__pool-pill"
        title="点击查看完整额度池统计"
        @click="quotaModalVisible = true"
      >
        <strong class="api-card__pool-plan">{{ item.label }} ({{ item.count }})</strong>
        <span class="api-card__pool-windows">
          <span v-for="win in item.windows" :key="win.key" class="api-card__pool-win">
            {{ win.label }} <b>{{ formatQuotaPoolPercent(win.totalPercent) }}</b>
          </span>
          <span v-if="!item.windows.length" class="api-card__pool-win is-muted">
            {{ item.isApiKey ? "API 源" : "待探测" }}
          </span>
        </span>
      </button>

      <button
        v-if="quotaHiddenCount > 0"
        type="button"
        class="api-card__pool-more"
        title="查看完整统计"
        @click="quotaModalVisible = true"
      >
        +{{ quotaHiddenCount }} 查看完整统计
      </button>
    </div>

    <div v-else class="api-card__empty-members" role="status">
      <div class="api-card__empty-copy">
        <strong>0 个账号</strong>
        <p>暂无服务成员，添加账号后即可开始调度</p>
      </div>
      <Button
        size="small"
        variant="soft"
        tone="brand"
        :disabled="actionBusy"
        @click="membersDrawerVisible = true"
      >
        <template #icon-before><FolderPlus :size="13" /></template>
        管理成员
      </Button>
    </div>

    <!-- 账号池健康状态条 -->
    <Tooltip v-if="healthSummary.total > 0" :content="healthTooltip">
      <button
        type="button"
        class="api-card__health"
        :class="{ 'has-issue': healthSummary.hasIssue }"
        aria-label="查看账号池状态详情"
        data-testid="api-service-health-btn"
        @click="healthModalVisible = true"
      >
        <span class="api-card__health-title">账号状态</span>
        <span class="api-card__health-values">
          <span>
            {{
              !healthSummary.hasIssue
                ? `全部可用 ${healthSummary.total}`
                : `可用 ${healthSummary.available}/${healthSummary.total}`
            }}
          </span>
          <span v-if="healthSummary.abnormal > 0">异常 {{ healthSummary.abnormal }}</span>
          <span v-if="healthSummary.quotaLimited > 0">额度受限 {{ healthSummary.quotaLimited }}</span>
          <span v-if="healthSummary.cooldown > 0">冷却 {{ healthSummary.cooldown }}</span>
          <span v-if="healthSummary.inactive > 0">暂未就绪 {{ healthSummary.inactive }}</span>
          <span v-if="healthSummary.paused > 0">
            已暂停 {{ healthSummary.paused }}
          </span>
        </span>
      </button>
    </Tooltip>

    <!-- 网关报错与端口冲突恢复条 -->
    <div v-if="lastErrorSummary" class="api-card__error" role="alert">
      <CircleAlert :size="13" class="api-card__error-icon" />
      <span class="api-card__error-text" :title="state?.lastError || ''">{{ lastErrorSummary }}</span>
      <button
        v-if="lastErrorIsVerbose"
        type="button"
        class="api-card__error-link"
        @click="errorDetailVisible = true"
      >
        详情
      </button>
      <Tooltip content="端口冲突恢复（切换端口或释放占用）">
        <Button
          size="small"
          variant="text"
          tone="neutral"
          aria-label="端口冲突恢复"
          :disabled="actionBusy || !col"
          @click="portModalVisible = true"
        >
          <Wrench :size="13" />
        </Button>
      </Tooltip>
    </div>

    <!-- 底部监听范围 + 速度档位 + 快捷操作按钮栏 -->
    <div class="api-card__bottom">
      <div class="api-card__subfoot">
        <span class="api-card__scope">监听范围：{{ scopeLabel }}</span>
        <div class="api-card__speed" role="group" aria-label="API 服务默认速度档位">
          <Tooltip v-for="opt in speedOptions" :key="opt.value" :content="opt.tip">
            <button
              type="button"
              class="api-card__speed-btn"
              :class="{ 'is-active': defaultSpeedTier === opt.value }"
              :disabled="actionBusy || !col"
              @click="handleChangeSpeed(opt.value)"
            >
              {{ opt.label }}
            </button>
          </Tooltip>
        </div>
      </div>

      <div class="api-card__foot">
        <div class="api-card__actions">
          <Tooltip content="CLI 快速启动">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              aria-label="CLI 快速启动"
              data-testid="api-card-cli-btn"
              :disabled="actionBusy || !col"
              @click="cliModalVisible = true"
            >
              <Terminal :size="14" />
            </Button>
          </Tooltip>

          <Tooltip content="刷新账号池配额">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              aria-label="刷新账号池配额"
              data-testid="api-card-refresh-btn"
              :disabled="actionBusy || !col"
              @click="handleRefreshPoolQuota"
            >
              <RefreshCw :size="14" :class="{ 'api-card__spin': refreshingQuota }" />
            </Button>
          </Tooltip>

          <Tooltip content="管理账号池成员">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              aria-label="管理账号池成员"
              data-testid="api-card-members-btn"
              :disabled="actionBusy"
              @click="membersDrawerVisible = true"
            >
              <FolderPlus :size="14" />
            </Button>
          </Tooltip>

          <Tooltip content="服务面板">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              aria-label="打开服务面板"
              data-testid="api-card-panel-btn"
              :disabled="actionBusy"
              @click="panelDrawerVisible = true"
            >
              <Database :size="14" />
            </Button>
          </Tooltip>

          <Tooltip content="进入完整 Codex 服务页">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              aria-label="进入完整 Codex 服务页"
              data-testid="api-card-fullpage-btn"
              :disabled="actionBusy"
              @click="handleOpenFullPage"
            >
              <ExternalLink :size="14" />
            </Button>
          </Tooltip>

          <Tooltip :content="isCurrent ? 'API 服务已接管（点击管理切换或恢复）' : '切换到 API 服务（接管本机 Codex）'">
            <Button
              size="small"
              class="api-card__btn-activate"
              :variant="isCurrent ? 'solid' : 'soft'"
              tone="success"
              aria-label="切换到 API 服务"
              data-testid="api-card-activate-btn"
              :disabled="actionBusy || !col"
              @click="launchModalVisible = true"
            >
              <Play :size="14" />
            </Button>
          </Tooltip>

          <Tooltip :content="col?.enabled ? '停用 API 服务' : '启用 API 服务'">
            <Button
              size="small"
              :variant="col?.enabled ? 'soft' : 'soft'"
              :tone="col?.enabled ? 'neutral' : 'brand'"
              :aria-label="col?.enabled ? '停用 API 服务' : '启用 API 服务'"
              data-testid="api-card-power-btn"
              :loading="togglingEnabled"
              :disabled="!col || refreshingQuota || savingSpeed"
              @click="handleToggleEnabled"
            >
              <Power :size="14" />
            </Button>
          </Tooltip>
        </div>
      </div>
    </div>
  </article>

  <!-- 完整配额池统计弹窗 -->
  <ApiServiceQuotaModal v-model:visible="quotaModalVisible" :summary="quotaPoolSummary" />

  <!-- 账号池健康状态详情弹窗 -->
  <ApiServiceHealthModal
    v-model:visible="healthModalVisible"
    :summary="healthSummary"
    @reauthorize="handleReauthorizeFromHealth"
    @manage-members="membersDrawerVisible = true"
  />

  <!-- 端口冲突恢复弹窗 -->
  <ApiServicePortModal v-model:visible="portModalVisible" :port="col?.port ?? 1455" />

  <!-- CLI 快速启动弹窗 -->
  <ApiServiceCliModal v-model:visible="cliModalVisible" />

  <!-- 切换到 API 服务（启动预览与接管）弹窗 -->
  <ApiServiceLaunchModal
    v-model:visible="launchModalVisible"
    :quota-summary="quotaPoolSummary"
    :health-summary="healthSummary"
    @switched="handleSwitched"
    @open-cli="cliModalVisible = true"
    @open-members="membersDrawerVisible = true"
  />

  <!-- 账号池成员管理抽屉 -->
  <ApiServiceMembersDrawer v-model:visible="membersDrawerVisible" :profiles="allProfiles" />

  <!-- API 服务快捷面板抽屉 -->
  <ApiServicePanelDrawer
    v-model:visible="panelDrawerVisible"
    :address-kind="selectedAddressKind"
    @update:address-kind="setAddressKind"
    @open-full-page="handleOpenFullPage"
    @open-members="membersDrawerVisible = true"
    @open-port-recovery="portModalVisible = true"
  />

  <!-- 错误详情弹窗 -->
  <VuiModalDialog
    :open="errorDetailVisible"
    aria-label="API 服务错误详情"
    aria-modal="true"
    width="560px"
    @update:open="val => errorDetailVisible = val"
  >
    <VuiModalHeader title="API 服务错误详情" />
    <VuiModalBody>
      <pre class="api-error-detail-pre">{{ state?.lastError }}</pre>
    </VuiModalBody>
    <VuiModalFooter
      :btns="[
        {
          key: 'copy',
          children: '复制错误',
          onClick: () => { void copyValue('error', state?.lastError || '', '错误详情'); },
        },
        { key: 'close', type: 'primary', children: '关闭', onClick: () => { errorDetailVisible = false; } },
      ]"
    />
  </VuiModalDialog>
</template>
