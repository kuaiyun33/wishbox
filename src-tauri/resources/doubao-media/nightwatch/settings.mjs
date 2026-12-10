/**
 * Nightwatch 配置读写（供设置抽屉与本地网关复用）
 *
 * 唯一落盘位置：数据目录下的 `.env.local`
 *   ~/Library/Application Support/app.wishbox.desktop/doubao-media/.env.local
 *
 * 为什么复用 .env.local 而不是新建一个 json：
 *   - 这是软件既有机制（env_loader 按 mtime 热重载），已经在存 ARK_* / MEDIA_API_PORT；
 *   - 写完之后 Node 侧下一次 getEnv 就能读到，不用重启软件，也不用重启工作进程；
 *   - 少一个配置文件，少一处能配错的地方。
 *
 * 安全：读接口永远不返回明文 api_key，只返回 hasKey + 首尾提示。
 * 写接口允许传空字符串表示"不改动密钥"，避免设置页把已保存的密钥冲掉。
 */

import fs from 'node:fs'
import path from 'node:path'
import { getEnv, getEnvFilePath, getDataDir } from '../env_loader.mjs'
import {
  DEFAULT_PROTOCOL,
  defaultPathForProtocol,
  normalizeProtocol,
  stripActionSuffixes,
} from './lib/model_discovery.mjs'

/** 我们管理的键。 */
export const KEYS = Object.freeze({
  provider: 'NIGHTWATCH_AI_PROVIDER',
  protocol: 'NIGHTWATCH_AI_PROTOCOL',
  baseUrl: 'NIGHTWATCH_AI_BASE_URL',
  apiKey: 'NIGHTWATCH_AI_API_KEY',
  model: 'NIGHTWATCH_AI_MODEL',
  fallbackModels: 'NIGHTWATCH_AI_FALLBACK_MODELS',
  models: 'NIGHTWATCH_AI_MODELS',
  chatPath: 'NIGHTWATCH_AI_CHAT_PATH',
  timeoutMs: 'NIGHTWATCH_AI_TIMEOUT_MS',
  autopass: 'NIGHTWATCH_AUTOPASS',
})

const DEFAULTS = Object.freeze({
  provider: 'custom',
  protocol: DEFAULT_PROTOCOL,
  baseUrl: '',
  chatPath: '/chat/completions',
  timeoutMs: '60000',
  autopass: '1',
})

/** 解析 .env.local 成有序的 [key, value] 数组，保留注释与顺序。 */
function parseLines(raw) {
  return raw.split(/\r?\n/).map((line) => {
    const trimmed = line.trim()
    if (!trimmed || trimmed.startsWith('#')) return { kind: 'raw', line }
    const eq = trimmed.indexOf('=')
    if (eq <= 0) return { kind: 'raw', line }
    return { kind: 'kv', key: trimmed.slice(0, eq).trim(), value: trimmed.slice(eq + 1).trim(), line }
  })
}

/** 脱敏：只留首尾，中间打星。 */
function maskKey(v) {
  const s = String(v || '')
  if (!s) return ''
  if (s.length <= 8) return '********'
  return `${s.slice(0, 4)}${'*'.repeat(8)}${s.slice(-4)}`
}

/** 解析逗号/换行分隔或数组形式的模型 ID 列表（去空、去重、保序）。 */
export function parseModelList(raw) {
  const list = Array.isArray(raw)
    ? raw
    : typeof raw === 'string'
      ? raw.split(/[\n,]+/)
      : []
  const seen = new Set()
  const out = []
  for (const item of list) {
    const id = typeof item === 'string' ? item.trim() : String(item?.id ?? '').trim()
    if (!id || seen.has(id)) continue
    seen.add(id)
    out.push(id)
  }
  return out
}

function unquote(v) {
  const s = String(v || '').trim()
  if ((s.startsWith('"') && s.endsWith('"')) || (s.startsWith("'") && s.endsWith("'"))) {
    return s.slice(1, -1).trim()
  }
  return s
}

function sanitizeBaseUrlInput(raw) {
  const trimmed = String(raw || '').trim().replace(/\/+$/, '')
  if (!trimmed) return ''
  return trimmed.includes('://') ? stripActionSuffixes(trimmed) : trimmed
}

function clampTimeoutMs(raw) {
  const n = Math.max(3000, Math.min(300_000, Number(raw) || 60_000))
  return Math.round(n)
}

