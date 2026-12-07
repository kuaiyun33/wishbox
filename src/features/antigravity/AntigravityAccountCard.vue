<script setup lang="ts">
import {
  VuiButton as Button,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
  VuiTypographyParagraph as TypographyParagraph,
  type TypographyEllipsis,
} from "vueui";
import { Dropdown, Doption, Message, Progress } from "../shared/account-controls";
import { ExternalLink } from "@lucide/vue";
import { computed } from "vue";
import MemberIcon from "../../components/MemberIcon.vue";
import ResetTimeBadge from "../shared/ResetTimeBadge.vue";
import type { AntigravityAccountView } from "../../types/antigravity";
import {
  formatAccountCredits,
  formatDateTimeFull,
  formatTokenHealth,
  formatUnixSecondsDetailed,
  formatUnixSecondsShort,
  getModelQuotaItems,
  getQuotaPoolItems,
  getQuotaTone,
  getTierBadge,
  isAccountNeedsReauth,
  maskEmail,
} from "./format";

const props = defineProps<{
  account: AntigravityAccountView;
  isCurrent: boolean;
  privacyMode: boolean;
  nowMs: number;
  lowThreshold: number;
  refreshing: boolean;
  switching: boolean;
}>();

const emit = defineEmits<{
  refresh: [];
  switch: [restartApp?: boolean];
  edit: [];
  quotaDetail: [];
  delete: [];
  openValidation: [url: string];
}>();

const tierBadge = computed(() => getTierBadge(props.account.quota));
const pools = computed(() => getQuotaPoolItems(props.account));
const modelCount = computed(() => getModelQuotaItems(props.account).length);
const credits = computed(() => formatAccountCredits(props.account));
const needsReauth = computed(() => isAccountNeedsReauth(props.account));
const tokenHealth = computed(() => formatTokenHealth(props.account, props.nowMs));

const displayEmail = computed(() =>
  props.privacyMode ? maskEmail(props.account.email) : props.account.email,
);
const displayTitle = computed(() => props.account.name?.trim() || displayEmail.value);

const stateDisplay = computed<{ label: string; color?: string }>(() => {
  if (props.account.quota?.isForbidden) return { label: "权限受限", color: "red" };
  if (needsReauth.value) return { label: "需验证", color: "orange" };
  if (props.account.disabled) return { label: "已停用", color: "orange" };
  if (props.account.quotaError?.message) return { label: "配额异常", color: "orange" };
  return { label: "可用", color: "green" };
});

/** 卡片错误提示默认折叠为 2 行，超出时通过 VueUI 排版组件提供展开/收起。 */
const ERROR_ELLIPSIS: TypographyEllipsis = { rows: 2, expandable: true };

const errorSummary = computed(() => {
  const qErr = props.account.quotaError;
  if (qErr?.validationUrl) return "需要完成 Google 网页验证以恢复配额查询";
  if (props.account.quota?.isForbidden) return "账号返回 403，可能未开通权限或已受限";
  if (qErr?.message) return qErr.message;
  if (props.account.disabledReason) return props.account.disabledReason;
  return null;
});

const isAbnormal = computed(
  () =>
    Boolean(props.account.quota?.isForbidden) ||
    needsReauth.value ||
    Boolean(props.account.quotaError?.message) ||
    Boolean(props.account.disabledReason) ||
    tokenHealth.value.expired,
);

const poolRows = computed(() =>
  pools.value.map((pool) => ({
    ...pool,
    tone: getQuotaTone(pool.percentage, pool.blockedByWeekly, props.lowThreshold),
  })),
);

const probedLabel = computed(() => {
  const short = formatUnixSecondsShort(props.account.quota?.lastUpdated, props.nowMs);
  return short ? `探测：${short}` : "尚未探测";
});

const probedFullTitle = computed(() => {
  const ts = props.account.quota?.lastUpdated;
  if (!ts) return "尚未探测配额";
  const detailed = formatUnixSecondsDetailed(ts, props.nowMs);
  const relative = detailed.includes(" · ") ? `（${detailed.split(" · ")[1]}）` : "";
  return `上次探测：${formatDateTimeFull(ts)}${relative}`;
});

function progressColor(tone: "high" | "medium" | "low"): string {
  if (tone === "low") return "var(--app-danger)";
  if (tone === "medium") return "var(--app-warning)";
  return "var(--app-success)";
}

async function copyEmail(): Promise<void> {
  try {
    await navigator.clipboard.writeText(props.account.email);
    Message.success("已复制账号邮箱");
  } catch {
    Message.error("复制失败");
  }
}

function handleSwitchSelect(value: string | number | Record<string, unknown> | undefined): void {
  emit("switch", value !== "silent");
}

function handleCardClick(event: MouseEvent): void {
  if (window.getSelection()?.toString().trim()) return;
  const target = event.target as HTMLElement | null;
  if (target?.closest("button, a, input, [role='button']")) return;
  emit("quotaDetail");
}
</script>

