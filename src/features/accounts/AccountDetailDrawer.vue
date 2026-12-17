<script setup lang="ts">
import { VuiButton as Button, VuiTag as Tag, VuiTooltip as Tooltip } from "vueui";
import { Drawer, Progress } from "../shared/account-controls";
import { computed } from "vue";
import type { AccountProfileView } from "../../types/accounts";
import type { AccountsController } from "./useAccounts";
import {
  accountState,
  formatDate,
  formatReset,
  formatResetExpiry,
  formatSubscriptionValidity,
  formatUsage,
  isApiKeyPlan,
  labels,
  limitRemainingPercent,
  localizedLimitLabel,
  planBadge,
  planBadgeColor,
  profileUsageError,
  subscriptionExpiryState,
  tokenState,
} from "./profile-format";
import MemberIcon from "../../components/MemberIcon.vue";
import DurationText from "../shared/DurationText.vue";
import ResetTimeBadge from "../shared/ResetTimeBadge.vue";

const props = defineProps<{ profile: AccountProfileView; controller: AccountsController }>();
const emit = defineEmits<{ close: [] }>();

const visible = computed({
  get: () => true,
  set: (open: boolean) => {
    if (!open) emit("close");
  },
});

const inApiPool = computed(() => props.controller.isInApiPool(props.profile.id));
const apiPaused = computed(() => props.controller.isApiPaused(props.profile.id));
const needsReauth = computed(() => props.controller.needsReauthorization(props.profile));
const reloginState = computed(() => props.controller.quickReloginState(props.profile));
const reloginStarting = computed(() => props.controller.reloginProfileId === props.profile.id);
const validityInfo = computed(() => {
  const nowMs = props.controller.now;
  const expiry = subscriptionExpiryState(props.profile, nowMs);
  return {
    ...expiry,
    text: formatSubscriptionValidity(props.profile, labels, nowMs),
  };
});

