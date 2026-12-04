<script setup lang="ts">
import { VuiSlider } from "vueui";
import { notify } from "../../utils/notify";
import { computed, ref, watch } from "vue";
import { usePageLeave } from "../../composables/usePageLeave";
import { toMessage, useSettingsStore } from "../../stores/settings";
import type { SnaptransSettings } from "../../types/settings";
import type { SettingsGroupProps } from "./types";
import SettingsGroup from "./SettingsGroup.vue";
import SettingsRow from "./SettingsRow.vue";
import "./settings-overlay.less";

/** 停止拖动多久后写入<ms>；Slider 拖动中每一步都发 change，没有拖动结束事件 */
const commitDelayMs = 300;

const props = defineProps<SettingsGroupProps>();

const emit = defineEmits<{
  update: [patch: Partial<SnaptransSettings>];
}>();

const store = useSettingsStore();

/** 滑块草稿，只用于拖动中的预览；写入失败时按 revision 回到读回值 */
const draft = ref(props.settings.overlayAlpha);
let timer: number | null = null;

watch(
  () => [props.settings.overlayAlpha, props.revision] as const,
  ([value]) => {
    if (timer === null) {
      draft.value = value;
    }
  },
);

/** 预览色取自 settings.md §2.2 第 23 项 rgba(11,11,16,alpha)，三元组放在 app.less 的 --app-overlay-mask-rgb（亮暗同值，和真实遮罩一致） */
const previewStyle = computed(() => ({ backgroundColor: `rgba(var(--app-overlay-mask-rgb), ${draft.value})` }));
const percent = computed(() => `${Math.round(draft.value * 100)}%`);

function clearTimer(): void {
  if (timer !== null) {
    window.clearTimeout(timer);
    timer = null;
  }
}

function change(value: number | number[]): void {
  if (typeof value !== "number") {
    return;
  }
  draft.value = value;
  clearTimer();
  timer = window.setTimeout(() => {
    timer = null;
    if (draft.value !== props.settings.overlayAlpha) {
      emit("update", { overlayAlpha: draft.value });
    }
  }, commitDelayMs);
}

/**
 * 还在防抖里没写入的值立即写掉：直接交给 store 排队写，不经过父组件，所以卸载过程中也能用
 *
 * 注：不等写入完成；失败用 notify.error 提示
 *
 * @returns void
 */
function flush(): void {
  if (timer === null) {
    return;
  }
  clearTimer();
  const value = draft.value;
  if (value === props.settings.overlayAlpha) {
    return;
  }
  store.patchSnaptrans({ overlayAlpha: value }).catch((cause: unknown) => {
    notify.error(toMessage(cause, "保存遮罩浓度失败"));
    if (timer === null) {
      draft.value = props.settings.overlayAlpha;
    }
  });
}

// 离开页面、关窗前把防抖里没写入的值立即写掉
usePageLeave(flush);
</script>

<template>
  <SettingsGroup title="遮罩">
    <SettingsRow label="框选遮罩浓度" stretch>
      <div class="settings-overlay__line">
        <!-- SQ16 已定（总架构 2026-10-17）：0.2–0.9 -->
        <VuiSlider
          class="settings-overlay__slider"
          :value="draft" aria-label="框选遮罩浓度"
          :min="0.2"
          :max="0.9"
          :step="0.01"
          :disabled="pending !== null"
          @change="change"
        />
        <span class="settings-overlay__value">{{ percent }}</span>
        <!-- 底下垫一块浅色图样，暗黑主题下也看得出遮罩深浅 -->
        <div class="settings-overlay__sample">
          <div class="settings-overlay__preview" :style="previewStyle" />
        </div>
      </div>
    </SettingsRow>
  </SettingsGroup>
</template>
