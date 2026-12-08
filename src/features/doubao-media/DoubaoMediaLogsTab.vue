<script setup lang="ts">
import { VuiButton as Button, VuiEmpty as Empty, VuiInput as Input, VuiSelect as Select, VuiTag as Tag, VuiTabs as Tabs } from "vueui";
import { Drawer } from "../shared/account-controls";
import { Copy, FolderOpen, RefreshCw, Trash2 } from "@lucide/vue";
import DoubaoMediaNightwatchLog from "./DoubaoMediaNightwatchLog.vue";
import { formatShortTime } from "./format";
import { useDoubaoMediaLogs } from "./useDoubaoMediaLogs";

const {
  store, scope, logTabs, setScope, gatewayBaseUrl, levelFilter, keyword, loading, detailOpen, activeEntry,
  levelOptions, filteredEntries, filteredBootLines, tagColor, refresh, copyAll, clearCurrent, openDetail,
} = useDoubaoMediaLogs();
</script>

<template>
  <div class="dm-stack">
    <section class="dm-panel">
      <Tabs
          :active-name="scope"
          :options="logTabs"
          type="pipeline"
          aria-label="日志分类"
          @update:active-name="setScope"
      >
        <template #content>
          <div class="dm-stack dm-logs__content">
            <div v-if="scope !== 'verification'" class="dm-toolbar__group">
              <div v-if="scope !== 'boot'" class="dm-logs__level">
                <Select v-model:value="levelFilter" :options="levelOptions" aria-label="日志级别" />
              </div>
              <div class="dm-logs__search">
                <Input v-model:value="keyword" placeholder="搜索日志关键字..." aria-label="搜索日志关键字" clearable />
              </div>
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

          <DoubaoMediaNightwatchLog v-if="scope === 'verification'" :base-url="gatewayBaseUrl" />

          <template v-else-if="scope !== 'boot'">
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
                <span v-if="entry.detail" class="dm-hint dm-logs__detail-link">JSON →</span>
              </div>
            </div>
            <Empty v-else :image="false" description="当前筛选条件下暂无日志记录。" />
          </template>

          <template v-else>
            <pre v-if="filteredBootLines.length" class="dm-code-block">{{ filteredBootLines.join("\n") }}</pre>
            <Empty v-else :image="false" description="暂无启动引导日志（media_boot.log）。" />
          </template>
          </div>
        </template>
      </Tabs>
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

<style scoped lang="less" src="./logs-tab.less"></style>
