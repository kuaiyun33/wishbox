<script setup lang="ts">
import { VuiButton as Button, VuiStatus as Status, VuiTag as Tag } from "vueui";
import { Message, Progress } from "../shared/account-controls";
import {
  Activity,
  AudioLines,
  Copy,
  ExternalLink,
  FolderOpen,
  Image as ImageIcon,
  KeyRound,
  Mic,
  Monitor,
  Plug,
  Server,
  ShieldCheck,
  SlidersHorizontal,
  Video,
  Volume2,
} from "@lucide/vue";
import { computed } from "vue";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { StudioPrefill } from "../../types/doubaoMedia";
import { extractErrorMessage, strategyLabel, workerStatusMeta } from "./format";

defineProps<{ busy: boolean }>();

const emit = defineEmits<{
  openConfig: [];
  openConnect: [];
  openStudio: [prefill: StudioPrefill];
  openAccounts: [];
  loginWorker: [];
  showWorker: [];
  restartWorker: [];
  restartGateway: [];
  checkIsolation: [];
}>();

const store = useDoubaoMediaStore();
const state = computed(() => store.state);
const accountPool = computed(() => state.value?.accountPool ?? null);
const workerMeta = computed(() => workerStatusMeta(state.value?.worker));
const installedMcpClients = computed(() => (state.value?.mcpClients ?? []).filter((c) => c.installed));

const totalRequests = computed(() => {
  const s = state.value?.gateway.stats;
  if (!s) return 0;
  return (s.imagesOk ?? 0) + (s.videosOk ?? 0) + (s.audioOk ?? 0) + (s.speechOk ?? 0);
});

const totalPresets = computed(() => {
  const g = state.value?.gateway;
  if (!g) return 0;
  return (g.voicePresetCount ?? 0) + (g.sfxPresetCount ?? 0);
});

const keyPoolRatio = computed(() => {
  const sum = state.value?.arkPool.summary;
  if (!sum || sum.total <= 0) return 0;
  return Math.min(1, Math.max(0, sum.healthy / sum.total));
});

const keyPoolStatus = computed<{ type: "success" | "warning" | "error" | "default"; text: string }>(() => {
  const sum = state.value?.arkPool.summary;
  if (!sum || sum.total === 0) return { type: "default", text: "未配置" };
  if (sum.healthy === sum.total) return { type: "success", text: "健康" };
  if (sum.healthy > 0) return { type: "warning", text: "冷却中" };
  return { type: "error", text: "不可用" };
});

const workerCardBadge = computed<{ type: "default" | "info" | "success" | "warning" | "error"; text: string }>(() => {
  const w = state.value?.worker;
  if (!w || (!w.cdpAlive && !w.running)) return { type: "default", text: "未启动" };
  if (w.mode === "logging_in") return { type: "info", text: "登录中" };
  if (!w.cdpAlive) return { type: "warning", text: "启动中" };
  if (w.loggedIn === true) return { type: "success", text: "已登录" };
  if (w.loggedIn === false) return { type: "warning", text: "待登录" };
  return { type: "info", text: "检测中" };
});

async function copyText(text: string, label: string): Promise<void> {
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    Message.success(`${label}已复制`);
  } catch {
    Message.error("复制失败");
  }
}