/** 读取当前配置（密钥已脱敏）。 */
export function readSettings() {
  const file = getEnvFilePath()
  const exists = fs.existsSync(file)
  let raw = ''
  try {
    raw = exists ? fs.readFileSync(file, 'utf8') : ''
  } catch {
    raw = ''
  }
  const map = new Map()
  for (const item of parseLines(raw)) {
    if (item.kind === 'kv') map.set(item.key, unquote(item.value))
  }

  const protocol = normalizeProtocol(map.get(KEYS.protocol) || DEFAULTS.protocol)
  const model = map.get(KEYS.model) || ''
  const fallbackModels = parseModelList(map.get(KEYS.fallbackModels) || '').filter((id) => id !== model)
  const storedCatalog = parseModelList(map.get(KEYS.models) || '')
  // 确保主模型与备选模型都出现在目录中，方便切换
  const models = parseModelList([...(model ? [model] : []), ...fallbackModels, ...storedCatalog])
  const apiKey = map.get(KEYS.apiKey) || ''
  const chatPath = map.get(KEYS.chatPath) || defaultPathForProtocol(protocol)

  return {
    ok: true,
    file,
    exists,
    provider: map.get(KEYS.provider) || DEFAULTS.provider,
    protocol,
    baseUrl: map.get(KEYS.baseUrl) || '',
    model,
    fallbackModels,
    models,
    chatPath,
    timeoutMs: map.get(KEYS.timeoutMs) || DEFAULTS.timeoutMs,
    autopass: (map.get(KEYS.autopass) ?? DEFAULTS.autopass) !== '0',
    hasKey: Boolean(apiKey),
    keyHint: maskKey(apiKey),
  }
}

/**
 * 读取运行期完整 AI 配置（含真实密钥，仅限服务端内部使用，严禁直接返回给前端）。
 * 支持传入草稿覆盖，用于未保存前直接「获取模型」与「测试连接」。
 */
export function readLiveAiConfig(overrides = {}) {
  const o = overrides && typeof overrides === 'object' ? overrides : {}
  const protocol = normalizeProtocol(
    typeof o.protocol === 'string' && o.protocol.trim()
      ? o.protocol
      : getEnv(KEYS.protocol, DEFAULTS.protocol),
  )
  const baseUrl =
    typeof o.baseUrl === 'string'
      ? sanitizeBaseUrlInput(o.baseUrl)
      : sanitizeBaseUrlInput(getEnv(KEYS.baseUrl, ''))

  let apiKey = getEnv(KEYS.apiKey, '')
  if (o.clearApiKey === true) {
    apiKey = ''
  } else if (typeof o.apiKey === 'string' && o.apiKey.trim()) {
    apiKey = o.apiKey.trim()
  }

  const model =
    typeof o.model === 'string'
      ? o.model.trim()
      : getEnv(KEYS.model, '')

  const fallbackModels = (
    o.fallbackModels !== undefined
      ? parseModelList(o.fallbackModels)
      : parseModelList(getEnv(KEYS.fallbackModels, ''))
  ).filter((id) => id !== model)

  const rawChatPath =
    typeof o.chatPath === 'string' && o.chatPath.trim()
      ? o.chatPath.trim()
      : getEnv(KEYS.chatPath, '') || defaultPathForProtocol(protocol)
  const chatPath = rawChatPath.startsWith('/') ? rawChatPath : `/${rawChatPath}`

  const timeoutMs = clampTimeoutMs(
    o.timeoutMs !== undefined && o.timeoutMs !== null && String(o.timeoutMs).trim() !== ''
      ? o.timeoutMs
      : getEnv(KEYS.timeoutMs, DEFAULTS.timeoutMs),
  )

  return {
    provider: typeof o.provider === 'string' && o.provider.trim() ? o.provider.trim() : getEnv(KEYS.provider, DEFAULTS.provider),
    protocol,
    baseUrl,
    apiKey,
    model,
    fallbackModels,
    chatPath,
    timeoutMs,
    maxTokens: Number(o.maxTokens) || 512,
    temperature: typeof o.temperature === 'number' ? o.temperature : 0,
  }
}

