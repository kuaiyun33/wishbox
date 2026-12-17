<script setup lang="ts">
import {
  VuiButton as Button,
  VuiEmpty as Empty,
  VuiInputNumber as InputNumber,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
} from "vueui";
import { Alert, Message } from "../shared/account-controls";
import { CircleAlert, KeyRound, RefreshCw, ShieldCheck, SlidersHorizontal } from "@lucide/vue";
import { computed, ref, watch } from "vue";
import { useRouter } from "vue-router";
import MemberIcon from "../../components/MemberIcon.vue";
import { useAutoLoginStore } from "../../stores/autoLogin";
import { useCodexServiceStore } from "../../stores/codexService";
import { extractErrorMessage } from "../codex-service/format";
import { autoLoginPath } from "../registry";
import {
  describeAutoLoginButtonState,
  findActiveAutoLoginJob,
  findSavedAutoLogin,
  type AutoLoginButtonState,
} from "./auto-login-match";
import {
  apiServiceIssueTagColor,
  formatQuotaPoolPercent,
  type ApiServiceHealthIssue,
  type ApiServicePoolHealthSummary,
} from "./api-service-quota-pool";

const visible = defineModel<boolean>("visible", { default: false });

const props = defineProps<{
  summary: ApiServicePoolHealthSummary;
}>();

const emit = defineEmits<{
  reauthorize: [accountId: string];
  manageMembers: [];
}>();

const router = useRouter();
const serviceStore = useCodexServiceStore();
const autoLoginStore = useAutoLoginStore();
const busyAccountId = ref<string | null>(null);
const recoveringAll = ref(false);
const reloginAllBusy = ref(false);
const savingCooldown = ref(false);
const transientCooldownSecsDraft = ref(30);
const error = ref("");

const col = computed(() => serviceStore.state?.collection ?? null);
const currentTransientCooldownSecs = computed(() =>
  Math.round((col.value?.transientCooldownMs ?? 30_000) / 1000),
);
const cooldownDirty = computed(
  () =>
    col.value != null &&
    Math.round(transientCooldownSecsDraft.value) !== currentTransientCooldownSecs.value,
);

watch(
  [visible, () => col.value?.transientCooldownMs],
  ([open, ms]) => {
    if (open) {
      if (ms != null) {
        transientCooldownSecsDraft.value = Math.round(ms / 1000);
      }
      if (!autoLoginStore.loaded) {
        void autoLoginStore.reload(true).catch(() => {});
      }
    }
  },
  { immediate: true },
);

const recoverableIds = computed(() =>
  props.summary.issues.filter((item) => item.recoverable).map((item) => item.accountId),
);

function getSavedLogin(issue: ApiServiceHealthIssue) {
  return findSavedAutoLogin(
    {
      accountId: issue.accountId,
      email: issue.email,
      isApiKey: issue.isApiKey,
    },
    autoLoginStore.saved,
  );
}

function getReloginAction(issue: ApiServiceHealthIssue): {
  email: string;
  state: AutoLoginButtonState;
} | null {
  if (!issue.needsReauthorize) return null;
  const saved = getSavedLogin(issue);
  if (!saved) return null;
  const activeJob = findActiveAutoLoginJob(saved.email, autoLoginStore.state.jobs);
  return {
    email: saved.email,
    state: describeAutoLoginButtonState(activeJob, saved),
  };
}

const quickReloginTargets = computed(() => {
  const emails: string[] = [];
  const seen = new Set<string>();
  for (const issue of props.summary.issues) {
    const action = getReloginAction(issue);
    if (!action || action.state.mode !== "idle") continue;
    const key = action.email.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    emails.push(action.email);
  }
  return emails;
});

