#!/usr/bin/env node
/**
 * 火山方舟（Volcengine Ark）多 API 密钥池与智能故障转移调度引擎
 *
 * 特性：
 *   - 密钥持久化在已 gitignore 的 .tmp/ark_keys.json（绝不写入代码库，绝不对外明文回显）
 *   - 首次加载自动从 .tmp/.env.local 的 ARK_API_KEY / ARK_API_KEYS 导入，零迁移成本
 *   - 支持三种调度策略：random（随机均衡，默认）/ round-robin（顺序轮询）/ least-used（最少调用优先）
 *   - 智能故障分类 + 熔断冷却 + 自动秒切下一把可用 Key：
 *       * 余额不足 / 欠费 / 额度耗尽 (402 / InsufficientBalance / QuotaExceeded / AccountOverdue) -> 冷却 6h 并切换
 *       * 鉴权失败 / 密钥无效 (401 / 403 / AuthenticationError / InvalidApiKey) -> 标记 invalid 冷却 24h 并切换
 *       * 模型未开通 (404 / ModelNotOpen) -> 冷却 1h 并切换
 *       * 频率/并发限流 (429 / RateLimit / TooManyRequests) -> 冷却 60s~180s 并切换
 *       * 服务端 5xx / 网络超时 -> 冷却 20s 并切换
 *       * 参数错误 (普通 400) -> 不误伤密钥，直接返回报错
 *   - 每次调用热读取 .tmp/ark_keys.json，在管理面板增删改密钥立即生效，无需重启网关
 */
import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { getDataDir, getEnv, loadLocalEnv, maskSecret } from './env_loader.mjs'

export const ARK_KEYS_FILE = path.join(getDataDir(), 'ark_keys.json')
export const VALID_STRATEGIES = ['random', 'round-robin', 'least-used']

const COOLDOWN_MS = {
  exhausted: 6 * 60 * 60 * 1000,       // 6h
  invalid: 24 * 60 * 60 * 1000,        // 24h
  model_unavailable: 60 * 60 * 1000,   // 1h
  rate_limited_base: 60 * 1000,        // 60s (escalates up to 180s)
  transient: 20 * 1000,                // 20s
}

function makeKeyId() {
  return 'ark_' + crypto.randomBytes(4).toString('hex')
}

function nowIso() {
  return new Date().toISOString()
}

function normalizeEntry(raw, idx = 0) {
  const apiKey = String(raw?.apiKey || '').trim()
  if (!apiKey) return null
  return {
    id: String(raw?.id || makeKeyId()),
    label: String(raw?.label || `火山密钥 #${idx + 1}`).trim() || `火山密钥 #${idx + 1}`,
    apiKey,
    enabled: raw?.enabled !== false,
    status: String(raw?.status || 'healthy'),
    cooldownUntil: Number(raw?.cooldownUntil || 0) || 0,
    successCount: Number(raw?.successCount || 0) || 0,
    failCount: Number(raw?.failCount || 0) || 0,
    consecutiveFails: Number(raw?.consecutiveFails || 0) || 0,
    lastUsedAt: String(raw?.lastUsedAt || ''),
    lastError: String(raw?.lastError || ''),
    lastHttpStatus: Number(raw?.lastHttpStatus || 0) || 0,
    createdAt: String(raw?.createdAt || nowIso()),
  }
}

function writePoolAtomic(pool) {
  fs.mkdirSync(path.dirname(ARK_KEYS_FILE), { recursive: true })
  const tmpFile = `${ARK_KEYS_FILE}.${process.pid}.${Date.now()}.tmp`
  fs.writeFileSync(tmpFile, JSON.stringify(pool, null, 2), 'utf8')
  try {
    fs.renameSync(tmpFile, ARK_KEYS_FILE)
  } catch {
    fs.writeFileSync(ARK_KEYS_FILE, JSON.stringify(pool, null, 2), 'utf8')
    try { fs.rmSync(tmpFile, { force: true }) } catch {}
  }
}

