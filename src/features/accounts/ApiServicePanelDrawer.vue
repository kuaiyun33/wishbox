<script setup lang="ts">
import {
  VuiButton as Button,
  VuiInputNumber as InputNumber,
  VuiSelect as Select,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
} from "vueui";
import { Alert, Drawer, Message } from "../shared/account-controls";
import {
  Check,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  Plug,
  Power,
  RefreshCw,
  ShieldCheck,
  Trash2,
  Users,
  Wrench,
} from "@lucide/vue";
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { confirmAction } from "../../components/app-dialog-state";
import type { AccessScope, AccountSpeedTier, RoutingStrategy } from "../../types/codexService";
import CodexServiceConnectModal from "../codex-service/CodexServiceConnectModal.vue";
import CodexServiceTestDrawer from "../codex-service/CodexServiceTestDrawer.vue";
import {
  computeAvgSpeed,
  computeCacheRate,
  computeSuccessRate,
  extractErrorMessage,
  formatCompactNumber,
  formatPercent,
  formatSpeed,
  formatUsd,
  maskSecretKey,
  ROUTING_STRATEGY_OPTIONS,
} from "../codex-service/format";
import {
  apiServiceStatusLabel,
  resolveApiServiceBaseUrl,
  resolveApiServiceRuntimeStatus,
  type ApiServiceAddressKind,
} from "./api-service-quota-pool";

const visible = defineModel<boolean>("visible", { default: false });

const props = defineProps<{
  addressKind: ApiServiceAddressKind;
}>();

const emit = defineEmits<{
  "update:addressKind": [value: ApiServiceAddressKind];
  openFullPage: [];
  openMembers: [];
  openPortRecovery: [];
}>();

const serviceStore = useCodexServiceStore();
const keyVisible = ref(false);
const busy = ref(false);
const copiedField = ref<"url" | "key" | null>(null);
const portDraft = ref(1455);
const transientCooldownSecsDraft = ref(30);
const connectModalVisible = ref(false);
const testDrawerVisible = ref(false);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

const state = computed(() => serviceStore.state);
const col = computed(() => state.value?.collection ?? null);
const runtimeStatus = computed(() => resolveApiServiceRuntimeStatus(col.value, state.value));
const today = computed(() => state.value?.dailyStats.totals ?? null);

const effectiveAddressKind = computed<ApiServiceAddressKind>(() =>
  props.addressKind === "lan" && state.value?.lanBaseUrl ? "lan" : "local",
);
const activeBaseUrl = computed(() =>
  resolveApiServiceBaseUrl(state.value, effectiveAddressKind.value),
);

const scopeOptions = [
  { value: "localhost", label: "仅本机（127.0.0.1）" },
  { value: "lan", label: "本机 + 局域网（0.0.0.0）" },
];

const speedOptions: Array<{ value: AccountSpeedTier; label: string }> = [
  { value: "standard", label: "标准（Standard）" },
  { value: "fast", label: "快速（Fast）" },
  { value: "ultrafast", label: "极速（Ultrafast）" },
];

const strategyOptions = ROUTING_STRATEGY_OPTIONS.map((item) => ({
  value: item.value,
  label: item.label,
}));

watch(
  [visible, () => col.value?.port, () => col.value?.transientCooldownMs],
  ([open, port, cooldownMs]) => {
    if (open && port) {
      portDraft.value = port;
    }
    if (open && cooldownMs != null) {
      transientCooldownSecsDraft.value = Math.round(cooldownMs / 1000);
    }
  },
  { immediate: true },
);

async function copyField(field: "url" | "key", value: string, label: string): Promise<void> {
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
    Message.error("复制失败");
  }
}

