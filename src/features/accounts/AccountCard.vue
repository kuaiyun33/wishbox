<script setup lang="ts">
import { VuiButton as Button, VuiTag as Tag, VuiTooltip as Tooltip } from "vueui";
import { Progress } from "../shared/account-controls";
import { computed } from "vue";
import type { AccountProfileView } from "../../types/accounts";
import type { AccountsController } from "./useAccounts";
import { accountState, formatDate, formatReset, formatResetDateTime, formatResetExpiry, formatSubscriptionValidity, formatUsage, labels, limitRemainingPercent, localizedLimitLabel, planBadge, profileUsageError, subscriptionExpiryState, tokenState } from "./profile-format";
import AccountActions from "./AccountActions.vue";

const props = defineProps<{ profile: AccountProfileView; controller: AccountsController }>();
/** 时间驱动的状态更新不访问网络，也不重新挂载账号卡片 */
const display = computed(() => {
  void props.controller.now;
  return { state: accountState(props.profile), token: tokenState(props.profile), validity: formatSubscriptionValidity(props.profile), expired: subscriptionExpiryState(props.profile).expired };
});
</script>

<template>
  <article class="accounts-card">
    <div class="accounts-card__head">
      <div class="accounts-card__identity">
        <strong :title="profile.alias">{{ profile.alias }}</strong>
        <div class="accounts-card__email">
          <span :title="profile.summary.email || profile.summary.accountId || profile.apiConfig?.baseUrl">{{ profile.summary.email || profile.summary.accountId || profile.apiConfig?.baseUrl || '身份待识别' }}</span>
          <Tooltip content="复制账号信息"><Button variant="text" tone="neutral" size="small" icon="v-copy" aria-label="复制账号信息" @click.stop="controller.copyIdentity(profile)" /></Tooltip>
        </div>
        <Tooltip v-if="profile.note" :content="profile.note"><p class="accounts-card__note">{{ profile.note }}</p></Tooltip>
      </div>
      <div class="accounts-card__badges"><Tag v-if="controller.currentId === profile.id" color="green" size="small">当前</Tag><Tag size="small">{{ planBadge(profile) }}</Tag></div>
    </div>
    <div class="accounts-card__meta">
      <Tag size="small" :color="display.state === labels.available ? 'green' : undefined">{{ display.state }}</Tag>
      <span>Token：{{ display.token }}</span>
      <Tooltip v-if="profile.usage.availableResetCount != null" :content="formatResetExpiry(profile, labels)"><span>可用重置：{{ profile.usage.availableResetCount }}</span></Tooltip>
    </div>
    <p v-if="profileUsageError(profile)" class="accounts-card__error">{{ profileUsageError(profile) }}</p>
    <div v-if="profile.apiConfig" class="accounts-card__api">
      <strong>{{ profile.apiConfig.model }}</strong>
      <span>{{ profile.apiConfig.baseUrl }}</span>
      <Tag>{{ profile.apiConfig.wireApi }}</Tag>
    </div>
    <div v-else-if="!profileUsageError(profile)" class="accounts-card__limits">
      <div v-for="(limit, index) in profile.usage.detectedLimits" :key="`${limit.window}-${index}`" class="accounts-limit">
        <div class="accounts-limit__head"><span :title="localizedLimitLabel(limit.label || limit.window)">{{ localizedLimitLabel(limit.label || limit.window) }}</span><strong>{{ limitRemainingPercent(limit) != null ? `${limitRemainingPercent(limit)}%` : formatUsage(limit.used, limit.limit) }}</strong><small>{{ limit.resetAt ? `${formatResetDateTime(limit.resetAt)} 重置` : '重置时间未知' }}</small></div>
        <Progress v-if="limitRemainingPercent(limit) != null" size="small" :percent="(limitRemainingPercent(limit) || 0) / 100" :show-text="false" color="var(--app-success)" />
      </div>
      <span v-if="!profile.usage.detectedLimits.length" class="accounts-muted">尚未探测到额度</span>
    </div>
    <div v-if="!profile.apiConfig" class="accounts-card__validity" :class="{ 'accounts-card__validity--expired': display.expired }">
      <span>有效期</span><strong>{{ display.validity }}</strong><small :title="formatDate(profile.summary.subscriptionActiveUntil)">{{ profile.summary.subscriptionActiveUntil ? formatResetDateTime(profile.summary.subscriptionActiveUntil) : '到期时间未知' }}</small>
    </div>
    <div class="accounts-card__foot"><small>{{ profile.usage.lastProbeAt ? `探测：${formatReset(profile.usage.lastProbeAt)}` : '尚未探测' }}</small><AccountActions :profile="profile" :controller="controller" /></div>
  </article>
</template>
