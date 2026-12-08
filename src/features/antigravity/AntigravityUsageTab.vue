<script setup lang="ts">
import { VuiButton as Button, VuiEmpty as Empty, VuiInput as Input, VuiSelect as Select, VuiTooltip as Tooltip } from "vueui";
import { Alert, Pagination, Progress, Skeleton, SkeletonLine } from "../shared/account-controls";
import type { EChartsCoreOption } from "echarts/core";
import {
  ArrowDown,
  ArrowUp,
  RotateCcw,
  Search,
  X,
} from "@lucide/vue";
import { computed, onBeforeUnmount, ref, watch } from "vue";
import ChartPanel from "../../charts/ChartPanel.vue";
import { useAntigravityStore } from "../../stores/antigravity";
import { useThemeStore } from "../../stores/theme";
import type {
  ConversationSortField,
  DatePreset,
  TimeGranularity,
} from "../../types/antigravity";
import {
  conversationKindLabel,
  escapeHtml,
  formatCompactTokens,
  formatFullNumber,
  formatIsoShort,
  formatPercent,
  formatUsd,
} from "./format";
import AntigravityUsageTrendChart from "./AntigravityUsageTrendChart.vue";
import AntigravityHeatmapCard from "./AntigravityHeatmapCard.vue";
import AntigravityConversationDrawer from "./AntigravityConversationDrawer.vue";
import "./antigravity-usage.less";

const emit = defineEmits<{
  openSettings: [];
  openPricing: [];
}>();

const store = useAntigravityStore();
const theme = useThemeStore();

const rightPanelTab = ref<"workspace" | "kind">("workspace");

const presetOptions: Array<{ value: DatePreset; label: string }> = [
  { value: "today", label: "今日" },
  { value: "7d", label: "7天" },
  { value: "30d", label: "30天" },
  { value: "month", label: "本月" },
  { value: "all", label: "全部" },
];

const kindOptions = [
  { value: "", label: "全部类型" },
  { value: "main", label: "主会话" },
  { value: "swarm", label: "Swarm" },
  { value: "subagent", label: "子代理" },
];

const summary = computed(() => store.usageBundle?.summary ?? null);
const convList = computed(() => store.usageBundle?.conversations ?? null);
const kpi = computed(() => summary.value?.kpi ?? null);
const scan = computed(() => summary.value?.scan ?? null);

const modelSelectOptions = computed(() => {
  const models = summary.value?.catalog.models ?? [];
  return [
    { value: "", label: "全部模型" },
    ...models.map((m) => ({
      value: m.modelId,
      label: `${m.modelDisplayName} (${m.count})`,
    })),
  ];
});

const workspaceSelectOptions = computed(() => {
  const workspaces = summary.value?.catalog.workspaces ?? [];
  return [
    { value: "", label: "全部工作区" },
    ...workspaces.map((w) => ({
      value: w.workspaceKey,
      label: `${w.workspaceName} (${w.count})`,
    })),
  ];
});

const hasActiveFilter = computed(() =>
  Boolean(
    store.modelFilter ||
      store.workspaceFilter ||
      store.kindFilter ||
      store.searchKeyword.trim() ||
      store.selectedHeatmapDate,
  ),
);

const exactTotal = computed(() => kpi.value?.exact.totalTokens ?? 0);
const cacheTotal = computed(() => {
  const e = kpi.value?.exact;
  return e ? e.cacheReadTokens + e.cacheWriteTokens : 0;
});

function sharePct(val: number, total: number = exactTotal.value): number {
  return total > 0 ? (val / total) * 100 : 0;
}

const donutPalette = computed(() =>
  theme.dark
    ? ["#10e97b", "#5c9cff", "#b388ff", "#f0a44b", "#ff7c8a", "#52d1c6", "#8c92a0"]
    : ["#596983", "#4e8a6a", "#8b63d2", "#c78d3c", "#4a86b8", "#bf5f58", "#9ca0a8"],
);

const modelRows = computed(() =>
  (summary.value?.byModel ?? []).map((item, idx) => ({
    ...item,
    color: donutPalette.value[idx % donutPalette.value.length],
  })),
);

