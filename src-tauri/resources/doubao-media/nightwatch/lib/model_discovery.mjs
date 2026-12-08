/**
 * 通用 LLM 接口协议规范化与多路径兜底模型发现模块。
 *
 * 参考 dsh-desktop `model-discovery.ts` 与 `dsh-llm-pi-ai` 策略：
 * 1. 自动剥离误粘的动作后缀（`/chat/completions`、`/responses`、`/messages` 等）
 * 2. 自动折叠重复版本号（`/v1/v1` → `/v1`、`/v1beta/v1beta` → `/v1beta`）
 * 3. 按最具体到同源通用布局生成最多 8 条候选拉取地址，覆盖 OpenAI / Anthropic /
 *    Gemini (`/v1beta`) / Ollama (`/api/tags`) / Azure OpenAI 与常见兼容反代前缀
 * 4. 鉴权头按协议自动匹配，并在 Anthropic/中转站返回 401/403 时自动尝试 Bearer 兜底
 * 5. 支持 4 种响应格式解析（`data[]`、`models[]`、`models{}` 映射、顶层数组）
 * 6. 响应体严格限制最大 4 MiB，防止误填网页地址返回超大 HTML 占满内存
 */

export const AI_PROTOCOLS = Object.freeze([
  'openai-completions',
  'openai-responses',
  'anthropic-messages',
  'google-generative-ai',
])

export const DEFAULT_PROTOCOL = 'openai-completions'

export const PROTOCOL_DEFAULT_PATHS = Object.freeze({
  'openai-completions': '/chat/completions',
  'openai-responses': '/responses',
  'anthropic-messages': '/v1/messages',
  'google-generative-ai': '/models/{model}:generateContent',
})

export const ANTHROPIC_VERSION = '2023-06-01'
const ANTHROPIC_MODEL_LIMIT = 1000
export const MODEL_DISCOVERY_CANDIDATE_LIMIT = 8
export const MAX_DISCOVERY_RESPONSE_BYTES = 4 * 1024 * 1024

const ACTION_SUFFIXES = [
  '/chat/completions',
  '/completions',
  '/responses',
  '/messages',
  '/embeddings',
  '/images/generations',
  '/images/edits',
  ':streamgeneratecontent',
  ':generatecontent',
]

const COMPAT_SUFFIXES = [
  '/api/claudecode',
  '/api/anthropic',
  '/apps/anthropic',
  '/api/coding',
  '/claudecode',
  '/anthropic',
  '/step_plan',
  '/coding',
  '/claude',
]

const ORIGIN_LAYOUTS = [
  '/v1/models',
  '/models',
  '/v1beta/models',
  '/v1beta/openai/models',
  '/api/v1/models',
  '/openai/v1/models',
]

const PROTOCOL_ALIASES = Object.freeze({
  'openai-completions': 'openai-completions',
  openai: 'openai-completions',
  chat_completions: 'openai-completions',
  'chat-completions': 'openai-completions',
  completions: 'openai-completions',
  'openai-responses': 'openai-responses',
  responses: 'openai-responses',
  'anthropic-messages': 'anthropic-messages',
  anthropic: 'anthropic-messages',
  claude: 'anthropic-messages',
  messages: 'anthropic-messages',
  'google-generative-ai': 'google-generative-ai',
  gemini: 'google-generative-ai',
  google: 'google-generative-ai',
})

const VISION_ID_HINT_RE =
  /(gpt-4o|gpt-4\.1|gpt-4\.5|gpt-4-vision|gpt-5|gpt-6|o1|o3|o4|claude-3|claude-4|claude-sonnet|claude-opus|claude-haiku|gemini|qwen.*vl|qvq|glm-4v|glm-4\.5v|internvl|llava|minicpm-v|pixtral|llama-3\.2-.*vision|llama-4|doubao.*vision|doubao-1\.5-vision|doubao-seed|step-1v|kimi-vl|deepseek-vl|grok-2-vision|grok-3|grok-4|vision|-vl\b)/i

