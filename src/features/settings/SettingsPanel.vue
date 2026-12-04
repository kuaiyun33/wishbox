<script setup lang="ts">
import { VuiAlert } from "vueui";
import { notify } from "../../utils/notify";
import { computed, ref } from "vue";
import { toMessage, useSettingsStore } from "../../stores/settings";
import type { SnaptransSettings } from "../../types/settings";
import SettingsHotkeys from "./SettingsHotkeys.vue";
import SettingsLanguage from "./SettingsLanguage.vue";
import SettingsOverlay from "./SettingsOverlay.vue";
import SettingsRecognition from "./SettingsRecognition.vue";
import SettingsResult from "./SettingsResult.vue";
import "./settings-panel.less";

/** 截图翻译设置及快捷键。系统权限提示由页面统一处理。 */
const store = useSettingsStore();
const pending = ref<keyof SnaptransSettings | null>(null);
const revision = ref(0);

const settings = computed(() => store.snapshot?.snaptrans ?? null);
/** 还没结束的写入次数 */
let writing = 0;

/**
 * 改一项截图翻译设置：交给 store 排队写入（轮到时用最新读回拼整份），显示值等读回再变
 *
 * 注：写入进行中再来的改动不丢，排在后面依次写
 *
 * @param patch 要改的字段
 * @returns void
 */
async function update(patch: Partial<SnaptransSettings>): Promise<void> {
  const key = Object.keys(patch)[0] as keyof SnaptransSettings | undefined;
  if (!key) {
    return;
  }
  writing += 1;
  pending.value = key;
  try {
    await store.patchSnaptrans(patch);
  } catch (cause) {
    notify.error(toMessage(cause, "保存设置失败"));
  } finally {
    writing -= 1;
    if (writing === 0) {
      pending.value = null;
    }
    revision.value += 1;
  }
}
</script>

<template>
  <section class="settings-panel" aria-label="截图偏好">
    <VuiAlert v-if="store.error" type="danger" :closable="false" flex :message="store.error" />
    <VuiAlert v-for="warning in store.snapshot?.warnings ?? []" :key="warning" type="warning" :closable="false" flex :message="warning" />
    <div class="settings-panel__groups">
      <SettingsHotkeys>
        <template v-if="$slots.hotkeyActions" #actions><slot name="hotkeyActions" /></template>
      </SettingsHotkeys>
      <template v-if="settings">
        <SettingsLanguage :settings="settings" :pending="pending" :revision="revision" @update="update" />
        <SettingsResult :settings="settings" :pending="pending" :revision="revision" @update="update" />
        <SettingsRecognition :settings="settings" :pending="pending" :revision="revision" @update="update" />
        <SettingsOverlay class="settings-panel__overlay" :settings="settings" :pending="pending" :revision="revision" @update="update" />
      </template>
    </div>
  </section>
</template>
