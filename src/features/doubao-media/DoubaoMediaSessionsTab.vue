<script setup lang="ts">
import { VuiButton as Button, VuiInput as Input, VuiTag as Tag, VuiTooltip as Tooltip } from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import {
  Copy,
  Image as ImageIcon,
  Loader2,
  MessageSquareText,
  Play,
  RefreshCw,
  Search,
  SlidersHorizontal,
  Square,
  Video,
  Volume2,
  WandSparkles,
} from "@lucide/vue";
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type {
  ConversationDetail,
  ConversationItem,
  SfxPresetItem,
  StudioPrefill,
  VoicePresetItem,
} from "../../types/doubaoMedia";
import { extractErrorMessage, formatShortTime } from "./format";

const emit = defineEmits<{
  openStudio: [prefill: StudioPrefill];
}>();

const store = useDoubaoMediaStore();
const subTab = ref<"sessions" | "voices" | "sfx">("sessions");
const sessionAccountFilter = ref<string>("all");
const loadingSessions = ref(false);
const detailOpen = ref(false);
const detailLoading = ref(false);
const activeDetail = ref<ConversationDetail | null>(null);
const poolAccounts = computed(() => store.state?.accountPool?.accounts ?? []);
const filteredConversations = computed(() => {
  if (sessionAccountFilter.value === "all") return store.conversations;
  return store.conversations.filter((row) => (row.accountId || "default") === sessionAccountFilter.value);
});

/* ---------- 角色音色筛选与展示元数据 ---------- */

type VoiceGroup = "all" | "atelier" | "fans" | "story";
const voiceGroup = ref<VoiceGroup>("all");
const voiceQuery = ref("");

type ToneKey = "blue" | "teal" | "purple" | "rose" | "amber" | "green";

interface VoiceVisual {
  title: string;
  roleTag: string;
  badgeChar: string;
  tone: ToneKey;
  genderLabel: string;
  emotions: string[];
  group: Exclude<VoiceGroup, "all">;
}

function resolveVoiceVisual(item: VoicePresetItem): VoiceVisual {
  const raw = item.name || item.id;
  const m = raw.match(/^([^（(]+)[（(]([^）)]+)[）)]$/);
  const title = (m ? m[1] : raw).trim();
  const roleTag = (m ? m[2] : "").trim();
  const isMale = item.speakerId.includes("_male_");

  let group: Exclude<VoiceGroup, "all"> = "atelier";
  let tone: ToneKey = isMale ? "blue" : "teal";

  if (item.id.startsWith("fan_")) {
    group = "fans";
    tone = item.id === "fan_yuanwei" ? "purple" : item.id === "fan_lanmei" ? "blue" : "rose";
  } else if (item.id.includes("narrator") || item.id.startsWith("customer_")) {
    group = "story";
    tone = item.id === "star_narrator" ? "purple" : isMale ? "blue" : "amber";
  } else if (item.id === "boxling_ssr") {
    tone = "purple";
  } else if (item.id === "atelier_host" || item.id === "boxling_playful") {
    tone = "rose";
  } else if (item.id === "boxling_cute") {
    tone = "amber";
  }

  const emotions = (item.defaultEmotion || "自然")
    .split(/[、,，/]+/)
    .map((s) => s.trim())
    .filter(Boolean)
    .slice(0, 2);

  const cleanChar = title.replace(/^.*·/, "").trim();
  const badgeChar = cleanChar.slice(0, 1) || "音";

  return {
    title,
    roleTag,
    badgeChar,
    tone,
    genderLabel: isMale ? "男声" : "女声",
    emotions,
    group,
  };
}

const voiceCards = computed(() =>
  store.voices.map((item) => ({
    item,
    vis: resolveVoiceVisual(item),
  })),
);

const voiceGroupCounts = computed(() => {
  const counts = { all: voiceCards.value.length, atelier: 0, fans: 0, story: 0 };
  for (const c of voiceCards.value) counts[c.vis.group] += 1;
  return counts;
});

