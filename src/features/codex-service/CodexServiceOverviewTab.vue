<script setup lang="ts">
import { VuiButton as Button, VuiSwitch as Switch, VuiTag as Tag, VuiTooltip as Tooltip } from "vueui";
import { Alert, Message, Progress } from "../shared/account-controls";
import { Activity, Monitor, Plug, Server, SlidersHorizontal } from "@lucide/vue";
import { computed, ref } from "vue";
import MemberIcon from "../../components/MemberIcon.vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { isApiKeyPlan, planNameBadgeColor } from "../accounts/profile-format";
import {
  computeSuccessRate,
  extractErrorMessage,
  formatCompactNumber,
  formatPercent,
  formatSpeed,
  formatUsd,
  maskSecretKey,
} from "./format";

const emit = defineEmits<{
  openNetwork: [];
  openConnect: [];
  openTimeouts: [];
  toggleTakeover: [];
  manageMembers: [];
}>();

const store = useCodexServiceStore();
const keyVisible = ref(false);
const saving = ref(false);
const launchingCodex = ref(false);

const col = computed(() => store.state?.collection ?? null);
const quota = computed(() => store.state?.quotaOverview ?? null);
const capsule = computed(() => store.state?.desktopCapsule ?? null);
const profile = computed(() => store.state?.defaultProfile ?? null);
const today = computed(() => store.state?.dailyStats.totals ?? null);

/** 聚合额度为各成员剩余百分比之和，按参与该窗口统计的账号总容量（N × 100%）换算进度条占比。 */
const quotaProgressRatio = computed(() => {
  const overview = quota.value;
  if (!overview) return 0;
  const health = store.state?.accountHealth ?? [];
  const useWeekly = overview.weeklyRemainingPercent != null;
  const sum = useWeekly ? overview.weeklyRemainingPercent : overview.fiveHourRemainingPercent;
  if (sum == null || !Number.isFinite(sum) || sum <= 0) return 0;
  const contributors = health.filter((item) =>
    useWeekly ? item.weeklyRemainingPercent != null : item.fiveHourRemainingPercent != null,
  ).length;
  const capacity = Math.max(1, contributors || overview.totalAccounts) * 100;
  return Math.min(1, Math.max(0, sum / capacity));
});

async function copyText(text: string, label: string): Promise<void> {
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    Message.success(`${label}已复制`);
  } catch {
    Message.error("复制失败");
  }
}

