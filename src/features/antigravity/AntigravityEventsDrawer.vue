<script setup lang="ts">
import { VuiButton as Button, VuiEmpty as Empty, VuiTag as Tag } from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { Trash2 } from "@lucide/vue";
import { useAntigravityStore } from "../../stores/antigravity";
import {
  extractErrorMessage,
  formatDateTimeFull,
  formatUnixSecondsDetailed,
} from "./format";

const visible = defineModel<boolean>("visible", { required: true });
const store = useAntigravityStore();

function levelColor(level: string): string {
  switch (level) {
    case "success":
      return "green";
    case "warning":
      return "orange";
    case "error":
      return "red";
    default:
      return "gray";
  }
}

async function handleClear(): Promise<void> {
  try {
    await store.clearEvents();
    Message.success("已清空操作记录");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="Antigravity 操作记录"
    :width="'min(540px, 94vw)'"
    :footer="false"
    unmount-on-close
  >
    <div class="ag-events">
      <div class="ag-events__head">
        <span class="ag-muted-xs">共记录最近 {{ store.events.length }} 条操作（含后台自动刷新）</span>
        <Button
          v-if="store.events.length > 0"
          size="small"
          variant="text" tone="neutral"
          @click="handleClear"
        >
          <template #icon-before><Trash2 :size="13" /></template>
          清空记录
        </Button>
      </div>

      <div v-if="store.events.length > 0" class="ag-events__list">
        <div v-for="item in store.events" :key="item.id" class="ag-event-row">
          <div class="ag-event-row__top">
            <Tag size="small" :color="levelColor(item.level)">{{ item.action }}</Tag>
            <span class="ag-event-row__time" :title="formatDateTimeFull(item.timestamp)">
              {{ formatUnixSecondsDetailed(item.timestamp, store.nowMs) }}
            </span>
          </div>
          <p class="ag-event-row__summary">{{ item.summary }}</p>
        </div>
      </div>

      <Empty v-else description="暂无操作记录" />
    </div>
  </Drawer>
</template>
