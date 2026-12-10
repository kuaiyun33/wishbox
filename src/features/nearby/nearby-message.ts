import { AudioLines, File, FileArchive, Image, Smartphone, Video } from "@lucide/vue";
import type { NearbyMessage } from "../../types/nearby";

export function link(message: NearbyMessage) {
  try {
    const url = new URL(message.text?.trim() ?? "");
    return ["http:", "https:"].includes(url.protocol) ? url.href : "";
  } catch {
    return "";
  }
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
