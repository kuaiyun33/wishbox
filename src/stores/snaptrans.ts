import { invoke } from "@tauri-apps/api/core";
import { defineStore } from "pinia";
import { computed, ref, watch } from "vue";
import { autoLang } from "../features/snaptrans/languages";
import { useSettingsStore } from "./settings";
import type {
  ClipboardImageWriteResult,
  ClipboardWriteResult,
  FrozenFrame,
  GetTextType,
  PinPayload,
  PinRequest,
  RegionImage,
  ResultView,
  ScreenPermission,
  SelectionRect,
  SnapDisplay,
  SnapWindow,
  TranslateRequest,
  TranslateResult,
} from "../types/snaptrans";
import type { SnaptransSettings, ViewMode } from "../types/settings";

/**
 * 错误转成可展示的中文消息
 *
 * @param cause 调用抛出的错误
 * @param fallback 没有可用文字时的消息
 * @returns 消息
 */
export function toMessage(cause: unknown, fallback = "截图翻译操作失败"): string {
  if (typeof cause === "string" && cause.trim()) {
    return cause;
  }
  if (cause instanceof Error && cause.message.trim()) {
    return cause.message;
  }
  return fallback;
}

/**
 * 截图翻译
 *
 * 注：每个窗口是独立的 webview，各有一份实例，状态不共享；语言、提取格式、对照这几项偏好存在设置里
 * （settings_load 读、patchSnaptrans 写，settings://changed 同步其他窗口），不再用 localStorage
 */