<template>
  <article
    class="ag-card"
    :class="{ 'is-abnormal': isAbnormal }"
    @click="handleCardClick"
  >
    <div class="ag-card__head">
      <div class="ag-card__identity">
        <strong :title="displayTitle">{{ displayTitle }}</strong>
        <div class="ag-card__email">
          <span :title="displayEmail">{{ displayEmail }}</span>
          <Tooltip content="复制账号邮箱">
            <Button
              variant="text" tone="neutral"
              size="small"
              icon="v-copy"
              aria-label="复制账号邮箱"
              @click.stop="copyEmail"
            />
          </Tooltip>
        </div>
        <Tooltip v-if="account.notes" :content="account.notes">
          <p class="ag-card__note">{{ account.notes }}</p>
        </Tooltip>
      </div>
      <div class="ag-card__badges">
        <Tag v-if="isCurrent" color="green" size="small">当前</Tag>
        <Tag size="small" :color="tierBadge.color" data-testid="ag-tier-badge">
          <template #icon><MemberIcon /></template>
          {{ tierBadge.label }}
        </Tag>
      </div>
    </div>

    <div class="ag-card__meta">
      <Tag size="small" :color="stateDisplay.color">{{ stateDisplay.label }}</Tag>
      <span>Token：{{ tokenHealth.label }}</span>
      <span v-if="credits">· 积分 {{ credits }}</span>
      <span v-for="tag in account.tags" :key="tag" class="ag-card__tag">#{{ tag }}</span>
    </div>

    <div v-if="errorSummary" class="ag-card__error">
      <TypographyParagraph
        :key="errorSummary"
        type="danger"
        class="ag-card__error-text"
        :ellipsis="ERROR_ELLIPSIS"
      >
        {{ errorSummary }}
      </TypographyParagraph>
      <button
        v-if="account.quotaError?.validationUrl"
        type="button"
        class="ag-card__error-link"
        @click.stop="emit('openValidation', account.quotaError!.validationUrl!)"
      >
        <ExternalLink :size="12" />
        去验证
      </button>
    </div>

    <!-- 纵向进度条额度列表：具体重置时间 + 实时倒计时 -->
    <div class="ag-card__limits">
      <div v-for="pool in poolRows" :key="pool.key" class="ag-limit">
        <div class="ag-limit__head">
          <span :title="pool.label">{{ pool.shortLabel }}</span>
          <strong :class="`is-${pool.tone}`">
            {{ pool.blockedByWeekly ? "周尽" : `${pool.percentage}%` }}
          </strong>
          <ResetTimeBadge
            :reset-at="pool.resetTime"
            :now-ms="nowMs"
            :percentage="pool.percentage"
            :blocked-by-weekly="pool.blockedByWeekly"
            show-waiting-when-full
          />
        </div>
        <Progress
          size="small"
          :percent="pool.blockedByWeekly ? 0 : Math.min(100, Math.max(0, pool.percentage)) / 100"
          :show-text="false"
          :color="progressColor(pool.tone)"
        />
      </div>
      <span v-if="poolRows.length === 0" class="ag-muted">尚未探测到配额</span>
    </div>

    <div class="ag-card__foot">
      <Tooltip :content="probedFullTitle">
        <small>{{ probedLabel }}</small>
      </Tooltip>
      <div class="ag-card__actions" @click.stop>
        <Tooltip
          v-if="account.quotaError?.validationUrl"
          content="打开 Google 验证页"
        >
          <Button
            size="small"
            icon="v-external-link"
            aria-label="打开 Google 验证页"
            @click="emit('openValidation', account.quotaError!.validationUrl!)"
          />
        </Tooltip>
        <Tooltip :content="`模型配额明细${modelCount > 0 ? `（${modelCount} 个模型）` : ''}`">
          <Button size="small" icon="v-chart-column" aria-label="查看模型配额" @click="emit('quotaDetail')" />
        </Tooltip>
        <Tooltip content="编辑账号">
          <Button size="small" icon="v-edit-pencil-outline" aria-label="编辑账号" @click="emit('edit')" />
        </Tooltip>
        <Tooltip content="探测配额">
          <Button
            size="small"
            icon="v-refresh-cw"
            aria-label="探测配额"
            :loading="refreshing"
            @click="emit('refresh')"
          />
        </Tooltip>
        <Dropdown trigger="contextMenu" @select="handleSwitchSelect">
          <Tooltip
            :content="
              isCurrent
                ? '当前生效账号（右键可选切号方式）'
                : '切换到此账号（右键可选重启或仅写入）'
            "
          >
            <Button
              size="small" variant="soft" tone="neutral" icon="v-zap"
              aria-label="切换到此账号"
              :loading="switching"
              @click="emit('switch')"
            />
          </Tooltip>
          <template #content>
            <Doption value="restart" label="切换并重启 Antigravity" icon="v-rotate-ccw" />
            <Doption value="silent" label="仅写入凭据（不重启）" icon="v-save" />
          </template>
        </Dropdown>
        <Tooltip content="删除账号">
          <Button size="small" variant="soft" tone="neutral" icon="v-trash" aria-label="删除账号" @click="emit('delete')" />
        </Tooltip>
      </div>
    </div>
  </article>
</template>
