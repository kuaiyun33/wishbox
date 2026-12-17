<script setup lang="ts">
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiInputNumber as InputNumber,
  VuiSelect as Select,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTextarea as Textarea,
} from "vueui";
import { Alert, Drawer, Message } from "../shared/account-controls";
import { Check, Download, FolderOpen, ImagePlus, Play, Sparkles, X } from "@lucide/vue";
import { computed, reactive, ref, watch } from "vue";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { StudioMode, StudioPrefill } from "../../types/doubaoMedia";
import { doubaoAccountBadge, extractErrorMessage, formatBytes } from "./format";

const props = defineProps<{
  visible: boolean;
  prefill: StudioPrefill;
}>();

const emit = defineEmits<{
  "update:visible": [value: boolean];
}>();

const store = useDoubaoMediaStore();
const mode = ref<StudioMode>("image");
const running = ref(false);
const errorMsg = ref("");
const resultMeta = ref<Record<string, unknown> | null>(null);
const previewDataUrl = ref("");
const previewMime = ref("");
const previewFilePath = ref("");
const previewBytes = ref(0);

const imgForm = reactive({
  prompt: "",
  ratio: "1:1",
  size: "",
  background: "auto",
  conversationId: "",
  accountId: "",
  expectImage: true,
  urhoxSrgb: false,
  refs: [] as string[],
});

const videoForm = reactive({
  prompt: "",
  model: "seedance-2.0-mini",
  ratio: "16:9",
  durationSec: 5,
  conversationId: "",
  accountId: "",
  autoConfirm: true,
  preferUnwatermarked: true,
  refs: [] as string[],
});

const prefillBound = ref<{ conversationId: string; accountLabel: string }>({
  conversationId: "",
  accountLabel: "",
});

const audioForm = reactive({
  kind: "music",
  prompt: "",
  durationSec: 15,
  instrumental: true,
  loopCrossfade: 0,
  lufs: -14,
  format: "wav",
});

const voiceForm = reactive({
  text: "",
  voice: "atelier_host",
  customSpeaker: "",
  emotion: "",
  provider: "auto",
  speed: 1.0,
  lufs: -12,
  format: "wav",
});

const sfxForm = reactive({
  preset: "box_open_pop",
  prompt: "",
  seed: 42,
  pitch: 1.0,
  durationScale: 1.0,
  format: "wav",
});

const ratioOptions = [
  { value: "1:1", label: "1:1（正方形）" },
  { value: "3:4", label: "3:4（竖版立绘）" },
  { value: "4:3", label: "4:3（横版插画）" },
  { value: "9:16", label: "9:16（手机全屏）" },
  { value: "16:9", label: "16:9（宽屏壁纸）" },
  { value: "2:3", label: "2:3" },
  { value: "3:2", label: "3:2" },
];

const videoModelOptions = [
  { value: "auto", label: "自动（使用账号当前默认免费模型）" },
  { value: "seedance-2.0-mini", label: "Seedance 2.0 Mini（免费 · 日常生成）" },
  { value: "seedance-2.0-fast", label: "Seedance 2.0 Fast（免费 · 快速出片）" },
  { value: "seedance-2.0", label: "Seedance 2.0（需会员升级 · 2x 消耗）" },
  { value: "seedance-2.5-flash", label: "Seedance 2.5 Flash（需会员升级 · 2x 消耗）" },
  { value: "seedance-2.5", label: "Seedance 2.5（需会员升级 · 5x 消耗）" },
];

const videoRatioOptions = [
  { value: "auto", label: "自动" },
  { value: "16:9", label: "16:9（横屏电影）" },
  { value: "9:16", label: "9:16（竖屏短视频）" },
  { value: "1:1", label: "1:1（正方形）" },
  { value: "4:3", label: "4:3（标准横屏）" },
  { value: "3:4", label: "3:4（标准竖屏）" },
  { value: "21:9", label: "21:9（超宽银幕）" },
];

const bgOptions = [
  { value: "auto", label: "自动识别（按提示词联动）" },
  { value: "transparent", label: "透明背景（RGBA PNG）" },
  { value: "keep", label: "保留背景（不透明）" },
];

const audioKindOptions = [
  { value: "music", label: "背景音乐 BGM" },
  { value: "sfx", label: "拟真 Foley 音效" },
  { value: "auto", label: "自动" },
];

const voiceProviderOptions = [
  { value: "auto", label: "自动（优先 TTS 2.0，回退方舟）" },
  { value: "ark", label: "火山方舟 Seed-Audio-1.5" },
  { value: "tts2", label: "豆包语音合成 2.0" },
  { value: "tts3", label: "豆包语音合成 3.0" },
];

const formatOptions = computed(() => [
  { value: "wav", label: "WAV（无损 / 零依赖）" },
  { value: "mp3", label: store.state?.env.ffmpegReady ? "MP3 (192kbps)" : "MP3（无 ffmpeg 时回退）" },
  { value: "ogg", label: store.state?.env.ffmpegReady ? "OGG Vorbis" : "OGG（无 ffmpeg 时转 WAV）" },
]);

