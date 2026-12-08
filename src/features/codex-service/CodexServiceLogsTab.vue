<script setup lang="ts">
import {
  VuiButton as Button,
  VuiEmpty as Empty,
  VuiInput as Input,
  VuiSelect as Select,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
} from "vueui";
import { Drawer, Message, Pagination, Table, TableColumn } from "../shared/account-controls";
import type { EChartsCoreOption } from "echarts/core";
import { Activity, Search } from "@lucide/vue";
import { computed, onMounted, reactive, ref, watch } from "vue";
import ChartPanel from "../../charts/ChartPanel.vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { useThemeStore } from "../../stores/theme";
import { confirmAction } from "../../components/app-dialog-state";
import type {
  RequestLogPage,
  ServiceRequestDetail,
  ServiceRequestLog,
  ServiceStatsWindow,
} from "../../types/codexService";
import {
  computeAvgSpeed,
  computeCacheRate,
  computeSuccessRate,
  extractErrorMessage,
  formatCompactNumber,
  formatDateTimeMs,
  formatLatencyMs,
  formatPercent,
  formatSpeed,
  formatUsd,
  protocolLabel,
} from "./format";

const store = useCodexServiceStore();
const theme = useThemeStore();

type RangeKey = "today" | "7d" | "30d" | "all";
type SubTabKey = "logs" | "accounts" | "models" | "keys";

const rangeKey = ref<RangeKey>("today");
const subTab = ref<SubTabKey>("logs");
const loading = ref(false);
const statsWindow = ref<ServiceStatsWindow | null>(null);
const logPage = ref<RequestLogPage>({
  items: [],
  total: 0,
  page: 1,
  pageSize: 20,
  totalPages: 1,
});

const filters = reactive({
  search: "",
  success: "all",
  protocol: "all",
  apiKeyId: "all",
  page: 1,
  pageSize: 20,
});

const detailVisible = ref(false);
const detailLoading = ref(false);
const activeDetail = ref<ServiceRequestDetail | null>(null);

const rangeOptions: Array<{ value: RangeKey; label: string }> = [
  { value: "today", label: "今日" },
  { value: "7d", label: "近 7 天" },
  { value: "30d", label: "近 30 天" },
  { value: "all", label: "全部" },
];

const subTabOptions: Array<{ value: SubTabKey; label: string }> = [
  { value: "logs", label: "请求日志" },
  { value: "accounts", label: "按账号统计" },
  { value: "models", label: "按模型统计" },
  { value: "keys", label: "按 Key 统计" },
];

const statusOptions = [
  { value: "all", label: "全部状态" },
  { value: "success", label: "仅成功" },
  { value: "failed", label: "仅失败" },
];

const protocolOptions = [
  { value: "all", label: "全部协议" },
  { value: "responses", label: "Responses" },
  { value: "responses_compact", label: "Responses Compact" },
  { value: "chat_completions", label: "Chat Completions" },
  { value: "anthropic_messages", label: "Anthropic Messages" },
  { value: "image_generation", label: "图片生成" },
  { value: "image_edit", label: "图片编辑" },
];

const keyOptions = computed(() => [
  { value: "all", label: "全部 Key" },
  ...(store.state?.collection.apiKeys ?? []).map((k) => ({
    value: k.id,
    label: k.label,
  })),
]);

function resolveRangeBounds(key: RangeKey): { startAt: number; endAt: number } {
  const now = Date.now();
  const startOfToday = new Date();
  startOfToday.setHours(0, 0, 0, 0);
  if (key === "today") return { startAt: startOfToday.getTime(), endAt: now + 60_000 };
  if (key === "7d") return { startAt: now - 7 * 86_400_000, endAt: now + 60_000 };
  if (key === "30d") return { startAt: now - 30 * 86_400_000, endAt: now + 60_000 };
  return { startAt: 0, endAt: now + 60_000 };
}

let statsSeq = 0;
let refreshSeq = 0;
let detailSeq = 0;

/** 用户停留在历史页（page > 1）时仅静默刷新统计窗口，避免重查列表引起 offset 翻页漂移。 */
async function refreshStatsOnly(): Promise<void> {
  const seq = ++statsSeq;
  try {
    const { startAt, endAt } = resolveRangeBounds(rangeKey.value);
    const stats = await store.queryStats(startAt, endAt);
    if (seq !== statsSeq) return;
    statsWindow.value = stats;
  } catch {
    // 后台自动刷新统计失败时静默忽略，避免打断历史页浏览
  }
}

