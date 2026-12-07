<script setup lang="ts">
import { VuiButton as Button, VuiEmpty as Empty, VuiInput as Input, VuiSelect as Select, VuiTag as Tag } from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { Copy, FolderOpen, RefreshCw, Trash2 } from "@lucide/vue";
import { computed, onMounted, ref } from "vue";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { DoubaoLogEntry } from "../../types/doubaoMedia";
import { extractErrorMessage, formatShortTime } from "./format";

const store = useDoubaoMediaStore();
const scope = ref<"activity" | "requests" | "boot">("activity");
const levelFilter = ref("all");
const keyword = ref("");
const loading = ref(false);
const detailOpen = ref(false);
const activeEntry = ref<DoubaoLogEntry | null>(null);

const levelOptions = [
  { value: "all", label: "全部级别" },
  { value: "success", label: "成功" },
  { value: "info", label: "信息" },
  { value: "warn", label: "警告" },
  { value: "error", label: "错误" },
];

const filteredEntries = computed(() => {
  const source = scope.value === "activity" ? store.logs.activity : store.logs.requests;
  const kw = keyword.value.trim().toLowerCase();
  return source.filter((item) => {
    if (levelFilter.value !== "all" && item.level !== levelFilter.value) return false;
    if (!kw) return true;
    return (
      item.message.toLowerCase().includes(kw) ||
      item.source.toLowerCase().includes(kw) ||
      JSON.stringify(item.detail ?? "").toLowerCase().includes(kw)
    );
  });
});

const filteredBootLines = computed(() => {
  const kw = keyword.value.trim().toLowerCase();
  if (!kw) return store.logs.boot;
  return store.logs.boot.filter((line) => line.toLowerCase().includes(kw));
});

function tagColor(level: string): "green" | "blue" | "orange" | "red" | "neutral" {
  if (level === "success") return "green";
  if (level === "warn") return "orange";
  if (level === "error") return "red";
  if (level === "info") return "blue";
  return "neutral";
}

async function refresh(): Promise<void> {
  loading.value = true;
  try {
    await store.loadLogs(150);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    loading.value = false;
  }
}

async function copyAll(): Promise<void> {
  const text =
    scope.value === "boot"
      ? filteredBootLines.value.join("\n")
      : filteredEntries.value.map((e) => `[${e.ts}] [${e.level.toUpperCase()}] ${e.message}`).join("\n");
  if (!text) {
    Message.warning("当前没有可复制的日志");
    return;
  }
  try {
    await navigator.clipboard.writeText(text);
    Message.success("当前日志已复制到剪贴板");
  } catch {
    Message.error("复制失败");
  }
}

async function clearCurrent(): Promise<void> {
  try {
    await store.clearLogs(scope.value);
    Message.success("已清空当前分类日志");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

function openDetail(item: DoubaoLogEntry): void {
  if (!item.detail) return;
  activeEntry.value = item;
  detailOpen.value = true;
}

onMounted(() => {
  void refresh();
});
</script>

<template>
  <div class="dm-stack">
    <section class="dm-panel">
      <div class="dm-toolbar">
        <div class="dm-toolbar__group">
          <div class="dm-seg" role="tablist" aria-label="日志分类">
            <button
              type="button"
              class="dm-seg__btn"
              :class="{ 'is-active': scope === 'activity' }"
              @click="scope = 'activity'"
            >
              活动日志<span class="dm-seg__count">{{ store.logs.activity.length }}</span>
            </button>
            <button
              type="button"
              class="dm-seg__btn"
              :class="{ 'is-active': scope === 'requests' }"
              @click="scope = 'requests'"
            >
              网关请求<span class="dm-seg__count">{{ store.logs.requests.length }}</span>
            </button>
            <button
              type="button"
              class="dm-seg__btn"
              :class="{ 'is-active': scope === 'boot' }"
              @click="scope = 'boot'"
            >
              启动日志<span class="dm-seg__count">{{ store.logs.boot.length }}</span>
            </button>
          </div>
        </div>

        <div class="dm-toolbar__group">
          <Select
            v-if="scope !== 'boot'"
            v-model:value="levelFilter"
            :options="levelOptions"
            style="width: 112px;"
          />
          <Input
            v-model:value="keyword"
            placeholder="搜索日志关键字..."
            clearable
            style="width: 180px;"
          />
          <Button size="small" variant="soft" tone="neutral" :loading="loading" @click="refresh">
            <template #icon-before><RefreshCw :size="12" /></template>
            刷新
          </Button>
          <Button size="small" variant="soft" tone="neutral" @click="copyAll">
            <template #icon-before><Copy :size="12" /></template>
            复制
          </Button>
          <Button size="small" variant="text" tone="neutral" @click="store.openTarget('data')">
            <template #icon-before><FolderOpen :size="12" /></template>
            目录
          </Button>
          <Button size="small" variant="text" tone="error" @click="clearCurrent">
            <template #icon-before><Trash2 :size="12" /></template>
            清空
          </Button>
        </div>
      </div>

      <template v-if="scope !== 'boot'">
        <div v-if="filteredEntries.length" class="dm-log-list">
          <div
            v-for="(entry, idx) in filteredEntries"
            :key="`${entry.ts}-${idx}`"
            class="dm-log-row"
            :class="{ 'is-clickable': Boolean(entry.detail) }"
            @click="openDetail(entry)"
          >
            <span class="dm-log-row__ts">{{ formatShortTime(entry.ts) }}</span>
            <Tag size="small" :color="tagColor(entry.level)">{{ entry.level.toUpperCase() }}</Tag>
            <span class="dm-log-row__msg">{{ entry.message }}</span>
            <span v-if="entry.detail" class="dm-hint" style="flex-shrink: 0;">JSON →</span>
          </div>
        </div>
        <Empty v-else :image="false" description="当前筛选条件下暂无日志记录。" />
      </template>

      <template v-else>
        <pre v-if="filteredBootLines.length" class="dm-code-block">{{ filteredBootLines.join("\n") }}</pre>
        <Empty v-else :image="false" description="暂无启动引导日志（media_boot.log）。" />
      </template>
    </section>

    <Drawer
      v-model:visible="detailOpen"
      title="日志 JSON 详情"
      :width="'min(560px, 100vw)'"
      :footer="false"
      unmount-on-close
    >
      <div v-if="activeEntry" class="dm-stack">
        <div class="dm-hint">{{ activeEntry.ts }} · {{ activeEntry.message }}</div>
        <pre class="dm-code-block">{{ JSON.stringify(activeEntry.detail, null, 2) }}</pre>
      </div>
    </Drawer>
  </div>
</template>
