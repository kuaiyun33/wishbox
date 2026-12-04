<script setup lang="ts">
import type { EChartsCoreOption } from "echarts/core";
import { computed } from "vue";
import VChart from "vue-echarts";
import { chartThemeName } from "./register";
import { useThemeStore } from "../stores/theme";
import "./chart-panel.less";

defineProps<{
  option: EChartsCoreOption;
  updateOptions?: {
    notMerge?: boolean;
    replaceMerge?: string | string[];
    lazyUpdate?: boolean;
  };
}>();

const theme = useThemeStore();
const themeName = computed(() => chartThemeName(theme.dark));
</script>

<template>
  <VChart
    class="chart-panel"
    :option="option"
    :theme="themeName"
    :update-options="updateOptions"
    autoresize
  />
</template>
