/** 豆包媒体网关纯函数格式化与状态映射工具。 */

import type { ArkKeyEntry, ArkModelQuota, DoubaoAccountEntry, WorkerStatus } from "../../types/doubaoMedia";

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

/** 自动刷新可选间隔列表（供方舟密钥池与豆包账号池复用）。 */
export const AUTO_REFRESH_INTERVAL_OPTIONS: ReadonlyArray<{ value: number; shortLabel: string; label: string }> = [
  { value: 0, shortLabel: "手动", label: "关闭自动刷新（仅手动）" },
  { value: 60, shortLabel: "1m", label: "每 1 分钟自动刷新" },
  { value: 300, shortLabel: "5m", label: "每 5 分钟自动刷新" },
  { value: 600, shortLabel: "10m", label: "每 10 分钟自动刷新（推荐）" },
  { value: 1800, shortLabel: "30m", label: "每 30 分钟自动刷新" },
  { value: 3600, shortLabel: "1h", label: "每 1 小时自动刷新" },
];

/** 格式化自动刷新间隔短标签。 */
export function formatRefreshInterval(sec?: number): string {
  const n = Math.floor(Number(sec ?? 0));
  if (!Number.isFinite(n) || n <= 0) return "手动";
  if (n < 60) return `${n}s`;
  if (n % 3600 === 0) return `${n / 3600}h`;
  if (n % 60 === 0) return `${n / 60}m`;
  return `${n}s`;
}

/** 格式化额度数字与单位（紧凑展示在表格内）。 */
export function formatQuotaNumber(val: number | null | undefined, unit = "count"): string {
  if (val === null || val === undefined || !Number.isFinite(val)) return "—";
  const u = String(unit || "count").toLowerCase();
  if (u === "cny") return `¥${val.toFixed(2)}`;
  if (u === "sec") {
    if (val >= 600) return `${Math.round(val / 60)}m`;
    if (val >= 60) return `${Number((val / 60).toFixed(1))}m`;
    return `${Math.round(val)}s`;
  }
  if (u === "min") return `${val >= 100 ? Math.round(val) : Number(val.toFixed(1))}m`;
  if (u === "wchar") return `${Number(val.toFixed(1))}万`;
  if (u === "char") {
    if (val >= 10_000) return `${Number((val / 10_000).toFixed(1))}万`;
    return `${Math.round(val)}`;
  }
  if (u === "mtoken") return `${Number(val.toFixed(1))}M`;
  if (u === "ktoken") return `${Number(val.toFixed(1))}K`;
  if (u.includes("token")) {
    if (val >= 1_000_000) return `${Number((val / 1_000_000).toFixed(1))}M`;
    if (val >= 10_000) return `${Number((val / 10_000).toFixed(1))}万`;
    if (val >= 1_000) return `${Number((val / 1_000).toFixed(1))}K`;
    return `${Math.round(val)}`;
  }
  if (val >= 10_000) return `${Number((val / 10_000).toFixed(1))}万`;
  return Number.isInteger(val) ? String(val) : String(Number(val.toFixed(1)));
}