const voiceOptions = computed(() => [
  ...store.voices.map((v) => ({ value: v.id, label: `${v.name} (${v.id})` })),
  { value: "__custom__", label: "自定义 Speaker ID..." },
]);

const sfxOptions = computed(() => [
  { value: "", label: "按描述词自动匹配" },
  ...store.sfxPresets.map((p) => ({ value: p.id, label: `${p.id} · ${p.description}` })),
]);

const followUpOptions = computed<string[]>(() => {
  const f = resultMeta.value?.followUp as { options?: unknown } | undefined;
  return Array.isArray(f?.options) ? f.options.map((x) => String(x)) : [];
});

const resultConversationId = computed(() => String(resultMeta.value?.conversationId ?? ""));
const resultAccountLabel = computed(() => {
  const top = resultMeta.value?.accountLabel;
  const nested = (resultMeta.value?.meta as Record<string, unknown> | undefined)?.accountLabel;
  const topId = resultMeta.value?.accountId;
  const nestedId = (resultMeta.value?.meta as Record<string, unknown> | undefined)?.accountId;
  return String(top || nested || topId || nestedId || "");
});
const resultAssistantReply = computed(() => String(resultMeta.value?.assistantReply ?? ""));
const resultWarning = computed(() => {
  const top = resultMeta.value?.warning;
  const nested = (resultMeta.value?.meta as Record<string, unknown> | undefined)?.warning;
  return String(top || nested || "");
});
const resultIsAwaitingConfirm = computed(() => resultMeta.value?.status === "awaiting_confirmation");
const resultFetchedExisting = computed(() => {
  const top = resultMeta.value?.fetchedExisting;
  const nested = (resultMeta.value?.meta as Record<string, unknown> | undefined)?.fetchedExisting;
  return Boolean(top || nested);
});
const resultStillRendering = computed(() => {
  if (resultMeta.value?.stillRendering === true) return true;
  const msg = errorMsg.value;
  return Boolean(msg && /后台渲染|云端渲染|download_existing|stillRendering/i.test(msg));
});
const resultVideoMeta = computed(() => {
  const r = resultMeta.value;
  if (!r) return null;
  const nested = r.meta as Record<string, unknown> | undefined;
  const first = Array.isArray(r.data) ? (r.data[0] as Record<string, unknown> | undefined) : undefined;
  const isVid =
    r.kind === "video" ||
    nested?.kind === "video" ||
    previewMime.value.startsWith("video/") ||
    r.status === "awaiting_confirmation";
  if (!isVid) return null;
  const width = Number(first?.width ?? nested?.width ?? r.width ?? 0) || 0;
  const height = Number(first?.height ?? nested?.height ?? r.height ?? 0) || 0;
  const rawDur = first?.duration_seconds ?? nested?.durationSec ?? r.durationSec;
  const durationSec = typeof rawDur === "number" && Number.isFinite(rawDur) && rawDur > 0 ? rawDur : null;
  const rawUnwm = first?.unwatermarked ?? nested?.unwatermarked ?? r.unwatermarked;
  const hasUnwmFlag = typeof rawUnwm === "boolean";
  const modelLabel = String(r.modelLabel || nested?.modelLabel || r.model || nested?.model || "").trim();
  return {
    modelLabel,
    resolution: width > 0 && height > 0 ? `${width}×${height}` : "",
    durationText: durationSec !== null ? `${Number(durationSec.toFixed(1))}s` : "",
    hasUnwmFlag,
    unwatermarked: Boolean(rawUnwm),
  };
});

const poolAccounts = computed(() => store.state?.accountPool?.accounts ?? []);
const accountOptions = computed(() => [
  { value: "", label: "自动轮询（按账号池策略）" },
  ...poolAccounts.value.map((acc) => {
    const badge = doubaoAccountBadge(acc);
    const suffix = acc.enabled && badge.type === "success" ? "" : ` · ${badge.text}`;
    return {
      value: acc.id,
      label: `${acc.label} (CDP ${acc.cdpPort}${suffix})`,
    };
  }),
]);

const resolvedBoundAccount = computed(() => {
  const cid = mode.value === "video" ? videoForm.conversationId.trim() : imgForm.conversationId.trim();
  if (!cid) return "";
  const hit = store.conversations.find((c) => c.conversationId === cid);
  if (hit && (hit.accountLabel || hit.accountId)) {
    return hit.accountLabel || hit.accountId || "";
  }
  if (prefillBound.value.conversationId === cid && prefillBound.value.accountLabel) {
    return prefillBound.value.accountLabel;
  }
  if (resultConversationId.value === cid && resultAccountLabel.value) {
    return resultAccountLabel.value;
  }
  return "";
});