function bootstrapFromEnv() {
  loadLocalEnv(true)
  const rawList = []
  const multi = getEnv('ARK_API_KEYS', '')
  if (multi) {
    for (const part of multi.split(/[\r\n,;]+/)) {
      const k = part.trim()
      if (k && !rawList.includes(k)) rawList.push(k)
    }
  }
  const single = getEnv('ARK_API_KEY', '').trim()
  if (single && !rawList.includes(single)) rawList.unshift(single)

  const keys = rawList.map((apiKey, idx) =>
    normalizeEntry({
      label: idx === 0 ? '主密钥 #1 (自动导入)' : `备用密钥 #${idx + 1}`,
      apiKey,
      enabled: true,
      status: 'healthy',
    }, idx)
  ).filter(Boolean)

  const pool = {
    version: 1,
    strategy: 'random',
    rrCursor: 0,
    keys,
  }
  if (keys.length > 0) {
    try { writePoolAtomic(pool) } catch {}
  }
  return pool
}

export function loadArkKeyPool() {
  if (!fs.existsSync(ARK_KEYS_FILE)) {
    return bootstrapFromEnv()
  }
  try {
    const raw = JSON.parse(fs.readFileSync(ARK_KEYS_FILE, 'utf8'))
    const strategy = VALID_STRATEGIES.includes(raw?.strategy) ? raw.strategy : 'random'
    const keys = (Array.isArray(raw?.keys) ? raw.keys : [])
      .map((item, idx) => normalizeEntry(item, idx))
      .filter(Boolean)
    return {
      version: 1,
      strategy,
      rrCursor: Number(raw?.rrCursor || 0) || 0,
      keys,
    }
  } catch {
    return bootstrapFromEnv()
  }
}

function refreshExpiredCooldowns(pool) {
  const now = Date.now()
  let mutated = false
  for (const k of pool.keys) {
    if (k.cooldownUntil > 0 && k.cooldownUntil <= now) {
      k.cooldownUntil = 0
      if (k.status !== 'healthy') {
        k.status = 'healthy'
      }
      mutated = true
    }
  }
  return mutated
}

export function sanitizeKeyEntry(k, now = Date.now()) {
  const cooling = k.cooldownUntil > now
  const remainingSec = cooling ? Math.ceil((k.cooldownUntil - now) / 1000) : 0
  const effectiveStatus = !k.enabled
    ? 'disabled'
    : (cooling ? (k.status || 'error') : (k.status === 'invalid' ? 'invalid' : 'healthy'))
  return {
    id: k.id,
    label: k.label,
    maskedKey: maskSecret(k.apiKey),
    enabled: Boolean(k.enabled),
    status: effectiveStatus,
    healthyNow: Boolean(k.enabled && !cooling && effectiveStatus === 'healthy'),
    cooldownUntil: cooling ? k.cooldownUntil : 0,
    cooldownRemainingSec: remainingSec,
    successCount: k.successCount,
    failCount: k.failCount,
    consecutiveFails: k.consecutiveFails,
    lastUsedAt: k.lastUsedAt || '',
    lastError: k.lastError || '',
    lastHttpStatus: k.lastHttpStatus || 0,
    createdAt: k.createdAt || '',
  }
}

export function getArkPoolPublicState() {
  const pool = loadArkKeyPool()
  if (refreshExpiredCooldowns(pool)) {
    try { writePoolAtomic(pool) } catch {}
  }
  const now = Date.now()
  const items = pool.keys.map((k) => sanitizeKeyEntry(k, now))
  const enabledItems = items.filter((x) => x.enabled)
  const healthyItems = enabledItems.filter((x) => x.healthyNow)
  const coolingItems = enabledItems.filter((x) => x.cooldownRemainingSec > 0)
  const exhaustedItems = enabledItems.filter((x) => x.status === 'exhausted')
  const invalidItems = enabledItems.filter((x) => x.status === 'invalid')
  return {
    ok: true,
    strategy: pool.strategy,
    summary: {
      total: items.length,
      enabled: enabledItems.length,
      healthy: healthyItems.length,
      coolingDown: coolingItems.length,
      exhausted: exhaustedItems.length,
      invalid: invalidItems.length,
    },
    keys: items,
  }
}

export function addArkKeys(inputs = []) {
  const list = Array.isArray(inputs) ? inputs : [inputs]
  const pool = loadArkKeyPool()
  const added = []
  const skipped = []

  for (const item of list) {
    const rawKey = String(typeof item === 'string' ? item : (item?.apiKey || item?.key || '')).trim()
    if (!rawKey) continue
    const dup = pool.keys.find((x) => x.apiKey === rawKey)
    if (dup) {
      skipped.push({ maskedKey: maskSecret(rawKey), reason: `密钥已存在 (${dup.label})` })
      continue
    }
    const label = String(typeof item === 'object' ? (item?.label || '') : '').trim() || `火山密钥 #${pool.keys.length + 1}`
    const entry = normalizeEntry({
      id: makeKeyId(),
      label,
      apiKey: rawKey,
      enabled: typeof item === 'object' && item?.enabled !== undefined ? Boolean(item.enabled) : true,
      status: 'healthy',
    }, pool.keys.length)
    pool.keys.push(entry)
    added.push(sanitizeKeyEntry(entry))
  }

  writePoolAtomic(pool)
  return { ok: true, added, skipped, state: getArkPoolPublicState() }
}

