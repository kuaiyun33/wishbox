<script setup lang="ts">
import type { EChartsCoreOption } from "echarts/core";
import { computed, ref } from "vue";
import ChartPanel from "../../charts/ChartPanel.vue";
import { useThemeStore } from "../../stores/theme";
import type { TimeBucketPoint, TimeGranularity } from "../../types/antigravity";
import {
  escapeHtml,
  formatCompactTokens,
  formatFullNumber,
  formatUsd,
} from "./format";

const props = defineProps<{
  series: TimeBucketPoint[];
  granularity: TimeGranularity;
}>();

const emit = defineEmits<{
  "update:granularity": [value: TimeGranularity];
}>();

type TrendMetric = "stacked" | "total" | "input" | "thinking" | "output" | "cache" | "turns";

const metric = ref<TrendMetric>("stacked");
const theme = useThemeStore();

const metricOptions: Array<{ value: TrendMetric; label: string }> = [
  { value: "stacked", label: "构成" },
  { value: "total", label: "总计" },
  { value: "input", label: "Input" },
  { value: "thinking", label: "Thinking" },
  { value: "output", label: "Output" },
  { value: "cache", label: "Cache" },
  { value: "turns", label: "轮次" },
];

const granularityOptions: Array<{ value: TimeGranularity; label: string }> = [
  { value: "day", label: "日" },
  { value: "week", label: "周" },
  { value: "month", label: "月" },
];

const palette = computed(() =>
  theme.dark
    ? {
        input: "#5c9cff",
        thinking: "#b388ff",
        output: "#10e97b",
        cache: "#f0a44b",
        total: "#6bf1ad",
        turns: "#5cc8ff",
        tooltipBg: "#252528",
        tooltipBorder: "rgba(255, 255, 255, 0.12)",
        tooltipText: "#ffffff",
      }
    : {
        input: "#4e79c7",
        thinking: "#8b63d2",
        output: "#4e8a6a",
        cache: "#c78d3c",
        total: "#596983",
        turns: "#4a86b8",
        tooltipBg: "#ffffff",
        tooltipBorder: "#e6e4e1",
        tooltipText: "#1f2023",
      },
);

