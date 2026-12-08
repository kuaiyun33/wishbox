<script setup lang="ts">
/**
 * 豆包媒体网关 · 验证助手（Nightwatch）Agent 级自定义接口配置抽屉
 *
 * 能力对齐 dsh-desktop 自定义提供方配置体验：
 * - 常用提供方快捷预设（含一键读取本机 Codex 服务地址与密钥）
 * - 多协议模式选择（OpenAI Completions / Responses / Anthropic Messages / Google Gemini）
 * - 一键获取可用模型（服务端 8 路候选 URL + 多鉴权头 + 4 种响应格式兜底，支持草稿直拉）
 * - 可搜索模型勾选面板（支持按视觉模型筛选、一键设为主模型、批量加入兜底回退链）
 * - 列表选择 / 手动输入双模式，主模型 + 备选兜底链调序与单模型直测
 * - 配置写入 `<数据目录>/doubao-media/.env.local`（权限 0600），按 mtime 热重载生效
 */
import {
  VuiAccordion as Accordion,
  VuiAccordionItem as AccordionItem,
  VuiButton as Button,
  VuiCard as Card,
  VuiCheckbox as Checkbox,
  VuiDivider as Divider,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiInputNumber as InputNumber,
  VuiInputPassword as InputPassword,
  VuiRadioButtonGroup as RadioButtonGroup,
  VuiSelect as Select,
  VuiStatus as Status,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
} from "vueui";
import { Alert, Drawer, Message, Skeleton, SkeletonLine } from "../shared/account-controls";
import {
  AlertCircle,
  ArrowUp,
  ArrowDown,
  ArrowUpToLine,
  Check,
  CheckCircle2,
  CloudDownload,
  Copy,
  Eye,
  FileCode2,
  FolderOpen,
  Plus,
  RefreshCw,
  RotateCcw,
  Trash2,
  X,
  Zap,
} from "@lucide/vue";
import { computed, nextTick, onBeforeUnmount, reactive, ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import { extractErrorMessage } from "./format";
import {
  buildEndpointPreview,
  clampTimeout,
  DEFAULT_TIMEOUT_MS,
  defaultPathForProtocol,
  ensureV1BaseUrl,
  formatContextWindow,
  getProtocolMeta,
  hasActionSuffix,
  isLocalOrOllamaUrl,
  MAX_TIMEOUT_MS,
  MIN_TIMEOUT_MS,
  normalizeBaseUrl,
  normalizeChatPath,
  normalizeProtocol,
  parseModelIds,
  PROTOCOL_OPTIONS,
  PROVIDER_PRESETS,
  shortUrlTail,
  stripActionSuffixes,
  TIMEOUT_PRESETS,
  validateBaseUrl,
  type DiscoveredModel,
  type DiscoveryAttempt,
  type NightwatchConfigView,
  type NightwatchProtocol,
  type NightwatchTestResult,
  type ProviderPreset,
} from "./nightwatchPresets";

const props = defineProps<{
  visible: boolean;
}>();

const emit = defineEmits<{
  "update:visible": [value: boolean];
}>();

const store = useDoubaoMediaStore();
const codexStore = useCodexServiceStore();

const loading = ref(false);
const saving = ref(false);
const clearingKey = ref(false);
const testing = ref(false);
const restartingGateway = ref(false);
const fetchingModels = ref(false);
const confirmClearKey = ref(false);
const attemptsOpen = ref(false);
const pickerOpen = ref(false);
const modelInputMode = ref<"select" | "manual">("select");

const MODEL_MODE_OPTIONS = [
  { value: "select", label: "选择" },
  { value: "manual", label: "手动" },
];

const TIMEOUT_RADIO_OPTIONS = TIMEOUT_PRESETS.map((item) => ({
  value: String(item.value),
  label: item.label,
}));
const copiedTarget = ref<"" | "baseUrl" | "apiKey" | "file">("");
const errorText = ref("");
const legacyGatewayRoute = ref(false);

const server = ref<NightwatchConfigView | null>(null);
const testResult = ref<NightwatchTestResult | null>(null);
const probeCardEl = ref<HTMLElement | null>(null);
const rowProbe = ref<Record<string, { loading?: boolean; ok?: boolean; elapsedMs?: number; error?: string }>>({});

const discoveredModels = ref<DiscoveredModel[]>([]);
const discoveryHitUrl = ref("");
const discoveryError = ref("");
const discoveryAttempts = ref<DiscoveryAttempt[]>([]);
const candidateQuery = ref("");
const candidateVisionOnly = ref(false);
const pickedIds = ref<string[]>([]);
const newFallbackInput = ref("");

const form = reactive({
  provider: "custom",
  protocol: "openai-completions" as NightwatchProtocol,
  baseUrl: "",
  apiKey: "",
  model: "",
  fallbackModels: [] as string[],
  models: [] as string[],
  chatPath: "/chat/completions",
  timeoutMs: DEFAULT_TIMEOUT_MS,
  autopass: false,
});

let loadSeq = 0;
let copiedTimer: ReturnType<typeof setTimeout> | null = null;
let clearKeyTimer: ReturnType<typeof setTimeout> | null = null;

const gatewayRunning = computed(() => Boolean(store.state?.gateway.running));

const gatewayBaseUrl = computed(() => {
  const raw = store.state?.gateway.baseUrl?.trim();
  if (raw) return raw.replace(/\/+$/, "");
  const port = store.state?.config.gatewayPort || 23078;
  return `http://127.0.0.1:${port}`;
});

const busy = computed(
  () => saving.value || testing.value || clearingKey.value || restartingGateway.value,
);

const protocolMeta = computed(() => getProtocolMeta(form.protocol));

const protocolSelectOptions = computed(() =>
  PROTOCOL_OPTIONS.map((item) => ({
    value: item.value,
    label: `${item.label}（${item.defaultPath}）`,
  })),
);

const baseUrlCheck = computed(() => validateBaseUrl(form.baseUrl));
const baseUrlHasAction = computed(() => hasActionSuffix(form.baseUrl));
const isLocalHost = computed(() => isLocalOrOllamaUrl(form.baseUrl));

const endpointPreview = computed(() =>
  buildEndpointPreview(form.baseUrl, form.protocol, form.chatPath, form.model),
);

const isCustomPath = computed(
  () => normalizeChatPath(form.chatPath, form.protocol) !== defaultPathForProtocol(form.protocol),
);

const configured = computed(() => {
  const s = server.value;
  if (!s?.baseUrl || !s?.model) return false;
  return Boolean(s.hasKey || isLocalOrOllamaUrl(s.baseUrl));
});

const codexRunning = computed(() => Boolean(codexStore.state?.running));

function arrayEqual(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((item, idx) => item === b[idx]);
}

const isDirty = computed(() => {
  const s = server.value;
  if (!s) return false;
  const sProto = normalizeProtocol(s.protocol);
  const sFallbacks = parseModelIds(s.fallbackModels ?? []).filter((id) => id !== s.model.trim());
  const sModels = parseModelIds([...(s.model ? [s.model] : []), ...sFallbacks, ...(s.models ?? [])]);
  const fFallbacks = parseModelIds(form.fallbackModels).filter((id) => id !== form.model.trim());
  const fModels = parseModelIds([...(form.model ? [form.model] : []), ...fFallbacks, ...form.models]);
  return (
    (form.provider || "custom") !== (s.provider || "custom") ||
    form.protocol !== sProto ||
    normalizeBaseUrl(form.baseUrl) !== normalizeBaseUrl(s.baseUrl) ||
    form.model.trim() !== s.model.trim() ||
    !arrayEqual(fFallbacks, sFallbacks) ||
    !arrayEqual(fModels, sModels) ||
    normalizeChatPath(form.chatPath, form.protocol) !== normalizeChatPath(s.chatPath, sProto) ||
    clampTimeout(form.timeoutMs) !== clampTimeout(s.timeoutMs) ||
    form.autopass !== s.autopass ||
    Boolean(form.apiKey.trim())
  );
});

const statusBadge = computed<{
  type: "success" | "warning" | "default" | "info";
  text: string;
  tone: "ok" | "warn" | "muted";
}>(() => {
  if (!gatewayRunning.value) {
    return { type: "default", text: "网关未运行", tone: "muted" };
  }
  if (loading.value && !server.value) {
    return { type: "info", text: "读取中", tone: "muted" };
  }
  if (!server.value) {
    return { type: "warning", text: "未连接", tone: "warn" };
  }
  if (!configured.value) {
    return { type: "warning", text: "待配置", tone: "warn" };
  }
  if (!form.autopass) {
    return { type: "default", text: "已暂停", tone: "muted" };
  }
  return { type: "success", text: "已就绪", tone: "ok" };
});

const keyPlaceholder = computed(() => {
  if (server.value?.hasKey) return `已保存 ${server.value.keyHint}，留空保持原值`;
  if (isLocalHost.value) return "本机 / Ollama 可留空免鉴权，或粘贴密钥";
  return "粘贴对应接口的 API Key";
});

const displayFilePath = computed(() => {
  const file = server.value?.file;
  if (!file) return ".env.local";
  return file.replace(/^\/Users\/[^/]+/, "~");
});

/** 合并已采纳目录与实时拉取的模型，供主模型下拉选择器使用。 */
const catalogModelIds = computed(() =>
  parseModelIds([
    ...(form.model.trim() ? [form.model.trim()] : []),
    ...form.fallbackModels,
    ...form.models,
    ...discoveredModels.value.map((m) => m.id),
  ]),
);

const discoveredMetaMap = computed(() => {
  const map = new Map<string, DiscoveredModel>();
  for (const item of discoveredModels.value) map.set(item.id, item);
  return map;
});

const primarySelectOptions = computed(() =>
  catalogModelIds.value.map((id) => {
    const meta = discoveredMetaMap.value.get(id);
    const badges: string[] = [];
    if (meta?.supportsVision === true) badges.push("视觉");
    if (meta?.contextWindow) badges.push(formatContextWindow(meta.contextWindow));
    const suffix = badges.length ? ` · ${badges.join(" / ")}` : "";
    return {
      value: id,
      label: `${id}${suffix}`,
    };
  }),
);

/** 当前生效的主模型 + 备选兜底链（按调用顺序排列）。 */
const activeModelChain = computed(() =>
  parseModelIds([...(form.model.trim() ? [form.model.trim()] : []), ...form.fallbackModels]),
);

const activeChainSet = computed(() => new Set(activeModelChain.value));
const pickedSet = computed(() => new Set(pickedIds.value));

const visionCandidateCount = computed(
  () => discoveredModels.value.filter((m) => m.supportsVision === true).length,
);

const visibleCandidates = computed(() => {
  const q = candidateQuery.value.trim().toLowerCase();
  return discoveredModels.value.filter((item) => {
    if (candidateVisionOnly.value && item.supportsVision !== true) return false;
    if (!q) return true;
    return (
      item.id.toLowerCase().includes(q) ||
      item.name.toLowerCase().includes(q) ||
      (item.ownedBy?.toLowerCase().includes(q) ?? false)
    );
  });
});

const selectableVisibleIds = computed(() =>
  visibleCandidates.value.filter((m) => !activeChainSet.value.has(m.id)).map((m) => m.id),
);

function clearTimers(): void {
  if (copiedTimer) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
  if (clearKeyTimer) {
    clearTimeout(clearKeyTimer);
    clearKeyTimer = null;
  }
}

function resetClearKeyConfirm(): void {
  confirmClearKey.value = false;
  if (clearKeyTimer) {
    clearTimeout(clearKeyTimer);
    clearKeyTimer = null;
  }
}

function resetFormToDefaults(): void {
  form.provider = "custom";
  form.protocol = "openai-completions";
  form.baseUrl = "";
  form.apiKey = "";
  form.model = "";
  form.fallbackModels = [];
  form.models = [];
  form.chatPath = "/chat/completions";
  form.timeoutMs = DEFAULT_TIMEOUT_MS;
  form.autopass = false;
  discoveredModels.value = [];
  discoveryHitUrl.value = "";
  discoveryError.value = "";
  discoveryAttempts.value = [];
  pickerOpen.value = false;
  pickedIds.value = [];
  rowProbe.value = {};
  resetClearKeyConfirm();
}

function inferProviderId(view: NightwatchConfigView): string {
  if (view.provider && PROVIDER_PRESETS.some((p) => p.id === view.provider)) {
    return view.provider;
  }
  const u = (view.baseUrl || "").toLowerCase();
  if (!u) return "custom";
  const codexPort = codexStore.state?.collection.port;
  if ((codexPort && u.includes(`:${codexPort}`)) || u.includes("127.0.0.1:1455") || u.includes("localhost:1455")) {
    return "codex-local";
  }
  if (u.includes("api.openai.com")) return "openai";
  if (u.includes("api.anthropic.com")) return "anthropic";
  if (u.includes("generativelanguage.googleapis.com")) return "google";
  if (u.includes("openrouter.ai")) return "openrouter";
  if (u.includes("volces.com")) return "ark";
  if (u.includes(":11434") || u.includes("ollama")) return "ollama";
  return "custom";
}

function applyServer(view: NightwatchConfigView): void {
  const proto = normalizeProtocol(view.protocol);
  const model = (view.model || "").trim();
  const fallbacks = parseModelIds(view.fallbackModels ?? []).filter((id) => id !== model);
  const catalog = parseModelIds([...(model ? [model] : []), ...fallbacks, ...(view.models ?? [])]);
  server.value = {
    ...view,
    provider: view.provider || "custom",
    protocol: proto,
    model,
    fallbackModels: fallbacks,
    models: catalog,
  };
  form.provider = inferProviderId(view);
  form.protocol = proto;
  form.baseUrl = view.baseUrl || "";
  form.model = model;
  form.fallbackModels = [...fallbacks];
  form.models = [...catalog];
  form.chatPath = view.chatPath || defaultPathForProtocol(proto);
  form.timeoutMs = clampTimeout(view.timeoutMs);
  form.autopass = Boolean(view.autopass);
  // 密钥永不回填，避免明文暴露在界面中
  form.apiKey = "";
  modelInputMode.value = catalog.length > 0 ? "select" : "manual";
  resetClearKeyConfirm();
}

function handleSelectPreset(preset: ProviderPreset): void {
  form.provider = preset.id;
  if (preset.id === "custom") return;

  if (preset.id === "codex-local") {
    const cs = codexStore.state;
    const rawUrl = cs?.baseUrl || (cs?.collection.port ? `http://127.0.0.1:${cs.collection.port}` : preset.baseUrl);
    form.protocol = "openai-completions";
    form.chatPath = "/chat/completions";
    form.baseUrl = ensureV1BaseUrl(rawUrl);
    const activeKey =
      cs?.collection.apiKeys?.find((k) => k.enabled && k.key?.trim())?.key?.trim() ||
      cs?.collection.apiKey?.trim() ||
      "";
    if (activeKey) {
      form.apiKey = activeKey;
    }
    if (cs?.modelIds?.length && discoveredModels.value.length === 0) {
      discoveredModels.value = cs.modelIds.map((id) => ({ id, name: id, supportsVision: null }));
      discoveryHitUrl.value = "本机 Codex 服务模型目录";
    }
    discoveryError.value = "";
    Message.success(activeKey ? "已填入本机 Codex 服务地址与密钥" : "已填入本机 Codex 服务地址");
    return;
  }

  form.protocol = preset.protocol;
  form.baseUrl = preset.baseUrl;
  form.chatPath = preset.chatPath;
  discoveryError.value = "";
  discoveryHitUrl.value = "";
}

function handleProtocolChange(nextRaw: unknown): void {
  const prevDefault = defaultPathForProtocol(form.protocol);
  const next = normalizeProtocol(typeof nextRaw === "string" ? nextRaw : "");
  const curNormalized = normalizeChatPath(form.chatPath, form.protocol);
  form.protocol = next;
  // 若当前路径仍等于旧协议默认路径，则自动跟随新协议默认路径
  if (!form.chatPath.trim() || curNormalized === prevDefault) {
    form.chatPath = defaultPathForProtocol(next);
  }
}

function handleModelModeChange(nextRaw: string): void {
  modelInputMode.value = nextRaw === "manual" ? "manual" : "select";
}

function handleTimeoutPresetChange(nextRaw: string): void {
  const parsed = Number(nextRaw);
  if (Number.isFinite(parsed) && parsed > 0) {
    form.timeoutMs = clampTimeout(parsed);
  }
}

function cleanPastedBaseUrl(): void {
  form.baseUrl = stripActionSuffixes(form.baseUrl);
  Message.success("已自动清理末尾接口路径");
}

function ensureInCatalog(ids: readonly string[]): void {
  form.models = parseModelIds([...form.models, ...ids]);
}

function setPrimaryModel(modelId: string): void {
  const id = modelId.trim();
  if (!id) return;
  const prevPrimary = form.model.trim();
  if (prevPrimary === id) return;
  // 原主模型若非空，自动顺延到备选首位，避免误丢已配模型
  const nextFallbacks = form.fallbackModels.filter((item) => item !== id);
  if (prevPrimary && !nextFallbacks.includes(prevPrimary)) {
    nextFallbacks.unshift(prevPrimary);
  }
  form.model = id;
  form.fallbackModels = nextFallbacks;
  ensureInCatalog([id, ...nextFallbacks]);
}

function handlePrimarySelectChange(nextRaw: unknown): void {
  const id = typeof nextRaw === "string" ? nextRaw.trim() : String(nextRaw ?? "").trim();
  if (!id) return;
  form.model = id;
  form.fallbackModels = form.fallbackModels.filter((item) => item !== id);
  ensureInCatalog([id]);
}

function promoteChainItem(modelId: string): void {
  setPrimaryModel(modelId);
}

function moveChainItem(index: number, delta: -1 | 1): void {
  const chain = [...activeModelChain.value];
  const target = index + delta;
  if (target < 0 || target >= chain.length) return;
  const [moved] = chain.splice(index, 1);
  chain.splice(target, 0, moved);
  form.model = chain[0] || "";
  form.fallbackModels = chain.slice(1);
}

function removeChainItem(modelId: string): void {
  const chain = activeModelChain.value.filter((id) => id !== modelId);
  form.model = chain[0] || "";
  form.fallbackModels = chain.slice(1);
  const nextProbes = { ...rowProbe.value };
  delete nextProbes[modelId];
  rowProbe.value = nextProbes;
}

function addManualFallback(): void {
  const ids = parseModelIds(newFallbackInput.value);
  if (!ids.length) return;
  for (const id of ids) {
    if (!form.model.trim()) {
      form.model = id;
    } else if (id !== form.model.trim() && !form.fallbackModels.includes(id)) {
      form.fallbackModels = [...form.fallbackModels, id];
    }
  }
  ensureInCatalog(ids);
  newFallbackInput.value = "";
}

function togglePickedCandidate(id: string): void {
  if (activeChainSet.value.has(id)) return;
  if (pickedSet.value.has(id)) {
    pickedIds.value = pickedIds.value.filter((item) => item !== id);
  } else {
    pickedIds.value = [...pickedIds.value, id];
  }
}

function selectAllVisibleCandidates(): void {
  pickedIds.value = parseModelIds([...pickedIds.value, ...selectableVisibleIds.value]);
}

function adoptPickedCandidates(): void {
  if (!pickedIds.value.length) return;
  const ids = parseModelIds(pickedIds.value);
  for (const id of ids) {
    if (!form.model.trim()) {
      form.model = id;
    } else if (id !== form.model.trim() && !form.fallbackModels.includes(id)) {
      form.fallbackModels = [...form.fallbackModels, id];
    }
  }
  ensureInCatalog(ids);
  pickedIds.value = [];
  modelInputMode.value = "select";
  pickerOpen.value = false;
  Message.success(`已加入 ${ids.length} 个模型到调用链`);
}

function pickDirectAsPrimary(id: string): void {
  form.model = id;
  form.fallbackModels = form.fallbackModels.filter((item) => item !== id);
  ensureInCatalog([id]);
  modelInputMode.value = "select";
  Message.success(`已设为主模型：${id}`);
}

function buildDraftPayload(): Record<string, unknown> {
  const primary = form.model.trim();
  const fallbacks = parseModelIds(form.fallbackModels).filter((id) => id !== primary);
  const catalog = parseModelIds([...(primary ? [primary] : []), ...fallbacks, ...form.models]);
  const payload: Record<string, unknown> = {
    provider: form.provider || "custom",
    protocol: form.protocol,
    baseUrl: normalizeBaseUrl(form.baseUrl),
    model: primary,
    fallbackModels: fallbacks,
    models: catalog,
    chatPath: normalizeChatPath(form.chatPath, form.protocol),
    timeoutMs: clampTimeout(form.timeoutMs),
    autopass: form.autopass,
  };
  // 仅在填写了新密钥时提交，避免空串覆盖已保存密钥
  if (form.apiKey.trim()) {
    payload.apiKey = form.apiKey.trim();
  }
  return payload;
}

async function load(manual = false): Promise<void> {
  if (!gatewayRunning.value) {
    server.value = null;
    errorText.value = "";
    legacyGatewayRoute.value = false;
    resetFormToDefaults();
    return;
  }
  const seq = ++loadSeq;
  loading.value = true;
  errorText.value = "";
  try {
    const res = await fetch(`${gatewayBaseUrl.value}/v1/nightwatch/config`);
    const json = (await res.json()) as NightwatchConfigView;
    if (seq !== loadSeq) return;
    if (!res.ok || !json?.ok) {
      throw new Error(json?.error || `网关返回异常（HTTP ${res.status}）`);
    }
    applyServer(json);
    if (manual) Message.success("已重新读取配置");
  } catch (cause) {
    if (seq !== loadSeq) return;
    errorText.value = `读取配置失败：${extractErrorMessage(cause)}`;
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

async function save(silent = false): Promise<boolean> {
  if (!gatewayRunning.value) {
    Message.warning("请先启动本地媒体网关");
    return false;
  }
  if (!baseUrlCheck.value.valid) {
    Message.error(baseUrlCheck.value.reason || "接口地址格式无效");
    return false;
  }
  saving.value = true;
  errorText.value = "";
  try {
    const res = await fetch(`${gatewayBaseUrl.value}/v1/nightwatch/config`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(buildDraftPayload()),
    });
    const json = (await res.json()) as NightwatchConfigView;
    if (!res.ok || !json?.ok) {
      throw new Error(json?.error || `保存失败（HTTP ${res.status}）`);
    }
    applyServer(json);
    if (!silent) {
      Message.success("验证助手配置已保存并热重载生效");
    }
    return true;
  } catch (cause) {
    const msg = `保存失败：${extractErrorMessage(cause)}`;
    errorText.value = msg;
    Message.error(msg);
    return false;
  } finally {
    saving.value = false;
  }
}

async function handleFetchModels(): Promise<void> {
  if (!gatewayRunning.value) {
    Message.warning("请先启动本地媒体网关");
    return;
  }
  if (!form.baseUrl.trim()) {
    discoveryError.value = "请先填写接口地址（Base URL），再获取可用模型";
    return;
  }
  if (!baseUrlCheck.value.valid) {
    discoveryError.value = baseUrlCheck.value.reason || "接口地址格式无效";
    return;
  }

  fetchingModels.value = true;
  discoveryError.value = "";
  discoveryAttempts.value = [];
  attemptsOpen.value = false;
  legacyGatewayRoute.value = false;

  try {
    const res = await fetch(`${gatewayBaseUrl.value}/v1/nightwatch/models`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        baseUrl: normalizeBaseUrl(form.baseUrl),
        protocol: form.protocol,
        timeoutMs: clampTimeout(form.timeoutMs),
        ...(form.apiKey.trim() ? { apiKey: form.apiKey.trim() } : {}),
      }),
    });

    if (res.status === 404) {
      legacyGatewayRoute.value = true;
      discoveryError.value = "当前运行中的本地网关尚未加载新版模型拉取接口，请点击「重启网关」后重试。";
      return;
    }

    const json = (await res.json()) as {
      ok: boolean;
      models?: DiscoveredModel[];
      hitUrl?: string;
      triedCount?: number;
      attempts?: DiscoveryAttempt[];
      error?: string;
    };
    discoveryAttempts.value = Array.isArray(json.attempts) ? json.attempts : [];

    if (!json.ok || !Array.isArray(json.models) || json.models.length === 0) {
      discoveryError.value = json.error || "未能获取到可用模型，可展开探测明细或手动输入模型 ID";
      return;
    }

    discoveredModels.value = json.models;
    discoveryHitUrl.value = json.hitUrl || "";
    candidateQuery.value = "";
    candidateVisionOnly.value = false;
    pickedIds.value = [];
    pickerOpen.value = true;
    modelInputMode.value = "select";
    Message.success(`已获取 ${json.models.length} 个可用模型`);
  } catch (cause) {
    discoveryError.value = `拉取模型失败：${extractErrorMessage(cause)}`;
  } finally {
    fetchingModels.value = false;
  }
}

