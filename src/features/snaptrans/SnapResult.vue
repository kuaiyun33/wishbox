<script setup lang="ts">
import "./snap-result.less";

defineProps<{
  /** 要铺的图，空时什么也不画（显示冻结帧原图） */
  src: string | null;
  /** 错误文字（S13） */
  error: string | null;
}>();
</script>

<template>
  <div class="snap-result">
    <img v-if="src" class="snap-result__image" :src="src" alt="" draggable="false" />
    <!-- S13【提案】：错误文字放在选区中间（规格 §6.3 S13） -->
    <div v-if="error" class="snap-result__error">{{ error }}</div>
  </div>
</template>