async function refreshAll(): Promise<void> {
  const currentStatsSeq = ++statsSeq;
  const currentRefreshSeq = ++refreshSeq;
  loading.value = true;
  try {
    const { startAt, endAt } = resolveRangeBounds(rangeKey.value);
    const [stats, logs] = await Promise.all([
      store.queryStats(startAt, endAt),
      store.queryLogs({
        page: filters.page,
        pageSize: filters.pageSize,
        startAt: startAt > 0 ? startAt : null,
        endAt,
        search: filters.search.trim() || null,
        success: filters.success === "all" ? null : filters.success === "success",
        protocol: filters.protocol === "all" ? null : filters.protocol,
        apiKeyId: filters.apiKeyId === "all" ? null : filters.apiKeyId,
      }),
    ]);
    if (currentStatsSeq === statsSeq) {
      statsWindow.value = stats;
    }
    if (currentRefreshSeq === refreshSeq) {
      logPage.value = logs;
    }
  } catch (cause) {
    if (currentRefreshSeq === refreshSeq) {
      Message.error(extractErrorMessage(cause));
    }
  } finally {
    if (currentRefreshSeq === refreshSeq) {
      loading.value = false;
    }
  }
}

async function openDetail(row: ServiceRequestLog): Promise<void> {
  const seq = ++detailSeq;
  detailVisible.value = true;
  detailLoading.value = true;
  activeDetail.value = null;
  try {
    const detail = await store.getLogDetail(row.id);
    if (seq !== detailSeq || !detailVisible.value) return;
    activeDetail.value = detail;
  } catch (cause) {
    if (seq === detailSeq && detailVisible.value) {
      Message.error(extractErrorMessage(cause));
    }
  } finally {
    if (seq === detailSeq) {
      detailLoading.value = false;
    }
  }
}

