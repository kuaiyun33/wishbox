<script setup lang="ts">
import { VuiButton as Button, VuiTag as Tag } from "vueui";
import { Alert, Drawer, Message, Skeleton, SkeletonLine } from "../shared/account-controls";
import { Copy, ExternalLink, FolderOpen, ImageOff } from "@lucide/vue";
import { computed, ref, watch } from "vue";
import { useAutoLoginStore } from "../../stores/autoLogin";

export interface AutoLoginScreenshotPreview {
  email: string;
  error: string | null;
  errorCode: string | null;
  diagnosticSummary: string | null;
  screenshotPath: string;
  finishedAt?: number | null;
}

const props = defineProps<{
  payload: AutoLoginScreenshotPreview | null;
}>();

const visible = defineModel<boolean>("visible", { required: true });

const autoLogin = useAutoLoginStore();
const loading = ref(false);
const imageSrc = ref("");
const loadError = ref("");
let loadToken = 0;

const errorBadge = computed<{ label: string; color: "red" | "orange" | "neutral" }>(() => {
  switch (props.payload?.errorCode) {
    case "banned":
      return { label: "已封禁/停用", color: "red" };
    case "auth_failed":
      return { label: "账号或密码错误", color: "red" };
    case "two_factor":
      return { label: "2FA 验证失败", color: "orange" };
    case "rate_limit":
      return { label: "触发频率限制", color: "orange" };
    case "access_denied":
      return { label: "访问受限", color: "red" };
    case "page_stalled":
      return { label: "页面停滞超时", color: "orange" };
    case "network":
      return { label: "网络或超时", color: "orange" };
    case "page_error":
      return { label: "页面报错", color: "red" };
    default:
      return { label: "登录失败", color: "red" };
  }
});

const formattedTime = computed(() => {
  const ts = props.payload?.finishedAt;
  if (!ts) return "";
  return new Date(ts).toLocaleString("zh-CN", {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
});

watch(
  [visible, () => props.payload?.screenshotPath],
  async ([isOpen, path]) => {
    loadToken += 1;
    const token = loadToken;
    imageSrc.value = "";
    loadError.value = "";
    if (!isOpen || !path) {
      loading.value = false;
      return;
    }
    loading.value = true;
    try {
      const dataUrl = await autoLogin.readScreenshot(path);
      if (token === loadToken) {
        imageSrc.value = dataUrl;
      }
    } catch (cause) {
      if (token === loadToken) {
        loadError.value = cause instanceof Error ? cause.message : String(cause);
      }
    } finally {
      if (token === loadToken) {
        loading.value = false;
      }
    }
  },
  { immediate: true },
);

async function handleOpen(reveal: boolean): Promise<void> {
  const path = props.payload?.screenshotPath;
  if (!path) return;
  try {
    await autoLogin.openScreenshot(path, reveal);
  } catch (cause) {
    Message.error(cause instanceof Error ? cause.message : String(cause));
  }
}

async function handleOpenDir(): Promise<void> {
  try {
    await autoLogin.openScreenshotsDir();
  } catch (cause) {
    Message.error(cause instanceof Error ? cause.message : String(cause));
  }
}

async function handleCopyDiagnostic(): Promise<void> {
  if (!props.payload) return;
  const lines = [
    `账号：${props.payload.email}`,
    props.payload.errorCode ? `分类：${props.payload.errorCode}` : "",
    props.payload.error ? `错误：${props.payload.error}` : "",
    props.payload.diagnosticSummary ? `诊断：${props.payload.diagnosticSummary}` : "",
    `截图：${props.payload.screenshotPath}`,
  ].filter(Boolean);
  try {
    await navigator.clipboard.writeText(lines.join("\n"));
    Message.success("已复制失败诊断信息");
  } catch {
    Message.error("无法写入剪贴板");
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="自动登录失败现场截图"
    :width="'min(780px, 100vw)'"
    unmount-on-close
  >
    <div v-if="payload" class="al-drawer-body" data-testid="auto-login-screenshot-drawer">
      <div class="al-shot-meta">
        <div class="al-shot-meta__head">
          <strong>{{ payload.email }}</strong>
          <Tag size="small" :color="errorBadge.color">{{ errorBadge.label }}</Tag>
          <small v-if="formattedTime">{{ formattedTime }}</small>
        </div>
        <p v-if="payload.error" class="al-shot-meta__err">{{ payload.error }}</p>
        <div v-if="payload.diagnosticSummary" class="al-shot-meta__diag">
          <code>{{ payload.diagnosticSummary }}</code>
          <Button size="small" variant="text" tone="neutral" @click="handleCopyDiagnostic">
            <template #icon-before><Copy :size="13" /></template>
            复制诊断
          </Button>
        </div>
      </div>

      <Alert v-if="loadError" type="warning">{{ loadError }}</Alert>

      <div class="al-shot-stage">
        <Skeleton v-if="loading" animation>
          <SkeletonLine :rows="8" />
        </Skeleton>
        <img
          v-else-if="imageSrc"
          :src="imageSrc"
          alt="自动登录失败现场截图"
          class="al-shot-stage__img"
          data-testid="auto-login-screenshot-img"
        />
        <div v-else class="al-shot-stage__empty">
          <ImageOff :size="24" aria-hidden="true" />
          <span>未能加载预览图，可尝试直接打开截图目录查看原文件</span>
        </div>
      </div>

      <p class="al-privacy-note">
        文件路径：<code>{{ payload.screenshotPath }}</code>
      </p>
    </div>

    <template #footer>
      <Button
        v-if="payload?.screenshotPath"
        type="primary"
        @click="handleOpen(false)"
      >
        <template #icon-before><ExternalLink :size="13" /></template>
        系统预览打开
      </Button>
      <Button
        v-if="payload?.screenshotPath"
        variant="soft"
        tone="neutral"
        @click="handleOpen(true)"
      >
        <template #icon-before><FolderOpen :size="13" /></template>
        在访达中显示
      </Button>
      <Button variant="soft" tone="neutral" @click="handleOpenDir">
        打开截图目录
      </Button>
      <Button @click="visible = false">关闭</Button>
    </template>
  </Drawer>
</template>
