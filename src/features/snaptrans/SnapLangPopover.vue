<script setup lang="ts">
import { languages } from "./languages";
import "./snap-lang-popover.less";

defineProps<{
  /** 当前选中的语种代码 */
  modelValue: string;
  /** 向上展开（工具栏下方放不下时，【提案】） */
  up: boolean;
}>();

const emit = defineEmits<{
  select: [code: string];
}>();
</script>

<template>
  <!-- S8：可见面板 116×160pt（含底部 17pt 白条），背景 (42,43,46)，四周 1pt 半透明描边（规格 §6.3 S8、§13.1 U12、§13.3 C10） -->
  <div class="snap-lang-popover" :class="{ 'snap-lang-popover--up': up }" @pointerdown.stop>
    <div class="snap-lang-popover__list">
      <button
        v-for="item in languages"
        :key="item.code"
        type="button"
        class="snap-lang-popover__row"
        :class="{ 'snap-lang-popover__row--active': item.code === modelValue }"
        @click="emit('select', item.code)"
      >
        {{ item.name }}
      </button>
    </div>
    <div class="snap-lang-popover__footer"><div class="snap-lang-popover__footer-bar"></div></div>
  </div>
</template>
