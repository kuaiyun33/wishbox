<script setup lang="ts">
import {
  VuiButton as Button,
  VuiModalBody,
  VuiModalDialog,
  VuiModalHeader,
  VuiSelect as Select,
  VuiSwitch as Switch,
  VuiTag as Tag,
} from "vueui";
import { Alert, Message } from "../shared/account-controls";
import { RotateCcw, Server, Terminal } from "@lucide/vue";
import { computed, ref, useId, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { confirmAction } from "../../components/app-dialog-state";
import {
  extractErrorMessage,
  formatCompactNumber,
  formatUsd,
  maskSecretKey,
  ROUTING_STRATEGY_OPTIONS,
} from "../codex-service/format";
import {
  apiServiceStatusLabel,
  formatQuotaPoolPercent,
  resolveApiServiceRuntimeStatus,
  type ApiServicePoolHealthSummary,
  type ApiServiceQuotaPoolSummary,
} from "./api-service-quota-pool";

const visible = defineModel<boolean>("visible", { default: false });

const props = defineProps<{
  quotaSummary: ApiServiceQuotaPoolSummary;
  healthSummary: ApiServicePoolHealthSummary;
}>();

const emit = defineEmits<{
  switched: [];
  openCli: [];
  openMembers: [];
}>();

const serviceStore = useCodexServiceStore();
const keyLabelId = useId();
const desktopActionLabelId = useId();
const selectedKeyId = ref("");
const savingRestartPreference = ref(false);
const busy = ref(false);
const restoring = ref(false);
const error = ref("");

const state = computed(() => serviceStore.state);
const col = computed(() => state.value?.collection ?? null);
const runtimeStatus = computed(() => resolveApiServiceRuntimeStatus(col.value, state.value));
const attached = computed(() => Boolean(state.value?.defaultProfile.attached));
const desktopRunning = computed(() => Boolean(state.value?.desktopCapsule.desktopRunning));
const desktopInstalled = computed(() => Boolean(state.value?.desktopCapsule.desktopInstalled));
const restartCodexOnTakeover = computed(() => col.value?.restartCodexOnTakeover ?? true);
const today = computed(() => state.value?.dailyStats.totals ?? null);

const enabledKeys = computed(() =>
  (col.value?.apiKeys ?? []).filter((item) => item.enabled),
);
const keyOptions = computed(() =>
  enabledKeys.value.map((item) => ({
    value: item.id,
    label: `${item.label} (${maskSecretKey(item.key, false)})`,
  })),
);

const activeStrategyLabel = computed(() =>
  ROUTING_STRATEGY_OPTIONS.find((item) => item.value === (col.value?.routingStrategy ?? "auto"))?.label
    ?? "智能均衡",
);

const speedLabel = computed(() => {
  const tier = col.value?.defaultSpeedTier ?? "standard";
  if (tier === "fast") return "快速（Fast）";
  if (tier === "ultrafast") return "极速（Ultrafast）";
  return "标准（Standard）";
});

watch(visible, (open) => {
  if (!open) return;
  error.value = "";
  if (!selectedKeyId.value || !enabledKeys.value.some((k) => k.id === selectedKeyId.value)) {
    selectedKeyId.value = enabledKeys.value[0]?.id ?? "";
  }
});

/** 记录当前开关选择，供下次打开接管弹窗时使用。 */
async function handleRestartPreferenceChange(enabled: boolean): Promise<void> {
  if (savingRestartPreference.value || busy.value || restoring.value) return;
  savingRestartPreference.value = true;
  try {
    await serviceStore.setRestartOnTakeover(enabled);
  } catch (cause) {
    Message.error(`保存 Codex 桌面端启动偏好失败：${extractErrorMessage(cause)}`);
  } finally {
    savingRestartPreference.value = false;
  }
}

async function handleActivate(): Promise<void> {
  if (busy.value || restoring.value || savingRestartPreference.value || !col.value) return;
  const startDesktop = restartCodexOnTakeover.value && desktopInstalled.value;
  const desktopAction = desktopRunning.value ? "重启" : "启动";
  busy.value = true;
  error.value = "";
  try {
    await serviceStore.applyCodexTakeover(selectedKeyId.value || null);
    Message.success(
      startDesktop
        ? `已切换到 API 服务，已请求${desktopAction} Codex 桌面端`
        : "已切换到 API 服务，本机 Codex 配置已生效",
    );
    emit("switched");
    visible.value = false;
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    busy.value = false;
  }
}

async function handleRestore(): Promise<void> {
  if (busy.value || restoring.value) return;
  const confirmed = await confirmAction({
    title: "恢复本机 Codex 原配置",
    content: "将还原接管前备份的 ~/.codex/config.toml 和 auth.json，退出 API 服务接管。是否继续？",
    okText: "恢复原配置",
  });
  if (!confirmed) return;
  restoring.value = true;
  error.value = "";
  try {
    await serviceStore.restoreCodexTakeover();
    Message.success("已恢复接管前的本机 Codex 配置");
    emit("switched");
    visible.value = false;
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    restoring.value = false;
  }
}
</script>

<template>
  <VuiModalDialog
    :open="visible"
    aria-label="切换到 API 服务"
    aria-modal="true"
    width="580px"
    @update:open="val => { if (!busy && !restoring) visible = val; }"
  >
    <VuiModalHeader :title="attached ? 'API 服务已接管本机 Codex' : '切换到 API 服务'" />
    <VuiModalBody>
      <div class="api-card-modal-stack">
        <div class="api-launch-hero">
          <div class="api-launch-hero__title">
            <Server :size="16" />
            <strong>Codex API 服务</strong>
            <Tag size="small" :color="runtimeStatus === 'running' ? 'green' : runtimeStatus === 'stopped' ? 'red' : 'neutral'">
              {{ apiServiceStatusLabel(runtimeStatus) }}
            </Tag>
            <Tag v-if="attached" size="small" color="green">当前使用中</Tag>
          </div>
          <code class="api-launch-hero__url">{{ state?.baseUrl || "http://127.0.0.1:1455/v1" }}</code>
        </div>

        <Alert v-if="error" type="error" closable>{{ error }}</Alert>
        <Alert v-if="healthSummary.total === 0" type="warning">
          <div class="api-inline-alert">
            <span>当前账号池尚未添加成员，切换后需要添加至少 1 个账号才能正常处理请求。</span>
            <Button size="small" variant="soft" tone="neutral" @click="visible = false; emit('openMembers')">
              去添加成员
            </Button>
          </div>
        </Alert>
        <Alert v-else-if="!col?.enabled" type="info">
          API 服务当前处于停用状态，确认切换时将自动启用服务并写入本机 <code>~/.codex</code> 配置（自动备份原配置）。
        </Alert>

        <div class="api-launch-facts">
          <div class="api-launch-fact">
            <span>可用账号</span>
            <strong>{{ healthSummary.available }} / {{ healthSummary.total }}</strong>
          </div>
          <div class="api-launch-fact">
            <span>调度策略</span>
            <strong>{{ activeStrategyLabel }}</strong>
          </div>
          <div class="api-launch-fact">
            <span>默认速度</span>
            <strong>{{ speedLabel }}</strong>
          </div>
          <div class="api-launch-fact">
            <span>今日请求</span>
            <strong>{{ formatCompactNumber(today?.requestCount ?? 0) }} · {{ formatUsd(today?.estimatedCostUsd ?? 0) }}</strong>
          </div>
        </div>

        <div v-if="quotaSummary.allWindows.length > 0" class="api-launch-quotas">
          <span class="api-launch-quotas__label">池聚合额度</span>
          <div class="api-launch-quotas__pills">
            <span v-for="win in quotaSummary.allWindows" :key="win.key" class="api-quota-member-pill">
              {{ win.label }} {{ formatQuotaPoolPercent(win.totalPercent) }}（均 {{ formatQuotaPoolPercent(win.averagePercent) }}）
            </span>
          </div>
        </div>

        <div class="api-launch-config">
          <div class="api-launch-field">
            <span :id="keyLabelId">接入客户端 Key</span>
            <Select
              v-model:value="selectedKeyId"
              :aria-labelledby="keyLabelId"
              :options="keyOptions"
              :disabled="!keyOptions.length || busy"
              placeholder="选择客户端 Key"
            />
          </div>

          <label v-if="desktopInstalled" class="api-launch-switch-row">
            <div>
              <strong :id="desktopActionLabelId">{{ desktopRunning ? "切换后重启 Codex 桌面端" : "切换后启动 Codex 桌面端" }}</strong>
              <small>附带本地调试通道启动，使新配置与底栏状态胶囊立即生效</small>
            </div>
            <Switch
              :aria-labelledby="desktopActionLabelId"
              :checked="restartCodexOnTakeover"
              :disabled="busy || restoring || savingRestartPreference"
              @update:checked="handleRestartPreferenceChange"
            />
          </label>
        </div>

        <div v-if="attached || state?.defaultProfile.hasBackup" class="api-launch-shortcuts">
          <Button
            size="small"
            variant="soft"
            tone="neutral"
            :loading="restoring"
            :disabled="busy"
            @click="handleRestore"
          >
            <template #icon-before><RotateCcw :size="13" /></template>
            恢复接管前原配置
          </Button>
        </div>
      </div>
    </VuiModalBody>
    <div class="vui-modal-footer api-launch-footer">
      <Button
        variant="soft"
        tone="neutral"
        :disabled="busy || restoring"
        @click="visible = false; emit('openCli')"
      >
        <template #icon-before><Terminal :size="14" /></template>
        改为 CLI 终端快速启动
      </Button>
      <div class="api-launch-footer__actions">
        <Button
          class="vui-modal-footer__button"
          :disabled="busy || restoring"
          @click="visible = false"
        >
          取消
        </Button>
        <Button
          class="vui-modal-footer__button"
          type="primary"
          :loading="busy"
          :disabled="restoring || savingRestartPreference || !enabledKeys.length"
          @click="void handleActivate()"
        >
          {{ attached ? "重新同步并应用" : (col?.enabled ? "切换到 API 服务" : "启用并切换到 API 服务") }}
        </Button>
      </div>
    </div>
  </VuiModalDialog>
</template>