async function handleClearStats(): Promise<void> {
  if (
    !(await confirmAction({
      title: "清空统计与请求日志",
      content: "此操作将永久删除本地 SQLite 中的全部 Codex 服务请求记录与统计数据，是否继续？",
      okText: "确认清空",
      danger: true,
    }))
  ) {
    return;
  }
  try {
    await store.clearStats();
    await refreshAll();
    Message.success("统计与请求日志已清空");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

function logCacheHitPercent(row: Record<string, unknown>): number | null {
  const input = Number(row.inputTokens || 0);
  const cached = Number(row.cachedTokens || 0);
  if (input <= 0 || cached <= 0) return null;
  return Math.min(100, (cached / input) * 100);
}

function logTokenRatios(row: Record<string, unknown>): { input: number; cached: number; output: number } {
  const total = Number(row.totalTokens || 0);
  if (total <= 0) return { input: 0, cached: 0, output: 0 };
  const inputTotal = Number(row.inputTokens || 0);
  const cached = Math.min(inputTotal, Number(row.cachedTokens || 0));
  const uncachedInput = Math.max(0, inputTotal - cached);
  const output = Number(row.outputTokens || 0);
  const sum = Math.max(1, uncachedInput + cached + output);
  return {
    input: (uncachedInput / sum) * 100,
    cached: (cached / sum) * 100,
    output: (output / sum) * 100,
  };
}

function logOutputSpeed(row: Record<string, unknown>): number | null {
  const ms = Number(row.outputGenerationMs || 0);
  const out = Number(row.outputTokens || 0);
  if (ms <= 0 || out <= 0) return null;
  return out / (ms / 1000);
}

function logLatencyTone(ms: number): "fast" | "medium" | "slow" {
  if (ms < 1500) return "fast";
  if (ms < 4000) return "medium";
  return "slow";
}

function formatCompactTime(ms: number): { date: string; time: string } {
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, "0");
  return {
    date: `${p(d.getMonth() + 1)}/${p(d.getDate())}`,
    time: `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`,
  };
}

function shortProtocolLabel(proto: string): string {
  if (proto === "chat_completions") return "Chat";
  if (proto === "anthropic_messages") return "Anthropic";
  if (proto === "responses") return "Responses";
  if (proto === "responses_compact") return "Compact";
  if (proto === "image_generation") return "Image";
  if (proto === "image_edit") return "ImgEdit";
  return protocolLabel(proto);
}

const totals = computed(() => statsWindow.value?.totals ?? store.state?.dailyStats.totals ?? null);

const trendOption = computed<EChartsCoreOption>(() => {
  const rawPoints = statsWindow.value?.trend ?? [];
  const hourly = statsWindow.value?.trendHourly ?? true;
  const stepMs = hourly ? 3_600_000 : 86_400_000;

  const bucketKey = (ts: number): number => {
    const d = new Date(ts);
    if (hourly) {
      d.setMinutes(0, 0, 0);
    } else {
      d.setHours(0, 0, 0, 0);
    }
    return d.getTime();
  };

  const pointMap = new Map<number, { tokens: number; requests: number }>();
  for (const p of rawPoints) {
    const key = bucketKey(p.bucketStart);
    const prev = pointMap.get(key) ?? { tokens: 0, requests: 0 };
    pointMap.set(key, {
      tokens: prev.tokens + p.usage.totalTokens,
      requests: prev.requests + p.usage.requestCount,
    });
  }

  // 补齐连续时间槽，避免仅有 1~2 个活跃桶时图表出现孤柱
  const nowSlot = bucketKey(Date.now());
  const keys = [...pointMap.keys()].sort((a, b) => a - b);
  let startSlot: number;
  let endSlot: number;
  if (rangeKey.value === "today") {
    const minVisible = nowSlot - 7 * stepMs;
    startSlot = keys.length ? Math.min(keys[0], minVisible) : minVisible;
    endSlot = Math.max(nowSlot, keys.length ? keys[keys.length - 1] : nowSlot);
  } else if (rangeKey.value === "7d") {
    startSlot = nowSlot - 6 * stepMs;
    endSlot = nowSlot;
  } else if (rangeKey.value === "30d") {
    const span = keys.length ? Math.max(13, Math.ceil((nowSlot - keys[0]) / stepMs)) : 13;
    startSlot = nowSlot - Math.min(29, span) * stepMs;
    endSlot = nowSlot;
  } else {
    startSlot = keys.length ? Math.min(keys[0], nowSlot - 6 * stepMs) : nowSlot - 6 * stepMs;
    endSlot = Math.max(nowSlot, keys.length ? keys[keys.length - 1] : nowSlot);
  }

  const labels: string[] = [];
  const tokens: number[] = [];
  const requests: number[] = [];
  for (let t = startSlot; t <= endSlot; t += stepMs) {
    const d = new Date(t);
    labels.push(
      hourly
        ? `${String(d.getHours()).padStart(2, "0")}:00`
        : `${d.getMonth() + 1}/${d.getDate()}`,
    );
    const hit = pointMap.get(t);
    tokens.push(hit?.tokens ?? 0);
    requests.push(hit?.requests ?? 0);
  }

  const textColor = theme.dark ? "#9ca3af" : "#64748b";
  const splitColor = theme.dark ? "rgba(255,255,255,0.07)" : "rgba(15,23,42,0.06)";
  const barTop = theme.dark ? "#60a5fa" : "#3b82f6";
  const barBottom = theme.dark ? "rgba(96,165,250,0.32)" : "rgba(59,130,246,0.22)";
  const lineColor = theme.dark ? "#34d399" : "#10b981";
  const areaTop = theme.dark ? "rgba(52,211,153,0.18)" : "rgba(16,185,129,0.14)";
  const areaBottom = "rgba(16,185,129,0)";

  return {
    animationDuration: 360,
    tooltip: {
      trigger: "axis",
      axisPointer: {
        type: "shadow",
        shadowStyle: {
          color: theme.dark ? "rgba(255,255,255,0.04)" : "rgba(15,23,42,0.04)",
        },
      },
      backgroundColor: theme.dark ? "rgba(24,24,27,0.95)" : "rgba(255,255,255,0.96)",
      borderColor: theme.dark ? "rgba(255,255,255,0.12)" : "rgba(15,23,42,0.08)",
      textStyle: { color: theme.dark ? "#f4f4f5" : "#0f172a", fontSize: 12 },
    },
    legend: {
      top: 0,
      left: "center",
      itemWidth: 14,
      itemHeight: 8,
      itemGap: 20,
      textStyle: { color: textColor, fontSize: 11.5 },
      data: ["总 Token", "请求数"],
    },
    grid: {
      left: 12,
      right: 12,
      top: 44,
      bottom: 8,
      containLabel: true,
    },
    xAxis: {
      type: "category",
      data: labels,
      axisTick: { show: false },
      axisLine: { lineStyle: { color: splitColor } },
      axisLabel: { color: textColor, fontSize: 11, margin: 10 },
    },
    yAxis: [
      {
        type: "value",
        name: "Token",
        nameGap: 14,
        nameTextStyle: { color: textColor, fontSize: 11, align: "left", padding: [0, 0, 0, -4] },
        splitNumber: 4,
        axisLabel: {
          color: textColor,
          fontSize: 11,
          formatter: (val: number) => formatCompactNumber(val),
        },
        splitLine: { lineStyle: { color: splitColor, type: "dashed" } },
      },
      {
        type: "value",
        name: "请求",
        nameGap: 14,
        minInterval: 1,
        splitNumber: 4,
        nameTextStyle: { color: textColor, fontSize: 11, align: "right", padding: [0, -4, 0, 0] },
        axisLabel: { color: textColor, fontSize: 11 },
        splitLine: { show: false },
      },
    ],
    series: [
      {
        name: "总 Token",
        type: "bar",
        barMaxWidth: 26,
        itemStyle: {
          borderRadius: [5, 5, 0, 0],
          color: {
            type: "linear",
            x: 0,
            y: 0,
            x2: 0,
            y2: 1,
            colorStops: [
              { offset: 0, color: barTop },
              { offset: 1, color: barBottom },
            ],
          },
        },
        data: tokens,
      },
      {
        name: "请求数",
        type: "line",
        yAxisIndex: 1,
        smooth: 0.35,
        symbol: "circle",
        symbolSize: 6,
        lineStyle: { width: 2, color: lineColor },
        itemStyle: { color: lineColor, borderColor: theme.dark ? "#18181b" : "#ffffff", borderWidth: 1.5 },
        areaStyle: {
          color: {
            type: "linear",
            x: 0,
            y: 0,
            x2: 0,
            y2: 1,
            colorStops: [
              { offset: 0, color: areaTop },
              { offset: 1, color: areaBottom },
            ],
          },
        },
        data: requests,
      },
    ],
  };
});

watch(rangeKey, () => {
  filters.page = 1;
  void refreshAll();
});

watch(
  () => store.state?.dailyStats.updatedAt,
  () => {
    if (filters.page > 1) {
      void refreshStatsOnly();
      return;
    }
    void refreshAll();
  },
);

onMounted(() => {
  void refreshAll();
});
</script>

<template>
  <div class="cs-grid-stack">
    <!-- 时间范围与汇总 KPI -->
    <section class="cs-panel">
      <div class="cs-panel__head">
        <h2><Activity :size="16" /> 服务调用统计</h2>
        <div class="cs-panel__actions">
          <div class="cs-seg">
            <button
              v-for="opt in rangeOptions"
              :key="opt.value"
              type="button"
              :class="{ 'is-active': rangeKey === opt.value }"
              @click="rangeKey = opt.value"
            >
              {{ opt.label }}
            </button>
          </div>
          <Button size="small" icon-before="v-refresh-cw" :loading="loading" @click="refreshAll">
            刷新
          </Button>
          <Button size="small" variant="soft" tone="neutral" icon-before="v-trash" @click="handleClearStats">
            清空统计
          </Button>
        </div>
      </div>

      <div class="cs-stat-grid cs-stat-grid--six">
        <div class="cs-stat-card">
          <span>请求总数</span>
          <strong>{{ formatCompactNumber(totals?.requestCount ?? 0) }}</strong>
          <small>成功 {{ totals?.successCount ?? 0 }} / 失败 {{ totals?.failureCount ?? 0 }}</small>
        </div>
        <div class="cs-stat-card">
          <span>成功率</span>
          <strong>{{ formatPercent(computeSuccessRate(totals), 1) }}</strong>
          <small>均耗时 {{ formatLatencyMs(totals && totals.requestCount > 0 ? totals.totalLatencyMs / totals.requestCount : null) }}</small>
        </div>
        <div class="cs-stat-card">
          <span>总 Token</span>
          <strong>{{ formatCompactNumber(totals?.totalTokens ?? 0) }}</strong>
          <small>入 {{ formatCompactNumber(totals?.inputTokens ?? 0) }} · 出 {{ formatCompactNumber(totals?.outputTokens ?? 0) }}</small>
        </div>
        <div class="cs-stat-card">
          <span>缓存命中率</span>
          <strong>{{ formatPercent(computeCacheRate(totals), 1) }}</strong>
          <small>缓存 {{ formatCompactNumber(totals?.cachedTokens ?? 0) }}</small>
        </div>
        <div class="cs-stat-card">
          <span>平均输出速度</span>
          <strong>{{ formatSpeed(computeAvgSpeed(totals)) }}</strong>
          <small>首字 {{ formatLatencyMs(totals && totals.firstResponseSamples > 0 ? totals.totalFirstResponseMs / totals.firstResponseSamples : null) }}</small>
        </div>
        <div class="cs-stat-card">
          <span>估算费用</span>
          <strong>{{ formatUsd(totals?.estimatedCostUsd ?? 0) }}</strong>
          <small>思考 Token {{ formatCompactNumber(totals?.reasoningTokens ?? 0) }}</small>
        </div>
      </div>

      <div v-if="(statsWindow?.trend.length ?? 0) > 0" class="cs-chart-wrap">
        <ChartPanel :option="trendOption" :update-options="{ notMerge: true }" />
      </div>
    </section>

    <!-- 日志与分组明细 -->
    <section class="cs-panel">
      <div class="cs-panel__head">
        <div class="cs-seg">
          <button
            v-for="tab in subTabOptions"
            :key="tab.value"
            type="button"
            :class="{ 'is-active': subTab === tab.value }"
            @click="subTab = tab.value"
          >
            {{ tab.label }}
          </button>
        </div>
      </div>

      <!-- 子页签 1：请求日志 -->
      <template v-if="subTab === 'logs'">
        <div class="cs-log-filters">
          <Input
            v-model:value="filters.search"
            placeholder="搜索请求 ID、会话/线程 ID、账号、模型或错误信息"
            clearable
            @keyup.enter="filters.page = 1; refreshAll()"
          >
            <template #prefix><Search :size="14" /></template>
          </Input>
          <Select v-model:value="filters.success" :options="statusOptions" @change="filters.page = 1; refreshAll()" />
          <Select v-model:value="filters.protocol" :options="protocolOptions" @change="filters.page = 1; refreshAll()" />
          <Select v-model:value="filters.apiKeyId" :options="keyOptions" @change="filters.page = 1; refreshAll()" />
          <Button size="small" type="primary" :loading="loading" @click="filters.page = 1; refreshAll()">查询</Button>
        </div>

        <Empty v-if="!logPage.items.length" description="暂无匹配的请求日志" />
        <template v-else>
          <Table :data="logPage.items" row-key="id" :pagination="false">
            <TableColumn title="时间" data-index="timestamp" :width="84">
              <template #cell="{ record }">
                <div class="cs-cell-stack cs-cell-time" :title="formatDateTimeMs(Number(record.timestamp))">
                  <strong class="cs-cell-nowrap">{{ formatCompactTime(Number(record.timestamp)).time }}</strong>
                  <span class="cs-cell-nowrap cs-hint">{{ formatCompactTime(Number(record.timestamp)).date }}</span>
                </div>
              </template>
            </TableColumn>
            <TableColumn title="模型 / 协议" data-index="requestedModel" :width="136">
              <template #cell="{ record }">
                <div class="cs-cell-stack cs-cell-stack--sm">
                  <strong class="cs-cell-ellipsis cs-cell-mono" :title="String(record.requestedModel)">
                    {{ record.requestedModel }}
                  </strong>
                  <div class="cs-cell-subrow">
                    <span class="cs-proto-pill">{{ shortProtocolLabel(String(record.clientProtocol)) }}</span>
                    <span
                      v-if="record.upstreamModel && record.upstreamModel !== record.requestedModel"
                      class="cs-cell-ellipsis cs-hint"
                      :title="String(record.upstreamModel)"
                    >
                      → {{ record.upstreamModel }}
                    </span>
                  </div>
                </div>
              </template>
            </TableColumn>
            <TableColumn title="账号 / Key" data-index="accountAlias" :width="130">
              <template #cell="{ record }">
                <div class="cs-cell-stack cs-cell-stack--sm">
                  <span
                    class="cs-cell-ellipsis cs-cell-primary"
                    :title="String(record.accountAlias || record.accountEmail || '—')"
                  >
                    {{ record.accountAlias || record.accountEmail || "—" }}
                  </span>
                  <span class="cs-cell-ellipsis cs-hint">{{ record.apiKeyLabel }}</span>
                </div>
              </template>
            </TableColumn>
            <TableColumn title="Token / 缓存" data-index="totalTokens" :width="144">
              <template #cell="{ record }">
                <Tooltip
                  :content="`总计 ${record.totalTokens} · 输入 ${record.inputTokens}（缓存命中 ${record.cachedTokens}）· 输出 ${record.outputTokens} · 估算费用 ${formatUsd(Number(record.estimatedCostUsd || 0))}`"
                >
                  <div class="cs-metric-cell">
                    <div class="cs-metric-cell__top">
                      <strong :class="{ 'is-zero': Number(record.totalTokens || 0) === 0 }">
                        {{ formatCompactNumber(Number(record.totalTokens || 0)) }}
                      </strong>
                      <span
                        v-if="logCacheHitPercent(record) !== null"
                        class="cs-cache-pill"
                      >
                        缓存 {{ formatPercent(logCacheHitPercent(record), 0) }}
                      </span>
                      <span v-else class="cs-token-mini">
                        ↑{{ formatCompactNumber(Number(record.inputTokens || 0)) }} ↓{{ formatCompactNumber(Number(record.outputTokens || 0)) }}
                      </span>
                    </div>
                    <div class="cs-token-bar" aria-hidden="true">
                      <span
                        class="cs-token-bar__seg is-input"
                        :style="{ width: `${logTokenRatios(record).input}%` }"
                      />
                      <span
                        class="cs-token-bar__seg is-cached"
                        :style="{ width: `${logTokenRatios(record).cached}%` }"
                      />
                      <span
                        class="cs-token-bar__seg is-output"
                        :style="{ width: `${logTokenRatios(record).output}%` }"
                      />
                    </div>
                  </div>
                </Tooltip>
              </template>
            </TableColumn>
            <TableColumn title="性能" data-index="latencyMs" :width="104">
              <template #cell="{ record }">
                <Tooltip
                  :content="`总耗时 ${formatLatencyMs(Number(record.latencyMs))} · 首字 ${formatLatencyMs(record.firstResponseMs != null ? Number(record.firstResponseMs) : null)} · 速率 ${formatSpeed(logOutputSpeed(record))}`"
                >
                  <div class="cs-perf-cell">
                    <div class="cs-perf-cell__latency">
                      <span class="cs-latency-dot" :class="`is-${logLatencyTone(Number(record.latencyMs || 0))}`" />
                      <strong>{{ formatLatencyMs(Number(record.latencyMs || 0)) }}</strong>
                    </div>
                    <span v-if="logOutputSpeed(record) !== null" class="cs-speed-pill">
                      ↗ {{ logOutputSpeed(record)!.toFixed(1) }} t/s
                    </span>
                    <span v-else class="cs-perf-cell__muted">
                      {{ record.firstResponseMs != null ? `首字 ${formatLatencyMs(Number(record.firstResponseMs))}` : "—" }}
                    </span>
                  </div>
                </Tooltip>
              </template>
            </TableColumn>
            <TableColumn title="结果" data-index="success" :width="84">
              <template #cell="{ record }">
                <Tag class="cs-cell-nowrap" size="small" :color="record.success ? 'green' : 'red'">
                  {{ record.success ? "成功" : "失败" }} {{ record.httpStatus || "" }}
                </Tag>
              </template>
            </TableColumn>
            <TableColumn title="操作" data-index="actions" :width="52">
              <template #cell="{ record }">
                <Button size="small" variant="text" tone="neutral" @click="openDetail(record as unknown as ServiceRequestLog)">
                  详情
                </Button>
              </template>
            </TableColumn>
          </Table>

          <div class="cs-panel__head" style="margin-top: 8px;">
            <span class="cs-hint">共 {{ logPage.total }} 条记录</span>
            <Pagination
              v-model:current="filters.page"
              :total="logPage.total"
              :page-size="filters.pageSize"
              @change="refreshAll"
            />
          </div>
        </template>
      </template>

      <!-- 子页签 2：按账号统计 -->
      <template v-else-if="subTab === 'accounts'">
        <Empty v-if="!(statsWindow?.accounts.length)" description="该时间范围内暂无账号调用统计" />
        <Table v-else :data="statsWindow?.accounts ?? []" row-key="accountId" :pagination="false">
          <TableColumn title="账号" data-index="alias">
            <template #cell="{ record }">
              <strong>{{ record.alias || record.email }}</strong>
              <div class="cs-hint">{{ record.email }}</div>
            </template>
          </TableColumn>
          <TableColumn title="请求数（成功/失败）" data-index="requests">
            <template #cell="{ record }">
              {{ record.usage.requestCount }}（{{ record.usage.successCount }} / {{ record.usage.failureCount }}）
            </template>
          </TableColumn>
          <TableColumn title="总 Token" data-index="tokens">
            <template #cell="{ record }">
              {{ formatCompactNumber(record.usage.totalTokens) }}
            </template>
          </TableColumn>
          <TableColumn title="缓存命中率" data-index="cache">
            <template #cell="{ record }">
              {{ formatPercent(computeCacheRate(record.usage), 1) }}
            </template>
          </TableColumn>
          <TableColumn title="估算费用" data-index="cost">
            <template #cell="{ record }">
              {{ formatUsd(record.usage.estimatedCostUsd) }}
            </template>
          </TableColumn>
        </Table>
      </template>

      <!-- 子页签 3：按模型统计 -->
      <template v-else-if="subTab === 'models'">
        <Empty v-if="!(statsWindow?.models.length)" description="该时间范围内暂无模型调用统计" />
        <Table v-else :data="statsWindow?.models ?? []" row-key="modelId" :pagination="false">
          <TableColumn title="模型" data-index="modelId">
            <template #cell="{ record }"><code>{{ record.modelId }}</code></template>
          </TableColumn>
          <TableColumn title="请求数" data-index="requests">
            <template #cell="{ record }">{{ record.usage.requestCount }}</template>
          </TableColumn>
          <TableColumn title="总 Token" data-index="tokens">
            <template #cell="{ record }">{{ formatCompactNumber(record.usage.totalTokens) }}</template>
          </TableColumn>
          <TableColumn title="平均速度" data-index="speed">
            <template #cell="{ record }">{{ formatSpeed(computeAvgSpeed(record.usage)) }}</template>
          </TableColumn>
          <TableColumn title="估算费用" data-index="cost">
            <template #cell="{ record }">{{ formatUsd(record.usage.estimatedCostUsd) }}</template>
          </TableColumn>
        </Table>
      </template>

      <!-- 子页签 4：按 Key 统计 -->
      <template v-else>
        <Empty v-if="!(statsWindow?.apiKeys.length)" description="该时间范围内暂无 Key 调用统计" />
        <Table v-else :data="statsWindow?.apiKeys ?? []" row-key="apiKeyId" :pagination="false">
          <TableColumn title="客户端 Key" data-index="label">
            <template #cell="{ record }"><strong>{{ record.label }}</strong></template>
          </TableColumn>
          <TableColumn title="请求数" data-index="requests">
            <template #cell="{ record }">{{ record.usage.requestCount }}</template>
          </TableColumn>
          <TableColumn title="总 Token" data-index="tokens">
            <template #cell="{ record }">{{ formatCompactNumber(record.usage.totalTokens) }}</template>
          </TableColumn>
          <TableColumn title="估算费用" data-index="cost">
            <template #cell="{ record }">{{ formatUsd(record.usage.estimatedCostUsd) }}</template>
          </TableColumn>
        </Table>
      </template>
    </section>

    <!-- 请求详情抽屉 -->
    <Drawer
      v-model:visible="detailVisible"
      title="请求日志详情"
      :width="'min(660px, 100vw)'"
      :footer="false"
      unmount-on-close
    >
      <div v-if="detailLoading" class="cs-hint">加载中...</div>
      <div v-else-if="activeDetail" class="cs-grid-stack">
        <div class="cs-stat-grid">
          <div class="cs-stat-card">
            <span>状态</span>
            <strong>{{ activeDetail.log.success ? "成功" : "失败" }} {{ activeDetail.log.httpStatus ?? "" }}</strong>
            <small>{{ activeDetail.log.errorCategory || "正常" }}</small>
          </div>
          <div class="cs-stat-card">
            <span>总耗时 / 首字</span>
            <strong>{{ formatLatencyMs(activeDetail.log.latencyMs) }}</strong>
            <small>首字 {{ formatLatencyMs(activeDetail.log.firstResponseMs) }}</small>
          </div>
          <div class="cs-stat-card">
            <span>Token</span>
            <strong>{{ formatCompactNumber(activeDetail.log.totalTokens) }}</strong>
            <small>入 {{ activeDetail.log.inputTokens }} / 出 {{ activeDetail.log.outputTokens }}</small>
          </div>
          <div class="cs-stat-card">
            <span>缓存 / 费用</span>
            <strong>{{ formatCompactNumber(activeDetail.log.cachedTokens) }}</strong>
            <small>{{ formatUsd(activeDetail.log.estimatedCostUsd) }}</small>
          </div>
        </div>

        <div class="cs-kv-list">
          <div class="cs-kv-row"><span>记录 ID</span><code>#{{ activeDetail.log.id }}</code></div>
          <div class="cs-kv-row"><span>请求 ID</span><code style="word-break: break-all;">{{ activeDetail.log.requestId }}</code></div>
          <div v-if="activeDetail.log.clientRequestId" class="cs-kv-row"><span>客户端请求 ID</span><code style="word-break: break-all;">{{ activeDetail.log.clientRequestId }}</code></div>
          <div v-if="activeDetail.log.sessionId" class="cs-kv-row"><span>会话 ID</span><code style="word-break: break-all;">{{ activeDetail.log.sessionId }}</code></div>
          <div v-if="activeDetail.log.threadId" class="cs-kv-row"><span>线程 ID</span><code style="word-break: break-all;">{{ activeDetail.log.threadId }}</code></div>
          <div class="cs-kv-row"><span>时间</span><span>{{ formatDateTimeMs(activeDetail.log.timestamp) }}</span></div>
          <div class="cs-kv-row"><span>命中账号</span><span>{{ activeDetail.log.accountAlias }}（{{ activeDetail.log.accountEmail }}）</span></div>
          <div class="cs-kv-row"><span>客户端 Key</span><span>{{ activeDetail.log.apiKeyLabel }}</span></div>
          <div class="cs-kv-row"><span>模型路由</span><span>{{ activeDetail.log.requestedModel }} → {{ activeDetail.log.upstreamModel }}</span></div>
          <div class="cs-kv-row"><span>协议转换</span><span>{{ protocolLabel(activeDetail.log.clientProtocol) }} → {{ activeDetail.log.upstreamProtocol }}</span></div>
          <div v-if="activeDetail.log.fallbackNote" class="cs-kv-row"><span>调度说明</span><span>{{ activeDetail.log.fallbackNote }}</span></div>
          <div v-if="activeDetail.log.errorMessage" class="cs-kv-row"><span>错误信息</span><span style="color: var(--app-danger);">{{ activeDetail.log.errorMessage }}</span></div>
        </div>

        <template v-if="activeDetail.attemptsJson">
          <strong>调度尝试轨迹</strong>
          <pre class="cs-pre">{{ activeDetail.attemptsJson }}</pre>
        </template>
        <template v-if="activeDetail.requestPayload">
          <strong>请求正文（Payload）</strong>
          <pre class="cs-pre">{{ activeDetail.requestPayload }}</pre>
        </template>
        <template v-if="activeDetail.responsePayload">
          <strong>响应摘要</strong>
          <pre class="cs-pre">{{ activeDetail.responsePayload }}</pre>
        </template>
      </div>
      <div v-else class="cs-hint">未找到对应的请求日志记录</div>
    </Drawer>
  </div>
</template>