async function handleRestartGateway(): Promise<void> {
  if (restartingGateway.value) return;
  restartingGateway.value = true;
  try {
    await store.restartGateway();
    legacyGatewayRoute.value = false;
    discoveryError.value = "";
    Message.success("本地媒体网关已重启，请再次点击「获取模型」");
    await load();
  } catch (cause) {
    Message.error(`重启网关失败：${extractErrorMessage(cause)}`);
  } finally {
    restartingGateway.value = false;
  }
}

async function handleTestConnection(targetModel = ""): Promise<void> {
  if (!gatewayRunning.value) {
    Message.warning("请先启动本地媒体网关");
    return;
  }
  if (!form.baseUrl.trim() || !baseUrlCheck.value.valid) {
    testResult.value = { ok: false, error: baseUrlCheck.value.reason || "请先填写有效的接口地址" };
    return;
  }
  const single = Boolean(targetModel);
  if (!single && activeModelChain.value.length === 0) {
    testResult.value = { ok: false, error: "请先选择或输入至少一个模型" };
    return;
  }

  if (single) {
    rowProbe.value = { ...rowProbe.value, [targetModel]: { loading: true } };
  } else {
    testing.value = true;
    testResult.value = null;
  }
  errorText.value = "";

  try {
    const res = await fetch(`${gatewayBaseUrl.value}/v1/nightwatch/test`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        ...buildDraftPayload(),
        ...(single ? { targetModel, singleModelOnly: true } : {}),
      }),
    });
    const json = (await res.json()) as NightwatchTestResult;
    if (single) {
      rowProbe.value = {
        ...rowProbe.value,
        [targetModel]: {
          loading: false,
          ok: Boolean(json.ok),
          elapsedMs: json.elapsedMs,
          error: json.error || undefined,
        },
      };
      testResult.value = json;
    } else {
      testResult.value = json;
      if (json.model) {
        rowProbe.value = {
          ...rowProbe.value,
          [json.model]: {
            loading: false,
            ok: Boolean(json.ok),
            elapsedMs: json.elapsedMs,
            error: json.error || undefined,
          },
        };
      }
    }
  } catch (cause) {
    const msg = `测试失败：${extractErrorMessage(cause)}`;
    if (single) {
      rowProbe.value = { ...rowProbe.value, [targetModel]: { loading: false, ok: false, error: msg } };
    }
    testResult.value = { ok: false, model: targetModel || form.model, error: msg };
  } finally {
    if (!single) testing.value = false;
    if (testResult.value) {
      void nextTick(() => {
        probeCardEl.value?.scrollIntoView({ behavior: "smooth", block: "nearest" });
      });
    }
  }
}

