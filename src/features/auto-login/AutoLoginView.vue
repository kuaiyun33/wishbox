<script setup lang="ts">
import {
  VuiButton as Button,
  VuiDropdownMenu as DropdownMenu,
  VuiEmpty as Empty,
  VuiInput as Input,
  VuiMenuTriggerText as MenuTriggerText,
  VuiSelect as Select,
  VuiStatus as Status,
  VuiTabs as Tabs,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
  VuiTypographyParagraph as TypographyParagraph,
  type DropdownMenuItem,
  type TypographyEllipsis,
} from "vueui";
import { Alert, Message, Skeleton, SkeletonLine } from "../shared/account-controls";
import {
  AlertTriangle,
  ArrowUpRight,
  CheckCircle2,
  Image as ImageIcon,
  KeyRound,
  LoaderCircle,
  Mail,
  Search,
} from "@lucide/vue";
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { confirmAction } from "../../components/app-dialog-state";
import MemberIcon from "../../components/MemberIcon.vue";
import { useAccountsStore } from "../../stores/accounts";
import { useAutoLoginStore } from "../../stores/autoLogin";
import { isApiKeyPlan, planNameBadgeColor } from "../accounts/profile-format";
import { accountsPath } from "../registry";
import type { AutoLoginJob, SavedLoginRow } from "../../types/autoLogin";
import AutoLoginBatchDrawer from "./AutoLoginBatchDrawer.vue";
import AutoLoginSettingsDrawer from "./AutoLoginSettingsDrawer.vue";
import AutoLoginCodeDrawer from "./AutoLoginCodeDrawer.vue";
import AutoLoginScreenshotDrawer, {
  type AutoLoginScreenshotPreview,
} from "./AutoLoginScreenshotDrawer.vue";
import "./auto-login.less";

const router = useRouter();
const autoLogin = useAutoLoginStore();
const accountsStore = useAccountsStore();
/** 长错误提示默认折叠为 2 行，超出时通过 VueUI 排版组件提供展开/收起。 */
const ERROR_ELLIPSIS: TypographyEllipsis = { rows: 2, expandable: true };

const activeTab = ref<"saved" | "queue">("saved");
const search = ref("");
const statusFilter = ref("all");
const batchDrawerVisible = ref(false);
const settingsDrawerVisible = ref(false);
const codeDrawerVisible = ref(false);
const screenshotDrawerVisible = ref(false);
const activeScreenshot = ref<AutoLoginScreenshotPreview | null>(null);
const pageError = ref("");
/** 2FA 更换任务的前端实时日志（不含密码或密钥明文）。 */
const twofaRunning = ref(false);
const twofaEmail = ref("");
const twofaLogs = ref<Array<{ phase: string; message: string; at: number }>>([]);
let unlistenTwofa: UnlistenFn | null = null;

const state = computed(() => autoLogin.state);
const saved = computed(() => autoLogin.saved);
const running = computed(() => state.value.running);
const activeJobCount = computed(
  () =>
    state.value.jobs.filter((job) =>
      job.status === "queued" || job.status === "running" || job.status === "pending",
    ).length,
);

const tabs = computed(() => [
  {
    value: "saved",
    label: "已存密钥串",
    ...(saved.value.length ? { count: saved.value.length } : {}),
  },
  {
    value: "queue",
    label: "登录队列",
    ...(activeJobCount.value
      ? { count: activeJobCount.value }
      : state.value.jobs.length
        ? { count: state.value.jobs.length }
        : {}),
  },
]);

const statusOptions = [
  { value: "all", label: "全部状态" },
  { value: "ok", label: "可用" },
  { value: "pending", label: "未登录" },
  { value: "failed", label: "异常/失败" },
  { value: "disabled", label: "已停用/封禁" },
];

const filteredSaved = computed(() => {
  const query = search.value.trim().toLowerCase();
  return saved.value
    .map((row) => ({ row, status: savedRowStatus(row), menus: savedRowMenus(row) }))
    .filter(({ row, status }) => {
      if (statusFilter.value !== "all" && status.kind !== statusFilter.value) return false;
      if (!query) return true;
      return [row.email, row.lastError, row.errorCode, status.label]
        .some((text) => text?.toLowerCase().includes(query));
    });
});