const filteredVoices = computed(() => {
  const q = voiceQuery.value.trim().toLowerCase();
  return voiceCards.value.filter(({ item, vis }) => {
    if (voiceGroup.value !== "all" && vis.group !== voiceGroup.value) return false;
    if (!q) return true;
    return (
      item.name.toLowerCase().includes(q) ||
      item.id.toLowerCase().includes(q) ||
      item.defaultEmotion.toLowerCase().includes(q) ||
      (item.persona || "").toLowerCase().includes(q) ||
      item.speakerId.toLowerCase().includes(q)
    );
  });
});

/* ---------- 本地 SFX 分类元数据与一键就地试听 ---------- */

type SfxGroup = "all" | "box" | "rarity" | "ui" | "reward";
const sfxGroup = ref<SfxGroup>("all");

interface SfxMeta {
  title: string;
  group: Exclude<SfxGroup, "all">;
  groupLabel: string;
  tone: ToneKey;
  bars: [number, number, number, number, number];
}

const SFX_META_MAP: Record<string, SfxMeta> = {
  ui_click: { title: "按钮轻击", group: "ui", groupLabel: "界面", tone: "blue", bars: [35, 92, 54, 24, 18] },
  ui_hover: { title: "悬停轻触", group: "ui", groupLabel: "界面", tone: "blue", bars: [22, 48, 66, 36, 20] },
  camera_shutter: { title: "机械快门", group: "ui", groupLabel: "界面", tone: "teal", bars: [85, 34, 96, 46, 24] },
  error_soft: { title: "柔和提示", group: "ui", groupLabel: "界面", tone: "rose", bars: [52, 74, 40, 62, 28] },
  box_shake: { title: "摇晃盲盒", group: "box", groupLabel: "盲盒", tone: "amber", bars: [42, 82, 36, 78, 48] },
  box_tear: { title: "撕开封条", group: "box", groupLabel: "盲盒", tone: "amber", bars: [30, 56, 78, 90, 62] },
  bag_crinkle: { title: "铝箔揉袋", group: "box", groupLabel: "盲盒", tone: "amber", bars: [64, 44, 86, 52, 72] },
  box_open_pop: { title: "开盒噗滋", group: "box", groupLabel: "盲盒", tone: "rose", bars: [26, 48, 98, 66, 32] },
  toy_land: { title: "公仔落架", group: "box", groupLabel: "盲盒", tone: "amber", bars: [88, 56, 34, 24, 18] },
  rarity_common: { title: "普通款出货", group: "rarity", groupLabel: "出货", tone: "teal", bars: [40, 58, 76, 62, 44] },
  rarity_rare: { title: "稀有款 R", group: "rarity", groupLabel: "出货", tone: "blue", bars: [38, 62, 80, 92, 56] },
  rarity_sr: { title: "超稀有 SR", group: "rarity", groupLabel: "出货", tone: "purple", bars: [34, 60, 84, 96, 74] },
  rarity_secret: { title: "隐藏款 SSR", group: "rarity", groupLabel: "出货", tone: "purple", bars: [52, 78, 100, 92, 84] },
  coin_get: { title: "金币入账", group: "reward", groupLabel: "奖励", tone: "green", bars: [46, 86, 94, 60, 34] },
  craft_upgrade: { title: "工坊升级", group: "reward", groupLabel: "奖励", tone: "green", bars: [36, 64, 82, 98, 72] },
};

function resolveSfxMeta(item: SfxPresetItem): SfxMeta {
  return (
    SFX_META_MAP[item.id] ?? {
      title: item.id,
      group: "ui",
      groupLabel: "预设",
      tone: "blue",
      bars: [36, 72, 90, 58, 32],
    }
  );
}

const sfxCards = computed(() =>
  store.sfxPresets.map((item) => ({
    item,
    meta: resolveSfxMeta(item),
  })),
);

const sfxGroupCounts = computed(() => {
  const counts = { all: sfxCards.value.length, box: 0, rarity: 0, ui: 0, reward: 0 };
  for (const c of sfxCards.value) counts[c.meta.group] += 1;
  return counts;
});

