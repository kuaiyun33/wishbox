<script setup lang="ts">
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  ExternalLink,
  Folder,
  Info,
  Play,
  Reply,
  RotateCw,
  Trash2,
  X,
  ZoomIn,
  ZoomOut,
} from "@lucide/vue";
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import type { NearbyMessage, NearbyThumbnail } from "../../types/nearby";
import { formatBytes, formatDate } from "./format";
import { thumbnailTypes } from "./nearby-message";

export interface NearbyPreviewState {
  message: NearbyMessage;
  url: string;
  kind: NearbyThumbnail["kind"];
  playableVideo: boolean;
  isOriginal: boolean;
  thumbnail: NearbyThumbnail | null;
}

const props = defineProps<{
  preview: NearbyPreviewState | null;
  path: string;
  fileLabel: string;
  connected: boolean;
  desktop: boolean;
  index: number;
  total: number;
}>();

const emit = defineEmits<{
  close: [];
  step: [delta: number];
  open: [];
  reveal: [];
  save: [];
  reply: [];
  copy: [value: string];
  delete: [event: MouseEvent];
}>();

const rootRef = ref<HTMLElement | null>(null);
const infoOpen = ref(false);
const zoom = ref(1);
const rotation = ref(0);
const offsetX = ref(0);
const offsetY = ref(0);
const dragging = ref(false);
const naturalSize = ref<{ width: number; height: number } | null>(null);

let dragStartX = 0;
let dragStartY = 0;
let originX = 0;
let originY = 0;

const isImageCanvas = computed(() => Boolean(props.preview && !props.preview.playableVideo));
const isVideoPoster = computed(() => Boolean(props.preview && props.preview.kind === "video" && !props.preview.playableVideo));
const canNavigate = computed(() => props.total > 1 && props.index >= 0);

const displayDimensions = computed(() => {
  if (naturalSize.value && props.preview?.isOriginal) {
    return `${naturalSize.value.width} × ${naturalSize.value.height}`;
  }
  if (props.preview?.thumbnail) {
    return `${props.preview.thumbnail.width} × ${props.preview.thumbnail.height}`;
  }
  if (naturalSize.value) {
    return `${naturalSize.value.width} × ${naturalSize.value.height}`;
  }
  return "";
});

const mediaStyle = computed(() => ({
  transform: `translate3d(${offsetX.value}px, ${offsetY.value}px, 0) scale(${zoom.value}) rotate(${rotation.value}deg)`,
}));

function resetTransform() {
  zoom.value = 1;
  rotation.value = 0;
  offsetX.value = 0;
  offsetY.value = 0;
  dragging.value = false;
}

function setZoom(next: number) {
  const clamped = Math.min(4, Math.max(0.5, Math.round(next * 100) / 100));
  zoom.value = clamped;
  if (clamped <= 1) {
    offsetX.value = 0;
    offsetY.value = 0;
  }
}

function toggleDoubleZoom() {
  if (isVideoPoster.value) {
    emit("open");
    return;
  }
  if (zoom.value > 1.05) {
    resetTransform();
  } else {
    setZoom(2);
  }
}

function rotate() {
  rotation.value = (rotation.value + 90) % 360;
}

function onWheel(event: WheelEvent) {
  if (!isImageCanvas.value || isVideoPoster.value) return;
  event.preventDefault();
  const step = event.deltaY < 0 ? 0.18 : -0.18;
  setZoom(zoom.value + step);
}

function onPointerDown(event: PointerEvent) {
  if (!isImageCanvas.value || isVideoPoster.value || zoom.value <= 1 || event.button !== 0) return;
  event.preventDefault();
  dragging.value = true;
  dragStartX = event.clientX;
  dragStartY = event.clientY;
  originX = offsetX.value;
  originY = offsetY.value;
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
}

function onPointerMove(event: PointerEvent) {
  if (!dragging.value) return;
  offsetX.value = originX + (event.clientX - dragStartX);
  offsetY.value = originY + (event.clientY - dragStartY);
}

function onPointerUp(event: PointerEvent) {
  if (!dragging.value) return;
  dragging.value = false;
  if ((event.currentTarget as HTMLElement).hasPointerCapture(event.pointerId)) {
    (event.currentTarget as HTMLElement).releasePointerCapture(event.pointerId);
  }
}

function onImageLoad(event: Event) {
  const img = event.target as HTMLImageElement;
  if (img.naturalWidth > 0 && img.naturalHeight > 0) {
    naturalSize.value = { width: img.naturalWidth, height: img.naturalHeight };
  }
}