const chartOption = computed<EChartsCoreOption>(() => {
  const points = props.series;
  const labels = points.map((p) => p.label);
  const colors = palette.value;
  const isDense = points.length > 26;

  const tooltip = {
    trigger: "axis" as const,
    axisPointer: {
      type: metric.value === "stacked" ? ("shadow" as const) : ("line" as const),
    },
    backgroundColor: colors.tooltipBg,
    borderColor: colors.tooltipBorder,
    borderWidth: 1,
    padding: [10, 12],
    textStyle: { color: colors.tooltipText, fontSize: 12 },
    formatter: (params: unknown) => {
      const list = Array.isArray(params) ? params : [params];
      const first = list[0] as { dataIndex?: number } | undefined;
      const idx = first?.dataIndex ?? -1;
      const pt = points[idx];
      if (!pt) return "";
      const cache = pt.exact.cacheReadTokens + pt.exact.cacheWriteTokens;
      const rangeText =
        pt.startDate === pt.endDate ? pt.startDate : `${pt.startDate} ~ ${pt.endDate}`;
      return [
        `<div style="min-width:196px;font-variant-numeric:tabular-nums">`,
        `<div style="display:flex;justify-content:space-between;gap:12px;margin-bottom:6px"><strong>${escapeHtml(pt.label)}</strong><span style="opacity:.6;font-size:11px">${escapeHtml(rangeText)}</span></div>`,
        `<div style="display:flex;justify-content:space-between;gap:16px;margin-bottom:4px"><span>精确总计</span><strong>${escapeHtml(formatFullNumber(pt.exact.totalTokens))}</strong></div>`,
        `<div style="display:flex;justify-content:space-between;gap:16px;font-size:11px;line-height:1.7"><span style="color:${colors.input}">● Input</span><span>${escapeHtml(formatFullNumber(pt.exact.inputTokens))}</span></div>`,
        `<div style="display:flex;justify-content:space-between;gap:16px;font-size:11px;line-height:1.7"><span style="color:${colors.thinking}">● Thinking</span><span>${escapeHtml(formatFullNumber(pt.exact.thinkingTokens))}</span></div>`,
        `<div style="display:flex;justify-content:space-between;gap:16px;font-size:11px;line-height:1.7"><span style="color:${colors.output}">● Output</span><span>${escapeHtml(formatFullNumber(pt.exact.outputTokens))}</span></div>`,
        `<div style="display:flex;justify-content:space-between;gap:16px;font-size:11px;line-height:1.7"><span style="color:${colors.cache}">● Cache</span><span>${escapeHtml(formatFullNumber(cache))}</span></div>`,
        `<div style="margin-top:6px;padding-top:6px;border-top:1px solid ${colors.tooltipBorder};display:flex;justify-content:space-between;gap:16px;font-size:11px;opacity:.8"><span>${pt.conversationCount} 会话 · ${pt.turnCount} 轮</span><span>${escapeHtml(formatUsd(pt.estimatedCostUsd))}</span></div>`,
        `</div>`,
      ].join("");
    },
  };

  const baseGrid = {
    top: 14,
    left: 6,
    right: 12,
    bottom: 6,
    outerBoundsMode: "same" as const,
    outerBoundsContain: "axisLabel" as const,
  };

  const xAxis = {
    type: "category" as const,
    data: labels,
    axisTick: { show: false },
    axisLine: { show: false },
    axisLabel: {
      fontSize: 11,
      hideOverlap: true,
      margin: 10,
    },
  };

  const yAxis = {
    type: "value" as const,
    splitNumber: 4,
    splitLine: { lineStyle: { type: "dashed" as const, opacity: 0.45 } },
    axisLabel: {
      fontSize: 11,
      formatter: (v: number) =>
        metric.value === "turns" ? String(Math.round(v)) : formatCompactTokens(v),
    },
  };

  if (metric.value === "stacked") {
    return {
      tooltip,
      grid: baseGrid,
      xAxis,
      yAxis,
      series: [
        {
          name: "Input",
          type: "bar",
          stack: "tokens",
          barMaxWidth: 26,
          itemStyle: { color: colors.input },
          data: points.map((p) => p.exact.inputTokens),
        },
        {
          name: "Thinking",
          type: "bar",
          stack: "tokens",
          barMaxWidth: 26,
          itemStyle: { color: colors.thinking },
          data: points.map((p) => p.exact.thinkingTokens),
        },
        {
          name: "Output",
          type: "bar",
          stack: "tokens",
          barMaxWidth: 26,
          itemStyle: { color: colors.output },
          data: points.map((p) => p.exact.outputTokens),
        },
        {
          name: "Cache",
          type: "bar",
          stack: "tokens",
          barMaxWidth: 26,
          itemStyle: { color: colors.cache, borderRadius: [4, 4, 0, 0] },
          data: points.map((p) => p.exact.cacheReadTokens + p.exact.cacheWriteTokens),
        },
      ],
    };
  }

  const singleConfig: Record<
    Exclude<TrendMetric, "stacked">,
    { name: string; color: string; data: number[] }
  > = {
    total: {
      name: "精确总计",
      color: colors.total,
      data: points.map((p) => p.exact.totalTokens),
    },
    input: {
      name: "Input",
      color: colors.input,
      data: points.map((p) => p.exact.inputTokens),
    },
    thinking: {
      name: "Thinking",
      color: colors.thinking,
      data: points.map((p) => p.exact.thinkingTokens),
    },
    output: {
      name: "Output",
      color: colors.output,
      data: points.map((p) => p.exact.outputTokens),
    },
    cache: {
      name: "Cache",
      color: colors.cache,
      data: points.map((p) => p.exact.cacheReadTokens + p.exact.cacheWriteTokens),
    },
    turns: {
      name: "响应轮次",
      color: colors.turns,
      data: points.map((p) => p.turnCount),
    },
  };

  const current = singleConfig[metric.value];
  return {
    tooltip,
    grid: baseGrid,
    xAxis,
    yAxis,
    series: [
      {
        name: current.name,
        type: "line",
        smooth: 0.25,
        showSymbol: !isDense,
        symbolSize: 6,
        lineStyle: { width: 2.2, color: current.color },
        itemStyle: { color: current.color },
        areaStyle: {
          color: current.color,
          opacity: theme.dark ? 0.14 : 0.1,
        },
        data: current.data,
      },
    ],
  };
});
</script>

<template>
  <section class="agu-panel">
    <header class="agu-panel__head">
      <div class="agu-panel__title-wrap">
        <h3>用量趋势</h3>
        <div v-if="metric === 'stacked'" class="agu-inline-legend">
          <span><i class="ag-dot is-input" />Input</span>
          <span><i class="ag-dot is-thinking" />Thinking</span>
          <span><i class="ag-dot is-output" />Output</span>
          <span><i class="ag-dot is-cache" />Cache</span>
        </div>
      </div>

      <div class="agu-panel__controls">
        <div class="agu-seg-sm">
          <button
            v-for="opt in metricOptions"
            :key="opt.value"
            type="button"
            :class="{ 'is-active': metric === opt.value }"
            @click="metric = opt.value"
          >
            {{ opt.label }}
          </button>
        </div>
        <div class="agu-seg-sm">
          <button
            v-for="opt in granularityOptions"
            :key="opt.value"
            type="button"
            :class="{ 'is-active': granularity === opt.value }"
            @click="emit('update:granularity', opt.value)"
          >
            {{ opt.label }}
          </button>
        </div>
      </div>
    </header>

    <div v-if="series.length > 0" class="agu-trend-canvas">
      <ChartPanel :option="chartOption" :update-options="{ notMerge: true }" />
    </div>
    <div v-else class="agu-empty-box">当前时间范围内暂无趋势数据</div>
  </section>
</template>
