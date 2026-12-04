<script setup lang="ts">
import { VuiButton as Button, VuiEmpty as Empty, VuiInput as Input, VuiTag as Tag, VuiTooltip as Tooltip } from "vueui";
import { Drawer, Progress } from "../shared/account-controls";
import { RefreshCw, Search } from "@lucide/vue";
import { computed, ref, watch } from "vue";
import type { AntigravityAccountView } from "../../types/antigravity";
import {
  formatAccountCredits,
  formatDateTimeFull,
  formatResetDetailed,
  formatUnixSecondsDetailed,
  getGroupedModelQuotaItems,
  getQuotaPoolItems,
  getQuotaTone,
  getTierBadge,
  maskEmail,
} from "./format";

const props = defineProps<{
  account: AntigravityAccountView | null;
  privacyMode: boolean;
  nowMs: number;
  lowThreshold: number;
  refreshing: boolean;
}>();

const emit = defineEmits<{
  refresh: [];
  close: [];
}>();

const search = ref("");
const activeFamily = ref("all");

watch(
  () => props.account?.id,
  () => {
    search.value = "";
    activeFamily.value = "all";
  },
);

const tierBadge = computed(() => getTierBadge(props.account?.quota));
const credits = computed(() => (props.account ? formatAccountCredits(props.account) : null));
const displayEmail = computed(() => {
  if (!props.account) return "";
  return props.privacyMode ? maskEmail(props.account.email) : props.account.email;
});

const pools = computed(() => {
  if (!props.account) return [];
  return getQuotaPoolItems(props.account).map((pool) => ({
    ...pool,
    tone: getQuotaTone(pool.percentage, pool.blockedByWeekly, props.lowThreshold),
    reset: formatResetDetailed(
      pool.resetTime,
      props.nowMs,
      pool.percentage,
      pool.blockedByWeekly,
    ),
  }));
});

const rawGroups = computed(() =>
  props.account ? getGroupedModelQuotaItems(props.account) : [],
);

const totalModelsCount = computed(() =>
  rawGroups.value.reduce((sum, g) => sum + g.items.length, 0),
);

const filteredGroups = computed(() => {
  const q = search.value.trim().toLowerCase();
  return rawGroups.value
    .filter((g) => activeFamily.value === "all" || g.id === activeFamily.value)
    .map((group) => ({
      ...group,
      items: group.items
        .filter((item) => {
          if (!q) return true;
          const hay = [item.label, item.key, ...(item.rawIds ?? [])].join(" ").toLowerCase();
          return hay.includes(q);
        })
        .map((item) => ({
          ...item,
          tone: getQuotaTone(item.percentage, false, props.lowThreshold),
          reset: formatResetDetailed(item.resetTime, props.nowMs, item.percentage, false),
        })),
    }))
    .filter((g) => g.items.length > 0);
});

function progressColor(tone: "high" | "medium" | "low"): string {
  if (tone === "low") return "var(--app-danger)";
  if (tone === "medium") return "var(--app-warning)";
  return "var(--app-success)";
}
</script>

