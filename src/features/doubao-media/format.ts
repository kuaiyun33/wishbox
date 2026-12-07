/** 豆包媒体网关纯函数格式化与状态映射工具。 */

import type { ArkKeyEntry, DoubaoAccountEntry, WorkerStatus } from "../../types/doubaoMedia";

export function extractErrorMessage(cause: unknown): string {
  if (typeof cause === "string") return cause;
  if (cause instanceof Error) return cause.message;
  if (cause && typeof cause === "object" && "message" in cause) {
    return String((cause as { message: unknown }).message);
  }
  return String(cause ?? "操作失败");
}

/** 将冷却剩余秒数格式化为简洁中文时长（如 45s、3m12s、5h20m）。 */
export function formatCooldown(seconds: number): string {
  const s = Math.max(0, Math.floor(Number(seconds) || 0));
  if (s <= 0) return "";
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) {
    const rem = s % 60;
    return rem > 0 ? `${m}m${rem}s` : `${m}m`;
  }
  const h = Math.floor(m / 60);
  const remM = m % 60;
  return remM > 0 ? `${h}h${remM}m` : `${h}h`;
}

/** 将字节大小格式化为可读文本。 */
export function formatBytes(bytes: number): string {
  const n = Number(bytes) || 0;
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MB`;
}

/** 将 ISO 时间格式化为简洁本地时间。 */
export function formatShortTime(iso: string | undefined | null): string {
  if (!iso) return "—";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const pad = (v: number) => String(v).padStart(2, "0");
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) {
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  }
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** 策略英文标识转中文名称。 */
export function strategyLabel(strategy: string): string {
  switch (strategy) {
    case "round-robin":
      return "顺序轮询";
    case "least-used":
      return "最少调用均衡";
    default:
      return "随机调度";
  }
}

/** 豆包隔离工位状态徽标映射。 */
export function workerStatusMeta(worker: WorkerStatus | null | undefined): {
  type: "default" | "info" | "success" | "warning" | "error";
  text: string;
  modeText: string;
  needsLogin: boolean;
} {
  if (!worker || (!worker.cdpAlive && !worker.running)) {
    return { type: "default", text: "工位未启动", modeText: "已停止", needsLogin: false };
  }
  if (worker.mode === "logging_in") {
    return { type: "info", text: "等待扫码登录", modeText: "前台登录窗", needsLogin: true };
  }
  if (worker.mode === "visible") {
    return {
      type: worker.loggedIn === true ? "info" : "warning",
      text: worker.loggedIn === true ? "前台已登录" : "前台待登录",
      modeText: "前台可见",
      needsLogin: worker.loggedIn !== true,
    };
  }
  if (!worker.cdpAlive) {
    return { type: "warning", text: "工位启动中", modeText: "初始化", needsLogin: false };
  }
  if (worker.loggedIn === true) {
    return { type: "success", text: "工位已登录", modeText: "无头静默", needsLogin: false };
  }
  if (worker.loggedIn === false) {
    return { type: "warning", text: "待登录豆包", modeText: "无头静默", needsLogin: true };
  }
  return { type: "info", text: "检测登录态", modeText: "无头静默", needsLogin: false };
}

/** 单条火山方舟密钥状态胶囊映射。 */
export function arkKeyBadge(entry: ArkKeyEntry): {
  color: "green" | "red" | "orange" | "neutral";
  text: string;
} {
  if (!entry.enabled) return { color: "neutral", text: "已停用" };
  const cd = formatCooldown(entry.cooldownRemainingSec);
  if (entry.status === "invalid") return { color: "red", text: "密钥失效" };
  if (entry.status === "exhausted") {
    return { color: "red", text: cd ? `额度耗尽 · ${cd}` : "额度耗尽" };
  }
  if (entry.status === "model_unavailable") {
    return { color: "orange", text: cd ? `未开通模型 · ${cd}` : "未开通模型" };
  }
  if (entry.status === "rate_limited") {
    return { color: "orange", text: cd ? `限流冷却 · ${cd}` : "限流冷却" };
  }
  if (entry.cooldownRemainingSec > 0) {
    return { color: "orange", text: `异常冷却 · ${cd}` };
  }
  return { color: "green", text: "正常可用" };
}

/** 单条豆包多账号工位状态徽标映射。 */
export function doubaoAccountBadge(entry: DoubaoAccountEntry): {
  type: "default" | "info" | "success" | "warning" | "error";
  text: string;
} {
  if (!entry.enabled) return { type: "default", text: "已停用" };
  if (entry.mode === "logging_in") return { type: "info", text: "登录中" };
  if (entry.hasVerification || entry.status === "needs_verify") {
    return { type: "error", text: "需手动验证" };
  }
  const cd = formatCooldown(entry.cooldownRemainingSec);
  if (entry.status === "exhausted") {
    return { type: "error", text: cd ? `额度耗尽 · ${cd}` : "额度耗尽" };
  }
  if (entry.status === "rate_limited") {
    return { type: "warning", text: cd ? `限流 · ${cd}` : "限流冷却" };
  }
  if (entry.cooldownRemainingSec > 0) {
    return { type: "warning", text: `冷却 · ${cd}` };
  }
  if (!entry.cdpAlive && !entry.running) {
    return { type: "default", text: "未启动" };
  }
  if (!entry.cdpAlive) {
    return { type: "warning", text: "启动中" };
  }
  if (entry.loggedIn === false || entry.status === "login_required") {
    return { type: "warning", text: "待登录" };
  }
  if (entry.mode === "visible") {
    return { type: "info", text: entry.loggedIn === true ? "前台已登录" : "前台可见" };
  }
  if (entry.loggedIn === true) {
    return { type: "success", text: "正常可用" };
  }
  return { type: "info", text: "检测中" };
}

/** 将粘贴的多行/逗号/分号密钥文本拆解为去重后的添加列表。 */
export function parseBatchArkKeys(rawText: string, baseLabel = ""): Array<{ label: string; apiKey: string }> {
  const parts = rawText
    .split(/[\r\n,;]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  const unique = [...new Set(parts)];
  const trimmedLabel = baseLabel.trim();
  return unique.map((apiKey, idx) => ({
    label: trimmedLabel
      ? unique.length > 1
        ? `${trimmedLabel} #${idx + 1}`
        : trimmedLabel
      : "",
    apiKey,
  }));
}
