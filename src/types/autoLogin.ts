/** Codex 自动登录与后台自动重授权的 IPC 数据契约；绝不包含密码或 2FA 明文 */

export type AutoLoginJobReason = "manual" | "reauth";

export type AutoLoginJobStatus = "queued" | "running" | "pending" | "success" | "failed";

/** 自动登录与后台自动重授权策略配置 */
export interface AutoLoginSettings {
  autoReauth: boolean;
  concurrency: number;
  cooldownMinutes: number;
  retryLimit: number;
  joinApiPool: boolean;
  /** 本机首次登录成功后提醒手动更换 2FA。 */
  remindTwofaOnFirstLogin: boolean;
}

/** 自动登录设置的局部更新参数 */
export type AutoLoginSettingsPatch = Partial<AutoLoginSettings>;

/** 自动登录成功写入 Wishbox 后的账号摘要 */
export interface AutoLoginAccountSummary {
  profileId: string;
  email: string;
  plan: string;
  hourlyRemaining: number | null;
  weeklyRemaining: number | null;
  joinedApiPool: boolean;
}

/** 单个自动登录任务运行态 */
export interface AutoLoginJob {
  id: string;
  email: string;
  reason: AutoLoginJobReason;
  status: AutoLoginJobStatus;
  phase: string;
  message: string;
  error: string | null;
  errorCode: string | null;
  screenshotPath?: string | null;
  diagnosticSummary?: string | null;
  account: AutoLoginAccountSummary | null;
  /** 后端在任务成功时确定的单次提醒，历史任务不补发。 */
  twofaReminder?: boolean;
  /** 任务入队时间（Unix 毫秒）。 */
  queuedAt: number;
  startedAt: number | null;
  finishedAt: number | null;
}

/** 等待用户补录的邮箱验证码请求 */
export interface PendingEmailRequest {
  jobId: string;
  email: string;
  hasPickupUrl: boolean;
  reason: string;
  requestedAt: number;
}

/** 自动登录整体运行快照 */
export interface AutoLoginState {
  running: boolean;
  settings: AutoLoginSettings;
  jobs: AutoLoginJob[];
  pending: PendingEmailRequest[];
}

/** 本地加密保存的密钥账号串脱敏摘要 */
export interface SavedLoginRow {
  email: string;
  profileId: string | null;
  enabled: boolean;
  hasPickupUrl: boolean;
  createdAt: number;
  updatedAt: number;
  lastLoginAt: number | null;
  lastError: string | null;
  errorCode: string | null;
  failCount: number;
  nextAttemptAt: number | null;
  lastScreenshotPath?: string | null;
}

/** 批量解析失败行，后端原始字段仅包含行号和错误原因 */
export interface BatchParseError {
  index: number;
  error: string;
}

/** 批量解析重复邮箱行 */
export interface BatchDuplicate {
  index: number;
  email: string;
}

/** 批量提交结果统计，后端原始字段 */
export interface AutoLoginBatchResult {
  /** 本次加密新增或更新的账号数 */
  saved: number;
  queued: number;
  errors: BatchParseError[];
  duplicates: BatchDuplicate[];
}