/**
 * 写入配置。只改我们管的键，其余行（注释、其他配置）原样保留。
 *
 * @param {object} patch
 * @param {string} [patch.provider]
 * @param {string} [patch.protocol]
 * @param {string} [patch.baseUrl]
 * @param {string} [patch.apiKey] 传空字符串或不传 = 不改动现有密钥
 * @param {string} [patch.model]
 * @param {string[]|string} [patch.fallbackModels]
 * @param {string[]|string} [patch.models]
 * @param {string} [patch.chatPath]
 * @param {string|number} [patch.timeoutMs]
 * @param {boolean} [patch.autopass]
 * @param {boolean} [patch.clearApiKey] 显式清空密钥
 */
export function writeSettings(patch = {}) {
  const file = getEnvFilePath()
  const dir = path.dirname(file)
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true })

  let raw = ''
  try {
    raw = fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : ''
  } catch {
    raw = ''
  }

  const current = readSettings()
  const nextProtocol =
    typeof patch.protocol === 'string' && patch.protocol.trim()
      ? normalizeProtocol(patch.protocol)
      : current.protocol
  const nextModel = typeof patch.model === 'string' ? patch.model.trim() : current.model

  const updates = new Map()

  if (typeof patch.provider === 'string') {
    const clean = patch.provider.trim().replace(/[^\w.-]/g, '').slice(0, 48) || DEFAULTS.provider
    updates.set(KEYS.provider, clean)
  }
  if (typeof patch.protocol === 'string' && patch.protocol.trim()) {
    updates.set(KEYS.protocol, nextProtocol)
  }
  if (typeof patch.baseUrl === 'string') {
    updates.set(KEYS.baseUrl, sanitizeBaseUrlInput(patch.baseUrl))
  }
  if (typeof patch.model === 'string') {
    updates.set(KEYS.model, nextModel)
  }
  if (patch.fallbackModels !== undefined) {
    const cleaned = parseModelList(patch.fallbackModels).filter((id) => id !== nextModel)
    updates.set(KEYS.fallbackModels, cleaned.join(','))
  } else if (typeof patch.model === 'string' && current.fallbackModels.includes(nextModel)) {
    updates.set(
      KEYS.fallbackModels,
      current.fallbackModels.filter((id) => id !== nextModel).join(','),
    )
  }
  if (patch.models !== undefined) {
    const cleaned = parseModelList(patch.models)
    updates.set(KEYS.models, cleaned.join(','))
  }
  if (typeof patch.chatPath === 'string') {
    const cp = patch.chatPath.trim() || defaultPathForProtocol(nextProtocol)
    updates.set(KEYS.chatPath, cp.startsWith('/') ? cp : `/${cp}`)
  } else if (typeof patch.protocol === 'string' && nextProtocol !== current.protocol) {
    // 切换协议且当前仍是旧协议默认路径时，自动跟随新协议默认路径
    if (current.chatPath === defaultPathForProtocol(current.protocol)) {
      updates.set(KEYS.chatPath, defaultPathForProtocol(nextProtocol))
    }
  }
  if (patch.timeoutMs !== undefined && patch.timeoutMs !== null && String(patch.timeoutMs).trim() !== '') {
    updates.set(KEYS.timeoutMs, String(clampTimeoutMs(patch.timeoutMs)))
  }
  if (typeof patch.autopass === 'boolean') {
    updates.set(KEYS.autopass, patch.autopass ? '1' : '0')
  }
  // 密钥：显式清空 或 传了非空值才动；传空串默认表示"保持不变"
  if (patch.clearApiKey === true) {
    updates.set(KEYS.apiKey, '')
  } else if (typeof patch.apiKey === 'string' && patch.apiKey.trim()) {
    updates.set(KEYS.apiKey, patch.apiKey.trim())
  }

  const lines = parseLines(raw)
  const seen = new Set()
  const out = []

  for (const item of lines) {
    if (item.kind === 'kv' && updates.has(item.key)) {
      out.push(`${item.key}=${updates.get(item.key)}`)
      seen.add(item.key)
    } else {
      out.push(item.line)
    }
  }

  // 追加尚未存在的键
  const missing = [...updates.entries()].filter(([k]) => !seen.has(k))
  if (missing.length) {
    while (out.length && !out[out.length - 1].trim()) out.pop()
    out.push('')
    out.push('# ---- Nightwatch 人机验证自动通过 ----')
    for (const [k, v] of missing) out.push(`${k}=${v}`)
  }

  const next = `${out.join('\n').replace(/\n{3,}/g, '\n\n').replace(/\s+$/, '')}\n`

  // 原子写：先写临时文件再 rename，避免写一半把配置写坏
  const tmp = `${file}.tmp-${process.pid}-${Date.now()}`
  fs.writeFileSync(tmp, next, { mode: 0o600 })
  fs.renameSync(tmp, file)
  try {
    fs.chmodSync(file, 0o600)
  } catch {}

  return readSettings()
}

