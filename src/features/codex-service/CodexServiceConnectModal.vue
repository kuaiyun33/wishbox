<script setup lang="ts">
import {
  VuiButton as Button,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiTag as Tag,
} from "vueui";
import { Message } from "../shared/account-controls";
import { computed, ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import type { ClaudeCodeSettingsPreview } from "../../types/codexService";
import { extractErrorMessage } from "./format";

const visible = defineModel<boolean>("visible", { default: false });

const store = useCodexServiceStore();
const claudePreview = ref<ClaudeCodeSettingsPreview | null>(null);
const claudeBusy = ref(false);

const col = computed(() => store.state?.collection ?? null);
const rootOrigin = computed(() => {
  const host = col.value?.clientBaseUrlHost ?? "127.0.0.1";
  const port = col.value?.port ?? 1455;
  return `http://${host}:${port}`;
});

const compatCards = computed(() => [
  {
    id: "responses",
    title: "OpenAI Responses API",
    endpoint: "POST /v1/responses",
    value: `${rootOrigin.value}/v1`,
    note: "Codex CLI / Codex 桌面端原生协议，支持流式输出与会话亲和。",
  },
  {
    id: "chat",
    title: "OpenAI Chat Completions",
    endpoint: "POST /v1/chat/completions",
    value: `${rootOrigin.value}/v1`,
    note: "通用 OpenAI 客户端入口，自动双向转换 OAuth 与第三方协议。",
  },
  {
    id: "anthropic",
    title: "Anthropic Messages（Claude Code）",
    endpoint: "POST /v1/messages",
    value: rootOrigin.value,
    note: "设置 ANTHROPIC_BASE_URL 与 ANTHROPIC_AUTH_TOKEN 即可直连。",
  },
  {
    id: "catalog",
    title: "模型发现目录",
    endpoint: "GET /v1/models · /v1beta/models · /api/tags",
    value: `${rootOrigin.value}/v1/models`,
    note: "兼容 OpenAI、Gemini 与 Ollama 模型目录查询。",
  },
]);

async function copyText(text: string, label: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    Message.success(`${label}已复制`);
  } catch {
    Message.error("复制失败");
  }
}

async function refreshClaudePreview(): Promise<void> {
  try {
    claudePreview.value = await store.previewClaudeCode();
  } catch {
    claudePreview.value = null;
  }
}

async function applyClaude(): Promise<void> {
  claudeBusy.value = true;
  try {
    claudePreview.value = await store.applyClaudeCode();
    Message.success("已将 Claude Code 配置指向本地 Codex 服务");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    claudeBusy.value = false;
  }
}

async function restoreClaude(): Promise<void> {
  claudeBusy.value = true;
  try {
    claudePreview.value = await store.restoreClaudeCode();
    Message.success("已恢复接管前的 Claude Code 配置");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    claudeBusy.value = false;
  }
}

watch(visible, (open) => {
  if (open) void refreshClaudePreview();
});
</script>

<template>
  <VuiModalDialog
    :open="visible"
    aria-label="多协议兼容与客户端接入指南"
    aria-modal="true"
    width="680px"
    @update:open="val => visible = val"
  >
    <VuiModalHeader title="多协议兼容与客户端接入" />
    <VuiModalBody>
      <div class="cs-grid-stack">
        <p class="cs-hint">
          同一本地服务地址同时支持 OpenAI Responses、Chat Completions、Anthropic Messages 与模型目录接口，使用任意启用的客户端 Key 鉴权。
        </p>

        <div class="cs-compat-grid">
          <div v-for="card in compatCards" :key="card.id" class="cs-compat-card">
            <div class="cs-compat-card__head">
              <strong>{{ card.title }}</strong>
              <Button size="small" variant="text" tone="neutral" icon="v-copy" aria-label="复制地址" @click="copyText(card.value, card.title)" />
            </div>
            <small>{{ card.endpoint }}</small>
            <code>{{ card.value }}</code>
            <small>{{ card.note }}</small>
          </div>
        </div>

        <div v-if="claudePreview" class="cs-claude-box">
          <div class="cs-panel__head">
            <div>
              <strong>Claude Code 一键接入</strong>
              <p class="cs-hint">自动写入 <code>{{ claudePreview.path }}</code> 并保留原始配置备份。</p>
            </div>
            <div class="cs-panel__actions">
              <Tag size="small" :color="claudePreview.applied ? 'green' : 'neutral'">
                {{ claudePreview.applied ? "已接管" : "未接管" }}
              </Tag>
              <Button size="small" type="primary" :loading="claudeBusy" @click="applyClaude">
                一键配置 Claude Code
              </Button>
              <Button
                v-if="claudePreview.applied || claudePreview.hasBackup"
                size="small"
                :loading="claudeBusy"
                @click="restoreClaude"
              >
                恢复原配置
              </Button>
            </div>
          </div>
        </div>
      </div>
    </VuiModalBody>
    <VuiModalFooter
      :btns="[{ key: 'close', type: 'primary', children: '完成', onClick: () => { visible = false; } }]"
    />
  </VuiModalDialog>
</template>