async function runAction(action: () => Promise<unknown>, successText: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await action();
    Message.success(successText);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleToggleEnabled(): Promise<void> {
  if (!col.value) return;
  const next = !col.value.enabled;
  await runAction(
    () => serviceStore.toggleEnabled(next),
    next ? "API 服务已启动" : "API 服务已停用",
  );
}

async function handleRestart(): Promise<void> {
  await runAction(() => serviceStore.restart(), "API 服务网关已重启");
}

async function handleSavePort(): Promise<void> {
  const port = Math.round(portDraft.value);
  if (!Number.isFinite(port) || port < 1024 || port > 65535) {
    Message.warning("端口范围需在 1024 至 65535 之间");
    return;
  }
  await runAction(() => serviceStore.updatePort(port), `服务端口已更新为 ${port}`);
}

async function handleChangeScope(nextScope: unknown): Promise<void> {
  if (!col.value) return;
  const scope: AccessScope = String(nextScope ?? "") === "lan" ? "lan" : "localhost";
  await runAction(
    () =>
      serviceStore.updateNetwork({
        accessScope: scope,
        clientBaseUrlHost: col.value!.clientBaseUrlHost,
        upstreamProxyUrl: col.value!.upstreamProxyUrl,
      }),
    scope === "lan" ? "监听范围已切换为本机 + 局域网" : "监听范围已切换为仅本机",
  );
}

async function handleChangeStrategy(nextStrategy: unknown): Promise<void> {
  if (!col.value) return;
  const strategy = String(nextStrategy ?? "auto") as RoutingStrategy;
  await runAction(
    () =>
      serviceStore.updateRouting({
        routingStrategy: strategy,
        sessionAffinity: col.value!.sessionAffinity,
        sessionAffinityTtlMs: col.value!.sessionAffinityTtlMs,
        maxRetryCredentials: col.value!.maxRetryCredentials,
        maxRetryIntervalMs: col.value!.maxRetryIntervalMs,
        disableCooling: col.value!.disableCooling,
        transientCooldownMs: col.value!.transientCooldownMs ?? 30_000,
        restrictFreeAccounts: col.value!.restrictFreeAccounts,
        immediateSseResponse: col.value!.immediateSseResponse,
        maxConcurrentImageRequests: col.value!.maxConcurrentImageRequests,
        maxAccountConcurrency: col.value!.maxAccountConcurrency,
        accountConcurrencyWaitMs: col.value!.accountConcurrencyWaitMs,
        debugLogs: col.value!.debugLogs,
        requestPayloadLogging: col.value!.requestPayloadLogging,
        logRetentionDays: col.value!.logRetentionDays,
      }),
    "API 服务调度策略已更新",
  );
}

async function handleSaveTransientCooldown(): Promise<void> {
  if (!col.value) return;
  const secs = Math.round(transientCooldownSecsDraft.value);
  if (!Number.isFinite(secs) || secs < 0 || secs > 3600) {
    Message.warning("过载冷却上限需在 0 至 3600 秒之间");
    return;
  }
  await runAction(
    () => serviceStore.updateTransientCooldown(secs * 1000),
    secs === 0 ? "已关闭上游过载/瞬时故障冷却" : `过载冷却上限已更新为 ${secs} 秒`,
  );
}

async function handleChangeSpeed(nextSpeed: unknown): Promise<void> {
  const tier = (String(nextSpeed ?? "") || "standard") as AccountSpeedTier;
  await runAction(() => serviceStore.updateDefaultSpeed(tier), "默认速度档位已更新");
}

async function handleToggleCapsule(next: boolean): Promise<void> {
  await runAction(
    () => serviceStore.setDesktopCapsule(next),
    next ? "已开启 Codex 桌面端底栏状态胶囊" : "已关闭并隐藏桌面端底栏状态胶囊",
  );
}

async function handleRotateKey(): Promise<void> {
  const primaryId = col.value?.apiKeys[0]?.id;
  if (!primaryId) return;
  const confirmed = await confirmAction({
    title: "重置主 API 密钥",
    content: "重置后当前主密钥将立即失效，正在使用旧密钥的客户端需要更新配置。确认继续吗？",
    okText: "重置密钥",
    danger: true,
  });
  if (!confirmed) return;
  await runAction(() => serviceStore.rotateApiKey(primaryId), "API 服务主密钥已重置");
}

onBeforeUnmount(() => {
  if (copiedTimer) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
});

async function handleClearStats(): Promise<void> {
  const confirmed = await confirmAction({
    title: "清空服务调用统计与日志",
    content: "将清空所有请求日志与今日/历史用量统计记录，不影响账号与密钥配置。是否继续？",
    okText: "清空统计",
    danger: true,
  });
  if (!confirmed) return;
  await runAction(() => serviceStore.clearStats(), "API 服务统计已清空");
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="API 服务快捷面板"
    :width="'min(580px, 100vw)'"
    unmount-on-close
  >
    <div class="api-card-modal-stack">
      <!-- 状态与连接卡片 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <div class="api-panel-status-head">
            <h3>连接与运行状态</h3>
            <Tag size="small" :color="runtimeStatus === 'running' ? 'green' : runtimeStatus === 'stopped' ? 'red' : 'neutral'">
              {{ apiServiceStatusLabel(runtimeStatus) }}
            </Tag>
            <Tag v-if="state?.defaultProfile.attached" size="small" color="green">已接管 Codex</Tag>
          </div>
          <div class="api-panel-head-actions">
            <Button size="small" variant="soft" tone="neutral" :disabled="busy || !col" @click="handleRestart">
              <template #icon-before><RefreshCw :size="12" /></template>
              重启
            </Button>
            <Button
              size="small"
              :type="col?.enabled ? 'danger' : 'primary'"
              :loading="busy"
              :disabled="!col"
              @click="handleToggleEnabled"
            >
              <template #icon-before><Power :size="12" /></template>
              {{ col?.enabled ? "停用服务" : "启用服务" }}
            </Button>
          </div>
        </div>

        <Alert v-if="state?.lastError" type="warning">
          <div class="api-inline-alert">
            <span>{{ state.lastError }}</span>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openPortRecovery')">
              <template #icon-before><Wrench :size="12" /></template>
              端口恢复
            </Button>
          </div>
        </Alert>

        <div class="api-panel-conn-rows">
          <div class="api-panel-conn-row">
            <span class="api-panel-conn-row__label">地址</span>
            <div v-if="state?.lanBaseUrl" class="api-panel-addr-toggle">
              <button
                type="button"
                class="api-panel-addr-btn"
                :class="{ 'is-active': effectiveAddressKind === 'local' }"
                @click="emit('update:addressKind', 'local')"
              >
                本机
              </button>
              <button
                type="button"
                class="api-panel-addr-btn"
                :class="{ 'is-active': effectiveAddressKind === 'lan' }"
                @click="emit('update:addressKind', 'lan')"
              >
                局域网
              </button>
            </div>
            <code class="api-panel-conn-row__code" :title="activeBaseUrl">{{ activeBaseUrl }}</code>
            <Tooltip content="复制 Base URL">
              <Button size="small" variant="text" tone="neutral" aria-label="复制地址" @click="copyField('url', activeBaseUrl, 'Base URL')">
                <Check v-if="copiedField === 'url'" :size="13" />
                <Copy v-else :size="13" />
              </Button>
            </Tooltip>
          </div>

          <div class="api-panel-conn-row">
            <span class="api-panel-conn-row__label">密钥</span>
            <code class="api-panel-conn-row__code" :title="keyVisible ? col?.apiKey : undefined">
              {{ maskSecretKey(col?.apiKey || "", keyVisible) }}
            </code>
            <div class="api-panel-conn-row__actions">
              <Tooltip :content="keyVisible ? '隐藏密钥' : '显示密钥'">
                <Button size="small" variant="text" tone="neutral" aria-label="切换密钥可见性" @click="keyVisible = !keyVisible">
                  <EyeOff v-if="keyVisible" :size="13" />
                  <Eye v-else :size="13" />
                </Button>
              </Tooltip>
              <Tooltip content="复制主密钥">
                <Button size="small" variant="text" tone="neutral" aria-label="复制主密钥" @click="copyField('key', col?.apiKey || '', '主密钥')">
                  <Check v-if="copiedField === 'key'" :size="13" />
                  <Copy v-else :size="13" />
                </Button>
              </Tooltip>
              <Tooltip content="重置主密钥">
                <Button size="small" variant="text" tone="neutral" aria-label="重置主密钥" :disabled="busy" @click="handleRotateKey">
                  <RefreshCw :size="13" />
                </Button>
              </Tooltip>
            </div>
          </div>
        </div>
      </section>

      <!-- 今日统计概览 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>今日服务统计</h3>
          <Button size="small" variant="text" tone="neutral" :disabled="busy" @click="handleClearStats">
            <template #icon-before><Trash2 :size="12" /></template>
            清空统计
          </Button>
        </div>
        <div class="account-detail-stats">
          <div class="account-detail-stat">
            <span>今日请求</span>
            <strong>{{ formatCompactNumber(today?.requestCount ?? 0) }}</strong>
            <small>成功率 {{ formatPercent(computeSuccessRate(today), 0) }}</small>
          </div>
          <div class="account-detail-stat">
            <span>总 Token</span>
            <strong>{{ formatCompactNumber(today?.totalTokens ?? 0) }}</strong>
            <small>缓存命中 {{ formatPercent(computeCacheRate(today), 1) }}</small>
          </div>
          <div class="account-detail-stat">
            <span>估算价值</span>
            <strong>{{ formatUsd(today?.estimatedCostUsd ?? 0) }}</strong>
            <small>活跃连接 {{ state?.activeConnections ?? 0 }}</small>
          </div>
          <div class="account-detail-stat">
            <span>平均输出速率</span>
            <strong>{{ formatSpeed(computeAvgSpeed(today)) }}</strong>
            <small>成员 {{ state?.quotaOverview.availableAccounts ?? 0 }}/{{ state?.quotaOverview.totalAccounts ?? 0 }} 可用</small>
          </div>
        </div>
      </section>

      <!-- 快捷配置 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>快捷设置</h3>
        </div>
        <div class="api-panel-settings-grid">
          <div class="api-panel-setting-row">
            <span>服务端口</span>
            <div class="api-panel-port-inline">
              <InputNumber v-model:value="portDraft" :min="1024" :max="65535" :disabled="busy" />
              <Button size="small" variant="soft" tone="neutral" :disabled="busy || portDraft === col?.port" @click="handleSavePort">
                保存端口
              </Button>
            </div>
          </div>

          <div class="api-panel-setting-row">
            <span>监听范围</span>
            <Select
              :value="col?.accessScope ?? 'localhost'"
              :options="scopeOptions"
              :disabled="busy || !col"
              @update:value="handleChangeScope"
            />
          </div>

          <div class="api-panel-setting-row">
            <span>调度策略</span>
            <Select
              :value="col?.routingStrategy ?? 'auto'"
              :options="strategyOptions"
              :disabled="busy || !col"
              @update:value="handleChangeStrategy"
            />
          </div>

          <div class="api-panel-setting-row">
            <Tooltip content="针对上游服务端过载/5xx 等非账号故障的最长冷却时长（默认 30 秒，0 表示不冷却）">
              <span>过载冷却上限（秒）</span>
            </Tooltip>
            <div class="api-panel-port-inline">
              <InputNumber
                v-model:value="transientCooldownSecsDraft"
                :min="0"
                :max="3600"
                :step="5"
                :disabled="busy || !col || col.disableCooling"
              />
              <Button
                size="small"
                variant="soft"
                tone="neutral"
                :disabled="busy || !col || col.disableCooling || transientCooldownSecsDraft === Math.round((col.transientCooldownMs ?? 30_000) / 1000)"
                @click="handleSaveTransientCooldown"
              >
                保存
              </Button>
            </div>
          </div>

          <div class="api-panel-setting-row">
            <span>默认速度</span>
            <Select
              :value="col?.defaultSpeedTier ?? 'standard'"
              :options="speedOptions"
              :disabled="busy || !col"
              @update:value="handleChangeSpeed"
            />
          </div>

          <div class="api-panel-setting-row">
            <span>Codex 桌面端底栏胶囊</span>
            <Switch
              :checked="Boolean(col?.desktopCapsuleEnabled)"
              :disabled="busy || !col"
              @change="handleToggleCapsule"
            />
          </div>
        </div>
      </section>

      <!-- 快捷工具按钮 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>工具与诊断</h3>
        </div>
        <div class="api-panel-tool-actions">
          <Button size="small" variant="soft" tone="neutral" @click="testDrawerVisible = true">
            <template #icon-before><ShieldCheck :size="13" /></template>
            在线测试连通性
          </Button>
          <Button size="small" variant="soft" tone="neutral" @click="connectModalVisible = true">
            <template #icon-before><Plug :size="13" /></template>
            多协议接入指南
          </Button>
          <Button size="small" variant="soft" tone="neutral" @click="visible = false; emit('openMembers')">
            <template #icon-before><Users :size="13" /></template>
            管理账号池成员
          </Button>
          <Button size="small" variant="soft" tone="neutral" @click="emit('openPortRecovery')">
            <template #icon-before><Wrench :size="13" /></template>
            端口冲突恢复
          </Button>
        </div>
      </section>
    </div>

    <template #footer>
      <Button type="primary" @click="visible = false; emit('openFullPage')">
        <template #icon-before><ExternalLink :size="13" /></template>
        进入完整 Codex 服务页
      </Button>
      <Button @click="visible = false">关闭</Button>
    </template>
  </Drawer>

  <CodexServiceConnectModal v-model:visible="connectModalVisible" />
  <CodexServiceTestDrawer v-model:visible="testDrawerVisible" />
</template>