function onKeydown(event: KeyboardEvent) {
  if (!props.preview) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    emit("close");
  } else if (event.key === "ArrowLeft" && canNavigate.value) {
    event.preventDefault();
    emit("step", -1);
  } else if (event.key === "ArrowRight" && canNavigate.value) {
    event.preventDefault();
    emit("step", 1);
  } else if ((event.key === "+" || event.key === "=") && isImageCanvas.value && !isVideoPoster.value) {
    event.preventDefault();
    setZoom(zoom.value + 0.25);
  } else if (event.key === "-" && isImageCanvas.value && !isVideoPoster.value) {
    event.preventDefault();
    setZoom(zoom.value - 0.25);
  } else if (event.key === "0" && isImageCanvas.value && !isVideoPoster.value) {
    event.preventDefault();
    resetTransform();
  } else if (event.key.toLowerCase() === "r" && !event.metaKey && !event.ctrlKey && isImageCanvas.value && !isVideoPoster.value) {
    event.preventDefault();
    rotate();
  } else if (event.key.toLowerCase() === "i" && !event.metaKey && !event.ctrlKey) {
    event.preventDefault();
    infoOpen.value = !infoOpen.value;
  }
}

watch(
  () => props.preview?.message.id,
  (id, prev) => {
    resetTransform();
    naturalSize.value = null;
    if (id && !prev) {
      infoOpen.value = false;
      void nextTick(() => rootRef.value?.focus({ preventScroll: true }));
    }
  },
);

watch(
  () => Boolean(props.preview),
  (open) => {
    if (open) window.addEventListener("keydown", onKeydown, true);
    else window.removeEventListener("keydown", onKeydown, true);
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKeydown, true);
});
</script>

