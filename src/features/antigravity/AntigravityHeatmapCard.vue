<script setup lang="ts">
import { VuiTooltip as Tooltip } from "vueui";

import { computed } from "vue";
import type { HeatmapDayPoint } from "../../types/antigravity";
import { formatCompactTokens, formatFullNumber, formatUsd } from "./format";

const props = defineProps<{
  days: HeatmapDayPoint[];
  selectedDate: string | null;
}>();

const emit = defineEmits<{
  selectDate: [date: string];
}>();

interface HeatmapCell {
  date: string;
  point: HeatmapDayPoint | null;
  padding: boolean;
}

interface WeekColumn {
  key: string;
  monthLabel: string;
  cells: HeatmapCell[];
}

const MONTH_NAMES = ["1月", "2月", "3月", "4月", "5月", "6月", "7月", "8月", "9月", "10月", "11月", "12月"];

const recentDays = computed(() => props.days.slice(-182)); // 26 周 = 半年

const activeDaysCount = computed(() =>
  recentDays.value.filter((d) => d.totalTokens > 0).length,
);

const totalTokensRecent = computed(() =>
  recentDays.value.reduce((sum, d) => sum + d.totalTokens, 0),
);

const peakDay = computed<HeatmapDayPoint | null>(() => {
  let best: HeatmapDayPoint | null = null;
  for (const d of recentDays.value) {
    if (!best || d.totalTokens > best.totalTokens) {
      best = d;
    }
  }
  return best && best.totalTokens > 0 ? best : null;
});

/** 计算近半年最长连续活跃天数 */
const longestStreak = computed(() => {
  let max = 0;
  let cur = 0;
  for (const d of recentDays.value) {
    if (d.totalTokens > 0) {
      cur += 1;
      if (cur > max) max = cur;
    } else {
      cur = 0;
    }
  }
  return max;
});

const columns = computed<WeekColumn[]>(() => {
  const slice = recentDays.value;
  if (slice.length === 0) return [];
  const firstDate = new Date(`${slice[0].date}T00:00:00`);
  const leadingPad = Number.isNaN(firstDate.getTime()) ? 0 : firstDate.getDay();

  const flat: HeatmapCell[] = [];
  for (let i = 0; i < leadingPad; i += 1) {
    flat.push({ date: `pad-start-${i}`, point: null, padding: true });
  }
  for (const pt of slice) {
    flat.push({ date: pt.date, point: pt, padding: false });
  }
  while (flat.length % 7 !== 0) {
    flat.push({ date: `pad-end-${flat.length}`, point: null, padding: true });
  }

  const weeks: WeekColumn[] = [];
  let prevMonth = -1;
  for (let i = 0; i < flat.length; i += 7) {
    const cells = flat.slice(i, i + 7);
    const firstReal = cells.find((c) => !c.padding);
    let monthLabel = "";
    if (firstReal) {
      const m = Number(firstReal.date.slice(5, 7));
      if (Number.isFinite(m) && m !== prevMonth) {
        monthLabel = MONTH_NAMES[m - 1] ?? "";
        prevMonth = m;
      }
    }
    weeks.push({
      key: firstReal?.date ?? `week-${i}`,
      monthLabel,
      cells,
    });
  }
  return weeks;
});

function tooltipText(pt: HeatmapDayPoint): string {
  if (pt.totalTokens === 0 && pt.turnCount === 0) {
    return `${pt.date} · 无活动`;
  }
  return `${pt.date} · ${formatCompactTokens(pt.totalTokens)}（${formatFullNumber(pt.totalTokens)}）· ${pt.conversationCount} 会话 · ${pt.turnCount} 轮 · ${formatUsd(pt.estimatedCostUsd)}`;
}
</script>

<template>
  <section class="agu-panel agu-heat-panel">
    <header class="agu-panel__head">
      <div class="agu-panel__title-wrap">
        <h3>活跃热力图</h3>
        <span class="agu-panel__hint">近 26 周 · 点击任意日期筛选单日数据</span>
      </div>
      <div class="agu-heat-legend">
        <span>低</span>
        <i class="agu-heat-swatch is-lv0" />
        <i class="agu-heat-swatch is-lv1" />
        <i class="agu-heat-swatch is-lv2" />
        <i class="agu-heat-swatch is-lv3" />
        <i class="agu-heat-swatch is-lv4" />
        <span>高</span>
      </div>
    </header>

    <div v-if="columns.length > 0" class="agu-heat-layout">
      <div class="agu-heat-scroll">
        <div class="agu-heat-grid">
          <div class="agu-heat-weekdays">
            <span>&nbsp;</span>
            <span>一</span>
            <span>&nbsp;</span>
            <span>三</span>
            <span>&nbsp;</span>
            <span>五</span>
            <span>&nbsp;</span>
          </div>

          <div class="agu-heat-weeks">
            <div v-for="week in columns" :key="week.key" class="agu-heat-col">
              <span class="agu-heat-month">{{ week.monthLabel }}</span>
              <div class="agu-heat-cells">
                <template v-for="cell in week.cells" :key="cell.date">
                  <span v-if="cell.padding" class="agu-heat-cell is-pad" />
                  <Tooltip v-else-if="cell.point" :content="tooltipText(cell.point)">
                    <button
                      type="button"
                      class="agu-heat-cell"
                      :class="[
                        `is-lv${cell.point.level}`,
                        { 'is-selected': selectedDate === cell.point.date },
                      ]"
                      :aria-label="tooltipText(cell.point)"
                      @click="emit('selectDate', cell.point.date)"
                    />
                  </Tooltip>
                </template>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- 右侧半年活跃摘要，平衡视觉并消除右侧大片留白 -->
      <aside class="agu-heat-stats">
        <div class="agu-heat-stat">
          <span>活跃天数</span>
          <strong>{{ activeDaysCount }} 天</strong>
        </div>
        <div class="agu-heat-stat">
          <span>最长连续</span>
          <strong>{{ longestStreak }} 天</strong>
        </div>
        <div class="agu-heat-stat">
          <span>近 26 周累计</span>
          <strong>{{ formatCompactTokens(totalTokensRecent) }}</strong>
        </div>
        <button
          v-if="peakDay"
          type="button"
          class="agu-heat-stat is-clickable"
          title="点击筛选峰值当天"
          @click="emit('selectDate', peakDay.date)"
        >
          <span>单日峰值（{{ peakDay.date.slice(5) }}）</span>
          <strong>{{ formatCompactTokens(peakDay.totalTokens) }}</strong>
        </button>
      </aside>
    </div>
    <div v-else class="agu-empty-box">暂无活跃日历数据</div>
  </section>
</template>