watch(
  () => [props.visible, props.prefill] as const,
  ([vis, pre]) => {
    if (!vis) return;
    void store.loadPresets();
    mode.value = pre.mode || "image";
    errorMsg.value = "";
    if (pre.conversationId !== undefined) {
      if (mode.value === "video") videoForm.conversationId = pre.conversationId;
      else imgForm.conversationId = pre.conversationId;
    }
    if (pre.conversationId?.trim()) {
      imgForm.accountId = "";
      videoForm.accountId = "";
      prefillBound.value = {
        conversationId: pre.conversationId.trim(),
        accountLabel: pre.accountLabel || pre.accountId || "",
      };
    } else if (pre.conversationId !== undefined) {
      imgForm.accountId = pre.accountId ?? "";
      videoForm.accountId = pre.accountId ?? "";
      prefillBound.value = { conversationId: "", accountLabel: "" };
    } else if (pre.accountId !== undefined && !imgForm.conversationId.trim()) {
      imgForm.accountId = pre.accountId;
      videoForm.accountId = pre.accountId;
    }
    if (pre.ratio) {
      if (mode.value === "video") videoForm.ratio = pre.ratio;
      else imgForm.ratio = pre.ratio;
    }
    if (pre.model) videoForm.model = pre.model;
    if (typeof pre.durationSec === "number") videoForm.durationSec = Math.min(15, Math.max(4, Math.round(pre.durationSec)));
    if (typeof pre.transparent === "boolean") {
      imgForm.background = pre.transparent ? "transparent" : "keep";
    }
    if (pre.voice) voiceForm.voice = pre.voice;
    if (pre.sfxPreset) sfxForm.preset = pre.sfxPreset;
    if (pre.prompt) {
      if (mode.value === "image") imgForm.prompt = pre.prompt;
      else if (mode.value === "video") videoForm.prompt = pre.prompt;
      else if (mode.value === "audio") audioForm.prompt = pre.prompt;
      else if (mode.value === "voice") voiceForm.text = pre.prompt;
      else sfxForm.prompt = pre.prompt;
    }
  },
  { deep: true },
);

function resetPreview(): void {
  errorMsg.value = "";
  resultMeta.value = null;
  previewDataUrl.value = "";
  previewMime.value = "";
  previewFilePath.value = "";
  previewBytes.value = 0;
}

