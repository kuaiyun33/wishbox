<script setup lang="ts">
import {
  VuiButton as Button,
  VuiCheckbox as Checkbox,
  VuiEmpty as Empty,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInputNumber as InputNumber,
  VuiSelect as Select,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTextarea as Textarea,
  VuiTooltip as Tooltip,
} from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { KeyRound, Route, SlidersHorizontal, Users } from "@lucide/vue";
import { computed, reactive, ref } from "vue";
import { useRouter } from "vue-router";
import { useAccountsStore } from "../../stores/accounts";
import { useAutoLoginStore } from "../../stores/autoLogin";
import { useCodexServiceStore } from "../../stores/codexService";
import type { AccountProfileView } from "../../types/accounts";
import type { AccountHealthState, AccountSpeedTier, AccountUsageStat } from "../../types/codexService";
import { autoLoginPath } from "../registry";
import {
  describeAutoLoginButtonState,
  findActiveAutoLoginJob,
  findSavedAutoLogin,
  type AutoLoginButtonState,
} from "../accounts/auto-login-match";
import { planBadgeColor } from "../accounts/profile-format";
import {
  formatCooldownRemaining,
  summarizeApiServicePoolHealth,
} from "../accounts/api-service-quota-pool";
import MemberIcon from "../../components/MemberIcon.vue";
import CodexServiceRoutingDrawer from "./CodexServiceRoutingDrawer.vue";
import {
  extractErrorMessage,
  formatCompactNumber,
  formatPercent,
  formatUsd,
  parseLinesList,
  ROUTING_STRATEGY_OPTIONS,
  SPEED_TIER_OPTIONS,
} from "./format";

const router = useRouter();
const serviceStore = useCodexServiceStore();
const accountsStore = useAccountsStore();
const autoLoginStore = useAutoLoginStore();
const busy = ref(false);
const reloginAccountId = ref<string | null>(null);

const routingDrawerVisible = ref(false);
const memberDrawerVisible = ref(false);
const selectedMemberIds = ref<string[]>([]);
const restrictFreeDraft = ref(false);

// 单成员策略编辑抽屉
const policyDrawerVisible = ref(false);
const policyAccount = ref<AccountProfileView | null>(null);
const memberPolicyDraft = reactive({
  hourlyFloor: 0,
  weeklyFloor: 0,
  concurrencyLimit: 0,
  speedTier: "" as AccountSpeedTier | "",
  excludedModelsText: "",
  priority: 100,
  weight: 100,
  isPreferred: false,
  isBackup: false,
});

const col = computed(() => serviceStore.state?.collection ?? null);
const allProfiles = computed(() => accountsStore.store?.profiles ?? []);
const healthMap = computed(() => {
  const m = new Map<string, AccountHealthState>();
  for (const h of serviceStore.state?.accountHealth ?? []) {
    m.set(h.accountId, h);
  }
  return m;
});
const dailyAccountStatsMap = computed(() => {
  const m = new Map<string, AccountUsageStat>();
  for (const a of serviceStore.state?.dailyStats.accounts ?? []) {
    m.set(a.accountId, a);
  }
  return m;
});

const memberProfiles = computed(() => {
  const ids = new Set(col.value?.accountIds ?? []);
  const profileMap = new Map(allProfiles.value.map((p) => [p.id, p]));
  return [...ids].map((id) => profileMap.get(id)).filter((p): p is AccountProfileView => Boolean(p));
});

const memberIssues = computed(() => {
  const summary = summarizeApiServicePoolHealth(
    memberProfiles.value,
    col.value?.accountIds ?? [],
    serviceStore.state?.accountHealth,
    col.value?.pausedAccountIds,
  );
  return new Map(summary.issues.map((issue) => [issue.accountId, issue]));
});

const activeStrategyMeta = computed(() =>
  ROUTING_STRATEGY_OPTIONS.find((item) => item.value === (col.value?.routingStrategy ?? "auto")),
);
const transientCooldownLabel = computed(() => {
  const secs = Math.round((col.value?.transientCooldownMs ?? 30_000) / 1000);
  return secs <= 0 ? "过载不冷却" : `过载冷却 ≤ ${secs}s`;
});

