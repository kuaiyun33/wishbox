<script setup lang="ts">
import { notify } from "../../utils/notify";
import { ref } from "vue";
import { notifyHotkeyResult, useHotkeyRecording } from "../../composables/useHotkeyRecording";
import { toMessage, useSettingsStore } from "../../stores/settings";
import type { HotkeySlot } from "../../types/settings";
import SnaptransHotkey from "../snaptrans/SnaptransHotkey.vue";
import SettingsGroup from "./SettingsGroup.vue";
import SettingsSkeleton from "./SettingsSkeleton.vue";

const store = useSettingsStore();

/** 4 个槽位，文案取 settings.md §2.2 第 1–4 项 */
const slots: { slot: HotkeySlot; label: string }[] = [
  { slot: "capture", label: "开始截图" },
  { slot: "recapture", label: "重新截图" },
  { slot: "clipboard", label: "翻译剪贴板" },
  { slot: "toggleResult", label: "显示/隐藏结果" },
];

const savingSlot = ref<HotkeySlot | null>(null);
/** 暂停、恢复、改键共用一条队列按顺序发（composables/useHotkeyRecording.ts） */
const { enqueue, beforeRecord, onRecording } = useHotkeyRecording();

function change(slot: HotkeySlot, accelerator: string | null): void {
  void enqueue(async () => {
    savingSlot.value = slot;
    try {
      notifyHotkeyResult(await store.setHotkey(slot, accelerator), "set");
    } catch (cause) {
      // 格式不对、没有修饰键、和别的槽位重复：显示后端返回的文字
      notify.error(toMessage(cause, "设置快捷键失败"));
    } finally {
      savingSlot.value = null;
    }
  });
}

function reset(slot: HotkeySlot): void {
  void enqueue(async () => {
    savingSlot.value = slot;
    try {
      notifyHotkeyResult(await store.resetHotkey(slot), "reset");
    } catch (cause) {
      notify.error(toMessage(cause, "恢复默认快捷键失败"));
    } finally {
      savingSlot.value = null;
    }
  });
}
</script>

<template>
  <SettingsGroup title="快捷键">
    <template v-if="$slots.actions" #actions><slot name="actions" /></template>
    <template v-if="store.hotkeys || !store.error" #default>
      <template v-if="store.hotkeys">
        <SnaptransHotkey
          v-for="item in slots"
          :key="item.slot"
          :label="item.label"
          :status="store.hotkeys[item.slot]"
          :saving="savingSlot === item.slot"
          :before-record="beforeRecord"
          @change="change(item.slot, $event)"
          @reset="reset(item.slot)"
          @recording="onRecording"
        />
      </template>
      <SettingsSkeleton v-else />
    </template>
  </SettingsGroup>
</template>