function formatEpochSec(sec: number | null | undefined): string {
  if (!sec || !Number.isFinite(sec)) return "未知";
  return formatDate(new Date(sec * 1000).toISOString());
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    :title="`账号详情 · ${profile.alias}`"
    :width="'min(620px, 100vw)'"
    :mask-closable="true"
    unmount-on-close
  >
    <div class="account-detail-stack">
      <!-- 基本身份信息 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>身份与状态</h3>
          <div class="account-detail-tags">
            <Tag v-if="controller.currentId === profile.id" size="small" color="green">当前使用</Tag>
            <Tag size="small" :color="planBadgeColor(profile)" data-testid="account-detail-plan-badge">
              <template v-if="!isApiKeyPlan(profile.summary.plan)" #icon><MemberIcon /></template>
              {{ planBadge(profile) }}
            </Tag>
            <Tag size="small" :color="accountState(profile) === labels.available ? 'green' : 'orange'">
              {{ accountState(profile) }}
            </Tag>
            <Tag size="small" :color="inApiPool ? (apiPaused ? 'orange' : 'blue') : 'neutral'">
              {{ inApiPool ? (apiPaused ? "API · 暂停" : "已加入 API") : "未入 API" }}
            </Tag>
          </div>
        </div>

        <div class="account-detail-kv">
          <div><span>别名</span><strong>{{ profile.alias }}</strong></div>
          <div><span>邮箱</span><span>{{ profile.summary.email || "未识别" }}</span></div>
          <div v-if="profile.note"><span>备注</span><span>{{ profile.note }}</span></div>
          <div><span>登录方式</span><span>{{ profile.apiConfig ? "API Key 供应商" : (profile.summary.authMode || "ChatGPT OAuth") }}</span></div>
          <div><span>账号 ID</span><code>{{ profile.summary.accountId || "—" }}</code></div>
          <div><span>用户 ID</span><code>{{ profile.summary.userId || "—" }}</code></div>
          <div v-if="profile.summary.organizationId"><span>组织 ID</span><code>{{ profile.summary.organizationId }}</code></div>
          <div><span>创建 / 更新</span><span>{{ formatDate(profile.createdAt) }} / {{ formatDate(profile.updatedAt) }}</span></div>
        </div>
      </section>

      <!-- 订阅与凭据状态 或 API Provider 配置 -->
      <section v-if="profile.apiConfig" class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>API Provider 配置</h3>
        </div>
        <div class="account-detail-kv">
          <div><span>Provider ID</span><code>{{ profile.apiConfig.providerId }}</code></div>
          <div><span>Base URL</span><code>{{ profile.apiConfig.baseUrl }}</code></div>
          <div><span>默认模型</span><code>{{ profile.apiConfig.model }}</code></div>
          <div><span>协议（Wire API）</span><Tag size="small">{{ profile.apiConfig.wireApi }}</Tag></div>
        </div>
      </section>

      <section v-else class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>订阅与 Token 状态</h3>
        </div>
        <div class="account-detail-kv">
          <div>
            <span>订阅有效期</span>
            <strong class="account-detail-validity" :class="`is-${validityInfo.tone}`">
              <DurationText
                v-if="validityInfo.remainingSeconds != null && !validityInfo.expired"
                :seconds="validityInfo.remainingSeconds"
              />
              <template v-else>{{ validityInfo.text }}</template>
            </strong>
          </div>
          <div><span>订阅起止</span><span>{{ formatDate(profile.summary.subscriptionActiveStart) }} → {{ formatDate(profile.summary.subscriptionActiveUntil) }}</span></div>
          <div><span>Token 状态</span><strong>{{ tokenState(profile) }}</strong></div>
          <div><span>Access Token 过期</span><span>{{ formatEpochSec(profile.summary.accessTokenExp) }}</span></div>
          <div><span>上次保活刷新</span><span>{{ profile.usage.lastTokenRefreshAt ? `${formatDate(profile.usage.lastTokenRefreshAt)}（${profile.usage.lastTokenRefreshStatus || "未知"}）` : "尚无记录" }}</span></div>
          <div v-if="profile.usage.lastTokenRefreshError">
            <span>刷新错误</span>
            <span style="color: var(--app-danger);">{{ profile.usage.lastTokenRefreshError }}</span>
          </div>
        </div>
      </section>

      <!-- 配额窗口明细 -->
      <section v-if="!profile.apiConfig" class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>额度窗口明细</h3>
          <small class="accounts-muted">
            {{ profile.usage.lastProbeAt ? `最近探测：${formatReset(profile.usage.lastProbeAt)}` : "尚未探测" }}
          </small>
        </div>

        <p v-if="profileUsageError(profile)" class="accounts-card__error">{{ profileUsageError(profile) }}</p>
        <div v-else-if="profile.usage.detectedLimits.length" class="accounts-card__limits">
          <div v-for="(limit, index) in profile.usage.detectedLimits" :key="`${limit.window}-${index}`" class="accounts-limit">
            <div class="accounts-limit__head">
              <span>{{ localizedLimitLabel(limit.label || limit.window) }}</span>
              <strong>{{ limitRemainingPercent(limit) != null ? `${limitRemainingPercent(limit)}%` : formatUsage(limit.used, limit.limit) }}</strong>
              <ResetTimeBadge :reset-at="limit.resetAt" :now-ms="controller.now" />
            </div>
            <Progress
              v-if="limitRemainingPercent(limit) != null"
              size="small"
              :percent="(limitRemainingPercent(limit) || 0) / 100"
              :show-text="false"
              color="var(--app-success)"
            />
          </div>
        </div>
        <span v-else class="accounts-muted">尚未探测到额度窗口，可点击下方“立即探测额度”。</span>

        <div v-if="profile.usage.availableResetCount != null" class="account-detail-kv" style="margin-top: 8px;">
          <div><span>可用重置券</span><strong>{{ profile.usage.availableResetCount }} 张</strong></div>
          <div><span>重置券有效期</span><span>{{ formatResetExpiry(profile, labels) }}</span></div>
        </div>
      </section>

      <!-- 本地限额与冷却规则 -->
      <section class="account-detail-section">
        <div class="account-detail-section__head">
          <h3>账号规则与本地记录</h3>
        </div>
        <div class="account-detail-kv">
          <div><span>启用状态 / 优先级</span><span>{{ profile.enabled ? "已启用" : "已禁用" }} · 优先级 {{ profile.priority }}</span></div>
          <div><span>小时 / 每日限额</span><span>{{ profile.quotaRule.hourlyLimit ?? "不限" }} / {{ profile.quotaRule.dailyLimit ?? "不限" }}</span></div>
          <div><span>冷却时长 / 截止</span><span>{{ profile.quotaRule.cooldownMinutes }} 分钟 · {{ profile.cooldownUntil ? formatDate(profile.cooldownUntil) : "未冷却" }}</span></div>
          <div><span>最近使用时间</span><span>{{ profile.usage.lastUsedAt ? formatDate(profile.usage.lastUsedAt) : "尚无记录" }}</span></div>
        </div>
      </section>
    </div>

    <template #footer>
      <template v-if="needsReauth && reloginState">
        <Tooltip :content="reloginState.tooltip">
          <Button
            type="primary"
            :icon-before="reloginState.mode === 'idle' ? 'v-key-round' : undefined"
            :loading="reloginStarting || reloginState.mode === 'running'"
            :disabled="controller.busy && reloginState.mode === 'idle'"
            @click="controller.quickRelogin(profile)"
          >
            {{ reloginState.label }}
          </Button>
        </Tooltip>
        <Button :disabled="controller.busy" @click="emit('close'); controller.reauthorize(profile)">
          手动授权
        </Button>
      </template>
      <Button
        v-else-if="needsReauth"
        type="primary"
        icon-before="v-key-round"
        :disabled="controller.busy"
        @click="emit('close'); controller.reauthorize(profile)"
      >
        重新授权
      </Button>
      <Button
        v-if="!inApiPool"
        :type="needsReauth ? undefined : 'primary'"
        icon-before="v-plus"
        :disabled="controller.busy"
        @click="controller.addToApiPool(profile)"
      >
        直接加入 API
      </Button>
      <Button
        v-else
        :type="needsReauth ? undefined : 'primary'"
        @click="emit('close'); controller.openApiDetail(profile)"
      >
        查看 API 详情
      </Button>
      <Tooltip v-if="!needsReauth && reloginState" :content="reloginState.tooltip">
        <Button
          :icon-before="reloginState.mode === 'idle' ? 'v-key-round' : undefined"
          :loading="reloginStarting || reloginState.mode === 'running'"
          :disabled="controller.busy && reloginState.mode === 'idle'"
          @click="controller.quickRelogin(profile)"
        >
          {{ reloginState.mode === "idle" ? "重新登录" : reloginState.label }}
        </Button>
      </Tooltip>
      <Button icon-before="v-refresh-cw" :disabled="controller.busy" @click="controller.probe(profile)">
        探测额度
      </Button>
      <Button icon-before="v-edit-pencil-outline" :disabled="controller.busy" @click="emit('close'); controller.editProfile = profile">
        编辑账号
      </Button>
      <Button icon-before="v-copy" @click="controller.copyIdentity(profile)">复制身份</Button>
      <Button @click="emit('close')">关闭</Button>
    </template>
  </Drawer>
</template>
