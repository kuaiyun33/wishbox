<script setup lang="ts">
import {
  VuiButton as Button,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
  VuiTypographyParagraph as TypographyParagraph,
  type TypographyEllipsis,
} from "vueui";
import { Progress } from "../shared/account-controls";
import { Clock } from "@lucide/vue";
import { computed } from "vue";
import type { AccountProfileView } from "../../types/accounts";
import type { AccountsController } from "./useAccounts";
import { accountState, formatDate, formatReset, formatResetDateTime, formatResetExpiry, formatSubscriptionValidity, formatUsage, isApiKeyPlan, isProfileAbnormal, labels, limitRemainingPercent, localizedLimitLabel, planBadge, planBadgeColor, profileUsageError, subscriptionExpiryState, tokenState } from "./profile-format";
import AccountActions from "./AccountActions.vue";
import MemberIcon from "../../components/MemberIcon.vue";
import DurationText from "../shared/DurationText.vue";
import ResetTimeBadge from "../shared/ResetTimeBadge.vue";

const props = defineProps<{ profile: AccountProfileView; controller: AccountsController }>();
/** 卡片错误提示默认折叠为 2 行，超出时通过 VueUI 排版组件提供展开/收起。 */
const ERROR_ELLIPSIS: TypographyEllipsis = { rows: 2, expandable: true };
const usageError = computed(() => profileUsageError(props.profile));
/** 时间驱动的状态更新不访问网络，也不重新挂载账号卡片 */
const display = computed(() => {
  const nowMs = props.controller.now;
  const expiry = subscriptionExpiryState(props.profile, nowMs);
  return {
    state: accountState(props.profile),
    token: tokenState(props.profile),
    abnormal: isProfileAbnormal(props.profile, nowMs),
    validity: formatSubscriptionValidity(props.profile, labels, nowMs),
    remainingSeconds: expiry.remainingSeconds,
    expired: expiry.expired,
    validityTone: expiry.tone,
  };
});

const inApiPool = computed(() => props.controller.isInApiPool(props.profile.id));
const apiPaused = computed(() => props.controller.isApiPaused(props.profile.id));
const addingToApi = computed(() => props.controller.addingApiProfileId === props.profile.id);
const apiActionText = computed(() => {
  if (!inApiPool.value) return "加入 API";
  return apiPaused.value ? "API · 暂停" : "API";
});
const apiActionTone = computed(() => {
  if (!inApiPool.value) return "brand";
  return apiPaused.value ? "warning" : "brand";
});
const apiActionTooltip = computed(() => {
  if (!inApiPool.value) return "尚未加入 Codex 服务账号池，点击直接加入";
  if (apiPaused.value) return "已加入 Codex 服务账号池（已暂停调度），点击查看 API 详情";
  return props.controller.apiServiceRunning
    ? "已加入 Codex 服务账号池（服务运行中），点击查看 API 详情"
    : "已加入 Codex 服务账号池（服务待启动），点击查看 API 详情";
});

function handleApiAction(): void {
  if (!inApiPool.value) {
    void props.controller.addToApiPool(props.profile);
    return;
  }
  props.controller.openApiDetail(props.profile);
}

function handleCardClick(event: MouseEvent): void {
  if (window.getSelection()?.toString().trim()) return;
  const target = event.target as HTMLElement | null;
  if (target?.closest("button, a, input, [role='button']")) return;
  props.controller.openProfileDetail(props.profile);
}
</script>

