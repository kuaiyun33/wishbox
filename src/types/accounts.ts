/** Rust 账号模块的 camelCase 返回契约；Option 字段始终使用 null */
export type RoutingMode = "auto" | "fixed";

/** JSON 导入按唯一账号身份统计的新增与更新数量 */
export type AuthImportResult = { added: number; updated: number };

/** 登录身份与订阅摘要 */
export type AuthSummary = {
  email: string | null;
  plan: string | null;
  subscriptionActiveStart: string | null;
  subscriptionActiveUntil: string | null;
  subscriptionLastChecked: string | null;
  accountId: string | null;
  userId: string | null;
  organizationId: string | null;
  accessTokenExp: number | null;
  idTokenExp: number | null;
  authMode: string | null;
};

/** 账号小时限额、每日限额与冷却规则 */
export type QuotaRule = {
  hourlyLimit: number | null;
  dailyLimit: number | null;
  cooldownMinutes: number;
};

/** 本地用量、远端额度与 Token 更新状态 */
export type UsageStats = {
  hourlyUsed: number;
  dailyUsed: number;
  detectedLimits: DetectedLimit[];
  detectedSummary: string | null;
  lastProbeAt: string | null;
  lastProbeStatus: string | null;
  lastError: string | null;
  lastUsedAt: string | null;
  estimatedResetAt: string | null;
  lastTokenRefreshAt: string | null;
  lastTokenRefreshStatus: string | null;
  lastTokenRefreshError: string | null;
  availableResetCount: number | null;
  availableResetExpiresAt: string | null;
};

/** 协议转换服务的上游健康状态 */
export type RouteHealth = {
  consecutiveFailures: number;
  activeConnections: number;
  lastRouteAt: string | null;
  lastStatus: string | null;
  lastError: string | null;
  cooldownReason: string | null;
};

/** 单个额度窗口及其重置时间 */
export type DetectedLimit = {
  window: string;
  used: number | null;
  limit: number | null;
  remaining: number | null;
  usedPercent: number | null;
  remainingPercent: number | null;
  resetAt: string | null;
  label: string | null;
};

/** API 账号的服务地址、模型与协议 */
export type ApiProviderConfig = {
  providerId: string;
  baseUrl: string;
  model: string;
  wireApi: string;
};

/** 原生额度重置安全判定；最终提交仍需实时读回 */
export type UsageResetSafety = {
  thresholdPercent: number;
  lowestRemainingPercent: number | null;
  blockedReason: string | null;
};

/** 发送给界面的账号信息，不包含登录密钥 */
export type AccountProfileView = {
  id: string;
  alias: string;
  note: string;
  enabled: boolean;
  priority: number;
  cooldownUntil: string | null;
  quotaRule: QuotaRule;
  summary: AuthSummary;
  apiConfig: ApiProviderConfig | null;
  usage: UsageStats;
  usageResetSafety: UsageResetSafety;
  routeHealth: RouteHealth;
  createdAt: string;
  updatedAt: string;
};

/** 账号操作记录 */
export type AppEvent = {
  ts: string;
  level: string;
  message: string;
};

/** 加密内容及其版本和随机数 */
export type SecretEnvelope = {
  v: number;
  alg: string;
  nonce: string;
  ciphertext: string;
};

/** 内部协议转换服务设置 */
export type RoutingSettings = {
  listenHost: string;
  port: number;
  enabled: boolean;
  riskConfirmed: boolean;
  appliedToCodex: boolean;
  mode: RoutingMode;
  fixedProfileId: string | null;
  stickyTtlSecs: number;
  logRetentionDays: number;
  encryptedAccessKey: SecretEnvelope | null;
};

/** HTTP 或 SOCKS 代理设置 */
export type ProxySettings = {
  enabled: boolean;
  url: string;
};

/** 账号模块的设备与维护设置 */
export type AppSettings = {
  codexHome: string | null;
  currentProfileId: string | null;
  autoSwitchEnabled: boolean;
  probeProxy: ProxySettings;
  autoTokenRefreshEnabled: boolean;
  autoRefreshIntervalSecs: number;
  backgroundTokenRefreshEnabled: boolean;
  backgroundTokenRefreshIntervalSecs: number;
  tokenRefreshThresholdSecs: number;
  autoProbeEnabled: boolean;
  autoProbeIntervalSecs: number;
  routing: RoutingSettings;
};

/** 账号页整体读回结果 */
export type StoreView = {
  settings: AppSettings;
  profiles: AccountProfileView[];
  events: AppEvent[];
};

/** 指定 Codex 目录的扫描结果 */
export type CodexHomeScan = {
  codexHome: string;
  exists: boolean;
  hasAuth: boolean;
  currentAuth: AuthSummary | null;
  migratable: string[];
  excluded: string[];
};

/** 配置文件位置、存在状态和文本 */
export type ConfigFileView = {
  path: string;
  exists: boolean;
  content: string;
};

/** 当前 Codex 目录的两个配置文件 */
export type CodexConfigFiles = {
  codexHome: string;
  authJson: ConfigFileView;
  configToml: ConfigFileView;
};

/** 浏览器授权会话与到期时间 */
export type OAuthLoginStartResponse = {
  loginId: string;
  authUrl: string;
  callbackUrl: string;
  expiresAt: string;
};

/** 重启后可恢复的授权会话 */
export type OAuthPendingSession = {
  session: OAuthLoginStartResponse;
  callbackReceived: boolean;
};

/** 迁移包内文件的完整性元数据 */
export type BundleFileMeta = {
  path: string;
  sha256: string;
  bytes: number;
};

/** 迁移包格式、账号数量与文件清单 */
export type BundleManifest = {
  format: string;
  version: number;
  exportedAt: string;
  platform: string;
  profileCount: number;
  includeConversations: boolean;
  files: BundleFileMeta[];
};

/** 批量保活的成功、跳过与失败统计 */
export type TokenRefreshBatchResult = {
  refreshed: number;
  skipped: number;
  failed: number;
  message: string;
};

/** 代理连通测试的 HTTP 状态与耗时 */
export type ProbeProxyTestResult = {
  status: string;
  httpStatus: number | null;
  proxyUrl: string;
  elapsedMs: number;
  message: string;
};

/** 迁移包导入统计 */
export type ImportResult = {
  importedProfiles: number;
  restoredFiles: number;
  skippedConversationFiles: number;
  skippedExpiredProfiles: number;
  message: string;
};