export function updateArkKey({ id, label, enabled, apiKey } = {}) {
  const pool = loadArkKeyPool()
  const entry = pool.keys.find((x) => x.id === id)
  if (!entry) throw new Error(`未找到密钥 ID: ${id}`)

  if (label !== undefined && String(label).trim()) {
    entry.label = String(label).trim()
  }
  if (enabled !== undefined) {
    entry.enabled = Boolean(enabled)
  }
  if (apiKey !== undefined && String(apiKey).trim()) {
    const nextKey = String(apiKey).trim()
    const dup = pool.keys.find((x) => x.id !== id && x.apiKey === nextKey)
    if (dup) throw new Error(`该 API 密钥已存在于「${dup.label}」中`)
    entry.apiKey = nextKey
    entry.status = 'healthy'
    entry.cooldownUntil = 0
    entry.consecutiveFails = 0
    entry.lastError = ''
  }

  writePoolAtomic(pool)
  return { ok: true, key: sanitizeKeyEntry(entry), state: getArkPoolPublicState() }
}

export function deleteArkKey(id) {
  const pool = loadArkKeyPool()
  const idx = pool.keys.findIndex((x) => x.id === id)
  if (idx < 0) throw new Error(`未找到密钥 ID: ${id}`)
  const [removed] = pool.keys.splice(idx, 1)
  writePoolAtomic(pool)
  return { ok: true, removed: sanitizeKeyEntry(removed), state: getArkPoolPublicState() }
}

export function setArkStrategy(strategy) {
  const s = String(strategy || '').trim().toLowerCase()
  if (!VALID_STRATEGIES.includes(s)) {
    throw new Error(`不支持的调度策略: ${strategy}（可选: ${VALID_STRATEGIES.join(' | ')}）`)
  }
  const pool = loadArkKeyPool()
  pool.strategy = s
  writePoolAtomic(pool)
  return { ok: true, strategy: s, state: getArkPoolPublicState() }
}

export function resetArkKeyCooldown({ id = '', all = false } = {}) {
  const pool = loadArkKeyPool()
  let count = 0
  for (const k of pool.keys) {
    if (all || (id && k.id === id)) {
      k.status = 'healthy'
      k.cooldownUntil = 0
      k.consecutiveFails = 0
      k.lastError = ''
      count++
    }
  }
  writePoolAtomic(pool)
  return { ok: true, resetCount: count, state: getArkPoolPublicState() }
}

/**
 * 智能分类火山方舟错误，决定是否应自动切换到下一把可用密钥以及冷却时长。
 */