async function handleSaveTransientCooldown(): Promise<void> {
  if (!col.value || savingCooldown.value) return;
  const secs = Math.round(transientCooldownSecsDraft.value);
  if (!Number.isFinite(secs) || secs < 0 || secs > 3600) {
    error.value = "过载冷却上限需在 0 至 3600 秒之间";
    return;
  }
  savingCooldown.value = true;
  error.value = "";
  try {
    await serviceStore.updateTransientCooldown(secs * 1000);
    Message.success(
      secs === 0
        ? "已关闭上游过载/瞬时故障冷却，并释放当前过载冷却账号"
        : `过载/瞬时冷却上限已更新为 ${secs} 秒并立即生效`,
    );
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    savingCooldown.value = false;
  }
}

async function handleQuickReloginSingle(issue: ApiServiceHealthIssue): Promise<void> {
  const action = getReloginAction(issue);
  if (!action) {
    handleReauthorize(issue.accountId);
    return;
  }
  if (action.state.mode === "running" || action.state.mode === "pending") {
    visible.value = false;
    void router.push(autoLoginPath);
    return;
  }
  if (busyAccountId.value || reloginAllBusy.value) return;
  busyAccountId.value = issue.accountId;
  error.value = "";
  try {
    await autoLoginStore.reauth(action.email);
    Message.info(`已发起后台重新登录：${action.email}，完成后将自动恢复账号状态`);
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    busyAccountId.value = null;
  }
}

async function handleQuickReloginAll(): Promise<void> {
  const targets = [...quickReloginTargets.value];
  if (reloginAllBusy.value || !targets.length) return;
  reloginAllBusy.value = true;
  error.value = "";
  let queued = 0;
  let firstErr = "";
  try {
    for (const email of targets) {
      try {
        await autoLoginStore.reauth(email);
        queued += 1;
      } catch (cause) {
        if (!firstErr) firstErr = extractErrorMessage(cause);
      }
    }
    if (queued > 0) {
      Message.info(
        queued === targets.length
          ? `已为 ${queued} 个账号发起后台重新登录，完成后将自动刷新状态`
          : `已发起 ${queued} / ${targets.length} 个账号的后台重新登录`,
      );
    }
    if (firstErr && queued < targets.length) {
      error.value = firstErr;
    }
  } finally {
    reloginAllBusy.value = false;
  }
}

async function handleRecoverSingle(accountId: string): Promise<void> {
  if (busyAccountId.value || recoveringAll.value) return;
  busyAccountId.value = accountId;
  error.value = "";
  try {
    await serviceStore.recoverAccounts([accountId]);
    Message.success("已清除该账号的冷却与失败状态");
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    busyAccountId.value = null;
  }
}

async function handleResumePaused(accountId: string): Promise<void> {
  if (busyAccountId.value || recoveringAll.value) return;
  busyAccountId.value = accountId;
  error.value = "";
  try {
    await serviceStore.toggleMemberPaused(accountId, false);
    Message.success("已恢复该账号参与 API 调度");
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    busyAccountId.value = null;
  }
}

async function handleRecoverAll(): Promise<void> {
  if (recoveringAll.value || recoverableIds.value.length === 0) return;
  recoveringAll.value = true;
  error.value = "";
  try {
    await serviceStore.recoverAccounts(recoverableIds.value);
    Message.success(`已恢复 ${recoverableIds.value.length} 个账号的调度状态`);
  } catch (cause) {
    error.value = extractErrorMessage(cause);
  } finally {
    recoveringAll.value = false;
  }
}

function handleReauthorize(accountId: string): void {
  visible.value = false;
  emit("reauthorize", accountId);
}
</script>

