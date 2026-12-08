<script setup lang="ts">
import { VuiButton as Button, VuiStatus as Status, VuiSwitch as Switch, VuiTabs, VuiTooltip as Tooltip } from "vueui";
import { Alert, Doption, Dropdown, Message, Skeleton, SkeletonLine } from "../shared/account-controls";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Check, Copy, LogIn, Power, WandSparkles } from "@lucide/vue";
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import doubaoGlyph from "../../../assets/sidebar/doubao.svg?url";
import { useDoubaoMediaStore, type DoubaoMediaTab } from "../../stores/doubaoMedia";
import type { StudioPrefill } from "../../types/doubaoMedia";
import DoubaoMediaOverviewTab from "./DoubaoMediaOverviewTab.vue";
import DoubaoMediaAccountsTab from "./DoubaoMediaAccountsTab.vue";
import DoubaoMediaKeysTab from "./DoubaoMediaKeysTab.vue";
import DoubaoMediaSessionsTab from "./DoubaoMediaSessionsTab.vue";
import DoubaoMediaLogsTab from "./DoubaoMediaLogsTab.vue";
import DoubaoMediaMcpTab from "./DoubaoMediaMcpTab.vue";
import DoubaoMediaStudioDrawer from "./DoubaoMediaStudioDrawer.vue";
import DoubaoMediaConfigModal from "./DoubaoMediaConfigModal.vue";
import DoubaoMediaConnectModal from "./DoubaoMediaConnectModal.vue";
import { extractErrorMessage, strategyLabel, workerStatusMeta } from "./format";
import "./doubao-media.less";

const store = useDoubaoMediaStore();

const busy = ref(false);
const copiedBaseUrl = ref(false);
const studioVisible = ref(false);
const studioPrefill = ref<StudioPrefill>({ mode: "image" });
const configModalVisible = ref(false);
const connectModalVisible = ref(false);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

const state = computed(() => store.state);
const workerMeta = computed(() => workerStatusMeta(state.value?.worker));
const accountPool = computed(() => state.value?.accountPool ?? null);
const verifyAccounts = computed(() =>
  (accountPool.value?.accounts ?? []).filter((a) => a.enabled && (a.hasVerification || a.status === "needs_verify")),
);
const loggingInAccounts = computed(() =>
  (accountPool.value?.accounts ?? []).filter((a) => a.mode === "logging_in"),
);
const visibleOnlyAccounts = computed(() =>
  (accountPool.value?.accounts ?? []).filter((a) => a.mode === "visible"),
);
const anyRunning = computed(() => Boolean(state.value?.gateway.running || state.value?.worker.running));
const allReady = computed(() => Boolean(state.value?.gateway.running && state.value?.gateway.imageReady));

const tabs = computed(() => [
  { value: "overview", label: "服务概览" },
  {
    value: "accounts",
    label: "账号池",
    ...(accountPool.value?.summary.total ? { count: accountPool.value.summary.total } : {}),
  },
  {
    value: "keys",
    label: "方舟密钥池",
    ...(state.value?.arkPool.summary.total ? { count: state.value.arkPool.summary.total } : {}),
  },
  { value: "sessions", label: "会话与预设" },
  { value: "logs", label: "运行日志" },
  { value: "mcp", label: "MCP 教程" },
]);

function handleTabChange(next: string): void {
  const valid: DoubaoMediaTab[] = ["overview", "accounts", "keys", "sessions", "logs", "mcp"];
  store.activeTab = valid.includes(next as DoubaoMediaTab) ? (next as DoubaoMediaTab) : "overview";
}

function openMcpTab(): void {
  connectModalVisible.value = false;
  store.activeTab = "mcp";
}

function openStudio(prefill: StudioPrefill = { mode: "image" }): void {
  studioPrefill.value = { ...prefill };
  studioVisible.value = true;
}

