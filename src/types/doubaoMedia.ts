/** 豆包媒体网关前后端 IPC 数据契约（与 Rust `src-tauri/src/doubao_media/models.rs` 保持一致）。 */

export interface DoubaoMediaConfig {
  gatewayPort: number;
  cdpPort: number;
  enabled: boolean;
  stopOnExit: boolean;
  browserBin: string;
  nodeBin: string;
  pythonBin: string;
  ffmpegBin: string;
  defaultProjectRoot: string;
  arkBaseUrl: string;
  arkAudioModel: string;
  arkImageModel: string;
  arkImageEnabled: boolean;
}

export interface VoiceCredentialsSummary {
  hasVoiceApiKey: boolean;
  maskedVoiceApiKey: string;
  hasAppId: boolean;
  maskedAppId: string;
  hasAccessKey: boolean;
  maskedAccessKey: string;
  configured: boolean;
}

export interface DetectedBrowser {
  name: string;
  path: string;
}

export interface RuntimeEnvInfo {
  engineDir: string;
  engineReady: boolean;
  dataDir: string;
  profileDir: string;
  nodeBin: string;
  nodeVersion: string;
  nodeReady: boolean;
  browserBin: string;
  browserName: string;
  browserReady: boolean;
  browserIsEmbedded?: boolean;
  detectedBrowsers: DetectedBrowser[];
  pythonBin: string;
  pythonPillowReady: boolean;
  ffmpegBin: string;
  ffmpegReady: boolean;
}

export type WorkerMode = "stopped" | "headless" | "visible" | "logging_in" | string;

export interface WorkerStatus {
  running: boolean;
  cdpAlive: boolean;
  loggedIn: boolean | null;
  mode: WorkerMode;
  port: number;
  cdpUrl: string;
  href: string;
  workerProcessCount: number;
  visibleWindowCount: number;
  personalDoubaoCount: number;
  error: string | null;
}

export interface GatewayStats {
  startedAt: string;
  imagesOk: number;
  audioOk: number;
  speechOk: number;
  errors: number;
}

export interface GatewayStatus {
  running: boolean;
  port: number;
  baseUrl: string;
  doubaoPending: number;
  imageReady: boolean;
  imageRecoveryHint: string | null;
  defaultImageProvider: string;
  defaultAudioProvider: string;
  defaultSpeechProvider: string;
  voicePresetCount: number;
  sfxPresetCount: number;
  stats: GatewayStats;
}

export type ArkKeyStrategy = "random" | "round-robin" | "least-used";

export interface ArkKeyEntry {
  id: string;
  label: string;
  maskedKey: string;
  enabled: boolean;
  status: string;
  cooldownRemainingSec: number;
  successCount: number;
  failCount: number;
  consecutiveFails: number;
  lastUsedAt: string;
  lastError: string;
  lastHttpStatus: number;
  createdAt: string;
}

export interface ArkPoolSummary {
  total: number;
  enabled: number;
  healthy: number;
  coolingDown: number;
  exhausted: number;
  invalid: number;
}

export interface ArkPoolState {
  strategy: ArkKeyStrategy | string;
  summary: ArkPoolSummary;
  keys: ArkKeyEntry[];
}

export interface McpClientStatus {
  id: string;
  name: string;
  serverName: string;
  configPath: string;
  configExists: boolean;
  installed: boolean;
  pointsToCurrent: boolean;
  hasBackup: boolean;
}

export interface IsolationReport {
  workerMode: string;
  workerProcessCount: number;
  visibleWindowCount: number;
  personalDoubaoCount: number;
  personalBrowserCount: number;
  profileDir: string;
  cdpPort: number;
  gatewayRunning: boolean;
  summary: string;
}

export interface DoubaoLogEntry {
  ts: string;
  level: string;
  source: string;
  message: string;
  detail: Record<string, unknown> | null;
}

export interface DoubaoLogsResponse {
  activity: DoubaoLogEntry[];
  requests: DoubaoLogEntry[];
  boot: string[];
}

export interface DoubaoMediaState {
  config: DoubaoMediaConfig;
  voiceCredentials: VoiceCredentialsSummary;
  env: RuntimeEnvInfo;
  worker: WorkerStatus;
  gateway: GatewayStatus;
  arkPool: ArkPoolState;
  autostartEnabled: boolean;
  autostartPlistPath: string;
  mcpClients: McpClientStatus[];
  mcpCommand: string;
  mcpScriptPath: string;
  cliScriptPath: string;
  lastError: string | null;
  updatedAt: string;
}

export interface UpdateConfigInput {
  gatewayPort?: number;
  cdpPort?: number;
  stopOnExit?: boolean;
  browserBin?: string;
  nodeBin?: string;
  pythonBin?: string;
  ffmpegBin?: string;
  defaultProjectRoot?: string;
  arkBaseUrl?: string;
  arkAudioModel?: string;
  arkImageModel?: string;
  arkImageEnabled?: boolean;
}

export interface UpdateCredentialsInput {
  voiceApiKey?: string;
  openspeechAppId?: string;
  openspeechAccessKey?: string;
  arkBaseUrl?: string;
  arkAudioModel?: string;
  arkImageModel?: string;
  arkImageEnabled?: boolean;
}

export interface AddArkKeyItem {
  label: string;
  apiKey: string;
}

export interface VoicePresetItem {
  id: string;
  name: string;
  speakerId: string;
  v3VoiceId?: string;
  persona?: string;
  defaultEmotion: string;
}

export interface SfxPresetItem {
  id: string;
  description: string;
}

export interface ConversationItem {
  conversationId: string;
  title?: string;
  active?: boolean;
  lastOutFile?: string;
  lastPrompt?: string;
  lastAssistantReply?: string;
  ratio?: string;
  transparent?: boolean;
  backgroundMode?: string;
  turnCount?: number;
  status?: string;
  errorCode?: string | null;
  updatedAt?: string;
  followUp?: {
    hasFollowUpOptions?: boolean;
    options?: string[];
  } | null;
}

export interface ConversationMessage {
  role: "user" | "assistant" | string;
  text: string;
  imageCount?: number;
}

export interface ConversationDetail {
  ok: boolean;
  conversationId: string;
  conversationTitle?: string;
  totalMessages?: number;
  messages: ConversationMessage[];
  ledger?: ConversationItem | null;
  canContinue?: boolean;
}

export interface PreviewFileResponse {
  file: string;
  mime: string;
  bytes: number;
  dataUrl: string;
}

export interface LegacyImportResult {
  importedKeys: number;
  skippedKeys: number;
  importedEnvFields: string[];
  sourceDir: string;
}

export type StudioMode = "image" | "audio" | "voice" | "sfx";

export interface StudioPrefill {
  mode: StudioMode;
  conversationId?: string;
  voice?: string;
  sfxPreset?: string;
  prompt?: string;
  ratio?: string;
  transparent?: boolean;
}