async function openDir(kind: "data" | "profile" | "outputs" | "dashboard"): Promise<void> {
  try {
    await store.openTarget(kind);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}
</script>

<template>
  <div v-if="state" class="dm-stack">
    <!-- 顶部 4 列 KPI 核心指标条（统一状态徽标 + 等高数字层级） -->
    <section class="dm-kpi-strip">
      <div class="dm-kpi-card">
        <div class="dm-kpi-card__head">
          <span class="dm-kpi-card__label">
            <Monitor :size="13" class="dm-kpi-card__icon" />
            隔离工位
          </span>
          <Status
            class="dm-kpi-card__status"
            size="small"
            icon
            :type="workerCardBadge.type"
            :text="workerCardBadge.text"
          />
        </div>
        <div class="dm-kpi-card__metric">
          <strong class="dm-kpi-card__value">
            {{ state.gateway.stats.imagesOk }}<em>张生图<template v-if="(state.gateway.stats.videosOk ?? 0) > 0"> · {{ state.gateway.stats.videosOk }}条视频</template></em>
          </strong>
          <span class="dm-kpi-card__port">:{{ state.worker.port }}</span>
        </div>
        <span class="dm-kpi-card__sub">
          <template v-if="accountPool && accountPool.summary.total > 1">
            账号 {{ accountPool.summary.healthy }}/{{ accountPool.summary.total }} 可用 · {{ strategyLabel(accountPool.strategy) }}
          </template>
          <template v-else>
            {{ workerMeta.modeText }} · 进程 {{ state.worker.workerProcessCount }} · 窗口 {{ state.worker.visibleWindowCount }}
          </template>
        </span>
      </div>

      <div class="dm-kpi-card">
        <div class="dm-kpi-card__head">
          <span class="dm-kpi-card__label">
            <Activity :size="13" class="dm-kpi-card__icon" />
            媒体网关
          </span>
          <Status
            class="dm-kpi-card__status"
            size="small"
            icon
            :type="state.gateway.running ? 'success' : 'default'"
            :text="state.gateway.running ? '运行中' : '已停止'"
          />
        </div>
        <div class="dm-kpi-card__metric">
          <strong class="dm-kpi-card__value">
            {{ totalRequests }}<em>次调用</em>
          </strong>
          <span class="dm-kpi-card__port">:{{ state.gateway.port }}</span>
        </div>
        <span class="dm-kpi-card__sub">
          排队 {{ state.gateway.doubaoPending }} · 视频 {{ state.gateway.stats.videosOk ?? 0 }} · 音频 {{ state.gateway.stats.audioOk }} · 语音 {{ state.gateway.stats.speechOk }}
        </span>
      </div>

      <div class="dm-kpi-card">
        <div class="dm-kpi-card__head">
          <span class="dm-kpi-card__label">
            <KeyRound :size="13" class="dm-kpi-card__icon" />
            方舟密钥
          </span>
          <Status
            class="dm-kpi-card__status"
            size="small"
            icon
            :type="keyPoolStatus.type"
            :text="keyPoolStatus.text"
          />
        </div>
        <div class="dm-kpi-card__metric">
          <strong class="dm-kpi-card__value">
            {{ state.arkPool.summary.healthy }}<em>/ {{ state.arkPool.summary.total }} 可用</em>
          </strong>
        </div>
        <div class="dm-kpi-card__foot">
          <Progress
            v-if="state.arkPool.summary.total > 0"
            size="small"
            :percent="keyPoolRatio"
            :show-text="false"
            color="var(--app-accent)"
          />
          <span v-else class="dm-kpi-card__sub">
            {{ strategyLabel(state.arkPool.strategy) }} · 冷却 {{ state.arkPool.summary.coolingDown }} · 失效 {{ state.arkPool.summary.invalid }}
          </span>
        </div>
      </div>

      <div class="dm-kpi-card">
        <div class="dm-kpi-card__head">
          <span class="dm-kpi-card__label">
            <AudioLines :size="13" class="dm-kpi-card__icon" />
            音频预设
          </span>
          <Status
            class="dm-kpi-card__status"
            size="small"
            icon
            :type="state.env.ffmpegReady ? 'success' : 'info'"
            :text="state.env.ffmpegReady ? 'FFmpeg' : '原生'"
          />
        </div>
        <div class="dm-kpi-card__metric">
          <strong class="dm-kpi-card__value">
            {{ totalPresets }}<em>套可用</em>
          </strong>
        </div>
        <span class="dm-kpi-card__sub">
          {{ state.gateway.voicePresetCount }} 声优 · {{ state.gateway.sfxPresetCount }} 本地 SFX
        </span>
      </div>
    </section>

    <!-- 中栏左右对称双卡：隔离工位 + 本地网关 -->
    <div class="dm-grid-two">
      <section class="dm-panel">
        <div class="dm-panel__head">
          <h2><Monitor :size="15" /> 隔离浏览器工位</h2>
          <div class="dm-panel__actions">
            <Button size="small" variant="soft" tone="neutral" :disabled="busy" @click="emit('openAccounts')">
              多号池 ({{ accountPool?.summary.total ?? 1 }})
            </Button>
            <Button size="small" variant="soft" tone="neutral" :disabled="busy" @click="emit('loginWorker')">
              登录 / 切号
            </Button>
            <Button size="small" variant="soft" tone="neutral" :disabled="busy" @click="emit('showWorker')">
              签到
            </Button>
            <Button size="small" variant="text" tone="neutral" icon="v-refresh-cw" aria-label="重启工位" :disabled="busy" @click="emit('restartWorker')" />
          </div>
        </div>

        <div class="dm-kv-list">
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">浏览器引擎</span>
            <span class="dm-kv-row__val" style="display: inline-flex; align-items: center; gap: 6px;">
              {{ state.env.browserName }}
              <Tag v-if="state.env.browserIsEmbedded" size="small" color="green">0 MB 原生</Tag>
              <Tag v-else-if="state.env.browserReady" size="small" color="orange">外部</Tag>
            </span>
          </div>
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">CDP 调试地址</span>
            <span class="dm-kv-row__val">
              <button type="button" class="dm-inline-copy" @click="copyText(state.worker.cdpUrl, 'CDP 地址')">
                {{ state.worker.cdpUrl }}
                <Copy :size="11" />
              </button>
            </span>
          </div>
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">多账号轮询池</span>
            <span class="dm-kv-row__val">
              <Status
                size="small"
                icon
                :type="accountPool && accountPool.summary.needsVerify > 0 && accountPool.summary.healthy === 0 ? 'error' : workerCardBadge.type"
                :text="
                  accountPool && accountPool.summary.total > 1
                    ? `${accountPool.summary.healthy}/${accountPool.summary.total} 可用 · ${strategyLabel(accountPool.strategy)}`
                    : state.worker.loggedIn === true ? '已登录（单号）' : state.worker.loggedIn === false ? '待登录' : '未连接'
                "
              />
            </span>
          </div>
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">进程隔离状态</span>
            <span class="dm-kv-row__val">
              个人豆包 {{ state.worker.personalDoubaoCount }} 进程（互不干扰）
              <Button size="small" variant="text" tone="neutral" :disabled="busy" @click="emit('checkIsolation')">
                <template #icon-before><ShieldCheck :size="12" /></template>
                自检
              </Button>
            </span>
          </div>
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">独立 Profile</span>
            <span class="dm-kv-row__val">
              <Button size="small" variant="text" tone="neutral" @click="openDir('profile')">
                <template #icon-before><FolderOpen :size="12" /></template>
                在 Finder 中显示
              </Button>
            </span>
          </div>
        </div>
      </section>

      <section class="dm-panel">
        <div class="dm-panel__head">
          <h2><Server :size="15" /> 本地网关与接入</h2>
          <div class="dm-panel__actions">
            <Button size="small" variant="soft" tone="neutral" @click="emit('openConfig')">
              <template #icon-before><SlidersHorizontal :size="12" /></template>
              配置
            </Button>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openConnect')">
              <template #icon-before><Plug :size="12" /></template>
              MCP 接入
            </Button>
            <Button size="small" variant="text" tone="neutral" icon="v-refresh-cw" aria-label="重启网关" :disabled="busy" @click="emit('restartGateway')" />
          </div>
        </div>

        <div class="dm-kv-list">
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">HTTP 接口地址</span>
            <span class="dm-kv-row__val">
              <button type="button" class="dm-inline-copy" @click="copyText(state.gateway.baseUrl, '网关地址')">
                {{ state.gateway.baseUrl }}
                <Copy :size="11" />
              </button>
              <Button
                v-if="state.gateway.running"
                size="small"
                variant="text"
                tone="neutral"
                aria-label="打开网页状态面板"
                @click="openDir('dashboard')"
              >
                <ExternalLink :size="12" />
              </Button>
            </span>
          </div>
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">Node / 图像后处理</span>
            <span class="dm-kv-row__val">
              {{ state.env.nodeReady ? `Node ${state.env.nodeVersion}` : "缺少 Node" }} ·
              {{ state.env.pythonPillowReady ? "Pillow 就绪" : "macOS sips 兜底" }}
            </span>
          </div>
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">音频后处理</span>
            <span class="dm-kv-row__val">
              <Status
                size="small"
                icon
                :type="state.env.ffmpegReady ? 'success' : 'info'"
                :text="state.env.ffmpegReady ? 'FFmpeg（LUFS + 循环）' : 'macOS 原生 afconvert'"
              />
            </span>
          </div>
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">已接入 MCP 客户端</span>
            <span class="dm-kv-row__val">
              <div v-if="installedMcpClients.length" class="dm-mcp-chips">
                <Tag v-for="c in installedMcpClients" :key="c.id" size="small" :color="c.pointsToCurrent ? 'green' : 'orange'">
                  {{ c.name }}
                </Tag>
              </div>
              <span v-else class="dm-hint">尚未配置（点上方「MCP 接入」一键安装）</span>
            </span>
          </div>
          <div class="dm-kv-row">
            <span class="dm-kv-row__label">产物与数据目录</span>
            <span class="dm-kv-row__val">
              <Button size="small" variant="text" tone="neutral" @click="openDir('outputs')">
                <template #icon-before><FolderOpen :size="12" /></template>
                打开输出目录
              </Button>
            </span>
          </div>
        </div>
      </section>
    </div>

    <!-- 底部能力矩阵：5 大多模态生产通道（上排 2 列视觉 + 下排 3 列音频对称排布） -->
    <section class="dm-panel">
      <div class="dm-panel__head">
        <h2>多模态生产通道</h2>
        <span class="dm-hint">兼容 OpenAI 风格本地接口与 12 个标准 MCP Tools，离线自动降级直连</span>
      </div>

      <div class="dm-grid-two">
        <article class="dm-cap-card">
          <div class="dm-cap-card__head">
            <span><ImageIcon :size="14" /> Seedream 5.5 生图</span>
            <Status
              size="small"
              icon
              :type="state.gateway.imageReady ? 'success' : 'warning'"
              :text="state.gateway.imageReady ? '就绪' : '待登录'"
            />
          </div>
          <p class="dm-cap-card__desc">
            免费隔离无头工位直抓无水印 2K+ 原图，支持原生 RGBA 透明底、多参考图防拒收、丢失自愈与多轮续接。
          </p>
          <div class="dm-cap-card__foot">
            <code class="dm-mono dm-hint">/v1/images</code>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openStudio', { mode: 'image' })">
              去生图
            </Button>
          </div>
        </article>

        <article class="dm-cap-card">
          <div class="dm-cap-card__head">
            <span><Video :size="14" /> Seedance 视频生成</span>
            <Status
              size="small"
              icon
              :type="state.gateway.imageReady ? 'success' : 'warning'"
              :text="state.gateway.imageReady ? '就绪' : '待登录'"
            />
          </div>
          <p class="dm-cap-card__desc">
            自动切换豆包原生视频生成技能（免费支持 Seedance 2.0 Mini / Fast），支持 4–15s 时长、参考图垫图、自动确认、无水印 MP4 直下与零扣费回捞。
          </p>
          <div class="dm-cap-card__foot">
            <code class="dm-mono dm-hint">/v1/videos</code>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openStudio', { mode: 'video' })">
              去生视频
            </Button>
          </div>
        </article>
      </div>

      <div class="dm-grid-three">

        <article class="dm-cap-card">
          <div class="dm-cap-card__head">
            <span><AudioLines :size="14" /> 音乐 / 拟真音效</span>
            <Status
              size="small"
              icon
              :type="state.arkPool.summary.healthy > 0 ? 'success' : 'default'"
              :text="state.arkPool.summary.healthy > 0 ? '方舟就绪' : '需密钥'"
            />
          </div>
          <p class="dm-cap-card__desc">
            基于火山方舟 Seed-Audio-1.5，多 Key 智能熔断故障转移，支持纯器乐 BGM、拟真 SFX 与无缝循环。
          </p>
          <div class="dm-cap-card__foot">
            <code class="dm-mono dm-hint">/v1/audio</code>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openStudio', { mode: 'audio' })">
              去生成
            </Button>
          </div>
        </article>

        <article class="dm-cap-card">
          <div class="dm-cap-card__head">
            <span><Mic :size="14" /> 角色配音 TTS</span>
            <Status
              size="small"
              icon
              :type="state.voiceCredentials.configured || state.arkPool.summary.healthy > 0 ? 'success' : 'default'"
              :text="state.voiceCredentials.configured ? 'TTS 2/3' : state.arkPool.summary.healthy > 0 ? '方舟就绪' : '需配置'"
            />
          </div>
          <p class="dm-cap-card__desc">
            内置 14 套官方角色声优预设，支持情感表演指令；配置语音控制台凭据后优先消耗 TTS 2.0/3.0 额度。
          </p>
          <div class="dm-cap-card__foot">
            <code class="dm-mono dm-hint">/v1/audio/speech</code>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openStudio', { mode: 'voice' })">
              去配音
            </Button>
          </div>
        </article>

        <article class="dm-cap-card">
          <div class="dm-cap-card__head">
            <span><Volume2 :size="14" /> 本地物理建模 SFX</span>
            <Status size="small" icon type="success" text="零依赖" />
          </div>
          <p class="dm-cap-card__desc">
            纯 Node.js 离线毫秒级合成，内置 15 套盲盒/UI 拟音配方与中英文描述自动匹配，直接导出 44.1kHz 立体声。
          </p>
          <div class="dm-cap-card__foot">
            <code class="dm-mono dm-hint">local-sfx</code>
            <Button size="small" variant="soft" tone="neutral" @click="emit('openStudio', { mode: 'sfx' })">
              秒出音效
            </Button>
          </div>
        </article>
      </div>
    </section>
  </div>
</template>
