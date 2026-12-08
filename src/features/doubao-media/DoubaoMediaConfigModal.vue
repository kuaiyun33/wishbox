<script setup lang="ts">
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiInputNumber as InputNumber,
  VuiModalBody as ModalBody,
  VuiModalDialog as ModalDialog,
  VuiModalFooter as ModalFooter,
  VuiModalHeader as ModalHeader,
  VuiSelect as Select,
  VuiSwitch as Switch,
} from "vueui";
import { Message } from "../shared/account-controls";
import { Volume2, VolumeX } from "@lucide/vue";
import { computed, reactive, ref, watch } from "vue";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { DoubaoAlertType } from "../../types/doubaoMedia";
import { extractErrorMessage } from "./format";

const ALERT_SOUND_ITEMS: readonly { type: DoubaoAlertType; label: string }[] = [
  { type: "verification_required", label: "二次验证" },
  { type: "login_required", label: "登录失效" },
  { type: "quota_exhausted", label: "额度耗尽" },
  { type: "rate_limited", label: "频率限流" },
  { type: "service_error", label: "离线异常" },
];

const props = defineProps<{ visible: boolean }>();
const emit = defineEmits<{ "update:visible": [value: boolean] }>();

const store = useDoubaoMediaStore();
const saving = ref(false);
const previewingType = ref<DoubaoAlertType | null>(null);

const draft = reactive({
  gatewayPort: 8787,
  cdpPort: 9226,
  stopOnExit: true,
  alertSoundEnabled: true,
  browserBin: "",
  nodeBin: "",
  pythonBin: "",
  ffmpegBin: "",
  defaultProjectRoot: "",
});

const browserOptions = computed(() => [
  { value: "", label: "内置浏览器（Tauri WKWebView · 0 MB · 零 Dock 占用，推荐）" },
  ...(store.state?.env.detectedBrowsers ?? []).map((b) => ({
    value: b.path,
    label: `${b.name}（外部 · 可能占用程序坞图标）`,
  })),
]);

watch(
  () => props.visible,
  (open) => {
    if (!open) {
      if (previewingType.value) {
        previewingType.value = null;
        void store.stopAlertSound().catch(() => {});
      }
      return;
    }
    if (!store.state) return;
    const c = store.state.config;
    draft.gatewayPort = c.gatewayPort;
    draft.cdpPort = c.cdpPort;
    draft.stopOnExit = c.stopOnExit;
    draft.alertSoundEnabled = c.alertSoundEnabled !== false;
    draft.browserBin = c.browserBin;
    draft.nodeBin = c.nodeBin;
    draft.pythonBin = c.pythonBin;
    draft.ffmpegBin = c.ffmpegBin;
    draft.defaultProjectRoot = c.defaultProjectRoot;
  },
);

async function handlePreviewSound(type: DoubaoAlertType): Promise<void> {
  try {
    previewingType.value = type;
    const label = await store.previewAlertSound(type);
    Message.info(`试听：${label}`);
  } catch (cause) {
    previewingType.value = null;
    Message.error(extractErrorMessage(cause));
  }
}

async function handleStopSound(): Promise<void> {
  previewingType.value = null;
  await store.stopAlertSound().catch(() => {});
}

