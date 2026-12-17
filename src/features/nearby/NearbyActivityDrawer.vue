<script setup lang="ts">
import { ArrowDownLeft, ArrowUpRight, ChevronRight, Pause, Play } from "@lucide/vue";
import { VuiButton, VuiDrawer, VuiDrawerBody, VuiDrawerHeader, VuiProgress, VuiTag } from "vueui";
import type { NearbyMessage, NearbyTransfer } from "../../types/nearby";
import { fileToneClass, fileTypeIcon, formatBytes, statusLabels, transferProgress, transferStatusColor } from "./format";
import NearbyFileThumb from "./NearbyFileThumb.vue";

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

function isLocalComplete(message: NearbyMessage): boolean {
  return props.byTransferId.get(message.id)?.status === "complete";
}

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
              type="button"
              class="nb-drawer-file"
              :title="isLocalComplete(message) ? '预览或打开附件' : '定位到消息'"
              @click="emit('openFile', message)"
            >
              <NearbyFileThumb :file="message" :available="open && isLocalComplete(message)" />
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
