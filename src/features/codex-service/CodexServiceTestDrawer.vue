<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiSelect as Select,
  VuiTag as Tag,
  VuiTextarea as Textarea,
} from "vueui";
import { Alert, Drawer, Message } from "../shared/account-controls";
import { computed, reactive, ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import type { ServiceTestResult } from "../../types/codexService";
import { extractErrorMessage, formatLatencyMs } from "./format";

const visible = defineModel<boolean>("visible", { required: true });
const store = useCodexServiceStore();

const draft = reactive({
  protocol: "chat_completions",
  model: "",
  apiKeyId: "primary",
  prompt: "Reply with exactly: OK",
});

const testing = ref(false);
const result = ref<ServiceTestResult | null>(null);

const protocolOptions = [
  { value: "chat_completions", label: "OpenAI Chat Completions (/v1/chat/completions)" },
  { value: "responses", label: "OpenAI Responses (/v1/responses)" },
  { value: "anthropic_messages", label: "Anthropic Messages (/v1/messages)" },
];

const modelIds = computed(() => store.state?.modelIdsByKey[draft.apiKeyId] ?? []);
const modelOptions = computed(() => modelIds.value.map((id) => ({ value: id, label: id })));

const keyOptions = computed(() =>
  (store.state?.collection.apiKeys ?? []).filter((key) => key.enabled).map((k) => ({
    value: k.id,
    label: k.label,
  })),
);

watch([visible, keyOptions, modelIds], ([open, keys, models]) => {
  if (!open) return;
  if (!keys.some((key) => key.value === draft.apiKeyId)) {
    const key = keys[0]?.value ?? "";
    draft.apiKeyId = key;
    models = store.state?.modelIdsByKey[key] ?? [];
  }
  if (!models.includes(draft.model)) draft.model = models[0] ?? "";
});

async function runTest(): Promise<void> {
  if (testing.value || !modelIds.value.includes(draft.model)) return;
  testing.value = true;
  result.value = null;
  try {
    const res = await store.testService({
      protocol: draft.protocol,
      model: draft.model,
      apiKeyId: draft.apiKeyId,
      prompt: draft.prompt,
    });
    result.value = res;
    if (res.ok) {
      Message.success(`接口测试成功（${formatLatencyMs(res.latencyMs)}）`);
    } else {
      Message.warning(res.error || "测试请求失败");
    }
    void store.reload(true);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    testing.value = false;
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="在线接口与对话测试"
    :width="'min(620px, 100vw)'"
    :mask-closable="false"
    unmount-on-close
  >
    <div class="cs-grid-stack">
      <Alert type="info">
        测试请求将真实发送至本地 Codex 服务网关并经过完整鉴权、路由与日志记录链路。
      </Alert>

      <Form layout="vertical" :model="draft">
        <FormItem label="测试协议入口">
          <Select v-model:value="draft.protocol" :options="protocolOptions" />
        </FormItem>
        <div class="cs-form-grid-two">
          <FormItem label="测试模型">
            <Select v-model:value="draft.model" :options="modelOptions" placeholder="当前 Key 暂无模型" searchable />
          </FormItem>
          <FormItem label="客户端 API Key">
            <Select v-model:value="draft.apiKeyId" :options="keyOptions" />
          </FormItem>
        </div>
        <FormItem label="提示词">
          <Textarea v-model:value="draft.prompt" :rows="3" placeholder="输入测试提示词" />
        </FormItem>
      </Form>

      <div v-if="result" class="cs-panel" style="padding: 12px; background: var(--app-fill);">
        <div class="cs-panel__head">
          <div class="cs-inline-row">
            <Tag :color="result.ok ? 'green' : 'red'">
              {{ result.ok ? "测试通过" : "测试失败" }}
            </Tag>
            <Tag v-if="result.httpStatus" size="small">HTTP {{ result.httpStatus }}</Tag>
            <Tag size="small">{{ formatLatencyMs(result.latencyMs) }}</Tag>
            <Tag v-if="result.accountAlias" color="blue" size="small">命中：{{ result.accountAlias }}</Tag>
          </div>
        </div>
        <Alert v-if="result.error" type="error">{{ result.error }}</Alert>
        <template v-else>
          <pre class="cs-pre">{{ result.output || "（空响应）" }}</pre>
          <div class="cs-hint">
            输入 Token：{{ result.inputTokens }} · 缓存：{{ result.cachedTokens }} · 输出 Token：{{ result.outputTokens }}
          </div>
        </template>
      </div>
    </div>

    <template #footer>
      <Button type="primary" icon-before="v-play" :loading="testing" :disabled="!modelIds.includes(draft.model)" @click="runTest">
        发送测试请求
      </Button>
      <Button @click="visible = false">关闭</Button>
    </template>
  </Drawer>
</template>
