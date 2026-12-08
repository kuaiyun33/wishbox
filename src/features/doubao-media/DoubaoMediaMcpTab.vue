<script setup lang="ts">
import {
  VuiButton as Button,
  VuiInput as Input,
  VuiStatus as Status,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
} from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import {
  Activity,
  ArrowRight,
  AudioLines,
  BookOpen,
  Bot,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Circle,
  Code2,
  Copy,
  FileCode2,
  FolderOpen,
  HelpCircle,
  Image as ImageIcon,
  Layers,
  LogIn,
  Mic,
  Play,
  Plug,
  Search,
  Server,
  ShieldAlert,
  Sparkles,
  Terminal,
  Trash2,
  Video,
  WandSparkles,
  Wrench,
} from "@lucide/vue";
import { computed, onBeforeUnmount, ref } from "vue";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { McpClientStatus, StudioPrefill } from "../../types/doubaoMedia";
import { extractErrorMessage } from "./format";
import {
  AGENT_INSTALL_TARGETS,
  AGENT_RULES_SNIPPET,
  ENV_VARS_DOC,
  ERROR_CODES_DOC,
  HTTP_ROUTES_DOC,
  MCP_FAQ_DOC,
  MCP_SERVER_META,
  MCP_TOOLS_CATALOG,
  MCP_TUTORIALS,
  buildAgentAutoInstallPrompt,
  buildCliSnippet,
  buildCurlSnippet,
  buildMcpClientSnippet,
  buildMcpSmokeCommand,
  buildMcpSnippet,
  resolveClientGuide,
  type AgentInstallTarget,
  type McpRuntimePaths,
  type McpSnippetFormat,
  type McpToolCategory,
  type McpToolDoc,
} from "./mcpCatalog";

defineProps<{ busy: boolean }>();

const emit = defineEmits<{
  startAll: [];
  loginWorker: [];
  openConfig: [];
  openStudio: [prefill: StudioPrefill];
  openSessions: [];
}>();

const store = useDoubaoMediaStore();
const state = computed(() => store.state);

type McpSubTab = "setup" | "agent-prompt" | "tools" | "tutorials" | "reference";
const subTab = ref<McpSubTab>("setup");

/* ---------- 复制状态反馈 ---------- */
const copiedKey = ref<string | null>(null);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

async function copyText(text: string, label: string, key?: string): Promise<void> {
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    if (key) {
      copiedKey.value = key;
      if (copiedTimer) clearTimeout(copiedTimer);
      copiedTimer = setTimeout(() => {
        if (copiedKey.value === key) copiedKey.value = null;
        copiedTimer = null;
      }, 1600);
    }
    Message.success(`${label}已复制`);
  } catch {
    Message.error("复制失败");
  }
}

onBeforeUnmount(() => {
  if (copiedTimer) clearTimeout(copiedTimer);
});

/* ---------- 运行时路径与状态派生 ---------- */
const runtimePaths = computed<McpRuntimePaths>(() => ({
  nodeBin: state.value?.env.nodeBin,
  mcpScriptPath: state.value?.mcpScriptPath,
  cliScriptPath: state.value?.cliScriptPath,
  dataDir: state.value?.env.dataDir,
  baseUrl: state.value?.gateway.baseUrl,
  gatewayPort: state.value?.gateway.port,
  cdpPort: state.value?.worker.port,
}));

const mcpClients = computed(() => state.value?.mcpClients ?? []);
const installedCount = computed(() => mcpClients.value.filter((c) => c.installed).length);
const outdatedCount = computed(() => mcpClients.value.filter((c) => c.installed && !c.pointsToCurrent).length);
const serverReady = computed(() => Boolean(state.value?.env.nodeReady && state.value?.env.engineReady));
const workerReady = computed(() =>
  Boolean(state.value?.gateway.running && state.value?.worker.cdpAlive && state.value?.worker.loggedIn === true),
);
const workerNeedsLogin = computed(() =>
  Boolean(state.value?.worker.cdpAlive && state.value?.worker.loggedIn === false),
);

const clientStatusBadge = computed<{ type: "success" | "warning" | "default"; text: string }>(() => {
  if (outdatedCount.value > 0) return { type: "warning", text: `${outdatedCount.value} 待更新` };
  if (installedCount.value > 0) return { type: "success", text: "已接入" };
  return { type: "default", text: "未接入" };
});

/* ---------- 1. 快速接入：客户端操作与手动片段 ---------- */
const busyClientId = ref<string | null>(null);
const expandedClientId = ref<string | null>(null);
const snippetFormat = ref<McpSnippetFormat>("json");

const snippetTabs: ReadonlyArray<{ value: McpSnippetFormat; label: string; hint: string }> = [
  { value: "json", label: "通用 JSON", hint: "适用于 Antigravity、Claude Code、Claude Desktop、Cursor 等标准客户端" },
  { value: "toml", label: "Codex TOML", hint: "追加到 ~/.codex/config.toml（表头为 doubao_media）" },
  { value: "vscode", label: "VS Code JSON", hint: "写入用户级 mcp.json，根节点为 servers 且含 type: \"stdio\"" },
  { value: "claude-cli", label: "Claude CLI", hint: "在终端执行即可添加到用户级 Claude Code 配置" },
];

const activeSnippetMeta = computed(
  () => snippetTabs.find((t) => t.value === snippetFormat.value) ?? snippetTabs[0],
);
const activeManualSnippet = computed(() => buildMcpSnippet(snippetFormat.value, runtimePaths.value));

const verifyPromptShort =
  "请先调用 doubao_media_health 检查豆包媒体网关、隔离工位登录态和方舟密钥池状态，再调用 doubao_list_voices 返回内置角色数量。";