async function pickProjectDir(): Promise<void> {
  try {
    const dir = await openFileDialog({ title: "选择默认工作区根目录", directory: true, multiple: false });
    if (typeof dir === "string" && dir) draft.defaultProjectRoot = dir;
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

async function handleSave(): Promise<void> {
  saving.value = true;
  try {
    await store.updateConfig({
      gatewayPort: draft.gatewayPort,
      cdpPort: draft.cdpPort,
      stopOnExit: draft.stopOnExit,
      alertSoundEnabled: draft.alertSoundEnabled,
      browserBin: draft.browserBin,
      nodeBin: draft.nodeBin,
      pythonBin: draft.pythonBin,
      ffmpegBin: draft.ffmpegBin,
      defaultProjectRoot: draft.defaultProjectRoot,
    });
    Message.success("网关与运行环境配置已保存");
    emit("update:visible", false);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <ModalDialog
    :open="visible"
    width="560px"
    aria-label="端口与运行环境配置"
    aria-modal="true"
    @update:open="(v: boolean) => emit('update:visible', v)"
  >
    <ModalHeader title="端口与运行环境配置" />
    <ModalBody>
      <Form class="dm-form-full" layout="vertical" :model="draft">
        <div class="dm-form-grid">
          <FormItem label="本地 HTTP 网关端口">
            <InputNumber v-model:value="draft.gatewayPort" :min="1024" :max="65535" :step="1" />
          </FormItem>
          <FormItem label="隔离工位 CDP 端口">
            <InputNumber v-model:value="draft.cdpPort" :min="1024" :max="65535" :step="1" />
          </FormItem>
        </div>

        <FormItem label="隔离浏览器引擎（默认复用内置 WKWebView，零体积不碰 Chrome）">
          <Select v-model:value="draft.browserBin" :options="browserOptions" />
          <div class="dm-hint" style="margin-top: 4px;">
            <template v-if="!draft.browserBin">
              使用随心百宝原生独立 WKWebsiteDataStore 持久隔离，后台隐藏运行不产生 Dock 图标；需保持随心百宝在后台/菜单栏常驻。
            </template>
            <template v-else>
              提示：macOS 下外部系统浏览器无头启动后可能抢占其程序坞图标（点击无窗口），如无特殊需要建议切回默认的「内置浏览器」。
            </template>
          </div>
        </FormItem>

        <FormItem label="默认跨工程工作区目录（DEFAULT_PROJECT_ROOT，可选）">
          <div style="display: flex; gap: 8px; width: 100%;">
            <Input
              v-model:value="draft.defaultProjectRoot"
              placeholder="相对 assets/ 输出路径的默认解析根目录"
              clearable
              style="flex: 1;"
            />
            <Button size="small" variant="soft" tone="neutral" @click="pickProjectDir">选择</Button>
          </div>
        </FormItem>

        <div class="dm-form-grid">
          <FormItem :label="`Node.js 路径（当前：${store.state?.env.nodeVersion || '自动'}）`">
            <Input v-model:value="draft.nodeBin" :placeholder="store.state?.env.nodeBin || '留空自动探测'" clearable />
          </FormItem>
          <FormItem label="Python 3 路径（用于 Pillow 图像规范化）">
            <Input v-model:value="draft.pythonBin" :placeholder="store.state?.env.pythonBin || '留空自动探测'" clearable />
          </FormItem>
        </div>

        <FormItem label="FFmpeg 路径（可选，开启 LUFS 响度归一化与无缝循环）">
          <Input
            v-model:value="draft.ffmpegBin"
            :placeholder="store.state?.env.ffmpegBin || '留空自动探测（未安装时自动使用 macOS 原生 afconvert）'"
            clearable
          />
        </FormItem>

        <div class="dm-kv-row">
          <div style="flex: 1; padding-right: 12px;">
            <div style="font-size: 13px; color: var(--app-text);">异常警告提示音（按类型区分）</div>
            <div class="dm-hint">
              二次验证、登录失效、额度耗尽、限流或离线时循环播报对应 MCP 音效；仅保留最后一条提示音，打开随心百宝窗口或异常自动恢复后自动关闭。
            </div>
            <div style="display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px;">
              <Button
                v-for="item in ALERT_SOUND_ITEMS"
                :key="item.type"
                size="small"
                variant="soft"
                tone="neutral"
                @click="handlePreviewSound(item.type)"
              >
                <template #icon-before>
                  <Volume2 :size="12" aria-hidden="true" />
                </template>
                {{ item.label }}
              </Button>
              <Button
                v-if="previewingType"
                size="small"
                variant="soft"
                tone="neutral"
                @click="handleStopSound"
              >
                <template #icon-before>
                  <VolumeX :size="12" aria-hidden="true" />
                </template>
                停止
              </Button>
            </div>
          </div>
          <Switch v-model:checked="draft.alertSoundEnabled" aria-label="开启异常警告提示音" />
        </div>

        <div class="dm-kv-row" style="border-bottom: 0;">
          <div>
            <div style="font-size: 13px; color: var(--app-text);">退出随心百宝时自动停止服务</div>
            <div class="dm-hint">若已开启 macOS 开机自启，退出应用时会自动保持后台常驻。</div>
          </div>
          <Switch v-model:checked="draft.stopOnExit" aria-label="退出时停止豆包媒体网关服务" />
        </div>
      </Form>
    </ModalBody>
    <ModalFooter
      :btns="[
        { key: 'cancel', children: '取消', onClick: () => emit('update:visible', false) },
        { key: 'save', type: 'primary', children: '保存配置', loading: saving, onClick: handleSave },
      ]"
    />
  </ModalDialog>
</template>
