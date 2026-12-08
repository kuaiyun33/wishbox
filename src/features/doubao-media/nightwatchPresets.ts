/**
 * 验证助手自定义接口预设、协议元数据与前端地址预览/兜底工具。
 */

export type NightwatchProtocol =
  | "openai-completions"
  | "openai-responses"
  | "anthropic-messages"
  | "google-generative-ai";

export interface ProtocolMeta {
  value: NightwatchProtocol;
  label: string;
  shortLabel: string;
  defaultPath: string;
  placeholderUrl: string;
  hint: string;
}

export interface ProviderPreset {
  id: string;
  label: string;
  protocol: NightwatchProtocol;
  baseUrl: string;
  chatPath: string;
  allowEmptyKey?: boolean;
  description: string;
}

export interface DiscoveredModel {
  id: string;
  name: string;
  supportsVision: boolean | null;
  contextWindow?: number;
  maxTokens?: number;
  ownedBy?: string;
}

export interface DiscoveryAttempt {
  url: string;
  auth: string;
  status: number;
  elapsedMs: number;
  ok: boolean;
  reason: string;
}

export interface NightwatchConfigView {
  ok: boolean;
  file: string;
  exists: boolean;
  provider?: string;
  protocol?: string;
  baseUrl: string;
  model: string;
  fallbackModels?: string[];
  models?: string[];
  chatPath: string;
  timeoutMs: string;
  autopass: boolean;
  hasKey: boolean;
  keyHint: string;
  error?: string;
}

export interface NightwatchTestResult {
  ok: boolean;
  status?: number;
  elapsedMs?: number;
  model?: string;
  protocol?: string;
  endpointUrl?: string;
  fallbackUsed?: boolean;
  attemptedModels?: string[];
  reply?: string | null;
  error?: string | null;
}

export const PROTOCOL_OPTIONS: readonly ProtocolMeta[] = [
  {
    value: "openai-completions",
    label: "OpenAI Chat Completions",
    shortLabel: "Completions",
    defaultPath: "/chat/completions",
    placeholderUrl: "https://api.openai.com/v1",
    hint: "最通用协议，适配 OpenAI、One-API / New-API、OpenRouter、方舟与 Ollama",
  },
  {
    value: "openai-responses",
    label: "OpenAI Responses API",
    shortLabel: "Responses",
    defaultPath: "/responses",
    placeholderUrl: "https://api.openai.com/v1",
    hint: "新版 OpenAI / Codex 网关接口，使用 input_text + input_image 负载",
  },
  {
    value: "anthropic-messages",
    label: "Anthropic Messages",
    shortLabel: "Anthropic",
    defaultPath: "/v1/messages",
    placeholderUrl: "https://api.anthropic.com",
    hint: "Claude 官方与兼容反代；x-api-key 鉴权失败时自动兜底重试 Bearer",
  },
  {
    value: "google-generative-ai",
    label: "Google Gemini",
    shortLabel: "Gemini",
    defaultPath: "/models/{model}:generateContent",
    placeholderUrl: "https://generativelanguage.googleapis.com/v1beta",
    hint: "Gemini 原生接口，自动替换路径中的 {model} 占位符并附带 x-goog-api-key",
  },
];

