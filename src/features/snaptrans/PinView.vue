<script setup lang="ts">
import { notify } from "../../utils/notify";
import { onBeforeUnmount, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import { toMessage, useSnaptransStore } from "../../stores/snaptrans";
import type { PinPayload } from "../../types/snaptrans";
import { reportToBackendLog } from "../../utils/backendLog";
import { encodedToDataUrl, toPngImage } from "./image";
import "./pin-view.less";

const route = useRoute();
const store = useSnaptransStore();
/** 注：参数名照后端 pin.rs 建窗口时的地址 `#/snaptrans/pin?pin=<id>` */
const pinId = typeof route.query.pin === "string" ? route.query.pin : "";

const payload = ref<PinPayload | null>(null);
const src = ref<string | null>(null);
const error = ref<string | null>(null);
const copied = ref(false);
/** 复制图片进行中，忽略再次点击 */
const copyingImage = ref(false);
let copiedTimer: number | undefined;

async function close(): Promise<void> {
  try {
    await store.closePin(pinId);
  } catch (cause) {
    notify.error(toMessage(cause, "关闭钉图失败"));
  }
}

/** 复制：气泡由「复制」变「已复制」（S12） */
async function copy(): Promise<void> {
  if (!payload.value) return;
  try {
    const written = await store.writeClipboard(payload.value.copyText);
    if (!written.applied) {
      notify.error("复制失败");
      return;
    }
    copied.value = true;
    window.clearTimeout(copiedTimer);
    copiedTimer = window.setTimeout(() => {
      copied.value = false;
    }, 1500);
  } catch (cause) {
    notify.error(toMessage(cause, "复制失败"));
  }
}

/** 复制图片失败的兜底文字 */
const copyImageFailedText = "复制图片失败";

/**
 * 复制图片：把钉图显示的那张图以 PNG 写进剪贴板，成功不关钉图
 *
 * 注：PinPayload 只有一张 image，是钉住时遮罩里正在显示的图：显示译文时是译图，切到原文时是原图
 * （OverlayView.vue pin() 的 showsOriginal 分支），钉图窗口拿不到另一张
 *
 * @returns void
 */
async function copyImage(): Promise<void> {
  const current = payload.value;
  if (!current || copyingImage.value) return;
  copyingImage.value = true;
  try {
    const png = await toPngImage(current.image);
    const written = await store.writeClipboardImage(png.base64);
    if (!written.applied) {
      notify.error(`${copyImageFailedText}：剪贴板读回的内容和写入的不一致`);
      void reportToBackendLog("error", "snaptrans.pin", `${copyImageFailedText}: applied=false bytesWritten=${written.bytesWritten}`);
      return;
    }
    notify.success("已复制");
  } catch (cause) {
    const message = toMessage(cause, copyImageFailedText);
    notify.error(message);
    void reportToBackendLog("error", "snaptrans.pin", `${copyImageFailedText}: ${message}`);
  } finally {
    copyingImage.value = false;
  }
}

async function toTab(): Promise<void> {
  try {
    await store.showMain();
  } catch (cause) {
    notify.error(toMessage(cause, "打开主窗口失败"));
  }
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    event.preventDefault();
    void close();
  }
}

onMounted(async () => {
  window.addEventListener("keydown", onKeydown);
  if (!pinId) {
    error.value = "缺少钉图参数";
    return;
  }
  try {
    const next = await store.pinPayload(pinId);
    payload.value = next;
    src.value = encodedToDataUrl(next.image);
  } catch (cause) {
    error.value = toMessage(cause, "读取钉图内容失败");
  }
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKeydown);
  window.clearTimeout(copiedTimer);
});
</script>

<template>
  <div class="pin-view" data-tauri-drag-region>
    <img v-if="src" class="pin-view__image" :src="src" alt="" draggable="false" data-tauri-drag-region />
    <div v-else-if="error" class="pin-view__error">{{ error }}</div>
    <!-- S10 迷你工具栏：悬停时右下角，黑色约 140×35pt，图标间距约 33pt -->
    <div v-if="payload" class="pin-view__bar">
      <button type="button" class="pin-view__icon" @click="copy">
        <img src="/snaptrans/png/pasteImg__rep2.png" alt="" draggable="false" />
        <span class="pin-view__tip">{{ copied ? "已复制" : "复制" }}</span>
      </button>
      <button type="button" class="pin-view__icon" @click="copyImage">
        <img src="/snaptrans/png/saveImg__rep2.png" alt="" draggable="false" />
        <span class="pin-view__tip">复制图片</span>
      </button>
      <button type="button" class="pin-view__icon" @click="toTab">
        <img src="/snaptrans/png/toTab__rep2.png" alt="" draggable="false" />
        <span class="pin-view__tip">切换到词典窗口</span>
      </button>
      <button type="button" class="pin-view__icon" @click="close">
        <img src="/snaptrans/png/exit__rep2.png" alt="" draggable="false" />
        <span class="pin-view__tip">退出</span>
      </button>
    </div>
  </div>
</template>
