/** Codex 服务前后端类型契约（严格匹配 Rust camelCase 序列化）。 */

export type AccessScope = "localhost" | "lan";
export type ClientBaseUrlHost = "127.0.0.1" | "localhost";

export type RoutingStrategy =
  | "auto"
  | "random"
  | "single_account"
  | "quota_high_first"
  | "quota_low_first"
  | "plan_high_first"
  | "plan_low_first"
  | "expiry_soon_first"
  | "five_hour_reset_soon_first"
  | "custom";

export type AccountSpeedTier = "standard" | "fast" | "ultrafast";
export type RequestKind = "text" | "image_generation" | "image_edit" | "other";

export interface CustomRoutingRule {
  accountId: string;
  priority: number;
  weight: number;
  isBackup: boolean;
  isPreferred: boolean;
}

export interface AccountModelRule {
  accountId: string;
  excludedModels: string[];
}

export interface AccountQuotaFloors {
  hourlyPercent: number | null;
  weeklyPercent: number | null;
}

export interface ModelAliasRule {
  sourceModel: string;
  alias: string;
  fork: boolean;
}

export interface ModelPricing {
  modelId: string;
  inputUsdPerMillion: number;
  outputUsdPerMillion: number;
  cachedInputUsdPerMillion: number | null;
}

export interface NamedAccountPool {
  id: string;
  label: string;
  accountIds: string[];
}

export interface ServiceApiKey {
  id: string;
  label: string;
  key: string;
  inheritAccountPool: boolean;
  accountPoolId: string | null;
  accountIds: string[];
  priorityAccountIds: string[];
  modelPrefix: string | null;
  allowedModels: string[];
  excludedModels: string[];
  maxReasoningEffort: string | null;
  tokenLimit: number | null;
  tokenUsed: number;
  enabled: boolean;
  createdAt: number;
  updatedAt: number;
  lastUsedAt: number | null;
}

export interface ServiceTimeouts {
  upstreamConnectTimeoutMs: number;
  streamOpenTimeoutMs: number;
  streamIdleTimeoutMs: number;
  requestTimeoutMs: number;
}

export interface CodexServiceCollection {
  enabled: boolean;
  port: number;
  apiKey: string;
  apiKeys: ServiceApiKey[];
  accountPools: NamedAccountPool[];
  accessScope: AccessScope;
  clientBaseUrlHost: ClientBaseUrlHost;
  upstreamProxyUrl: string | null;
  routingStrategy: RoutingStrategy;
  customRoutingRules: CustomRoutingRule[];
  accountModelRules: AccountModelRule[];
  accountQuotaFloors: Record<string, AccountQuotaFloors>;
  accountSpeeds: Record<string, AccountSpeedTier>;
  defaultSpeedTier?: AccountSpeedTier;
  accountConcurrencyLimits: Record<string, number>;
  modelAliases: ModelAliasRule[];
  excludedModels: string[];
  modelPricingVersion: number;
  modelPricings: ModelPricing[];
  debugLogs: boolean;
  requestPayloadLogging: boolean;
  immediateSseResponse: boolean;
  maxConcurrentImageRequests: number;
  maxAccountConcurrency: number;
  accountConcurrencyWaitMs: number;
  sessionAffinity: boolean;
  sessionAffinityTtlMs: number;
  /** 账号级会话/线程/缓存键隔离映射（默认开启，避免跨号共享会话标识）。 */
  sessionIdentityMapping?: boolean;
  maxRetryCredentials: number;
  maxRetryIntervalMs: number;
  timeouts: ServiceTimeouts;
  activeTimeoutPresetId: string;
  disableCooling: boolean;
  /** 上游过载 / 5xx / 瞬时限流等非账号故障的最长软冷却时长（毫秒，默认 30000，0 表示不冷却）。 */
  transientCooldownMs: number;
  restrictFreeAccounts: boolean;
  accountIds: string[];
  pausedAccountIds: string[];
  desktopCapsuleEnabled: boolean;
  restartCodexOnTakeover: boolean;
  logRetentionDays: number;
  createdAt: number;
  updatedAt: number;
}