/** 归一化协议标识，未知值回退到默认 `openai-completions`。 */
export function normalizeProtocol(raw) {
  const s = typeof raw === 'string' ? raw.trim().toLowerCase() : ''
  return PROTOCOL_ALIASES[s] || DEFAULT_PROTOCOL
}

/** 返回指定协议的默认请求路径。 */
export function defaultPathForProtocol(protocol) {
  return PROTOCOL_DEFAULT_PATHS[normalizeProtocol(protocol)] || '/chat/completions'
}

/** 补齐协议头并去除末尾斜杠（不剥离路径段）。 */
export function normalizeBaseAddress(raw) {
  let s = typeof raw === 'string' ? raw.trim() : ''
  if (!s) return ''
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(s)) s = `http://${s}`
  return s.replace(/\/+$/, '')
}

/** 折叠重复的版本挂载（如 `/v1/v1` → `/v1`）。 */
export function collapseDoubledVersion(url) {
  let next = String(url || '')
  for (const [from, to] of [
    ['/v1/v1', '/v1'],
    ['/v1beta/v1beta', '/v1beta'],
    ['/v1alpha/v1alpha', '/v1alpha'],
  ]) {
    while (next.includes(from)) next = next.replace(from, to)
  }
  return next
}

/** 剥离用户误粘贴到 Base URL 末尾的动作路径（含 Gemini `/models/xxx:generateContent`）。 */
export function stripActionSuffixes(url) {
  const split = url.indexOf('://')
  if (split < 0) return url
  const rest = url.slice(split + 3)
  const slash = rest.indexOf('/')
  if (slash < 0) return url
  const host = rest.slice(0, slash)
  let pathname = (rest.slice(slash).split('?')[0] ?? '').replace(/\/+$/, '')

  // Gemini 完整调用地址形如 /v1beta/models/gemini-2.5-flash:generateContent
  pathname = pathname.replace(/\/models\/[^/]+:(?:stream)?generatecontent$/i, '').replace(/\/+$/, '')

  for (;;) {
    const lower = pathname.toLowerCase()
    const suffix = ACTION_SUFFIXES.find((item) => lower.endsWith(item))
    if (suffix === undefined) break
    pathname = pathname.slice(0, -suffix.length).replace(/\/+$/, '')
  }

  return pathname === '' || pathname === '/'
    ? `${url.slice(0, split)}://${host}`
    : `${url.slice(0, split)}://${host}${pathname}`
}

function parentUrl(url) {
  const split = url.indexOf('://')
  if (split < 0) return undefined
  const slash = url.lastIndexOf('/')
  return slash > split + 2 ? url.slice(0, slash) : undefined
}

function endsWithSegment(url, segment) {
  return url.slice(url.lastIndexOf('/') + 1).toLowerCase() === segment
}

function endsWithVersion(url) {
  const segment = url.slice(url.lastIndexOf('/') + 1).toLowerCase()
  return (
    segment === 'v1beta' ||
    segment === 'v1beta1' ||
    segment === 'v1beta2' ||
    segment === 'v1alpha' ||
    segment === 'v1alpha1' ||
    /^v\d+$/.test(segment)
  )
}

function originOf(url) {
  const split = url.indexOf('://')
  if (split < 0) return undefined
  const host = (url.slice(split + 3).split(/[/?]/, 1)[0] ?? '')
  return host === '' ? undefined : `${url.slice(0, split)}://${host}`
}

export function isLocalOrOllamaHost(url) {
  const origin = originOf(normalizeBaseAddress(url))
  if (!origin) return false
  const host = origin.slice(origin.indexOf('://') + 3).toLowerCase()
  return (
    host.startsWith('localhost') ||
    host.startsWith('127.0.0.1') ||
    host.startsWith('[::1]') ||
    host.includes('ollama') ||
    host.endsWith(':11434')
  )
}

export function isAzureHost(url) {
  const origin = originOf(normalizeBaseAddress(url))
  if (!origin) return false
  const host = origin.slice(origin.indexOf('://') + 3).toLowerCase()
  return host.includes('.openai.azure.com') || host.includes('.cognitiveservices.azure.com')
}

