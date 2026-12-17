<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInputNumber as InputNumber,
  VuiSelect as Select,
  VuiSwitch as Switch,
} from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { computed, reactive, ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import type { RoutingStrategy } from "../../types/codexService";
import { extractErrorMessage, ROUTING_STRATEGY_OPTIONS } from "./format";

const visible = defineModel<boolean>("visible", { default: false });

const serviceStore = useCodexServiceStore();
const busy = ref(false);

const routingDraft = reactive({
  routingStrategy: "auto" as RoutingStrategy,
  sessionAffinity: true,
  sessionAffinityTtlSecs: 3600,
  sessionIdentityMapping: true,
  maxRetryCredentials: 0,
  maxRetryIntervalMs: 500,
  disableCooling: false,
  transientCooldownSecs: 30,
  restrictFreeAccounts: false,
  immediateSseResponse: false,
  maxConcurrentImageRequests: 1,
  maxAccountConcurrency: 0,
  accountConcurrencyWaitSecs: 0,
  debugLogs: false,
  requestPayloadLogging: false,
  logRetentionDays: 30,
});

const strategyOptions = ROUTING_STRATEGY_OPTIONS.map((item) => ({
  value: item.value,
  label: item.label,
}));

const activeStrategyDesc = computed(
  () => ROUTING_STRATEGY_OPTIONS.find((item) => item.value === routingDraft.routingStrategy)?.desc || "",
);

watch(visible, (open) => {
  const next = serviceStore.state?.collection;
  if (!open || !next) return;
  routingDraft.routingStrategy = next.routingStrategy;
  routingDraft.sessionAffinity = next.sessionAffinity;
  routingDraft.sessionAffinityTtlSecs = Math.round((next.sessionAffinityTtlMs || 3_600_000) / 1000);
  routingDraft.sessionIdentityMapping = next.sessionIdentityMapping ?? true;
  routingDraft.maxRetryCredentials = next.maxRetryCredentials;
  routingDraft.maxRetryIntervalMs = next.maxRetryIntervalMs;
  routingDraft.disableCooling = next.disableCooling;
  routingDraft.transientCooldownSecs = Math.round((next.transientCooldownMs ?? 30_000) / 1000);
  routingDraft.restrictFreeAccounts = next.restrictFreeAccounts;
  routingDraft.immediateSseResponse = next.immediateSseResponse;
  routingDraft.maxConcurrentImageRequests = next.maxConcurrentImageRequests;
  routingDraft.maxAccountConcurrency = next.maxAccountConcurrency;
  routingDraft.accountConcurrencyWaitSecs = Math.round((next.accountConcurrencyWaitMs || 0) / 1000);
  routingDraft.debugLogs = next.debugLogs;
  routingDraft.requestPayloadLogging = next.requestPayloadLogging;
  routingDraft.logRetentionDays = next.logRetentionDays;
});

async function saveRoutingOptions(): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.updateRouting({
      routingStrategy: routingDraft.routingStrategy,
      sessionAffinity: routingDraft.sessionAffinity,
      sessionAffinityTtlMs: Math.max(60, Math.round(routingDraft.sessionAffinityTtlSecs)) * 1000,
      sessionIdentityMapping: routingDraft.sessionIdentityMapping,
      maxRetryCredentials: Math.max(0, Math.round(routingDraft.maxRetryCredentials)),
      maxRetryIntervalMs: Math.max(0, Math.round(routingDraft.maxRetryIntervalMs)),
      disableCooling: routingDraft.disableCooling,
      transientCooldownMs: Math.max(0, Math.min(3600, Math.round(routingDraft.transientCooldownSecs))) * 1000,
      restrictFreeAccounts: routingDraft.restrictFreeAccounts,
      immediateSseResponse: routingDraft.immediateSseResponse,
      maxConcurrentImageRequests: Math.max(1, Math.round(routingDraft.maxConcurrentImageRequests)),
      maxAccountConcurrency: Math.max(0, Math.round(routingDraft.maxAccountConcurrency)),
      accountConcurrencyWaitMs: Math.max(0, Math.round(routingDraft.accountConcurrencyWaitSecs)) * 1000,
      debugLogs: routingDraft.debugLogs,
      requestPayloadLogging: routingDraft.requestPayloadLogging,
      logRetentionDays: Math.max(1, Math.round(routingDraft.logRetentionDays)),
    });
    visible.value = false;
    Message.success("调度策略与运行选项已保存");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="调度策略与高级运行选项"
    :width="'min(560px, 100vw)'"
    :mask-closable="false"
    unmount-on-close
  >
    <Form layout="vertical" :model="routingDraft">
      <FormItem label="核心调度策略">
        <Select v-model:value="routingDraft.routingStrategy" :options="strategyOptions" />
        <template #extra>{{ activeStrategyDesc }}</template>
      </FormItem>

      <div class="cs-form-grid-two">
        <FormItem label="会话亲和过期时间（秒）">
          <InputNumber v-model:value="routingDraft.sessionAffinityTtlSecs" :min="60" :max="86400" />
        </FormItem>
        <FormItem label="失败切换重试账号数（0 为遍历全池）">
          <InputNumber v-model:value="routingDraft.maxRetryCredentials" :min="0" :max="64" />
        </FormItem>
        <FormItem label="重试等待间隔（ms）">
          <InputNumber v-model:value="routingDraft.maxRetryIntervalMs" :min="0" :max="30000" :step="100" />
        </FormItem>
        <FormItem label="单账号最大并发数（0 为不限）">
          <InputNumber v-model:value="routingDraft.maxAccountConcurrency" :min="0" :max="64" />
        </FormItem>
        <FormItem label="单账号图片并发上限">
          <InputNumber v-model:value="routingDraft.maxConcurrentImageRequests" :min="1" :max="16" />
        </FormItem>
        <FormItem label="请求日志保留天数">
          <InputNumber v-model:value="routingDraft.logRetentionDays" :min="1" :max="365" />
        </FormItem>
      </div>

      <FormItem label="上游过载/瞬时故障冷却上限（秒，0 为不冷却）">
        <InputNumber
          v-model:value="routingDraft.transientCooldownSecs"
          :min="0"
          :max="3600"
          :step="5"
          :disabled="routingDraft.disableCooling"
        />
        <template #extra>
          针对服务端过载（如 overloaded / 5xx / 瞬时限流）等非账号故障的最长冷却时长，默认 30 秒；调低或设为 0 时会立即生效，不影响额度耗尽与 401 鉴权冷却。
        </template>
      </FormItem>

      <div class="cs-switch-list">
        <label class="cs-switch-row">
          <div>
            <strong>会话亲和</strong>
            <small>同会话连续请求优先复用同一账号以提升缓存命中率</small>
          </div>
          <Switch v-model:checked="routingDraft.sessionAffinity" />
        </label>
        <label class="cs-switch-row">
          <div>
            <strong>账号级会话身份隔离</strong>
            <small>为每个账号独立映射会话、线程、缓存键与安装 ID，避免跨号共享标识触发过载与缓存冲突</small>
          </div>
          <Switch v-model:checked="routingDraft.sessionIdentityMapping" />
        </label>
        <label class="cs-switch-row">
          <div>
            <strong>限制 Free 账号</strong>
            <small>跳过 Free 套餐账号，仅调度付费与自定义源账号</small>
          </div>
          <Switch v-model:checked="routingDraft.restrictFreeAccounts" />
        </label>
        <label class="cs-switch-row">
          <div>
            <strong>禁用自动冷却</strong>
            <small>关闭 429/5xx 失败后的自动熔断冷却（仅排障时建议开启）</small>
          </div>
          <Switch v-model:checked="routingDraft.disableCooling" />
        </label>
        <label class="cs-switch-row">
          <div>
            <strong>SSE 立即返回 200</strong>
            <small>流式请求立刻建立 HTTP 200 响应头以降低客户端首包超时风险</small>
          </div>
          <Switch v-model:checked="routingDraft.immediateSseResponse" />
        </label>
        <label class="cs-switch-row">
          <div>
            <strong>记录请求/响应正文（Payload）</strong>
            <small>在本地 SQLite 中保存截断后的请求与响应正文以便日志排障</small>
          </div>
          <Switch v-model:checked="routingDraft.requestPayloadLogging" />
        </label>
      </div>
    </Form>

    <template #footer>
      <Button type="primary" :loading="busy" @click="saveRoutingOptions">保存调度配置</Button>
      <Button @click="visible = false">取消</Button>
    </template>
  </Drawer>
</template>