<template>
  <VuiModalDialog
    :open="visible"
    aria-label="账号池状态详情"
    aria-modal="true"
    width="680px"
    @update:open="val => visible = val"
  >
    <VuiModalHeader title="账号池状态详情" />
    <VuiModalBody>
      <div class="api-card-modal-stack">
        <div class="api-health-overview-bar">
          <div class="api-health-stat">
            <span>可用</span>
            <strong class="is-ok">{{ summary.available }} / {{ summary.total }}</strong>
          </div>
          <div class="api-health-stat">
            <span>异常</span>
            <strong :class="{ 'is-danger': summary.abnormal > 0 }">{{ summary.abnormal }}</strong>
          </div>
          <div class="api-health-stat">
            <span>额度受限</span>
            <strong :class="{ 'is-warn': summary.quotaLimited > 0 }">{{ summary.quotaLimited }}</strong>
          </div>
          <div class="api-health-stat">
            <span>冷却中</span>
            <strong :class="{ 'is-warn': summary.cooldown > 0 }">{{ summary.cooldown }}</strong>
          </div>
          <div class="api-health-stat">
            <span>已暂停</span>
            <strong :class="{ 'is-warn': summary.paused > 0 }">{{ summary.paused }}</strong>
          </div>
          <div v-if="summary.inactive > 0" class="api-health-stat">
            <span>暂未就绪</span>
            <strong>{{ summary.inactive }}</strong>
          </div>
        </div>

        <div v-if="col" class="api-health-cooldown-bar">
          <div class="api-health-cooldown-bar__copy">
            <div class="api-health-cooldown-bar__title">
              <SlidersHorizontal :size="13" />
              <strong>上游过载/瞬时故障冷却上限</strong>
            </div>
            <Tooltip content="如 overloaded / 5xx 等非账号问题的最长冷却时长，默认 30 秒，0 表示不冷却；调低后立即生效，不影响额度耗尽与 401 鉴权冷却">
              <small>非账号故障（overloaded / 5xx），默认 30 秒，0 为不冷却</small>
            </Tooltip>
          </div>
          <div class="api-health-cooldown-bar__controls">
            <InputNumber
              v-model:value="transientCooldownSecsDraft"
              size="small"
              :min="0"
              :max="3600"
              :step="5"
              :disabled="savingCooldown || col.disableCooling"
              aria-label="上游过载冷却上限（秒）"
            />
            <span class="api-health-cooldown-bar__unit">秒</span>
            <Button
              size="small"
              :type="cooldownDirty ? 'primary' : undefined"
              :variant="cooldownDirty ? undefined : 'soft'"
              :tone="cooldownDirty ? undefined : 'neutral'"
              :loading="savingCooldown"
              :disabled="!cooldownDirty || col.disableCooling"
              @click="handleSaveTransientCooldown"
            >
              保存
            </Button>
          </div>
        </div>

        <Alert v-if="error" type="error" closable>{{ error }}</Alert>

        <div v-if="summary.total > 0 && !summary.issues.length" class="api-health-all-good">
          <ShieldCheck :size="20" />
          <div>
            <strong>所有账号状态正常</strong>
            <p>当前账号池中的 {{ summary.total }} 个账号均已就绪，可随时参与 API 调度。</p>
          </div>
        </div>

        <Empty
          v-else-if="summary.total === 0"
          description="当前服务账号池尚未添加成员"
        />

        <div v-else class="api-health-issue-list">
          <article v-for="issue in summary.issues" :key="issue.accountId" class="api-health-issue-card">
            <div class="api-health-issue-card__head">
              <div class="api-health-issue-card__identity">
                <strong :title="issue.displayName">{{ issue.displayName }}</strong>
                <small v-if="issue.email && issue.email !== issue.displayName" :title="issue.email">
                  {{ issue.email }}
                </small>
              </div>
              <div class="api-health-issue-card__tags">
                <Tag size="small" :color="apiServiceIssueTagColor(issue.kind)">{{ issue.kindLabel }}</Tag>
                <Tag size="small" :color="issue.planColor">
                  <template v-if="!issue.isApiKey" #icon><MemberIcon /></template>
                  {{ issue.planLabel }}
                </Tag>
              </div>
            </div>

            <div class="api-health-issue-card__detail">
              <CircleAlert :size="13" />
              <span>{{ issue.detailText }}</span>
            </div>

            <div class="api-health-issue-card__foot">
              <div class="api-health-issue-card__meta">
                <span v-for="q in issue.quotas" :key="q.key" class="api-quota-member-pill">
                  {{ q.label }} {{ formatQuotaPoolPercent(q.percent) }}
                </span>
                <span v-if="issue.consecutiveFailures > 0" class="api-health-fail-count">
                  连续失败 {{ issue.consecutiveFailures }} 次
                </span>
              </div>
              <div class="api-health-issue-card__actions">
                <Button
                  v-if="issue.paused"
                  size="small"
                  type="primary"
                  :loading="busyAccountId === issue.accountId"
                  :disabled="recoveringAll"
                  @click="handleResumePaused(issue.accountId)"
                >
                  恢复调度
                </Button>
                <template v-else-if="issue.needsReauthorize">
                  <template v-if="getReloginAction(issue)">
                    <Tooltip :content="getReloginAction(issue)!.state.tooltip">
                      <Button
                        size="small"
                        :type="getReloginAction(issue)!.state.mode === 'running' ? undefined : 'primary'"
                        :variant="getReloginAction(issue)!.state.mode === 'running' ? 'soft' : undefined"
                        :tone="getReloginAction(issue)!.state.mode === 'running' ? 'brand' : undefined"
                        :loading="busyAccountId === issue.accountId || getReloginAction(issue)!.state.mode === 'running'"
                        :disabled="reloginAllBusy && getReloginAction(issue)!.state.mode === 'idle'"
                        @click="handleQuickReloginSingle(issue)"
                      >
                        <template v-if="getReloginAction(issue)!.state.mode === 'idle'" #icon-before>
                          <KeyRound :size="12" />
                        </template>
                        {{ getReloginAction(issue)!.state.label }}
                      </Button>
                    </Tooltip>
                    <Tooltip content="打开浏览器手动重新授权">
                      <Button
                        size="small"
                        variant="text"
                        tone="neutral"
                        @click="handleReauthorize(issue.accountId)"
                      >
                        手动授权
                      </Button>
                    </Tooltip>
                  </template>
                  <Button
                    v-else
                    size="small"
                    type="primary"
                    @click="handleReauthorize(issue.accountId)"
                  >
                    重新授权
                  </Button>
                </template>
                <Button
                  v-if="issue.recoverable"
                  size="small"
                  variant="soft"
                  tone="neutral"
                  :loading="busyAccountId === issue.accountId"
                  :disabled="recoveringAll"
                  @click="handleRecoverSingle(issue.accountId)"
                >
                  <template #icon-before><RefreshCw :size="12" /></template>
                  恢复
                </Button>
              </div>
            </div>
          </article>
        </div>
      </div>
    </VuiModalBody>
    <VuiModalFooter
      :btns="[
        ...(quickReloginTargets.length > 0
          ? [{
              key: 'relogin-all',
              type: 'primary' as const,
              loading: reloginAllBusy,
              children: `一键重登（${quickReloginTargets.length}）`,
              onClick: () => { void handleQuickReloginAll(); },
            }]
          : []),
        ...(recoverableIds.length > 0
          ? [{
              key: 'recover-all',
              type: quickReloginTargets.length > 0 ? undefined : ('primary' as const),
              loading: recoveringAll,
              children: `全部恢复（${recoverableIds.length}）`,
              onClick: () => { void handleRecoverAll(); },
            }]
          : []),
        {
          key: 'manage',
          children: '管理成员',
          onClick: () => {
            visible = false;
            emit('manageMembers');
          },
        },
        {
          key: 'close',
          type: recoverableIds.length > 0 || quickReloginTargets.length > 0 ? undefined : ('primary' as const),
          children: '关闭',
          onClick: () => { visible = false; },
        },
      ]"
    />
  </VuiModalDialog>
</template>