export const useSnaptransStore = defineStore("snaptrans", () => {
  const settings = useSettingsStore();
  const permission = ref<ScreenPermission | null>(null);
  /**
   * 偏好的本地值：改的时候先改这里，翻译马上用新值，再排队写进设置；
   * 没有写入在途时跟随设置读回（含其他窗口改的）。设置还没读到时按后端默认 auto / auto / contrast / 不对照
   */
  const sourceLang = ref(autoLang);
  const targetLang = ref(autoLang);
  const getTextType = ref<GetTextType>("contrast");
  /** 结果显示方式（设置的 viewMode），后端默认 translated */
  const viewMode = ref<ViewMode>("translated");
  /** 对照开关：viewMode 为 contrast 时为开（总架构 SQ12 裁定） */
  const comparisonOn = computed(() => viewMode.value === "contrast");
  /**
   * 原位区域当前显示，对应工具栏「切换原图/译图」按钮；每次开始一次结果时按 viewMode 定初值，
   * 之后只随按钮变，不写回设置
   */
  const view = ref<ResultView>("translated");
  const result = ref<TranslateResult | null>(null);
  /** 是否正在翻译 */
  const loading = ref(false);
  const error = ref<string | null>(null);
  let translateToken = 0;
  /** 本 store 发出、还没返回的偏好写入数 */
  let prefWrites = 0;
  /** 读设置的进行中 Promise，失败后清空以便重试 */
  let prefsLoading: Promise<void> | null = null;

  function syncPrefs(): void {
    const current = settings.snapshot?.snaptrans;
    if (!current || prefWrites > 0) {
      return;
    }
    sourceLang.value = current.fromLang;
    targetLang.value = current.toLang;
    getTextType.value = current.getTextType;
    viewMode.value = current.viewMode;
  }

  /**
   * 一次结果开始时原位区域的初值：viewMode 为 original 时显示原图（总架构裁定），其余显示译图
   *
   * @returns 初值
   */
  function initialView(): ResultView {
    return viewMode.value === "original" ? "original" : "translated";
  }

  watch(() => settings.snapshot?.snaptrans, syncPrefs, { immediate: true });

  /**
   * 读设置并监听 settings://changed（遮罩是独立窗口，要自己读一次），重复调用只读一次
   *
   * @returns void，失败时抛错
   */
  async function loadPrefs(): Promise<void> {
    if (!prefsLoading) {
      prefsLoading = (async () => {
        await settings.listenChanges();
        const next = await settings.load();
        if (!next) {
          throw new Error(settings.error ?? "读取设置失败");
        }
      })().catch((cause: unknown) => {
        prefsLoading = null;
        throw cause;
      });
    }
    await prefsLoading;
  }

  /**
   * 排队写偏好；失败时本地值退回设置读回
   *
   * @param patch 要改的字段
   * @returns void，失败时抛错
   */
  async function writePrefs(patch: Partial<SnaptransSettings>): Promise<void> {
    prefWrites += 1;
    try {
      await settings.patchSnaptrans(patch);
    } finally {
      prefWrites -= 1;
      syncPrefs();
    }
  }

  /**
   * 改源语言 / 目标语言（写 fromLang / toLang）
   *
   * @param from 源语言
   * @param to 目标语言
   * @returns void，写入失败时抛错
   */
  async function setLangs(from: string, to: string): Promise<void> {
    sourceLang.value = from;
    targetLang.value = to;
    await writePrefs({ fromLang: from, toLang: to });
  }

  /**
   * 记下提取格式（写 getTextType）
   *
   * @param type 格式
   * @returns void，写入失败时抛错
   */
  async function setGetTextType(type: GetTextType): Promise<void> {
    getTextType.value = type;
    await writePrefs({ getTextType: type });
  }

  /**
   * 开关对照：开写 viewMode = contrast，关写 translated（总架构 SQ12 裁定）；
   * 当前是 original 时对照算关，点一下切到 contrast（总架构裁定）。只有用户点开关时才调用，读回和事件都不写
   *
   * @param on 是否对照
   * @returns void，写入失败时抛错
   */
  async function setComparison(on: boolean): Promise<void> {
    viewMode.value = on ? "contrast" : "translated";
    await writePrefs({ viewMode: on ? "contrast" : "translated" });
  }

  /**
   * 只读录屏权限，不弹窗
   *
   * @returns 读回
   */
  async function checkPermission(): Promise<ScreenPermission> {
    const next = await invoke<ScreenPermission>("snaptrans_permission");
    permission.value = next;
    return next;
  }

  /**
   * 请求录屏权限，以请求后的读回为准
   *
   * @returns 读回
   */
  async function requestPermission(): Promise<ScreenPermission> {
    const next = await invoke<ScreenPermission>("snaptrans_request_permission");
    permission.value = next;
    return next;
  }

  /**
   * 打开系统设置的录屏面板
   *
   * @returns void
   */
  async function openScreenSettings(): Promise<void> {
    await invoke<null>("snaptrans_open_screen_settings");
  }

  /**
   * 开始截图翻译：先 preflight，未授权时请求一次且不建遮罩（规格 §3.4）
   *
   * @returns 显示器列表，未授权时为空
   */
  async function start(): Promise<SnapDisplay[] | null> {
    const current = await checkPermission();
    if (!current.granted) {
      await requestPermission();
      return null;
    }
    return await invoke<SnapDisplay[]>("snaptrans_start");
  }

  async function frozenFrame(displayId: number): Promise<FrozenFrame> {
    return await invoke<FrozenFrame>("snaptrans_frozen_frame", { displayId });
  }

  /**
   * 冻结那一刻屏上的窗口，从前到后（规格 §7.5 snaptrans_windows）
   *
   * @param displayId 显示器
   * @returns 窗口列表
   */
  async function windows(displayId: number): Promise<SnapWindow[]> {
    return await invoke<SnapWindow[]>("snaptrans_windows", { displayId });
  }

  async function overlayReady(displayId: number): Promise<void> {
    await invoke<null>("snaptrans_overlay_ready", { displayId });
  }

  async function crop(displayId: number, rect: SelectionRect): Promise<RegionImage> {
    return await invoke<RegionImage>("snaptrans_crop", { displayId, rect });
  }

  /**
   * 清掉这次的结果，丢弃还没返回的翻译
   *
   * @returns void
   */
  function resetResult(): void {
    translateToken += 1;
    result.value = null;
    loading.value = false;
    error.value = null;
    view.value = initialView();
  }

  /**
   * 翻译一张选区图
   *
   * 注：新的翻译或重置会让旧请求的结果被丢弃（同 stores/browser.ts 的 watchToken）
   *
   * @param imagePngBase64 选区 PNG，不含 data URL 前缀
   * @returns 结果，被打断或失败时为空
   */
  async function translate(imagePngBase64: string): Promise<TranslateResult | null> {
    const token = ++translateToken;
    result.value = null;
    error.value = null;
    view.value = initialView();
    loading.value = true;
    if (!settings.snapshot) {
      // 遮罩刚打开、设置还没读到时先等一下，读不到就按当前本地值（后端默认）翻译
      try {
        await loadPrefs();
      } catch (cause) {
        console.error(toMessage(cause, "读取设置失败"));
      }
      if (token !== translateToken) {
        return null;
      }
    }
    // 设置读到后再定初值（遮罩刚打开时可能还没读到）
    view.value = initialView();
    const request: TranslateRequest = {
      imagePngBase64,
      sourceLang: sourceLang.value,
      targetLang: targetLang.value,
    };
    try {
      const next = await invoke<TranslateResult>("snaptrans_translate", { request });
      if (token !== translateToken) {
        return null;
      }
      result.value = next;
      return next;
    } catch (cause) {
      if (token === translateToken) {
        error.value = toMessage(cause, "翻译失败");
      }
      return null;
    } finally {
      if (token === translateToken) {
        loading.value = false;
      }
    }
  }

  /**
   * 把翻译失败显示成错误
   *
   * @param message 错误文字
   * @returns void
   */
  function failTranslate(message: string): void {
    translateToken += 1;
    loading.value = false;
    error.value = message;
  }

  async function closeOverlays(): Promise<void> {
    translateToken += 1;
    await invoke<null>("snaptrans_close_overlays");
  }

  async function writeClipboard(text: string): Promise<ClipboardWriteResult> {
    return await invoke<ClipboardWriteResult>("snaptrans_write_clipboard", { text });
  }

  /**
   * 把 PNG 写进剪贴板
   *
   * 注：按 2ccce7a 契约 snaptrans_write_clipboard_image(png_base64)，后端签名落地后核对
   *
   * @param pngBase64 PNG 的标准 base64，不含 data URL 前缀
   * @returns 读回结果
   */
  async function writeClipboardImage(pngBase64: string): Promise<ClipboardImageWriteResult> {
    return await invoke<ClipboardImageWriteResult>("snaptrans_write_clipboard_image", { pngBase64 });
  }

  async function pin(request: PinRequest): Promise<PinPayload> {
    return await invoke<PinPayload>("snaptrans_pin", { request });
  }

  async function pinPayload(pinId: string): Promise<PinPayload> {
    return await invoke<PinPayload>("snaptrans_pin_payload", { pinId });
  }

  async function closePin(pinId: string): Promise<void> {
    await invoke<null>("snaptrans_close_pin", { pinId });
  }

  async function showMain(): Promise<void> {
    await invoke<null>("snaptrans_show_main");
  }

  return {
    permission,
    sourceLang,
    targetLang,
    getTextType,
    comparisonOn,
    loadPrefs,
    setLangs,
    setGetTextType,
    setComparison,
    view,
    result,
    loading,
    error,
    checkPermission,
    requestPermission,
    openScreenSettings,
    start,
    frozenFrame,
    windows,
    overlayReady,
    crop,
    resetResult,
    translate,
    failTranslate,
    closeOverlays,
    writeClipboard,
    writeClipboardImage,
    pin,
    pinPayload,
    closePin,
    showMain,
  };
});
