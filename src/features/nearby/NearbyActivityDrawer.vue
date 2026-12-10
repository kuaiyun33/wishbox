<script setup lang="ts">
import { ArrowDownLeft, ArrowUpRight, ChevronRight, Pause, Play } from "@lucide/vue";
import { invoke } from "@tauri-apps/api/core";
import { onBeforeUnmount, ref, watch } from "vue";
import { VuiButton, VuiDrawer, VuiDrawerBody, VuiDrawerHeader, VuiProgress, VuiTag } from "vueui";
import type { NearbyMessage, NearbyThumbnail, NearbyTransfer } from "../../types/nearby";
import { fileToneClass, fileTypeIcon, formatBytes, statusLabels, transferProgress, transferStatusColor } from "./format";

const props = defineProps<{
  open: boolean;
  connected: boolean;
  activeTransfers: NearbyTransfer[];
  latestFiles: NearbyMessage[];
  byTransferId: Map<string, NearbyTransfer>;
  fileBusy: Set<string>;
  messageFileLabel: (message: NearbyMessage) => string;
}>();

const emit = defineEmits<{
  "update:open": [open: boolean];
  viewTransfers: [];
  viewFilesHistory: [];
  fileAction: [id: string, action: string];
  openFile: [message: NearbyMessage];
}>();

const thumbnails = ref<Record<string, NearbyThumbnail>>({});
const requested = new Set<string>();
const rowElements = new Map<string, Element>();
const pendingMeta = new Map<string, { id: string; name: string }>();
let observer: IntersectionObserver | null = null;
let disposed = false;

function thumbKey(message: NearbyMessage): string {
  return `${message.id}:${message.name ?? ""}`;
}

function isLocalComplete(message: NearbyMessage): boolean {
  return props.byTransferId.get(message.id)?.status === "complete";
}

function loadThumbnail(key: string, id: string, name: string) {
  if (requested.has(key)) return;
  requested.add(key);
  void invoke<NearbyThumbnail | null>("nearby_thumbnail", { id, name })
    .then((result) => {
      if (disposed || !result || result.width <= 0 || result.height <= 0) return;
      thumbnails.value = { ...thumbnails.value, [key]: result };
    })
    .catch(() => {
      requested.delete(key);
    });
}

function ensureObserver(): IntersectionObserver {
  if (observer) return observer;
  observer = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      const key = (entry.target as HTMLElement).dataset.thumbKey;
      observer?.unobserve(entry.target);
      if (!key) continue;
      const meta = pendingMeta.get(key);
      if (meta) loadThumbnail(key, meta.id, meta.name);
    }
  }, { rootMargin: "120px" });
  return observer;
}

function bindFileRow(message: NearbyMessage, el: unknown) {
  const key = thumbKey(message);
  const previous = rowElements.get(key);
  const element = el instanceof Element ? el : null;
  if (previous && previous !== element) {
    observer?.unobserve(previous);
    rowElements.delete(key);
  }
  if (!element) {
    pendingMeta.delete(key);
    return;
  }
  (element as HTMLElement).dataset.thumbKey = key;
  rowElements.set(key, element);
  pendingMeta.set(key, { id: message.id, name: message.name ?? "" });
  if (props.open && isLocalComplete(message) && !requested.has(key)) {
    ensureObserver().observe(element);
  }
}

watch(
  [() => props.open, () => props.latestFiles, () => props.byTransferId],
  ([open, files]) => {
    if (!open) {
      observer?.disconnect();
      return;
    }
    const io = ensureObserver();
    for (const message of files) {
      if (!isLocalComplete(message)) continue;
      const key = thumbKey(message);
      if (requested.has(key)) continue;
      pendingMeta.set(key, { id: message.id, name: message.name ?? "" });
      const element = rowElements.get(key);
      if (element) io.observe(element);
    }
  },
  { flush: "post", immediate: true },
);

onBeforeUnmount(() => {
  disposed = true;
  observer?.disconnect();
  observer = null;
  rowElements.clear();
  pendingMeta.clear();
});

function close() {
  emit("update:open", false);
}
</script>

