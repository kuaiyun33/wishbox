<script setup lang="ts">
import { notify } from "../../utils/notify";
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRoute } from "vue-router";
import { useSettingsStore } from "../../stores/settings";
import { toMessage, useSnaptransStore } from "../../stores/snaptrans";
import type { EncodedImage, GetTextType, RegionImage, SelectionRect, SnapWindow } from "../../types/snaptrans";
import { reportToBackendLog } from "../../utils/backendLog";
import { buildExtractText, buildPinCopyText } from "./extract";
import { encodedToDataUrl, renderBlocks, toDataUrl, toPngImage } from "./image";
import { autoLang } from "./languages";
import { computeLayout, contrastTooLarge } from "./layout";
import SnapLoading from "./SnapLoading.vue";
import SnapResult from "./SnapResult.vue";
import SnapSelection, { type SelectionPhase } from "./SnapSelection.vue";
import SnapToolbar, { type ToolbarState } from "./SnapToolbar.vue";
import "./overlay-view.less";

/** 「图片区域过大」提示（规格 §6.3 S7） */
const contrastTooLargeText = "图片区域过大，对照功能无法使用";

const route = useRoute();
const store = useSnaptransStore();
const settings = useSettingsStore();
const displayId = Number(route.query.display);

const frameSrc = ref<string | null>(null);
const screenWidth = ref(window.innerWidth);
const screenHeight = ref(window.innerHeight);
/** 冻结帧都拿不到时的错误 */
const fatal = ref<string | null>(null);
const rect = ref<SelectionRect | null>(null);
const phase = ref<SelectionPhase>("idle");
const region = ref<RegionImage | null>(null);
/** 译图，空表示还没有 */
const translatedSrc = ref<string | null>(null);
/** 译图原始编码（和 translatedSrc 同时赋值、同时清空），复制译图用 */
const translatedImage = ref<EncodedImage | null>(null);
const busy = ref(false);
/** 冻结时屏上的窗口；取不到时不高亮，不影响框选 */
const snapWindows = ref<SnapWindow[]>([]);
const toolbar = ref<InstanceType<typeof SnapToolbar> | null>(null);
let regionToken = 0;
let closeTimer: number | undefined;
const currentSettings = computed(() => settings.snapshot?.snaptrans);
const keepLineBreaks = computed(() => currentSettings.value?.keepLineBreaks !== false && !currentSettings.value?.mergeLines);

/** OCR 框用百分比定位，保持结果在不同屏幕缩放比例下与选区对齐。 */
const recognitionBoxes = computed(() => {
  const result = store.result;
  if (!currentSettings.value?.showBoxes || !result) return [];
  return result.blocks.map(({ sourceRect }) => ({
    left: `${sourceRect.x / result.imageWidth * 100}%`,
    top: `${sourceRect.y / result.imageHeight * 100}%`,
    width: `${sourceRect.width / result.imageWidth * 100}%`,
    height: `${sourceRect.height / result.imageHeight * 100}%`,
  }));
});

function cancelAutoClose(): void {
  if (closeTimer !== undefined) window.clearTimeout(closeTimer);
  closeTimer = undefined;
}

watch([translatedImage, busy, () => currentSettings.value?.autoClose, () => currentSettings.value?.autoCloseSec], () => {
  cancelAutoClose();
  const preferences = currentSettings.value;
  if (translatedImage.value && preferences?.autoClose && !busy.value) {
    closeTimer = window.setTimeout(() => { void exit(); }, Math.min(2_147_483_647, preferences.autoCloseSec * 1000));
  }
});

const regionSrc = computed(() => (region.value ? toDataUrl("image/png", region.value.pngBase64) : null));

const toolbarState = computed<ToolbarState>(() => {
  if (store.error) {
    return "error";
  }
  return store.result && translatedSrc.value ? "ready" : "loading";
});

const tooLarge = computed(() => (rect.value ? contrastTooLarge(rect.value, screenHeight.value) : false));
const contrastShown = computed(() => store.comparisonOn && !tooLarge.value && toolbarState.value === "ready");

const layout = computed(() =>
  rect.value && phase.value === "selected" ? computeLayout(rect.value, screenWidth.value, screenHeight.value, contrastShown.value) : null,
);

/** 工具栏显示的语言：结果出来后显示识别出的语言（S5） */
const shownSource = computed(() => store.result?.sourceLang ?? store.sourceLang);
const shownTarget = computed(() => store.result?.targetLang ?? store.targetLang);

