/**
 * Antigravity 账号总览与会话 Token 用量 IPC 数据结构。
 *
 * 与 `src-tauri/src/antigravity/models.rs` 和 `src-tauri/src/antigravity/token_usage/types.rs`
 * 的 `camelCase` 序列化结构逐字段对应。
 */

// ==================== 账号总览 ====================

/** 单个模型或配额池剩余额度 */
export interface AntigravityModelQuota {
  name: string;
  displayName: string | null;
  percentage: number;
  resetTime: string;
  summaryExhausted?: boolean | null;
}

/** AI 积分信息 */
export interface AntigravityCreditInfo {
  creditType: string;
  creditAmount: string | null;
  minimumCreditAmountForUsage: string | null;
}

/** 配额摘要窗口 */
export interface AntigravityQuotaSummaryWindow {
  id: string;
  period: string;
  percentage: number;
}

/** 配额摘要分组 */
export interface AntigravityQuotaSummaryGroup {
  id: string;
  name: string;
  models?: string[];
  windows: AntigravityQuotaSummaryWindow[];
}

/** 账号配额快照 */
export interface AntigravityQuotaData {
  models: AntigravityModelQuota[];
  lastUpdated: number;
  quotaSummaryStale: boolean;
  quotaSummaryUpdatedAt?: number | null;
  quotaSummaryGroups?: AntigravityQuotaSummaryGroup[] | null;
  isForbidden: boolean;
  subscriptionTier: string | null;
  credits: AntigravityCreditInfo[];
  tierId: string | null;
  isGcpTos: boolean | null;
  projectId: string | null;
}

/** 配额查询错误信息 */
export interface AntigravityQuotaErrorInfo {
  code?: number | null;
  message: string;
  reason?: string | null;
  validationUrl?: string | null;
  timestamp: number;
}

/** 返回给前端的安全账号视图（不含明文 Token） */
export interface AntigravityAccountView {
  id: string;
  email: string;
  name: string | null;
  tags: string[];
  notes: string | null;
  hasRefreshToken: boolean;
  tokenExpiryTimestamp: number;
  projectId: string | null;
  isGcpTos: boolean | null;
  quota: AntigravityQuotaData | null;
  quotaError: AntigravityQuotaErrorInfo | null;
  disabled: boolean;
  disabledReason: string | null;
  disabledAt: number | null;
  usageUpdatedAt: number | null;
  createdAt: number;
  lastUsed: number;
  lastSwitchedAt: number | null;
}

/** 本机可导入来源探测 */
export interface AntigravityImportSources {
  cockpitToolsAvailable: boolean;
  cockpitToolsAccountCount: number;
  localDesktopAvailable: boolean;
  localIdeAvailable: boolean;
  appInstalled: boolean;
  ideInstalled: boolean;
}

/** Antigravity 账号管理持久化设置 */
export interface AntigravitySettings {
  autoRefreshEnabled: boolean;
  autoRefreshIntervalMins: number;
  autoSyncUsage: boolean;
  restartAppOnSwitch: boolean;
  confirmBeforeSwitch: boolean;
  lowQuotaThreshold: number;
}

/** 操作记录条目 */
export interface AntigravityActivityEvent {
  id: string;
  timestamp: number;
  action: string;
  summary: string;
  level: "info" | "success" | "warning" | "error" | string;
}

/** 账号总览页面快照 */
export interface AntigravityAccountsSnapshot {
  accounts: AntigravityAccountView[];
  currentAccountId: string | null;
  importSources: AntigravityImportSources;
  settings: AntigravitySettings;
  events: AntigravityActivityEvent[];
  lastAutoRefreshAt: number | null;
  nextAutoRefreshAt: number | null;
  dataDir: string;
}

/** Google 登录的配置来源，不包含客户端凭据 */
export type AntigravityOAuthStatus = "managed" | "custom" | "unconfigured";

/** 本次浏览器授权的地址和本机回调会话 */
export interface AntigravityOAuthSession {
  loginId: string;
  authUrl: string;
  redirectUri: string;
  expiresAt: string;
  callbackReceived: boolean;
}

/** 批量刷新配额统计 */
export interface AntigravityRefreshStats {
  total: number;
  success: number;
  failed: number;
  details: string[];
}

/** 账号切换结果 */
export interface AntigravitySwitchResult {
  account: AntigravityAccountView;
  restarted: boolean;
  warning: string | null;
}

/** 批量导入结果 */
export interface AntigravityImportResult {
  imported: AntigravityAccountView[];
  failed: string[];
}

// ==================== 会话 Token 用量 ====================