export interface UsageStatsSummary {
  requestCount: number;
  successCount: number;
  failureCount: number;
  totalLatencyMs: number;
  totalFirstResponseMs: number;
  firstResponseSamples: number;
  totalOutputGenerationMs: number;
  speedOutputTokens: number;
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  cachedTokens: number;
  reasoningTokens: number;
  estimatedCostUsd: number;
}

export interface AccountUsageStat {
  accountId: string;
  alias: string;
  email: string;
  usage: UsageStatsSummary;
  updatedAt: number;
}

export interface ModelUsageStat {
  modelId: string;
  usage: UsageStatsSummary;
  updatedAt: number;
}

export interface ApiKeyUsageStat {
  apiKeyId: string;
  label: string;
  usage: UsageStatsSummary;
  updatedAt: number;
}

export interface UsageTrendPoint {
  bucketStart: number;
  usage: UsageStatsSummary;
}

export interface ServiceStatsWindow {
  since: number;
  until: number;
  updatedAt: number;
  totals: UsageStatsSummary;
  accounts: AccountUsageStat[];
  models: ModelUsageStat[];
  apiKeys: ApiKeyUsageStat[];
  trend: UsageTrendPoint[];
  trendHourly: boolean;
}

export interface ServiceRequestLog {
  id: number;
  timestamp: number;
  requestId: string;
  /** 客户端原始 x-client-request-id 请求头（仅作排障关联；部分客户端会在整个会话内复用）。 */
  clientRequestId: string | null;
  accountId: string;
  accountAlias: string;
  accountEmail: string;
  apiKeyId: string;
  apiKeyLabel: string;
  clientProtocol: string;
  upstreamProtocol: string;
  modelId: string;
  requestedModel: string;
  upstreamModel: string;
  requestKind: RequestKind;
  reasoningEffort: string | null;
  success: boolean;
  httpStatus: number | null;
  errorCategory: string;
  errorMessage: string;
  latencyMs: number;
  firstResponseMs: number | null;
  outputGenerationMs: number | null;
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  cachedTokens: number;
  reasoningTokens: number;
  estimatedCostUsd: number;
  sessionId: string | null;
  threadId: string | null;
  peerIp: string;
  fallbackNote: string | null;
}

export interface ServiceRequestDetail {
  log: ServiceRequestLog;
  requestPayload: string | null;
  responsePayload: string | null;
  attemptsJson: string | null;
}

export interface RequestLogQuery {
  page: number;
  pageSize: number;
  startAt?: number | null;
  endAt?: number | null;
  accountId?: string | null;
  apiKeyId?: string | null;
  modelQuery?: string | null;
  search?: string | null;
  success?: boolean | null;
  protocol?: string | null;
}

export interface RequestLogPage {
  items: ServiceRequestLog[];
  total: number;
  page: number;
  pageSize: number;
  totalPages: number;
}

export interface AccountHealthState {
  accountId: string;
  alias: string;
  email: string;
  available: boolean;
  paused: boolean;
  activeConnections: number;
  consecutiveFailures: number;
  lastSuccessAt: number | null;
  lastFailureAt: number | null;
  lastFailureStatus: number | null;
  lastFailureCategory: string | null;
  lastFailureMessage: string | null;
  cooldownUntil: number | null;
  cooldownRemainingMs: number;
  schedulerReason: string | null;
  fiveHourRemainingPercent: number | null;
  weeklyRemainingPercent: number | null;
}

export interface PlanQuotaSummary {
  plan: string;
  count: number;
  availableCount: number;
  /** 同套餐成员 5h 剩余百分比之和（可超过 100%）。 */
  fiveHourRemainingPercent: number | null;
  /** 同套餐成员周剩余百分比之和（可超过 100%）。 */
  weeklyRemainingPercent: number | null;
}