async function copyBaseUrl(): Promise<void> {
  const url = state.value?.gateway.baseUrl;
  if (!url) return;
  try {
    await navigator.clipboard.writeText(url);
    copiedBaseUrl.value = true;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copiedBaseUrl.value = false;
      copiedTimer = null;
    }, 1600);
    Message.success("网关地址已复制");
  } catch {
    Message.error("复制失败");
  }
}

async function runAction(fn: () => Promise<unknown>, okText?: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await fn();
    if (okText) Message.success(okText);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleToggleAll(): Promise<void> {
  if (anyRunning.value) {
    await runAction(() => store.stopAll(), "已停止本地网关与隔离豆包工位");
  } else {
    await runAction(() => store.startAll(), "已以纯后台静默模式启动豆包工位与本地网关");
  }
}

async function handleLoginWorker(): Promise<void> {
  await runAction(
    () => store.loginWorker(),
    "已弹出独立隔离登录窗口，请扫码或手机号登录；完成后将自动切回后台静默运行",
  );
}

async function handleToggleAutostart(next: boolean): Promise<void> {
  await runAction(
    () => store.setAutostart(next),
    next ? "已开启 macOS 开机自启（LaunchAgent）" : "已关闭 macOS 开机自启",
  );
}

async function handleIsolationCheck(): Promise<void> {
  await runAction(async () => {
    const report = await store.checkIsolation();
    Message.success(report.summary);
  });
}

async function handleHealthCheck(): Promise<void> {
  await runAction(async () => {
    const res = await store.runHealthCheck();
    const ready = Boolean(res?.imageReady);
    Message.info(ready ? "全通道健康自检通过：生图与音频网关均就绪" : "健康自检完成：请检查工位登录态或方舟密钥");
  });
}

function handleMoreMenu(action: string): void {
  if (action === "studio") openStudio({ mode: "image" });
  else if (action === "login") void handleLoginWorker();
  else if (action === "show-worker") void runAction(() => store.showWorker(), "已在前台打开隔离豆包窗口（签到或切换账号后可重启切回静默）");
  else if (action === "restart-worker") void runAction(() => store.restartWorker(), "隔离豆包工位已重启（无头静默模式）");
  else if (action === "stop-worker") void runAction(() => store.stopWorker(), "已仅停止隔离豆包工位（未影响个人豆包）");
  else if (action === "restart-gateway") void runAction(() => store.restartGateway(), "本地媒体网关已重启");
  else if (action === "stop-gateway") void runAction(() => store.stopGateway(), "已停止本地媒体网关");
  else if (action === "config") configModalVisible.value = true;
  else if (action === "connect") connectModalVisible.value = true;
  else if (action === "isolation") void handleIsolationCheck();
  else if (action === "health") void handleHealthCheck();
  else if (action === "open-dashboard") void store.openTarget("dashboard").catch((e) => Message.error(extractErrorMessage(e)));
  else if (action === "open-data") void store.openTarget("data").catch((e) => Message.error(extractErrorMessage(e)));
  else if (action === "refresh") void store.reload();
}

let unlisten: UnlistenFn | null = null;
let timer: ReturnType<typeof setInterval> | null = null;
let disposed = false;

onMounted(async () => {
  await store.reload();
  if (disposed) return;
  void store.loadPresets();
  try {
    const off = await listen("doubao-media://updated", () => {
      if (!disposed) void store.reload(true);
    });
    if (disposed) {
      off();
      return;
    }
    unlisten = off;
  } catch {
    // 非桌面预览环境静默跳过
  }
  if (disposed) return;
  timer = setInterval(() => {
    if (!disposed && !busy.value) {
      void store.reload(true);
    }
  }, 5000);
});

onBeforeUnmount(() => {
  disposed = true;
  unlisten?.();
  unlisten = null;
  if (timer) {
    clearInterval(timer);
    timer = null;
  }
  if (copiedTimer) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
});
</script>

<template>
  <section class="dm-view" aria-label="豆包媒体网关" data-testid="doubao-media-view">
    <!-- 顶部主控 Hero：克制精简、零重复按钮 -->
    <header class="dm-hero" :class="{ 'is-running': allReady }">
      <div class="dm-hero__backdrop" aria-hidden="true">
        <div class="dm-hero__art" />
        <svg class="dm-hero__fx" viewBox="0 0 960 220" preserveAspectRatio="xMaxYMid slice">
          <defs>
            <pattern id="dm-hero-dots" width="18" height="18" patternUnits="userSpaceOnUse">
              <circle cx="2" cy="2" r="0.9" fill="currentColor" />
            </pattern>
            <radialGradient id="dm-hero-dot-fade" cx="78%" cy="46%" r="44%">
              <stop offset="0%" stop-color="#ffffff" stop-opacity="0.85" />
              <stop offset="62%" stop-color="#ffffff" stop-opacity="0.28" />
              <stop offset="100%" stop-color="#ffffff" stop-opacity="0" />
            </radialGradient>
            <mask id="dm-hero-dot-mask">
              <rect width="960" height="220" fill="url(#dm-hero-dot-fade)" />
            </mask>
            <linearGradient id="dm-hero-flow-a" x1="36%" y1="100%" x2="100%" y2="0%">
              <stop offset="0%" stop-color="var(--dm-flow-a)" stop-opacity="0" />
              <stop offset="46%" stop-color="var(--dm-flow-a)" stop-opacity="0.85" />
              <stop offset="100%" stop-color="var(--dm-flow-b)" stop-opacity="0" />
            </linearGradient>
            <linearGradient id="dm-hero-flow-b" x1="48%" y1="100%" x2="100%" y2="18%">
              <stop offset="0%" stop-color="var(--dm-flow-b)" stop-opacity="0" />
              <stop offset="52%" stop-color="var(--dm-flow-b)" stop-opacity="0.72" />
              <stop offset="100%" stop-color="var(--dm-flow-a)" stop-opacity="0" />
            </linearGradient>
          </defs>
          <rect class="dm-hero__dots" width="960" height="220" fill="url(#dm-hero-dots)" mask="url(#dm-hero-dot-mask)" />
          <path
            class="dm-hero__stream"
            d="M 380 228 C 510 156, 610 124, 725 82 C 818 48, 892 22, 976 -12"
            fill="none"
            stroke="url(#dm-hero-flow-a)"
            stroke-width="1.4"
            stroke-linecap="round"
          />
          <path
            class="dm-hero__stream dm-hero__stream--secondary"
            d="M 488 232 C 600 184, 706 154, 810 112 C 882 82, 932 54, 984 20"
            fill="none"
            stroke="url(#dm-hero-flow-b)"
            stroke-width="1.15"
            stroke-linecap="round"
          />
        </svg>
        <div class="dm-hero__scrim" />
      </div>

      <div class="dm-hero__content">
        <div class="dm-hero__top">
          <div class="dm-hero__identity">
            <div class="dm-hero__title-row">
              <span
                class="dm-hero__mark"
                :class="{ 'is-running': allReady }"
                :style="{ '--dm-hero-glyph': `url(${JSON.stringify(doubaoGlyph)})` }"
                aria-hidden="true"
              />
              <h1>豆包媒体网关</h1>
              <Status
                size="small"
                icon
                :type="state?.gateway.running ? 'success' : 'default'"
                :text="state?.gateway.running ? '网关运行中' : '网关已停止'"
              />
              <Status
                size="small"
                icon
                :type="workerMeta.type"
                :text="workerMeta.text"
              />
            </div>
            <p v-if="state" class="dm-hero__subtitle">
              <template v-if="accountPool">
                <span class="dm-hero__meta">
                  豆包 <strong>{{ accountPool.summary.healthy }}/{{ accountPool.summary.total }}</strong>（{{ strategyLabel(accountPool.strategy) }}）
                </span>
                <span class="dm-hero__sep">·</span>
              </template>
              <span class="dm-hero__meta">方舟 <strong>{{ state.arkPool.summary.healthy }}/{{ state.arkPool.summary.total }}</strong></span>
              <span class="dm-hero__sep">·</span>
              <span class="dm-hero__meta">排队 <strong>{{ state.gateway.doubaoPending }}</strong></span>
            </p>
          </div>

          <div class="dm-hero__endpoint">
            <span class="dm-hero__bar-label">本地网关</span>
            <button
              v-if="state?.gateway.baseUrl"
              type="button"
              class="dm-endpoint-chip"
              :class="{ 'is-copied': copiedBaseUrl }"
              title="点击复制本地媒体网关地址"
              data-testid="dm-copy-endpoint"
              @click="copyBaseUrl"
            >
              <code>{{ state.gateway.baseUrl }}</code>
              <Check v-if="copiedBaseUrl" :size="13" class="dm-endpoint-chip__icon is-ok" />
              <Copy v-else :size="13" class="dm-endpoint-chip__icon" />
            </button>
            <span v-else class="dm-hint">—</span>
          </div>
        </div>

        <div class="dm-hero__bar">
          <div class="dm-hero__actions">
            <Button
              class="dm-hero__btn"
              :class="anyRunning ? 'dm-hero__btn--stop' : 'dm-hero__btn--start'"
              size="small"
              :type="anyRunning ? 'danger' : 'primary'"
              :loading="busy"
              :disabled="!state"
              data-testid="dm-toggle-all"
              @click="handleToggleAll"
            >
              {{ anyRunning ? "全部停止" : "一键启动" }}
            </Button>

            <Button
              v-if="workerMeta.needsLogin"
              class="dm-hero__btn dm-hero__btn--ghost dm-hero__btn--login"
              size="small"
              variant="text"
              tone="warning"
              :loading="busy"
              data-testid="dm-hero-login"
              @click="handleLoginWorker"
            >
              <template #icon-before><LogIn :size="13" /></template>
              扫码登录豆包
            </Button>

            <Button
              v-else
              class="dm-hero__btn dm-hero__btn--ghost"
              size="small"
              variant="text"
              tone="neutral"
              :disabled="busy || !state"
              data-testid="dm-open-studio"
              @click="openStudio({ mode: 'image' })"
            >
              <template #icon-before><WandSparkles :size="13" /></template>
              创作测试台
            </Button>

            <Dropdown @select="handleMoreMenu">
              <Button
                class="dm-hero__btn dm-hero__btn--ghost dm-hero__btn--icon"
                size="small"
                variant="text"
                tone="neutral"
                icon="v-ellipsis"
                aria-label="更多操作"
                data-testid="dm-more-menu"
              />
              <template #content>
                <Doption v-if="workerMeta.needsLogin" value="studio" label="打开创作测试台" icon="v-sparkles" />
                <Doption value="login" label="扫码登录 / 切换豆包账号" icon="v-shield-check" />
                <Doption value="show-worker" label="临时前台查看（签到 / 额度）" icon="v-eye" />
                <Doption value="restart-worker" label="重启无头豆包工位" icon="v-refresh-cw" />
                <Doption value="stop-worker" label="仅停止豆包工位" icon="v-rotate-ccw" />
                <Doption value="restart-gateway" label="启动 / 重启本地网关" icon="v-rocket" />
                <Doption value="stop-gateway" label="仅停止本地网关" icon="v-rotate-ccw" />
                <Doption value="config" label="端口与运行环境配置" icon="v-settings-2" />
                <Doption value="connect" label="MCP 与 API 接入指南" icon="v-file-code" />
                <Doption value="isolation" label="进程隔离自检" icon="v-list" />
                <Doption value="health" label="全通道健康自检" icon="v-clipboard-list" />
                <Doption value="open-dashboard" label="在浏览器打开状态页" icon="v-play" />
                <Doption value="open-data" label="在 Finder 打开数据目录" icon="v-sliders-horizontal" />
                <Doption value="refresh" label="刷新实时状态" icon="v-refresh-cw" />
              </template>
            </Dropdown>
          </div>

          <Tooltip content="通过 macOS LaunchAgent 在开机登录后自动纯后台拉起隔离工位与媒体网关">
            <div class="dm-hero__toggle">
              <Power :size="14" class="dm-hero__toggle-icon" />
              <span>开机自启</span>
              <Switch
                :checked="Boolean(state?.autostartEnabled)"
                :disabled="busy || !state"
                aria-label="豆包媒体网关开机自启开关"
                @change="handleToggleAutostart"
              />
            </div>
          </Tooltip>
        </div>
      </div>
    </header>

    <!-- 上下文提示条：仅在真正需要用户关注时出现 -->
    <Alert v-if="store.error" type="error" closable>{{ store.error }}</Alert>

    <Alert v-if="state && (!state.env.browserReady || !state.env.nodeReady)" type="warning">
      <div class="dm-alert-row">
        <span>
          运行环境待补齐：
          <template v-if="!state.env.nodeReady">未检测到 Node.js（需要 v22+）</template>
          <template v-if="!state.env.nodeReady && !state.env.browserReady">；</template>
          <template v-if="!state.env.browserReady">自定义外部浏览器路径无效，建议切回内置浏览器（WKWebView）</template>
        </span>
        <Button size="small" @click="configModalVisible = true">配置路径</Button>
      </div>
    </Alert>

    <Alert v-if="state && state.env.browserReady && state.env.browserIsEmbedded === false" type="info">
      <div class="dm-alert-row">
        <span>当前使用外部浏览器（{{ state.env.browserName }}），macOS 下后台无头运行可能占用该浏览器程序坞图标。</span>
        <Button
          size="small"
          :loading="busy"
          @click="runAction(() => store.updateConfig({ browserBin: '' }), '已切回内置浏览器（WKWebView · 零 Dock 占用）')"
        >
          切回内置浏览器
        </Button>
      </div>
    </Alert>

    <Alert v-if="state?.lastError" type="warning">
      <div class="dm-alert-row">
        <span>{{ state.lastError }}</span>
        <div class="dm-panel__actions">
          <Button size="small" :loading="busy" @click="runAction(() => store.killPort(), '已释放占用端口并重启网关')">
            释放占用端口
          </Button>
          <Button size="small" :loading="busy" @click="runAction(() => store.changeRandomPort(), '已切换至空闲端口')">
            切换随机端口
          </Button>
        </div>
      </div>
    </Alert>

    <Alert v-if="verifyAccounts.length > 0" type="warning">
      <div class="dm-alert-row">
        <span>
          账号
          <strong>{{ verifyAccounts.map((a) => `${a.label} (:${a.cdpPort})`).join("、") }}</strong>
          触发人机/安全验证，已自动暂停分配新任务（绑定会话仍锁定在原账号）。请打开前台窗口手动完成验证。
        </span>
        <div class="dm-panel__actions">
          <Button
            size="small"
            :loading="busy"
            @click="runAction(() => store.showWorker(verifyAccounts[0].id), `已在前台打开「${verifyAccounts[0].label}」窗口，请手动完成验证`)"
          >
            打开前台验证
          </Button>
          <Button
            size="small"
            :loading="busy"
            @click="runAction(() => store.resetDoubaoAccounts(verifyAccounts.length === 1 ? verifyAccounts[0].id : undefined), '已恢复账号可用状态')"
          >
            已过验证，恢复
          </Button>
        </div>
      </div>
    </Alert>

    <Alert
      v-if="state?.worker.cdpAlive && state.worker.loggedIn === false && state.worker.mode !== 'logging_in'"
      type="info"
    >
      隔离豆包工位已后台静默运行，点击上方「扫码登录豆包」完成一次登录后即可免费无水印生图（不影响日常浏览器与个人豆包）；如需多号轮询请切到「账号池」添加更多账号。
    </Alert>

    <Alert v-if="state?.worker.mode === 'logging_in'" type="info">
      <div class="dm-alert-row">
        <span>
          已打开{{ loggingInAccounts.length ? `「${loggingInAccounts.map((a) => a.label).join("、")}」` : "" }}{{ state.env.browserIsEmbedded ? "内置隔离登录窗口（WKWebView，零 Dock 占用）" : "独立隔离登录窗口" }}，请在该窗口中完成豆包登录；检测到登录成功后将自动{{ state.env.browserIsEmbedded ? "隐藏回后台静默运行（免重启）" : "关闭窗口并切回无头静默模式" }}。
        </span>
        <Button size="small" :loading="busy" @click="runAction(() => store.hideWorker(loggingInAccounts[0]?.id), '已切回后台静默模式')">
          手动切回静默
        </Button>
      </div>
    </Alert>

    <Alert v-else-if="visibleOnlyAccounts.length > 0" type="info">
      <div class="dm-alert-row">
        <span>
          账号「{{ visibleOnlyAccounts.map((a) => `${a.label} (:${a.cdpPort})`).join("、") }}」当前为前台可见窗口，完成签到或手动验证后可一键收起回后台静默运行。
        </span>
        <Button size="small" :loading="busy" @click="runAction(() => store.hideWorker(), '已收起全部前台窗口并切回后台静默模式')">
          切回后台静默
        </Button>
      </div>
    </Alert>

    <Skeleton v-if="!store.loaded && !store.error" animation>
      <SkeletonLine :rows="8" />
    </Skeleton>

    <VuiTabs
      v-else
      :active-name="store.activeTab"
      :options="tabs"
      @update:active-name="handleTabChange"
    >
      <template #content="{ value }">
        <DoubaoMediaOverviewTab
          v-if="value === 'overview'"
          :busy="busy"
          @open-config="configModalVisible = true"
          @open-connect="connectModalVisible = true"
          @open-studio="openStudio"
          @open-accounts="store.activeTab = 'accounts'"
          @login-worker="handleLoginWorker"
          @show-worker="runAction(() => store.showWorker(), '已在前台打开隔离豆包窗口')"
          @restart-worker="runAction(() => store.restartWorker(), '隔离豆包工位已重启')"
          @restart-gateway="runAction(() => store.restartGateway(), '本地媒体网关已重启')"
          @check-isolation="handleIsolationCheck"
        />
        <DoubaoMediaAccountsTab v-else-if="value === 'accounts'" />
        <DoubaoMediaKeysTab v-else-if="value === 'keys'" />
        <DoubaoMediaSessionsTab v-else-if="value === 'sessions'" @open-studio="openStudio" />
        <DoubaoMediaLogsTab v-else-if="value === 'logs'" />
        <DoubaoMediaMcpTab
          v-else
          :busy="busy"
          @start-all="runAction(() => store.startAll(), '已以纯后台静默模式启动豆包工位与本地网关')"
          @login-worker="handleLoginWorker"
          @open-config="configModalVisible = true"
          @open-studio="openStudio"
          @open-sessions="store.activeTab = 'sessions'"
        />
      </template>
    </VuiTabs>

    <!-- 弹窗与抽屉：按需呼出 -->
    <DoubaoMediaStudioDrawer v-model:visible="studioVisible" :prefill="studioPrefill" />
    <DoubaoMediaConfigModal v-model:visible="configModalVisible" />
    <DoubaoMediaConnectModal v-model:visible="connectModalVisible" @open-guide="openMcpTab" />
  </section>
</template>