export function classifyArkFailure({ httpStatus = 0, errorCode = '', errorMessage = '' } = {}) {
  const status = Number(httpStatus || 0)
  const combined = `${errorCode} ${errorMessage}`.toLowerCase()

  // 1. 余额不足 / 欠费 / 免费额度或配额用完
  if (
    status === 402 ||
    /overdue|insufficient.?balance|quota.?exceeded|set.?limit.?exceeded|balance.?not.?enough|arrears|free.?tier|credit|余额不足|欠费|额度不足|额度已用完|配额|超出限额|扣费失败/.test(combined)
  ) {
    return {
      category: 'exhausted',
      failover: true,
      cooldownMs: COOLDOWN_MS.exhausted,
      summary: '余额或免费额度不足',
    }
  }

  // 2. 鉴权失败 / API Key 无效或被吊销
  if (
    status === 401 ||
    status === 403 ||
    /authentication|invalid.?api.?key|access.?denied|unauthorized|forbidden|apikey.*invalid|鉴权失败|密钥无效|无权限/.test(combined)
  ) {
    return {
      category: 'invalid',
      failover: true,
      cooldownMs: COOLDOWN_MS.invalid,
      summary: '密钥无效或鉴权失败',
    }
  }

  // 3. 当前账号未开通该模型或接入点
  if (
    status === 404 ||
    /model.?not.?open|invalid.?endpoint|not.?found|未开通|模型不存在|未授权模型/.test(combined)
  ) {
    return {
      category: 'model_unavailable',
      failover: true,
      cooldownMs: COOLDOWN_MS.model_unavailable,
      summary: '该账号未开通目标模型',
    }
  }

  // 4. 限流 / 并发上限 (429)
  if (
    status === 429 ||
    /rate.?limit|too.?many.?requests|limit.?exceeded|qps|rpm|tpm|concurrency|限流|并发|频率过高/.test(combined)
  ) {
    return {
      category: 'rate_limited',
      failover: true,
      cooldownMs: COOLDOWN_MS.rate_limited_base,
      summary: '触发限流/并发保护',
    }
  }

  // 5. 服务端 5xx / 网络抖动 / 超时
  if (
    status >= 500 ||
    status === 0 ||
    /timeout|timed.?out|aborted|fetch failed|econnreset|etimedout|enotfound|socket|service.?unavailable|internal.?error/.test(combined)
  ) {
    return {
      category: 'error',
      failover: true,
      cooldownMs: COOLDOWN_MS.transient,
      summary: status >= 500 ? `服务端异常 HTTP ${status}` : '网络超时或抖动',
    }
  }

  // 6. 普通 400 参数错误：非密钥故障，不误熔断密钥
  return {
    category: 'client_error',
    failover: false,
    cooldownMs: 0,
    summary: `请求参数错误 HTTP ${status}`,
  }
}

function shuffleInPlace(arr) {
  for (let i = arr.length - 1; i > 0; i--) {
    const j = crypto.randomInt(0, i + 1)
    ;[arr[i], arr[j]] = [arr[j], arr[i]]
  }
  return arr
}

function orderCandidates(keys, strategy, rrCursor = 0) {
  const list = [...keys]
  if (list.length <= 1) return list
  if (strategy === 'round-robin') {
    const start = ((Number(rrCursor) || 0) % list.length + list.length) % list.length
    return [...list.slice(start), ...list.slice(0, start)]
  }
  if (strategy === 'least-used') {
    shuffleInPlace(list)
    return list.sort((a, b) => (a.successCount - b.successCount) || (a.consecutiveFails - b.consecutiveFails))
  }
  // default: 'random'
  return shuffleInPlace(list)
}

/**
 * 构建带故障转移优先级的候选密钥序列：
 *   Tier 1: 已启用且当前健康（未冷却）的密钥（按策略排序：随机 / 轮询 / 最少调用）
 *   Tier 2: 已启用但处于短暂限流/网络冷却中的密钥（仅当 Tier 1 全部失败时才兜底尝试）
 *   Tier 3: 仅当没有任何 Tier 1/2 时，最后兜底尝试 exhausted 密钥（以防用户刚充值但未点重置冷却）
 */
export function selectCandidateKeys(pool) {
  const now = Date.now()
  const enabled = pool.keys.filter((k) => k.enabled && k.apiKey)
  if (!enabled.length) return []

  const tier1 = []
  const tier2 = []
  const tier3 = []
  for (const k of enabled) {
    const cooling = k.cooldownUntil > now
    if (!cooling && k.status !== 'invalid') {
      tier1.push(k)
    } else if (k.status === 'rate_limited' || k.status === 'error') {
      tier2.push(k)
    } else if (k.status === 'exhausted' || k.status === 'model_unavailable') {
      tier3.push(k)
    }
  }

  const ordered1 = orderCandidates(tier1, pool.strategy, pool.rrCursor)
  const ordered2 = tier2.sort((a, b) => a.cooldownUntil - b.cooldownUntil)
  const ordered3 = tier3.sort((a, b) => a.cooldownUntil - b.cooldownUntil)

  if (ordered1.length || ordered2.length) {
    return [...ordered1, ...ordered2]
  }
  return ordered3.length ? ordered3 : enabled
}

/**
 * 核心智能调度执行器：
 * 自动按策略挑选可用密钥执行 taskFn(apiKey, keyMeta)；
 * 遇到余额耗尽/配额不足/429限流/鉴权失败/未开通模型等故障自动熔断冷却该 Key，
 * 并无缝切换到池中下一把可用 Key 继续完成本次请求。
 */