export const PROVIDER_PRESETS: readonly ProviderPreset[] = [
  {
    id: "codex-local",
    label: "本机 Codex",
    protocol: "openai-completions",
    baseUrl: "http://127.0.0.1:1455/v1",
    chatPath: "/chat/completions",
    description: "自动读取随心百宝内置 Codex 服务地址与密钥",
  },
  {
    id: "openai",
    label: "OpenAI",
    protocol: "openai-completions",
    baseUrl: "https://api.openai.com/v1",
    chatPath: "/chat/completions",
    description: "OpenAI 官方接口",
  },
  {
    id: "anthropic",
    label: "Anthropic",
    protocol: "anthropic-messages",
    baseUrl: "https://api.anthropic.com",
    chatPath: "/v1/messages",
    description: "Claude 官方 Messages 接口",
  },
  {
    id: "google",
    label: "Gemini",
    protocol: "google-generative-ai",
    baseUrl: "https://generativelanguage.googleapis.com/v1beta",
    chatPath: "/models/{model}:generateContent",
    description: "Google AI Studio 原生接口",
  },
  {
    id: "openrouter",
    label: "OpenRouter",
    protocol: "openai-completions",
    baseUrl: "https://openrouter.ai/api/v1",
    chatPath: "/chat/completions",
    description: "多厂商聚合网关",
  },
  {
    id: "ark",
    label: "火山方舟",
    protocol: "openai-completions",
    baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
    chatPath: "/chat/completions",
    description: "火山方舟 OpenAI 兼容 v3 接口",
  },
  {
    id: "ollama",
    label: "Ollama",
    protocol: "openai-completions",
    baseUrl: "http://127.0.0.1:11434/v1",
    chatPath: "/chat/completions",
    allowEmptyKey: true,
    description: "本机 Ollama（支持免 API Key 与 /api/tags 兜底）",
  },
  {
    id: "custom",
    label: "自定义",
    protocol: "openai-completions",
    baseUrl: "",
    chatPath: "/chat/completions",
    description: "保留当前地址与协议手动配置",
  },
];

export const TIMEOUT_PRESETS = [
  { label: "30s", value: 30_000 },
  { label: "60s", value: 60_000 },
  { label: "120s", value: 120_000 },
] as const;

export const MIN_TIMEOUT_MS = 3_000;
export const MAX_TIMEOUT_MS = 300_000;
export const DEFAULT_TIMEOUT_MS = 60_000;

const ACTION_SUFFIXES = [
  "/chat/completions",
  "/completions",
  "/responses",
  "/messages",
  "/embeddings",
  "/images/generations",
  "/images/edits",
  ":streamgeneratecontent",
  ":generatecontent",
];

export function normalizeProtocol(raw: unknown): NightwatchProtocol {
  const s = typeof raw === "string" ? raw.trim().toLowerCase() : "";
  if (s === "openai-responses" || s === "responses") return "openai-responses";
  if (s === "anthropic-messages" || s === "anthropic" || s === "claude") return "anthropic-messages";
  if (s === "google-generative-ai" || s === "gemini" || s === "google") return "google-generative-ai";
  return "openai-completions";
}

export function getProtocolMeta(protocol: NightwatchProtocol): ProtocolMeta {
  return PROTOCOL_OPTIONS.find((item) => item.value === protocol) ?? PROTOCOL_OPTIONS[0];
}

export function defaultPathForProtocol(protocol: NightwatchProtocol): string {
  return getProtocolMeta(protocol).defaultPath;
}

export function collapseDoubledVersion(url: string): string {
  let next = url;
  for (const [from, to] of [
    ["/v1/v1", "/v1"],
    ["/v1beta/v1beta", "/v1beta"],
    ["/v1alpha/v1alpha", "/v1alpha"],
  ] as const) {
    while (next.includes(from)) next = next.replace(from, to);
  }
  return next;
}

export function stripActionSuffixes(rawUrl: string): string {
  const trimmed = rawUrl.trim().replace(/\/+$/, "");
  const split = trimmed.indexOf("://");
  if (split < 0) return trimmed;
  const rest = trimmed.slice(split + 3);
  const slash = rest.indexOf("/");
  if (slash < 0) return trimmed;
  const host = rest.slice(0, slash);
  let pathname = (rest.slice(slash).split("?")[0] ?? "").replace(/\/+$/, "");
  pathname = pathname.replace(/\/models\/[^/]+:(?:stream)?generatecontent$/i, "").replace(/\/+$/, "");
  for (;;) {
    const lower = pathname.toLowerCase();
    const suffix = ACTION_SUFFIXES.find((item) => lower.endsWith(item));
    if (!suffix) break;
    pathname = pathname.slice(0, -suffix.length).replace(/\/+$/, "");
  }
  return pathname === "" || pathname === "/"
    ? `${trimmed.slice(0, split)}://${host}`
    : `${trimmed.slice(0, split)}://${host}${pathname}`;
}