<template>
  <Drawer
    :visible="Boolean(account)"
    :title="account ? `模型配额明细 · ${account.name || displayEmail}` : '模型配额明细'"
    :width="'min(620px, 95vw)'"
    :footer="false"
    unmount-on-close
    @cancel="emit('close')"
  >
    <div v-if="account" class="ag-qdrawer">
      <!-- 顶部身份概览栏 -->
      <section class="ag-qdrawer__profile">
        <div class="ag-qdrawer__profile-main">
          <div class="ag-qdrawer__profile-row">
            <strong>{{ account.name || displayEmail }}</strong>
            <Tag size="small" color="green">{{ tierBadge.label }}</Tag>
            <Tag v-if="credits" size="small">积分 {{ credits }}</Tag>
          </div>
          <div class="ag-qdrawer__profile-sub">
            <span>{{ displayEmail }}</span>
            <span v-if="account.projectId">· 项目 <code>{{ account.projectId }}</code></span>
            <span>
              · 探测于 {{ formatUnixSecondsDetailed(account.quota?.lastUpdated, nowMs) }}
            </span>
          </div>
        </div>
        <Button
          size="small"
          variant="soft" tone="neutral"
          :loading="refreshing"
          @click="emit('refresh')"
        >
          <template #icon-before><RefreshCw :size="13" /></template>
          刷新
        </Button>
      </section>

      <!-- 核心配额池：通透清爽的 2×2 卡片 -->
      <section v-if="pools.length > 0" class="ag-qdrawer__section">
        <div class="ag-qdrawer__section-head">
          <h4>核心配额池</h4>
          <span>按 5 小时滑动窗口与周窗口实时汇总</span>
        </div>
        <div class="ag-qdrawer__pool-grid">
          <div v-for="pool in pools" :key="pool.key" class="ag-qpool">
            <div class="ag-qpool__top">
              <span class="ag-qpool__label">{{ pool.label }}</span>
              <strong class="ag-qpool__pct" :class="`is-${pool.tone}`">
                {{ pool.blockedByWeekly ? "周尽" : `${pool.percentage}%` }}
              </strong>
            </div>
            <Progress
              size="small"
              :percent="pool.blockedByWeekly ? 0 : Math.min(100, Math.max(0, pool.percentage)) / 100"
              :show-text="false"
              :color="progressColor(pool.tone)"
            />
            <Tooltip v-if="pool.reset.fullDateTime" :content="pool.reset.fullDateTime">
              <span class="ag-qpool__reset">{{ pool.reset.combined }}</span>
            </Tooltip>
            <span v-else class="ag-qpool__reset">{{ pool.reset.combined }}</span>
          </div>
        </div>
      </section>

      <!-- 单模型配额清单：自动去重 + 按家族分组 + 搜索过滤 -->
      <section class="ag-qdrawer__section">
        <div class="ag-qdrawer__section-head">
          <h4>单模型配额（{{ totalModelsCount }}）</h4>
          <div v-if="rawGroups.length > 1" class="ag-qdrawer__chips">
            <button
              type="button"
              :class="{ 'is-active': activeFamily === 'all' }"
              @click="activeFamily = 'all'"
            >
              全部
            </button>
            <button
              v-for="g in rawGroups"
              :key="g.id"
              type="button"
              :class="{ 'is-active': activeFamily === g.id }"
              @click="activeFamily = g.id"
            >
              {{ g.title.replace(" 系列", "") }} {{ g.items.length }}
            </button>
          </div>
        </div>

        <Input
          v-if="totalModelsCount > 6"
          v-model:value="search"
          size="small"
          placeholder="筛选模型名称…"
          clearable
        >
          <template #prefix><Search :size="13" /></template>
        </Input>

        <div v-if="filteredGroups.length > 0" class="ag-qdrawer__groups">
          <div v-for="group in filteredGroups" :key="group.id" class="ag-qgroup">
            <div class="ag-qgroup__title">
              <span>{{ group.title }}</span>
              <em>{{ group.items.length }}</em>
            </div>
            <div class="ag-qgroup__list">
              <div v-for="item in group.items" :key="item.key" class="ag-qrow">
                <div class="ag-qrow__left">
                  <Tooltip
                    :content="
                      item.rawIds && item.rawIds.length > 0
                        ? `模型标识：${item.rawIds.join(', ')}`
                        : item.key
                    "
                  >
                    <span class="ag-qrow__name">{{ item.label }}</span>
                  </Tooltip>
                  <Tooltip
                    v-if="item.reset.fullDateTime"
                    :content="
                      item.reset.waitingActivation
                        ? item.reset.fullDateTime
                        : `重置时刻：${formatDateTimeFull(item.resetTime)}`
                    "
                  >
                    <span class="ag-qrow__reset">{{ item.reset.combined }}</span>
                  </Tooltip>
                  <span v-else class="ag-qrow__reset">{{ item.reset.combined }}</span>
                </div>

                <div class="ag-qrow__right">
                  <div class="ag-qrow__bar">
                    <Progress
                      size="small"
                      :percent="Math.min(100, Math.max(0, item.percentage)) / 100"
                      :show-text="false"
                      :color="progressColor(item.tone)"
                    />
                  </div>
                  <strong class="ag-qrow__pct" :class="`is-${item.tone}`">
                    {{ item.percentage }}%
                  </strong>
                </div>
              </div>
            </div>
          </div>
        </div>
        <Empty v-else description="没有匹配的单模型配额记录" />
      </section>
    </div>
  </Drawer>
</template>