export type ConversationKind = "main" | "swarm" | "subagent";
export type ClientSourceKind = "desktop" | "cli";
export type DataSourceKind = "sqlite_db" | "rpc_cache" | "transcript_jsonl" | "summary_only";
export type TimeGranularity = "day" | "week" | "month";
export type DatePreset = "today" | "7d" | "30d" | "month" | "all" | "custom";
export type SortDirection = "asc" | "desc";

export type ConversationSortField =
  | "lastModifiedTime"
  | "totalTokens"
  | "inputTokens"
  | "outputTokens"
  | "combinedOutputTokens"
  | "thinkingTokens"
  | "cacheReadTokens"
  | "estimatedCostUsd"
  | "stepCount"
  | "turnCount"
  | "title"
  | "kind"
  | "workspace"
  | "model";

/** 精确 API Token 汇总（outputTokens 已严格剔除 thinkingTokens） */
export interface ExactTokenTotals {
  inputTokens: number;
  outputTokens: number;
  thinkingTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  totalTokens: number;
}

/** 单轮估算 Token */
export interface TurnEstimatedTotals {
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
}

/** 缺失 API 用量遥测时的启发式估算 Token（绝不混入 exact） */
export interface EstimatedTokenTotals {
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  estimatedTurnCount: number;
}

/** 单轮响应 Token 记录 */
export interface TurnUsageRecord {
  stepIndex: number;
  timestamp: string | null;
  modelId: string;
  modelDisplayName: string;
  rawModelEnum?: string | null;
  responseModel?: string | null;
  apiProvider: string;
  isExact: boolean;
  source: DataSourceKind;
  status: number;
  exact: ExactTokenTotals;
  estimated: TurnEstimatedTotals;
  estimatedCostUsd: number;
  cacheSavingsUsd: number;
  messageId?: string | null;
}

/** 单会话内按模型聚合切片 */
export interface ConversationModelSlice {
  modelId: string;
  modelDisplayName: string;
  apiProvider: string;
  turnCount: number;
  exact: ExactTokenTotals;
  estimatedTotalTokens: number;
  estimatedCostUsd: number;
  cacheSavingsUsd: number;
}

/** 子会话（Swarm / Subagent）引用 */
export interface ChildConversationRef {
  conversationId: string;
  title: string;
  agentName: string;
  kind: ConversationKind;
  exactTotalTokens: number;
  estimatedTotalTokens: number;
}

/** 会话列表摘要条目 */
export interface ConversationSummaryItem {
  conversationId: string;
  title: string;
  displayTitle: string;
  preview: string;
  kind: ConversationKind;
  clientSource: ClientSourceKind;
  hasSwarmChildren: boolean;
  agentName: string;
  parentConversationId: string;
  parentTitle: string;
  nestingDepth: number;
  workspaceUri: string;
  workspacePath: string;
  workspaceName: string;
  projectId: string;
  status: string;
  createdAt: string | null;
  lastModifiedTime: string;
  stepCount: number;
  turnCount: number;
  exactTurnCount: number;
  estimatedTurnCount: number;
  primaryModelId: string;
  primaryModelDisplayName: string;
  models: string[];
  modelDisplayNames: string[];
  dataSource: DataSourceKind;
  exact: ExactTokenTotals;
  estimated: EstimatedTokenTotals;
  estimatedCostUsd: number;
  cacheSavingsUsd: number;
}

/** 工具调用次数汇总 */
export interface ToolCallSummary {
  toolName: string;
  count: number;
}

/** 单会话深度上下文执行审计 */
export interface ConversationContextAudit {
  peakContextTokens: number;
  latestContextTokens: number;
  contextLimitTokens: number;
  peakContextPercent: number;
  userPromptCount: number;
  assistantTurnCount: number;
  toolCallCount: number;
  commandExecutionCount: number;
  fileReadCount: number;
  fileEditCount: number;
  subagentSpawnCount: number;
  compactionCount: number;
  compactionSteps: number[];
  topTools: ToolCallSummary[];
  activeFiles: string[];
}

/** 单会话完整详情（展平 summary） */
export interface ConversationDetail extends ConversationSummaryItem {
  modelBreakdown: ConversationModelSlice[];
  turns: TurnUsageRecord[];
  children: ChildConversationRef[];
  audit: ConversationContextAudit;
}

/** 按模型汇总 */
export interface ModelUsageSummary {
  modelId: string;
  modelDisplayName: string;
  apiProvider: string;
  conversationCount: number;
  turnCount: number;
  exactTurnCount: number;
  estimatedTurnCount: number;
  exact: ExactTokenTotals;
  estimatedTotalTokens: number;
  sharePercent: number;
  estimatedCostUsd: number;
  cacheSavingsUsd: number;
}

