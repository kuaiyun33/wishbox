<script setup lang="ts">
import {
  VuiButton as Button,
  VuiModalBody as ModalBody,
  VuiModalDialog as ModalDialog,
  VuiModalFooter as ModalFooter,
  VuiModalHeader as ModalHeader,
  VuiTag as Tag,
} from "vueui";
import { Message } from "../shared/account-controls";
import { BookOpen, Bot, Copy, Plug, Trash2 } from "@lucide/vue";
import { computed, ref } from "vue";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { McpClientStatus } from "../../types/doubaoMedia";
import { extractErrorMessage } from "./format";
import {
  MCP_SERVER_META,
  buildAgentAutoInstallPrompt,
  buildCliSnippet,
  buildCurlSnippet,
  buildManualMcpJson,
  type McpRuntimePaths,
} from "./mcpCatalog";

defineProps<{ visible: boolean }>();
const emit = defineEmits<{
  "update:visible": [value: boolean];
  openGuide: [];
}>();

const store = useDoubaoMediaStore();
const tab = ref<"mcp" | "http" | "cli">("mcp");
const busyId = ref<string | null>(null);

const state = computed(() => store.state);

const runtimePaths = computed<McpRuntimePaths>(() => ({
  nodeBin: state.value?.env.nodeBin,
  mcpScriptPath: state.value?.mcpScriptPath,
  cliScriptPath: state.value?.cliScriptPath,
  dataDir: state.value?.env.dataDir,
  baseUrl: state.value?.gateway.baseUrl,
  gatewayPort: state.value?.gateway.port,
  cdpPort: state.value?.worker.port,
}));

const curlSnippet = computed(() => buildCurlSnippet(runtimePaths.value));
const cliSnippet = computed(() => buildCliSnippet(runtimePaths.value));
const manualMcpJson = computed(() => buildManualMcpJson(runtimePaths.value));
const autoInstallPrompt = computed(() => buildAgentAutoInstallPrompt(runtimePaths.value, { target: "auto" }));

async function copyCode(text: string, label: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    Message.success(`${label}已复制`);
  } catch {
    Message.error("复制失败");
  }
}

