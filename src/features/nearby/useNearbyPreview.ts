import { invoke } from "@tauri-apps/api/core";
import { computed, inject, onScopeDispose, provide, shallowRef, watch, type InjectionKey, type Ref } from "vue";
import type { NearbyLinkPreview, NearbyMessage, NearbyThumbnail } from "../../types/nearby";

/** 本机附件的标识与原始文件名 */
type ThumbnailFile = Pick<NearbyMessage, "id" | "name">;

/** 同一群组内的附件和共享可见性观察器 */
interface PreviewSource {
  loadThumbnail: (file: ThumbnailFile) => Promise<NearbyThumbnail | null>;
  observe: (element: HTMLElement, onVisible: () => void) => () => void;
}

/** 聊天、传输任务和最近文件共用的预览来源 */
const previewSource: InjectionKey<PreviewSource> = Symbol("nearbyPreviews");

/** 每类预览在内存中最多保留的近期请求数 */
const recentLimit = 16;

/** 失败只在内存中短暂停止重试，离线或验证页不影响后续获取 */
const retryDelay = 2 * 60 * 1000;
/** 失败记录仅存重试时间，避免长列表滚动挤掉已取得的封面 */
const retryAfter = new Map<string, number>();
const retryLimit = 256;
/** 正在读取的链接单独合并，避免滚动后被最近记录提前淘汰 */
const activeLinks = new Map<string, Promise<NearbyLinkPreview | null>>();
/** 公开网页按实际请求地址跨页面复用，原始锚点仅供点击和复制 */
const recentLinks = new Map<string, NearbyLinkPreview>();

/**
 * 优先复用内存中的预览，再由本机查询持久缓存或访问网页
 *
 * @param link 消息中的完整网址
 * @returns 预览或暂不可用的空值
 */
export async function loadLinkPreview(link: string) {
  const key = link.split("#", 1)[0];
  const cached = recentLinks.get(key);
  if (cached) {
    recentLinks.delete(key);
    recentLinks.set(key, cached);
    return cached;
  }
  if ((retryAfter.get(key) ?? 0) > Date.now()) return null;
  const pending = activeLinks.get(key);
  if (pending) return pending;
  const request = invoke<NearbyLinkPreview | null>("nearby_link_preview", { link: key }).catch(() => null);
  activeLinks.set(key, request);
  const preview = await request;
  activeLinks.delete(key);
  retryAfter.delete(key);
  if (!preview) {
    retryAfter.set(key, Date.now() + retryDelay);
    if (retryAfter.size > retryLimit) retryAfter.delete(retryAfter.keys().next().value!);
    return null;
  }
  recentLinks.set(key, preview);
  if (recentLinks.size > recentLimit) recentLinks.delete(recentLinks.keys().next().value!);
  return preview;
}

/**
 * 在局域网页面内共享可见性观察和近期预览
 *
 * @param group 当前群组标识，切换群组时清空附件缓存
 * @returns 预览窗口可直接使用的缩略图读取方法
 */
export function provideNearbyPreviews(group: () => string | undefined) {
  /** 按附件标识和原始文件名合并近期请求，失败后允许再次读取 */
  const recent = new Map<string, Promise<NearbyThumbnail | null>>();
  /** 等待首次进入可见范围的预览元素 */
  const pending = new WeakMap<Element, () => void>();
  /** 页面内所有预览共用一个观察器 */
  const observer = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) {
      if (!isIntersecting) continue;
      observer.unobserve(target);
      pending.get(target)?.();
      pending.delete(target);
    }
  }, { rootMargin: "100px" });
  watch(group, () => recent.clear());
  onScopeDispose(() => observer.disconnect());

  function loadThumbnail({ id, name }: ThumbnailFile) {
    const key = `${id}:${name ?? ""}`;
    const cached = recent.get(key);
    if (cached) return cached;
    const request = invoke<NearbyThumbnail | null>("nearby_thumbnail", { id, name: name ?? "" })
      .catch(() => null)
      .then((result) => {
        if (result?.data && result.width > 0 && result.height > 0) return result;
        if (recent.get(key) === request) recent.delete(key);
        return null;
      });
    recent.set(key, request);
    if (recent.size > recentLimit) recent.delete(recent.keys().next().value!);
    return request;
  }

  function observe(element: HTMLElement, onVisible: () => void) {
    pending.set(element, onVisible);
    observer.observe(element);
    return () => {
      pending.delete(element);
      observer.unobserve(element);
    };
  }

  provide(previewSource, { loadThumbnail, observe });
  return loadThumbnail;
}

/** 单个可见元素的预览目标 */
interface PreviewOptions {
  file: () => ThumbnailFile | null;
  link?: () => string | undefined;
  beforeShow?: (element: HTMLElement) => void;
}

/**
 * 在消息或附件进入可见范围后读取预览
 *
 * @param target 观察可见性的行内元素
 * @param options 当前可读附件、首条网页链接和展示前的滚动定位回调
 * @returns 本机附件缩略图和网页摘要，未就绪或不可预览时为空
 */
export function useNearbyPreview(target: Readonly<Ref<HTMLElement | null>>, options: PreviewOptions) {
  /** 当前局域网页面提供的预览来源 */
  const source = inject(previewSource)!;
  /** 当前可展示的本机缩略图 */
  const thumbnail = shallowRef<NearbyThumbnail | null>(null);
  /** 当前消息首个网址的网页摘要 */
  const linkPreview = shallowRef<NearbyLinkPreview | null>(null);
  /** 传输轮询会替换对象，仅在附件标识或文件名变化时重新读取 */
  const current = computed(options.file);
  watch(
    [target, () => current.value?.id, () => current.value?.name, () => options.link?.()],
    ([element, id, name, link], _, cleanup) => {
      thumbnail.value = null;
      linkPreview.value = null;
      if (!element || (!id && !link)) return;
      let active = true;
      const stop = source.observe(element, async () => {
        const result = id ? await source.loadThumbnail({ id, name: name ?? null }) : await loadLinkPreview(link!);
        if (!active || !result) return;
        options.beforeShow?.(element);
        if ("kind" in result) thumbnail.value = result;
        else linkPreview.value = result;
      });
      cleanup(() => {
        active = false;
        stop();
      });
    },
    { flush: "post" },
  );

  return { thumbnail, linkPreview };
}
