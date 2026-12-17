<script setup lang="ts">
import {
  VuiButton as Button,
  VuiEmpty as Empty,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInputNumber as InputNumber,
  VuiSelect as Select,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTextarea as Textarea,
  VuiTooltip as Tooltip,
} from "vueui";
import { Alert, Drawer, Message, Skeleton, SkeletonLine, Table, TableColumn } from "../shared/account-controls";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { BadgeDollarSign } from "@lucide/vue";
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { autoLoginPath, codexServicePath } from "../registry";
import { useAutoLoginStore } from "../../stores/autoLogin";
import { useCodexServiceStore } from "../../stores/codexService";
import type { AccountProfileView } from "../../types/accounts";
import type { AccountApiDetail, AccountSpeedTier } from "../../types/codexService";
import {
  describeAutoLoginButtonState,
  findActiveAutoLoginJob,
  findSavedAutoLogin,
} from "./auto-login-match";
import { profileNeedsReauthorization } from "./profile-format";
import ModelPricingDrawer from "../pricing/ModelPricingDrawer.vue";
import {
  computeAvgSpeed,
  computeCacheRate,
  computeSuccessRate,
  extractErrorMessage,
  formatCompactNumber,
  formatDateTimeMs,
  formatLatencyMs,
  formatPercent,
  formatSpeed,
  formatUsd,
  parseLinesList,
  protocolLabel,
  schedulerReasonLabel,
  SPEED_TIER_OPTIONS,
} from "../codex-service/format";
import "../codex-service/codex-service.less";

const props = defineProps<{ profile: AccountProfileView }>();
const emit = defineEmits<{ close: []; changed: [] }>();

const router = useRouter();
const serviceStore = useCodexServiceStore();
const autoLoginStore = useAutoLoginStore();

const loading = ref(false);
const saving = ref(false);
const reloginBusy = ref(false);
const error = ref("");
const detail = ref<AccountApiDetail | null>(null);
const pricingDrawerVisible = ref(false);

const savedAutoLogin = computed(() =>
  findSavedAutoLogin(
    {
      accountId: props.profile.id,
      email: props.profile.summary.email,
      isApiKey: Boolean(props.profile.apiConfig),
    },
    autoLoginStore.saved,
  ),
);
const needsReauth = computed(
  () =>
    !props.profile.apiConfig &&
    (profileNeedsReauthorization(props.profile) ||
      detail.value?.health?.schedulerReason === "unauthorized" ||
      detail.value?.health?.lastFailureStatus === 401),
);
const reloginButtonState = computed(() => {
  if (!savedAutoLogin.value) return null;
  const activeJob = findActiveAutoLoginJob(savedAutoLogin.value.email, autoLoginStore.state.jobs);
  return describeAutoLoginButtonState(activeJob, savedAutoLogin.value);
});

