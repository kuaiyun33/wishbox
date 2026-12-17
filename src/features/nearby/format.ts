import {
  File,
  FileArchive,
  FileAudio,
  FileCode2,
  FileSpreadsheet,
  FileText,
  Film,
  Image,
  Laptop,
  Monitor,
  Smartphone,
} from "@lucide/vue";
import type { Component } from "vue";
import type {
  NearbyMember,
  NearbyMessage,
  NearbyMessageStatus,
  NearbyTransfer,
  NearbyTransferStatus,
} from "../../types/nearby";

export type NearbySection = "chat" | "transfers" | "history" | "members" | "settings";
export type NearbyHistoryFilter = "all" | "text" | "file";
export type NearbyTransferFilter = "all" | "active" | "done" | "failed";

export const statusLabels: Record<NearbyMessageStatus | NearbyTransferStatus, string> = {
  delivered: "已发送",
  offered: "等待电脑接收",
  accepted: "正在上传",
  paused: "已暂停",
  complete: "已完成",
  cancelled: "已取消",
  rejected: "已拒绝",
  failed: "失败",
  running: "传输中",
  waiting: "等待接收",
};

export const formatDate = new Intl.DateTimeFormat("zh-CN", {
  month: "numeric",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});

export function formatBytes(value: number): string {
  let size = Math.max(0, value);
  const units = ["B", "KB", "MB", "GB"];
  let unit = 0;
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  return `${unit ? size.toFixed(unit >= 3 ? 2 : 1) : size} ${units[unit]}`;
}

export function transferProgress(item: Pick<NearbyTransfer, "offset" | "size" | "status">): number {
  if (item.status === "complete") return 100;
  return item.size > 0 ? Math.min(100, Math.max(0, Math.round((item.offset * 100) / item.size))) : 0;
}

export function transferStatusColor(status: NearbyTransferStatus): "blue" | "orange" | "green" | "red" | "neutral" {
  if (status === "running") return "blue";
  if (status === "waiting" || status === "paused") return "orange";
  if (status === "complete") return "green";
  if (status === "failed") return "red";
  return "neutral";
}

export function messageSnippet(message: NearbyMessage): string {
  return message.kind === "file" ? `[文件] ${message.name ?? "附件"}` : message.text ?? "";
}

/** 图片在本机缩略图就绪之前共用的图标和颜色匹配范围 */
const imageExtensions = new Set([
  "png", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "svg", "heic", "heif", "avif", "tif", "tiff", "jp2", "jxl",
]);

/** 按文件名扩展名返回语义图标（纯线条渲染，不加背景块）。 */
export function fileTypeIcon(name?: string | null): Component {
  const ext = (name ?? "").split(".").pop()?.toLowerCase() ?? "";
  if (imageExtensions.has(ext)) return Image;
  if (["mp4", "mov", "mkv", "webm", "avi", "m4v"].includes(ext)) return Film;
  if (["mp3", "wav", "flac", "aac", "m4a", "ogg", "aiff"].includes(ext)) return FileAudio;
  if (["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "dmg", "pkg"].includes(ext)) return FileArchive;
  if (["xls", "xlsx", "csv", "ods", "numbers"].includes(ext)) return FileSpreadsheet;
  if (["ts", "tsx", "js", "jsx", "vue", "rs", "py", "go", "json", "yaml", "yml", "toml", "sh", "sql", "html", "css"].includes(ext)) {
    return FileCode2;
  }
  if (["pdf", "doc", "docx", "txt", "md", "rtf", "log", "odt", "pages"].includes(ext)) return FileText;
  return File;
}

/** 为纯线条文件图标提供克制的语义描边色类名。 */
export function fileToneClass(name?: string | null): string {
  const ext = (name ?? "").split(".").pop()?.toLowerCase() ?? "";
  if (ext === "pdf") return "is-danger";
  if (["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "dmg", "pkg"].includes(ext)) return "is-warning";
  if (["xls", "xlsx", "csv", "ods", "numbers", "mp3", "wav", "flac", "aac", "m4a", "apk"].includes(ext)) return "is-success";
  if (imageExtensions.has(ext) || ["doc", "docx", "md"].includes(ext)) return "is-accent";
  return "is-muted";
}

/** 根据成员角色和平台信息匹配桌面主机、笔记本或移动设备图标。 */
export function memberDeviceIcon(member: Pick<NearbyMember, "isHost" | "isSelf" | "platform">): Component {
  if (member.isHost) return Monitor;
  if (member.isSelf) return Laptop;
  const platform = member.platform.toLowerCase();
  if (platform.includes("mac") || platform.includes("win") || platform.includes("linux") || platform.includes("desktop") || platform.includes("pc")) {
    return Laptop;
  }
  return Smartphone;
}

const PLATFORM_LABELS: Record<string, string> = {
  phone: "手机",
  mobile: "手机",
  tablet: "平板",
  ipad: "iPad",
  iphone: "iPhone",
  ios: "iOS",
  android: "Android",
  desktop: "电脑",
  computer: "电脑",
  pc: "电脑",
  windows: "Windows",
  win32: "Windows",
  macos: "macOS",
  darwin: "macOS",
  mac: "macOS",
  linux: "Linux",
};

/** 规范化设备角色/平台中文标签，避免直接露出原始 phone 等字段值。 */
export function memberRoleLabel(member: Pick<NearbyMember, "isHost" | "isSelf" | "platform">): string {
  if (member.isSelf) return "本机";
  if (member.isHost) return "群组电脑";
  const raw = member.platform.trim();
  if (!raw) return "成员设备";
  return PLATFORM_LABELS[raw.toLowerCase()] ?? raw;
}