<template>
  <Teleport to="body">
    <Transition name="nb-lb">
      <div
        v-if="preview"
        ref="rootRef"
        class="nb-lb"
        :class="{ 'is-desktop': desktop }"
        role="dialog"
        aria-modal="true"
        :aria-label="preview.message.name ?? '附件预览'"
        tabindex="-1"
      >
        <header class="nb-lb__bar">
          <div class="nb-lb__meta">
            <strong :title="preview.message.name ?? '附件'">{{ preview.message.name || "附件" }}</strong>
            <span>
              {{ preview.message.senderName }} · {{ formatBytes(preview.message.size) }} · {{ formatDate.format(new Date(preview.message.createdAt)) }}
              <template v-if="canNavigate"> · {{ index + 1 }} / {{ total }}</template>
            </span>
          </div>

          <div class="nb-lb__tools">
            <template v-if="isImageCanvas && !isVideoPoster">
              <button type="button" class="nb-lb__icon" title="缩小 (-)" aria-label="缩小" :disabled="zoom <= 0.5" @click="setZoom(zoom - 0.25)">
                <ZoomOut :size="16" aria-hidden="true" />
              </button>
              <button type="button" class="nb-lb__zoom" title="重置为适应窗口 (0)" @click="resetTransform">
                {{ Math.round(zoom * 100) }}%
              </button>
              <button type="button" class="nb-lb__icon" title="放大 (+)" aria-label="放大" :disabled="zoom >= 4" @click="setZoom(zoom + 0.25)">
                <ZoomIn :size="16" aria-hidden="true" />
              </button>
              <button type="button" class="nb-lb__icon" title="顺时针旋转 90° (R)" aria-label="旋转图片" @click="rotate">
                <RotateCw :size="15" aria-hidden="true" />
              </button>
              <i class="nb-lb__sep" aria-hidden="true" />
            </template>

            <button
              type="button"
              class="nb-lb__icon"
              :class="{ 'is-active': infoOpen }"
              title="文件详情 (I)"
              aria-label="切换文件详情"
              :aria-pressed="infoOpen"
              @click="infoOpen = !infoOpen"
            >
              <Info :size="16" aria-hidden="true" />
            </button>
            <button type="button" class="nb-lb__icon" title="关闭 (Esc)" aria-label="关闭预览" @click="emit('close')">
              <X :size="18" aria-hidden="true" />
            </button>
          </div>
        </header>

        <div
          class="nb-lb__stage"
          :class="{ 'is-zoomed': zoom > 1, 'is-dragging': dragging, 'is-info-open': infoOpen }"
          @click.self="emit('close')"
          @wheel="onWheel"
        >
          <button
            v-if="canNavigate"
            type="button"
            class="nb-lb__nav is-prev"
            title="上一个附件 (←)"
            aria-label="上一个附件"
            @click.stop="emit('step', -1)"
          >
            <ChevronLeft :size="24" aria-hidden="true" />
          </button>

          <video
            v-if="preview.playableVideo"
            class="nb-lb__video"
            :src="preview.url"
            controls
            playsinline
            @click.stop
          />

          <div
            v-else
            class="nb-lb__canvas"
            @dblclick.stop="toggleDoubleZoom"
            @pointerdown="onPointerDown"
            @pointermove="onPointerMove"
            @pointerup="onPointerUp"
            @pointercancel="onPointerUp"
          >
            <img
              class="nb-lb__img"
              :src="preview.url"
              :alt="preview.message.name ?? '附件预览'"
              :style="mediaStyle"
              draggable="false"
              @load="onImageLoad"
            />
            <button
              v-if="isVideoPoster"
              type="button"
              class="nb-lb__video-cta"
              @click.stop="emit('open')"
            >
              <Play :size="20" aria-hidden="true" />
              <span>使用系统播放器打开视频</span>
            </button>
          </div>

          <button
            v-if="canNavigate"
            type="button"
            class="nb-lb__nav is-next"
            title="下一个附件 (→)"
            aria-label="下一个附件"
            @click.stop="emit('step', 1)"
          >
            <ChevronRight :size="24" aria-hidden="true" />
          </button>

          <Transition name="nb-lb-info">
            <aside v-if="infoOpen" class="nb-lb__info" aria-label="文件详细信息" @click.stop>
              <div class="nb-lb__info-head">
                <strong>详细信息</strong>
                <button type="button" class="nb-lb__icon" aria-label="关闭详情" @click="infoOpen = false">
                  <X :size="14" aria-hidden="true" />
                </button>
              </div>
              <dl class="nb-lb__dl">
                <div>
                  <dt>文件名称</dt>
                  <dd>
                    <button type="button" class="nb-lb__copy" title="点击复制文件名" @click="emit('copy', preview.message.name || '')">
                      <span>{{ preview.message.name || "附件" }}</span>
                      <Copy :size="11" aria-hidden="true" />
                    </button>
                  </dd>
                </div>
                <div>
                  <dt>文件类型</dt>
                  <dd>{{ thumbnailTypes[preview.kind] }}</dd>
                </div>
                <div>
                  <dt>文件大小</dt>
                  <dd>{{ formatBytes(preview.message.size) }}</dd>
                </div>
                <div v-if="displayDimensions">
                  <dt>{{ preview.isOriginal ? "图像尺寸" : "缩略图尺寸" }}</dt>
                  <dd>{{ displayDimensions }}</dd>
                </div>
                <div>
                  <dt>发送设备</dt>
                  <dd>{{ preview.message.senderName }}</dd>
                </div>
                <div>
                  <dt>发送时间</dt>
                  <dd>{{ formatDate.format(new Date(preview.message.createdAt)) }}</dd>
                </div>
                <div>
                  <dt>当前状态</dt>
                  <dd>{{ fileLabel }}</dd>
                </div>
                <div v-if="path">
                  <dt>本地路径</dt>
                  <dd>
                    <button type="button" class="nb-lb__copy is-mono" title="点击复制完整路径" @click="emit('copy', path)">
                      <span>{{ path }}</span>
                      <Copy :size="11" aria-hidden="true" />
                    </button>
                  </dd>
                </div>
              </dl>
            </aside>
          </Transition>
        </div>

        <footer class="nb-lb__dock" @click.stop>
          <button type="button" class="nb-lb__act" @click="emit('open')">
            <ExternalLink :size="14" aria-hidden="true" />
            <span>{{ preview.kind === "video" ? "播放原视频" : "打开" }}</span>
          </button>
          <button type="button" class="nb-lb__act" @click="emit('reveal')">
            <Folder :size="14" aria-hidden="true" />
            <span>访达显示</span>
          </button>
          <button type="button" class="nb-lb__act" @click="emit('save')">
            <Download :size="14" aria-hidden="true" />
            <span>另存为</span>
          </button>
          <button type="button" class="nb-lb__act" @click="emit('reply')">
            <Reply :size="14" aria-hidden="true" />
            <span>引用</span>
          </button>
          <i class="nb-lb__sep" aria-hidden="true" />
          <button type="button" class="nb-lb__act is-danger" :disabled="!connected" @click="emit('delete', $event)">
            <Trash2 :size="14" aria-hidden="true" />
            <span>删除</span>
          </button>
        </footer>
      </div>
    </Transition>
  </Teleport>
</template>