const filteredSfx = computed(() =>
  sfxGroup.value === "all" ? sfxCards.value : sfxCards.value.filter((c) => c.meta.group === sfxGroup.value),
);

const sfxAudioCache = new Map<string, string>();
const sfxLoadingId = ref<string | null>(null);
const sfxPlayingId = ref<string | null>(null);
let activeAudio: HTMLAudioElement | null = null;

function stopQuickAudio(): void {
  if (activeAudio) {
    activeAudio.pause();
    activeAudio.currentTime = 0;
    activeAudio.onended = null;
    activeAudio.onerror = null;
    activeAudio = null;
  }
  sfxPlayingId.value = null;
}

async function playQuickSfx(item: SfxPresetItem): Promise<void> {
  if (sfxPlayingId.value === item.id) {
    stopQuickAudio();
    return;
  }
  stopQuickAudio();

  let dataUrl = sfxAudioCache.get(item.id);
  if (!dataUrl) {
    sfxLoadingId.value = item.id;
    try {
      const res = await store.generateAudio({
        provider: "local-sfx",
        kind: "sfx",
        preset: item.id,
        prompt: "",
        seed: 42,
        pitch: 1,
        duration_scale: 1,
        output_format: "wav",
      });
      if (res.ok === false) {
        throw new Error(String(res.error || "本地音效合成失败"));
      }
      const meta = res.meta as Record<string, unknown> | undefined;
      const first = Array.isArray(res.data) ? (res.data[0] as Record<string, unknown> | undefined) : undefined;
      const absFile = String(meta?.absFile || res.absFile || first?.file || meta?.file || "");
      if (!absFile) throw new Error("未返回可播放的音频文件");
      const preview = await store.readPreviewFile(absFile);
      dataUrl = preview.dataUrl;
      sfxAudioCache.set(item.id, dataUrl);
    } catch (cause) {
      Message.error(extractErrorMessage(cause));
      return;
    } finally {
      if (sfxLoadingId.value === item.id) sfxLoadingId.value = null;
    }
  }

  try {
    const audio = new Audio(dataUrl);
    activeAudio = audio;
    sfxPlayingId.value = item.id;
    audio.onended = () => {
      if (sfxPlayingId.value === item.id) sfxPlayingId.value = null;
      if (activeAudio === audio) activeAudio = null;
    };
    audio.onerror = () => {
      if (sfxPlayingId.value === item.id) sfxPlayingId.value = null;
      if (activeAudio === audio) activeAudio = null;
      Message.error("音频播放失败");
    };
    await audio.play();
  } catch (cause) {
    stopQuickAudio();
    Message.error(extractErrorMessage(cause));
  }
}

/* ---------- 会话操作 ---------- */

function shortConvId(id: string): string {
  if (id.length <= 16) return id;
  return `${id.slice(0, 8)}…${id.slice(-6)}`;
}

/** 判断会话是否为视频生成会话。 */
function isVideoSession(row: ConversationItem): boolean {
  return row.mediaType === "video" || Boolean(row.videoModel);
}

/** 将规范 Seedance 模型 ID 精简为卡片徽标短名。 */
function shortVideoModel(model?: string): string {
  const s = String(model || "").trim().toLowerCase();
  if (!s || s === "auto") return "";
  const map: Record<string, string> = {
    "seedance-2.0-mini": "2.0 Mini",
    "seedance-2.0-fast": "2.0 Fast",
    "seedance-2.0": "2.0",
    "seedance-2.5-flash": "2.5 Flash",
    "seedance-2.5": "2.5",
  };
  return map[s] || model || "";
}

/** 根据会话媒体类型构造测试台预填参数，自动切入生图或视频模式。 */
function buildContinuePrefill(row: ConversationItem): StudioPrefill {
  if (isVideoSession(row)) {
    return {
      mode: "video",
      conversationId: row.conversationId,
      accountId: row.accountId,
      accountLabel: row.accountLabel,
      model: row.videoModel || "auto",
      ratio: row.ratio || "auto",
      ...(typeof row.durationSec === "number" && row.durationSec >= 4 ? { durationSec: row.durationSec } : {}),
    };
  }
  return {
    mode: "image",
    conversationId: row.conversationId,
    accountId: row.accountId,
    accountLabel: row.accountLabel,
    ratio: row.ratio,
    transparent: row.transparent,
  };
}