/** 选区里铺的图：对照模式选区显示原图（S7），否则按切换状态（S6） */
const selectionSrc = computed(() => {
  if (contrastShown.value || store.view === "original") {
    return null;
  }
  return translatedSrc.value;
});

function boxStyle(box: { x: number; y: number; width: number; height: number }): Record<string, string> {
  return { left: `${box.x}px`, top: `${box.y}px`, width: `${box.width}px`, height: `${box.height}px` };
}

async function exit(): Promise<void> {
  try {
    await store.closeOverlays();
  } catch (cause) {
    notify.error(toMessage(cause, "退出截屏失败"));
  }
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    event.preventDefault();
    void exit();
  }
}

/**
 * 翻译当前选区图，拿到结果后准备译图
 *
 * @returns void
 */
async function translateRegion(): Promise<void> {
  const current = region.value;
  const src = regionSrc.value;
  if (!current || !src) {
    return;
  }
  const token = regionToken;
  translatedSrc.value = null;
  translatedImage.value = null;
  const result = await store.translate(current.pngBase64);
  if (!result || token !== regionToken) {
    return;
  }
  try {
    const image = result.translatedImage ?? (await renderBlocks(src, result));
    if (token === regionToken) {
      translatedSrc.value = encodedToDataUrl(image);
      translatedImage.value = image;
      void copyOnCompletion(result.blocks);
      if (store.comparisonOn && tooLarge.value) {
        notify.warning(contrastTooLargeText);
      }
    }
  } catch (cause) {
    if (token === regionToken) {
      store.failTranslate(toMessage(cause, "译图生成失败"));
    }
  }
}

/** 自动复制只处理成功且仍处于当前选区的结果。 */
async function copyOnCompletion(blocks: NonNullable<typeof store.result>["blocks"]): Promise<void> {
  const mode = currentSettings.value?.copyMode;
  if (!mode || mode === "none") return;
  try {
    const format = mode === "original" ? "origin" : mode === "translation" ? "trans" : "contrast";
    const text = buildExtractText(format, blocks, keepLineBreaks.value);
    if (text && !(await store.writeClipboard(text)).applied) notify.warning("自动复制未成功");
  } catch (cause) {
    notify.warning(toMessage(cause, "自动复制未成功"));
  }
}

/**
 * 选区确定后：裁图、翻译（S3 → S4）
 *
 * 注：松手直接翻译是【推断】；调整选区后重新翻译是【提案】（规格 §6.3 S2/S3）
 *
 * @param next 选区
 * @returns void
 */
async function onCommit(next: SelectionRect): Promise<void> {
  const token = ++regionToken;
  toolbar.value?.closePopup();
  store.resetResult();
  translatedSrc.value = null;
  translatedImage.value = null;
  region.value = null;
  try {
    const image = await store.crop(displayId, next);
    if (token !== regionToken) {
      return;
    }
    region.value = image;
  } catch (cause) {
    if (token === regionToken) {
      store.failTranslate(toMessage(cause, "截取选区失败"));
    }
    return;
  }
  await translateRegion();
}

/** 换语言后重新翻译【提案】（规格 §8.1 第 6 步） */
function retranslate(): void {
  regionToken += 1;
  void translateRegion();
}

/**
 * 偏好写进设置；失败时 store 已退回读回值，这里只提示
 *
 * @param task 写入
 * @returns void
 */
function savePrefs(task: Promise<void>): void {
  task.catch((cause: unknown) => {
    notify.error(toMessage(cause, "保存设置失败"));
  });
}

function setSource(code: string): void {
  if (code === store.sourceLang) return;
  savePrefs(store.setLangs(code, store.targetLang));
  retranslate();
}

function setTarget(code: string): void {
  if (code === store.targetLang) return;
  savePrefs(store.setLangs(store.sourceLang, code));
  retranslate();
}

/**
 * ⇄ 互换
 *
 * 注：源是「自动检测」时怎么换【未核实】；【提案】用识别出的语言代替 auto 再交换
 *
 * @returns void
 */
function swap(): void {
  const result = store.result;
  const source = store.sourceLang === autoLang && result ? result.sourceLang : store.sourceLang;
  const target = store.targetLang === autoLang && result ? result.targetLang : store.targetLang;
  if (source === target) return;
  savePrefs(store.setLangs(target, source));
  retranslate();
}

function toggleComparison(): void {
  if (!store.comparisonOn && tooLarge.value) {
    notify.warning(contrastTooLargeText);
    return;
  }
  savePrefs(store.setComparison(!store.comparisonOn));
}

function toggleView(): void {
  store.view = store.view === "translated" ? "original" : "translated";
}