// 当后台产生新的邮箱验证码请求时，自动提示并弹出补录抽屉
watch(
  () => state.value.pending.length,
  (next, prev) => {
    if (next > (prev ?? 0)) {
      activeTab.value = "queue";
      codeDrawerVisible.value = true;
    }
  },
);

function formatTime(ms?: number | null): string {
  if (!ms) return "—";
  return new Date(ms).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function formatPercent(value: number | null): string {
  return value === null ? "未知" : `${value}%`;
}

function jobStatusMeta(job: AutoLoginJob): {
  label: string;
  color: "neutral" | "blue" | "orange" | "green" | "red";
} {
  switch (job.status) {
    case "queued":
      return { label: "排队中", color: "neutral" };
    case "running":
      return { label: "登录中", color: "blue" };
    case "pending":
      return { label: "等待验证码", color: "orange" };
    case "success":
      return { label: "成功", color: "green" };
    case "failed":
      return { label: "失败", color: "red" };
  }
}

function savedRowStatus(row: SavedLoginRow): {
  kind: "ok" | "pending" | "failed" | "disabled";
  label: string;
  color: "blue" | "purple" | "orange" | "green" | "red";
  icon: string;
} {
  if (row.errorCode === "banned") return { kind: "disabled", label: "已封禁/停用", color: "red", icon: "v-ban" };
  if (!row.enabled) {
    return {
      kind: row.lastLoginAt || row.lastError ? "disabled" : "pending",
      label: "仅手动登录",
      color: "blue",
      icon: "v-mouse-pointer-click",
    };
  }
  if (row.failCount >= state.value.settings.retryLimit) {
    return { kind: "failed", label: "自动重试已停止", color: "orange", icon: "v-circle-pause" };
  }
  if (row.lastError) return { kind: "failed", label: "上次失败", color: "red", icon: "v-circle-x" };
  if (row.lastLoginAt) return { kind: "ok", label: "可用", color: "green", icon: "v-circle-check" };
  return { kind: "pending", label: "未登录", color: "purple", icon: "v-hourglass" };
}

/**
 * 根据账号的登录记录和自动重授权状态生成更多操作菜单。
 *
 * @param row 已存密钥串摘要
 * @returns 当前账号可用的操作，有失败截图时将查看入口放在首项
 */
function savedRowMenus(row: SavedLoginRow): DropdownMenuItem[] {
  const menus: DropdownMenuItem[] = [
    {
      value: "run",
      label: row.lastLoginAt ? "重新授权" : "立即登录",
      icon: row.lastLoginAt ? "v-refresh-cw" : "v-play",
    },
    { value: "twofa", label: "更换 2FA", icon: "v-key-round" },
    { value: "toggle", label: row.enabled ? "停用" : "启用", icon: "v-power" },
    { value: "remove", label: "删除", icon: "v-trash", tone: "danger", divider: true },
  ];
  if (row.lastScreenshotPath) {
    menus.unshift({ value: "screenshot", label: "错误截图", icon: "v-image" });
  }
  return menus;
}

/**
 * 将所选菜单项交给当前账号的操作处理函数。
 *
 * @param row 触发菜单的已存密钥串摘要
 * @param action 菜单项标识
 * @returns 操作完成后结束
 */
async function handleSavedAction(row: SavedLoginRow, action: string): Promise<void> {
  switch (action) {
    case "screenshot": return openSavedScreenshot(row);
    case "run": return handleRunSaved(row);
    case "twofa": return handleChangeTwofa(row);
    case "toggle": return handleToggleSaved(row);
    case "remove": return handleRemoveSaved(row);
  }
}

function handleTabChange(next: string): void {
  activeTab.value = next === "queue" ? "queue" : "saved";
}

function handleBatchSaved(): void {
  search.value = "";
  statusFilter.value = "all";
  activeTab.value = "saved";
}

async function handleRefresh(): Promise<void> {
  pageError.value = "";
  try {
    await autoLogin.reload();
  } catch (cause) {
    pageError.value = cause instanceof Error ? cause.message : String(cause);
  }
}

async function handleCancelAll(): Promise<void> {
  pageError.value = "";
  try {
    await autoLogin.cancelAll();
    Message.info("已取消所有排队和进行中的登录任务");
  } catch (cause) {
    pageError.value = cause instanceof Error ? cause.message : String(cause);
  }
}

/**
 * 由用户主动打开官网核对账号。系统浏览器不继承登录窗口的会话。
 *
 * @returns 浏览器接收请求后结束
 */
async function openSecuritySettings(): Promise<void> {
  try {
    await invoke("antigravity_open_url", { url: "https://chatgpt.com/settings/security" });
  } catch (cause) {
    Message.error(`无法打开 ChatGPT 安全设置：${cause instanceof Error ? cause.message : String(cause)}`);
  }
}

/** 一键更换 ChatGPT 2FA，并实时展示每个步骤。 */
async function handleChangeTwofa(row: SavedLoginRow): Promise<void> {
  const confirmed = await confirmAction({
    title: "更换 ChatGPT 2FA",
    content: `将用 ${row.email} 的已存凭据登录 ChatGPT，关闭旧的两步验证、启用新的验证器，并把新密钥加密回存到本机。过程中会打开无痕窗口，请勿关闭；完成后下次登录自动使用新密钥。`,
    okText: "开始更换",
  });
  if (!confirmed) return;
  pageError.value = "";
  twofaRunning.value = true;
  twofaEmail.value = row.email;
  twofaLogs.value = [{ phase: "prepare", message: "正在启动更换任务", at: Date.now() }];
  try {
    const done = await invoke<string>("accounts_auto_login_change_twofa", { email: row.email });
    Message.success(`${done} 的 ChatGPT 2FA 已更换，新密钥已加密回存`);
    await autoLogin.reload(true);
  } catch (cause) {
    pageError.value = cause instanceof Error ? cause.message : String(cause);
    Message.error(pageError.value);
  } finally {
    twofaRunning.value = false;
  }
}

async function handleRunSaved(row: SavedLoginRow): Promise<void> {
  pageError.value = "";
  try {
    if (row.lastLoginAt) {
      await autoLogin.reauth(row.email);
      Message.info(`已将 ${row.email} 加入重新授权队列`);
    } else {
      await autoLogin.startSaved(row.email, state.value.settings.joinApiPool);
      Message.info(`已将 ${row.email} 加入自动登录队列`);
    }
    activeTab.value = "queue";
  } catch (cause) {
    pageError.value = cause instanceof Error ? cause.message : String(cause);
    Message.error(pageError.value);
  }
}

async function handleToggleSaved(row: SavedLoginRow): Promise<void> {
  pageError.value = "";
  try {
    await autoLogin.setSavedEnabled(row.email, !row.enabled);
    Message.success(!row.enabled ? `已启用 ${row.email} 自动重授权` : `已停用 ${row.email} 自动重授权`);
  } catch (cause) {
    pageError.value = cause instanceof Error ? cause.message : String(cause);
    Message.error(pageError.value);
  }
}

async function handleRemoveSaved(row: SavedLoginRow): Promise<void> {
  const confirmed = await confirmAction({
    title: "删除本地密钥串",
    content: `确定删除 ${row.email} 的本地加密密钥串？删除后不可恢复，该账号将不再支持自动重授权（已保存的 Codex 账号不受影响）。`,
    okText: "删除",
    danger: true,
  });
  if (!confirmed) return;
  pageError.value = "";
  try {
    await autoLogin.removeSaved(row.email);
    Message.success("已删除本地密钥串");
  } catch (cause) {
    pageError.value = cause instanceof Error ? cause.message : String(cause);
    Message.error(pageError.value);
  }
}

function openJobScreenshot(job: AutoLoginJob): void {
  if (!job.screenshotPath) return;
  activeScreenshot.value = {
    email: job.email,
    error: job.error || job.message,
    errorCode: job.errorCode,
    diagnosticSummary: job.diagnosticSummary ?? null,
    screenshotPath: job.screenshotPath,
    finishedAt: job.finishedAt,
  };
  screenshotDrawerVisible.value = true;
}

function openSavedScreenshot(row: SavedLoginRow): void {
  if (!row.lastScreenshotPath) return;
  activeScreenshot.value = {
    email: row.email,
    error: row.lastError,
    errorCode: row.errorCode,
    diagnosticSummary: null,
    screenshotPath: row.lastScreenshotPath,
    finishedAt: row.updatedAt,
  };
  screenshotDrawerVisible.value = true;
}

function goAccounts(): void {
  void accountsStore.reload().catch(() => {});
  void router.push(accountsPath);
}

onMounted(async () => {
  unlistenTwofa = await listen<{ email: string; phase: string; message: string }>(
    "twofa://progress",
    (event) => {
      if (event.payload.email !== twofaEmail.value) return;
      twofaLogs.value.push({
        phase: event.payload.phase,
        message: event.payload.message,
        at: Date.now(),
      });
    },
  );
  await autoLogin.ensureListening();
  try {
    await autoLogin.reload();
    if (state.value.pending.length > 0) {
      activeTab.value = "queue";
      codeDrawerVisible.value = true;
    } else if (state.value.running) {
      activeTab.value = "queue";
    }
  } catch (cause) {
    pageError.value = cause instanceof Error ? cause.message : String(cause);
  }
});
onBeforeUnmount(() => {
  unlistenTwofa?.();
  unlistenTwofa = null;
});

</script>

<template>
  <section class="al-view">
    <!-- 顶部无边框几何水晶雕塑主控卡片 -->
    <header
      class="al-hero"
      :class="{ 'is-running': running, 'is-pending': state.pending.length > 0 }"
    >
      <!-- 多层复合艺术背景：3D 光学玻璃几何叠片雕塑 + 精密同心验证轨道与十字微标 + 可读性柔罩 -->
      <div class="al-hero__backdrop" aria-hidden="true">
        <div class="al-hero__art" />
        <svg class="al-hero__fx" viewBox="0 0 960 220" preserveAspectRatio="xMaxYMid slice">
          <defs>
            <pattern id="al-hero-cross" width="28" height="28" patternUnits="userSpaceOnUse">
              <path d="M 14 11.5 V 16.5 M 11.5 14 H 16.5" stroke="currentColor" stroke-width="0.7" fill="none" />
            </pattern>
            <radialGradient id="al-hero-cross-fade" cx="78%" cy="50%" r="42%">
              <stop offset="0%" stop-color="#ffffff" stop-opacity="0.75" />
              <stop offset="60%" stop-color="#ffffff" stop-opacity="0.22" />
              <stop offset="100%" stop-color="#ffffff" stop-opacity="0" />
            </radialGradient>
            <mask id="al-hero-cross-mask">
              <rect width="960" height="220" fill="url(#al-hero-cross-fade)" />
            </mask>
            <linearGradient id="al-hero-orbit-grad" x1="0%" y1="0%" x2="100%" y2="100%">
              <stop offset="0%" stop-color="var(--al-hero-orbit-a)" stop-opacity="0" />
              <stop offset="50%" stop-color="var(--al-hero-orbit-a)" stop-opacity="0.75" />
              <stop offset="100%" stop-color="var(--al-hero-orbit-b)" stop-opacity="0" />
            </linearGradient>
          </defs>

          <rect
            class="al-hero__grid"
            width="960"
            height="220"
            fill="url(#al-hero-cross)"
            mask="url(#al-hero-cross-mask)"
          />

          <circle
            class="al-hero__ring al-hero__ring--outer"
            cx="776"
            cy="112"
            r="142"
            fill="none"
            stroke="url(#al-hero-orbit-grad)"
            stroke-width="1.15"
          />
          <circle
            class="al-hero__ring al-hero__ring--inner"
            cx="776"
            cy="112"
            r="92"
            fill="none"
            stroke="url(#al-hero-orbit-grad)"
            stroke-width="1"
          />
        </svg>
        <div class="al-hero__scrim" />
      </div>

      <div class="al-hero__content">
        <div class="al-hero__top">
          <div class="al-hero__identity">
            <div class="al-hero__title-row">
              <KeyRound :size="19" :stroke-width="1.9" class="al-hero__mark" aria-hidden="true" />
              <h1>Codex 登录</h1>
              <Status
                class="al-hero__status"
                size="small"
                icon
                :type="state.pending.length ? 'warning' : running ? 'info' : 'default'"
                :text="
                  state.pending.length
                    ? `等待验证码 · ${state.pending.length}`
                    : running
                      ? `运行中 · ${activeJobCount}`
                      : '空闲'
                "
                data-testid="auto-login-status-tag"
              />
            </div>
            <p class="al-hero__subtitle">
              无痕批量登录与后台重授权，自动同步至 Codex 账号库
            </p>
          </div>

          <div class="al-hero__policy">
            <Status
              size="small"
              icon
              :type="state.settings.autoReauth ? 'success' : 'default'"
              :text="
                state.settings.autoReauth
                  ? `自动重授权 · 并发 ${state.settings.concurrency}`
                  : '自动重授权已关'
              "
            />
            <template v-if="saved.length">
              <span class="al-hero__sep" aria-hidden="true">·</span>
              <span class="al-hero__policy-meta">已存 {{ saved.length }} 组</span>
            </template>
            <Tooltip content="自动登录与重授权设置">
              <Button
                class="al-hero__btn al-hero__btn--ghost al-hero__btn--icon"
                size="small"
                variant="text"
                tone="neutral"
                icon="v-settings-2"
                aria-label="自动登录设置"
                @click="settingsDrawerVisible = true"
              />
            </Tooltip>
          </div>
        </div>

        <div class="al-hero__bar">
          <div class="al-hero__actions">
            <Button
              class="al-hero__btn al-hero__btn--primary"
              size="small"
              type="primary"
              icon-before="v-plus"
              data-testid="auto-login-open-batch-btn"
              @click="batchDrawerVisible = true"
            >
              批量自动登录
            </Button>
            <Button
              v-if="running"
              class="al-hero__btn al-hero__btn--danger-ghost"
              size="small"
              variant="text"
              type="danger"
              @click="handleCancelAll"
            >
              取消全部
            </Button>
          </div>

          <div class="al-hero__links">
            <Button
              class="al-hero__btn al-hero__btn--ghost"
              size="small"
              variant="text"
              tone="neutral"
              @click="goAccounts"
            >
              查看账号
              <template #icon-after><ArrowUpRight :size="13" /></template>
            </Button>
            <Button
              class="al-hero__btn al-hero__btn--ghost"
              size="small"
              variant="text"
              tone="neutral"
              icon-before="v-refresh-cw"
              :loading="autoLogin.loading"
              @click="handleRefresh"
            >
              刷新
            </Button>
          </div>
        </div>
      </div>
    </header>

    <div v-if="state.pending.length" class="al-pending-banner" role="alert">
      <div class="al-pending-banner__text">
        <Mail :size="16" aria-hidden="true" />
        <span>
          <strong>{{ state.pending.length }} 个账号等待邮箱验证码：</strong>
          {{ state.pending.map((item) => item.email).join("、") }}
        </span>
      </div>
      <Button size="small" type="primary" @click="codeDrawerVisible = true">补录验证码</Button>
    </div>

    <Alert v-if="pageError" type="error" closable @close="pageError = ''">{{ pageError }}</Alert>

    <Skeleton v-if="!autoLogin.loaded && autoLogin.loading" animation><SkeletonLine :rows="6" /></Skeleton>

    <template v-else>
      <Tabs :active-name="activeTab" :options="tabs" @update:active-name="handleTabChange" />

      <div v-if="activeTab === 'saved'" class="al-tab-panel">
        <div class="al-toolbar">
          <Select v-model:value="statusFilter" aria-label="密钥状态筛选" :options="statusOptions" />
          <Input v-model:value="search" placeholder="搜索已存邮箱或错误信息" clearable aria-label="搜索已存密钥串">
            <template #prefix><Search :size="14" /></template>
          </Input>
        </div>

        <Empty
          v-if="!filteredSaved.length"
          :description="saved.length ? '没有匹配的已存密钥串' : '尚未保存密钥账号串，点击“批量自动登录”添加并加密保存'"
          class="al-empty-card"
        />

        <ul v-else class="al-list" data-testid="auto-login-saved-list">
          <li
            v-for="{ row, status, menus } in filteredSaved"
            :key="row.email"
            class="al-row-card al-row-card--saved"
            :class="{
              'is-abnormal': row.errorCode === 'banned' || Boolean(row.lastError),
              'is-banned': row.errorCode === 'banned',
            }"
          >
            <div class="al-row-card__body">
              <div class="al-row-card__top">
                <strong :title="row.email">{{ row.email }}</strong>
                <DropdownMenu
                  class="al-row-card__actions"
                  :menus="menus"
                  @select="handleSavedAction(row, $event)"
                >
                  <template #label="{ isOpen }">
                    <MenuTriggerText :is-open="isOpen" text="更多操作" :aria-label="`更多操作，${row.email}`" />
                  </template>
                </DropdownMenu>
              </div>
              <div class="al-row-card__meta">
                <Tag size="small" :color="status.color" :icon="status.icon">{{ status.label }}</Tag>
                <Tag v-if="row.hasPickupUrl" size="small" color="cyan" icon="v-link">有接码网址</Tag>
                <Tag v-else size="small" color="orange" icon="v-link-off">无接码网址</Tag>
                <Tag v-if="row.failCount" size="small" color="red" icon="v-circle-exclamation-point">
                  连续失败：{{ row.failCount }} 次
                </Tag>
                <Tag v-if="row.nextAttemptAt" size="small" color="purple" icon="v-timer-reset">
                  下次自动重试：{{ formatTime(row.nextAttemptAt) }}
                </Tag>
                <time
                  v-if="row.lastLoginAt"
                  class="al-row-card__time"
                  :datetime="new Date(row.lastLoginAt).toISOString()"
                  title="最近成功登录"
                >{{ formatTime(row.lastLoginAt) }}</time>
                <span v-else class="al-row-card__time">尚未完成首次登录</span>
              </div>
              <TypographyParagraph
                v-if="row.lastError"
                :key="row.lastError"
                type="danger"
                class="al-row-card__error"
                :ellipsis="ERROR_ELLIPSIS"
              >
                {{ row.lastError }}
              </TypographyParagraph>
            </div>
          </li>
        </ul>
      </div>

      <div v-else class="al-tab-panel">
        <Empty
          v-if="!state.jobs.length"
          description="本次会话暂无登录任务，点击“批量自动登录”或在已存密钥串中触发"
          class="al-empty-card"
        />

        <ul v-else class="al-list" data-testid="auto-login-job-list">
          <li
            v-for="job in state.jobs"
            :key="job.id"
            class="al-row-card"
            :class="{ 'is-abnormal': job.status === 'failed' && job.errorCode !== 'cancelled' }"
          >
            <Tag size="small" :color="jobStatusMeta(job).color" class="al-job-status">
              <LoaderCircle v-if="job.status === 'running'" :size="12" class="al-spin" aria-hidden="true" />
              {{ jobStatusMeta(job).label }}
            </Tag>
            <div class="al-row-card__body">
              <div class="al-row-card__top">
                <strong>{{ job.email }}</strong>
                <Tag size="small" color="neutral">{{ job.reason === "reauth" ? "自动重授权" : "手动补号" }}</Tag>
                <small>{{ formatTime(job.finishedAt ?? job.startedAt ?? job.queuedAt) }}</small>
              </div>
              <TypographyParagraph
                v-if="job.status === 'failed'"
                :key="job.error || job.message || job.phase"
                type="danger"
                class="al-row-card__msg is-error"
                :ellipsis="ERROR_ELLIPSIS"
              >
                {{ job.error || job.message || job.phase }}
              </TypographyParagraph>
              <p v-else class="al-row-card__msg">
                {{ job.error || job.message || job.phase }}
              </p>
              <p v-if="job.status === 'failed' && job.diagnosticSummary" class="al-job-diag">
                <code>{{ job.diagnosticSummary }}</code>
              </p>
              <div v-if="job.account" class="al-job-account">
                <Tag
                  size="small"
                  :color="job.account.plan ? planNameBadgeColor(job.account.plan) : 'purple'"
                  data-testid="al-job-plan-badge"
                >
                  <template v-if="job.account.plan && !isApiKeyPlan(job.account.plan)" #icon><MemberIcon /></template>
                  {{ job.account.plan ? job.account.plan.toUpperCase().replace(/_/g, " ") : "已导入" }}
                </Tag>
                <span>5h 剩余 {{ formatPercent(job.account.hourlyRemaining) }}</span>
                <span>每周剩余 {{ formatPercent(job.account.weeklyRemaining) }}</span>
                <Tag v-if="job.account.joinedApiPool" size="small" color="green">已加入 API 池</Tag>
              </div>
              <div v-if="job.twofaReminder" class="al-job-reminder" role="status">
                <KeyRound :size="13" aria-hidden="true" />
                <span>首次登录成功，请在浏览器中核对账号后手动更换 2FA。</span>
                <Button size="small" variant="text" tone="brand" @click="openSecuritySettings">
                  打开安全设置
                  <template #icon-after><ArrowUpRight :size="13" /></template>
                </Button>
              </div>
            </div>
            <div class="al-row-card__actions">
              <Button
                v-if="job.status === 'pending'"
                size="small"
                type="primary"
                @click="codeDrawerVisible = true"
              >
                补录验证码
              </Button>
              <Button
                v-else-if="job.status === 'failed' && job.screenshotPath"
                size="small"
                variant="soft"
                tone="neutral"
                data-testid="auto-login-view-screenshot-btn"
                @click="openJobScreenshot(job)"
              >
                <template #icon-before><ImageIcon :size="13" /></template>
                查看截图
              </Button>
              <CheckCircle2 v-else-if="job.status === 'success'" :size="17" class="al-icon-ok" aria-hidden="true" />
              <AlertTriangle v-else-if="job.status === 'failed'" :size="17" class="al-icon-err" aria-hidden="true" />
            </div>
          </li>
        </ul>
      </div>
    </template>

    <AutoLoginBatchDrawer
      v-model:visible="batchDrawerVisible"
      :default-join-api-pool="state.settings.joinApiPool"
      @started="activeTab = 'queue'"
      @saved="handleBatchSaved"
    />
    <AutoLoginSettingsDrawer v-model:visible="settingsDrawerVisible" />
    <AutoLoginCodeDrawer v-model:visible="codeDrawerVisible" />
    <AutoLoginScreenshotDrawer
      v-model:visible="screenshotDrawerVisible"
      :payload="activeScreenshot"
    />
    <div v-if="twofaRunning" class="al-2fa-mask">
      <section class="al-2fa-panel" aria-live="polite">
        <header class="al-2fa-panel__head">
          <LoaderCircle :size="18" class="al-spin" aria-hidden="true" />
          <strong>正在更换 ChatGPT 2FA</strong>
          <span>{{ twofaEmail }}</span>
        </header>
        <ol class="al-2fa-panel__logs">
          <li v-for="(log, index) in twofaLogs" :key="`${log.at}-${index}`">
            <time>{{ formatTime(log.at) }}</time>
            <b>{{ log.phase }}</b>
            <span>{{ log.message }}</span>
          </li>
        </ol>
        <p class="al-2fa-panel__hint">
          请勿关闭自动打开的无痕窗口。完成后新密钥会自动加密回存，下次登录自动使用新密钥。
        </p>
      </section>
    </div>
  </section>
</template>