const modelDonutOption = computed<EChartsCoreOption>(() => {
  const rows = modelRows.value.filter((m) => m.exact.totalTokens > 0);
  const top = rows.slice(0, 6);
  const rest = rows.slice(6).reduce((acc, m) => acc + m.exact.totalTokens, 0);
  const data = top.map((m) => ({
    name: m.modelDisplayName,
    value: m.exact.totalTokens,
    itemStyle: { color: m.color },
  }));
  if (rest > 0) {
    data.push({
      name: "其他模型",
      value: rest,
      itemStyle: { color: donutPalette.value[6] },
    });
  }

  return {
    tooltip: {
      trigger: "item",
      backgroundColor: theme.dark ? "#252528" : "#ffffff",
      borderColor: theme.dark ? "rgba(255,255,255,0.12)" : "#e6e4e1",
      borderWidth: 1,
      textStyle: { color: theme.dark ? "#ffffff" : "#1f2023", fontSize: 12 },
      formatter: (p: unknown) => {
        const item = p as { name?: string; value?: number; percent?: number };
        return `<div style="font-variant-numeric:tabular-nums"><strong>${escapeHtml(item.name ?? "")}</strong><br/>${escapeHtml(formatFullNumber(item.value ?? 0))}（${item.percent ?? 0}%）</div>`;
      },
    },
    series: [
      {
        type: "pie",
        radius: ["58%", "82%"],
        center: ["50%", "50%"],
        label: { show: false },
        emphasis: { scaleSize: 4 },
        data,
      },
    ],
  };
});

function toggleModelFilter(modelId: string): void {
  store.modelFilter = store.modelFilter === modelId ? "" : modelId;
  store.page = 1;
  void store.queryUsage();
}

function toggleWorkspaceFilter(workspaceKey: string): void {
  store.workspaceFilter = store.workspaceFilter === workspaceKey ? "" : workspaceKey;
  store.page = 1;
  void store.queryUsage();
}

function toggleKindFilter(kind: string): void {
  store.kindFilter = store.kindFilter === kind ? "" : kind;
  store.page = 1;
  void store.queryUsage();
}

function handleGranularityChange(next: TimeGranularity): void {
  store.granularity = next;
  void store.queryUsage();
}

function handleSelectFilterChange(): void {
  store.page = 1;
  void store.queryUsage();
}

function handlePageChange(nextPage: number): void {
  store.page = nextPage;
  void store.queryUsage();
}

function isSortActive(field: ConversationSortField): boolean {
  return store.sortField === field;
}

let searchTimer: ReturnType<typeof setTimeout> | null = null;
watch(
  () => store.searchKeyword,
  () => {
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      searchTimer = null;
      store.page = 1;
      void store.queryUsage();
    }, 240);
  },
);

onBeforeUnmount(() => {
  if (searchTimer) {
    clearTimeout(searchTimer);
    searchTimer = null;
  }
});
</script>