/** 复制译图失败的兜底文字 */
const copyTranslatedFailedText = "复制译图失败";

/**
 * 截图译图：把选区译图（translateRegion 里 translatedImage ?? renderBlocks 得到的那张）以 PNG 写进剪贴板，成功后退出截屏
 *
 * 注：未就绪（翻译中 / 出错）时工具栏按钮已置灰（SnapToolbar enabled = ready）；这里再拦一次，
 * 防止点击瞬间状态变化。复制进行中忽略再次点击
 *
 * @returns void
 */
async function copyTranslated(): Promise<void> {
  if (busy.value) return;
  const image = translatedImage.value;
  if (toolbarState.value !== "ready" || !image) {
    notify.warning("译图还没生成好，暂时不能复制");
    return;
  }
  busy.value = true;
  try {
    const png = await toPngImage(image);
    const written = await store.writeClipboardImage(png.base64);
    if (!written.applied) {
      notify.error(`${copyTranslatedFailedText}：剪贴板读回的内容和写入的不一致`);
      void reportToBackendLog("error", "snaptrans.overlay", `${copyTranslatedFailedText}: applied=false bytesWritten=${written.bytesWritten}`);
      return;
    }
    await exit();
  } catch (cause) {
    const message = toMessage(cause, copyTranslatedFailedText);
    notify.error(message);
    void reportToBackendLog("error", "snaptrans.overlay", `${copyTranslatedFailedText}: ${message}`);
  } finally {
    busy.value = false;
  }
}

/** 切换到词典窗口：打开本应用主窗口（Q7） */
async function toTab(): Promise<void> {
  try {
    await store.showMain();
    await store.closeOverlays();
  } catch (cause) {
    notify.error(toMessage(cause, "打开主窗口失败"));
  }
}

/**
 * 钉住：钉当前显示的图（显示原图还是译图官方【未核实】），复制文字按 §8.2 钉图格式
 *
 * @returns void
 */
async function pin(): Promise<void> {
  const current = region.value;
  const result = store.result;
  const translated = translatedSrc.value;
  if (!current || !result || !translated || busy.value) return;
  const showsOriginal = store.view === "original" || contrastShown.value;
  busy.value = true;
  try {
    await store.pin({
      displayId,
      rect: current.rect,
      image: showsOriginal
        ? { mime: "image/png", base64: current.pngBase64 }
        : (result.translatedImage ?? { mime: "image/png", base64: translated.slice(translated.indexOf(",") + 1) }),
      copyText: buildPinCopyText(result.blocks, keepLineBreaks.value),
    });
    await store.closeOverlays();
  } catch (cause) {
    notify.error(toMessage(cause, "钉住失败"));
  } finally {
    busy.value = false;
  }
}

/** 重新截屏：清掉选区和结果，回到 S1，冻结帧不变（【未核实】是否重新截屏，规格 §8.1） */
function reload(): void {
  regionToken += 1;
  store.resetResult();
  translatedSrc.value = null;
  translatedImage.value = null;
  region.value = null;
  rect.value = null;
  phase.value = "idle";
}

/**
 * 提取文本：拼文字写剪贴板，读回一致才关遮罩（S9）
 *
 * @param type 格式
 * @returns void
 */
async function extract(type: GetTextType): Promise<void> {
  const result = store.result;
  if (!result) return;
  try {
    const written = await store.writeClipboard(buildExtractText(type, result.blocks, keepLineBreaks.value));
    if (!written.applied) {
      notify.error("复制失败");
      return;
    }
    // 关遮罩前等提取格式写完（窗口关掉后收不到返回）；写失败不拦着关，复制已经成功
    try {
      await store.setGetTextType(type);
    } catch (cause) {
      console.error(toMessage(cause, "保存提取格式失败"));
    }
    await store.closeOverlays();
  } catch (cause) {
    notify.error(toMessage(cause, "复制失败"));
  }
}

/**
 * 等冻结帧解码完；不依赖页面是否可见（隐藏的 WKWebView 可能不跑 requestAnimationFrame）
 *
 * 优先 img.decode()；decode 不存在或失败时退回 onload（已 complete 就直接继续）
 *
 * @param src 图片地址
 * @returns 解码完 resolve，图片坏了 reject
 */