// ---------------- 验证日志（trace）读取 ----------------

/**
 * 按验证开始时间倒序列出最近的验证记录。
 *
 * 每次验证在 <数据目录>/nightwatch/<时间戳>_<账号>/ 下留一套证据：
 * trace.json（完整时间线）+ 各阶段截图 + result.json。
 * 这个函数给设置页的「验证日志」用。
 */
export function listTraces({ limit = 50 } = {}) {
  const root = path.join(getDataDir(), 'nightwatch')
  if (!fs.existsSync(root)) return { ok: true, root, items: [] }

  let dirs
  try {
    dirs = fs
      .readdirSync(root, { withFileTypes: true })
      .filter((d) => d.isDirectory())
      .map((d) => d.name)
  } catch {
    return { ok: true, root, items: [] }
  }

  const records = dirs.map((name) => {
    const dir = path.join(root, name)
    let trace
    try {
      trace = JSON.parse(fs.readFileSync(path.join(dir, 'trace.json'), 'utf8'))
    } catch {}
    // 验证记录的开始时间有 ISO 字符串和 Unix 毫秒两种格式。
    const startedAt = trace?.startedAt
    const ms = typeof startedAt === 'number' || typeof startedAt === 'string'
      ? new Date(startedAt).getTime()
      : NaN
    const validTime = Number.isFinite(ms)
    return {
      name,
      dir,
      ms: validTime ? ms : -Infinity,
      trace: trace ? {
        startedAt: validTime ? new Date(ms).toISOString() : null,
        accountId: trace.accountId || null,
        cdpPort: trace.cdpPort || null,
        trigger: trace.trigger || null,
        steps: Array.isArray(trace.timeline) ? trace.timeline.length : 0,
      } : null,
    }
  })
  records.sort((a, b) => b.ms - a.ms || b.name.localeCompare(a.name))

  const items = records.slice(0, limit).map(({ name, dir, trace }) => {
    let result = null
    try {
      result = JSON.parse(fs.readFileSync(path.join(dir, 'result.json'), 'utf8'))
    } catch {}
    let shots = []
    try {
      shots = fs
        .readdirSync(dir)
        .filter((f) => f.endsWith('.png'))
        .sort((a, b) => a.localeCompare(b, 'en', { numeric: true }))
    } catch {}

    return {
      id: name,
      dir,
      result: result || null,
      trace,
      shots,
    }
  })

  return { ok: true, root, items }
}

/** 读某一次验证的完整 trace.json。 */
export function readTrace(id) {
  const safe = String(id || '').replace(/[^a-zA-Z0-9_.-]/g, '')
  if (!safe) return { ok: false, error: '缺少 id' }
  const dir = path.join(getDataDir(), 'nightwatch', safe)
  try {
    const trace = JSON.parse(fs.readFileSync(path.join(dir, 'trace.json'), 'utf8'))
    const result = JSON.parse(fs.readFileSync(path.join(dir, 'result.json'), 'utf8'))
    return { ok: true, id: safe, trace, result }
  } catch (e) {
    return { ok: false, error: `读取失败：${String(e?.message || e)}` }
  }
}

/** 读某一次验证里的一张截图，返回 data URL。 */
export function readTraceShot(id, file) {
  const safeId = String(id || '').replace(/[^a-zA-Z0-9_.-]/g, '')
  const safeFile = String(file || '').replace(/[^a-zA-Z0-9_.-]/g, '')
  if (!safeId || !safeFile || !safeFile.endsWith('.png')) {
    return { ok: false, error: '参数不合法' }
  }
  const p = path.join(getDataDir(), 'nightwatch', safeId, safeFile)
  try {
    const buf = fs.readFileSync(p)
    if (buf.length > 8 * 1024 * 1024) return { ok: false, error: '截图过大' }
    return { ok: true, dataUrl: `data:image/png;base64,${buf.toString('base64')}`, bytes: buf.length }
  } catch (e) {
    return { ok: false, error: `读取截图失败：${String(e?.message || e)}` }
  }
}
