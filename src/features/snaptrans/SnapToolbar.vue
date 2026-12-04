<script setup lang="ts">
import { computed, ref } from "vue";
import type { GetTextType } from "../../types/snaptrans";
import { extractOptions } from "./extract";
import { languageName } from "./languages";
import SnapExtractMenu from "./SnapExtractMenu.vue";
import SnapLangPopover from "./SnapLangPopover.vue";
import "./snap-toolbar.less";

/** 工具栏状态：S4 加载中 / S5 有结果 / S13 出错 */
export type ToolbarState = "loading" | "ready" | "error";

const props = defineProps<{
  state: ToolbarState;
  sourceLang: string;
  targetLang: string;
  comparisonOn: boolean;
  preferredFormat: GetTextType;
  /** 弹出层向上展开 */
  popUp: boolean;
}>();

const emit = defineEmits<{
  sourceLang: [code: string];
  targetLang: [code: string];
  swap: [];
  comparison: [];
  toggleView: [];
  copyTranslated: [];
  toTab: [];
  pin: [];
  exit: [];
  reload: [];
  extract: [type: GetTextType];
}>();

type Popup = "source" | "target" | "extract";

const popup = ref<Popup | null>(null);
const ready = computed(() => props.state === "ready");
const preferred = computed(() => extractOptions.find(item => item.type === props.preferredFormat) ?? extractOptions[3]);

/** 六个图标按钮，中心位置按规格 §6.3 S5 的相对 pt */
const icons = computed(() => [
  { key: "toggle", tip: "切换原文译文", center: 283, size: 20, src: ready.value ? "/snaptrans/png/toggle__rep2.png" : "/snaptrans/png/toggle_grey__rep2.png", enabled: ready.value },
  { key: "copyTranslated", tip: "截图译图", center: 315, size: 20, src: ready.value ? "/snaptrans/png/saveImg__rep2.png" : "/snaptrans/png/saveImg_grey__rep2.png", enabled: ready.value },
  { key: "toTab", tip: "打开截图翻译设置", center: 364, size: 20, src: ready.value ? "/snaptrans/png/toTab__rep2.png" : "/snaptrans/png/toTab_grey__rep2.png", enabled: ready.value },
  // 钉住在加载态仍用 ic_stick__rep0（和 ic_stick_grey 像素相同，§6.3 S4 / §13.1 U15）
  { key: "pin", tip: "钉住", center: 397, size: 16, src: "/snaptrans/png/ic_stick__rep0.png", enabled: ready.value },
  { key: "exit", tip: "退出截屏", center: 428, size: 20, src: "/snaptrans/png/exit__rep2.png", enabled: true },
  { key: "reload", tip: "重新截屏", center: 460, size: 16, src: "/snaptrans/png/reload__rep0.png", enabled: true },
]);

function toggle(next: Popup): void {
  popup.value = popup.value === next ? null : next;
}

function onIcon(key: string): void {
  popup.value = null;
  switch (key) {
    case "toggle":
      emit("toggleView");
      break;
    case "copyTranslated":
      emit("copyTranslated");
      break;
    case "toTab":
      emit("toTab");
      break;
    case "pin":
      emit("pin");
      break;
    case "exit":
      emit("exit");
      break;
    case "reload":
      emit("reload");
      break;
  }
}

function pickSource(code: string): void {
  popup.value = null;
  emit("sourceLang", code);
}

function pickTarget(code: string): void {
  popup.value = null;
  emit("targetLang", code);
}

function pickExtract(type: GetTextType): void {
  popup.value = null;
  emit("extract", type);
}

/**
 * 关掉弹出层
 *
 * @returns void
 */
function closePopup(): void {
  popup.value = null;
}

defineExpose({ closePopup });
</script>

<template>
  <!-- S5：高 54pt、宽 620pt，背景 #292B2E，圆角 6pt；子项位置是相对工具栏左缘的 pt（规格 §6.3 S5） -->
  <div class="snap-toolbar" @pointerdown.stop @contextmenu.stop.prevent>
    <!-- 语言区：加载中只显示源语言「自动检测语言 ▾」（S4） -->
    <template v-if="state === 'loading'">
      <span class="snap-toolbar__lang snap-toolbar__lang--source">
        {{ languageName("auto") }}<img class="snap-toolbar__caret" src="/snaptrans/png/down_arrow__rep2.png" alt="" draggable="false" />
      </span>
    </template>
    <template v-else>
      <button type="button" class="snap-toolbar__lang snap-toolbar__lang--source" @click="toggle('source')">
        {{ languageName(sourceLang) }}<img class="snap-toolbar__caret" src="/snaptrans/png/down_arrow__rep2.png" alt="" draggable="false" />
      </button>
      <SnapLangPopover v-if="popup === 'source'" class="snap-toolbar__lang-popover--source" :model-value="sourceLang" :up="popUp" @select="pickSource" />
      <button type="button" class="snap-toolbar__swap" aria-label="互换源语言和目标语言" @click="emit('swap')">
        <img src="/snaptrans/png/switch_arrow__rep2.png" alt="" draggable="false" />
      </button>
      <button type="button" class="snap-toolbar__lang snap-toolbar__lang--target" @click="toggle('target')">
        {{ languageName(targetLang) }}<img class="snap-toolbar__caret" src="/snaptrans/png/down_arrow__rep2.png" alt="" draggable="false" />
      </button>
      <SnapLangPopover v-if="popup === 'target'" class="snap-toolbar__lang-popover--target" :model-value="targetLang" :up="popUp" @select="pickTarget" />
    </template>

    <i class="snap-toolbar__divider" style="left: 185px"></i>
    <button type="button" class="snap-toolbar__comparison" :disabled="!ready" @click="emit('comparison')">
      <span class="snap-toolbar__comparison-text">对照</span>
      <span class="snap-toolbar__track" :class="{ 'snap-toolbar__track--on': comparisonOn }">
        <span class="snap-toolbar__knob"></span>
      </span>
    </button>

    <i class="snap-toolbar__divider" style="left: 339px"></i>
    <button
      v-for="icon in icons"
      :key="icon.key"
      type="button"
      class="snap-toolbar__icon"
      :style="{ left: `${icon.center}px` }"
      :disabled="!icon.enabled"
      @click="onIcon(icon.key)"
    >
      <img :src="icon.src" :style="{ width: `${icon.size}px`, height: `${icon.size}px` }" alt="" draggable="false" />
      <span class="snap-toolbar__tip" :class="{ 'snap-toolbar__tip--up': popUp }">{{ icon.tip }}</span>
    </button>

    <i class="snap-toolbar__divider" style="left: 484px"></i>
    <button type="button" class="snap-toolbar__extract" :disabled="!ready" @click="toggle('extract')">
      <img
        class="snap-toolbar__extract-icon"
        :src="ready ? preferred.icon : preferred.disabledIcon"
        alt=""
        draggable="false"
      />
      <img
        class="snap-toolbar__extract-caret"
        :src="ready ? '/snaptrans/png/down_arrow_white__rep0.png' : '/snaptrans/png/down_arrow_gray__rep0.png'"
        alt=""
        draggable="false"
      />
      <span class="snap-toolbar__extract-text">提取文本</span>
    </button>
    <SnapExtractMenu v-if="popup === 'extract'" class="snap-toolbar__extract-menu" :up="popUp" :preferred="preferredFormat" @select="pickExtract" />
  </div>
</template>
