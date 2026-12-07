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
import { FolderOpen, ImagePlus, Play, Sparkles, X } from "@lucide/vue";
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
  const cid = imgForm.conversationId.trim();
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
    if (pre.conversationId !== undefined) imgForm.conversationId = pre.conversationId;
    if (pre.conversationId?.trim()) {
      imgForm.accountId = "";
      prefillBound.value = {
        conversationId: pre.conversationId.trim(),
        accountLabel: pre.accountLabel || pre.accountId || "",
      };
    } else if (pre.conversationId !== undefined) {
      imgForm.accountId = pre.accountId ?? "";
      prefillBound.value = { conversationId: "", accountLabel: "" };
    } else if (pre.accountId !== undefined && !imgForm.conversationId.trim()) {
      imgForm.accountId = pre.accountId;
    }
    if (pre.ratio) imgForm.ratio = pre.ratio;
    if (typeof pre.transparent === "boolean") {
      imgForm.background = pre.transparent ? "transparent" : "keep";
    }
    if (pre.voice) voiceForm.voice = pre.voice;
    if (pre.sfxPreset) sfxForm.preset = pre.sfxPreset;
    if (pre.prompt) {
      if (mode.value === "image") imgForm.prompt = pre.prompt;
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

async function pickRefImages(): Promise<void> {
  try {
    const picked = await openFileDialog({
      title: "选择参考图（支持多选，小于 64px 将自动等比放大防拒收）",
      multiple: true,
      filters: [{ name: "图片", extensions: ["png", "jpg", "jpeg", "webp", "bmp"] }],
    });
    if (!picked) return;
    const arr = Array.isArray(picked) ? picked : [picked];
    for (const p of arr) {
      if (p && !imgForm.refs.includes(p)) imgForm.refs.push(p);
    }
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

function removeRef(path: string): void {
  imgForm.refs = imgForm.refs.filter((r) => r !== path);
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
  imgForm.prompt = text;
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
          >
            <div class="dm-toolbar__group">
              <Tag v-if="resolvedBoundAccount" size="small" color="blue">
                已绑定：{{ resolvedBoundAccount }}
              </Tag>
              <span class="dm-hint">
                {{
                  resolvedBoundAccount
                    ? "续接将强绑定路由回原账号，不跨号串话"
                    : "续接时将按本地会话账本或在线侧栏自动路由回原绑定账号"
                }}
              </span>
            </div>
          </FormItem>
        </div>

        <FormItem label="参考图（可选，支持图生图 / 风格迁移）">
          <div class="dm-panel__actions">
            <Button size="small" variant="soft" tone="neutral" @click="pickRefImages">
              <template #icon-before><ImagePlus :size="13" /></template>
              选择参考图
            </Button>
            <span class="dm-hint">小于 64px 自动放大至 ≥128px 防拒收，丢失自动重传 1 次</span>
          </div>
          <div v-if="imgForm.refs.length" class="dm-ref-chips">
            <Tag v-for="r in imgForm.refs" :key="r" size="small" color="blue">
              {{ baseName(r) }}
              <X :size="11" style="cursor: pointer; margin-left: 4px;" @click="removeRef(r)" />
            </Tag>
          </div>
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
      <Alert v-if="errorMsg" type="error">{{ errorMsg }}</Alert>
      <Alert v-if="resultWarning" type="info">{{ resultWarning }}</Alert>

      <!-- 实时结果预览 -->
      <div v-if="previewDataUrl || resultAssistantReply || previewFilePath" class="dm-preview-box">
        <div class="dm-toolbar">
          <div class="dm-toolbar__group">
            <Tag size="small" color="green">生成结果</Tag>
            <Tag v-if="resultAccountLabel" size="small" color="blue">账号：{{ resultAccountLabel }}</Tag>
            <span v-if="previewBytes" class="dm-hint dm-mono">{{ formatBytes(previewBytes) }}</span>
            <code v-if="resultConversationId" class="dm-hint dm-mono">会话 #{{ resultConversationId }}</code>
          </div>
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

        <div v-if="previewDataUrl && previewMime.startsWith('image/')" class="dm-checkerboard">
          <img :src="previewDataUrl" alt="豆包生成图片预览" />
        </div>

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
              : mode === "sfx"
                ? "立即合成并试听"
                : mode === "audio"
                  ? "生成音频"
                  : "合成配音"
        }}
      </Button>
      <Button variant="soft" tone="neutral" :disabled="running" @click="emit('update:visible', false)">
        关闭
      </Button>
    </template>
  </Drawer>
</template>