/** 构造单个模型（音频 Seed-Audio / TTS 语音合成 / 生图 Seedream）在表格中的紧凑额度展示数据。 */
export function summarizeArkModelQuota(
  mq: ArkModelQuota | undefined,
  kind: "audio" | "image" | "tts",
): {
  shortName: string;
  text: string;
  tone: "ok" | "warn" | "err" | "muted";
  percent: number | null;
  tooltip: string;
} {
  const shortName = kind === "audio" ? "音频" : kind === "tts" ? "TTS" : "生图";
  if (!mq) {
    return {
      shortName,
      text: "未查",
      tone: "muted",
      percent: null,
      tooltip: `${shortName}模型尚未查询额度，点击「查额」即可探测`,
    };
  }
  const hasLimit = mq.total !== null && mq.total > 0 && mq.remaining !== null;
  const pct = hasLimit
    ? Math.max(0, Math.min(100, Math.round(((mq.remaining ?? 0) / (mq.total ?? 1)) * 100)))
    : null;
  const cd = formatCooldown(mq.cooldownRemainingSec ?? 0);
  const srcLabel =
    mq.source === "openapi"
      ? kind === "tts"
        ? "豆包语音 OpenAPI"
        : "方舟管控面 OpenAPI"
      : mq.source === "manual"
        ? "手动免费额度"
        : "推理 Key 目录探测";
  const unitLower = String(mq.unit || "").toLowerCase();
  const isMin = unitLower === "min";
  const isChar = unitLower === "char" || unitLower === "wchar";
  const unitTag = isChar ? "字" : unitLower === "count" ? (kind === "image" ? "张" : "次") : "";

  let text = "未查";
  let tone: "ok" | "warn" | "err" | "muted" = "muted";
  let finalPercent: number | null = pct;

  if (mq.status === "unavailable" || mq.listed === false) {
    text = hasLimit
      ? `未开通 · 赠${isMin ? `${Number(mq.total).toFixed(0)}分` : `${formatQuotaNumber(mq.total, mq.unit)}${unitTag}`}`
      : "未开通";
    tone = "warn";
    finalPercent = null;
  } else if (mq.status === "exhausted" || mq.autoPaused || (hasLimit && (mq.remaining ?? 0) <= 0)) {
    text = hasLimit
      ? isMin
        ? `0.00 / ${Number(mq.total).toFixed(2)} 分钟`
        : `0 / ${formatQuotaNumber(mq.total, mq.unit)}${unitTag}`
      : cd
        ? `无额·${cd}`
        : "无额度";
    tone = "err";
  } else if (mq.status === "rate_limited") {
    text = cd ? `限流·${cd}` : "限流";
    tone = "warn";
  } else if (hasLimit) {
    text = isMin
      ? `${Number(mq.remaining).toFixed(2)} / ${Number(mq.total).toFixed(2)} 分钟`
      : `${formatQuotaNumber(mq.remaining, mq.unit)} / ${formatQuotaNumber(mq.total, mq.unit)}${unitTag}`;
    tone = (pct ?? 100) <= 15 ? "warn" : "ok";
  } else if (mq.status === "available" || mq.listed === true) {
    if (mq.localUsedUnits > 0) {
      const localUnit = kind === "audio" ? "sec" : kind === "tts" ? "char" : "count";
      const localUnitTag = kind === "image" ? "张" : kind === "tts" ? "字" : "";
      text = `可用·用${formatQuotaNumber(mq.localUsedUnits, localUnit)}${localUnitTag}`;
    } else if (mq.localCalls > 0) {
      text = `可用·${mq.localCalls}次`;
    } else {
      text = mq.source === "openapi" ? "已开通" : "已上架";
    }
    tone = "ok";
  } else if (mq.localCalls > 0) {
    text = `已调${mq.localCalls}次`;
    tone = "muted";
  } else if (kind === "tts" && mq.lastError) {
    text = "无权限";
    tone = "warn";
  }

  const tipParts = [`${mq.label || shortName}（${mq.modelId || "-"}）`, `来源：${srcLabel}`];
  if (hasLimit) {
    if (isMin) {
      tipParts.push(
        `免费额度剩余：${Number(mq.remaining).toFixed(2)} / ${Number(mq.total).toFixed(2)} 分钟（已用 ${Number(mq.used ?? 0).toFixed(2)} 分钟，剩 ${pct}%）`,
      );
    } else if (unitLower === "char") {
      tipParts.push(
        `剩余字数：${Math.round(Number(mq.remaining)).toLocaleString("en-US")} / ${Math.round(Number(mq.total)).toLocaleString("en-US")} 字（已用 ${Math.round(Number(mq.used ?? 0)).toLocaleString("en-US")} 字，剩 ${pct}%）`,
      );
    } else if (unitLower === "wchar") {
      tipParts.push(
        `剩余字数：${Number(mq.remaining).toFixed(2)} / ${Number(mq.total).toFixed(2)} 万字（已用 ${Number(mq.used ?? 0).toFixed(2)} 万字，剩 ${pct}%）`,
      );
    } else {
      tipParts.push(`剩余额度：${mq.remaining} / ${mq.total} ${unitTag || mq.unit}（剩 ${pct}%）`);
    }
  } else if (kind === "tts" && mq.source === "local" && !mq.lastError) {
    tipParts.push("说明：绑定火山只读 AK/SK 后自动查询豆包语音 TTS 1.0/2.0/3.0 字数包余量；默认方舟配音走「音频 Seed-Audio-1.5」分钟数");
  } else if (mq.source === "local" && mq.listed === true) {
    tipParts.push("说明：仅凭推理 Key 只能确认模型已上架；绑定对应账号只读 AK/SK 后可查精确免费额度与真实开通状态");
  }
  if (mq.localCalls > 0 || mq.localUsedUnits > 0) {
    tipParts.push(
      kind === "audio"
        ? `本机累计：${mq.localCalls} 次 / ${mq.localUsedUnits} 秒`
        : kind === "tts"
          ? `本机累计：${mq.localCalls} 次 / ${mq.localUsedUnits} 字`
          : `本机累计：${mq.localCalls} 次 / ${mq.localUsedUnits} 张`,
    );
  }
  if (mq.expireTime) {
    const expShort = String(mq.expireTime).slice(0, 10);
    tipParts.push(`到期时间：${expShort}`);
  }
  if (mq.autoPaused) tipParts.push("状态：无额度自动临时暂停（刷新到有额度后自动恢复）");
  if (mq.lastError) tipParts.push(`说明：${mq.lastError}`);

  return {
    shortName,
    text,
    tone,
    percent: finalPercent,
    tooltip: tipParts.join("\n"),
  };
}