<template>
  <article
    class="accounts-card"
    :class="{ 'is-abnormal': display.abnormal }"
    @click="handleCardClick"
  >
    <div class="accounts-card__head">
      <div class="accounts-card__identity">
        <strong :title="profile.alias">{{ profile.alias }}</strong>
        <div class="accounts-card__email">
          <span :title="profile.summary.email || profile.summary.accountId || profile.apiConfig?.baseUrl">{{ profile.summary.email || profile.summary.accountId || profile.apiConfig?.baseUrl || '身份待识别' }}</span>
          <Tooltip content="复制账号信息"><Button variant="text" tone="neutral" size="small" icon="v-copy" aria-label="复制账号信息" @click.stop="controller.copyIdentity(profile)" /></Tooltip>
        </div>
        <Tooltip v-if="profile.note" :content="profile.note"><p class="accounts-card__note">{{ profile.note }}</p></Tooltip>
      </div>
      <div class="accounts-card__badges">
        <Tooltip :content="apiActionTooltip">
          <Button
            size="small"
            class="accounts-card__api-btn"
            :variant="inApiPool ? 'soft' : 'dashed'"
            :tone="apiActionTone"
            :icon-before="!inApiPool ? 'v-plus' : undefined"
            :loading="addingToApi"
            :disabled="!inApiPool && controller.busy"
            :data-testid="inApiPool ? 'account-api-detail-btn' : 'account-join-api-btn'"
            @click.stop="handleApiAction"
          >
            {{ apiActionText }}
          </Button>
        </Tooltip>
        <Tag v-if="controller.currentId === profile.id" color="green" size="small">当前</Tag>
        <Tag size="small" :color="planBadgeColor(profile)" data-testid="account-plan-badge">
          <template v-if="!isApiKeyPlan(profile.summary.plan)" #icon><MemberIcon /></template>
          {{ planBadge(profile) }}
        </Tag>
      </div>
    </div>
    <div class="accounts-card__meta">
      <Tag size="small" :color="display.state === labels.available ? 'green' : undefined">{{ display.state }}</Tag>
      <span>Token：{{ display.token }}</span>
      <Tooltip v-if="profile.usage.availableResetCount != null" :content="formatResetExpiry(profile, labels)"><span>可用重置：{{ profile.usage.availableResetCount }}</span></Tooltip>
    </div>
    <TypographyParagraph
      v-if="usageError"
      :key="usageError"
      type="danger"
      class="accounts-card__error"
      :ellipsis="ERROR_ELLIPSIS"
    >
      {{ usageError }}
    </TypographyParagraph>
    <div v-if="profile.apiConfig" class="accounts-card__api">
      <strong>{{ profile.apiConfig.model }}</strong>
      <span>{{ profile.apiConfig.baseUrl }}</span>
      <Tag>{{ profile.apiConfig.wireApi }}</Tag>
    </div>
    <div v-else-if="!usageError" class="accounts-card__limits">
      <div v-for="(limit, index) in profile.usage.detectedLimits" :key="`${limit.window}-${index}`" class="accounts-limit">
        <div class="accounts-limit__head">
          <span :title="localizedLimitLabel(limit.label || limit.window)">{{ localizedLimitLabel(limit.label || limit.window) }}</span>
          <strong>{{ limitRemainingPercent(limit) != null ? `${limitRemainingPercent(limit)}%` : formatUsage(limit.used, limit.limit) }}</strong>
          <ResetTimeBadge :reset-at="limit.resetAt" :now-ms="controller.now" />
        </div>
        <Progress v-if="limitRemainingPercent(limit) != null" size="small" :percent="(limitRemainingPercent(limit) || 0) / 100" :show-text="false" color="var(--app-success)" />
      </div>
      <span v-if="!profile.usage.detectedLimits.length" class="accounts-muted">尚未探测到额度</span>
    </div>
    <div
      v-if="!profile.apiConfig"
      class="accounts-card__validity"
      :class="[`is-${display.validityTone}`, { 'accounts-card__validity--expired': display.expired }]"
    >
      <span class="accounts-card__validity-label">
        <Clock :size="12" class="accounts-card__validity-icon" aria-hidden="true" />
        <span>有效期</span>
      </span>
      <strong class="accounts-card__validity-value">
        <DurationText
          v-if="display.remainingSeconds != null && !display.expired"
          :seconds="display.remainingSeconds"
        />
        <template v-else>{{ display.validity }}</template>
      </strong>
      <Tooltip
        v-if="profile.summary.subscriptionActiveUntil"
        :content="`到期时间：${formatDate(profile.summary.subscriptionActiveUntil)}`"
      >
        <small class="accounts-card__validity-date">{{ formatResetDateTime(profile.summary.subscriptionActiveUntil) }}</small>
      </Tooltip>
      <small v-else class="accounts-card__validity-date">到期时间未知</small>
    </div>
    <div class="accounts-card__foot"><small>{{ profile.usage.lastProbeAt ? `探测：${formatReset(profile.usage.lastProbeAt)}` : '尚未探测' }}</small><AccountActions :profile="profile" :controller="controller" /></div>
  </article>
</template>