export function normalizeBaseUrl(raw: string): string {
  const s = raw.trim().replace(/\/+$/, "");
  if (!s) return "";
  if (!s.includes("://")) return s;
  return stripActionSuffixes(s);
}

export function hasActionSuffix(raw: string): boolean {
  const trimmed = raw.trim().replace(/\/+$/, "");
  if (!trimmed.includes("://")) return false;
  return stripActionSuffixes(trimmed) !== trimmed;
}

export function validateBaseUrl(raw: string): { valid: boolean; reason?: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { valid: true };
  const candidate = /^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
  try {
    const u = new URL(candidate);
    if (u.protocol !== "http:" && u.protocol !== "https:") {
      return { valid: false, reason: "仅支持 http:// 或 https:// 接口地址" };
    }
    if (!u.hostname) {
      return { valid: false, reason: "请输入包含主机名的有效地址" };
    }
    return { valid: true };
  } catch {
    return { valid: false, reason: "请输入有效的 HTTP 或 HTTPS 地址" };
  }
}

export function isLocalOrOllamaUrl(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  const candidate = /^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
  try {
    const u = new URL(candidate);
    const host = u.hostname.toLowerCase();
    return (
      host === "localhost" ||
      host === "127.0.0.1" ||
      host === "::1" ||
      host === "[::1]" ||
      host.includes("ollama") ||
      u.port === "11434"
    );
  } catch {
    return false;
  }
}

export function normalizeChatPath(raw: string, protocol: NightwatchProtocol): string {
  const trimmed = raw.trim() || defaultPathForProtocol(protocol);
  return trimmed.startsWith("/") ? trimmed : `/${trimmed}`;
}

export function clampTimeout(raw: unknown): number {
  const n = Number(raw);
  if (!Number.isFinite(n) || n <= 0) return DEFAULT_TIMEOUT_MS;
  return Math.max(MIN_TIMEOUT_MS, Math.min(MAX_TIMEOUT_MS, Math.round(n)));
}

export function buildEndpointPreview(
  rawBase: string,
  protocol: NightwatchProtocol,
  rawPath: string,
  model: string,
): string {
  const trimmed = rawBase.trim().replace(/\/+$/, "");
  if (!trimmed) return "";
  const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
  const cleanBase = stripActionSuffixes(withScheme);
  let path = normalizeChatPath(rawPath, protocol);
  if (path.includes("{model}")) {
    path = path.replace(/\{model\}/g, model.trim() || "{model}");
  }
  return collapseDoubledVersion(`${cleanBase}${path}`);
}

export function parseModelIds(raw: string | readonly string[]): string[] {
  const list = Array.isArray(raw) ? raw : String(raw || "").split(/[\n,，]+/);
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of list) {
    const id = String(item || "").trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    out.push(id);
  }
  return out;
}

export function formatContextWindow(tokens?: number): string {
  if (!tokens || tokens <= 0) return "";
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000;
    return `${Number.isInteger(m) ? m : m.toFixed(1)}M`;
  }
  if (tokens >= 1_000) {
    return `${Math.round(tokens / 1_000)}K`;
  }
  return String(tokens);
}

export function shortUrlTail(url: string): string {
  try {
    const u = new URL(url);
    return `${u.pathname}${u.search}`;
  } catch {
    return url;
  }
}

export function ensureV1BaseUrl(raw: string): string {
  const clean = raw.trim().replace(/\/+$/, "");
  if (!clean) return "";
  if (/\/v\d+(?:beta|alpha)?$/i.test(clean)) return clean;
  return `${clean}/v1`;
}