function primaryListingUrl(base, protocol) {
  const p = normalizeProtocol(protocol)
  if (p === 'anthropic-messages') {
    const root = base.endsWith('/v1') ? base.slice(0, -3) : base
    return `${root}/v1/models?limit=${ANTHROPIC_MODEL_LIMIT}`
  }
  return `${base}/models`
}

/**
 * 为指定 Base URL 与协议生成按优先级排序的模型列表候选地址（上限 8 条）。
 */
export function modelDiscoveryCandidates(baseUrl, protocol = DEFAULT_PROTOCOL) {
  const normalized = normalizeBaseAddress(baseUrl)
  if (!normalized) return []
  const trimmed = stripActionSuffixes(normalized)
  if (!trimmed.includes('://')) return []

  const proto = normalizeProtocol(protocol)
  const out = []
  const push = (url) => {
    const collapsed = collapseDoubledVersion(url)
    if (collapsed && !out.includes(collapsed)) out.push(collapsed)
  }

  const openAiMount =
    endsWithSegment(trimmed, 'openai') && endsWithVersion(parentUrl(trimmed) ?? '')

  if (proto === 'anthropic-messages') {
    push(primaryListingUrl(trimmed, proto))
  }

  if (openAiMount) {
    push(`${trimmed}/models`)
    const parent = parentUrl(trimmed)
    if (parent !== undefined) push(`${parent}/models`)
  } else if (endsWithVersion(trimmed)) {
    push(`${trimmed}/models`)
    if (!endsWithSegment(trimmed, 'v1')) {
      const root = parentUrl(trimmed)
      if (root !== undefined) {
        push(`${root}/v1/models`)
        push(`${root}/models`)
      }
    }
  } else if (proto === 'google-generative-ai') {
    push(`${trimmed}/v1beta/models`)
    push(`${trimmed}/models`)
    push(`${trimmed}/v1/models`)
  } else {
    push(`${trimmed}/v1/models`)
    push(`${trimmed}/models`)
  }

  const compat = COMPAT_SUFFIXES.find((item) => trimmed.toLowerCase().endsWith(item))
  if (compat !== undefined) {
    const root = trimmed.slice(0, -compat.length).replace(/\/+$/, '')
    if (root.includes('://')) {
      push(`${root}/v1/models`)
      push(`${root}/models`)
    }
  }

  for (const url of [...out]) {
    if (url.endsWith('/v1/models')) {
      push(`${url.slice(0, -'/v1/models'.length)}/models`)
    }
  }

  const origin = originOf(trimmed)
  if (origin !== undefined) {
    if (isAzureHost(origin)) push(`${origin}/openai/models?api-version=2024-10-21`)
    if (isLocalOrOllamaHost(origin)) push(`${origin}/api/tags`)
    for (const suffix of ORIGIN_LAYOUTS) push(`${origin}${suffix}`)
  }

  const geminiFirst =
    proto === 'google-generative-ai' ||
    trimmed.includes('generativelanguage.googleapis.com') ||
    trimmed.includes('/v1beta')

  const ordered = geminiFirst
    ? [...out.filter((u) => u.includes('/v1beta/')), ...out.filter((u) => !u.includes('/v1beta/'))]
    : out

  return ordered.slice(0, MODEL_DISCOVERY_CANDIDATE_LIMIT)
}

/**
 * 校验 API Key 是否可安全放入 HTTP Header（ByteString 检查），允许空值。
 */
export function validateHeaderApiKey(raw) {
  const s = typeof raw === 'string' ? raw.trim() : ''
  if (!s) return { ok: true, value: '' }
  for (let i = 0; i < s.length; i += 1) {
    const code = s.charCodeAt(i)
    if (code <= 0x1f || code === 0x7f || code > 0xff) {
      return { ok: false, error: 'API Key 包含非法控制字符或非 ASCII 字符，请仅粘贴原始密钥' }
    }
  }
  return { ok: true, value: s }
}