const activeDetailIsVideo = computed(() => {
  const d = activeDetail.value;
  if (!d) return false;
  if ((d.videoCount ?? 0) > 0 || (d.videos?.length ?? 0) > 0) return true;
  return Boolean(d.ledger && isVideoSession(d.ledger));
});

function continueFromActiveDetail(): void {
  const d = activeDetail.value;
  if (!d) return;
  detailOpen.value = false;
  if (activeDetailIsVideo.value) {
    emit("openStudio", {
      mode: "video",
      conversationId: d.conversationId,
      accountId: d.accountId || d.ledger?.accountId,
      accountLabel: d.accountLabel || d.ledger?.accountLabel,
      model: d.ledger?.videoModel || "auto",
      ratio: d.ledger?.ratio || "auto",
      ...(typeof d.ledger?.durationSec === "number" && d.ledger.durationSec >= 4
        ? { durationSec: d.ledger.durationSec }
        : {}),
    });
    return;
  }
  emit("openStudio", {
    mode: "image",
    conversationId: d.conversationId,
    accountId: d.accountId || d.ledger?.accountId,
    accountLabel: d.accountLabel || d.ledger?.accountLabel,
    ratio: d.ledger?.ratio,
    transparent: d.ledger?.transparent,
  });
}

async function refreshSessions(live = true): Promise<void> {
  loadingSessions.value = true;
  try {
    const accId = sessionAccountFilter.value === "all" ? undefined : sessionAccountFilter.value;
    await store.loadConversations(60, live, accId);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    loadingSessions.value = false;
  }
}

async function openHistory(row: ConversationItem): Promise<void> {
  detailOpen.value = true;
  detailLoading.value = true;
  activeDetail.value = null;
  try {
    activeDetail.value = await store.readConversation(row.conversationId, 10, row.accountId);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
    detailOpen.value = false;
  } finally {
    detailLoading.value = false;
  }
}

async function copyId(val: string, label: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(val);
    Message.success(`${label}已复制`);
  } catch {
    Message.error("复制失败");
  }
}

onMounted(() => {
  void store.loadPresets();
  const canLive = Boolean(store.state?.worker.cdpAlive && store.state?.worker.loggedIn === true);
  void refreshSessions(canLive);
});

watch(
  () => store.state?.worker.loggedIn,
  (loggedIn, prev) => {
    if (loggedIn === true && prev !== true) {
      void refreshSessions(true);
    }
  },
);

onBeforeUnmount(() => {
  stopQuickAudio();
});
</script>

