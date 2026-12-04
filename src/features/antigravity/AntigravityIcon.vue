<script setup lang="ts">
/** Antigravity 品牌图标（几何悬浮三角轨道轮廓，颜色跟随侧栏状态） */
defineProps<{ size?: number | string }>();
</script>

<template>
  <svg
    xmlns="http://www.w3.org/2000/svg"
    viewBox="0 0 24 24"
    :width="size ?? 20"
    :height="size ?? 20"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
  >
    <path d="M4.5 19.2L10.7 4.4c.52-1.2 2.08-1.2 2.6 0l6.2 14.8" />
    <path d="M6.8 14.2c3.2-2.2 7.2-2.2 10.4 0" />
    <circle cx="12" cy="9.2" r="1.45" fill="currentColor" stroke="none" />
  </svg>
</template>