/** 受大小上限保护地读取响应文本。 */
export async function readBoundedText(response, maxBytes = MAX_DISCOVERY_RESPONSE_BYTES) {
  const declared = Number(response.headers?.get?.('content-length') || 0)
  if (Number.isFinite(declared) && declared > maxBytes) {
    throw new Error(`响应体过大（>${Math.round(maxBytes / 1024 / 1024)}MB）`)
  }
  if (!response.body?.getReader) {
    const txt = await response.text()
    if (Buffer.byteLength(txt, 'utf8') > maxBytes) {
      throw new Error(`响应体过大（>${Math.round(maxBytes / 1024 / 1024)}MB）`)
    }
    return txt
  }
  const reader = response.body.getReader()
  const chunks = []
  let total = 0
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      total += value.byteLength
      if (total > maxBytes) {
        throw new Error(`响应体过大（>${Math.round(maxBytes / 1024 / 1024)}MB）`)
      }
      chunks.push(value)
    }
  } finally {
    await reader.cancel().catch(() => {})
  }
  const merged = new Uint8Array(total)
  let offset = 0
  for (const chunk of chunks) {
    merged.set(chunk, offset)
    offset += chunk.byteLength
  }
  return new TextDecoder().decode(merged)
}

function firstString(...values) {
  for (const v of values) {
    if (typeof v === 'string' && v.trim()) return v.trim()
  }
  return undefined
}

function firstPositiveInt(...values) {
  for (const v of values) {
    const n = Number(v)
    if (Number.isFinite(n) && n > 0) return Math.round(n)
  }
  return undefined
}

function detectVisionSupport(id, entry) {
  if (entry && typeof entry === 'object') {
    const modalSources = [
      entry.input,
      entry.input_modalities,
      entry.inputModalities,
      entry.modalities,
      entry.architecture?.input_modalities,
    ]
    for (const src of modalSources) {
      if (Array.isArray(src)) {
        const lower = src.map((x) => String(x || '').toLowerCase())
        if (lower.includes('image') || lower.includes('vision') || lower.includes('multimodal')) {
          return true
        }
        if (lower.length > 0 && lower.every((x) => x === 'text' || x === 'audio')) {
          return false
        }
      }
    }
    if (typeof entry.capabilities?.vision === 'boolean') return entry.capabilities.vision
    if (typeof entry.supports_vision === 'boolean') return entry.supports_vision
    if (typeof entry.architecture?.modality === 'string') {
      const m = entry.architecture.modality.toLowerCase()
      if (m.includes('image')) return true
      if (m === 'text->text') return false
    }
  }
  return VISION_ID_HINT_RE.test(id) ? true : null
}

function normalizeModelId(rawId, isGeminiName = false) {
  const s = typeof rawId === 'string' ? rawId.trim() : ''
  if (!s) return ''
  if (isGeminiName && s.startsWith('models/')) return s.slice('models/'.length)
  return s
}

/**
 * 兼容 4 种常见模型列表返回格式：
 * 1. `{ data: [...] }`（OpenAI / Anthropic / One-API / New-API）
 * 2. `{ models: [...] }`（Gemini / Ollama `/api/tags`）
 * 3. `{ models: { [alias]: { ... } } }`（增强网关 Map）
 * 4. 顶层数组 `[...]`（对象或字符串）
 */