<template>
  <div class="dm-stack">
    <section class="dm-panel">
      <!-- 顶部单行分段切换 + 上下文微控件 -->
      <div class="dm-toolbar dm-toolbar--nowrap">
        <div class="dm-seg" role="tablist" aria-label="会话与预设视图">
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': subTab === 'sessions' }"
            @click="subTab = 'sessions'"
          >
            近期会话<span class="dm-seg__count">{{ store.conversations.length }}</span>
          </button>
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': subTab === 'voices' }"
            @click="subTab = 'voices'"
          >
            角色音色<span class="dm-seg__count">{{ store.voices.length }}</span>
          </button>
          <button
            type="button"
            class="dm-seg__btn"
            :class="{ 'is-active': subTab === 'sfx' }"
            @click="subTab = 'sfx'"
          >
            本地音效<span class="dm-seg__count">{{ store.sfxPresets.length }}</span>
          </button>
        </div>

        <div v-if="subTab === 'sessions'" class="dm-toolbar__group dm-toolbar__group--tight">
          <Tooltip content="刷新本地会话账本">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              :loading="loadingSessions"
              aria-label="刷新账本"
              @click="refreshSessions(false)"
            >
              刷新
            </Button>
          </Tooltip>
          <Tooltip content="从隔离豆包实时侧栏同步最新对话">
            <Button size="small" variant="soft" tone="neutral" :loading="loadingSessions" @click="refreshSessions(true)">
              <template #icon-before><RefreshCw :size="12" /></template>
              同步侧栏
            </Button>
          </Tooltip>
        </div>

        <div v-else-if="subTab === 'voices'" class="dm-toolbar__group dm-toolbar__group--tight">
          <div class="dm-search-mini">
            <Search :size="12" class="dm-search-mini__icon" />
            <Input
              v-model:value="voiceQuery"
              size="small"
              placeholder="搜角色 / 情绪..."
              clearable
            />
          </div>
        </div>

        <div v-else class="dm-toolbar__group dm-toolbar__group--tight">
          <span class="dm-hint dm-hide-narrow">零延迟直出 · 点左侧即听</span>
          <Button
            size="small"
            variant="soft"
            tone="neutral"
            @click="emit('openStudio', { mode: 'sfx' })"
          >
            <template #icon-before><SlidersHorizontal :size="12" /></template>
            自定义合成
          </Button>
        </div>
      </div>

      <!-- 1. 近期多轮会话账本：精致双层会话卡片列表（显示绑定账号，续接自动路由回原号） -->
      <template v-if="subTab === 'sessions'">
        <div v-if="poolAccounts.length > 1" class="dm-pill-bar" role="tablist" aria-label="按绑定账号筛选会话">
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': sessionAccountFilter === 'all' }"
            @click="sessionAccountFilter = 'all'; refreshSessions(false)"
          >
            全部账号 <span>{{ store.conversations.length }}</span>
          </button>
          <button
            v-for="acc in poolAccounts"
            :key="acc.id"
            type="button"
            class="dm-pill"
            :class="{ 'is-active': sessionAccountFilter === acc.id }"
            @click="sessionAccountFilter = acc.id; refreshSessions(false)"
          >
            {{ acc.label }} <span>{{ acc.sessionCount }}</span>
          </button>
        </div>

        <p v-if="store.conversationsNote" class="dm-hint" style="margin: 0;">{{ store.conversationsNote }}</p>

        <div v-if="filteredConversations.length" class="dm-session-list">
          <article
            v-for="row in filteredConversations"
            :key="row.conversationId"
            class="dm-session-card"
          >
            <div
              class="dm-session-card__thumb"
              :class="{
                'is-video': isVideoSession(row),
                'is-transparent': !isVideoSession(row) && row.transparent,
              }"
            >
              <Video v-if="isVideoSession(row)" :size="16" />
              <ImageIcon v-else :size="16" />
            </div>

            <div class="dm-session-card__body">
              <div class="dm-session-card__title-row">
                <strong class="dm-ellipsis">{{ row.title || "未命名对话" }}</strong>
                <Tooltip
                  v-if="row.accountLabel || row.accountId"
                  :content="`已强绑定账号：${row.accountLabel || row.accountId}${row.cdpPort ? ` (CDP :${row.cdpPort})` : ''}，续接时自动路由回该号`"
                >
                  <span class="dm-meta-chip is-blue">
                    {{ row.accountLabel || row.accountId }}
                  </span>
                </Tooltip>
                <span v-if="isVideoSession(row)" class="dm-meta-chip is-teal">视频</span>
                <span v-if="isVideoSession(row) && shortVideoModel(row.videoModel)" class="dm-meta-chip">
                  {{ shortVideoModel(row.videoModel) }}
                </span>
                <span v-if="isVideoSession(row) && row.durationSec" class="dm-meta-chip">
                  {{ row.durationSec }}s
                </span>
                <span v-if="row.status === 'awaiting_confirmation'" class="dm-meta-chip is-amber">待确认</span>
                <span v-else-if="row.status === 'rendering'" class="dm-meta-chip is-purple">渲染中</span>
                <span v-if="row.ratio" class="dm-meta-chip">{{ row.ratio }}</span>
                <span v-if="!isVideoSession(row) && row.transparent" class="dm-meta-chip is-cyan">透明底</span>
                <span v-if="row.turnCount && row.turnCount > 1" class="dm-meta-chip">{{ row.turnCount }} 轮</span>
              </div>

              <p class="dm-session-card__prompt">
                {{ row.lastPrompt || "暂无提示词摘要" }}
              </p>

              <div class="dm-session-card__foot">
                <Tooltip :content="`点击复制完整 ID：${row.conversationId}`">
                  <button
                    type="button"
                    class="dm-id-chip"
                    @click="copyId(row.conversationId, '会话 ID')"
                  >
                    <code>{{ shortConvId(row.conversationId) }}</code>
                    <Copy :size="10" />
                  </button>
                </Tooltip>
                <span class="dm-table-foot__sep">·</span>
                <span class="dm-hint dm-mono">{{ formatShortTime(row.updatedAt) }}</span>
              </div>
            </div>

            <div class="dm-session-card__actions">
              <Button size="small" variant="text" tone="neutral" @click="openHistory(row)">
                <template #icon-before><MessageSquareText :size="12" /></template>
                历史
              </Button>
              <Button
                size="small"
                variant="soft"
                tone="brand"
                @click="emit('openStudio', buildContinuePrefill(row))"
              >
                <template #icon-before>
                  <Video v-if="isVideoSession(row)" :size="12" />
                  <WandSparkles v-else :size="12" />
                </template>
                {{ row.status === "rendering" ? "回捞 / 续接" : row.status === "awaiting_confirmation" ? "去确认" : "续接" }}
              </Button>
            </div>
          </article>
        </div>

        <div v-else class="dm-empty-card">
          <span class="dm-empty-card__icon">
            <MessageSquareText :size="18" />
          </span>
          <strong class="dm-empty-card__title">暂无多轮生图会话</strong>
          <p class="dm-empty-card__desc">
            在「创作测试台」生成首张图片，或从隔离豆包同步实时侧栏后，即可在此查看历史记录并一键续接修图。
          </p>
          <div class="dm-empty-card__actions">
            <Button size="small" type="primary" @click="emit('openStudio', { mode: 'image' })">
              <template #icon-before><WandSparkles :size="12" /></template>
              去生成首张图
            </Button>
            <Button size="small" variant="soft" tone="neutral" :loading="loadingSessions" @click="refreshSessions(true)">
              <template #icon-before><RefreshCw :size="12" /></template>
              同步实时侧栏
            </Button>
          </div>
        </div>
      </template>

      <!-- 2. 14 套角色声优预设库：优雅双栏「声优名片」网格 -->
      <template v-else-if="subTab === 'voices'">
        <div class="dm-pill-bar" role="tablist" aria-label="音色分类">
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': voiceGroup === 'all' }"
            @click="voiceGroup = 'all'"
          >
            全部 <span>{{ voiceGroupCounts.all }}</span>
          </button>
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': voiceGroup === 'atelier' }"
            @click="voiceGroup = 'atelier'"
          >
            工坊盒灵 <span>{{ voiceGroupCounts.atelier }}</span>
          </button>
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': voiceGroup === 'fans' }"
            @click="voiceGroup = 'fans'"
          >
            星梦粉丝 <span>{{ voiceGroupCounts.fans }}</span>
          </button>
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': voiceGroup === 'story' }"
            @click="voiceGroup = 'story'"
          >
            旁白访客 <span>{{ voiceGroupCounts.story }}</span>
          </button>
        </div>

        <div v-if="filteredVoices.length" class="dm-voice-grid">
          <article v-for="{ item, vis } in filteredVoices" :key="item.id" class="dm-voice-card">
            <div class="dm-voice-card__head">
              <span class="dm-avatar" :class="`is-${vis.tone}`">{{ vis.badgeChar }}</span>
              <div class="dm-voice-card__id">
                <strong class="dm-ellipsis">{{ vis.title }}</strong>
                <span class="dm-ellipsis">
                  {{ vis.roleTag || vis.genderLabel }}
                </span>
              </div>
              <Tooltip content="带入创作测试台试听配音">
                <button
                  type="button"
                  class="dm-voice-card__play"
                  @click="emit('openStudio', { mode: 'voice', voice: item.id })"
                >
                  <Play :size="11" />
                  <span>试听</span>
                </button>
              </Tooltip>
            </div>

            <p v-if="item.persona" class="dm-voice-card__persona">{{ item.persona }}</p>

            <div class="dm-voice-card__foot">
              <div class="dm-voice-card__tags">
                <span class="dm-meta-chip">{{ vis.genderLabel }}</span>
                <span
                  v-for="emo in vis.emotions"
                  :key="emo"
                  class="dm-meta-chip"
                  :class="`is-${vis.tone}`"
                >
                  {{ emo }}
                </span>
              </div>
              <Tooltip :content="`点击复制预设 ID（Speaker：${item.speakerId}）`">
                <button
                  type="button"
                  class="dm-id-chip"
                  @click="copyId(item.id, '音色预设 ID')"
                >
                  <code>{{ item.id }}</code>
                  <Copy :size="10" />
                </button>
              </Tooltip>
            </div>
          </article>
        </div>

        <div v-else class="dm-empty-card">
          <span class="dm-empty-card__icon">
            <Volume2 :size="18" />
          </span>
          <strong class="dm-empty-card__title">
            {{ store.voices.length ? "没有匹配的音色预设" : "正在加载角色音色预设…" }}
          </strong>
          <p v-if="store.voices.length" class="dm-empty-card__desc">
            试试清空搜索关键词或切换到「全部」分类查看全部 {{ store.voices.length }} 套官方精品音色。
          </p>
        </div>
      </template>

      <!-- 3. 15 套离线物理建模 SFX 预设库：拟音波形卡片 + 一键就地秒播 -->
      <template v-else>
        <div class="dm-pill-bar" role="tablist" aria-label="音效分类">
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': sfxGroup === 'all' }"
            @click="sfxGroup = 'all'"
          >
            全部 <span>{{ sfxGroupCounts.all }}</span>
          </button>
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': sfxGroup === 'box' }"
            @click="sfxGroup = 'box'"
          >
            拆盒拟音 <span>{{ sfxGroupCounts.box }}</span>
          </button>
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': sfxGroup === 'rarity' }"
            @click="sfxGroup = 'rarity'"
          >
            出货华彩 <span>{{ sfxGroupCounts.rarity }}</span>
          </button>
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': sfxGroup === 'ui' }"
            @click="sfxGroup = 'ui'"
          >
            界面交互 <span>{{ sfxGroupCounts.ui }}</span>
          </button>
          <button
            type="button"
            class="dm-pill"
            :class="{ 'is-active': sfxGroup === 'reward' }"
            @click="sfxGroup = 'reward'"
          >
            奖励升级 <span>{{ sfxGroupCounts.reward }}</span>
          </button>
        </div>

        <div v-if="filteredSfx.length" class="dm-sfx-grid">
          <article
            v-for="{ item, meta } in filteredSfx"
            :key="item.id"
            class="dm-sfx-card"
            :class="{ 'is-playing': sfxPlayingId === item.id }"
          >
            <Tooltip :content="sfxPlayingId === item.id ? '停止播放' : '本地合成并立即试听'">
              <button
                type="button"
                class="dm-sfx-play"
                :class="[`is-${meta.tone}`, { 'is-playing': sfxPlayingId === item.id }]"
                :disabled="sfxLoadingId === item.id"
                :aria-label="`试听 ${meta.title}`"
                @click="playQuickSfx(item)"
              >
                <Loader2 v-if="sfxLoadingId === item.id" :size="14" class="dm-spin" />
                <Square v-else-if="sfxPlayingId === item.id" :size="11" fill="currentColor" />
                <Play v-else :size="13" fill="currentColor" style="margin-left: 1px;" />
              </button>
            </Tooltip>

            <div class="dm-sfx-card__body">
              <div class="dm-sfx-card__top">
                <div class="dm-sfx-card__titles">
                  <strong class="dm-ellipsis">{{ meta.title }}</strong>
                  <span class="dm-meta-chip" :class="`is-${meta.tone}`">{{ meta.groupLabel }}</span>
                </div>
                <div class="dm-sfx-card__tools">
                  <span class="dm-wave" :class="[`is-${meta.tone}`, { 'is-active': sfxPlayingId === item.id }]" aria-hidden="true">
                    <i v-for="(h, i) in meta.bars" :key="i" :style="{ '--bar-h': `${h}%` }" />
                  </span>
                  <Tooltip content="在创作测试台调参（变调 / 时长 / 随机种子）">
                    <button
                      type="button"
                      class="dm-icon-btn"
                      :aria-label="`调参 ${item.id}`"
                      @click="emit('openStudio', { mode: 'sfx', sfxPreset: item.id })"
                    >
                      <SlidersHorizontal :size="12" />
                    </button>
                  </Tooltip>
                </div>
              </div>

              <p class="dm-sfx-card__desc">{{ item.description }}</p>

              <div class="dm-sfx-card__foot">
                <Tooltip content="点击复制音效预设 ID">
                  <button type="button" class="dm-id-chip" @click="copyId(item.id, '音效 ID')">
                    <code>{{ item.id }}</code>
                    <Copy :size="10" />
                  </button>
                </Tooltip>
              </div>
            </div>
          </article>
        </div>

        <div v-else class="dm-empty-card">
          <span class="dm-empty-card__icon">
            <Volume2 :size="18" />
          </span>
          <strong class="dm-empty-card__title">正在加载本地音效预设…</strong>
        </div>
      </template>
    </section>

    <!-- 对话历史详情抽屉 -->
    <Drawer
      v-model:visible="detailOpen"
      :title="activeDetail?.conversationTitle || '会话历史详情'"
      :width="'min(600px, 100vw)'"
      :footer="false"
      unmount-on-close
    >
      <div v-if="detailLoading" class="dm-hint">正在从豆包工位读取对话历史...</div>
      <div v-else-if="activeDetail" class="dm-stack">
        <div class="dm-toolbar">
          <div class="dm-toolbar__group">
            <code class="dm-mono dm-hint">ID: {{ activeDetail.conversationId }}</code>
            <Tag v-if="activeDetail.accountLabel || activeDetail.accountId" size="small" color="blue">
              绑定：{{ activeDetail.accountLabel || activeDetail.accountId }}
              <template v-if="activeDetail.cdpPort"> (:{{ activeDetail.cdpPort }})</template>
            </Tag>
            <Tag v-if="activeDetail.videoCount && activeDetail.videoCount > 0" size="small" color="cyan">
              {{ activeDetail.videoCount }} 条视频
            </Tag>
          </div>
          <Button
            size="small"
            type="primary"
            @click="continueFromActiveDetail"
          >
            <template #icon-before>
              <Video v-if="activeDetailIsVideo" :size="12" />
              <WandSparkles v-else :size="12" />
            </template>
            {{ activeDetailIsVideo ? "在此会话继续生成视频" : "在此会话继续修图 / 追问" }}
          </Button>
        </div>

        <div
          v-for="(m, idx) in activeDetail.messages"
          :key="idx"
          class="dm-chat-msg"
          :class="{ 'is-user': m.role === 'user' }"
        >
          <div class="dm-chat-msg__role">
            <span>{{ m.role === "user" ? "用户指令" : "豆包回复" }}</span>
            <Tag v-if="m.imageCount && m.imageCount > 0" size="small" color="blue">
              {{ m.imageCount }} 张图
            </Tag>
            <Tag v-if="m.videoCount && m.videoCount > 0" size="small" color="cyan">
              {{ m.videoCount }} 条视频
            </Tag>
          </div>
          <p class="dm-chat-msg__text">{{ m.text || (m.videoCount ? "（视频消息）" : "（图片消息）") }}</p>
        </div>
      </div>
    </Drawer>
  </div>
</template>