export async function executeWithArkKeyPool(taskFn) {
  const pool = loadArkKeyPool()
  refreshExpiredCooldowns(pool)

  const candidates = selectCandidateKeys(pool)
  if (!candidates.length) {
    throw new Error('未配置任何已启用的火山方舟 API 密钥（请在管理中心「火山方舟音频 / 语音 -> 密钥池管理」中添加 API 密钥，或在 .tmp/.env.local 配置 ARK_API_KEY）')
  }

  // Advance round-robin cursor immediately so concurrent requests spread across keys
  if (pool.strategy === 'round-robin') {
    pool.rrCursor = ((pool.rrCursor || 0) + 1) % Math.max(1, candidates.length)
    try { writePoolAtomic(pool) } catch {}
  }

  const failoverHistory = []

  for (const candidate of candidates) {
    const keyMeta = {
      id: candidate.id,
      label: candidate.label,
      maskedKey: maskSecret(candidate.apiKey),
    }
    try {
      const result = await taskFn(candidate.apiKey, keyMeta)
      // Reload fresh pool state before writing success stats so concurrent updates don't clobber each other
      const latest = loadArkKeyPool()
      const target = latest.keys.find((x) => x.id === candidate.id)
      if (target) {
        target.status = 'healthy'
        target.cooldownUntil = 0
        target.consecutiveFails = 0
        target.successCount = (target.successCount || 0) + 1
        target.lastUsedAt = nowIso()
        target.lastError = ''
        target.lastHttpStatus = 200
        try { writePoolAtomic(latest) } catch {}
      }
      return { result, keyMeta, failoverHistory }
    } catch (err) {
      const httpStatus = Number(err?.httpStatus || 0)
      const errorCode = String(err?.errorCode || '')
      const errorMessage = String(err?.message || err)
      const cls = classifyArkFailure({ httpStatus, errorCode, errorMessage })

      const latest = loadArkKeyPool()
      const target = latest.keys.find((x) => x.id === candidate.id)
      if (target && cls.failover) {
        target.failCount = (target.failCount || 0) + 1
        target.consecutiveFails = (target.consecutiveFails || 0) + 1
        target.lastUsedAt = nowIso()
        target.lastHttpStatus = httpStatus
        target.lastError = `[${cls.summary}] ${errorMessage}`.slice(0, 220)
        target.status = cls.category
        let cdMs = cls.cooldownMs
        if (cls.category === 'rate_limited') {
          cdMs = Math.min(180000, COOLDOWN_MS.rate_limited_base * Math.min(3, target.consecutiveFails))
        }
        target.cooldownUntil = Date.now() + cdMs
        try { writePoolAtomic(latest) } catch {}
      }

      failoverHistory.push({
        id: candidate.id,
        label: candidate.label,
        maskedKey: keyMeta.maskedKey,
        category: cls.category,
        summary: cls.summary,
        httpStatus,
        error: errorMessage.slice(0, 180),
      })

      if (!cls.failover) {
        throw err
      }
      // Continue immediately to next available key in the pool!
    }
  }

  const detail = failoverHistory
    .map((f) => `${f.label}(${f.maskedKey}): ${f.summary}${f.httpStatus ? ` [HTTP ${f.httpStatus}]` : ''}`)
    .join(' ; ')
  throw new Error(`火山方舟密钥池中全部 ${failoverHistory.length} 把可用密钥均调用失败：${detail}`)
}