export function parseModelListing(body) {
  let items = null
  let isGeminiLike = false

  if (Array.isArray(body)) {
    items = body.map((raw) => ({ raw }))
  } else if (body && typeof body === 'object') {
    if (Array.isArray(body.data)) {
      items = body.data.map((raw) => ({ raw }))
    } else if (Array.isArray(body.models)) {
      items = body.models.map((raw) => ({ raw }))
      isGeminiLike = body.models.some(
        (m) => typeof m?.name === 'string' && m.name.startsWith('models/'),
      )
    } else if (body.models && typeof body.models === 'object') {
      items = Object.entries(body.models)
        .filter(([, raw]) => raw !== null && typeof raw === 'object' && !Array.isArray(raw))
        .map(([key, raw]) => ({ key, raw }))
    }
  }

  if (!items) {
    throw new Error('响应中未包含可识别的模型列表字段（data 或 models）')
  }

  const seen = new Set()
  const models = []
  for (const { key, raw } of items) {
    if (typeof raw === 'string') {
      const id = normalizeModelId(raw, isGeminiLike)
      if (!id || seen.has(id)) continue
      seen.add(id)
      models.push({
        id,
        name: id,
        supportsVision: detectVisionSupport(id, null),
      })
      continue
    }
    if (!raw || typeof raw !== 'object') continue
    const rawId = firstString(key, raw.id, raw.model, raw.name)
    const id = normalizeModelId(rawId, isGeminiLike || String(rawId || '').startsWith('models/'))
    if (!id || seen.has(id)) continue

    // Gemini 接口会同时返回仅支持 embedContent 的向量模型，若显式声明且不含 generateContent 则跳过
    if (
      Array.isArray(raw.supportedGenerationMethods) &&
      raw.supportedGenerationMethods.length > 0 &&
      !raw.supportedGenerationMethods.includes('generateContent')
    ) {
      continue
    }

    seen.add(id)
    const name = firstString(raw.display_name, raw.displayName, raw.name !== rawId ? raw.name : undefined) || id
    const contextWindow = firstPositiveInt(
      raw.contextWindow,
      raw.context_window,
      raw.context_length,
      raw.max_input_tokens,
      raw.inputTokenLimit,
      raw.limit?.context,
    )
    const maxTokens = firstPositiveInt(
      raw.maxOutputTokens,
      raw.max_output_tokens,
      raw.maxTokens,
      raw.max_tokens,
      raw.outputTokenLimit,
      raw.limit?.output,
      raw.top_provider?.max_completion_tokens,
    )
    const ownedBy = firstString(raw.owned_by, raw.ownedBy, raw.details?.family)
    const entry = {
      id,
      name: name.startsWith('models/') ? id : name,
      supportsVision: detectVisionSupport(id, raw),
    }
    if (contextWindow !== undefined) entry.contextWindow = contextWindow
    if (maxTokens !== undefined) entry.maxTokens = maxTokens
    if (ownedBy !== undefined) entry.ownedBy = ownedBy
    models.push(entry)
  }

  return models
}

function buildDiscoveryHeaders(url, protocol, apiKey, authMode = 'default') {
  const headers = { Accept: 'application/json' }
  const isAnthropic = protocol === 'anthropic-messages'
  const isGeminiUrl = url.includes('/v1beta/') || protocol === 'google-generative-ai'
  const azure = isAzureHost(url)

  if (authMode === 'bearer') {
    if (apiKey) headers.Authorization = `Bearer ${apiKey}`
    return headers
  }

  if (isAnthropic) {
    headers['anthropic-version'] = ANTHROPIC_VERSION
    if (apiKey) headers['x-api-key'] = apiKey
  } else if (isGeminiUrl) {
    if (apiKey) {
      headers['x-goog-api-key'] = apiKey
      if (!url.includes('generativelanguage.googleapis.com')) {
        headers.Authorization = `Bearer ${apiKey}`
      }
    }
  } else if (apiKey) {
    headers.Authorization = `Bearer ${apiKey}`
  }

  if (apiKey && azure) {
    headers['api-key'] = apiKey
  }
  return headers
}

/**
 * 执行多路径、多鉴权头、多格式兜底的模型列表拉取。
 */