async function handleClearKeyClick(): Promise<void> {
  if (!confirmClearKey.value) {
    confirmClearKey.value = true;
    if (clearKeyTimer) clearTimeout(clearKeyTimer);
    clearKeyTimer = setTimeout(() => {
      confirmClearKey.value = false;
      clearKeyTimer = null;
    }, 4000);
    return;
  }
  resetClearKeyConfirm();
  clearingKey.value = true;
  errorText.value = "";
  try {
    const res = await fetch(`${gatewayBaseUrl.value}/v1/nightwatch/config`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ clearApiKey: true }),
    });
    const json = (await res.json()) as NightwatchConfigView;
    if (!res.ok || !json?.ok) {
      throw new Error(json?.error || `清除失败（HTTP ${res.status}）`);
    }
    applyServer(json);
    testResult.value = null;
    Message.success("已清除保存的 API Key");
  } catch (cause) {
    const msg = `清除密钥失败：${extractErrorMessage(cause)}`;
    errorText.value = msg;
    Message.error(msg);
  } finally {
    clearingKey.value = false;
  }
}

async function copyValue(kind: "baseUrl" | "apiKey" | "file", value: string, label: string): Promise<void> {
  const text = value.trim();
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    copiedTarget.value = kind;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copiedTarget.value = "";
      copiedTimer = null;
    }, 1500);
    Message.success(`${label}已复制`);
  } catch {
    Message.error("复制失败");
  }
}

