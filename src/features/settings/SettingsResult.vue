<script setup lang="ts">
import { VuiButton, VuiInputNumber, VuiSwitch } from "vueui";
import { notify } from "../../utils/notify";
import { ref, watch } from "vue";
import { toMessage, useSettingsStore } from "../../stores/settings";
import type { SnaptransSettings } from "../../types/settings";
import type { SettingsGroupProps } from "./types";
import SettingsGroup from "./SettingsGroup.vue";
import SettingsRow from "./SettingsRow.vue";
import "./settings-result.less";

type SwitchKey = "playSound" | "autoSpeak" | "pinByDefault" | "autoClose";

/** autoCloseSec 最小值（settings.md §2.2 第 18 项） */
const minSec = 2;

const props = defineProps<SettingsGroupProps>();

const emit = defineEmits<{
  update: [patch: Partial<SnaptransSettings>];
}>();

const store = useSettingsStore();
const previewing = ref(false);
/** 输入框草稿：防抖期间是输入值，其余时候跟读回值 */
const secDraft = ref(props.settings.autoCloseSec);
/** 本组件发出、还没结束的秒数写入次数 */
let secWriting = 0;

watch(
  () => [props.settings.autoCloseSec, props.revision] as const,
  ([value]) => { secDraft.value = value; },
);

/** 文案取 settings.md §2.2 第 14–17 项 */
const switches: { key: SwitchKey; label: string }[] = [
  { key: "playSound", label: "完成提示音" },
  { key: "autoSpeak", label: "自动朗读译文" },
  { key: "pinByDefault", label: "钉图窗口默认置顶" },
  { key: "autoClose", label: "自动关闭结果" },
];

function changeSwitch(key: SwitchKey, value: string | number | boolean): void {
  emit("update", { [key]: value === true });
}

function validSec(value: number | undefined): value is number {
  return value !== undefined && Number.isInteger(value) && value >= minSec;
}

/**
 * 写入秒数：直接交给 store 排队写，不经过父组件的 pending（否则写入期间输入框被禁用，会打断输入），卸载过程中也能用
 *
 * 注：不等写入完成；失败用 notify.error 提示并回到读回值
 *
 * @param value 秒数
 * @returns void
 */
function commitSec(value: number): void {
  // 有写入还在排队时不能按读回值跳过：先输 10 再改回原值，若跳过，最后存下的会是 10
  if (secWriting === 0 && value === props.settings.autoCloseSec) {
    return;
  }
  secWriting += 1;
  store
    .patchSnaptrans({ autoCloseSec: value })
    .catch((cause: unknown) => {
      notify.error(toMessage(cause, "保存自动关闭秒数失败"));
      secDraft.value = props.settings.autoCloseSec;
    })
    .finally(() => {
      secWriting -= 1;
    });
}

/** VueUI 失焦提交数值；按回车时主动结束编辑。 */
function commitNumberOnEnter(event: KeyboardEvent): void {
  if (event.target instanceof HTMLInputElement) event.target.blur();
}

function changeSec(value: number | undefined): void {
  if (!validSec(value)) return;
  secDraft.value = value;
  commitSec(value);
}

async function preview(): Promise<void> {
  previewing.value = true;
  try {
    const played = await store.previewSound();
    if (!played) {
      notify.warning("提示音没有播放");
    }
  } catch (cause) {
    notify.error(toMessage(cause, "试听失败"));
  } finally {
    previewing.value = false;
  }
}
</script>

<template>
  <SettingsGroup title="结果">
    <SettingsRow v-for="item in switches" :key="item.key" :label="item.label">
      <VuiButton v-if="item.key === 'playSound'" size="small" :loading="previewing" @click="preview">试听</VuiButton>
      <VuiSwitch
        :checked="settings[item.key]" :aria-label="item.label"
        :loading="pending === item.key"
        :disabled="pending !== null"
        @change="changeSwitch(item.key, $event)"
      />
    </SettingsRow>
    <SettingsRow label="自动关闭秒数">
      <VuiInputNumber
        class="settings-result__number"
        :value="secDraft" aria-label="自动关闭秒数" @keydown.enter="commitNumberOnEnter"
        :min="minSec"
        :step="1"
        :precision="0"
        :disabled="pending !== null || !settings.autoClose"
        @change="changeSec"
      />
    </SettingsRow>
  </SettingsGroup>
</template>
