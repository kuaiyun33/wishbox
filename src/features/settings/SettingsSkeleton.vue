<script setup lang="ts">
import { VuiSkeleton } from "vueui";
import "./settings-skeleton.less";
</script>

<template>
  <div role="status" aria-label="正在读取快捷键">
    <div v-for="row in 4" :key="row" class="settings-skeleton__row" aria-hidden="true">
      <VuiSkeleton width="36%" height="14px" active />
      <VuiSkeleton width="46px" height="20px" active />
    </div>
  </div>
</template>
