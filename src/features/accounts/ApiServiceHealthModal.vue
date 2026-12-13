<script setup lang="ts">
import {
  VuiButton as Button,
  VuiEmpty as Empty,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiTag as Tag,
} from "vueui";
import { Alert, Message } from "../shared/account-controls";
import { CircleAlert, RefreshCw, ShieldCheck } from "@lucide/vue";
import { computed, ref } from "vue";
import MemberIcon from "../../components/MemberIcon.vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { extractErrorMessage } from "../codex-service/format";
import {
  apiServiceIssueTagColor,
  formatQuotaPoolPercent,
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

const serviceStore = useCodexServiceStore();
const busyAccountId = ref<string | null>(null);
const recoveringAll = ref(false);
const error = ref("");

const recoverableIds = computed(() =>
  props.summary.issues.filter((item) => item.recoverable).map((item) => item.accountId),
);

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
    width="660px"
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
                <Button
                  v-else-if="issue.needsReauthorize"
                  size="small"
                  type="primary"
                  @click="handleReauthorize(issue.accountId)"
                >
                  重新授权
                </Button>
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
        ...(recoverableIds.length > 0
          ? [{
              key: 'recover-all',
              type: 'primary' as const,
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
          type: recoverableIds.length > 0 ? undefined : ('primary' as const),
          children: '关闭',
          onClick: () => { visible = false; },
        },
      ]"
    />
  </VuiModalDialog>
</template>
