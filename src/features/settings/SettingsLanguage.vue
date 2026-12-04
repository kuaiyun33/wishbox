<script setup lang="ts">
import { VuiRadioButtonGroup, VuiSelect } from "vueui";
import type { CopyMode, SnaptransSettings, ViewMode } from "../../types/settings";
import { languages } from "../snaptrans/languages";
import type { SettingsGroupProps } from "./types";
import SettingsGroup from "./SettingsGroup.vue";
import SettingsRow from "./SettingsRow.vue";

defineProps<SettingsGroupProps>();

const emit = defineEmits<{
  update: [patch: Partial<SnaptransSettings>];
}>();

const languageOptions = languages.map(({ code, name }) => ({ value: code, label: name }));

const viewModes: { value: ViewMode; label: string }[] = [
  { value: "contrast", label: "对照" },
  { value: "original", label: "原文" },
  { value: "translated", label: "译文" },
];

const copyModes: { value: CopyMode; label: string }[] = [
  { value: "none", label: "不复制" },
  { value: "translation", label: "译文" },
  { value: "original", label: "原文" },
  { value: "contrast", label: "对照" },
];

function changeLang(key: "fromLang" | "toLang", value: unknown): void {
  if (typeof value === "string") {
    emit("update", { [key]: value });
  }
}

function changeViewMode(value: unknown): void {
  const next = viewModes.find((item) => item.value === value);
  if (next) {
    emit("update", { viewMode: next.value });
  }
}

function changeCopyMode(value: unknown): void {
  const next = copyModes.find((item) => item.value === value);
  if (next) {
    emit("update", { copyMode: next.value });
  }
}
</script>

<template>
  <!-- 截图翻译页 v2：分组列表，卡外分组名「语言」（P10 改名沿用），标签左、控件右 -->
  <SettingsGroup title="语言">
    <SettingsRow label="源语言">
      <VuiSelect
        class="settings-row__select"
        :value="settings.fromLang" :options="languageOptions" aria-label="源语言"
        :loading="pending === 'fromLang'"
        :disabled="pending !== null"
        @change="changeLang('fromLang', $event)"
      />
    </SettingsRow>
    <SettingsRow label="目标语言">
      <VuiSelect
        class="settings-row__select"
        :value="settings.toLang" :options="languageOptions" aria-label="目标语言"
        :loading="pending === 'toLang'"
        :disabled="pending !== null"
        @change="changeLang('toLang', $event)"
      />
    </SettingsRow>
    <SettingsRow label="默认展示">
      <VuiRadioButtonGroup size="small" :value="settings.viewMode" :options="viewModes" :disabled="pending !== null" aria-label="默认展示" @change="changeViewMode" />
    </SettingsRow>
    <SettingsRow label="完成后复制">
      <VuiSelect
        class="settings-row__select"
        :value="settings.copyMode" :options="copyModes" aria-label="完成后复制"
        :loading="pending === 'copyMode'"
        :disabled="pending !== null"
        @change="changeCopyMode"
      />
    </SettingsRow>
  </SettingsGroup>
</template>
