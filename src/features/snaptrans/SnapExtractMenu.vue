<script setup lang="ts">
import type { GetTextType } from "../../types/snaptrans";
import { extractOptions } from "./extract";
import "./snap-extract-menu.less";

defineProps<{
  up: boolean;
  preferred: GetTextType;
}>();

const emit = defineEmits<{
  select: [type: GetTextType];
}>();
</script>

<template>
  <!-- S9：可见菜单 110×152pt，背景 #313338，上下留白 8pt，行高 34pt，悬停 (57,59,64) 左右内缩 8pt（规格 §6.3 S9、§13.1 U12、§13.3 C10） -->
  <div class="snap-extract-menu" :class="{ 'snap-extract-menu--up': up }" @pointerdown.stop>
    <button
      v-for="item in extractOptions"
      :key="item.type"
      type="button"
      class="snap-extract-menu__row"
      :data-preferred="preferred === item.type"
      @click="emit('select', item.type)"
    >
      <img class="snap-extract-menu__icon" :src="item.icon" alt="" draggable="false" />
      {{ item.label }}
    </button>
  </div>
</template>