async function handleInstall(client: McpClientStatus): Promise<void> {
  busyClientId.value = client.id;
  try {
    await store.installMcp(client.id);
    Message.success(`已为 ${client.name} 安装豆包媒体 MCP（首次自动留存 .wishbox.backup 备份）`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busyClientId.value = null;
  }
}

async function handleUninstall(client: McpClientStatus): Promise<void> {
  busyClientId.value = client.id;
  try {
    await store.uninstallMcp(client.id);
    Message.success(`已从 ${client.name} 移除豆包媒体 MCP`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busyClientId.value = null;
  }
}

function toggleClientSnippet(id: string): void {
  expandedClientId.value = expandedClientId.value === id ? null : id;
}

async function copyClientInstallPrompt(client: McpClientStatus): Promise<void> {
  const validTargets = new Set<string>(AGENT_INSTALL_TARGETS.map((item) => item.id));
  const target = (validTargets.has(client.id) ? client.id : "auto") as AgentInstallTarget;
  const text = buildAgentAutoInstallPrompt(runtimePaths.value, {
    target,
    configPathOverride: client.configPath,
    includeUsageRules: includeUsageRules.value,
  });
  await copyText(text, `${client.name} 自动安装提示词`, `client-prompt-${client.id}`);
}

async function openTargetPath(kind: "data" | "reveal" | "dashboard", pathOverride?: string): Promise<void> {
  try {
    await store.openTarget(kind, pathOverride);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

/* ---------- 2. Agent 自动安装提示词 ---------- */
const agentTarget = ref<AgentInstallTarget>("auto");
const includeUsageRules = ref(false);

const activeAgentTargetMeta = computed(
  () => AGENT_INSTALL_TARGETS.find((item) => item.id === agentTarget.value) ?? AGENT_INSTALL_TARGETS[0],
);

const agentPromptCopyLabel = computed(() =>
  agentTarget.value === "auto"
    ? "通用 Agent 安装提示词"
    : `${activeAgentTargetMeta.value.label} 自动安装提示词`,
);

const snippetLangLabel = computed(() => {
  if (snippetFormat.value === "toml") return "TOML";
  if (snippetFormat.value === "claude-cli") return "BASH";
  return "JSON";
});

const matchedClientConfigPath = computed(() => {
  if (agentTarget.value === "auto") return undefined;
  return mcpClients.value.find((c) => c.id === agentTarget.value)?.configPath;
});

const agentInstallPrompt = computed(() =>
  buildAgentAutoInstallPrompt(runtimePaths.value, {
    target: agentTarget.value,
    configPathOverride: matchedClientConfigPath.value,
    includeUsageRules: includeUsageRules.value,
  }),
);

const postInstallVerifyPrompt = computed(() => {
  return [
    "请帮我验证刚刚接入的豆包媒体 MCP（doubao-media）是否全链路可用（全程零扣费）：",
    "1. 调用 `doubao_media_health` 检查网关模式、隔离工位登录态（`imageReady`）与方舟密钥池健康数。",
    "2. 若网关或工位未启动，调用 `doubao_service_control`（`action: \"start-all\"`）在后台静默拉起。",
    "3. 调用 `doubao_list_voices` 确认能读取 14 套内置中文角色声优预设。",
    "4. 调用 `doubao_generate_sfx`（`provider: \"local-sfx\"`, `preset: \"ui_click\"`, `output_format: \"wav\"`, `output_path: \"/tmp/doubao_mcp_smoke.wav\"`）测试离线音效合成。",
    "5. 汇总检查结果，并在最后删除 `/tmp/doubao_mcp_smoke.wav` 临时文件。",
  ].join("\n");
});

function jumpToAgentPrompt(target: AgentInstallTarget = "auto"): void {
  agentTarget.value = target;
  subTab.value = "agent-prompt";
}

/* ---------- 3. 10 个标准 MCP 工具清单 ---------- */
type ToolFilter = "all" | McpToolCategory;
const toolCategory = ref<ToolFilter>("all");
const toolQuery = ref("");
const activeTool = ref<McpToolDoc | null>(null);
const toolDrawerOpen = ref(false);

const toolCounts = computed(() => {
  const counts: Record<ToolFilter, number> = {
    all: MCP_TOOLS_CATALOG.length,
    image: 0,
    video: 0,
    audio: 0,
    voice: 0,
    ops: 0,
  };
  for (const t of MCP_TOOLS_CATALOG) counts[t.category] += 1;
  return counts;
});

const filteredTools = computed(() => {
  const q = toolQuery.value.trim().toLowerCase();
  return MCP_TOOLS_CATALOG.filter((tool) => {
    if (toolCategory.value !== "all" && tool.category !== toolCategory.value) return false;
    if (!q) return true;
    return (
      tool.name.toLowerCase().includes(q) ||
      tool.title.toLowerCase().includes(q) ||
      tool.summary.toLowerCase().includes(q) ||
      tool.channelLabel.toLowerCase().includes(q) ||
      tool.params.some((p) => p.name.toLowerCase().includes(q) || p.description.toLowerCase().includes(q))
    );
  });
});

function openToolDetail(tool: McpToolDoc): void {
  activeTool.value = tool;
  toolDrawerOpen.value = true;
}

function toolIcon(category: McpToolCategory) {
  if (category === "image") return ImageIcon;
  if (category === "video") return Video;
  if (category === "audio") return AudioLines;
  if (category === "voice") return Mic;
  return Wrench;
}

/* ---------- 4. 实战教程 ---------- */
const expandedTutorialId = ref<string | null>(null);

function toggleTutorialJson(id: string): void {
  expandedTutorialId.value = expandedTutorialId.value === id ? null : id;
}

/* ---------- 5. HTTP API / CLI / 冒烟测试 ---------- */
const curlSnippet = computed(() => buildCurlSnippet(runtimePaths.value));
const cliSnippet = computed(() => buildCliSnippet(runtimePaths.value));
const smokeCommand = computed(() => buildMcpSmokeCommand(runtimePaths.value));
</script>

<template>
  <div v-if="state" class="dm-stack" data-testid="dm-mcp-tab">
    <!-- 顶部 4 列 MCP 概览指标卡 -->
    <section class="dm-kpi-strip">
      <div class="dm-kpi-card">
        <div class="dm-kpi-card__head">
          <span class="dm-kpi-card__label">
            <Terminal :size="13" class="dm-kpi-card__icon" />
            服务协议
          </span>
          <Status
            class="dm-kpi-card__status"
            size="small"
            icon
            :type="serverReady ? 'success' : 'warning'"
            :text="serverReady ? '就绪' : '待配置'"
          />
        </div>
        <div class="dm-kpi-card__metric">
          <strong class="dm-kpi-card__value">
            Stdio<em>v{{ MCP_SERVER_META.version }}</em>
          </strong>
          <span class="dm-kpi-card__port">{{ MCP_SERVER_META.defaultProtocolVersion }}</span>
        </div>
        <span class="dm-kpi-card__sub">
          {{ MCP_SERVER_META.protocol }} · 仅 stderr 日志
        </span>
      </div>

      <div class="dm-kpi-card">
        <div class="dm-kpi-card__head">
          <span class="dm-kpi-card__label">
            <Plug :size="13" class="dm-kpi-card__icon" />
            已接入客户端
          </span>
          <Status
            class="dm-kpi-card__status"
            size="small"
            icon
            :type="clientStatusBadge.type"
            :text="clientStatusBadge.text"
          />
        </div>
        <div class="dm-kpi-card__metric">
          <strong class="dm-kpi-card__value">
            {{ installedCount }}<em>/ {{ mcpClients.length }} 已配置</em>
          </strong>
        </div>
        <span class="dm-kpi-card__sub" :title="`首次写入自动留存 ${MCP_SERVER_META.backupSuffix}`">
          首次写入自动留存备份
        </span>
      </div>

      <div class="dm-kpi-card">
        <div class="dm-kpi-card__head">
          <span class="dm-kpi-card__label">
            <Layers :size="13" class="dm-kpi-card__icon" />
            标准工具
          </span>
          <Status class="dm-kpi-card__status" size="small" icon type="info" text="零依赖" />
        </div>
        <div class="dm-kpi-card__metric">
          <strong class="dm-kpi-card__value">
            {{ MCP_TOOLS_CATALOG.length }}<em>个 Tools</em>
          </strong>
        </div>
        <span class="dm-kpi-card__sub">
          生图 {{ toolCounts.image }} · 音频 {{ toolCounts.audio }} · 语音 {{ toolCounts.voice }} · 运维 {{ toolCounts.ops }}
        </span>
      </div>

      <div class="dm-kpi-card">
        <div class="dm-kpi-card__head">
          <span class="dm-kpi-card__label">
            <Activity :size="13" class="dm-kpi-card__icon" />
            调用通道
          </span>
          <Status
            class="dm-kpi-card__status"
            size="small"
            icon
            :type="state.gateway.running ? 'success' : 'info'"
            :text="state.gateway.running ? '网关排队' : '离线直连'"
          />
        </div>
        <div class="dm-kpi-card__metric">
          <strong class="dm-kpi-card__value">
            {{ state.gateway.running ? "Gateway" : "Direct" }}
          </strong>
          <span class="dm-kpi-card__port">:{{ state.gateway.port }}</span>
        </div>
        <span class="dm-kpi-card__sub">
          优先网关，离线自动直连
        </span>
      </div>
    </section>

    <!-- 主内容分段切换面板 -->
    <section class="dm-panel">
      <div class="dm-toolbar dm-mcp-top-bar">
        <div class="dm-seg dm-seg--wrap" role="tablist" aria-label="豆包 MCP 教程导航">
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': subTab === 'setup' }"
            data-testid="dm-mcp-seg-setup"
            @click="subTab = 'setup'"
          >
            快速接入<span class="dm-seg__count">{{ installedCount }}/{{ mcpClients.length }}</span>
          </button>
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': subTab === 'agent-prompt' }"
            data-testid="dm-mcp-seg-prompt"
            @click="subTab = 'agent-prompt'"
          >
            <Bot :size="12" />
            Agent 提示词
          </button>
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': subTab === 'tools' }"
            data-testid="dm-mcp-seg-tools"
            @click="subTab = 'tools'"
          >
            工具清单<span class="dm-seg__count">{{ MCP_TOOLS_CATALOG.length }}</span>
          </button>
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': subTab === 'tutorials' }"
            data-testid="dm-mcp-seg-tutorials"
            @click="subTab = 'tutorials'"
          >
            实战教程<span class="dm-seg__count">{{ MCP_TUTORIALS.length }}</span>
          </button>
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': subTab === 'reference' }"
            data-testid="dm-mcp-seg-reference"
            @click="subTab = 'reference'"
          >
            API 与排障
          </button>
        </div>
      </div>

      <!-- ==================== 1. 快速接入 ==================== -->
      <template v-if="subTab === 'setup'">
        <!-- 3 步实时上手流程 -->
        <div class="dm-guide-steps">
          <div class="dm-guide-step" :class="{ 'is-done': workerReady }">
            <div class="dm-guide-step__head">
              <span class="dm-guide-step__num">
                <CheckCircle2 v-if="workerReady" :size="15" />
                <Circle v-else :size="15" />
                步骤 1
              </span>
              <span class="dm-meta-chip" :class="workerReady ? 'is-green' : workerNeedsLogin ? 'is-amber' : ''">
                {{ workerReady ? "已就绪" : workerNeedsLogin ? "待登录" : "待启动" }}
              </span>
            </div>
            <strong>启动服务并登录豆包</strong>
            <p>隔离无头 Chrome 独立运行，不影响个人浏览器与豆包 App；扫码登录一次即可免费生图。</p>
            <div class="dm-guide-step__foot">
              <Button
                v-if="workerNeedsLogin"
                size="small"
                variant="soft"
                tone="warning"
                :disabled="busy"
                @click="emit('loginWorker')"
              >
                <template #icon-before><LogIn :size="12" /></template>
                扫码登录
              </Button>
              <Button
                v-else-if="!state.gateway.running || !state.worker.cdpAlive"
                size="small"
                variant="soft"
                tone="brand"
                :disabled="busy"
                @click="emit('startAll')"
              >
                <template #icon-before><Play :size="12" /></template>
                一键启动
              </Button>
              <span v-else class="dm-hint">生图与音频网关均在线</span>
            </div>
          </div>

          <div class="dm-guide-step" :class="{ 'is-done': installedCount > 0 && outdatedCount === 0 }">
            <div class="dm-guide-step__head">
              <span class="dm-guide-step__num">
                <CheckCircle2 v-if="installedCount > 0 && outdatedCount === 0" :size="15" />
                <Circle v-else :size="15" />
                步骤 2
              </span>
              <span
                class="dm-meta-chip"
                :class="outdatedCount > 0 ? 'is-amber' : installedCount > 0 ? 'is-green' : 'is-blue'"
              >
                {{ outdatedCount > 0 ? `${outdatedCount} 旧路径` : installedCount > 0 ? `已接 ${installedCount} 个` : "二选一" }}
              </span>
            </div>
            <strong>一键写入或让 Agent 自动装</strong>
            <p>下方点「一键安装」自动备份原配置；或复制自包含安装提示词，发给任意 AI Agent 自行配置。</p>
            <div class="dm-guide-step__foot">
              <Button size="small" variant="soft" tone="neutral" @click="jumpToAgentPrompt('auto')">
                <template #icon-before><Bot :size="12" /></template>
                复制 Agent 提示词
              </Button>
            </div>
          </div>

          <div class="dm-guide-step">
            <div class="dm-guide-step__head">
              <span class="dm-guide-step__num">
                <Sparkles :size="14" />
                步骤 3
              </span>
              <span class="dm-meta-chip is-teal">零扣费验证</span>
            </div>
            <strong>重启客户端并自检工具</strong>
            <p>重载 MCP 列表或重启 AI 客户端后，发送一句自检话术即可确认全部 10 个工具已生效。</p>
            <div class="dm-guide-step__foot">
              <Button
                size="small"
                variant="soft"
                tone="neutral"
                @click="copyText(verifyPromptShort, '自检验证话术', 'verify-short')"
              >
                <template #icon-before>
                  <Check v-if="copiedKey === 'verify-short'" :size="12" />
                  <Copy v-else :size="12" />
                </template>
                {{ copiedKey === "verify-short" ? "已复制" : "复制验证话术" }}
              </Button>
            </div>
          </div>
        </div>

        <!-- 6 大主流 AI 客户端一键管理 -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><Plug :size="14" /> 支持一键接入的 AI 客户端</h3>
            <span class="dm-hint">修改前自动创建 <code>.wishbox.backup</code> 首次备份，绝不改动其他 MCP 条目</span>
          </div>

          <div class="dm-mcp-list">
            <div v-for="c in mcpClients" :key="c.id" class="dm-mcp-card">
              <div class="dm-mcp-card__main">
                <div class="dm-mcp-row__info">
                  <div class="dm-mcp-row__title">
                    <span>{{ c.name }}</span>
                    <Tag
                      size="small"
                      :color="c.installed ? (c.pointsToCurrent ? 'green' : 'orange') : 'neutral'"
                    >
                      {{ c.installed ? (c.pointsToCurrent ? "已接入" : "旧路径，可更新") : "未接入" }}
                    </Tag>
                    <Tag v-if="c.hasBackup" size="small" color="blue">已备份</Tag>
                    <span class="dm-meta-chip">{{ resolveClientGuide(c.id).formatLabel }}</span>
                    <span class="dm-meta-chip dm-mono dm-hide-narrow">{{ c.serverName }}</span>
                  </div>

                  <div class="dm-mcp-card__meta">
                    <Tooltip :content="`点击复制路径：${c.configPath}`">
                      <button
                        type="button"
                        class="dm-id-chip"
                        @click="copyText(c.configPath, `${c.name} 配置路径`, `path-${c.id}`)"
                      >
                        <code>{{ c.configPath }}</code>
                        <Copy :size="10" />
                      </button>
                    </Tooltip>
                    <span class="dm-table-foot__sep dm-hide-narrow">·</span>
                    <span class="dm-hint dm-hide-narrow">{{ resolveClientGuide(c.id).reloadHint }}</span>
                  </div>
                </div>

                <div class="dm-panel__actions dm-mcp-card__actions">
                  <Tooltip content="复制发给 Agent 的专属自动安装提示词">
                    <Button
                      size="small"
                      variant="text"
                      tone="neutral"
                      @click="copyClientInstallPrompt(c)"
                    >
                      <template #icon-before>
                        <Check v-if="copiedKey === `client-prompt-${c.id}`" :size="12" />
                        <Bot v-else :size="12" />
                      </template>
                      <span class="dm-hide-narrow">提示词</span>
                    </Button>
                  </Tooltip>
                  <Tooltip content="展开该客户端对应的配置片段">
                    <Button
                      size="small"
                      variant="text"
                      tone="neutral"
                      @click="toggleClientSnippet(c.id)"
                    >
                      <template #icon-before><Code2 :size="12" /></template>
                      <span class="dm-hide-narrow">配置</span>
                    </Button>
                  </Tooltip>
                  <Tooltip v-if="c.configExists" content="在 Finder 中显示配置文件">
                    <Button
                      size="small"
                      variant="text"
                      tone="neutral"
                      aria-label="在 Finder 中显示配置文件"
                      @click="openTargetPath('reveal', c.configPath)"
                    >
                      <FolderOpen :size="13" />
                    </Button>
                  </Tooltip>
                  <Button
                    size="small"
                    :type="c.installed && c.pointsToCurrent ? 'normal' : 'primary'"
                    :variant="c.installed && c.pointsToCurrent ? 'soft' : 'solid'"
                    :loading="busyClientId === c.id"
                    :disabled="busyClientId !== null && busyClientId !== c.id"
                    @click="handleInstall(c)"
                  >
                    <template #icon-before><Plug :size="12" /></template>
                    {{ c.installed ? (c.pointsToCurrent ? "重新写入" : "更新路径") : "一键安装" }}
                  </Button>
                  <Tooltip v-if="c.installed" content="移除该客户端中的豆包 MCP 条目">
                    <Button
                      size="small"
                      variant="text"
                      tone="error"
                      :loading="busyClientId === c.id"
                      aria-label="移除 MCP 配置"
                      @click="handleUninstall(c)"
                    >
                      <Trash2 :size="13" />
                    </Button>
                  </Tooltip>
                </div>
              </div>

              <div v-if="expandedClientId === c.id" class="dm-mcp-card__expand">
                <span class="dm-hint">
                  {{ resolveClientGuide(c.id).note }} {{ resolveClientGuide(c.id).reloadHint }}。
                </span>
                <div class="dm-code-wrap">
                  <div class="dm-code-wrap__bar">
                    <span class="dm-code-wrap__lang">{{ resolveClientGuide(c.id).format === "toml" ? "TOML" : "JSON" }}</span>
                    <button
                      type="button"
                      class="dm-code-copy"
                      :class="{ 'is-copied': copiedKey === `cfg-${c.id}` }"
                      @click="
                        copyText(
                          buildMcpClientSnippet(c.id, c.serverName, runtimePaths),
                          `${c.name} 配置片段`,
                          `cfg-${c.id}`,
                        )
                      "
                    >
                      <Check v-if="copiedKey === `cfg-${c.id}`" :size="12" />
                      <Copy v-else :size="12" />
                      <span>{{ copiedKey === `cfg-${c.id}` ? "已复制" : "复制" }}</span>
                    </button>
                  </div>
                  <pre class="dm-code-block">{{ buildMcpClientSnippet(c.id, c.serverName, runtimePaths) }}</pre>
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- 手动配置片段生成器 -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><FileCode2 :size="14" /> 手动配置片段（已填入本机真实路径）</h3>
          </div>

          <div class="dm-toolbar">
            <div class="dm-pill-bar" role="tablist" aria-label="配置格式">
              <button
                v-for="item in snippetTabs"
                :key="item.value"
                type="button"
                class="dm-pill"
                :class="{ 'is-active': snippetFormat === item.value }"
                @click="snippetFormat = item.value"
              >
                {{ item.label }}
              </button>
            </div>
            <span class="dm-hint">{{ activeSnippetMeta.hint }}</span>
          </div>

          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">{{ snippetLangLabel }}</span>
              <button
                type="button"
                class="dm-code-copy"
                :class="{ 'is-copied': copiedKey === `manual-${snippetFormat}` }"
                @click="copyText(activeManualSnippet, activeSnippetMeta.label, `manual-${snippetFormat}`)"
              >
                <Check v-if="copiedKey === `manual-${snippetFormat}`" :size="12" />
                <Copy v-else :size="12" />
                <span>{{ copiedKey === `manual-${snippetFormat}` ? "已复制" : "复制" }}</span>
              </button>
            </div>
            <pre class="dm-code-block">{{ activeManualSnippet }}</pre>
          </div>
        </div>

        <!-- 本机 MCP 运行参数明细 -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><Server :size="14" /> 本机 MCP 运行参数明细</h3>
            <Button size="small" variant="text" tone="neutral" @click="emit('openConfig')">
              修改端口 / 路径
            </Button>
          </div>

          <div class="dm-kv-list dm-kv-list--boxed">
            <div class="dm-kv-row">
              <span class="dm-kv-row__label">服务标识 / 版本</span>
              <span class="dm-kv-row__val dm-mono">
                {{ MCP_SERVER_META.name }} · v{{ MCP_SERVER_META.version }}
              </span>
            </div>
            <div class="dm-kv-row">
              <span class="dm-kv-row__label">传输与协议</span>
              <span class="dm-kv-row__val">
                {{ MCP_SERVER_META.transport }}（{{ MCP_SERVER_META.protocol }} · {{ MCP_SERVER_META.defaultProtocolVersion }}，日志仅走 stderr）
              </span>
            </div>
            <div class="dm-kv-row">
              <span class="dm-kv-row__label">Node.js 运行时</span>
              <span class="dm-kv-row__val">
                <button
                  type="button"
                  class="dm-inline-copy dm-ellipsis"
                  :title="state.env.nodeBin"
                  @click="copyText(state.env.nodeBin, 'Node 路径')"
                >
                  <span class="dm-ellipsis">{{ state.env.nodeBin || "未检测到" }}</span>
                  <Copy :size="11" />
                </button>
                <span v-if="state.env.nodeVersion" class="dm-meta-chip is-green">{{ state.env.nodeVersion }}</span>
              </span>
            </div>
            <div class="dm-kv-row">
              <span class="dm-kv-row__label">MCP 入口脚本</span>
              <span class="dm-kv-row__val">
                <button
                  type="button"
                  class="dm-inline-copy dm-ellipsis"
                  :title="state.mcpScriptPath"
                  @click="copyText(state.mcpScriptPath, 'MCP 脚本路径')"
                >
                  <span class="dm-ellipsis">{{ state.mcpScriptPath }}</span>
                  <Copy :size="11" />
                </button>
                <Button
                  size="small"
                  variant="text"
                  tone="neutral"
                  aria-label="在 Finder 中显示 MCP 脚本"
                  @click="openTargetPath('reveal', state.mcpScriptPath)"
                >
                  <FolderOpen :size="12" />
                </Button>
              </span>
            </div>
            <div class="dm-kv-row">
              <span class="dm-kv-row__label">DOUBAO_MEDIA_DATA_DIR</span>
              <span class="dm-kv-row__val">
                <button
                  type="button"
                  class="dm-inline-copy dm-ellipsis"
                  :title="state.env.dataDir"
                  @click="copyText(state.env.dataDir, '数据目录路径')"
                >
                  <span class="dm-ellipsis">{{ state.env.dataDir }}</span>
                  <Copy :size="11" />
                </button>
                <Button
                  size="small"
                  variant="text"
                  tone="neutral"
                  aria-label="打开数据目录"
                  @click="openTargetPath('data')"
                >
                  <FolderOpen :size="12" />
                </Button>
              </span>
            </div>
            <div class="dm-kv-row">
              <span class="dm-kv-row__label">完整启动命令</span>
              <span class="dm-kv-row__val">
                <button
                  type="button"
                  class="dm-inline-copy dm-ellipsis"
                  :title="state.mcpCommand"
                  @click="copyText(state.mcpCommand, 'MCP 启动命令')"
                >
                  <span class="dm-ellipsis">{{ state.mcpCommand }}</span>
                  <Copy :size="11" />
                </button>
              </span>
            </div>
            <div class="dm-kv-row">
              <span class="dm-kv-row__label">自动热读取端口</span>
              <span class="dm-kv-row__val dm-mono">
                HTTP {{ state.gateway.baseUrl }} · CDP :{{ state.worker.port }}
              </span>
            </div>
          </div>
        </div>
      </template>

      <!-- ==================== 2. Agent 自动安装提示词 ==================== -->
      <template v-else-if="subTab === 'agent-prompt'">
        <div class="dm-prompt-hero">
          <div class="dm-prompt-hero__icon">
            <Bot :size="18" />
          </div>
          <div class="dm-prompt-hero__body">
            <div class="dm-prompt-hero__top">
              <strong>把下面这段提示词直接发给 AI Agent，让它自动完成安装与验证</strong>
              <Button
                class="dm-prompt-hero__cta"
                size="small"
                type="primary"
                data-testid="dm-copy-agent-prompt-top"
                @click="copyText(agentInstallPrompt, agentPromptCopyLabel, 'agent-prompt')"
              >
                <template #icon-before>
                  <Check v-if="copiedKey === 'agent-prompt'" :size="12" />
                  <Copy v-else :size="12" />
                </template>
                {{ copiedKey === "agent-prompt" ? "已复制" : "复制提示词" }}
              </Button>
            </div>
            <p>
              已自动注入当前电脑的真实 <code>node</code>、<code>mcp_server.mjs</code> 与 <code>DOUBAO_MEDIA_DATA_DIR</code> 路径。Agent 会先检查依赖、首次创建 <code>.wishbox.backup</code> 备份、无损合并配置，并运行零扣费 Stdio 握手冒烟测试确认全部 10 个工具可用。
            </p>
            <div class="dm-prompt-hero__chips">
              <span class="dm-meta-chip is-blue">真实本机路径</span>
              <span class="dm-meta-chip is-green">首次 .wishbox.backup 备份</span>
              <span class="dm-meta-chip is-teal">保留原有其他 MCP</span>
              <span class="dm-meta-chip is-purple">含 10 工具握手冒烟测试</span>
            </div>
          </div>
        </div>

        <!-- 目标客户端与附加选项 -->
        <div class="dm-prompt-controls">
          <div class="dm-prompt-controls__row">
            <span class="dm-prompt-controls__label">目标客户端</span>
            <div class="dm-pill-bar" role="tablist" aria-label="选择自动安装目标客户端">
              <button
                v-for="item in AGENT_INSTALL_TARGETS"
                :key="item.id"
                type="button"
                class="dm-pill"
                :class="{ 'is-active': agentTarget === item.id }"
                @click="agentTarget = item.id"
              >
                {{ item.label }}
              </button>
            </div>
          </div>

          <div class="dm-prompt-controls__row dm-prompt-controls__row--between">
            <div class="dm-prompt-controls__meta">
              <span class="dm-meta-chip">{{ activeAgentTargetMeta.formatLabel }}</span>
              <code class="dm-mono dm-hint dm-ellipsis">
                {{ matchedClientConfigPath || activeAgentTargetMeta.configPath }}
              </code>
            </div>

            <label class="dm-prompt-toggle">
              <span>同时附带项目协作规范（AGENTS.md / CLAUDE.md）</span>
              <Switch
                :checked="includeUsageRules"
                aria-label="同时附带项目协作规范"
                @change="(next: boolean) => (includeUsageRules = next)"
              />
            </label>
          </div>
        </div>

        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3>
              <Sparkles :size="14" />
              {{ activeAgentTargetMeta.label }} · 自动安装提示词
            </h3>
            <span class="dm-hint">直接粘贴到任意具备文件/终端权限的对话窗口即可</span>
          </div>
          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">PROMPT · MARKDOWN</span>
              <button
                type="button"
                class="dm-code-copy dm-code-copy--brand"
                :class="{ 'is-copied': copiedKey === 'agent-prompt' }"
                data-testid="dm-copy-agent-prompt"
                @click="copyText(agentInstallPrompt, agentPromptCopyLabel, 'agent-prompt')"
              >
                <Check v-if="copiedKey === 'agent-prompt'" :size="12" />
                <Copy v-else :size="12" />
                <span>{{ copiedKey === "agent-prompt" ? "已复制" : "复制完整提示词" }}</span>
              </button>
            </div>
            <pre class="dm-code-block dm-code-block--tall">{{ agentInstallPrompt }}</pre>
          </div>
        </div>

        <!-- 配套快捷提示词：安装后验活 & 项目规则 -->
        <div class="dm-grid-two">
          <article class="dm-prompt-subcard">
            <div class="dm-prompt-subcard__head">
              <strong>重启后全链路验活提示词</strong>
              <span class="dm-hint">零扣费测试健康检查、声优预设与本地 SFX 合成</span>
            </div>
            <div class="dm-code-wrap dm-code-wrap--fill">
              <div class="dm-code-wrap__bar">
                <span class="dm-code-wrap__lang">PROMPT</span>
                <button
                  type="button"
                  class="dm-code-copy"
                  :class="{ 'is-copied': copiedKey === 'post-verify' }"
                  @click="copyText(postInstallVerifyPrompt, '验活提示词', 'post-verify')"
                >
                  <Check v-if="copiedKey === 'post-verify'" :size="12" />
                  <Copy v-else :size="12" />
                  <span>{{ copiedKey === "post-verify" ? "已复制" : "复制" }}</span>
                </button>
              </div>
              <pre class="dm-code-block dm-code-block--compact">{{ postInstallVerifyPrompt }}</pre>
            </div>
          </article>

          <article class="dm-prompt-subcard">
            <div class="dm-prompt-subcard__head">
              <strong>项目协作规范（AGENTS.md / CLAUDE.md）</strong>
              <span class="dm-hint">单独写入仓库规则，教 AI 正确使用路径与多轮会话</span>
            </div>
            <div class="dm-code-wrap dm-code-wrap--fill">
              <div class="dm-code-wrap__bar">
                <span class="dm-code-wrap__lang">MARKDOWN</span>
                <button
                  type="button"
                  class="dm-code-copy"
                  :class="{ 'is-copied': copiedKey === 'agent-rules' }"
                  @click="copyText(AGENT_RULES_SNIPPET, 'Agent 协作规范', 'agent-rules')"
                >
                  <Check v-if="copiedKey === 'agent-rules'" :size="12" />
                  <Copy v-else :size="12" />
                  <span>{{ copiedKey === "agent-rules" ? "已复制" : "复制" }}</span>
                </button>
              </div>
              <pre class="dm-code-block dm-code-block--compact">{{ AGENT_RULES_SNIPPET }}</pre>
            </div>
          </article>
        </div>
      </template>

      <!-- ==================== 3. 10 个标准 MCP 工具清单 ==================== -->
      <template v-else-if="subTab === 'tools'">
        <div class="dm-toolbar">
          <div class="dm-pill-bar" role="tablist" aria-label="工具分类筛选">
            <button
              type="button"
              class="dm-pill"
              :class="{ 'is-active': toolCategory === 'all' }"
              @click="toolCategory = 'all'"
            >
              全部 <span>{{ toolCounts.all }}</span>
            </button>
            <button
              type="button"
              class="dm-pill"
              :class="{ 'is-active': toolCategory === 'image' }"
              @click="toolCategory = 'image'"
            >
              生图与会话 <span>{{ toolCounts.image }}</span>
            </button>
            <button
              type="button"
              class="dm-pill"
              :class="{ 'is-active': toolCategory === 'video' }"
              @click="toolCategory = 'video'"
            >
              视频生成 <span>{{ toolCounts.video }}</span>
            </button>
            <button
              type="button"
              class="dm-pill"
              :class="{ 'is-active': toolCategory === 'audio' }"
              @click="toolCategory = 'audio'"
            >
              音频与音效 <span>{{ toolCounts.audio }}</span>
            </button>
            <button
              type="button"
              class="dm-pill"
              :class="{ 'is-active': toolCategory === 'voice' }"
              @click="toolCategory = 'voice'"
            >
              角色配音 <span>{{ toolCounts.voice }}</span>
            </button>
            <button
              type="button"
              class="dm-pill"
              :class="{ 'is-active': toolCategory === 'ops' }"
              @click="toolCategory = 'ops'"
            >
              诊断与运维 <span>{{ toolCounts.ops }}</span>
            </button>
          </div>

          <div class="dm-search-mini">
            <Search :size="12" class="dm-search-mini__icon" />
            <Input
              v-model:value="toolQuery"
              size="small"
              placeholder="搜工具名 / 参数..."
              clearable
            />
          </div>
        </div>

        <div v-if="filteredTools.length" class="dm-tool-grid">
          <article
            v-for="tool in filteredTools"
            :key="tool.name"
            class="dm-tool-card"
          >
            <div class="dm-tool-card__head">
              <span class="dm-avatar" :class="`is-${tool.tone}`">
                <component :is="toolIcon(tool.category)" :size="14" />
              </span>
              <div class="dm-tool-card__titles">
                <div class="dm-tool-card__title-row">
                  <strong class="dm-ellipsis">{{ tool.title }}</strong>
                  <span class="dm-meta-chip" :class="`is-${tool.tone}`">{{ tool.costLabel }}</span>
                </div>
                <Tooltip :content="`点击复制工具名：${tool.name}`">
                  <button
                    type="button"
                    class="dm-id-chip dm-tool-card__name"
                    @click="copyText(tool.name, '工具名', `tname-${tool.name}`)"
                  >
                    <code>{{ tool.name }}</code>
                    <Check v-if="copiedKey === `tname-${tool.name}`" :size="10" />
                    <Copy v-else :size="10" />
                  </button>
                </Tooltip>
              </div>
            </div>

            <p class="dm-tool-card__desc">{{ tool.summary }}</p>

            <div class="dm-tool-card__params">
              <span v-if="tool.params.length === 0" class="dm-meta-chip">无参数</span>
              <template v-else>
                <span
                  v-for="p in tool.params.slice(0, 4)"
                  :key="p.name"
                  class="dm-param-pill"
                  :class="{ 'is-req': p.required }"
                >
                  {{ p.name }}<em v-if="p.required">*</em>
                </span>
                <span v-if="tool.params.length > 4" class="dm-meta-chip">
                  +{{ tool.params.length - 4 }} 项
                </span>
              </template>
            </div>

            <div class="dm-tool-card__foot">
              <span class="dm-hint dm-ellipsis">{{ tool.channelLabel }}</span>
              <div class="dm-toolbar__group dm-toolbar__group--tight">
                <Button
                  size="small"
                  variant="text"
                  tone="neutral"
                  @click="copyText(tool.promptExample, `${tool.title} 提示词`, `tprompt-${tool.name}`)"
                >
                  <template #icon-before>
                    <Check v-if="copiedKey === `tprompt-${tool.name}`" :size="11" />
                    <Copy v-else :size="11" />
                  </template>
                  话术
                </Button>
                <Button
                  size="small"
                  variant="soft"
                  tone="brand"
                  @click="openToolDetail(tool)"
                >
                  参数与示例
                </Button>
              </div>
            </div>
          </article>
        </div>

        <div v-else class="dm-empty-card">
          <span class="dm-empty-card__icon"><Search :size="18" /></span>
          <strong class="dm-empty-card__title">未找到匹配的 MCP 工具</strong>
          <p class="dm-empty-card__desc">试试搜索 image、video、transparent、conversation、bgm、sfx、voice 或 health。</p>
          <div class="dm-empty-card__actions">
            <Button size="small" variant="soft" tone="neutral" @click="toolQuery = ''; toolCategory = 'all'">
              重置筛选
            </Button>
          </div>
        </div>
      </template>

      <!-- ==================== 4. 实战教程 ==================== -->
      <template v-else-if="subTab === 'tutorials'">
        <div class="dm-toolbar">
          <p class="dm-hint" style="margin: 0; flex: 1 1 260px;">
            以下 {{ MCP_TUTORIALS.length }} 套工作流覆盖从首次验活、透明底生图、多轮续接修图、Seedance 原生视频生成到循环 BGM、离线 SFX 与角色配音的完整生产链路，提示词框右上角可直接一键复制。
          </p>
          <div class="dm-toolbar__group dm-toolbar__group--tight">
            <Button size="small" variant="soft" tone="neutral" @click="emit('openSessions')">
              预设库
            </Button>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openStudio', { mode: 'image' })">
              <template #icon-before><WandSparkles :size="12" /></template>
              测试台
            </Button>
          </div>
        </div>

        <div class="dm-tutorial-list">
          <article
            v-for="item in MCP_TUTORIALS"
            :key="item.id"
            class="dm-tutorial-card"
          >
            <div class="dm-tutorial-card__head">
              <div class="dm-tutorial-card__title">
                <span class="dm-meta-chip" :class="`is-${item.tone}`">{{ item.badge }}</span>
                <strong>{{ item.title }}</strong>
              </div>
            </div>

            <p class="dm-tutorial-card__scenario">{{ item.scenario }}</p>

            <div class="dm-flow-chain" aria-label="推荐调用链路">
              <template v-for="(node, idx) in item.flow" :key="node">
                <span class="dm-flow-node">{{ node }}</span>
                <ArrowRight v-if="idx < item.flow.length - 1" :size="12" class="dm-flow-arrow" />
              </template>
            </div>

            <div class="dm-code-wrap">
              <div class="dm-code-wrap__bar">
                <span class="dm-code-wrap__lang">直接发给 AI 的提示词模板</span>
                <button
                  type="button"
                  class="dm-code-copy dm-code-copy--brand"
                  :class="{ 'is-copied': copiedKey === `tut-${item.id}` }"
                  @click="copyText(item.promptTemplate, `${item.title} 提示词`, `tut-${item.id}`)"
                >
                  <Check v-if="copiedKey === `tut-${item.id}`" :size="12" />
                  <Copy v-else :size="12" />
                  <span>{{ copiedKey === `tut-${item.id}` ? "已复制" : "复制提示词" }}</span>
                </button>
              </div>
              <pre class="dm-code-block dm-code-block--compact">{{ item.promptTemplate }}</pre>
            </div>

            <ul class="dm-tutorial-tips">
              <li v-for="tip in item.tips" :key="tip">{{ tip }}</li>
            </ul>

            <div class="dm-tutorial-card__foot" style="display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap;">
              <button
                type="button"
                class="dm-collapse-trigger"
                @click="toggleTutorialJson(item.id)"
              >
                <ChevronDown v-if="expandedTutorialId === item.id" :size="13" />
                <ChevronRight v-else :size="13" />
                <span>查看底层工具调用 JSON（<code>{{ item.toolName }}</code>）</span>
              </button>
              <Button
                v-if="['doubao_generate_image', 'doubao_generate_video', 'doubao_continue_conversation', 'doubao_generate_bgm', 'doubao_generate_sfx', 'doubao_generate_voice'].includes(item.toolName)"
                size="small"
                variant="soft"
                tone="neutral"
                @click="
                  emit('openStudio', {
                    mode:
                      item.toolName === 'doubao_generate_video'
                        ? 'video'
                        : item.toolName === 'doubao_generate_bgm'
                          ? 'audio'
                          : item.toolName === 'doubao_generate_sfx'
                            ? 'sfx'
                            : item.toolName === 'doubao_generate_voice'
                              ? 'voice'
                              : 'image',
                  })
                "
              >
                <template #icon-before>
                  <Video v-if="item.toolName === 'doubao_generate_video'" :size="12" />
                  <WandSparkles v-else :size="12" />
                </template>
                在测试台体验
              </Button>
            </div>

            <div v-if="expandedTutorialId === item.id" class="dm-code-wrap">
              <div class="dm-code-wrap__bar">
                <span class="dm-code-wrap__lang">JSON · {{ item.toolName }}</span>
                <button
                  type="button"
                  class="dm-code-copy"
                  :class="{ 'is-copied': copiedKey === `tut-json-${item.id}` }"
                  @click="
                    copyText(
                      JSON.stringify({ name: item.toolName, arguments: item.toolArgs }, null, 2),
                      '工具调用 JSON',
                      `tut-json-${item.id}`,
                    )
                  "
                >
                  <Check v-if="copiedKey === `tut-json-${item.id}`" :size="12" />
                  <Copy v-else :size="12" />
                  <span>{{ copiedKey === `tut-json-${item.id}` ? "已复制" : "复制" }}</span>
                </button>
              </div>
              <pre class="dm-code-block dm-code-block--compact">{{
                JSON.stringify({ name: item.toolName, arguments: item.toolArgs }, null, 2)
              }}</pre>
            </div>
          </article>
        </div>
      </template>

      <!-- ==================== 5. API 与排障 ==================== -->
      <template v-else>
        <!-- Stdio 握手冒烟测试 -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><Terminal :size="14" /> 终端 Stdio MCP 握手冒烟测试</h3>
          </div>
          <p class="dm-hint" style="margin: 0;">
            无需启动客户端即可在 macOS 终端验证 MCP 是否正常工作：正常应返回 2 行 JSON-RPC 2.0 响应（<code>initialize</code> 与包含 {{ MCP_SERVER_META.toolCount }} 个工具的 <code>tools/list</code>）。
          </p>
          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">BASH</span>
              <button
                type="button"
                class="dm-code-copy"
                :class="{ 'is-copied': copiedKey === 'smoke-cmd' }"
                @click="copyText(smokeCommand, '冒烟测试命令', 'smoke-cmd')"
              >
                <Check v-if="copiedKey === 'smoke-cmd'" :size="12" />
                <Copy v-else :size="12" />
                <span>{{ copiedKey === "smoke-cmd" ? "已复制" : "复制" }}</span>
              </button>
            </div>
            <pre class="dm-code-block">{{ smokeCommand }}</pre>
          </div>
        </div>

        <!-- OpenAI 兼容 HTTP API -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><Server :size="14" /> OpenAI 兼容本地 HTTP API（无需鉴权）</h3>
            <Button
              v-if="state.gateway.running"
              size="small"
              variant="text"
              tone="neutral"
              @click="openTargetPath('dashboard')"
            >
              打开状态页
            </Button>
          </div>

          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">CURL</span>
              <button
                type="button"
                class="dm-code-copy"
                :class="{ 'is-copied': copiedKey === 'curl-ref' }"
                @click="copyText(curlSnippet, 'curl 示例', 'curl-ref')"
              >
                <Check v-if="copiedKey === 'curl-ref'" :size="12" />
                <Copy v-else :size="12" />
                <span>{{ copiedKey === "curl-ref" ? "已复制" : "复制" }}</span>
              </button>
            </div>
            <pre class="dm-code-block">{{ curlSnippet }}</pre>
          </div>

          <div class="dm-route-list">
            <div v-for="route in HTTP_ROUTES_DOC" :key="`${route.method}-${route.path}`" class="dm-route-row">
              <span class="dm-meta-chip dm-mono" :class="route.method === 'POST' ? 'is-blue' : 'is-green'">
                {{ route.method }}
              </span>
              <Tooltip :content="`点击复制完整地址：${state.gateway.baseUrl}${route.path}`">
                <button
                  type="button"
                  class="dm-id-chip dm-route-row__path"
                  @click="copyText(`${state.gateway.baseUrl}${route.path}`, '接口地址')"
                >
                  <code>{{ route.path }}</code>
                  <Copy :size="10" />
                </button>
              </Tooltip>
              <span class="dm-route-row__summary">{{ route.summary }}</span>
              <span class="dm-hint dm-hide-narrow dm-ellipsis">{{ route.note }}</span>
            </div>
          </div>
        </div>

        <!-- 免常驻 CLI -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><Code2 :size="14" /> 免常驻 CLI（全命令输出标准 JSON）</h3>
          </div>
          <p class="dm-hint" style="margin: 0;">
            适合 Shell 脚本、CI 或不支持 MCP 的旧工具；优先复用本地网关排队，网关离线时自动进程内直连。
          </p>
          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">BASH · CLI</span>
              <button
                type="button"
                class="dm-code-copy"
                :class="{ 'is-copied': copiedKey === 'cli-ref' }"
                @click="copyText(cliSnippet, 'CLI 命令', 'cli-ref')"
              >
                <Check v-if="copiedKey === 'cli-ref'" :size="12" />
                <Copy v-else :size="12" />
                <span>{{ copiedKey === "cli-ref" ? "已复制" : "复制" }}</span>
              </button>
            </div>
            <pre class="dm-code-block">{{ cliSnippet }}</pre>
          </div>
        </div>

        <!-- 环境变量 -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><BookOpen :size="14" /> 环境变量与 <code>.env.local</code> 热重载</h3>
            <Button size="small" variant="text" tone="neutral" @click="openTargetPath('data')">
              <template #icon-before><FolderOpen :size="12" /></template>
              打开数据目录
            </Button>
          </div>
          <div class="dm-ref-list">
            <div v-for="env in ENV_VARS_DOC" :key="env.name" class="dm-ref-row">
              <div class="dm-ref-row__head">
                <code class="dm-mono dm-ref-row__key">{{ env.name }}</code>
                <span class="dm-meta-chip dm-mono dm-ellipsis">默认：{{ env.defaultValue }}</span>
              </div>
              <p class="dm-ref-row__desc">{{ env.description }}</p>
            </div>
          </div>
        </div>

        <!-- 结构化错误码 -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><ShieldAlert :size="14" /> 生图 / 视频结构化错误码与自愈策略</h3>
            <span class="dm-hint">HTTP 网关返回 422，MCP 返回 <code>isError: true</code> 及完整 <code>conversationId</code></span>
          </div>
          <div class="dm-ref-list">
            <div v-for="err in ERROR_CODES_DOC" :key="err.code" class="dm-ref-row">
              <div class="dm-ref-row__head">
                <code class="dm-mono dm-ref-row__key">{{ err.code }}</code>
                <span class="dm-meta-chip" :class="err.retryable ? 'is-amber' : 'is-rose'">
                  {{ err.retryable ? "可重试" : "需调整 / 干预" }}
                </span>
              </div>
              <p class="dm-ref-row__desc">
                <strong>{{ err.meaning }}</strong> {{ err.action }}
              </p>
            </div>
          </div>
        </div>

        <!-- FAQ -->
        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3><HelpCircle :size="14" /> 常见问题排查</h3>
          </div>
          <div class="dm-faq-list">
            <article v-for="faq in MCP_FAQ_DOC" :key="faq.question" class="dm-faq-item">
              <strong>{{ faq.question }}</strong>
              <p>{{ faq.answer }}</p>
            </article>
          </div>
        </div>
      </template>
    </section>

    <!-- MCP 工具完整 Schema 详情抽屉 -->
    <Drawer
      v-model:visible="toolDrawerOpen"
      :title="activeTool ? `${activeTool.title} · 参数与示例` : '工具详情'"
      :width="'min(620px, 100vw)'"
      :footer="false"
      unmount-on-close
    >
      <div v-if="activeTool" class="dm-stack">
        <div class="dm-tool-drawer__head">
          <button
            type="button"
            class="dm-inline-copy"
            @click="copyText(activeTool.name, '工具名', `drawer-name-${activeTool.name}`)"
          >
            {{ activeTool.name }}
            <Check v-if="copiedKey === `drawer-name-${activeTool.name}`" :size="11" />
            <Copy v-else :size="11" />
          </button>
          <span class="dm-meta-chip" :class="`is-${activeTool.tone}`">{{ activeTool.categoryLabel }}</span>
          <span class="dm-meta-chip">{{ activeTool.channelLabel }}</span>
          <span class="dm-meta-chip" :class="activeTool.readOnly ? 'is-green' : 'is-blue'">{{ activeTool.costLabel }}</span>
        </div>

        <p class="dm-tool-drawer__desc">{{ activeTool.summary }}</p>
        <p class="dm-hint" style="margin: 0;">{{ activeTool.details }}</p>

        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3>输入参数（{{ activeTool.params.length }}）</h3>
            <span v-if="activeTool.params.some((p) => p.required)" class="dm-hint">带 <code>*</code> 为必填</span>
          </div>

          <div v-if="activeTool.params.length" class="dm-ref-list">
            <div v-for="p in activeTool.params" :key="p.name" class="dm-ref-row">
              <div class="dm-ref-row__head">
                <span class="dm-param-title">
                  <code class="dm-mono dm-ref-row__key">{{ p.name }}</code>
                  <span v-if="p.required" class="dm-meta-chip is-rose">必填 *</span>
                  <span class="dm-meta-chip dm-mono">{{ p.type }}</span>
                </span>
                <span v-if="p.defaultValue" class="dm-hint dm-mono">默认: {{ p.defaultValue }}</span>
              </div>
              <p class="dm-ref-row__desc">{{ p.description }}</p>
              <div v-if="p.enumValues?.length" class="dm-enum-row">
                <span class="dm-hint">可选值：</span>
                <code v-for="ev in p.enumValues" :key="ev" class="dm-param-pill">{{ ev }}</code>
              </div>
            </div>
          </div>
          <p v-else class="dm-hint" style="margin: 0;">该工具无需传入任何参数，传空对象 <code>{}</code> 即可调用。</p>
        </div>

        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3>JSON 参数调用示例</h3>
          </div>
          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">JSON</span>
              <button
                type="button"
                class="dm-code-copy"
                :class="{ 'is-copied': copiedKey === 'drawer-json' }"
                @click="
                  copyText(
                    JSON.stringify({ name: activeTool.name, arguments: activeTool.exampleArgs }, null, 2),
                    '调用 JSON',
                    'drawer-json',
                  )
                "
              >
                <Check v-if="copiedKey === 'drawer-json'" :size="12" />
                <Copy v-else :size="12" />
                <span>{{ copiedKey === "drawer-json" ? "已复制" : "复制" }}</span>
              </button>
            </div>
            <pre class="dm-code-block">{{
              JSON.stringify({ name: activeTool.name, arguments: activeTool.exampleArgs }, null, 2)
            }}</pre>
          </div>
        </div>

        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3>自然语言调用话术（发给 AI）</h3>
          </div>
          <div class="dm-code-wrap">
            <div class="dm-code-wrap__bar">
              <span class="dm-code-wrap__lang">PROMPT</span>
              <button
                type="button"
                class="dm-code-copy dm-code-copy--brand"
                :class="{ 'is-copied': copiedKey === 'drawer-prompt' }"
                @click="copyText(activeTool.promptExample, '调用话术', 'drawer-prompt')"
              >
                <Check v-if="copiedKey === 'drawer-prompt'" :size="12" />
                <Copy v-else :size="12" />
                <span>{{ copiedKey === "drawer-prompt" ? "已复制" : "复制话术" }}</span>
              </button>
            </div>
            <pre class="dm-code-block dm-code-block--compact">{{ activeTool.promptExample }}</pre>
          </div>
        </div>

        <div class="dm-mcp-section">
          <div class="dm-mcp-section__head">
            <h3>关键返回字段</h3>
          </div>
          <div class="dm-kv-list dm-kv-list--boxed">
            <div v-for="ret in activeTool.returns" :key="ret.field" class="dm-kv-row dm-kv-row--wrap">
              <code class="dm-kv-row__label dm-mono">{{ ret.field }}</code>
              <span class="dm-kv-row__val">{{ ret.description }}</span>
            </div>
          </div>
        </div>
      </div>
    </Drawer>
  </div>
</template>
