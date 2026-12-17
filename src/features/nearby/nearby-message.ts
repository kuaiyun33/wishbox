import { AudioLines, File, FileArchive, Image, Smartphone, Video } from "@lucide/vue";
import { find } from "linkifyjs";
import type { NearbyMessage } from "../../types/nearby";

/** 按原文顺序排列的文字或网页链接 */
interface MessagePart {
  text: string;
  url?: URL;
}

/** 等长替换消息中的分隔符，保留网址内的成对括号和查询值中的顿号 */
function messageUrls(text: string) {
  const searchable = text
    .replace(/（/gu, "(")
    .replace(/）/gu, ")")
    .replace(/[，。！？；：【】《》“”‘’…「」『』]/gu, " ")
    .replace(/、(?=\s|$|[a-z0-9-]+\.[a-z])|[、,;](?=https?:\/\/|www\.)/giu, " ");
  const matches = find(searchable, "url", { defaultProtocol: "https" });
  if (searchable === text || matches.length > 1) return matches;
  const value = text.trim();
  if (!/^https?:\/\/\S+$/iu.test(value) || /[：、…]$/u.test(value)) return matches;
  if (/[，。！？；][^，。！？；?&#/]*$/u.test(value)) return matches;
  const [original] = find(text, "url");
  return original?.value === value ? [original] : matches;
}

/**
 * 解析中英文混排消息中的网页链接
 *
 * @param text 聊天原文
 * @returns 原文分段、首个网址和单链接消息标记
 */
export function parseMessageLinks(text: string) {
  const parts: MessagePart[] = [];
  let first: MessagePart | undefined;
  let cursor = 0;
  for (const match of messageUrls(text)) {
    const { start, end } = match;
    const original = text.slice(start, end);
    // 保留解析器给裸域名补上的协议，路径和查询参数取自原文。
    const href = match.href.replace(match.value, () => original);
    if (!URL.canParse(href)) continue;
    const url = new URL(href);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) continue;
    if (cursor < start) parts.push({ text: text.slice(cursor, start) });
    const part = { text: original, url };
    first ??= part;
    parts.push(part);
    cursor = end;
  }
  if (cursor < text.length) parts.push({ text: text.slice(cursor) });
  return { parts, first: first?.url, standalone: !!first && text.trim() === first.text };
}

/**
 * 获取网页未提供标题时的来源名称
 *
 * @param url 原始分享地址
 * @param text 分享文案，抖音可提供作品署名
 * @returns 已知平台名称、作品署名或网址主机
 */
export function linkSource(url: URL, text: string) {
  if (url.hostname === "mp.weixin.qq.com") return /^\/s(?:\/|$)/.test(url.pathname) ? "微信公众号文章" : "微信公众平台";
  if (url.hostname === "douyin.com" || url.hostname.endsWith(".douyin.com")) {
    const author = text.match(/【([^【】\r\n]{1,48}的作品)】/u)?.[1];
    return author ? `抖音 · ${author}` : "抖音分享";
  }
  return url.host;
}

export function timeDivider(message: NearbyMessage, previous?: NearbyMessage) {
  const date = new Date(message.createdAt);
  if (!Number.isFinite(date.getTime())) return "";
  const time = date.toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: false });
  const day = date.toDateString();
  if (previous && day === new Date(previous.createdAt).toDateString()) return time;
  const today = new Date();
  if (day === today.toDateString()) return `今天 ${time}`;
  today.setDate(today.getDate() - 1);
  if (day === today.toDateString()) return `昨天 ${time}`;
  return `${date.getMonth() + 1}月${date.getDate()}日 ${time}`;
}

export const thumbnailTypes = { image: "图片", video: "视频", pdf: "PDF", audio: "音频", document: "文档" };

const fileTypes = [
  { kind: "pdf", tag: "PDF", extensions: ["pdf"] },
  { kind: "apk", icon: Smartphone, extensions: ["apk"] },
  { kind: "fig", tag: "FIG", extensions: ["fig"] },
  { kind: "audio", icon: AudioLines, extensions: ["mp3", "wav", "aac", "m4a", "flac", "aiff"] },
  { kind: "archive", icon: FileArchive, extensions: ["zip", "rar", "7z", "tar", "gz"] },
  { kind: "image", icon: Image, extensions: ["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "tif", "tiff"] },
  { kind: "video", icon: Video, extensions: ["mp4", "m4v", "mov", "webm", "mkv", "avi"] },
  { kind: "doc", tag: "DOC", extensions: ["doc", "docx", "txt", "md", "rtf", "odt", "pages"] },
  { kind: "sheet", tag: "XLS", extensions: ["xls", "xlsx", "csv", "ods", "numbers"] },
];

export function fileBadge(name: string | null) {
  return fileTypes.find(({ extensions }) => extensions.includes(name?.split(".").pop()?.toLowerCase() ?? "")) ??
    { kind: "file", icon: File, tag: undefined };
}
