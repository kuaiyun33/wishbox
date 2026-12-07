<script setup lang="ts">
import {
  VuiButton as Button,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
} from "vueui";
import { Alert, Message } from "../shared/account-controls";
import { Shuffle, Wrench } from "@lucide/vue";
import { ref } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { extractErrorMessage } from "../codex-service/format";

const visible = defineModel<boolean>("visible", { default: false });

defineProps<{
  port: number;
}>();

const serviceStore = useCodexServiceStore();
const busyAction = ref<"random" | "kill" | null>(null);
const error = ref("");

async function handleRandomPort(): Promise<void> {
  if (busyAction.value) return;
  busyAction.value = "random";
  error.value = "";
  try {
    const next = await serviceStore.changeRandomPort();
    Message.success(`已切换至空闲端口 ${next.collection.port} 并重新启动服务`);
    visible.value = false;
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    busyAction.value = null;
  }
}

async function handleKillPort(): Promise<void> {
  if (busyAction.value) return;
  busyAction.value = "kill";
  error.value = "";
  try {
    await serviceStore.killPort();
    Message.success("已释放当前端口并重新启动服务");
    visible.value = false;
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    busyAction.value = null;
  }
}
</script>

<template>
  <VuiModalDialog
    :open="visible"
    aria-label="端口冲突恢复"
    aria-modal="true"
    width="480px"
    @update:open="val => { if (!busyAction) visible = val; }"
  >
    <VuiModalHeader title="端口冲突恢复" />
    <VuiModalBody>
      <div class="api-card-modal-stack">
        <p class="api-modal-desc">
          当前 API 服务配置端口为 <code>:{{ port }}</code>。如果端口被其他进程占用导致服务无法启动，请选择以下恢复方式：
        </p>

        <Alert v-if="error" type="error" closable>{{ error }}</Alert>

        <div class="api-port-recovery-list">
          <div class="api-port-recovery-option">
            <div>
              <strong>切换随机空闲端口（推荐）</strong>
              <p>自动分配一个未被占用的本地端口并重启服务，不影响其他正在运行的软件。</p>
            </div>
            <Button
              type="primary"
              size="small"
              :loading="busyAction === 'random'"
              :disabled="busyAction !== null"
              @click="handleRandomPort"
            >
              <template #icon-before><Shuffle :size="13" /></template>
              切换端口
            </Button>
          </div>

          <div class="api-port-recovery-option">
            <div>
              <strong>释放当前端口并重启</strong>
              <p>尝试终止正在监听 <code>:{{ port }}</code> 的冲突进程，并保持原端口重启 API 服务。</p>
            </div>
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              :loading="busyAction === 'kill'"
              :disabled="busyAction !== null"
              @click="handleKillPort"
            >
              <template #icon-before><Wrench :size="13" /></template>
              释放端口
            </Button>
          </div>
        </div>
      </div>
    </VuiModalBody>
    <VuiModalFooter
      :btns="[{ key: 'cancel', children: '取消', disabled: busyAction !== null, onClick: () => { visible = false; } }]"
    />
  </VuiModalDialog>
</template>
