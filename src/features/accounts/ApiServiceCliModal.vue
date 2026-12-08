<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiSelect as Select,
} from "vueui";
import { Alert, Message } from "../shared/account-controls";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { Check, Copy, FolderOpen } from "@lucide/vue";
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { extractErrorMessage, maskSecretKey } from "../codex-service/format";
import { buildApiServiceCliCommand } from "./api-service-quota-pool";

const visible = defineModel<boolean>("visible", { default: false });

const serviceStore = useCodexServiceStore();
const selectedKeyId = ref("");
const workingDir = ref("");
const customCommand = ref("codex");
const copied = ref(false);
const launching = ref(false);
const error = ref("");
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

const enabledKeys = computed(() =>
  (serviceStore.state?.collection.apiKeys ?? []).filter((item) => item.enabled),
);

const keyOptions = computed(() =>
  enabledKeys.value.map((item) => ({
    value: item.id,
    label: `${item.label} (${maskSecretKey(item.key, false)})`,
  })),
);

const selectedKey = computed(() =>
  enabledKeys.value.find((item) => item.id === selectedKeyId.value) ?? enabledKeys.value[0] ?? null,
);

const baseUrl = computed(() => serviceStore.state?.baseUrl || "http://127.0.0.1:1455/v1");

const previewCommand = computed(() =>
  buildApiServiceCliCommand({
    baseUrl: baseUrl.value,
    apiKey: selectedKey.value?.key || serviceStore.state?.collection.apiKey || "",
    workingDir: workingDir.value,
    customCommand: customCommand.value,
  }),
);

watch(visible, (open) => {
  if (!open) return;
  error.value = "";
  if (!selectedKeyId.value || !enabledKeys.value.some((k) => k.id === selectedKeyId.value)) {
    selectedKeyId.value = enabledKeys.value[0]?.id ?? "";
  }
});

async function pickDirectory(): Promise<void> {
  try {
    const chosen = await openFileDialog({
      directory: true,
      multiple: false,
      title: "选择 CLI 工作目录",
    });
    if (typeof chosen === "string") {
      workingDir.value = chosen;
    }
  } catch {
    // 非原生预览环境静默忽略
  }
}

async function copyCommand(): Promise<void> {
  if (!previewCommand.value) return;
  try {
    await navigator.clipboard.writeText(previewCommand.value);
    copied.value = true;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copied.value = false;
      copiedTimer = null;
    }, 1500);
    Message.success("CLI 启动命令已复制");
  } catch {
    Message.error("复制失败");
  }
}

onBeforeUnmount(() => {
  if (copiedTimer) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
});

async function handleLaunchInTerminal(): Promise<void> {
  if (launching.value) return;
  launching.value = true;
  error.value = "";
  try {
    await serviceStore.launchCli({
      keyId: selectedKey.value?.id ?? null,
      workingDir: workingDir.value.trim() || null,
      customCommand: customCommand.value.trim() || null,
      openTerminal: true,
    });
    Message.success("已在终端启动 Codex CLI");
    visible.value = false;
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    launching.value = false;
  }
}
</script>

<template>
  <VuiModalDialog
    :open="visible"
    aria-label="CLI 快速启动"
    aria-modal="true"
    width="600px"
    @update:open="val => visible = val"
  >
    <VuiModalHeader title="Codex CLI 快速启动" />
    <VuiModalBody>
      <div class="api-card-modal-stack">
        <p class="api-modal-desc">
          自动注入当前 API 服务的 <code>OPENAI_BASE_URL</code> 与密钥环境变量，无需修改全局配置即可在终端直连本地网关。若服务尚未运行，启动时会自动拉起网关。
        </p>

        <Alert v-if="error" type="error" closable>{{ error }}</Alert>
        <Alert v-if="!enabledKeys.length" type="warning">
          当前没有启用的客户端 Key，请先在「Codex 服务 → 客户端 Key」中启用或新建密钥。
        </Alert>

        <Form layout="vertical" :model="{ selectedKeyId, workingDir, customCommand }">
          <FormItem label="使用的客户端 Key">
            <Select
              v-model:value="selectedKeyId"
              :options="keyOptions"
              :disabled="!keyOptions.length"
              placeholder="选择客户端 Key"
            />
          </FormItem>

          <FormItem label="工作目录（可选，留空默认用户主目录）">
            <div class="accounts-inline">
              <Input v-model:value="workingDir" placeholder="例如：/Users/admin/projects/demo" clearable />
              <Button variant="soft" tone="neutral" @click="pickDirectory">
                <template #icon-before><FolderOpen :size="14" /></template>
                选择目录
              </Button>
            </div>
          </FormItem>

          <FormItem label="启动命令">
            <Input v-model:value="customCommand" placeholder="默认：codex" />
          </FormItem>
        </Form>

        <div class="api-cli-preview">
          <div class="api-cli-preview__head">
            <span>命令预览</span>
            <Button size="small" variant="text" tone="neutral" @click="copyCommand">
              <template #icon-before>
                <Check v-if="copied" :size="13" />
                <Copy v-else :size="13" />
              </template>
              {{ copied ? "已复制" : "复制命令" }}
            </Button>
          </div>
          <code>{{ previewCommand }}</code>
        </div>
      </div>
    </VuiModalBody>
    <VuiModalFooter
      :btns="[
        { key: 'cancel', children: '取消', onClick: () => { visible = false; } },
        {
          key: 'copy',
          children: copied ? '已复制命令' : '复制命令',
          onClick: () => { void copyCommand(); },
        },
        {
          key: 'launch',
          type: 'primary',
          loading: launching,
          disabled: !enabledKeys.length,
          children: '在终端中启动',
          onClick: () => { void handleLaunchInTerminal(); },
        },
      ]"
    />
  </VuiModalDialog>
</template>