<template>
  <div class="agu-root">
    <!-- 顶部极简单行筛选栏（数据目录与恢复钩子收进顶栏设置抽屉） -->
    <div class="agu-toolbar">
      <div class="agu-toolbar__left">
        <div class="agu-seg">
          <button
            v-for="opt in presetOptions"
            :key="opt.value"
            type="button"
            :class="{ 'is-active': store.preset === opt.value }"
            @click="store.applyPreset(opt.value)"
          >
            {{ opt.label }}
          </button>
        </div>

        <span v-if="store.selectedHeatmapDate" class="agu-date-tag">
          {{ store.selectedHeatmapDate }}
          <button
            type="button"
            aria-label="清除单日筛选"
            @click="store.toggleHeatmapDate(store.selectedHeatmapDate!)"
          >
            <X :size="12" />
          </button>
        </span>
      </div>

      <div class="agu-toolbar__right">
        <Select
          v-model:value="store.modelFilter"
          class="agu-filter-select"
          :options="modelSelectOptions"
          searchable
          aria-label="筛选模型"
          @change="handleSelectFilterChange"
        />
        <Select
          v-model:value="store.workspaceFilter"
          class="agu-filter-select"
          :options="workspaceSelectOptions"
          searchable
          aria-label="筛选工作区"
          @change="handleSelectFilterChange"
        />
        <Select
          v-model:value="store.kindFilter"
          class="agu-filter-select is-sm"
          :options="kindOptions"
          aria-label="筛选类型"
          @change="handleSelectFilterChange"
        />
        <Tooltip v-if="hasActiveFilter" content="重置全部筛选">
          <Button variant="soft" tone="neutral" aria-label="重置筛选" @click="store.resetUsageFilters()">
            <template #icon-before><RotateCcw :size="14" /></template>
          </Button>
        </Tooltip>
      </div>
    </div>

    <Alert v-if="store.usageError" type="error" closable>
      {{ store.usageError }}
    </Alert>

    <Skeleton v-if="!summary && (store.usageSyncing || store.usageLoading)" animation>
      <SkeletonLine :rows="8" />
    </Skeleton>

    <template v-else-if="summary && kpi">
      <Alert v-if="!summary.scan.dataDirExists" type="warning">
        未找到数据目录 <code>{{ summary.scan.dataDir }}</code>，请点击右上角「设置」选择正确的 Antigravity 数据路径。
      </Alert>

      <!-- 4 等分清爽 KPI 行 -->
      <section class="agu-kpi-row">
        <article class="agu-kpi-card">
          <span class="agu-k-label">精确 Token 总计</span>
          <strong class="agu-k-val" :title="formatFullNumber(kpi.exact.totalTokens)">
            {{ formatCompactTokens(kpi.exact.totalTokens) }}
          </strong>
          <span class="agu-k-sub">
            {{ formatFullNumber(kpi.totalConversations) }} 会话 ·
            {{ formatFullNumber(kpi.totalTurns) }} 次响应
          </span>
        </article>

        <article class="agu-kpi-card">
          <span class="agu-k-label">API 等效参考费</span>
          <div class="agu-k-val-line">
            <strong class="agu-k-val">{{ formatUsd(kpi.estimatedCostUsd) }}</strong>
            <span v-if="kpi.cacheSavingsUsd > 0" class="agu-save-pill">
              省 {{ formatUsd(kpi.cacheSavingsUsd) }}
            </span>
          </div>
          <span class="agu-k-sub">
            按全局模型单价折算 ·
            <button type="button" class="agu-k-link" @click="emit('openPricing')">
              管理单价
            </button>
          </span>
        </article>

        <article class="agu-kpi-card">
          <span class="agu-k-label">缓存占比</span>
          <strong class="agu-k-val">{{ formatPercent(sharePct(cacheTotal), 1) }}</strong>
          <span class="agu-k-sub">
            读 {{ formatCompactTokens(kpi.exact.cacheReadTokens) }} · 写
            {{ formatCompactTokens(kpi.exact.cacheWriteTokens) }}
          </span>
        </article>

        <article class="agu-kpi-card">
          <span class="agu-k-label">活跃日均</span>
          <strong class="agu-k-val">
            {{ formatCompactTokens(kpi.avgExactTokensPerActiveDay) }}
          </strong>
          <span class="agu-k-sub">
            活跃 {{ kpi.activeDays }} 天 · 精确覆盖 {{ formatPercent(kpi.exactCoveragePercent, 0) }}
          </span>
        </article>
      </section>

      <!-- 紧凑高级的 Token 构成比例条（替代原先 4 张臃肿小卡片） -->
      <section class="agu-panel agu-comp-panel">
        <div class="agu-comp-bar">
          <div
            class="is-input"
            :style="{ width: `${sharePct(kpi.exact.inputTokens)}%` }"
          />
          <div
            class="is-thinking"
            :style="{ width: `${sharePct(kpi.exact.thinkingTokens)}%` }"
          />
          <div
            class="is-output"
            :style="{ width: `${sharePct(kpi.exact.outputTokens)}%` }"
          />
          <div
            class="is-cache"
            :style="{ width: `${sharePct(cacheTotal)}%` }"
          />
        </div>

        <div class="agu-comp-legend">
          <div class="agu-comp-item">
            <span class="agu-comp-item__name"><i class="ag-dot is-input" />Input 输入</span>
            <strong :title="formatFullNumber(kpi.exact.inputTokens)">
              {{ formatCompactTokens(kpi.exact.inputTokens) }}
            </strong>
            <em>{{ formatPercent(sharePct(kpi.exact.inputTokens), 1) }}</em>
          </div>
          <div class="agu-comp-item">
            <span class="agu-comp-item__name"><i class="ag-dot is-thinking" />Thinking 思考</span>
            <strong :title="formatFullNumber(kpi.exact.thinkingTokens)">
              {{ formatCompactTokens(kpi.exact.thinkingTokens) }}
            </strong>
            <em>{{ formatPercent(sharePct(kpi.exact.thinkingTokens), 1) }}</em>
          </div>
          <div class="agu-comp-item">
            <span class="agu-comp-item__name">
              <i class="ag-dot is-output" />Output 纯输出
            </span>
            <strong :title="formatFullNumber(kpi.exact.outputTokens)">
              {{ formatCompactTokens(kpi.exact.outputTokens) }}
            </strong>
            <em>{{ formatPercent(sharePct(kpi.exact.outputTokens), 1) }}</em>
          </div>
          <div class="agu-comp-item">
            <span class="agu-comp-item__name"><i class="ag-dot is-cache" />Cache 缓存</span>
            <strong :title="formatFullNumber(cacheTotal)">
              {{ formatCompactTokens(cacheTotal) }}
            </strong>
            <em>{{ formatPercent(sharePct(cacheTotal), 1) }}</em>
          </div>
        </div>

        <div v-if="kpi.estimated.totalTokens > 0" class="agu-est-note">
          另有 {{ formatCompactTokens(kpi.estimated.totalTokens) }} 估算 Token（{{
            kpi.estimated.estimatedTurnCount
          }} 轮无 API 遥测），已与精确统计分离。
        </div>
      </section>

      <!-- 通栏趋势图（含内置粒度切换，视觉完整大气） -->
      <AntigravityUsageTrendChart
        :series="summary.timeSeries"
        :granularity="store.granularity"
        @update:granularity="handleGranularityChange"
      />

      <!-- 对称 50/50 双栏：模型分布（环形图 + 清晰自定义清单）& 工作区/类型分布 -->
      <section class="agu-split-row">
        <section class="agu-panel">
          <header class="agu-panel__head">
            <div class="agu-panel__title-wrap">
              <h3>模型分布</h3>
              <span class="agu-panel__hint">点击模型筛选</span>
            </div>
            <span class="agu-panel__count">{{ modelRows.length }} 个模型</span>
          </header>

          <div v-if="modelRows.length > 0" class="agu-model-split">
            <div class="agu-donut-wrap">
              <ChartPanel :option="modelDonutOption" :update-options="{ notMerge: true }" />
              <div class="agu-donut-center">
                <strong>{{ modelRows.length }}</strong>
                <span>模型</span>
              </div>
            </div>

            <div class="agu-rank-list">
              <button
                v-for="m in modelRows.slice(0, 7)"
                :key="m.modelId"
                type="button"
                class="agu-rank-row"
                :class="{ 'is-selected': store.modelFilter === m.modelId }"
                @click="toggleModelFilter(m.modelId)"
              >
                <i class="agu-rank-dot" :style="{ background: m.color }" />
                <div class="agu-rank-main">
                  <span class="agu-rank-name" :title="m.modelDisplayName">
                    {{ m.modelDisplayName }}
                  </span>
                  <span class="agu-rank-sub">
                    {{ m.conversationCount }} 会话 · {{ formatUsd(m.estimatedCostUsd) }}
                  </span>
                </div>
                <div class="agu-rank-val">
                  <strong>{{ formatCompactTokens(m.exact.totalTokens) }}</strong>
                  <span>{{ formatPercent(m.sharePercent, 1) }}</span>
                </div>
              </button>
            </div>
          </div>
          <div v-else class="agu-empty-box">暂无模型分布数据</div>
        </section>

        <section class="agu-panel">
          <header class="agu-panel__head">
            <div class="agu-panel__title-wrap">
              <h3>{{ rightPanelTab === "workspace" ? "工作区分布" : "会话类型" }}</h3>
              <span class="agu-panel__hint">点击任意项筛选</span>
            </div>
            <div class="agu-seg-sm">
              <button
                type="button"
                :class="{ 'is-active': rightPanelTab === 'workspace' }"
                @click="rightPanelTab = 'workspace'"
              >
                工作区
              </button>
              <button
                type="button"
                :class="{ 'is-active': rightPanelTab === 'kind' }"
                @click="rightPanelTab = 'kind'"
              >
                类型
              </button>
            </div>
          </header>

          <template v-if="rightPanelTab === 'workspace'">
            <div v-if="summary.byWorkspace.length > 0" class="agu-bar-list">
              <button
                v-for="w in summary.byWorkspace.slice(0, 7)"
                :key="w.workspaceKey"
                type="button"
                class="agu-bar-row"
                :class="{ 'is-selected': store.workspaceFilter === w.workspaceKey }"
                @click="toggleWorkspaceFilter(w.workspaceKey)"
              >
                <div class="agu-bar-row__top">
                  <span class="agu-rank-name" :title="w.workspacePath">
                    {{ w.workspaceName }}
                  </span>
                  <span class="agu-bar-row__meta">
                    <strong>{{ formatCompactTokens(w.exact.totalTokens) }}</strong>
                    <em>{{ w.conversationCount }} 会话 · {{ formatUsd(w.estimatedCostUsd) }}</em>
                  </span>
                </div>
                <Progress
                  size="small"
                  :percent="Math.min(100, Math.max(0, w.sharePercent)) / 100"
                  :show-text="false"
                  color="var(--app-accent)"
                />
              </button>
            </div>
            <div v-else class="agu-empty-box">暂无工作区数据</div>
          </template>

          <template v-else>
            <div v-if="summary.byKind.length > 0" class="agu-bar-list">
              <button
                v-for="k in summary.byKind"
                :key="k.kind"
                type="button"
                class="agu-bar-row"
                :class="{ 'is-selected': store.kindFilter === k.kind }"
                @click="toggleKindFilter(k.kind)"
              >
                <div class="agu-bar-row__top">
                  <span class="agu-rank-name">{{ conversationKindLabel(k.kind) }}</span>
                  <span class="agu-bar-row__meta">
                    <strong>{{ formatCompactTokens(k.exact.totalTokens) }}</strong>
                    <em>
                      {{ k.conversationCount }} 会话 · {{ formatPercent(k.sharePercent, 1) }} ·
                      {{ formatUsd(k.estimatedCostUsd) }}
                    </em>
                  </span>
                </div>
                <Progress
                  size="small"
                  :percent="Math.min(100, Math.max(0, k.sharePercent)) / 100"
                  :show-text="false"
                  color="var(--app-accent)"
                />
              </button>
            </div>
            <div v-else class="agu-empty-box">暂无会话类型数据</div>
          </template>
        </section>
      </section>

      <!-- 活跃热力图（含右侧半年活跃摘要） -->
      <AntigravityHeatmapCard
        :days="summary.heatmap"
        :selected-date="store.selectedHeatmapDate"
        @select-date="store.toggleHeatmapDate"
      />

      <!-- 精炼 6 列会话明细表（无横向溢出滚动） -->
      <section v-if="convList" class="agu-panel">
        <header class="agu-panel__head">
          <div class="agu-panel__title-wrap">
            <h3>会话明细</h3>
            <span class="agu-panel__hint">
              共 {{ convList.totalItems }} 个 · 点击行查看上下文审计与逐轮明细
            </span>
          </div>
          <Input
            v-model:value="store.searchKeyword"
            class="agu-search"
            size="small"
            placeholder="搜索标题、工作区、模型…"
            clearable
          >
            <template #prefix><Search :size="13" /></template>
          </Input>
        </header>

        <div v-if="convList.items.length > 0" class="agu-table-scroll">
          <table class="agu-table is-interactive">
            <thead>
              <tr>
                <th class="is-sortable" @click="store.toggleSort('title')">
                  会话
                  <template v-if="isSortActive('title')">
                    <ArrowDown v-if="store.sortOrder === 'desc'" :size="12" />
                    <ArrowUp v-else :size="12" />
                  </template>
                </th>
                <th class="is-num is-sortable" @click="store.toggleSort('totalTokens')">
                  精确总计
                  <template v-if="isSortActive('totalTokens')">
                    <ArrowDown v-if="store.sortOrder === 'desc'" :size="12" />
                    <ArrowUp v-else :size="12" />
                  </template>
                </th>
                <th>Token 构成</th>
                <th class="is-num is-sortable" @click="store.toggleSort('turnCount')">
                  轮次
                  <template v-if="isSortActive('turnCount')">
                    <ArrowDown v-if="store.sortOrder === 'desc'" :size="12" />
                    <ArrowUp v-else :size="12" />
                  </template>
                </th>
                <th class="is-num is-sortable" @click="store.toggleSort('estimatedCostUsd')">
                  参考费
                  <template v-if="isSortActive('estimatedCostUsd')">
                    <ArrowDown v-if="store.sortOrder === 'desc'" :size="12" />
                    <ArrowUp v-else :size="12" />
                  </template>
                </th>
                <th class="is-num is-sortable" @click="store.toggleSort('lastModifiedTime')">
                  最近活跃
                  <template v-if="isSortActive('lastModifiedTime')">
                    <ArrowDown v-if="store.sortOrder === 'desc'" :size="12" />
                    <ArrowUp v-else :size="12" />
                  </template>
                </th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="item in convList.items"
                :key="item.conversationId"
                @click="store.openConversationDetail(item.conversationId)"
              >
                <td class="agu-conv-cell">
                  <div class="agu-conv-title-line">
                    <span class="agu-kind-dot" :class="`is-${item.kind}`" :title="conversationKindLabel(item.kind)" />
                    <span class="agu-conv-title" :title="item.displayTitle">
                      {{ item.displayTitle }}
                    </span>
                    <span v-if="item.kind !== 'main'" class="agu-mini-badge">
                      {{ conversationKindLabel(item.kind) }}
                    </span>
                    <span v-if="item.clientSource === 'cli'" class="agu-mini-badge">CLI</span>
                  </div>
                  <div class="agu-conv-sub">
                    <span>{{ item.workspaceName || "未绑定工作区" }}</span>
                    <span>·</span>
                    <span>{{ item.primaryModelDisplayName }}</span>
                  </div>
                </td>
                <td class="is-num is-strong" :title="formatFullNumber(item.exact.totalTokens)">
                  {{ formatCompactTokens(item.exact.totalTokens) }}
                </td>
                <td class="agu-mix-cell">
                  <div class="agu-mini-mix">
                    <div
                      class="is-input"
                      :style="{ width: `${sharePct(item.exact.inputTokens, item.exact.totalTokens)}%` }"
                    />
                    <div
                      class="is-thinking"
                      :style="{ width: `${sharePct(item.exact.thinkingTokens, item.exact.totalTokens)}%` }"
                    />
                    <div
                      class="is-output"
                      :style="{ width: `${sharePct(item.exact.outputTokens, item.exact.totalTokens)}%` }"
                    />
                    <div
                      class="is-cache"
                      :style="{
                        width: `${sharePct(item.exact.cacheReadTokens + item.exact.cacheWriteTokens, item.exact.totalTokens)}%`,
                      }"
                    />
                  </div>
                  <div class="agu-mix-nums">
                    <span>I {{ formatCompactTokens(item.exact.inputTokens) }}</span>
                    <span v-if="item.exact.thinkingTokens > 0" class="is-thinking">
                      T {{ formatCompactTokens(item.exact.thinkingTokens) }}
                    </span>
                    <span class="is-output">O {{ formatCompactTokens(item.exact.outputTokens) }}</span>
                    <span>
                      C {{ formatCompactTokens(item.exact.cacheReadTokens + item.exact.cacheWriteTokens) }}
                    </span>
                  </div>
                </td>
                <td class="is-num">{{ item.turnCount }}</td>
                <td class="is-num">{{ formatUsd(item.estimatedCostUsd) }}</td>
                <td class="is-num is-muted">{{ formatIsoShort(item.lastModifiedTime) }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <Empty v-else description="当前筛选条件下没有会话记录" />

        <footer v-if="scan || convList.totalItems > convList.pageSize" class="agu-table-foot account-list-footer">
          <div class="account-list-footer__summary">
            <button
              v-if="scan"
              type="button"
              class="account-list-footer__text-action"
              title="查看数据目录与扫描信息"
              @click="emit('openSettings')"
            >
              {{ scan.totalDbFiles }} 个数据库 · 同步于 {{ formatIsoShort(scan.scannedAt) }}（{{ scan.scanDurationMs }} ms）
            </button>
          </div>
          <div v-if="convList.totalItems > convList.pageSize" class="account-list-footer__end">
            <div class="account-list-footer__pagination">
              <Pagination
                :current="convList.page"
                :total="convList.totalItems"
                :page-size="convList.pageSize"
                size="small"
                @change="handlePageChange"
              />
            </div>
          </div>
        </footer>
      </section>
    </template>

    <AntigravityConversationDrawer />
  </div>
</template>