export interface PoolQuotaOverview {
  totalAccounts: number;
  availableAccounts: number;
  pausedAccounts: number;
  coolingAccounts: number;
  quotaLimitedAccounts: number;
  inactiveAccounts: number;
  abnormalAccounts: number;
  /** 账号池成员 5h 剩余百分比之和（可超过 100%）。 */
  fiveHourRemainingPercent: number | null;
  /** 账号池成员周剩余百分比之和（可超过 100%）。 */
  weeklyRemainingPercent: number | null;
  plans: PlanQuotaSummary[];
}

export interface ProfileAttachmentState {
  codexHome: string;
  attached: boolean;
  configAttached: boolean;
  authAttached: boolean;
  modelProvider: string | null;
  baseUrl: string | null;
  expectedBaseUrl: string;
  hasBackup: boolean;
  diagnostics: string[];
}

export interface DesktopCapsuleStatus {
  enabled: boolean;
  serviceRunning: boolean;
  active: boolean;
  desktopInstalled: boolean;
  desktopAppPath: string | null;
  desktopRunning: boolean;
  cdpPort: number | null;
  connectedTargets: number;
  injected: boolean;
  needsCdpRelaunch: boolean;
  lastPushedAt: number | null;
  lastError: string | null;
  fiveHourPercent: number | null;
  weeklyPercent: number | null;
  tokensPerSecond: number | null;
  cacheHitRate: number | null;
  sampleRequests: number;
  currentThreadId: string | null;
}

/** 从 OAuth 上游刷新模型目录的账号级结果。 */
export interface CodexModelRefreshReport {
  updatedAccounts: number;
  failedAccounts: number;
  firstError: string | null;
}

export interface CodexServiceState {
  collection: CodexServiceCollection;
  running: boolean;
  activeConnections: number;
  baseUrl: string;
  lanBaseUrl: string | null;
  modelIds: string[];
  modelIdsByKey: Record<string, string[]>;
  modelPricingPresets: ModelPricing[];
  lastError: string | null;
  defaultProfile: ProfileAttachmentState;
  quotaOverview: PoolQuotaOverview;
  accountHealth: AccountHealthState[];
  desktopCapsule: DesktopCapsuleStatus;
  dailyStats: ServiceStatsWindow;
}

export interface AccountApiDetail {
  accountId: string;
  inPool: boolean;
  paused: boolean;
  serviceRunning: boolean;
  serviceBaseUrl: string;
  health: AccountHealthState | null;
  quotaFloors: AccountQuotaFloors;
  concurrencyLimit: number | null;
  speedTier: AccountSpeedTier | null;
  excludedModels: string[];
  customRule: CustomRoutingRule;
  namedPoolLabels: string[];
  scopedApiKeyLabels: string[];
  statsToday: UsageStatsSummary;
  statsAll: UsageStatsSummary;
  recentLogs: ServiceRequestLog[];
}

export interface AppendMembersResult {
  state: CodexServiceState;
  addedAccountIds: string[];
  skippedAccountIds: string[];
  message: string;
}

export interface ServiceTestRequest {
  model?: string | null;
  apiKeyId?: string | null;
  protocol?: string | null;
  prompt?: string | null;
}

export interface ServiceTestResult {
  ok: boolean;
  protocol: string;
  modelId: string;
  httpStatus: number | null;
  latencyMs: number;
  accountId: string | null;
  accountAlias: string | null;
  output: string | null;
  inputTokens: number;
  outputTokens: number;
  cachedTokens: number;
  error: string | null;
}

export interface ClaudeCodeSettingsPreview {
  path: string;
  applied: boolean;
  hasBackup: boolean;
  baseUrl: string;
  apiKeyLabel: string;
  changes: Record<string, string>;
}

export interface CliLaunchPlan {
  command: string;
  baseUrl: string;
  workingDir: string;
  keyLabel: string;
  launched: boolean;
}