async function pickRefImages(target: "image" | "video" = "image"): Promise<void> {
  try {
    const picked = await openFileDialog({
      title: "选择参考图（支持多选，小于 64px 将自动等比放大防拒收）",
      multiple: true,
      filters: [{ name: "图片", extensions: ["png", "jpg", "jpeg", "webp", "bmp"] }],
    });
    if (!picked) return;
    const arr = Array.isArray(picked) ? picked : [picked];
    const bucket = target === "video" ? videoForm.refs : imgForm.refs;
    for (const p of arr) {
      if (p && !bucket.includes(p)) bucket.push(p);
    }
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

function removeRef(path: string, target: "image" | "video" = "image"): void {
  if (target === "video") {
    videoForm.refs = videoForm.refs.filter((r) => r !== path);
  } else {
    imgForm.refs = imgForm.refs.filter((r) => r !== path);
  }
}

function baseName(p: string): string {
  const parts = p.split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

async function loadPreview(filePath: string): Promise<void> {
  if (!filePath) return;
  previewFilePath.value = filePath;
  try {
    const res = await store.readPreviewFile(filePath);
    previewDataUrl.value = res.dataUrl;
    previewMime.value = res.mime;
    previewBytes.value = res.bytes;
  } catch {
    // 即使超出预览限制或路径在外部，仍保留文件路径与 Finder 打开按钮
  }
}

function extractResultFile(res: Record<string, unknown>): string {
  const meta = res.meta as Record<string, unknown> | undefined;
  const data = Array.isArray(res.data) ? (res.data[0] as Record<string, unknown> | undefined) : undefined;
  return String(meta?.absFile || res.absFile || data?.file || meta?.file || "");
}

async function handleRun(): Promise<void> {
  if (running.value) return;
  resetPreview();
  running.value = true;
  try {
    if (mode.value === "image") {
      if (!imgForm.prompt.trim()) {
        Message.warning("请输入提示词或续接指令");
        return;
      }
      const isContinue = imgForm.conversationId.trim().length > 0;
      const payload: Record<string, unknown> = {
        prompt: imgForm.prompt.trim(),
        ratio: imgForm.ratio,
        urhox_srgb: imgForm.urhoxSrgb,
      };
      if (imgForm.size.trim()) payload.size = imgForm.size.trim();
      if (imgForm.background !== "auto") payload.background = imgForm.background;
      if (imgForm.refs.length) payload.refs = [...imgForm.refs];
      // 仅新建对话时允许显式指定账号；续接对话始终由后端账本强绑定路由，避免手改会话 ID 误触发冲突
      if (!isContinue && imgForm.accountId.trim()) {
        payload.account_id = imgForm.accountId.trim();
      }

      const res = isContinue
        ? await store.continueConversation({
            ...payload,
            conversation_id: imgForm.conversationId.trim(),
            expect_image: imgForm.expectImage,
          })
        : await store.generateImage(payload);

      resultMeta.value = res;
      const syncBoundFromRes = () => {
        if (!res.conversationId) return;
        const cid = String(res.conversationId);
        imgForm.conversationId = cid;
        imgForm.accountId = "";
        const metaObj = res.meta as Record<string, unknown> | undefined;
        const label = String(res.accountLabel || metaObj?.accountLabel || res.accountId || metaObj?.accountId || "");
        if (label) {
          prefillBound.value = { conversationId: cid, accountLabel: label };
        }
      };
      if (res.ok === false) {
        errorMsg.value = String(res.error || "豆包未返回图片");
        syncBoundFromRes();
        return;
      }
      const file = extractResultFile(res);
      if (file) await loadPreview(file);
      syncBoundFromRes();
      Message.success(file ? `生成完成（${res.seconds ?? 0}s）` : "文字续接回复完成");
    } else if (mode.value === "video") {
      if (!videoForm.prompt.trim()) {
        Message.warning("请输入视频生成提示词或续接确认指令");
        return;
      }
      const isContinue = videoForm.conversationId.trim().length > 0;
      const payload: Record<string, unknown> = {
        prompt: videoForm.prompt.trim(),
        model: videoForm.model,
        ratio: videoForm.ratio,
        duration_seconds: videoForm.durationSec,
        auto_confirm: videoForm.autoConfirm,
        prefer_unwatermarked: videoForm.preferUnwatermarked,
      };
      if (videoForm.refs.length) payload.refs = [...videoForm.refs];
      if (!isContinue && videoForm.accountId.trim()) {
        payload.account_id = videoForm.accountId.trim();
      }
      if (isContinue) {
        payload.conversation_id = videoForm.conversationId.trim();
      }
      const res = await store.generateVideo(payload);
      resultMeta.value = res;
      if (res.conversationId) {
        const cid = String(res.conversationId);
        videoForm.conversationId = cid;
        videoForm.accountId = "";
        const metaObj = res.meta as Record<string, unknown> | undefined;
        const label = String(res.accountLabel || metaObj?.accountLabel || res.accountId || metaObj?.accountId || "");
        if (label) {
          prefillBound.value = { conversationId: cid, accountLabel: label };
        }
      }
      if (res.ok === false) {
        errorMsg.value = String(res.error || "豆包未返回视频");
        return;
      }
      if (res.status === "awaiting_confirmation") {
        Message.info("豆包已返回参数确认清单，可输入「确认开始生成」继续");
        return;
      }
      const file = extractResultFile(res);
      if (file) await loadPreview(file);
      Message.success(`视频生成完成（${res.seconds ?? 0}s）`);
    } else if (mode.value === "audio") {
      if (!audioForm.prompt.trim()) {
        Message.warning("请输入音乐或音效描述");
        return;
      }
      const res = await store.generateAudio({
        provider: "ark",
        kind: audioForm.kind,
        prompt: audioForm.prompt.trim(),
        duration_seconds: audioForm.durationSec,
        instrumental: audioForm.instrumental,
        loop_crossfade: audioForm.loopCrossfade,
        lufs: audioForm.lufs,
        output_format: audioForm.format,
      });
      resultMeta.value = res;
      if (res.ok === false) {
        errorMsg.value = String(res.error || "音频生成失败");
        return;
      }
      const file = extractResultFile(res);
      if (file) await loadPreview(file);
      Message.success(`音频生成完成（${res.seconds ?? 0}s）`);
    } else if (mode.value === "voice") {
      if (!voiceForm.text.trim()) {
        Message.warning("请输入角色配音台词");
        return;
      }
      const voiceId = voiceForm.voice === "__custom__" ? voiceForm.customSpeaker.trim() : voiceForm.voice;
      if (!voiceId) {
        Message.warning("请填写自定义 Speaker ID");
        return;
      }
      const res = await store.generateVoice({
        input: voiceForm.text.trim(),
        voice: voiceId,
        emotion: voiceForm.emotion.trim(),
        provider: voiceForm.provider,
        speed: voiceForm.speed,
        lufs: voiceForm.lufs,
        output_format: voiceForm.format,
      });
      resultMeta.value = res;
      if (res.ok === false) {
        errorMsg.value = String(res.error || "语音合成失败");
        return;
      }
      const file = extractResultFile(res);
      if (file) await loadPreview(file);
      Message.success(`配音合成完成（${res.seconds ?? 0}s）`);
    } else {
      if (!sfxForm.preset && !sfxForm.prompt.trim()) {
        Message.warning("请选择音效预设或输入描述词");
        return;
      }
      const res = await store.generateAudio({
        provider: "local-sfx",
        kind: "sfx",
        preset: sfxForm.preset,
        prompt: sfxForm.prompt.trim(),
        seed: sfxForm.seed,
        pitch: sfxForm.pitch,
        duration_scale: sfxForm.durationScale,
        output_format: sfxForm.format,
      });
      resultMeta.value = res;
      if (res.ok === false) {
        errorMsg.value = String(res.error || "本地音效合成失败");
        return;
      }
      const file = extractResultFile(res);
      if (file) await loadPreview(file);
      Message.success("本地物理建模音效已生成");
    }
  } catch (cause) {
    errorMsg.value = extractErrorMessage(cause);
  } finally {
    running.value = false;
  }
}

function applyFollowUp(text: string): void {
  if (mode.value === "video") videoForm.prompt = text;
  else imgForm.prompt = text;
}

/** 豆包返回参数确认清单后，一键填入确认指令并立即启动视频渲染。 */
async function handleQuickConfirmVideo(): Promise<void> {
  if (running.value) return;
  const cid = videoForm.conversationId.trim() || resultConversationId.value.trim();
  if (cid) videoForm.conversationId = cid;
  videoForm.prompt = "确认以上参数，请立即开始生成视频，无需再次确认。";
  await handleRun();
}

/** 零扣费回捞或继续等待当前视频会话已渲染成品（不发送新消息、不扣每日额度）。 */
async function handleFetchExistingVideo(): Promise<void> {
  if (running.value) return;
  const cid = videoForm.conversationId.trim() || resultConversationId.value.trim();
  if (!cid) {
    Message.warning("请先填写要回捞的豆包视频会话 ID");
    return;
  }
  resetPreview();
  running.value = true;
  try {
    const res = await store.generateVideo({
      conversation_id: cid,
      download_existing: true,
      prefer_unwatermarked: videoForm.preferUnwatermarked,
    });
    resultMeta.value = res;
    if (res.conversationId) {
      const nextCid = String(res.conversationId);
      videoForm.conversationId = nextCid;
      videoForm.accountId = "";
      const metaObj = res.meta as Record<string, unknown> | undefined;
      const label = String(res.accountLabel || metaObj?.accountLabel || res.accountId || metaObj?.accountId || "");
      if (label) {
        prefillBound.value = { conversationId: nextCid, accountLabel: label };
      }
    }
    if (res.ok === false) {
      errorMsg.value = String(res.error || "暂未检测到可回捞的视频成品");
      return;
    }
    const file = extractResultFile(res);
    if (file) await loadPreview(file);
    Message.success(`零扣费回捞成功（${res.seconds ?? 0}s）`);
  } catch (cause) {
    errorMsg.value = extractErrorMessage(cause);
  } finally {
    running.value = false;
  }
}
</script>

<template>
  <Drawer
    :visible="visible"
    title="创作测试台"
    :width="'min(660px, 100vw)'"
    :mask-closable="false"
    @update:visible="(v: boolean) => emit('update:visible', v)"
  >
    <div class="dm-stack dm-form-full">
      <div class="dm-seg" role="tablist" aria-label="创作模式">
        <button
          type="button"
          class="dm-seg__btn"
          :class="{ 'is-active': mode === 'image' }"
          @click="mode = 'image'; resetPreview()"
        >
          Seedream 生图
        </button>
        <button
          type="button"
          class="dm-seg__btn"
          :class="{ 'is-active': mode === 'video' }"
          @click="mode = 'video'; resetPreview()"
        >
          Seedance 视频
        </button>
        <button
          type="button"
          class="dm-seg__btn"
          :class="{ 'is-active': mode === 'sfx' }"
          @click="mode = 'sfx'; resetPreview()"
        >
          本地 SFX（秒出）
        </button>
        <button
          type="button"
          class="dm-seg__btn"
          :class="{ 'is-active': mode === 'audio' }"
          @click="mode = 'audio'; resetPreview()"
        >
          音乐 / 拟真音效
        </button>
        <button
          type="button"
          class="dm-seg__btn"
          :class="{ 'is-active': mode === 'voice' }"
          @click="mode = 'voice'; resetPreview()"
        >
          角色配音 TTS
        </button>
      </div>

      <!-- 1. Seedream 5.5 生图 / 续接 -->
      <Form v-if="mode === 'image'" layout="vertical" :model="imgForm">
        <FormItem label="提示词 / 修图指令">
          <Textarea
            v-model:value="imgForm.prompt"
            :rows="4"
            placeholder="例如：一只可爱的焦糖色可颂柴犬潮玩盲盒公仔，Q版微缩手办质感，柔光摄影棚，纯透明背景"
          />
        </FormItem>

        <div class="dm-form-grid">
          <FormItem label="画幅比例">
            <Select v-model:value="imgForm.ratio" :options="ratioOptions" />
          </FormItem>

          <FormItem label="背景模式（联动豆包 UI 开关）">
            <Select v-model:value="imgForm.background" :options="bgOptions" />
          </FormItem>

          <FormItem label="目标像素尺寸（可选，如 512x512）">
            <Input v-model:value="imgForm.size" placeholder="留空保留 2K+ 无水印原图尺寸" clearable />
          </FormItem>

          <FormItem label="续接会话 ID（留空开启全新对话）">
            <Input v-model:value="imgForm.conversationId" placeholder="可选，填入后在原会话内修图/追问" clearable />
          </FormItem>

          <FormItem
            v-if="!imgForm.conversationId.trim() && poolAccounts.length > 1"
            label="指定豆包账号（默认按账号池策略自动轮询）"
            class="dm-form-grid--full"
          >
            <Select v-model:value="imgForm.accountId" :options="accountOptions" />
          </FormItem>

          <FormItem
            v-else-if="imgForm.conversationId.trim() && (resolvedBoundAccount || poolAccounts.length > 1)"
            label="会话绑定账号"
            class="dm-form-grid--full"
            :content-flex="false"
          >
            <Tag v-if="resolvedBoundAccount" size="small" color="blue">
              已绑定：{{ resolvedBoundAccount }}
            </Tag>
            <template #extra>
              {{
                resolvedBoundAccount
                  ? "续接将强绑定路由回原账号，不跨号串话"
                  : "续接时将按本地会话账本或在线侧栏自动路由回原绑定账号"
              }}
            </template>
          </FormItem>
        </div>

        <FormItem label="参考图（可选，支持图生图 / 风格迁移）" :content-flex="false">
          <div class="dm-panel__actions">
            <Button size="small" variant="soft" tone="neutral" @click="pickRefImages('image')">
              <template #icon-before><ImagePlus :size="13" /></template>
              选择参考图
            </Button>
          </div>
          <div v-if="imgForm.refs.length" class="dm-ref-chips" style="margin-top: 8px;">
            <Tag v-for="r in imgForm.refs" :key="r" size="small" color="blue">
              {{ baseName(r) }}
              <X :size="11" style="cursor: pointer; margin-left: 4px;" @click="removeRef(r)" />
            </Tag>
          </div>
          <template #extra>
            小于 64px 自动放大至 ≥128px 防拒收，丢失自动重传 1 次
          </template>
        </FormItem>

        <div class="dm-toolbar">
          <div v-if="imgForm.conversationId.trim()" class="dm-toolbar__group">
            <Switch v-model:checked="imgForm.expectImage" />
            <span class="dm-hint">期待出图（关闭则为纯文字追问）</span>
          </div>
          <div class="dm-toolbar__group">
            <Switch v-model:checked="imgForm.urhoxSrgb" />
            <span class="dm-hint">附带 UrhoX sRGB XML 配置文件</span>
          </div>
        </div>
      </Form>

      <!-- 1.5 Seedance 视频生成 -->
      <Form v-else-if="mode === 'video'" layout="vertical" :model="videoForm">
        <FormItem label="视频提示词 / 确认指令">
          <Textarea
            v-model:value="videoForm.prompt"
            :rows="4"
            placeholder="例如：一片金黄色秋叶在微风中缓慢飘落到平静水面上，激起一圈轻柔涟漪，柔和自然光，电影质感"
          />
        </FormItem>

        <div class="dm-form-grid">
          <FormItem label="Seedance 模型">
            <Select v-model:value="videoForm.model" :options="videoModelOptions" />
          </FormItem>

          <FormItem label="画幅比例">
            <Select v-model:value="videoForm.ratio" :options="videoRatioOptions" />
          </FormItem>

          <FormItem label="视频时长（4–15 秒）">
            <InputNumber v-model:value="videoForm.durationSec" :min="4" :max="15" :step="1" />
          </FormItem>

          <FormItem label="续接会话 ID（留空开启新对话）">
            <Input v-model:value="videoForm.conversationId" placeholder="可选，用于参数确认或同会话再生成" clearable />
          </FormItem>

          <FormItem
            v-if="!videoForm.conversationId.trim() && poolAccounts.length > 1"
            label="指定豆包账号（默认按账号池策略自动轮询）"
            class="dm-form-grid--full"
          >
            <Select v-model:value="videoForm.accountId" :options="accountOptions" />
          </FormItem>

          <FormItem
            v-else-if="videoForm.conversationId.trim() && (resolvedBoundAccount || poolAccounts.length > 1)"
            label="会话绑定账号"
            class="dm-form-grid--full"
            :content-flex="false"
          >
            <Tag v-if="resolvedBoundAccount" size="small" color="blue">
              已绑定：{{ resolvedBoundAccount }}
            </Tag>
            <template #extra>
              {{
                resolvedBoundAccount
                  ? "续接与零扣费回捞将强绑定路由回原账号，不跨号串话"
                  : "续接与回捞时将按本地会话账本或在线侧栏自动路由回原绑定账号"
              }}
            </template>
          </FormItem>
        </div>

        <FormItem label="参考图 / 首尾帧（可选，支持图生视频）" :content-flex="false">
          <div class="dm-panel__actions">
            <Button size="small" variant="soft" tone="neutral" @click="pickRefImages('video')">
              <template #icon-before><ImagePlus :size="13" /></template>
              选择参考图
            </Button>
          </div>
          <div v-if="videoForm.refs.length" class="dm-ref-chips" style="margin-top: 8px;">
            <Tag v-for="r in videoForm.refs" :key="r" size="small" color="blue">
              {{ baseName(r) }}
              <X :size="11" style="cursor: pointer; margin-left: 4px;" @click="removeRef(r, 'video')" />
            </Tag>
          </div>
          <template #extra>
            云端渲染通常耗时 1–4 分钟，优先提取无水印 MP4
          </template>
        </FormItem>

        <div class="dm-toolbar">
          <div class="dm-toolbar__group">
            <Switch v-model:checked="videoForm.autoConfirm" />
            <span class="dm-hint">自动确认豆包参数清单</span>
          </div>
          <div class="dm-toolbar__group">
            <Switch v-model:checked="videoForm.preferUnwatermarked" />
            <span class="dm-hint">优先下载无水印原片</span>
          </div>
        </div>
      </Form>

      <!-- 2. 本地 SFX 合成 -->
      <Form v-else-if="mode === 'sfx'" layout="vertical" :model="sfxForm">
        <FormItem label="内置物理建模配方（15 套）">
          <Select v-model:value="sfxForm.preset" :options="sfxOptions" searchable />
        </FormItem>
        <FormItem label="自由中英文描述（自动匹配配方与明亮/低沉/快慢修饰）">
          <Input v-model:value="sfxForm.prompt" placeholder="例如：清脆明亮的隐藏款大奖开盒声" clearable />
        </FormItem>
        <div class="dm-form-grid">
          <FormItem label="随机种子 (Seed)">
            <InputNumber v-model:value="sfxForm.seed" :min="1" :max="999999" :step="1" />
          </FormItem>
          <FormItem label="输出格式">
            <Select v-model:value="sfxForm.format" :options="formatOptions" />
          </FormItem>
          <FormItem label="音高倍率 (Pitch)">
            <InputNumber v-model:value="sfxForm.pitch" :min="0.5" :max="2.0" :step="0.05" />
          </FormItem>
          <FormItem label="时长倍率">
            <InputNumber v-model:value="sfxForm.durationScale" :min="0.4" :max="2.5" :step="0.05" />
          </FormItem>
        </div>
      </Form>

      <!-- 3. 火山方舟音乐 / 拟真音效 -->
      <Form v-else-if="mode === 'audio'" layout="vertical" :model="audioForm">
        <FormItem label="音频提示词">
          <Textarea
            v-model:value="audioForm.prompt"
            :rows="3"
            placeholder="例如：温暖治愈的八音盒与原声吉他午后咖啡馆华尔兹，轻快放松"
          />
        </FormItem>
        <div class="dm-form-grid">
          <FormItem label="生成类型">
            <Select v-model:value="audioForm.kind" :options="audioKindOptions" />
          </FormItem>
          <FormItem label="输出格式">
            <Select v-model:value="audioForm.format" :options="formatOptions" />
          </FormItem>
          <FormItem label="目标时长（秒，0 为自动）">
            <InputNumber v-model:value="audioForm.durationSec" :min="0" :max="120" :step="1" />
          </FormItem>
          <FormItem label="目标响度 (LUFS)">
            <InputNumber v-model:value="audioForm.lufs" :min="-28" :max="0" :step="1" />
          </FormItem>
          <FormItem label="无缝循环交叉淡化（秒，需 FFmpeg）">
            <InputNumber v-model:value="audioForm.loopCrossfade" :min="0" :max="8" :step="0.5" />
          </FormItem>
          <FormItem label="纯器乐无人声">
            <Switch v-model:checked="audioForm.instrumental" />
          </FormItem>
        </div>
      </Form>

      <!-- 4. 角色配音 TTS -->
      <Form v-else layout="vertical" :model="voiceForm">
        <FormItem label="配音台词">
          <Textarea v-model:value="voiceForm.text" :rows="3" placeholder="例如：欢迎光临随心百宝工坊，今天想拆哪一个惊喜盲盒呀？" />
        </FormItem>
        <div class="dm-form-grid">
          <FormItem label="角色声优预设">
            <Select v-model:value="voiceForm.voice" :options="voiceOptions" searchable />
          </FormItem>
          <FormItem label="合成通道">
            <Select v-model:value="voiceForm.provider" :options="voiceProviderOptions" />
          </FormItem>
          <FormItem v-if="voiceForm.voice === '__custom__'" label="自定义 Speaker ID" class="dm-form-grid--full">
            <Input v-model:value="voiceForm.customSpeaker" placeholder="例如：zh_female_tianmeitaozi_uranus_bigtts" />
          </FormItem>
          <FormItem label="情绪表演指令（留空用预设默认）">
            <Input v-model:value="voiceForm.emotion" placeholder="如：俏皮惊喜、温柔治愈" clearable />
          </FormItem>
          <FormItem label="输出格式">
            <Select v-model:value="voiceForm.format" :options="formatOptions" />
          </FormItem>
          <FormItem label="语速（TTS 2/3 生效）">
            <InputNumber v-model:value="voiceForm.speed" :min="0.5" :max="2.0" :step="0.1" />
          </FormItem>
          <FormItem label="目标响度 (LUFS)">
            <InputNumber v-model:value="voiceForm.lufs" :min="-28" :max="0" :step="1" />
          </FormItem>
        </div>
      </Form>

      <!-- 错误与降级警告 -->
      <Alert v-if="errorMsg" type="error">
        <div class="dm-alert-row">
          <span>{{ errorMsg }}</span>
          <Button
            v-if="mode === 'video' && resultStillRendering && (videoForm.conversationId.trim() || resultConversationId)"
            size="small"
            variant="soft"
            tone="brand"
            :loading="running"
            @click="handleFetchExistingVideo"
          >
            <template #icon-before><Download :size="12" /></template>
            零扣费回捞 / 继续等待成品
          </Button>
        </div>
      </Alert>
      <Alert v-if="resultWarning" type="info">{{ resultWarning }}</Alert>

      <!-- 实时结果预览 -->
      <div v-if="previewDataUrl || resultAssistantReply || previewFilePath" class="dm-preview-box">
        <div class="dm-toolbar">
          <div class="dm-toolbar__group">
            <Tag size="small" :color="resultIsAwaitingConfirm ? 'orange' : 'green'">
              {{ resultIsAwaitingConfirm ? "待确认参数" : resultFetchedExisting ? "回捞结果" : "生成结果" }}
            </Tag>
            <Tag v-if="resultFetchedExisting" size="small" color="cyan">零扣费回捞</Tag>
            <Tag v-if="resultVideoMeta?.modelLabel" size="small" color="blue">{{ resultVideoMeta.modelLabel }}</Tag>
            <Tag v-if="resultVideoMeta?.resolution" size="small">{{ resultVideoMeta.resolution }}</Tag>
            <Tag v-if="resultVideoMeta?.durationText" size="small">{{ resultVideoMeta.durationText }}</Tag>
            <Tag
              v-if="resultVideoMeta?.hasUnwmFlag && !resultIsAwaitingConfirm"
              size="small"
              :color="resultVideoMeta.unwatermarked ? 'green' : 'orange'"
            >
              {{ resultVideoMeta.unwatermarked ? "无水印" : "含水印" }}
            </Tag>
            <Tag v-if="resultAccountLabel" size="small" color="blue">账号：{{ resultAccountLabel }}</Tag>
            <span v-if="previewBytes" class="dm-hint dm-mono">{{ formatBytes(previewBytes) }}</span>
            <code v-if="resultConversationId" class="dm-hint dm-mono">会话 #{{ resultConversationId }}</code>
          </div>
          <div class="dm-toolbar__group dm-toolbar__group--tight">
            <Button
              v-if="mode === 'video' && resultIsAwaitingConfirm"
              size="small"
              type="primary"
              :loading="running"
              @click="handleQuickConfirmVideo"
            >
              <template #icon-before><Check :size="12" /></template>
              一键确认并立即生成
            </Button>
            <Button
              v-if="previewFilePath"
              size="small"
              variant="soft"
              tone="neutral"
              @click="store.openTarget('reveal', previewFilePath)"
            >
              <template #icon-before><FolderOpen :size="12" /></template>
              在 Finder 显示
            </Button>
          </div>
        </div>

        <div v-if="previewDataUrl && previewMime.startsWith('image/')" class="dm-checkerboard">
          <img :src="previewDataUrl" alt="豆包生成图片预览" />
        </div>

        <video
          v-else-if="previewDataUrl && previewMime.startsWith('video/')"
          :src="previewDataUrl"
          controls
          playsinline
          style="width: 100%; max-height: 360px; border-radius: 10px; background: #000;"
        />

        <audio
          v-else-if="previewDataUrl && previewMime.startsWith('audio/')"
          class="dm-audio-player"
          :src="previewDataUrl"
          controls
          autoplay
        />

        <div v-if="resultAssistantReply" class="dm-hint" style="white-space: pre-wrap;">
          豆包回复：{{ resultAssistantReply }}
        </div>

        <div v-if="followUpOptions.length" class="dm-followup-list">
          <span class="dm-hint">快捷续接：</span>
          <Button
            v-for="(opt, idx) in followUpOptions"
            :key="idx"
            size="small"
            variant="soft"
            tone="neutral"
            @click="applyFollowUp(opt)"
          >
            {{ opt }}
          </Button>
        </div>

        <code v-if="previewFilePath" class="dm-mono dm-hint" style="word-break: break-all;">
          {{ previewFilePath }}
        </code>
      </div>
    </div>

    <template #footer>
      <Button type="primary" :loading="running" data-testid="dm-studio-run" @click="handleRun">
        <template #icon-before>
          <Play v-if="mode === 'sfx'" :size="13" />
          <Sparkles v-else :size="13" />
        </template>
        {{
          running
            ? "生成中，请稍候..."
            : mode === "image"
              ? imgForm.conversationId.trim()
                ? "发送续接指令"
                : "开始生图"
              : mode === "video"
                ? videoForm.conversationId.trim()
                  ? "确认 / 续生成视频"
                  : "开始生成视频"
                : mode === "sfx"
                ? "立即合成并试听"
                : mode === "audio"
                  ? "生成音频"
                  : "合成配音"
        }}
      </Button>
      <Button
        v-if="mode === 'video' && videoForm.conversationId.trim()"
        variant="soft"
        tone="neutral"
        :disabled="running"
        @click="handleFetchExistingVideo"
      >
        <template #icon-before><Download :size="13" /></template>
        零扣费回捞成品
      </Button>
      <Button variant="soft" tone="neutral" :disabled="running" @click="emit('update:visible', false)">
        关闭
      </Button>
    </template>
  </Drawer>
</template>
