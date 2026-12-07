<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiInputNumber as InputNumber,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiSelect as Select,
} from "vueui";
import { Message } from "../shared/account-controls";
import { reactive, ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import type { AccessScope, ClientBaseUrlHost } from "../../types/codexService";
import { extractErrorMessage } from "./format";

const visible = defineModel<boolean>("visible", { default: false });
const emit = defineEmits<{ saved: [] }>();

const store = useCodexServiceStore();
const saving = ref(false);

const draft = reactive({
  port: 1455,
  accessScope: "localhost" as AccessScope,
  clientBaseUrlHost: "127.0.0.1" as ClientBaseUrlHost,
  upstreamProxyUrl: "",
});

const accessScopeOptions = [
  { value: "localhost", label: "仅本机（127.0.0.1）" },
  { value: "lan", label: "局域网共享（0.0.0.0）" },
];

const clientHostOptions = [
  { value: "127.0.0.1", label: "127.0.0.1" },
  { value: "localhost", label: "localhost" },
];

watch(visible, (open) => {
  const col = store.state?.collection;
  if (!open || !col) return;
  draft.port = col.port;
  draft.accessScope = col.accessScope;
  draft.clientBaseUrlHost = col.clientBaseUrlHost;
  draft.upstreamProxyUrl = col.upstreamProxyUrl ?? "";
});

async function handleSave(): Promise<void> {
  const col = store.state?.collection;
  if (!col) return;
  saving.value = true;
  try {
    const nextPort = Math.round(Number(draft.port));
    if (nextPort !== col.port) {
      await store.updatePort(nextPort);
    }
    await store.updateNetwork({
      accessScope: draft.accessScope,
      clientBaseUrlHost: draft.clientBaseUrlHost,
      upstreamProxyUrl: draft.upstreamProxyUrl.trim() || null,
    });
    visible.value = false;
    emit("saved");
    Message.success("网络与端口配置已保存");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}

async function handleRandomPort(): Promise<void> {
  saving.value = true;
  try {
    await store.changeRandomPort();
    if (store.state?.collection) {
      draft.port = store.state.collection.port;
    }
    Message.success("已分配空闲端口");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <VuiModalDialog
    :open="visible"
    aria-label="网络与端口配置"
    aria-modal="true"
    width="520px"
    @update:open="val => visible = val"
  >
    <VuiModalHeader title="网络与端口配置" />
    <VuiModalBody>
      <Form layout="vertical" :model="draft">
        <FormItem label="本地监听端口（1024 - 65535）">
          <div class="cs-inline-row">
            <InputNumber v-model:value="draft.port" :min="1024" :max="65535" :disabled="saving" />
            <Button size="small" variant="soft" tone="neutral" :disabled="saving" @click="handleRandomPort">
              随机空闲端口
            </Button>
          </div>
        </FormItem>

        <div class="cs-form-grid-two">
          <FormItem label="监听范围">
            <Select v-model:value="draft.accessScope" :options="accessScopeOptions" :disabled="saving" />
          </FormItem>
          <FormItem label="客户端地址 Host">
            <Select v-model:value="draft.clientBaseUrlHost" :options="clientHostOptions" :disabled="saving" />
          </FormItem>
        </div>

        <FormItem label="上游代理地址（可选）">
          <Input
            v-model:value="draft.upstreamProxyUrl"
            placeholder="留空继承账号全局代理，例如 http://127.0.0.1:7890"
            clearable
            :disabled="saving"
          />
        </FormItem>
      </Form>
      <p class="cs-hint">修改端口或监听范围后，如本地服务正在运行将自动平滑重启生效。</p>
    </VuiModalBody>
    <VuiModalFooter
      :btns="[
        { key: 'cancel', children: '取消', onClick: () => { visible = false; } },
        { key: 'save', type: 'primary', children: '保存配置', loading: saving, onClick: handleSave },
      ]"
    />
  </VuiModalDialog>
</template>