<template>
  <VuiDrawer
    class="nb-below-titlebar"
    :open="open"
    placement="right"
    width="min(352px, 88vw)"
    aria-label="传输与最近文件"
    mask-closable
    @close="close"
    @update:open="emit('update:open', $event)"
  >
    <VuiDrawerHeader title="传输与最近文件" @close="close" />
    <VuiDrawerBody>
      <div class="nb-drawer-stack">
        <section class="nb-drawer-section" aria-label="进行中的传输">
          <header class="nb-drawer-section__head">
            <span class="nb-drawer-section__title">
              <strong>进行中</strong>
              <em v-if="activeTransfers.length">{{ activeTransfers.length }}</em>
            </span>
            <VuiButton size="small" variant="text" tone="brand" @click="emit('viewTransfers')">
              全部任务
              <template #icon-after><ChevronRight :size="13" aria-hidden="true" /></template>
            </VuiButton>
          </header>

          <p v-if="!activeTransfers.length" class="nb-drawer-empty">暂无进行中的传输任务</p>

          <div v-else class="nb-drawer-rows">
            <article v-for="item in activeTransfers.slice(0, 6)" :key="item.id" class="nb-drawer-transfer">
              <div class="nb-drawer-transfer__top">
                <component
                  :is="fileTypeIcon(item.name)"
                  :size="17"
                  class="nb-file-glyph"
                  :class="fileToneClass(item.name)"
                  aria-hidden="true"
                />
                <div class="nb-copy-col">
                  <strong :title="item.name">{{ item.name }}</strong>
                  <small class="nb-meta-inline">
                    <ArrowUpRight v-if="item.upload" :size="11" aria-hidden="true" />
                    <ArrowDownLeft v-else :size="11" aria-hidden="true" />
                    {{ formatBytes(item.offset) }} / {{ formatBytes(item.size) }} · {{ transferProgress(item) }}%
                  </small>
                </div>
                <button
                  v-if="item.status === 'running'"
                  type="button"
                  class="nb-bare-btn"
                  title="暂停传输"
                  aria-label="暂停传输"
                  :disabled="fileBusy.has(item.id)"
                  @click="emit('fileAction', item.id, 'pause')"
                >
                  <Pause :size="14" aria-hidden="true" />
                </button>
                <button
                  v-else-if="item.status === 'paused'"
                  type="button"
                  class="nb-bare-btn is-accent"
                  title="继续传输"
                  aria-label="继续传输"
                  :disabled="!connected || fileBusy.has(item.id)"
                  @click="emit('fileAction', item.id, 'resume')"
                >
                  <Play :size="14" aria-hidden="true" />
                </button>
                <VuiTag v-else size="small" :color="transferStatusColor(item.status)">
                  {{ statusLabels[item.status] }}
                </VuiTag>
              </div>
              <VuiProgress
                type="line"
                size="small"
                width="100%"
                :value="transferProgress(item)"
                :progress-color="item.status === 'paused' ? 'var(--app-muted)' : 'var(--app-accent)'"
                :show-label="false"
                :aria-label="`${item.name} 传输进度`"
              />
            </article>
          </div>
        </section>

        <section class="nb-drawer-section" aria-label="最近文件">
          <header class="nb-drawer-section__head">
            <span class="nb-drawer-section__title">
              <strong>最近文件</strong>
              <em v-if="latestFiles.length">{{ latestFiles.length }}</em>
            </span>
            <VuiButton size="small" variant="text" tone="brand" @click="emit('viewFilesHistory')">
              查看历史
              <template #icon-after><ChevronRight :size="13" aria-hidden="true" /></template>
            </VuiButton>
          </header>

          <p v-if="!latestFiles.length" class="nb-drawer-empty">群组里还没有共享文件</p>

          <div v-else class="nb-drawer-rows">
            <button
              v-for="message in latestFiles"
              :key="message.id"
              :ref="(el) => bindFileRow(message, el)"
              type="button"
              class="nb-drawer-file"
              :title="isLocalComplete(message) ? '预览或打开附件' : '定位到消息'"
              @click="emit('openFile', message)"
            >
              <span v-if="thumbnails[thumbKey(message)]" class="nb-drawer-thumb">
                <img
                  :src="`data:image/png;base64,${thumbnails[thumbKey(message)].data}`"
                  :alt="message.name ?? '附件预览'"
                  loading="lazy"
                />
                <Play
                  v-if="thumbnails[thumbKey(message)].kind === 'video'"
                  :size="14"
                  class="nb-drawer-thumb__play"
                  aria-hidden="true"
                />
              </span>
              <span v-else class="nb-drawer-glyph-slot" aria-hidden="true">
                <component
                  :is="fileTypeIcon(message.name)"
                  :size="19"
                  class="nb-file-glyph"
                  :class="fileToneClass(message.name)"
                />
              </span>
              <span class="nb-copy-col">
                <strong :title="message.name ?? '附件'">{{ message.name || "附件" }}</strong>
                <small>{{ message.senderName }} · {{ formatBytes(message.size) }} · {{ messageFileLabel(message) }}</small>
              </span>
              <ChevronRight :size="14" class="nb-drawer-file__arrow" aria-hidden="true" />
            </button>
          </div>
        </section>
      </div>
    </VuiDrawerBody>
  </VuiDrawer>
</template>