/** 零扣费在线测活（调用 GET /api/v3/models 校验密钥有效性） */
export async function testArkKeys({ id = '', all = false, baseUrl = '', audioModel = '' } = {}) {
  const pool = loadArkKeyPool()
  const resolvedBase = (baseUrl || getEnv('ARK_BASE_URL', 'https://ark.cn-beijing.volces.com/api/v3')).replace(/\/+$/, '')
  const resolvedAudioModel = audioModel || getEnv('ARK_AUDIO_MODEL', 'doubao-seed-audio-1-5-261128')

  const targets = pool.keys.filter((k) => (all ? k.enabled : (id ? k.id === id : k.enabled)))
  if (!targets.length) {
    return { ok: true, results: [], state: getArkPoolPublicState() }
  }

  const results = []
  for (const k of targets) {
    const t0 = Date.now()
    const ctrl = new AbortController()
    const timer = setTimeout(() => ctrl.abort(), 10000)
    try {
      const resp = await fetch(`${resolvedBase}/models`, {
        method: 'GET',
        headers: { Authorization: `Bearer ${k.apiKey}` },
        signal: ctrl.signal,
      })
      const text = await resp.text()
      let data = null
      try { data = JSON.parse(text) } catch {}
      const latencyMs = Date.now() - t0
      if (resp.ok) {
        const models = Array.isArray(data?.data) ? data.data : []
        const hasAudio = models.some((m) => String(m?.id || '').includes('seed-audio') || m?.id === resolvedAudioModel)
        k.status = 'healthy'
        k.cooldownUntil = 0
        k.consecutiveFails = 0
        k.lastError = ''
        k.lastHttpStatus = resp.status
        results.push({
          id: k.id,
          label: k.label,
          maskedKey: maskSecret(k.apiKey),
          ok: true,
          httpStatus: resp.status,
          latencyMs,
          modelCount: models.length,
          audioModelListed: hasAudio,
        })
      } else {
        const errCode = String(data?.error?.code || '')
        const errMsg = String(data?.error?.message || text.slice(0, 180))
        const cls = classifyArkFailure({ httpStatus: resp.status, errorCode: errCode, errorMessage: errMsg })
        k.status = cls.category
        k.lastHttpStatus = resp.status
        k.lastError = `[测活失败: ${cls.summary}] ${errMsg}`.slice(0, 220)
        if (cls.cooldownMs > 0) k.cooldownUntil = Date.now() + cls.cooldownMs
        results.push({
          id: k.id,
          label: k.label,
          maskedKey: maskSecret(k.apiKey),
          ok: false,
          httpStatus: resp.status,
          latencyMs,
          category: cls.category,
          summary: cls.summary,
          error: errMsg,
        })
      }
    } catch (e) {
      const latencyMs = Date.now() - t0
      const msg = String(e?.message || e)
      k.status = 'error'
      k.lastError = `[测活网络异常] ${msg}`.slice(0, 220)
      k.cooldownUntil = Date.now() + COOLDOWN_MS.transient
      results.push({
        id: k.id,
        label: k.label,
        maskedKey: maskSecret(k.apiKey),
        ok: false,
        httpStatus: 0,
        latencyMs,
        category: 'error',
        summary: '网络异常/超时',
        error: msg,
      })
    } finally {
      clearTimeout(timer)
    }
  }

  writePoolAtomic(pool)
  return { ok: true, results, state: getArkPoolPublicState() }
}

// Standalone CLI for GUI fallback (when 8787 gateway is stopped) & manual scripting
const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
if (isMain) {
  const cmd = String(process.argv[2] || 'list').toLowerCase()
  const args = {}
  for (let i = 3; i < process.argv.length; i++) {
    const a = process.argv[i]
    if (!a.startsWith('--')) continue
    const k = a.slice(2)
    const next = process.argv[i + 1]
    if (next === undefined || next.startsWith('--')) {
      args[k] = true
    } else {
      args[k] = next
      i++
    }
  }
  try {
    let out
    if (cmd === 'list' || cmd === 'status') {
      out = getArkPoolPublicState()
    } else if (cmd === 'add') {
      if (args['stdin-json']) {
        const chunks = []
        for await (const c of process.stdin) chunks.push(c)
        const payload = JSON.parse(Buffer.concat(chunks).toString('utf8'))
        out = addArkKeys(Array.isArray(payload) ? payload : (payload.items || [payload]))
      } else {
        out = addArkKeys([{ label: args.label || '', apiKey: args.key || '' }])
      }
    } else if (cmd === 'update') {
      const enabled = args.enabled === undefined ? undefined : (args.enabled === 'true' || args.enabled === true || args.enabled === '1')
      out = updateArkKey({ id: args.id, label: args.label, enabled, apiKey: args.key })
    } else if (cmd === 'delete' || cmd === 'remove') {
      out = deleteArkKey(args.id)
    } else if (cmd === 'strategy') {
      out = setArkStrategy(args.value || args.strategy)
    } else if (cmd === 'reset') {
      out = resetArkKeyCooldown({ id: args.id || '', all: Boolean(args.all || !args.id) })
    } else if (cmd === 'test') {
      out = await testArkKeys({ id: args.id || '', all: Boolean(args.all || !args.id) })
    } else {
      throw new Error(`Unknown command: ${cmd}. Expected list|add|update|delete|strategy|reset|test`)
    }
    console.log(JSON.stringify(out, null, 2))
  } catch (e) {
    console.error(JSON.stringify({ ok: false, error: String(e?.message || e) }, null, 2))
    process.exit(1)
  }
}
