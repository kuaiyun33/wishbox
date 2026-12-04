<script setup lang="ts">
import { VuiSwitch } from "vueui";
import type { SnaptransSettings } from "../../types/settings";
import type { SettingsGroupProps } from "./types";
import SettingsGroup from "./SettingsGroup.vue";
import SettingsRow from "./SettingsRow.vue";

type SwitchKey = "ocrAccurate" | "showBoxes" | "mergeLines" | "keepLineBreaks";

defineProps<SettingsGroupProps>();

const emit = defineEmits<{
  update: [patch: Partial<SnaptransSettings>];
}>();

/** 文案取 settings.md §2.2 第 19–22 项 */
const switches: { key: SwitchKey; label: string }[] = [
  { key: "ocrAccurate", label: "OCR 精确模式（更准稍慢）" },
  { key: "showBoxes", label: "显示识别框" },
  { key: "mergeLines", label: "多行合并成一句再翻译" },
  { key: "keepLineBreaks", label: "保留原文换行" },
];

function changeSwitch(key: SwitchKey, value: string | number | boolean): void {
  emit("update", { [key]: value === true });
}
</script>

<template>
  <SettingsGroup title="识别">
    <SettingsRow v-for="item in switches" :key="item.key" :label="item.label">
      <!-- settings.md §2.3：合并多行时「保留原文换行」只置灰，存储值不改 -->
      <VuiSwitch
        :checked="settings[item.key]" :aria-label="item.label"
        :loading="pending === item.key"
        :disabled="pending !== null || (item.key === 'keepLineBreaks' && settings.mergeLines)"
        @change="changeSwitch(item.key, $event)"
      />
    </SettingsRow>
  </SettingsGroup>
</template>