export async function discoverModels({
  baseUrl,
  apiKey = '',
  protocol = DEFAULT_PROTOCOL,
  timeoutMs = 15_000,
  fetchImpl = null,
  signal = null,
} = {}) {
  const doFetch = fetchImpl || ((...args) => fetch(...args))
  const normalizedBase = normalizeBaseAddress(baseUrl)
  if (!normalizedBase) {
    return { ok: false, error: '请先填写接口地址（Base URL）', models: [], triedCount: 0, attempts: [] }
  }
  let parsedBase
  try {
    parsedBase = new URL(normalizedBase)
    if (parsedBase.protocol !== 'http:' && parsedBase.protocol !== 'https:') {
      throw new Error('仅支持 http 或 https 协议')
    }
  } catch {
    return { ok: false, error: '接口地址格式无效，请输入有效的 HTTP / HTTPS 地址', models: [], triedCount: 0, attempts: [] }
  }

  const keyCheck = validateHeaderApiKey(apiKey)
  if (!keyCheck.ok) {
    return { ok: false, error: keyCheck.error, models: [], triedCount: 0, attempts: [] }
  }
  const usableKey = keyCheck.value
  const proto = normalizeProtocol(protocol)
  const urls = modelDiscoveryCandidates(normalizedBase, proto)
  if (!urls.length) {
    return { ok: false, error: '无法从当前地址推导模型列表路径', models: [], triedCount: 0, attempts: [] }
  }

  const perRequestTimeout = Math.max(2500, Math.min(Number(timeoutMs) || 15_000, 10_000))
  const attempts = []

  const probeOnce = async (url, authMode) => {
    const controller = new AbortController()
    const timer = setTimeout(() => controller.abort(), perRequestTimeout)
    const onAbort = () => controller.abort()
    if (signal) signal.addEventListener('abort', onAbort, { once: true })
    const startedAt = Date.now()
    try {
      const res = await doFetch(url, {
        method: 'GET',
        headers: buildDiscoveryHeaders(url, proto, usableKey, authMode),
        signal: controller.signal,
      })
      const elapsedMs = Date.now() - startedAt
      if (!res.ok) {
        return { ok: false, status: res.status, elapsedMs, reason: `HTTP ${res.status}` }
      }
      const text = await readBoundedText(res)
      let json
      try {
        json = JSON.parse(text)
      } catch {
        return { ok: false, status: res.status, elapsedMs, reason: '返回内容不是 JSON' }
      }
      let models
      try {
        models = parseModelListing(json)
      } catch (err) {
        return { ok: false, status: res.status, elapsedMs, reason: err?.message || '无法识别的模型列表结构' }
      }
      if (!models.length) {
        return { ok: false, status: res.status, elapsedMs, reason: '返回列表为空' }
      }
      return { ok: true, status: res.status, elapsedMs, models }
    } catch (err) {
      const elapsedMs = Date.now() - startedAt
      const aborted = err?.name === 'AbortError'
      return {
        ok: false,
        status: 0,
        elapsedMs,
        aborted: Boolean(signal?.aborted),
        reason: aborted ? `超时（${perRequestTimeout}ms）` : `无法连接：${err?.message || err}`,
      }
    } finally {
      clearTimeout(timer)
      if (signal) signal.removeEventListener('abort', onAbort)
    }
  }

  for (const url of urls) {
    if (signal?.aborted) break
    let res = await probeOnce(url, 'default')
    attempts.push({ url, auth: 'default', status: res.status, elapsedMs: res.elapsedMs, ok: res.ok, reason: res.reason || 'OK' })
    if (res.ok) {
      return {
        ok: true,
        models: res.models,
        hitUrl: url,
        authMode: 'default',
        triedCount: attempts.length,
        attempts,
      }
    }
    if (res.aborted) break

    // Anthropic 中转站常见兜底：x-api-key 报 401/403 时自动重试 Bearer
    if (
      usableKey &&
      proto === 'anthropic-messages' &&
      (res.status === 401 || res.status === 403)
    ) {
      res = await probeOnce(url, 'bearer')
      attempts.push({ url, auth: 'bearer', status: res.status, elapsedMs: res.elapsedMs, ok: res.ok, reason: res.reason || 'OK' })
      if (res.ok) {
        return {
          ok: true,
          models: res.models,
          hitUrl: url,
          authMode: 'bearer',
          triedCount: attempts.length,
          attempts,
        }
      }
    }
  }

  const allAuthFailed =
    attempts.length > 0 && attempts.every((a) => a.status === 401 || a.status === 403)
  const allUnreachable = attempts.length > 0 && attempts.every((a) => a.status === 0)
  const summary = allAuthFailed
    ? '鉴权失败（401/403），请检查 API Key 是否有效或先填写密钥后再拉取'
    : allUnreachable
      ? `无法连接到接口地址（已尝试 ${attempts.length} 条路径），请检查地址或服务是否启动`
      : `未能从接口拉取到模型列表（已尝试 ${attempts.length} 条兜底路径），可展开详情排查或直接手动添加模型 ID`

  return {
    ok: false,
    error: summary,
    models: [],
    triedCount: attempts.length,
    attempts,
  }
}