async function openDataDir(): Promise<void> {
  try {
    await store.openTarget("data");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

watch(
  () => props.visible,
  (open) => {
    if (open) {
      testResult.value = null;
      errorText.value = "";
      discoveryError.value = "";
      legacyGatewayRoute.value = false;
      pickerOpen.value = false;
      rowProbe.value = {};
      resetClearKeyConfirm();
      if (!codexStore.loaded) {
        void codexStore.reload(true).catch(() => {});
      }
      void load();
    } else {
      loadSeq += 1;
      resetClearKeyConfirm();
    }
  },
  { immediate: true },
);

watch(gatewayRunning, (running, prev) => {
  if (props.visible && running && !prev) {
    void load();
  }
});

watch(
  () => form.apiKey,
  (val) => {
    if (val && confirmClearKey.value) resetClearKeyConfirm();
  },
);

onBeforeUnmount(clearTimers);
</script>

<template>
  <Drawer
    :visible="visible"
    title="验证助手"
    :width="'min(580px, 100vw)'"
    :mask-closable="!isDirty && !busy && !fetchingModels"
    data-testid="dm-nightwatch-drawer"
    @update:visible="(v: boolean) => emit('update:visible', v)"
  >
    <div class="dm-nw dm-form-full">
      <!-- 顶部状态与总开关卡（VueUI 无边框卡片；开关行用 div 避免点击周边误触） -->
      <Card type="default" :hover-able="false" padding="14px" class="dm-nw-hero" :class="`is-${statusBadge.tone}`">
        <div class="dm-nw-hero__head">
          <div class="dm-nw-hero__top">
            <div class="dm-nw-hero__title-row">
              <h3>人机验证自动通过</h3>
              <Status size="small" icon :type="statusBadge.type" :text="statusBadge.text" />
            </div>

            <Tooltip content="重新读取 .env.local 配置">
              <Button
                size="small"
                variant="text"
                tone="neutral"
                aria-label="重新读取配置"
                :disabled="loading || busy || !gatewayRunning"
                @click="load(true)"
              >
                <RefreshCw :size="13" :class="{ 'dm-nw-spin': loading }" />
              </Button>
            </Tooltip>
          </div>
          <p class="dm-nw-hero__sub">
            触发验证时自动截图由视觉模型识别复检，保存后热重载生效。
          </p>
        </div>

        <Divider class="dm-nw-hero__divider" />

        <div class="dm-nw-toggle" :class="{ 'is-disabled': !gatewayRunning || busy || (loading && !server) }">
          <div class="dm-nw-toggle__text">
            <strong>启用自动通过</strong>
            <span>{{
              !gatewayRunning
                ? "请先启动本地媒体网关以读取并切换开关状态"
                : form.autopass
                  ? "开启：触发验证时自动尝试处理，失败后暂停账号"
                  : "关闭：触发验证直接暂停账号，等待人工介入"
            }}</span>
          </div>
          <Switch
            v-model:checked="form.autopass"
            aria-label="启用人机验证自动通过"
            :disabled="!gatewayRunning || busy || (loading && !server)"
          />
        </div>
      </Card>

      <!-- 上下文提示 -->
      <Alert v-if="!gatewayRunning" type="warning">
        本地媒体网关尚未运行，暂时无法读取或保存验证助手配置。请先在顶部点击「一键启动」。
      </Alert>

      <Alert v-else-if="errorText" type="error" closable @close="errorText = ''">
        {{ errorText }}
      </Alert>

      <!-- 连通性测试结果卡 -->
      <div
        v-if="testResult"
        ref="probeCardEl"
        class="dm-nw-probe"
        :class="testResult.ok ? 'is-ok' : 'is-err'"
        role="status"
      >
        <CheckCircle2 v-if="testResult.ok" :size="15" class="dm-nw-probe__icon" />
        <AlertCircle v-else :size="15" class="dm-nw-probe__icon" />
        <div class="dm-nw-probe__body">
          <div class="dm-nw-probe__head">
            <strong>{{ testResult.ok ? "视觉模型连接正常" : "连接测试失败" }}</strong>
            <span v-if="testResult.ok && testResult.elapsedMs !== undefined" class="dm-nw-pill">
              {{ testResult.elapsedMs }} ms
            </span>
            <code v-if="testResult.model" class="dm-nw-code">{{ testResult.model }}</code>
            <Tag v-if="testResult.ok && testResult.fallbackUsed" size="small" color="orange">
              已走兜底模型
            </Tag>
            <button
              v-if="testResult.ok && isDirty"
              type="button"
              class="dm-nw-inline-action"
              :disabled="saving"
              @click="save(false)"
            >
              立即保存
            </button>
          </div>
          <p class="dm-nw-probe__msg">
            {{
              testResult.ok
                ? `模型响应：${testResult.reply || "OK"}`
                : (testResult.error || "请检查接口地址、协议、模型名称与 API Key")
            }}
          </p>
          <p
            v-if="testResult.attemptedModels && testResult.attemptedModels.length > 1"
            class="dm-nw-probe__trace"
          >
            调用顺序：{{ testResult.attemptedModels.join(" → ") }}
          </p>
        </div>
        <button
          type="button"
          class="dm-nw-probe__close"
          aria-label="关闭测试结果"
          @click="testResult = null"
        >
          <X :size="13" />
        </button>
      </div>

      <!-- 首次加载骨架屏 -->
      <Card v-if="gatewayRunning && loading && !server" type="default" :hover-able="false" padding="14px" class="dm-nw-section">
        <Skeleton animation>
          <SkeletonLine :rows="6" />
        </Skeleton>
      </Card>

      <!-- 主配置区（仅网关运行时展示） -->
      <template v-else-if="gatewayRunning">
        <!-- 1. 接口提供方与协议 -->
        <Card type="default" :hover-able="false" padding="14px" class="dm-nw-section">
          <div class="dm-nw-section__head">
            <span class="dm-nw-section__title">接口与协议</span>
            <Tag v-if="isDirty" size="small" color="orange">有未保存修改</Tag>
            <span v-else class="dm-nw-section__meta">{{ protocolMeta.shortLabel }} · 热重载</span>
          </div>

          <!-- 快捷预设条（使用 VueUI Button） -->
          <div class="dm-nw-preset-strip" role="group" aria-label="快捷接口预设">
            <Button
              v-for="preset in PROVIDER_PRESETS"
              :key="preset.id"
              size="small"
              class="dm-nw-preset-chip-btn"
              variant="soft"
              :tone="form.provider === preset.id ? 'brand' : 'neutral'"
              :title="preset.description"
              :disabled="busy"
              @click="handleSelectPreset(preset)"
            >
              <span
                v-if="preset.id === 'codex-local' && codexRunning"
                class="dm-nw-dot"
                aria-hidden="true"
              />
              {{ preset.label }}
            </Button>
          </div>

          <Form layout="vertical" :model="form">
            <FormItem label="API 协议">
              <div class="dm-nw-field-col">
                <Select
                  :value="form.protocol"
                  :options="protocolSelectOptions"
                  :disabled="busy"
                  data-testid="dm-nw-protocol"
                  @update:value="handleProtocolChange"
                />
                <span class="dm-nw-field-hint">{{ protocolMeta.hint }}</span>
              </div>
            </FormItem>

            <FormItem label="接口地址（Base URL）">
              <div class="dm-nw-field-col">
                <div class="dm-nw-input-action">
                  <Input
                    v-model:value="form.baseUrl"
                    :placeholder="protocolMeta.placeholderUrl"
                    clearable
                    :disabled="busy"
                    data-testid="dm-nw-base-url"
                  />
                  <Tooltip :content="copiedTarget === 'baseUrl' ? '已复制' : '复制接口地址'">
                    <Button
                      size="small"
                      variant="soft"
                      tone="neutral"
                      class="dm-nw-square-btn"
                      aria-label="复制接口地址"
                      :disabled="!form.baseUrl.trim()"
                      @click="copyValue('baseUrl', form.baseUrl, '接口地址')"
                    >
                      <Check v-if="copiedTarget === 'baseUrl'" :size="13" />
                      <Copy v-else :size="13" />
                    </Button>
                  </Tooltip>
                </div>

                <span v-if="!baseUrlCheck.valid" class="dm-nw-field-err">
                  {{ baseUrlCheck.reason }}
                </span>
                <div v-else-if="baseUrlHasAction" class="dm-nw-field-hint dm-nw-field-hint--row">
                  <span>检测到末尾包含接口动作路径，保存与拉取模型时会自动规范化。</span>
                  <button type="button" class="dm-nw-inline-link" @click="cleanPastedBaseUrl">
                    立即清理
                  </button>
                </div>
                <div v-else-if="endpointPreview" class="dm-nw-endpoint-preview">
                  <span class="dm-nw-method">POST</span>
                  <code :title="endpointPreview">{{ endpointPreview }}</code>
                </div>
              </div>
            </FormItem>

            <FormItem>
              <template #label>
                <div class="dm-nw-label-bar">
                  <span>API Key</span>
                  <div v-if="server?.hasKey" class="dm-nw-key-meta">
                    <code class="dm-nw-key-chip">{{ server.keyHint }}</code>
                    <button
                      type="button"
                      class="dm-nw-text-btn"
                      :class="{ 'is-danger': confirmClearKey }"
                      :disabled="busy"
                      @click.prevent="handleClearKeyClick"
                    >
                      <Trash2 :size="11" />
                      {{ clearingKey ? "清除中..." : confirmClearKey ? "确认清除" : "清除" }}
                    </button>
                  </div>
                  <span v-else-if="isLocalHost" class="dm-nw-optional-tag">本机可选</span>
                </div>
              </template>
              <div class="dm-nw-field-col">
                <div class="dm-nw-input-action">
                  <InputPassword
                    v-model:value="form.apiKey"
                    :show-generate="false"
                    clearable
                    auto-complete="off"
                    :placeholder="keyPlaceholder"
                    :disabled="busy"
                    data-testid="dm-nw-api-key"
                  />
                  <Tooltip :content="copiedTarget === 'apiKey' ? '已复制' : '复制当前输入的密钥'">
                    <Button
                      size="small"
                      variant="soft"
                      tone="neutral"
                      class="dm-nw-square-btn"
                      aria-label="复制当前输入的密钥"
                      :disabled="!form.apiKey.trim()"
                      @click="copyValue('apiKey', form.apiKey, 'API Key')"
                    >
                      <Check v-if="copiedTarget === 'apiKey'" :size="13" />
                      <Copy v-else :size="13" />
                    </Button>
                  </Tooltip>
                </div>
                <span class="dm-nw-field-hint">
                  {{
                    server?.hasKey
                      ? "留空将保留已保存密钥；未保存的新密钥也可直接用于「获取模型」与「测试连接」。"
                      : isLocalHost
                        ? "本机地址允许留空无鉴权探测；若设置了密钥仅以 0600 权限存于本机。"
                        : "仅以 0600 权限保存在本机 .env.local，界面永不明文回显。"
                  }}
                </span>
              </div>
            </FormItem>
          </Form>
        </Card>

        <!-- 2. 模型选择与兜底链 -->
        <Card type="default" :hover-able="false" padding="14px" class="dm-nw-section">
          <div class="dm-nw-section__head">
            <div class="dm-nw-section__head-left">
              <span class="dm-nw-section__title">模型与兜底策略</span>
              <Tag v-if="discoveredModels.length" size="small" color="blue">
                已拉取 {{ discoveredModels.length }}
              </Tag>
            </div>

            <div class="dm-nw-section__head-right">
              <RadioButtonGroup
                size="small"
                :value="modelInputMode"
                :options="MODEL_MODE_OPTIONS"
                aria-label="主模型录入模式"
                @update:value="handleModelModeChange"
              />

              <Button
                size="small"
                variant="soft"
                tone="brand"
                :loading="fetchingModels"
                :disabled="busy || !form.baseUrl.trim() || !baseUrlCheck.valid"
                data-testid="dm-nw-fetch-models"
                @click="handleFetchModels"
              >
                <template #icon-before><CloudDownload :size="13" /></template>
                {{ fetchingModels ? "获取中..." : "获取模型" }}
              </Button>
            </div>
          </div>

          <!-- 拉取失败与多路径探测明细 -->
          <div v-if="discoveryError" class="dm-nw-fetch-err">
            <div class="dm-nw-fetch-err__top">
              <AlertCircle :size="14" class="dm-nw-fetch-err__icon" />
              <span>{{ discoveryError }}</span>
            </div>
            <div class="dm-nw-fetch-err__actions">
              <Button
                v-if="legacyGatewayRoute"
                size="small"
                variant="soft"
                tone="warning"
                :loading="restartingGateway"
                @click="handleRestartGateway"
              >
                重启本地网关
              </Button>
              <button
                v-if="discoveryAttempts.length > 0"
                type="button"
                class="dm-nw-inline-link"
                @click="attemptsOpen = !attemptsOpen"
              >
                {{ attemptsOpen ? "收起" : "查看" }} {{ discoveryAttempts.length }} 次兜底探测明细
              </button>
              <button
                type="button"
                class="dm-nw-inline-link"
                @click="modelInputMode = 'manual'; discoveryError = ''"
              >
                切到手动输入
              </button>
            </div>
            <ul v-if="attemptsOpen && discoveryAttempts.length > 0" class="dm-nw-attempts">
              <li v-for="(item, idx) in discoveryAttempts" :key="`${item.url}-${item.auth}-${idx}`">
                <code class="dm-nw-attempts__url" :title="item.url">{{ item.url }}</code>
                <span class="dm-nw-attempts__meta">
                  {{ item.auth === "bearer" ? "Bearer · " : "" }}{{ item.reason }} · {{ item.elapsedMs }}ms
                </span>
              </li>
            </ul>
          </div>

          <!-- 主模型选择 / 手动输入 -->
          <Form layout="vertical" :model="form">
            <FormItem>
              <template #label>
                <div class="dm-nw-label-bar">
                  <span>主视觉模型（需支持图片输入）</span>
                  <button
                    v-if="discoveredModels.length > 0"
                    type="button"
                    class="dm-nw-inline-link"
                    @click="pickerOpen = !pickerOpen"
                  >
                    {{ pickerOpen ? "收起模型列表" : `浏览已拉取 (${discoveredModels.length})` }}
                  </button>
                </div>
              </template>
              <div class="dm-nw-field-col">
                <Select
                  v-if="modelInputMode === 'select' && primarySelectOptions.length > 0"
                  :value="form.model || undefined"
                  :options="primarySelectOptions"
                  searchable
                  placeholder="搜索或选择主模型"
                  :disabled="busy"
                  data-testid="dm-nw-model-select"
                  @update:value="handlePrimarySelectChange"
                />
                <div v-else-if="modelInputMode === 'select'" class="dm-nw-empty-select">
                  <span>暂无可选模型，请点击右上角「获取模型」自动拉取，或</span>
                  <button type="button" class="dm-nw-inline-link" @click="modelInputMode = 'manual'">
                    手动输入模型 ID
                  </button>
                </div>
                <Input
                  v-else
                  v-model:value="form.model"
                  placeholder="输入支持图片输入的模型 ID，例如 gpt-4o / claude-sonnet-4"
                  clearable
                  :disabled="busy"
                  data-testid="dm-nw-model-input"
                />
              </div>
            </FormItem>
          </Form>

          <!-- 内嵌可搜索模型勾选面板（对齐 dsh-desktop FetchPicker） -->
          <div v-if="pickerOpen && discoveredModels.length > 0" class="dm-nw-picker" data-testid="dm-nw-picker">
            <div class="dm-nw-picker__head">
              <div class="dm-nw-picker__title">
                <strong>选择可用模型</strong>
                <code v-if="discoveryHitUrl" class="dm-nw-code" :title="discoveryHitUrl">
                  {{ shortUrlTail(discoveryHitUrl) }}
                </code>
              </div>
              <button
                type="button"
                class="dm-nw-probe__close"
                aria-label="收起模型列表"
                @click="pickerOpen = false"
              >
                <X :size="13" />
              </button>
            </div>

            <div class="dm-nw-picker__toolbar">
              <div class="dm-nw-picker__search">
                <Input
                  v-model:value="candidateQuery"
                  size="small"
                  placeholder="搜索模型 ID 或名称…"
                  clearable
                  data-testid="dm-nw-picker-search"
                />
              </div>

              <Button
                v-if="visionCandidateCount > 0"
                size="small"
                variant="soft"
                :tone="candidateVisionOnly ? 'brand' : 'neutral'"
                @click="candidateVisionOnly = !candidateVisionOnly"
              >
                <template #icon-before><Eye :size="11" /></template>
                视觉 ({{ visionCandidateCount }})
              </Button>

              <Button
                size="small"
                variant="soft"
                tone="neutral"
                :disabled="selectableVisibleIds.length === 0"
                @click="selectAllVisibleCandidates"
              >
                全选
              </Button>
            </div>

            <div v-if="visibleCandidates.length === 0" class="dm-nw-picker__empty">
              没有匹配的模型，请调整关键词或关闭筛选。
            </div>
            <div v-else class="dm-nw-picker__list">
              <div
                v-for="item in visibleCandidates"
                :key="item.id"
                class="dm-nw-cand"
                :class="{ 'is-added': activeChainSet.has(item.id), 'is-picked': pickedSet.has(item.id) }"
              >
                <div class="dm-nw-cand__main">
                  <Checkbox
                    :value="item.id"
                    :checked="activeChainSet.has(item.id) || pickedSet.has(item.id)"
                    :disabled="activeChainSet.has(item.id)"
                    @update:checked="() => togglePickedCandidate(item.id)"
                  />
                  <div class="dm-nw-cand__text">
                    <div class="dm-nw-cand__row">
                      <code class="dm-nw-cand__id" :title="item.id">{{ item.id }}</code>
                      <Tag v-if="item.supportsVision === true" size="small" color="green">视觉</Tag>
                      <span v-if="item.contextWindow" class="dm-nw-mini-tag">
                        {{ formatContextWindow(item.contextWindow) }}
                      </span>
                    </div>
                    <span v-if="item.name && item.name !== item.id" class="dm-nw-cand__name">
                      {{ item.name }}
                    </span>
                  </div>
                </div>

                <Tag v-if="form.model.trim() === item.id" size="small" color="blue">主模型</Tag>
                <Button
                  v-else
                  size="small"
                  variant="text"
                  tone="brand"
                  @click="pickDirectAsPrimary(item.id)"
                >
                  设为主
                </Button>
              </div>
            </div>

            <div class="dm-nw-picker__foot">
              <span class="dm-nw-picker__stat">
                显示 {{ visibleCandidates.length }} / {{ discoveredModels.length }} 个
              </span>
              <div class="dm-nw-picker__actions">
                <Button
                  v-if="pickedIds.length > 0"
                  size="small"
                  variant="text"
                  tone="neutral"
                  @click="pickedIds = []"
                >
                  清空已选
                </Button>
                <Button
                  size="small"
                  type="primary"
                  :disabled="pickedIds.length === 0"
                  data-testid="dm-nw-picker-adopt"
                  @click="adoptPickedCandidates"
                >
                  加入回退链{{ pickedIds.length ? ` (${pickedIds.length})` : "" }}
                </Button>
              </div>
            </div>
          </div>

          <!-- 模型调用与兜底回退链 -->
          <div class="dm-nw-chain">
            <div class="dm-nw-chain__head">
              <span>调用与兜底顺序</span>
              <small>主模型超时、限流或不可用时按序自动降级（401/403 密钥错误立即中止）</small>
            </div>

            <div v-if="activeModelChain.length > 0" class="dm-nw-chain__list">
              <div
                v-for="(id, index) in activeModelChain"
                :key="id"
                class="dm-nw-chain-row"
                :class="{ 'is-primary': index === 0 }"
              >
                <span class="dm-nw-chain-row__rank" :class="{ 'is-primary': index === 0 }">
                  {{ index === 0 ? "主" : `备 ${index}` }}
                </span>
                <code class="dm-nw-chain-row__id" :title="id">{{ id }}</code>

                <span
                  v-if="rowProbe[id]?.loading"
                  class="dm-nw-chain-row__status is-muted"
                >
                  测试中…
                </span>
                <span
                  v-else-if="rowProbe[id]?.ok === true"
                  class="dm-nw-chain-row__status is-ok"
                >
                  {{ rowProbe[id]?.elapsedMs ?? 0 }}ms
                </span>
                <span
                  v-else-if="rowProbe[id]?.ok === false"
                  class="dm-nw-chain-row__status is-err"
                  :title="rowProbe[id]?.error"
                >
                  失败
                </span>

                <div class="dm-nw-chain-row__ops">
                  <Tooltip v-if="index > 0" content="设为主模型">
                    <button
                      type="button"
                      class="dm-nw-icon-op"
                      aria-label="设为主模型"
                      :disabled="busy"
                      @click="promoteChainItem(id)"
                    >
                      <ArrowUpToLine :size="12" />
                    </button>
                  </Tooltip>
                  <Tooltip v-if="activeModelChain.length > 1" content="上移优先级">
                    <button
                      type="button"
                      class="dm-nw-icon-op"
                      aria-label="上移"
                      :disabled="busy || index === 0"
                      @click="moveChainItem(index, -1)"
                    >
                      <ArrowUp :size="12" />
                    </button>
                  </Tooltip>
                  <Tooltip v-if="activeModelChain.length > 1" content="下移优先级">
                    <button
                      type="button"
                      class="dm-nw-icon-op"
                      aria-label="下移"
                      :disabled="busy || index === activeModelChain.length - 1"
                      @click="moveChainItem(index, 1)"
                    >
                      <ArrowDown :size="12" />
                    </button>
                  </Tooltip>
                  <Tooltip content="单独测试该模型">
                    <button
                      type="button"
                      class="dm-nw-icon-op"
                      aria-label="单独测试该模型"
                      :disabled="busy || Boolean(rowProbe[id]?.loading) || !form.baseUrl.trim()"
                      @click="handleTestConnection(id)"
                    >
                      <Zap :size="12" />
                    </button>
                  </Tooltip>
                  <Tooltip content="移除">
                    <button
                      type="button"
                      class="dm-nw-icon-op is-danger"
                      aria-label="移除模型"
                      :disabled="busy"
                      @click="removeChainItem(id)"
                    >
                      <X :size="12" />
                    </button>
                  </Tooltip>
                </div>
              </div>
            </div>

            <!-- 手动添加模型兜底 -->
            <div class="dm-nw-chain__add">
              <Input
                v-model:value="newFallbackInput"
                placeholder="手动添加模型 ID（支持逗号批量填入作为兜底）"
                :disabled="busy"
                data-testid="dm-nw-add-fallback-input"
                @keyup.enter="addManualFallback"
              />
              <Button
                size="small"
                variant="soft"
                tone="neutral"
                :disabled="busy || !newFallbackInput.trim()"
                data-testid="dm-nw-add-fallback-btn"
                @click="addManualFallback"
              >
                <template #icon-before><Plus :size="12" /></template>
                添加
              </Button>
            </div>
          </div>
        </Card>

        <!-- 3. 高级请求参数（VueUI Accordion，默认折叠） -->
        <Accordion class="dm-nw-accordion">
          <AccordionItem
            :title="`高级参数 · ${isCustomPath ? form.chatPath : protocolMeta.defaultPath} · 超时 ${Math.round(clampTimeout(form.timeoutMs) / 1000)}s`"
            value="advanced"
            data-testid="dm-nw-advanced-trigger"
          >
            <div class="dm-nw-advanced">
              <Form layout="vertical" :model="form">
                <FormItem>
                  <template #label>
                    <div class="dm-nw-label-bar">
                      <span>自定义接口路径</span>
                      <Button
                        v-if="isCustomPath"
                        size="small"
                        variant="text"
                        tone="neutral"
                        @click.prevent="form.chatPath = defaultPathForProtocol(form.protocol)"
                      >
                        <template #icon-before><RotateCcw :size="11" /></template>
                        恢复默认
                      </Button>
                    </div>
                  </template>
                  <div class="dm-nw-field-col">
                    <Input
                      v-model:value="form.chatPath"
                      :placeholder="protocolMeta.defaultPath"
                      clearable
                      :disabled="busy"
                    />
                    <span class="dm-nw-field-hint">
                      默认随协议自动填充，支持自动去重重复版本号（如 <code>/v1/v1</code>）。
                    </span>
                  </div>
                </FormItem>

                <div class="dm-nw-timeout-row">
                  <FormItem label="单次请求超时（毫秒）" class="dm-nw-timeout-row__input">
                    <InputNumber
                      v-model:value="form.timeoutMs"
                      :min="MIN_TIMEOUT_MS"
                      :max="MAX_TIMEOUT_MS"
                      :step="5000"
                      :disabled="busy"
                    />
                  </FormItem>
                  <RadioButtonGroup
                    size="medium"
                    :value="String(clampTimeout(form.timeoutMs))"
                    :options="TIMEOUT_RADIO_OPTIONS"
                    :disabled="busy"
                    aria-label="快捷超时档位"
                    @update:value="handleTimeoutPresetChange"
                  />
                </div>
              </Form>
            </div>
          </AccordionItem>
        </Accordion>
      </template>

      <!-- 本机落盘文件行（无边框 Card） -->
      <Card type="default" :hover-able="false" padding="8px 12px" class="dm-nw-file-bar">
        <div class="dm-nw-file-bar__row">
          <div class="dm-nw-file-bar__info">
            <FileCode2 :size="13" class="dm-nw-file-bar__icon" />
            <span class="dm-nw-file-bar__label">配置文件</span>
            <code class="dm-nw-file-bar__path" :title="server?.file || '.env.local'">{{ displayFilePath }}</code>
          </div>
          <div class="dm-nw-file-bar__actions">
            <Tooltip v-if="server?.file" :content="copiedTarget === 'file' ? '已复制' : '复制完整路径'">
              <Button
                size="small"
                variant="text"
                tone="neutral"
                aria-label="复制配置文件路径"
                @click="copyValue('file', server.file, '配置文件路径')"
              >
                <Check v-if="copiedTarget === 'file'" :size="12" />
                <Copy v-else :size="12" />
              </Button>
            </Tooltip>
            <Button size="small" variant="text" tone="neutral" @click="openDataDir">
              <template #icon-before><FolderOpen :size="12" /></template>
              打开目录
            </Button>
          </div>
        </div>
      </Card>

      <!-- 可折叠说明：触发时机与兜底策略（VueUI Accordion） -->
      <Accordion class="dm-nw-accordion">
        <AccordionItem title="触发时机与兜底保护说明" value="guide">
          <div class="dm-nw-guide">
            <div class="dm-nw-rules">
              <div class="dm-nw-rule">
                <Tag size="small" color="gray">模型拉取</Tag>
                <p>最多探测 8 条候选路径（含 OpenAI / Anthropic / Gemini / Ollama <code class="dm-nw-code">/api/tags</code> / Azure 与兼容反代前缀），支持 4 种响应格式与 Bearer 鉴权兜底。</p>
              </div>
              <div class="dm-nw-rule">
                <Tag size="small" color="gray">被动触发</Tag>
                <p>任务返回 <code class="dm-nw-code">VERIFICATION_REQUIRED</code> 或命中人机/安全/滑块/验证码文案时介入。</p>
              </div>
              <div class="dm-nw-rule">
                <Tag size="small" color="gray">主动巡检</Tag>
                <p>周期探活发现验证弹窗时直接处理，成功则不标为待验证（带 5 分钟冷却）。</p>
              </div>
              <div class="dm-nw-rule">
                <Tag size="small" color="gray">自动跳过</Tag>
                <p>额度耗尽、限流、登录失效、超时、未配置模型或关闭总开关时不触发。</p>
              </div>
            </div>

            <div class="dm-nw-metrics">
              <div class="dm-nw-metric">
                <strong>最多 3 次</strong>
                <span>1.5s → 3s → 6s 退避</span>
              </div>
              <div class="dm-nw-metric">
                <strong>连续 3 次</strong>
                <span>复检确认弹窗消失</span>
              </div>
              <div class="dm-nw-metric">
                <strong>连败 4 次</strong>
                <span>触发熔断暂停耗额</span>
              </div>
            </div>

            <p class="dm-nw-footnote">
              每次重试均重新截图；遇到 401/403 密钥异常或全部主/备模型均不可用时立即中止并提示。仅在已登录的自有账号会话内处理验证弹窗。
            </p>
          </div>
        </AccordionItem>
      </Accordion>
    </div>

    <template #footer>
      <div class="dm-nw-footer">
        <Button
          type="primary"
          :loading="saving"
          :disabled="!gatewayRunning || loading || testing || clearingKey || !baseUrlCheck.valid"
          data-testid="dm-nightwatch-save"
          @click="save(false)"
        >
          保存配置
        </Button>
        <Button
          variant="soft"
          tone="neutral"
          :loading="testing"
          :disabled="!gatewayRunning || loading || saving || clearingKey || !form.baseUrl.trim() || activeModelChain.length === 0 || !baseUrlCheck.valid"
          data-testid="dm-nightwatch-test"
          @click="handleTestConnection()"
        >
          <template #icon-before><Zap :size="13" /></template>
          {{ isDirty ? "测试草稿" : "测试连接" }}
        </Button>
        <Button
          class="dm-nw-footer__close"
          variant="soft"
          tone="neutral"
          :disabled="busy"
          @click="emit('update:visible', false)"
        >
          关闭
        </Button>
      </div>
    </template>
  </Drawer>
</template>
