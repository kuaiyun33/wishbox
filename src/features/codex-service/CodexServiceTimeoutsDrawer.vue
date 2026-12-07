<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInputNumber as InputNumber,
  VuiSpace as Space,
} from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { reactive, ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { extractErrorMessage, TIMEOUT_PRESETS } from "./format";

const visible = defineModel<boolean>("visible", { required: true });
const store = useCodexServiceStore();
const saving = ref(false);

const draft = reactive({
  activePresetId: "long_wait",
  upstreamConnectTimeoutMs: 20_000,
  streamOpenTimeoutMs: 180_000,
  streamIdleTimeoutMs: 180_000,
  requestTimeoutMs: 600_000,
});

watch(
  visible,
  (open) => {
    if (!open || !store.state) return;
    const t = store.state.collection.timeouts;
    draft.activePresetId = store.state.collection.activeTimeoutPresetId || "long_wait";
    draft.upstreamConnectTimeoutMs = t.upstreamConnectTimeoutMs;
    draft.streamOpenTimeoutMs = t.streamOpenTimeoutMs;
    draft.streamIdleTimeoutMs = t.streamIdleTimeoutMs;
    draft.requestTimeoutMs = t.requestTimeoutMs;
  },
  { immediate: true },
);

function applyPreset(id: string): void {
  const preset = TIMEOUT_PRESETS[id];
  if (!preset) return;
  draft.activePresetId = id;
  draft.upstreamConnectTimeoutMs = preset.timeouts.upstreamConnectTimeoutMs;
  draft.streamOpenTimeoutMs = preset.timeouts.streamOpenTimeoutMs;
  draft.streamIdleTimeoutMs = preset.timeouts.streamIdleTimeoutMs;
  draft.requestTimeoutMs = preset.timeouts.requestTimeoutMs;
}

async function save(): Promise<void> {
  saving.value = true;
  try {
    await store.updateTimeouts(
      {
        upstreamConnectTimeoutMs: Number(draft.upstreamConnectTimeoutMs) || 20_000,
        streamOpenTimeoutMs: Number(draft.streamOpenTimeoutMs) || 180_000,
        streamIdleTimeoutMs: Number(draft.streamIdleTimeoutMs) || 180_000,
        requestTimeoutMs: Number(draft.requestTimeoutMs) || 600_000,
      },
      draft.activePresetId,
    );
    Message.success("超时参数已保存");
    visible.value = false;
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="超时与连接参数"
    :width="'min(560px, 100vw)'"
    :mask-closable="false"
    unmount-on-close
  >
    <div class="cs-grid-stack">
      <Space>
        <Button
          v-for="(preset, id) in TIMEOUT_PRESETS"
          :key="id"
          size="small"
          :type="draft.activePresetId === id ? 'primary' : 'secondary'"
          @click="applyPreset(id)"
        >
          {{ preset.label }}
        </Button>
      </Space>

      <Form layout="vertical" :model="draft">
        <div class="cs-form-grid-two">
          <FormItem label="上游连接超时（ms）">
            <InputNumber v-model:value="draft.upstreamConnectTimeoutMs" :min="2000" :max="120000" :step="1000" />
          </FormItem>
          <FormItem label="流式首包超时（ms）">
            <InputNumber v-model:value="draft.streamOpenTimeoutMs" :min="5000" :max="600000" :step="5000" />
          </FormItem>
          <FormItem label="流式空闲超时（ms）">
            <InputNumber v-model:value="draft.streamIdleTimeoutMs" :min="5000" :max="600000" :step="5000" />
          </FormItem>
          <FormItem label="单次请求总超时（ms）">
            <InputNumber v-model:value="draft.requestTimeoutMs" :min="10000" :max="1800000" :step="10000" />
          </FormItem>
        </div>
      </Form>
      <p class="cs-hint">
        复杂代码生成或长推理任务建议使用“长等待”预设；高并发短对话需要快速故障切换时可选择“短等待”。
      </p>
    </div>

    <template #footer>
      <Button type="primary" :loading="saving" @click="save">保存超时设置</Button>
      <Button @click="visible = false">取消</Button>
    </template>
  </Drawer>
</template>