async function waitFrameDecoded(src: string): Promise<void> {
  const image = new Image();
  image.src = src;
  if (typeof image.decode === "function") {
    try {
      await image.decode();
      return;
    } catch (cause) {
      console.warn(toMessage(cause, "冻结帧 decode 失败，改用 onload 等待"));
    }
  }
  if (image.complete) {
    if (image.naturalWidth > 0) return;
    throw new Error("冻结帧图片加载失败");
  }
  await new Promise<void>((resolve, reject) => {
    image.onload = () => resolve();
    image.onerror = () => reject(new Error("冻结帧图片加载失败"));
  });
}

watch(phase, (next) => {
  if (next !== "selected") {
    toolbar.value?.closePopup();
  }
});

onMounted(async () => {
  window.addEventListener("keydown", onKeydown);
  // 遮罩是独立窗口：自己读设置并监听 settings://changed；失败时按后端默认值，翻译前会再试一次
  store.loadPrefs().catch((cause: unknown) => {
    console.error(toMessage(cause, "读取设置失败"));
  });
  if (!Number.isFinite(displayId)) {
    fatal.value = "缺少显示器参数";
    return;
  }
  try {
    const frame = await store.frozenFrame(displayId);
    screenWidth.value = frame.display.width;
    screenHeight.value = frame.display.height;
    try {
      snapWindows.value = await store.windows(displayId);
    } catch (cause) {
      console.warn(toMessage(cause, "读取窗口列表失败"));
    }
    const src = toDataUrl("image/png", frame.pngBase64);
    await waitFrameDecoded(src);
    frameSrc.value = src;
  } catch (cause) {
    fatal.value = toMessage(cause, "读取冻结帧失败");
    console.error(fatal.value, cause);
    void reportToBackendLog("error", "snaptrans.overlay", `display=${displayId} 读取冻结帧失败: ${fatal.value}`);
    return;
  }
  // 注：冻结帧解码完再让后端显示窗口（规格 §4.2）。不能用 requestAnimationFrame：
  // 窗口显示前 WKWebView 不可见，rAF 可能一直不回调，窗口就永远不显示。
  // 只留一个 setTimeout(0)，让 Vue 把 <img> 挂上（防闪烁）
  await new Promise<void>((resolve) => setTimeout(resolve, 0));
  try {
    await store.overlayReady(displayId);
  } catch (cause) {
    const message = toMessage(cause, "通知后端显示遮罩失败");
    // 和改动前一致：overlayReady 失败也显示错误
    fatal.value = message;
    console.error(message, cause);
    void reportToBackendLog("error", "snaptrans.overlay", `display=${displayId} overlayReady 失败: ${message}`);
  }
});

onBeforeUnmount(() => {
  cancelAutoClose();
  window.removeEventListener("keydown", onKeydown);
});
</script>

<template>
  <div class="overlay-view">
    <SnapSelection
      v-if="frameSrc"
      v-model:rect="rect"
      v-model:phase="phase"
      :frame-src="frameSrc"
      :screen-width="screenWidth"
      :screen-height="screenHeight"
      :overlay-alpha="currentSettings?.overlayAlpha ?? 0.6"
      :adjustable="!busy"
      :windows="snapWindows"
      :loading="phase === 'selected' && toolbarState === 'loading'"
      @commit="onCommit"
      @cancel="exit"
    >
      <template v-if="phase === 'selected'">
        <SnapResult :src="selectionSrc" :error="store.error" />
        <div v-if="recognitionBoxes.length" class="overlay-view__ocr" aria-hidden="true">
          <span v-for="(box, index) in recognitionBoxes" :key="index" :style="box" />
        </div>
        <SnapLoading v-if="toolbarState === 'loading'" />
      </template>
    </SnapSelection>
    <div v-else-if="fatal" class="overlay-view__fatal">{{ fatal }}</div>

    <template v-if="layout">
      <div v-if="layout.contrast && contrastShown" class="overlay-view__contrast" :style="boxStyle(layout.contrast)">
        <SnapResult :src="translatedSrc" :error="null" />
      </div>
      <SnapToolbar
        ref="toolbar"
        :style="boxStyle(layout.toolbar)"
        :state="toolbarState"
        :source-lang="shownSource"
        :target-lang="shownTarget"
        :comparison-on="store.comparisonOn"
        :preferred-format="store.getTextType"
        :pop-up="layout.toolbarAbove || layout.toolbar.y + layout.toolbar.height + 190 > screenHeight"
        @source-lang="setSource"
        @target-lang="setTarget"
        @swap="swap"
        @comparison="toggleComparison"
        @toggle-view="toggleView"
        @copy-translated="copyTranslated"
        @to-tab="toTab"
        @pin="pin"
        @exit="exit"
        @reload="reload"
        @extract="extract"
      />
    </template>
  </div>
</template>