/** 按工作区汇总 */
export interface WorkspaceUsageSummary {
  workspaceKey: string;
  workspacePath: string;
  workspaceName: string;
  conversationCount: number;
  turnCount: number;
  exact: ExactTokenTotals;
  estimatedTotalTokens: number;
  sharePercent: number;
  estimatedCostUsd: number;
  lastActiveTime: string | null;
}

/** 按会话类型汇总 */
export interface KindUsageSummary {
  kind: ConversationKind;
  conversationCount: number;
  turnCount: number;
  exact: ExactTokenTotals;
  estimatedTotalTokens: number;
  sharePercent: number;
  estimatedCostUsd: number;
}

/** 趋势图时间桶 */
export interface TimeBucketPoint {
  bucketKey: string;
  label: string;
  startDate: string;
  endDate: string;
  turnCount: number;
  conversationCount: number;
  exact: ExactTokenTotals;
  estimatedTotalTokens: number;
  estimatedCostUsd: number;
}

/** 活跃热力图单日节点 */
export interface HeatmapDayPoint {
  date: string;
  totalTokens: number;
  inputTokens: number;
  outputTokens: number;
  thinkingTokens: number;
  cacheTokens: number;
  turnCount: number;
  conversationCount: number;
  estimatedCostUsd: number;
  /** 0 (无) .. 4 (峰值) */
  level: number;
}

/** 扫描元数据 */
export interface ScanMetadata {
  dataDir: string;
  dataDirExists: boolean;
  scannedAt: string;
  scanDurationMs: number;
  totalDbFiles: number;
  cacheHits: number;
  cacheMisses: number;
  rpcCacheSessionsFound: number;
  brainDirsFound: number;
  cliSessionsFound: number;
  warnings: string[];
}

export interface CatalogModelOption {
  modelId: string;
  modelDisplayName: string;
  count: number;
}

export interface CatalogWorkspaceOption {
  workspaceKey: string;
  workspaceName: string;
  workspacePath: string;
  count: number;
}

export interface FilterOptionsCatalog {
  models: CatalogModelOption[];
  workspaces: CatalogWorkspaceOption[];
  minDate: string | null;
  maxDate: string | null;
}

/** 仪表盘核心 KPI */
export interface KpiSummary {
  exact: ExactTokenTotals;
  estimated: EstimatedTokenTotals;
  totalConversations: number;
  mainConversations: number;
  swarmConversations: number;
  subagentConversations: number;
  desktopConversations: number;
  cliConversations: number;
  totalSteps: number;
  totalTurns: number;
  exactTurns: number;
  estimatedTurns: number;
  exactCoveragePercent: number;
  activeDays: number;
  avgExactTokensPerActiveDay: number;
  avgExactTokensPerConversation: number;
  estimatedCostUsd: number;
  cacheSavingsUsd: number;
}

export interface AppliedFilters {
  preset: DatePreset;
  from: string | null;
  to: string | null;
  granularity: TimeGranularity;
  model: string;
  workspace: string;
  kind: string;
  search: string;
  tzOffsetMinutes: number;
}

export interface DashboardSummaryResponse {
  scan: ScanMetadata;
  filters: AppliedFilters;
  catalog: FilterOptionsCatalog;
  kpi: KpiSummary;
  timeSeries: TimeBucketPoint[];
  heatmap: HeatmapDayPoint[];
  byModel: ModelUsageSummary[];
  byWorkspace: WorkspaceUsageSummary[];
  byKind: KindUsageSummary[];
}

export interface ConversationListResponse {
  items: ConversationSummaryItem[];
  totalItems: number;
  page: number;
  pageSize: number;
  totalPages: number;
  sort: ConversationSortField;
  order: SortDirection;
}

export interface ConversationDetailResponse {
  scan: ScanMetadata;
  conversation: ConversationDetail;
}

export interface AntigravityRehydrateStatus {
  enabled: boolean;
  scriptInstalled: boolean;
  pythonAvailable: boolean;
  pythonCommand: string | null;
  pythonVersion: string | null;
  hooksConfigPath: string;
  scriptPath: string;
}

export interface AntigravityTokenUsageSettings {
  customDataDir: string | null;
  effectiveDataDir: string;
  defaultDataDir: string;
  isCustomDataDir: boolean;
  rehydrate: AntigravityRehydrateStatus;
}

export interface DashboardQueryRequest {
  preset?: string;
  from?: string;
  to?: string;
  granularity?: string;
  model?: string;
  workspace?: string;
  kind?: string;
  search?: string;
  tzOffsetMinutes?: number;
  sort?: string;
  order?: string;
  page?: number;
  pageSize?: number;
}

export interface DashboardBundleResponse {
  summary: DashboardSummaryResponse;
  conversations: ConversationListResponse;
  settings: AntigravityTokenUsageSettings;
}