function getMemberReloginAction(profile: AccountProfileView): {
  email: string;
  state: AutoLoginButtonState;
} | null {
  const issue = memberIssues.value.get(profile.id);
  if (!issue?.needsReauthorize) return null;
  const saved = findSavedAutoLogin(
    {
      accountId: profile.id,
      email: profile.summary.email,
      isApiKey: Boolean(profile.apiConfig),
    },
    autoLoginStore.saved,
  );
  if (!saved) return null;
  const activeJob = findActiveAutoLoginJob(saved.email, autoLoginStore.state.jobs);
  return {
    email: saved.email,
    state: describeAutoLoginButtonState(activeJob, saved),
  };
}

async function handleMemberQuickRelogin(profile: AccountProfileView): Promise<void> {
  const action = getMemberReloginAction(profile);
  if (!action) return;
  if (action.state.mode === "running" || action.state.mode === "pending") {
    void router.push(autoLoginPath);
    return;
  }
  if (reloginAccountId.value) return;
  reloginAccountId.value = profile.id;
  try {
    await autoLoginStore.reauth(action.email);
    Message.info(`已发起后台重新登录：${action.email}，完成后将自动恢复账号状态`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    reloginAccountId.value = null;
  }
}

function hasRecoverableCooldown(health: AccountHealthState | undefined): boolean {
  if (!health || health.paused) return false;
  return (
    health.consecutiveFailures > 0 ||
    health.schedulerReason === "cooling" ||
    health.schedulerReason === "account_cooling"
  );
}

function memberStatusColor(accountId: string): "green" | "orange" | "red" {
  const kind = memberIssues.value.get(accountId)?.kind;
  if (!kind) return "green";
  return kind === "auth" || kind === "unavailable" ? "red" : "orange";
}

function memberCooldownHint(health: AccountHealthState | undefined): string {
  if (!health) return "";
  const issue = memberIssues.value.get(health.accountId);
  if (!issue || issue.cooldownRemainingMs <= 0) return "";
  const label = issue.kind === "quota" ? "预计重置" : "冷却剩余";
  return `${label} ${formatCooldownRemaining(issue.cooldownRemainingMs)}`;
}

const recoverableMemberCount = computed(() =>
  memberProfiles.value.filter((p) => hasRecoverableCooldown(healthMap.value.get(p.id))).length,
);

async function recoverAll(): Promise<void> {
  busy.value = true;
  try {
    const count = recoverableMemberCount.value;
    await serviceStore.recoverAccounts([]);
    if (count > 0) {
      Message.success(`已清除 ${count} 个账号的运行时冷却并恢复健康状态`);
    } else {
      Message.info("已同步账号健康状态（纯额度耗尽账号需等待重置时间到达或探测刷新后自动恢复）");
    }
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function openMemberDrawer(): void {
  selectedMemberIds.value = [...(col.value?.accountIds ?? [])];
  restrictFreeDraft.value = Boolean(col.value?.restrictFreeAccounts);
  memberDrawerVisible.value = true;
}

defineExpose({ openMemberDrawer });

function toggleSelectedMember(id: string, checked: boolean): void {
  if (checked) {
    if (!selectedMemberIds.value.includes(id)) selectedMemberIds.value.push(id);
  } else {
    selectedMemberIds.value = selectedMemberIds.value.filter((item) => item !== id);
  }
}

async function saveMembers(): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.saveMembers(selectedMemberIds.value, restrictFreeDraft.value);
    memberDrawerVisible.value = false;
    Message.success(`账号池成员已更新（共 ${selectedMemberIds.value.length} 个）`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function togglePaused(accountId: string, paused: boolean): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.toggleMemberPaused(accountId, paused);
    Message.success(paused ? "已暂停该账号参与 API 调度" : "已恢复该账号参与 API 调度");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function removeMember(accountId: string): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.removeMember(accountId);
    Message.success("已从 API 账号池移除");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function recoverSingle(accountId: string): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.recoverAccounts([accountId]);
    Message.success("已清除冷却并恢复健康状态");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function openMemberPolicy(profile: AccountProfileView): void {
  const c = col.value;
  const floors = c?.accountQuotaFloors?.[profile.id];
  const rule = c?.customRoutingRules.find((r) => r.accountId === profile.id);
  const modelRule = c?.accountModelRules.find((r) => r.accountId === profile.id);
  policyAccount.value = profile;
  memberPolicyDraft.hourlyFloor = floors?.hourlyPercent ?? 0;
  memberPolicyDraft.weeklyFloor = floors?.weeklyPercent ?? 0;
  memberPolicyDraft.concurrencyLimit = c?.accountConcurrencyLimits?.[profile.id] ?? 0;
  memberPolicyDraft.speedTier = c?.accountSpeeds?.[profile.id] ?? "";
  memberPolicyDraft.excludedModelsText = (modelRule?.excludedModels ?? []).join("\n");
  memberPolicyDraft.priority = rule?.priority ?? 100;
  memberPolicyDraft.weight = rule?.weight ?? 100;
  memberPolicyDraft.isPreferred = rule?.isPreferred ?? false;
  memberPolicyDraft.isBackup = rule?.isBackup ?? false;
  policyDrawerVisible.value = true;
}

async function saveMemberPolicy(): Promise<void> {
  if (!policyAccount.value) return;
  busy.value = true;
  try {
    await serviceStore.updateMemberPolicy({
      accountId: policyAccount.value.id,
      quotaFloors: {
        hourlyPercent: memberPolicyDraft.hourlyFloor > 0 ? Math.round(memberPolicyDraft.hourlyFloor) : null,
        weeklyPercent: memberPolicyDraft.weeklyFloor > 0 ? Math.round(memberPolicyDraft.weeklyFloor) : null,
      },
      concurrencyLimit: Math.max(0, Math.round(memberPolicyDraft.concurrencyLimit)),
      speedTier: memberPolicyDraft.speedTier || null,
      excludedModels: parseLinesList(memberPolicyDraft.excludedModelsText),
      customRule: {
        accountId: policyAccount.value.id,
        priority: Math.round(memberPolicyDraft.priority),
        weight: Math.max(1, Math.round(memberPolicyDraft.weight)),
        isPreferred: memberPolicyDraft.isPreferred,
        isBackup: memberPolicyDraft.isBackup,
      },
    });
    policyDrawerVisible.value = false;
    Message.success(`「${policyAccount.value.alias}」调度策略已保存`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="cs-grid-stack">
    <!-- 紧凑调度摘要条（点击“调度设置”滑出抽屉配置 10 种策略与运行选项） -->
    <section class="cs-panel cs-panel--compact">
      <div class="cs-panel__head">
        <div class="cs-summary-inline">
          <h2><Route :size="15" /> 调度策略</h2>
          <Tooltip :content="activeStrategyMeta?.desc || ''">
            <Tag size="small" color="blue">{{ activeStrategyMeta?.label || "智能均衡" }}</Tag>
          </Tooltip>
          <Tag size="small">{{ col?.sessionAffinity ? "会话亲和开" : "会话亲和关" }}</Tag>
          <Tag size="small">
            {{ (col?.maxRetryCredentials ?? 0) === 0 ? "全池故障转移" : `重试 ${col?.maxRetryCredentials} 次` }}
          </Tag>
          <Tooltip content="上游过载/5xx 等非账号故障的最长冷却时长（点击右侧调度设置可自定义）">
            <Tag size="small">{{ transientCooldownLabel }}</Tag>
          </Tooltip>
          <Tag v-if="col?.restrictFreeAccounts" size="small" color="orange">跳过 Free</Tag>
        </div>
        <div class="cs-panel__actions">
          <Button size="small" variant="soft" tone="neutral" @click="routingDrawerVisible = true">
            <template #icon-before><SlidersHorizontal :size="13" /></template>
            调度设置
          </Button>
        </div>
      </div>
    </section>

    <!-- 账号池成员网格 -->
    <section class="cs-panel">
      <div class="cs-panel__head">
        <div class="cs-panel__title">
          <h2><Users :size="15" /> 账号池成员（{{ memberProfiles.length }}）</h2>
          <p>可为单账号独立配置额度下限、并发与禁用模型。</p>
        </div>
        <div class="cs-panel__actions">
          <Button size="small" variant="soft" tone="neutral" :disabled="busy" @click="recoverAll">
            全部恢复健康
          </Button>
          <Button size="small" type="primary" icon-before="v-plus" :disabled="busy" @click="openMemberDrawer">
            管理成员
          </Button>
        </div>
      </div>

      <Empty v-if="!memberProfiles.length" description="暂无账号池成员，点击“管理成员”或在账号卡点击“直接加入 API”" />
      <div v-else class="cs-member-grid">
        <article
          v-for="profile in memberProfiles"
          :key="profile.id"
          class="cs-member-card"
          :class="{
            'is-highlight': serviceStore.focusAccountId === profile.id,
            'is-abnormal': memberStatusColor(profile.id) === 'red',
          }"
        >
          <div class="cs-member-card__head">
            <div style="min-width: 0; flex: 1;">
              <strong :title="profile.alias">{{ profile.alias }}</strong>
              <small :title="profile.summary.email || profile.apiConfig?.baseUrl || ''">
                {{ profile.summary.email || profile.apiConfig?.baseUrl || "未识别身份" }}
              </small>
            </div>
            <div class="cs-panel__actions">
              <Tag size="small" :color="memberStatusColor(profile.id)">
                {{ memberIssues.get(profile.id)?.kindLabel ?? "可用" }}
              </Tag>
              <Tag size="small" :color="profile.apiConfig ? 'cyan' : planBadgeColor(profile)" data-testid="cs-member-plan-badge">
                <template v-if="!profile.apiConfig" #icon><MemberIcon /></template>
                {{ profile.apiConfig ? "API 源" : (profile.summary.plan || "CHATGPT").toUpperCase() }}
              </Tag>
            </div>
          </div>

          <div class="cs-member-card__stats">
            <span>5h：<strong>{{ formatPercent(healthMap.get(profile.id)?.fiveHourRemainingPercent) }}</strong></span>
            <span>周：<strong>{{ formatPercent(healthMap.get(profile.id)?.weeklyRemainingPercent) }}</strong></span>
            <span>今日：<strong>{{ dailyAccountStatsMap.get(profile.id)?.usage.requestCount ?? 0 }} 次</strong></span>
            <span>Token：<strong>{{ formatCompactNumber(dailyAccountStatsMap.get(profile.id)?.usage.totalTokens ?? 0) }}</strong></span>
            <span>费用：<strong>{{ formatUsd(dailyAccountStatsMap.get(profile.id)?.usage.estimatedCostUsd ?? 0) }}</strong></span>
            <span v-if="memberCooldownHint(healthMap.get(profile.id))" style="color: var(--app-warning, #d97706);">
              {{ memberCooldownHint(healthMap.get(profile.id)) }}
            </span>
            <span v-if="(healthMap.get(profile.id)?.consecutiveFailures ?? 0) > 0" style="color: var(--app-danger);">
              连续失败 {{ healthMap.get(profile.id)?.consecutiveFailures }}
            </span>
          </div>

          <div class="cs-member-card__foot">
            <div class="cs-panel__actions">
              <Tooltip
                v-if="getMemberReloginAction(profile)"
                :content="getMemberReloginAction(profile)!.state.tooltip"
              >
                <Button
                  size="small"
                  :type="getMemberReloginAction(profile)!.state.mode === 'running' ? undefined : 'primary'"
                  :variant="getMemberReloginAction(profile)!.state.mode === 'running' ? 'soft' : undefined"
                  :tone="getMemberReloginAction(profile)!.state.mode === 'running' ? 'brand' : undefined"
                  :loading="reloginAccountId === profile.id || getMemberReloginAction(profile)!.state.mode === 'running'"
                  @click="handleMemberQuickRelogin(profile)"
                >
                  <template v-if="getMemberReloginAction(profile)!.state.mode === 'idle'" #icon-before>
                    <KeyRound :size="12" />
                  </template>
                  {{ getMemberReloginAction(profile)!.state.compactLabel }}
                </Button>
              </Tooltip>
              <Button size="small" variant="soft" tone="neutral" @click="openMemberPolicy(profile)">
                策略设置
              </Button>
              <Button
                v-if="hasRecoverableCooldown(healthMap.get(profile.id))"
                size="small"
                variant="soft"
                tone="neutral"
                @click="recoverSingle(profile.id)"
              >
                清除冷却
              </Button>
            </div>
            <div class="cs-panel__actions">
              <Tooltip :content="healthMap.get(profile.id)?.paused ? '恢复调度' : '暂停调度'">
                <Button
                  size="small"
                  variant="soft"
                  tone="neutral"
                  :disabled="busy"
                  @click="togglePaused(profile.id, !healthMap.get(profile.id)?.paused)"
                >
                  {{ healthMap.get(profile.id)?.paused ? "恢复" : "暂停" }}
                </Button>
              </Tooltip>
              <Tooltip content="移出 API 账号池">
                <Button size="small" variant="soft" tone="neutral" icon="v-trash" :disabled="busy" @click="removeMember(profile.id)" />
              </Tooltip>
            </div>
          </div>
        </article>
      </div>
    </section>

    <!-- 调度策略与高级选项抽屉 -->
    <CodexServiceRoutingDrawer v-model:visible="routingDrawerVisible" />

    <!-- 管理账号池成员抽屉 -->
    <Drawer
      v-model:visible="memberDrawerVisible"
      title="管理 API 账号池成员"
      :width="'min(540px, 100vw)'"
      :mask-closable="false"
      unmount-on-close
    >
      <div class="cs-grid-stack">
        <div class="cs-panel__actions">
          <Button size="small" @click="selectedMemberIds = allProfiles.map(p => p.id)">全选</Button>
          <Button size="small" @click="selectedMemberIds = allProfiles.filter(p => p.enabled).map(p => p.id)">仅选已启用</Button>
          <Button size="small" @click="selectedMemberIds = []">清空</Button>
          <label class="cs-capsule-toggle">
            <span>跳过 Free 账号</span>
            <Switch v-model:checked="restrictFreeDraft" />
          </label>
        </div>

        <Empty v-if="!allProfiles.length" description="请先在「Codex 账号」页添加账号" />
        <div v-else class="cs-grid-stack">
          <div v-for="p in allProfiles" :key="p.id" class="cs-member-pick-row">
            <Checkbox
              :value="p.id"
              :label="`${p.alias}（${p.summary.email || p.apiConfig?.baseUrl || '未识别'}）`"
              :checked="selectedMemberIds.includes(p.id)"
              @change="checked => toggleSelectedMember(p.id, checked)"
            />
            <Tag size="small" :color="p.apiConfig ? 'cyan' : planBadgeColor(p)">
              <template v-if="!p.apiConfig" #icon><MemberIcon /></template>
              {{ p.apiConfig ? "API 源" : (p.summary.plan || "CHATGPT").toUpperCase() }}
            </Tag>
          </div>
        </div>
      </div>

      <template #footer>
        <Button type="primary" :loading="busy" @click="saveMembers">保存成员（{{ selectedMemberIds.length }}）</Button>
        <Button @click="memberDrawerVisible = false">取消</Button>
      </template>
    </Drawer>

    <!-- 单成员策略编辑抽屉 -->
    <Drawer
      v-model:visible="policyDrawerVisible"
      :title="`成员策略 · ${policyAccount?.alias || ''}`"
      :width="'min(540px, 100vw)'"
      :mask-closable="false"
      unmount-on-close
    >
      <Form layout="vertical" :model="memberPolicyDraft">
        <div class="cs-form-grid-two">
          <FormItem label="5h 额度保留下限（%，0 关闭）">
            <InputNumber v-model:value="memberPolicyDraft.hourlyFloor" :min="0" :max="99" />
          </FormItem>
          <FormItem label="周额度保留下限（%，0 关闭）">
            <InputNumber v-model:value="memberPolicyDraft.weeklyFloor" :min="0" :max="99" />
          </FormItem>
          <FormItem label="单账号并发上限（0 跟随全局）">
            <InputNumber v-model:value="memberPolicyDraft.concurrencyLimit" :min="0" :max="64" />
          </FormItem>
          <FormItem label="速度档位">
            <Select v-model:value="memberPolicyDraft.speedTier" :options="SPEED_TIER_OPTIONS" />
          </FormItem>
          <FormItem label="自定义优先级（越大越优先）">
            <InputNumber v-model:value="memberPolicyDraft.priority" :min="1" :max="1000" />
          </FormItem>
          <FormItem label="自定义权重（同优先级按权重分配）">
            <InputNumber v-model:value="memberPolicyDraft.weight" :min="1" :max="1000" />
          </FormItem>
        </div>

        <div class="cs-switch-list" style="margin-bottom: 12px;">
          <label class="cs-switch-row">
            <div>
              <strong>首选账号</strong>
              <small>在自定义规则调度下优先分配流量</small>
            </div>
            <Switch v-model:checked="memberPolicyDraft.isPreferred" />
          </label>
          <label class="cs-switch-row">
            <div>
              <strong>设为备用账号</strong>
              <small>仅在常规账号不可用时启用兜底</small>
            </div>
            <Switch v-model:checked="memberPolicyDraft.isBackup" />
          </label>
        </div>

        <FormItem label="该账号禁用模型（每行一个，支持 * 通配）">
          <Textarea v-model:value="memberPolicyDraft.excludedModelsText" :rows="3" placeholder="例如：gpt-5.4" />
        </FormItem>
      </Form>

      <template #footer>
        <Button type="primary" :loading="busy" @click="saveMemberPolicy">保存策略</Button>
        <Button @click="policyDrawerVisible = false">取消</Button>
      </template>
    </Drawer>
  </div>
</template>