async function rotatePrimaryKey(): Promise<void> {
  const primaryId = col.value?.apiKeys[0]?.id;
  if (!primaryId) return;
  saving.value = true;
  try {
    await store.rotateApiKey(primaryId);
    Message.success("主密钥已重新生成");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}

async function toggleCapsule(next: boolean): Promise<void> {
  saving.value = true;
  try {
    await store.setDesktopCapsule(next);
    Message.success(next ? "已开启 Codex 桌面端底栏状态胶囊" : "已关闭并隐藏桌面端底栏状态胶囊");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}

const recoverableCount = computed(() =>
  (store.state?.accountHealth ?? []).filter(
    (item) =>
      !item.paused &&
      (item.consecutiveFailures > 0 ||
        item.schedulerReason === "cooling" ||
        item.schedulerReason === "account_cooling"),
  ).length,
);

async function recoverCoolingAccounts(): Promise<void> {
  saving.value = true;
  try {
    const count = recoverableCount.value;
    await store.recoverAccounts([]);
    if (count > 0) {
      Message.success(`已清除 ${count} 个账号的冷却与失败状态`);
    } else {
      Message.info("已同步账号池状态");
    }
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}

async function launchCodex(): Promise<void> {
  launchingCodex.value = true;
  try {
    await store.launchCodexDesktop(true);
    Message.success("已带调试通道启动 Codex 桌面端，底栏状态胶囊将自动注入");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    launchingCodex.value = false;
  }
}
</script>

<template>
  <div class="cs-grid-stack">
    <!-- 顶部 4 项关键健康指标条 -->
    <section class="cs-kpi-strip">
      <div class="cs-kpi-card">
        <span class="cs-kpi-card__label">账号池可用</span>
        <strong class="cs-kpi-card__value">
          {{ quota?.availableAccounts ?? 0 }}<em> / {{ quota?.totalAccounts ?? 0 }}</em>
        </strong>
        <small>
          额度受限 {{ quota?.quotaLimitedAccounts ?? 0 }} · 冷却 {{ quota?.coolingAccounts ?? 0 }}
          · 异常 {{ quota?.abnormalAccounts ?? 0 }}
          <template v-if="quota?.pausedAccounts"> · 已暂停 {{ quota.pausedAccounts }}</template>
          <template v-if="quota?.inactiveAccounts"> · 暂未就绪 {{ quota.inactiveAccounts }}</template>
          · 连接 {{ store.state?.activeConnections ?? 0 }}
        </small>
      </div>

      <div class="cs-kpi-card">
        <span class="cs-kpi-card__label">5h / 周聚合额度</span>
        <strong class="cs-kpi-card__value">
          {{ formatPercent(quota?.fiveHourRemainingPercent) }}
          <em>· 周 {{ formatPercent(quota?.weeklyRemainingPercent) }}</em>
        </strong>
        <Progress
          size="small"
          :percent="quotaProgressRatio"
          :show-text="false"
          color="var(--app-accent)"
        />
      </div>

      <div class="cs-kpi-card">
        <span class="cs-kpi-card__label">今日调用</span>
        <strong class="cs-kpi-card__value">
          {{ formatCompactNumber(today?.requestCount ?? 0) }}
          <em>· {{ formatPercent(computeSuccessRate(today), 0) }}</em>
        </strong>
        <small>Token {{ formatCompactNumber(today?.totalTokens ?? 0) }} · {{ formatUsd(today?.estimatedCostUsd ?? 0) }}</small>
      </div>

      <div class="cs-kpi-card">
        <span class="cs-kpi-card__label">实时速率与缓存</span>
        <strong class="cs-kpi-card__value">
          {{ formatSpeed(capsule?.tokensPerSecond) }}
        </strong>
        <small>缓存命中率 {{ formatPercent(capsule?.cacheHitRate, 1) }}</small>
      </div>
    </section>

    <!-- 中栏左右对称双卡：快速连接 + 底栏胶囊 -->
    <div class="cs-grid-two">
      <section class="cs-panel">
        <div class="cs-panel__head">
          <h2><Server :size="15" /> 连接信息</h2>
          <div class="cs-panel__actions">
            <Button size="small" variant="soft" tone="neutral" @click="emit('openNetwork')">
              网络配置
            </Button>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openConnect')">
              <template #icon-before><Plug :size="13" /></template>
              接入指南
            </Button>
          </div>
        </div>

        <div class="cs-kv-list">
          <div class="cs-kv-row">
            <span>Base URL</span>
            <div class="cs-copy-box">
              <code :title="store.state?.baseUrl">{{ store.state?.baseUrl || "—" }}</code>
              <Tooltip content="复制 Base URL">
                <Button size="small" icon="v-copy" aria-label="复制 Base URL" @click="copyText(store.state?.baseUrl || '', 'Base URL')" />
              </Tooltip>
            </div>
          </div>

          <div v-if="store.state?.lanBaseUrl" class="cs-kv-row">
            <span>局域网地址</span>
            <div class="cs-copy-box">
              <code>{{ store.state.lanBaseUrl }}</code>
              <Tooltip content="复制局域网地址">
                <Button size="small" icon="v-copy" aria-label="复制局域网地址" @click="copyText(store.state.lanBaseUrl, '局域网 Base URL')" />
              </Tooltip>
            </div>
          </div>

          <div class="cs-kv-row">
            <span>主密钥</span>
            <div class="cs-copy-box">
              <code :title="keyVisible ? col?.apiKey : '点击眼睛查看完整密钥'">
                {{ maskSecretKey(col?.apiKey || "", keyVisible) }}
              </code>
              <Tooltip :content="keyVisible ? '隐藏密钥' : '显示密钥'">
                <Button size="small" :icon="keyVisible ? 'v-eye-off' : 'v-eye'" aria-label="切换密钥可见性" @click="keyVisible = !keyVisible" />
              </Tooltip>
              <Tooltip content="复制主密钥">
                <Button size="small" icon="v-copy" aria-label="复制主密钥" @click="copyText(col?.apiKey || '', '主密钥')" />
              </Tooltip>
              <Tooltip content="轮换主密钥">
                <Button size="small" icon="v-refresh-cw" aria-label="轮换主密钥" :disabled="saving" @click="rotatePrimaryKey" />
              </Tooltip>
            </div>
          </div>
        </div>

        <div class="cs-meta-footer">
          <div class="cs-plan-list">
            <Tag size="small">{{ col?.accessScope === "lan" ? "局域网共享" : "仅本机" }} :{{ col?.port ?? 1455 }}</Tag>
            <Tag size="small">{{ col?.upstreamProxyUrl ? "自定义代理" : "继承全局代理" }}</Tag>
            <Tag size="small" :color="profile?.attached ? 'green' : 'neutral'">
              {{ profile?.attached ? "已接管本机 Codex" : "未接管本机 Codex" }}
            </Tag>
          </div>
          <div class="cs-panel__actions">
            <Button size="small" variant="text" tone="neutral" @click="emit('openTimeouts')">
              <template #icon-before><SlidersHorizontal :size="13" /></template>
              超时设置
            </Button>
            <Button size="small" variant="text" tone="neutral" @click="emit('toggleTakeover')">
              {{ profile?.attached ? "恢复原配置" : "接管本机 Codex" }}
            </Button>
          </div>
        </div>
      </section>

      <!-- Codex 桌面端底栏状态胶囊卡 -->
      <section class="cs-panel">
        <div class="cs-panel__head">
          <h2><Monitor :size="15" /> Codex 桌面端底栏状态胶囊</h2>
          <div class="cs-panel__actions">
            <Switch
              :checked="Boolean(col?.desktopCapsuleEnabled)"
              :disabled="saving"
              aria-label="开关 Codex 桌面端底栏状态胶囊"
              @change="toggleCapsule"
            />
          </div>
        </div>

        <p class="cs-hint">
          服务运行时自动注入 Codex 桌面端底栏并实时更新四项指标；停止服务或关闭开关后立即隐藏。
        </p>

        <div class="cs-capsule-stage">
          <div class="cs-capsule-pill" :class="{ 'is-live': capsule?.injected }">
            <span class="cs-capsule-dot" />
            <span>5h <strong>{{ formatPercent(capsule?.fiveHourPercent) }}</strong></span>
            <span>周 <strong>{{ formatPercent(capsule?.weeklyPercent) }}</strong></span>
            <span class="cs-capsule-sep" />
            <span>↗ <strong>{{ formatSpeed(capsule?.tokensPerSecond) }}</strong></span>
            <span>缓存 <strong>{{ formatPercent(capsule?.cacheHitRate, 1) }}</strong></span>
          </div>
        </div>

        <div class="cs-meta-footer">
          <Tag v-if="capsule?.injected" color="green" size="small">
            已生效 · CDP :{{ capsule.cdpPort }}（{{ capsule.connectedTargets }} 页）
          </Tag>
          <Tag v-else-if="!store.state?.running" color="neutral" size="small">
            服务未运行（胶囊已隐藏）
          </Tag>
          <Tag v-else-if="!col?.desktopCapsuleEnabled" color="neutral" size="small">
            开关已关闭（胶囊已隐藏）
          </Tag>
          <Tag v-else-if="capsule?.needsCdpRelaunch" color="orange" size="small">
            需带调试通道重启 Codex 桌面端
          </Tag>
          <Tag v-else-if="!capsule?.desktopRunning" color="blue" size="small">
            等待 Codex 桌面端启动
          </Tag>
          <Tag v-else color="blue" size="small">
            正在连接 Codex 桌面端...
          </Tag>

          <Button
            size="small"
            variant="soft"
            tone="neutral"
            icon-before="v-rocket"
            :loading="launchingCodex"
            :disabled="!capsule?.desktopInstalled"
            @click="launchCodex"
          >
            {{ capsule?.desktopRunning ? "带通道重启 Codex" : "启动 Codex 桌面端" }}
          </Button>
        </div>
      </section>
    </div>

    <!-- 底部套餐分布条 -->
    <section class="cs-panel cs-panel--compact">
      <div class="cs-panel__head">
        <h2><Activity :size="15" /> 账号池套餐分布</h2>
        <div class="cs-panel__actions">
          <Button
            v-if="recoverableCount > 0"
            size="small"
            variant="soft"
            tone="neutral"
            :loading="saving"
            @click="recoverCoolingAccounts"
          >
            恢复冷却（{{ recoverableCount }}）
          </Button>
          <Button size="small" type="primary" icon-before="v-plus" @click="emit('manageMembers')">
            管理成员
          </Button>
        </div>
      </div>

      <div v-if="quota && quota.plans.length > 0" class="cs-plan-list">
        <span v-for="plan in quota.plans" :key="plan.plan" class="cs-plan-chip cs-plan-chip--quota">
          <Tag
            size="small"
            :color="isApiKeyPlan(plan.plan) ? 'cyan' : planNameBadgeColor(plan.plan)"
            data-testid="cs-overview-plan-badge"
          >
            <template v-if="!isApiKeyPlan(plan.plan)" #icon><MemberIcon /></template>
            {{ isApiKeyPlan(plan.plan) ? "API 源" : plan.plan.replace(/_/g, " ") }}
          </Tag>
          <span>{{ plan.availableCount }}/{{ plan.count }}</span>
          <span>5h {{ formatPercent(plan.fiveHourRemainingPercent) }}</span>
          <span>周 {{ formatPercent(plan.weeklyRemainingPercent) }}</span>
        </span>
      </div>
      <Alert v-else type="warning">
        当前服务账号池还没有成员。点击右上角「管理成员」，或在「Codex 账号」页的账号卡片中点击「直接加入 API」。
      </Alert>
    </section>
  </div>
</template>