async function handleQuickRelogin(): Promise<void> {
  const saved = savedAutoLogin.value;
  if (!saved || !reloginButtonState.value) return;
  if (reloginButtonState.value.mode === "running" || reloginButtonState.value.mode === "pending") {
    emit("close");
    void router.push(autoLoginPath);
    return;
  }
  if (reloginBusy.value) return;
  reloginBusy.value = true;
  try {
    await autoLoginStore.reauth(saved.email);
    Message.info(`已发起后台重新登录：${saved.email}，完成后将自动恢复账号状态`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    reloginBusy.value = false;
  }
}

let unlistenPricing: UnlistenFn | null = null;
let disposed = false;

onMounted(async () => {
  try {
    const off = await listen("model-pricing://updated", () => {
      if (!disposed) void loadDetail();
    });
    if (disposed) off();
    else unlistenPricing = off;
  } catch {
    // 非桌面环境静默跳过
  }
});

onBeforeUnmount(() => {
  disposed = true;
  unlistenPricing?.();
});

const policyDraft = reactive({
  hourlyFloor: 0,
  weeklyFloor: 0,
  concurrencyLimit: 0,
  speedTier: "" as AccountSpeedTier | "",
  excludedModelsText: "",
  priority: 100,
  weight: 100,
  isPreferred: false,
  isBackup: false,
});

const visible = computed({
  get: () => true,
  set: (open: boolean) => {
    if (!open) emit("close");
  },
});

async function loadDetail(): Promise<void> {
  loading.value = true;
  error.value = "";
  try {
    const data = await serviceStore.getAccountApiDetail(props.profile.id);
    detail.value = data;
    policyDraft.hourlyFloor = data.quotaFloors?.hourlyPercent ?? 0;
    policyDraft.weeklyFloor = data.quotaFloors?.weeklyPercent ?? 0;
    policyDraft.concurrencyLimit = data.concurrencyLimit ?? 0;
    policyDraft.speedTier = data.speedTier ?? "";
    policyDraft.excludedModelsText = (data.excludedModels ?? []).join("\n");
    policyDraft.priority = data.customRule?.priority ?? 100;
    policyDraft.weight = data.customRule?.weight ?? 100;
    policyDraft.isPreferred = data.customRule?.isPreferred ?? false;
    policyDraft.isBackup = data.customRule?.isBackup ?? false;
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    loading.value = false;
  }
}

watch(() => props.profile.id, () => { void loadDetail(); }, { immediate: true });

async function savePolicy(): Promise<void> {
  saving.value = true;
  try {
    await serviceStore.updateMemberPolicy({
      accountId: props.profile.id,
      quotaFloors: {
        hourlyPercent: policyDraft.hourlyFloor > 0 ? Math.round(policyDraft.hourlyFloor) : null,
        weeklyPercent: policyDraft.weeklyFloor > 0 ? Math.round(policyDraft.weeklyFloor) : null,
      },
      concurrencyLimit: Math.max(0, Math.round(policyDraft.concurrencyLimit)),
      speedTier: policyDraft.speedTier || null,
      excludedModels: parseLinesList(policyDraft.excludedModelsText),
      customRule: {
        accountId: props.profile.id,
        priority: Math.round(policyDraft.priority),
        weight: Math.max(1, Math.round(policyDraft.weight)),
        isPreferred: policyDraft.isPreferred,
        isBackup: policyDraft.isBackup,
      },
    });
    await loadDetail();
    emit("changed");
    Message.success("该账号的 API 调度策略已保存");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}

async function togglePaused(): Promise<void> {
  if (!detail.value) return;
  saving.value = true;
  try {
    await serviceStore.toggleMemberPaused(props.profile.id, !detail.value.paused);
    await loadDetail();
    emit("changed");
    Message.success(detail.value?.paused ? "已暂停该账号的 API 调度" : "已恢复该账号的 API 调度");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}

async function recoverAccount(): Promise<void> {
  saving.value = true;
  try {
    await serviceStore.recoverAccounts([props.profile.id]);
    await loadDetail();
    Message.success("已清除冷却并恢复可用状态");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}

async function removeFromPool(): Promise<void> {
  saving.value = true;
  try {
    await serviceStore.removeMember(props.profile.id);
    emit("changed");
    emit("close");
    Message.success(`已将「${props.profile.alias}」移出 API 账号池`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}

function goToCodexService(): void {
  serviceStore.focusAccountId = props.profile.id;
  serviceStore.activeTab = "accounts";
  emit("close");
  void router.push(codexServicePath);
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    :title="`API 详情 · ${profile.alias}`"
    :width="'min(680px, 100vw)'"
    :mask-closable="true"
    unmount-on-close
  >
    <Alert v-if="error" type="error">{{ error }}</Alert>
    <Skeleton v-else-if="loading && !detail" animation>
      <SkeletonLine :rows="8" />
    </Skeleton>

    <div v-else-if="detail" class="account-detail-stack">
      <!-- API 服务池状态摘要 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>Codex 服务池状态</h3>
          <div class="account-detail-tags">
            <Tag size="small" :color="detail.serviceRunning ? 'green' : 'neutral'">
              {{ detail.serviceRunning ? "网关运行中" : "网关未启动" }}
            </Tag>
            <Tag
              size="small"
              :color="!detail.inPool ? 'neutral' : detail.paused ? 'orange' : detail.health?.available ? 'green' : 'red'"
            >
              {{
                !detail.inPool
                  ? "未加入 API 池"
                  : detail.paused
                    ? "已暂停调度"
                    : detail.health?.available
                      ? "API 可调度"
                      : schedulerReasonLabel(detail.health?.schedulerReason)
              }}
            </Tag>
          </div>
        </div>

        <div class="account-detail-kv">
          <div><span>本地服务地址</span><code>{{ detail.serviceBaseUrl }}</code></div>
          <div><span>活跃连接 / 连续失败</span><strong>{{ detail.health?.activeConnections ?? 0 }} / {{ detail.health?.consecutiveFailures ?? 0 }}</strong></div>
          <div><span>关联命名账号池</span><span>{{ detail.namedPoolLabels.length ? detail.namedPoolLabels.join("、") : "仅全局默认池" }}</span></div>
          <div><span>授权客户端 Key</span><span>{{ detail.scopedApiKeyLabels.length ? detail.scopedApiKeyLabels.join("、") : "无" }}</span></div>
          <div v-if="detail.health?.lastFailureMessage">
            <span>最近失败原因</span>
            <span style="color: var(--app-danger);">{{ detail.health.lastFailureMessage }}</span>
          </div>
        </div>
      </section>

      <!-- API 调用统计 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>API 调用统计（今日 / 累计）</h3>
          <div class="account-detail-tags">
            <Button size="small" variant="text" tone="neutral" @click="pricingDrawerVisible = true">
              <template #icon-before><BadgeDollarSign :size="13" /></template>
              模型单价
            </Button>
            <Button size="small" variant="text" tone="neutral" icon-before="v-refresh-cw" :loading="loading" @click="loadDetail">
              刷新
            </Button>
          </div>
        </div>

        <div class="account-detail-stats">
          <div class="account-detail-stat">
            <span>请求次数</span>
            <strong>{{ detail.statsToday.requestCount }} / {{ detail.statsAll.requestCount }}</strong>
            <small>累计成功率 {{ formatPercent(computeSuccessRate(detail.statsAll), 1) }}</small>
          </div>
          <div class="account-detail-stat">
            <span>总 Token</span>
            <strong>{{ formatCompactNumber(detail.statsToday.totalTokens) }} / {{ formatCompactNumber(detail.statsAll.totalTokens) }}</strong>
            <small>累计缓存 {{ formatCompactNumber(detail.statsAll.cachedTokens) }}</small>
          </div>
          <div class="account-detail-stat">
            <span>缓存命中 / 速率</span>
            <strong>{{ formatPercent(computeCacheRate(detail.statsAll), 1) }}</strong>
            <small>{{ formatSpeed(computeAvgSpeed(detail.statsAll)) }}</small>
          </div>
          <div class="account-detail-stat">
            <span>估算费用</span>
            <strong>{{ formatUsd(detail.statsToday.estimatedCostUsd) }}</strong>
            <small>累计 {{ formatUsd(detail.statsAll.estimatedCostUsd) }}</small>
          </div>
        </div>
      </section>

      <!-- 账号级 API 调度策略 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>该账号的 API 调度策略</h3>
          <Button size="small" type="primary" :loading="saving" @click="savePolicy">保存策略</Button>
        </div>

        <Form layout="vertical" :model="policyDraft">
          <div class="accounts-form-grid">
            <FormItem label="5小时额度保留下限（%，0 关闭）">
              <InputNumber v-model:value="policyDraft.hourlyFloor" :min="0" :max="99" />
            </FormItem>
            <FormItem label="周额度保留下限（%，0 关闭）">
              <InputNumber v-model:value="policyDraft.weeklyFloor" :min="0" :max="99" />
            </FormItem>
            <FormItem label="单账号并发上限（0 跟随全局）">
              <InputNumber v-model:value="policyDraft.concurrencyLimit" :min="0" :max="64" />
            </FormItem>
            <FormItem label="速度档位">
              <Select v-model:value="policyDraft.speedTier" :options="SPEED_TIER_OPTIONS" />
            </FormItem>
            <FormItem label="自定义优先级">
              <InputNumber v-model:value="policyDraft.priority" :min="1" :max="1000" />
            </FormItem>
            <FormItem label="自定义权重">
              <InputNumber v-model:value="policyDraft.weight" :min="1" :max="1000" />
            </FormItem>
          </div>
          <div class="account-detail-tags" style="margin-bottom: 10px;">
            <label class="account-detail-switch"><span>设为首选账号</span><Switch v-model:checked="policyDraft.isPreferred" /></label>
            <label class="account-detail-switch"><span>设为备用账号</span><Switch v-model:checked="policyDraft.isBackup" /></label>
          </div>
          <FormItem label="该账号禁用模型（每行一个，支持 * 通配）">
            <Textarea v-model:value="policyDraft.excludedModelsText" :rows="2" placeholder="留空表示允许全部模型" />
          </FormItem>
        </Form>
      </section>

      <!-- 最近 API 请求日志 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>最近 API 请求记录</h3>
        </div>
        <Empty v-if="!detail.recentLogs.length" description="该账号尚未承接 Codex 服务请求" />
        <Table v-else :data="detail.recentLogs" :pagination="false">
          <TableColumn title="时间" data-index="timestamp" :width="112">
            <template #cell="{ record }">
              <span class="cs-cell-nowrap cs-cell-time">{{ formatDateTimeMs(Number(record.timestamp)) }}</span>
            </template>
          </TableColumn>
          <TableColumn title="模型 / 协议" data-index="requestedModel" :width="165">
            <template #cell="{ record }">
              <div class="cs-cell-stack">
                <strong class="cs-cell-ellipsis cs-cell-mono" :title="String(record.requestedModel)">{{ record.requestedModel }}</strong>
                <span class="cs-proto-pill" style="width: fit-content;">{{ protocolLabel(String(record.clientProtocol)) }}</span>
              </div>
            </template>
          </TableColumn>
          <TableColumn title="Token / 耗时" data-index="totalTokens" :width="136">
            <template #cell="{ record }">
              <span class="cs-cell-nowrap cs-cell-time">
                <strong>{{ formatCompactNumber(Number(record.totalTokens)) }}</strong> · {{ formatLatencyMs(Number(record.latencyMs)) }}
              </span>
            </template>
          </TableColumn>
          <TableColumn title="结果" data-index="success" :width="84">
            <template #cell="{ record }">
              <Tag class="cs-cell-nowrap" size="small" :color="record.success ? 'green' : 'red'">
                {{ record.success ? "成功" : "失败" }}
              </Tag>
            </template>
          </TableColumn>
        </Table>
      </section>
    </div>

    <template #footer>
      <Tooltip v-if="needsReauth && reloginButtonState" :content="reloginButtonState.tooltip">
        <Button
          type="primary"
          :icon-before="reloginButtonState.mode === 'idle' ? 'v-key-round' : undefined"
          :loading="reloginBusy || reloginButtonState.mode === 'running'"
          @click="handleQuickRelogin"
        >
          {{ reloginButtonState.label }}
        </Button>
      </Tooltip>
      <Button :type="needsReauth && reloginButtonState ? undefined : 'primary'" @click="goToCodexService">前往 Codex 服务页</Button>
      <Button v-if="detail?.inPool" :loading="saving" @click="togglePaused">
        {{ detail.paused ? "恢复 API 调度" : "暂停 API 调度" }}
      </Button>
      <Button
        v-if="
          (detail?.health?.consecutiveFailures ?? 0) > 0 ||
          detail?.health?.schedulerReason === 'cooling' ||
          detail?.health?.schedulerReason === 'account_cooling'
        "
        :loading="saving"
        @click="recoverAccount"
      >
        清除冷却
      </Button>
      <Button v-if="detail?.inPool" type="danger" :loading="saving" @click="removeFromPool">
        移出 API 池
      </Button>
      <Button @click="emit('close')">关闭</Button>
    </template>
  </Drawer>
  <ModelPricingDrawer v-model:visible="pricingDrawerVisible" show-reprice-codex />
</template>