async function handleInstall(client: McpClientStatus): Promise<void> {
  busyId.value = client.id;
  try {
    await store.installMcp(client.id);
    Message.success(`已为 ${client.name} 安装豆包媒体 MCP（原配置已自动留存首次备份）`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busyId.value = null;
  }
}

async function handleUninstall(client: McpClientStatus): Promise<void> {
  busyId.value = client.id;
  try {
    await store.uninstallMcp(client.id);
    Message.success(`已从 ${client.name} 移除豆包媒体 MCP`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busyId.value = null;
  }
}
</script>

<template>
  <ModalDialog
    :open="visible"
    width="620px"
    aria-label="MCP 与 API 接入指南"
    aria-modal="true"
    @update:open="(v: boolean) => emit('update:visible', v)"
  >
    <ModalHeader title="MCP 与 API 接入指南" />
    <ModalBody>
      <div class="dm-stack">
        <div class="dm-seg" role="tablist" aria-label="接入方式">
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': tab === 'mcp' }"
            @click="tab = 'mcp'"
          >
            一键安装 MCP
          </button>
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': tab === 'http' }"
            @click="tab = 'http'"
          >
            HTTP API (curl)
          </button>
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': tab === 'cli' }"
            @click="tab = 'cli'"
          >
            免常驻 CLI
          </button>
        </div>

        <div class="dm-modal-banner">
          <span>想查看 10 个工具完整参数、实战教程或让 Agent 自动安装？</span>
          <div class="dm-toolbar__group dm-toolbar__group--tight">
            <Button
              size="small"
              variant="soft"
              tone="brand"
              @click="copyCode(autoInstallPrompt, 'Agent 自动安装提示词')"
            >
              <template #icon-before><Bot :size="12" /></template>
              复制 Agent 提示词
            </Button>
            <Button size="small" variant="text" tone="neutral" @click="emit('openGuide')">
              <template #icon-before><BookOpen :size="12" /></template>
              打开完整教程
            </Button>
          </div>
        </div>

        <template v-if="tab === 'mcp'">
          <p class="dm-hint" style="margin: 0;">
            修改任何外部配置前会自动创建 <code>.wishbox.backup</code> 首次备份，绝不覆盖原备份，也不会改动其他 MCP 条目。暴露 10 个标准 MCP Tools，网关离线时自动降级直连。
          </p>

          <div class="dm-mcp-list">
            <div v-for="c in state?.mcpClients ?? []" :key="c.id" class="dm-mcp-row">
              <div class="dm-mcp-row__info">
                <div class="dm-mcp-row__title">
                  <span>{{ c.name }}</span>
                  <Tag
                    size="small"
                    :color="c.installed ? (c.pointsToCurrent ? 'green' : 'orange') : 'neutral'"
                  >
                    {{ c.installed ? (c.pointsToCurrent ? "已接入" : "旧路径，可更新") : "未接入" }}
                  </Tag>
                  <Tag v-if="c.hasBackup" size="small" color="blue">已备份</Tag>
                </div>
                <span class="dm-mcp-row__path" :title="c.configPath">{{ c.configPath }}</span>
              </div>

              <div class="dm-panel__actions">
                <Button
                  size="small"
                  :type="c.installed && c.pointsToCurrent ? 'normal' : 'primary'"
                  :variant="c.installed && c.pointsToCurrent ? 'soft' : 'solid'"
                  :loading="busyId === c.id"
                  :disabled="busyId !== null && busyId !== c.id"
                  @click="handleInstall(c)"
                >
                  <template #icon-before><Plug :size="12" /></template>
                  {{ c.installed ? (c.pointsToCurrent ? "重新写入" : "更新路径") : "一键安装" }}
                </Button>
                <Button
                  v-if="c.installed"
                  size="small"
                  variant="text"
                  tone="error"
                  :loading="busyId === c.id"
                  aria-label="移除 MCP 配置"
                  @click="handleUninstall(c)"
                >
                  <Trash2 :size="13" />
                </Button>
              </div>
            </div>
          </div>

          <span class="dm-hint">通用 Stdio MCP JSON 配置片段</span>
          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">JSON</span>
              <button type="button" class="dm-code-copy" @click="copyCode(manualMcpJson, 'MCP JSON')">
                <Copy :size="12" />
                <span>复制</span>
              </button>
            </div>
            <pre class="dm-code-block">{{ manualMcpJson }}</pre>
          </div>
        </template>

        <template v-else-if="tab === 'http'">
          <span class="dm-hint">OpenAI 兼容本地网关（默认 127.0.0.1:{{ state?.gateway.port ?? MCP_SERVER_META.defaultGatewayPort }}，无需鉴权）</span>
          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">CURL</span>
              <button type="button" class="dm-code-copy" @click="copyCode(curlSnippet, 'curl 示例')">
                <Copy :size="12" />
                <span>复制</span>
              </button>
            </div>
            <pre class="dm-code-block">{{ curlSnippet }}</pre>
          </div>
        </template>

        <template v-else>
          <span class="dm-hint">全命令输出标准 JSON，网关离线时自动进程内直连</span>
          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">BASH · CLI</span>
              <button type="button" class="dm-code-copy" @click="copyCode(cliSnippet, 'CLI 命令')">
                <Copy :size="12" />
                <span>复制</span>
              </button>
            </div>
            <pre class="dm-code-block">{{ cliSnippet }}</pre>
          </div>
        </template>
      </div>
    </ModalBody>
    <ModalFooter :btns="[{ key: 'close', type: 'primary', children: '完成', onClick: () => emit('update:visible', false) }]" />
  </ModalDialog>
</template>
