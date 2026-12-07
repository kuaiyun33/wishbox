/** 单个「数值 + 中文单位」分段 */
export interface DurationSegment {
  value: string;
  unit: string;
}

/** 结构化中文时长：用于数值等宽加粗 + 中文单位轻量排版 */
export interface DurationParts {
  /** 数值与中文单位分段；为空表示展示纯文案（如 `不足1分钟`） */
  segments: DurationSegment[];
  /** 完整拼接后的纯文本 */
  text: string;
}

/**
 * 将正数剩余秒数拆分为结构化中文时长分段。
 *
 * 仅使用中文时间单位，按最高非零单位展示并保留后续的时、分：
 * - 满天：`18天0时14分`、`24天4时17分`
 * - 不足 1 天且满小时：`3时27分`、`3时0分`（省略高位 0 天）
 * - 不足 1 小时且满分钟：`25分钟`（省略高位 0 天 0 时）
 * - 不足 1 分钟：`不足1分钟`
 */
export function getChineseDurationParts(remainingSeconds: number): DurationParts {
  if (!Number.isFinite(remainingSeconds) || remainingSeconds <= 0) {
    return { segments: [], text: "" };
  }
  const totalMinutes = Math.floor(remainingSeconds / 60);
  const days = Math.floor(totalMinutes / (60 * 24));
  const hours = Math.floor((totalMinutes % (60 * 24)) / 60);
  const minutes = totalMinutes % 60;

  if (days > 0) {
    return {
      segments: [
        { value: String(days), unit: "天" },
        { value: String(hours), unit: "时" },
        { value: String(minutes), unit: "分" },
      ],
      text: `${days}天${hours}时${minutes}分`,
    };
  }
  if (hours > 0) {
    return {
      segments: [
        { value: String(hours), unit: "时" },
        { value: String(minutes), unit: "分" },
      ],
      text: `${hours}时${minutes}分`,
    };
  }
  if (minutes > 0) {
    return {
      segments: [{ value: String(minutes), unit: "分钟" }],
      text: `${minutes}分钟`,
    };
  }
  return { segments: [], text: "不足1分钟" };
}

/**
 * 账号管理通用的中文剩余时长纯文本格式化工具。
 */
export function formatChineseDuration(remainingSeconds: number): string {
  return getChineseDurationParts(remainingSeconds).text;
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

/** 重置时间展示状态 */
export type ResetTimeState = "upcoming" | "ready" | "waiting" | "blocked" | "unknown";

/** 统一的「具体重置时间 + 结构化倒计时」展示模型 */
export interface ResetTimeDisplay {
  state: ResetTimeState;
  /** 具体重置时刻（当天显示 `今天 HH:mm`，跨天显示 `MM/DD HH:mm`） */
  absolute: string;
  /** 完整日期时间或提示，用于悬停 Tooltip */
  fullDateTime: string;
  /** 剩余秒数（仅 upcoming 且满 1 分钟时有分段） */
  remainingSeconds: number | null;
  /** 倒计时胶囊纯文案（如 `6天16时20分后`、`1分钟内`、`已到重置点`） */
  countdownText: string;
  /** 无具体时刻时的说明文案 */
  fallbackText: string;
}

export interface ResetTimeDisplayOptions {
  percentage?: number;
  blockedByWeekly?: boolean;
  showWaitingWhenFull?: boolean;
  emptyText?: string;
}

/**
 * 生成账号配额重置时间的统一展示数据（供 Codex 账号与 Antigravity 共用）。
 */
export function buildResetTimeDisplay(
  resetTime: string | null | undefined,
  nowMs: number = Date.now(),
  options: ResetTimeDisplayOptions = {},
): ResetTimeDisplay {
  const {
    percentage,
    blockedByWeekly = false,
    showWaitingWhenFull = false,
    emptyText = "重置时间未知",
  } = options;

  if (blockedByWeekly) {
    return {
      state: "blocked",
      absolute: "",
      fullDateTime: "",
      remainingSeconds: null,
      countdownText: "",
      fallbackText: "周配额耗尽 · 暂不可用",
    };
  }

  if (!resetTime) {
    if (showWaitingWhenFull && percentage != null && percentage >= 100) {
      return {
        state: "waiting",
        absolute: "",
        fullDateTime: "当前窗口满额，产生请求后才会启动重置倒计时",
        remainingSeconds: null,
        countdownText: "",
        fallbackText: "满额 · 使用后开始计时",
      };
    }
    return {
      state: "unknown",
      absolute: "",
      fullDateTime: "",
      remainingSeconds: null,
      countdownText: "",
      fallbackText: emptyText,
    };
  }

  const ts = Date.parse(resetTime);
  if (Number.isNaN(ts)) {
    return {
      state: "unknown",
      absolute: "",
      fullDateTime: resetTime,
      remainingSeconds: null,
      countdownText: "",
      fallbackText: resetTime,
    };
  }

  const resetDate = new Date(ts);
  const nowDate = new Date(nowMs);
  const sameDay =
    resetDate.getFullYear() === nowDate.getFullYear() &&
    resetDate.getMonth() === nowDate.getMonth() &&
    resetDate.getDate() === nowDate.getDate();

  const timeHm = `${pad2(resetDate.getHours())}:${pad2(resetDate.getMinutes())}`;
  const absolute = sameDay
    ? `今天 ${timeHm}`
    : `${pad2(resetDate.getMonth() + 1)}/${pad2(resetDate.getDate())} ${timeHm}`;
  const fullDateTime =
    `${resetDate.getFullYear()}-${pad2(resetDate.getMonth() + 1)}-${pad2(resetDate.getDate())} ` +
    `${pad2(resetDate.getHours())}:${pad2(resetDate.getMinutes())}:${pad2(resetDate.getSeconds())}`;

  const diffSeconds = (ts - nowMs) / 1000;
  if (diffSeconds <= 0) {
    return {
      state: "ready",
      absolute,
      fullDateTime,
      remainingSeconds: null,
      countdownText: "已到重置点",
      fallbackText: "",
    };
  }

  const parts = getChineseDurationParts(diffSeconds);
  const isUnderOneMinute = parts.segments.length === 0;
  return {
    state: "upcoming",
    absolute,
    fullDateTime,
    remainingSeconds: isUnderOneMinute ? null : diffSeconds,
    countdownText: isUnderOneMinute ? "1分钟内" : `${parts.text}后`,
    fallbackText: "",
  };
}
