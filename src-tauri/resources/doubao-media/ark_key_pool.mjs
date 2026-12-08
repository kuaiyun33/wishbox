#!/usr/bin/env node
/**
 * 火山方舟（Volcengine Ark）多 API 密钥池、双轨额度查询与按模型智能调度引擎
 *
 * 特性：
 *   - 密钥与可选只读 IAM AK/SK 持久化在 `<DOUBAO_MEDIA_DATA_DIR>/ark_keys.json`（权限 0600，原子写盘，绝不对外明文回显）
 *   - 零迁移升级：首次加载自动兼容旧版 ark_keys.json 与 .env.local 中的 ARK_API_KEY / ARK_API_KEYS
 *   - 双轨额度查询（覆盖本网关核心模型：音频 Seed-Audio-1.5 与生图 Seedream-5.5）：
 *       1) 绑定火山引擎只读 IAM AK/SK：零外部依赖 HMAC-SHA256 V4 签名调用官方管控面 OpenAPI
 *          - ark:ListModelActivations (2024-01-01, ark.<region>.volcengineapi.com, WithFreeUsage=true, WithPrice=true)：
 *            拉取各模型真实开通状态 (State)、初始免费额度 (InitialInferenceFreeUsage) 与免费资源包 (FreeResourcePackItems)
 *            （与方舟控制台右上角「免费额度剩余」同源，音频单位 ms 自动换算为分钟，精确匹配 50.00 / 60.00 分钟）
 *          - billing:ListResourcePackages (2022-01-01, open.volcengineapi.com, ResourceType="Package", MaxResults="20")：
 *            拉取实时生效的免费/预付费资源包精确余量 (AvailableAmount) 与到期时间 (ExpiryTime)，并与 FreeResourcePackItems 自动去重合并
 *          - billing:QueryBalanceAcct (2022-01-01, open.volcengineapi.com)：可选按量兜底余额参考（现金 / 信用 / 欠费）
 *       2) 未绑定 AK/SK：零扣费 GET /api/v3/models 探测模型目录 + 本地累计消耗统计 + 可选手动配置初始免费额度自动扣减
 *   - 严格区分「手动停用 (enabled=false)」与「无额度自动临时暂停 (autoPaused=true)」：
 *       * 手动关闭的密钥绝不会被定时刷新或查额自动启用
 *       * 因无额度/欠费/限流自动临时暂停的密钥（enabled 仍为 true），在定时自动刷新检测到有额度或冷却到期后自动恢复可用
 *   - 按模型独立调度：音频与生图分别追踪额度与冷却（生图无额度不影响音频继续用），遇 402/429/401/404/5xx 秒切下一可用 Key
 */
import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { getDataDir, getEnv, loadLocalEnv, maskSecret } from './env_loader.mjs'

export const DEFAULT_ARK_BASE_URL = 'https://ark.cn-beijing.volces.com/api/v3'
export const DEFAULT_ARK_AUDIO_MODEL = 'doubao-seed-audio-1-5-261128'
export const DEFAULT_ARK_IMAGE_MODEL = 'doubao-seedream-5-5-261028'
export const DEFAULT_TTS_MODEL_LABEL = 'seed-tts-2.0 / 3.0'
export const DEFAULT_AUTO_REFRESH_INTERVAL_SEC = 600
export const VALID_STRATEGIES = ['random', 'round-robin', 'least-used']
export const TRACKED_MODEL_KEYS = ['audio', 'image', 'tts']
export const SPEECH_TTS_RESOURCE_IDS = [
  'volc.seedtts3.default',
  'volc.seedtts.default',
  'volc.seedtts2.default',
  'volc.service_type.10029',
  'seed-tts-3.0',
  'doubao-seed-tts-3.0',
  'seed-tts-2.0',
  'seed-tts-2.0-standard',
  'seed-tts-2.0-expressive',
  'seed-tts-1.0',
]

/** 兼容旧导出；内部全部使用动态 `getArkKeysFile()` 以支持测试动态切换 DOUBAO_MEDIA_DATA_DIR。 */
export const ARK_KEYS_FILE = path.join(getDataDir(), 'ark_keys.json')

export function getArkKeysFile() {
  return path.join(getDataDir(), 'ark_keys.json')
}

const COOLDOWN_MS = {
  exhausted: 6 * 60 * 60 * 1000,       // 6h（若绑定 AK/SK 检测到充值会提前自动解冻）
  invalid: 24 * 60 * 60 * 1000,        // 24h
  model_unavailable: 60 * 60 * 1000,   // 1h
  rate_limited_base: 60 * 1000,        // 60s（连续限流递增至 180s）
  transient: 20 * 1000,                // 20s
}

function makeKeyId() {
  return 'ark_' + crypto.randomBytes(4).toString('hex')
}

function nowIso() {
  return new Date().toISOString()
}

function roundNum(n, digits = 2) {
  if (!Number.isFinite(n)) return 0
  const p = 10 ** digits
  return Math.round(n * p) / p
}

function toFiniteNumber(raw, fallback = null) {
  if (raw === null || raw === undefined || raw === '') return fallback
  const n = Number(String(raw).replace(/,/g, '').trim())
  return Number.isFinite(n) ? n : fallback
}

export function normalizeAutoRefreshInterval(raw, fallback = DEFAULT_AUTO_REFRESH_INTERVAL_SEC) {
  if (raw === undefined || raw === null || raw === '') return fallback
  const n = Math.floor(Number(raw))
  if (!Number.isFinite(n)) return fallback
  if (n <= 0) return 0
  return Math.max(60, Math.min(86400, n))
}

function getConfiguredModelIds(audioModelOverride = '', imageModelOverride = '') {
  return {
    audio: String(audioModelOverride || getEnv('ARK_AUDIO_MODEL', DEFAULT_ARK_AUDIO_MODEL)).trim() || DEFAULT_ARK_AUDIO_MODEL,
    image: String(imageModelOverride || getEnv('ARK_IMAGE_MODEL', DEFAULT_ARK_IMAGE_MODEL)).trim() || DEFAULT_ARK_IMAGE_MODEL,
    tts: DEFAULT_TTS_MODEL_LABEL,
  }
}

function defaultModelLabel(modelKey) {
  if (modelKey === 'image') return '生图 Seedream'
  if (modelKey === 'tts') return 'TTS 语音合成'
  return '音频 Seed-Audio'
}

function defaultModelUnit(modelKey) {
  if (modelKey === 'image') return 'count'
  if (modelKey === 'tts') return 'char'
  return 'sec'
}

function normalizeManualLimitItem(raw, modelKey) {
  if (!raw || typeof raw !== 'object') return null
  const total = toFiniteNumber(raw.total, null)
  if (total === null || total <= 0) return null
  const rawUnit = String(raw.unit || defaultModelUnit(modelKey)).trim().toLowerCase()
  const unit = ['sec', 'min', 'count', 'char', 'wchar', 'token', 'cny'].includes(rawUnit)
    ? rawUnit
    : defaultModelUnit(modelKey)
  return { total: roundNum(total, 2), unit }
}

function normalizeManualLimits(raw) {
  if (!raw || typeof raw !== 'object') return {}
  const out = {}
  const audio = normalizeManualLimitItem(raw.audio, 'audio')
  const image = normalizeManualLimitItem(raw.image, 'image')
  const tts = normalizeManualLimitItem(raw.tts, 'tts')
  if (audio) out.audio = audio
  if (image) out.image = image
  if (tts) out.tts = tts
  return out
}

function normalizeModelQuota(raw, modelKey, modelId) {
  const src = raw && typeof raw === 'object' ? raw : {}
  const total = toFiniteNumber(src.total, null)
  const used = Math.max(0, toFiniteNumber(src.used, 0) || 0)
  const remaining = toFiniteNumber(src.remaining, total !== null ? Math.max(0, roundNum(total - used, 2)) : null)
  return {
    modelKey,
    modelId: String(src.modelId || modelId || '').trim(),
    label: defaultModelLabel(modelKey),
    status: String(src.status || 'unknown'),
    listed: typeof src.listed === 'boolean' ? src.listed : null,
    source: ['openapi', 'manual', 'local'].includes(src.source) ? src.source : 'local',
    unit: String(src.unit || defaultModelUnit(modelKey)),
    total,
    used: roundNum(used, 2),
    remaining: remaining !== null ? Math.max(0, roundNum(remaining, 2)) : null,
    localCalls: Math.max(0, Math.floor(Number(src.localCalls || 0) || 0)),
    localUsedUnits: Math.max(0, roundNum(Number(src.localUsedUnits || 0) || 0, 2)),
    expireTime: String(src.expireTime || ''),
    packageCount: Math.max(0, Math.floor(Number(src.packageCount || 0) || 0)),
    cooldownUntil: Math.max(0, Number(src.cooldownUntil || 0) || 0),
    autoPaused: Boolean(src.autoPaused),
    lastError: String(src.lastError || ''),
    updatedAt: String(src.updatedAt || ''),
  }
}

function normalizeQuotaSnapshot(raw) {
  if (!raw || typeof raw !== 'object') {
    return {
      source: 'none',
      availableBalance: null,
      cashBalance: null,
      creditLimit: null,
      arrearsBalance: null,
      currency: 'CNY',
      packageSummary: [],
      lastCheckedAt: '',
      error: '',
    }
  }
  const pkgs = Array.isArray(raw.packageSummary)
    ? raw.packageSummary.slice(0, 30).map((p) => ({
        id: String(p?.id || ''),
        product: String(p?.product || ''),
        spec: String(p?.spec || ''),
        total: toFiniteNumber(p?.total, null),
        used: toFiniteNumber(p?.used, null),
        remaining: toFiniteNumber(p?.remaining, null),
        unit: String(p?.unit || ''),
        expireTime: String(p?.expireTime || ''),
        status: String(p?.status || ''),
        matchedModel: String(p?.matchedModel || 'general'),
      }))
    : []
  return {
    source: ['openapi', 'probe', 'none'].includes(raw.source) ? raw.source : 'none',
    availableBalance: toFiniteNumber(raw.availableBalance, null),
    cashBalance: toFiniteNumber(raw.cashBalance, null),
    creditLimit: toFiniteNumber(raw.creditLimit, null),
    arrearsBalance: toFiniteNumber(raw.arrearsBalance, null),
    currency: String(raw.currency || 'CNY'),
    packageSummary: pkgs,
    lastCheckedAt: String(raw.lastCheckedAt || ''),
    error: String(raw.error || ''),
  }
}

function normalizeEntry(raw, idx = 0, modelIds = getConfiguredModelIds()) {
  const apiKey = String(raw?.apiKey || '').trim()
  if (!apiKey) return null
  const manualLimits = normalizeManualLimits(raw?.manualLimits)
  const rawQuotas = raw?.modelQuotas && typeof raw.modelQuotas === 'object' ? raw.modelQuotas : {}
  const modelQuotas = {
    audio: normalizeModelQuota(rawQuotas.audio, 'audio', modelIds.audio),
    image: normalizeModelQuota(rawQuotas.image, 'image', modelIds.image),
    tts: normalizeModelQuota(rawQuotas.tts, 'tts', modelIds.tts),
  }
  const quotaSnapshot = normalizeQuotaSnapshot(raw?.quotaSnapshot)
  const status = String(raw?.status || 'healthy')
  const cooldownUntil = Math.max(0, Number(raw?.cooldownUntil || 0) || 0)
  const entry = {
    id: String(raw?.id || makeKeyId()),
    label: String(raw?.label || `火山密钥 #${idx + 1}`).trim() || `火山密钥 #${idx + 1}`,
    apiKey,
    volcAccessKey: String(raw?.volcAccessKey || '').trim(),
    volcSecretKey: String(raw?.volcSecretKey || '').trim(),
    volcRegion: String(raw?.volcRegion || 'cn-beijing').trim() || 'cn-beijing',
    enabled: raw?.enabled !== false,
    autoPaused: Boolean(raw?.autoPaused || (status === 'exhausted' && cooldownUntil > Date.now())),
    autoPauseReason: String(raw?.autoPauseReason || ''),
    status,
    cooldownUntil,
    successCount: Math.max(0, Number(raw?.successCount || 0) || 0),
    failCount: Math.max(0, Number(raw?.failCount || 0) || 0),
    consecutiveFails: Math.max(0, Number(raw?.consecutiveFails || 0) || 0),
    lastUsedAt: String(raw?.lastUsedAt || ''),
    lastError: String(raw?.lastError || ''),
    lastHttpStatus: Math.max(0, Number(raw?.lastHttpStatus || 0) || 0),
    manualLimits,
    modelQuotas,
    quotaSnapshot,
    createdAt: String(raw?.createdAt || nowIso()),
  }
  syncManualLimitsIntoEntry(entry, modelIds)
  return entry
}

/** 根据手动设置的初始免费额度重算本地剩余量（仅在无 OpenAPI 资源包覆盖时生效）。 */
function syncManualLimitsIntoEntry(entry, modelIds = getConfiguredModelIds()) {
  for (const mk of TRACKED_MODEL_KEYS) {
    const mq = entry.modelQuotas[mk]
    mq.modelId = modelIds[mk]
    mq.label = defaultModelLabel(mk)
    const ml = entry.manualLimits?.[mk]
    if (mq.source === 'openapi' && (mq.packageCount > 0 || !ml)) {
      continue
    }
    if (ml && ml.total > 0) {
      mq.source = 'manual'
      mq.unit = ml.unit
      mq.total = ml.total
      const usedVal = ml.unit === 'min'
        ? roundNum(mq.localUsedUnits / 60, 2)
        : ml.unit === 'wchar'
          ? roundNum(mq.localUsedUnits / 10000, 2)
          : (ml.unit === 'count' ? (mk === 'image' ? mq.localUsedUnits : mq.localCalls) : mq.localUsedUnits)
      mq.used = roundNum(usedVal, 2)
      mq.remaining = Math.max(0, roundNum(ml.total - usedVal, 2))
      if (mq.remaining <= 0) {
        mq.status = 'exhausted'
        mq.autoPaused = true
      } else if (mq.autoPaused && mq.status === 'exhausted' && mq.cooldownUntil <= Date.now()) {
        // 用户调大或重置了手动额度 -> 自动解除该模型暂停（绝不改 enabled！）
        mq.status = mq.listed === false ? 'unavailable' : 'available'
        mq.autoPaused = false
      }
    } else if (mq.source === 'manual') {
      // 用户清除了手动额度
      mq.source = 'local'
      mq.unit = defaultModelUnit(mk)
      mq.total = null
      mq.used = mk === 'image' ? mq.localUsedUnits : mq.localUsedUnits
      mq.remaining = null
      if (mq.autoPaused && mq.status === 'exhausted' && mq.cooldownUntil <= Date.now()) {
        mq.status = mq.listed === false ? 'unavailable' : (mq.listed === true ? 'available' : 'unknown')
        mq.autoPaused = false
      }
    } else {
      mq.source = 'local'
      mq.unit = defaultModelUnit(mk)
      mq.used = roundNum(mq.localUsedUnits, 2)
    }
  }
}

/** 根据各模型与余额状态同步整把 Key 的 autoPaused（绝不修改用户的手动开关 enabled！）。 */
function recomputeKeyAutoPause(entry, now = Date.now()) {
  const snap = entry.quotaSnapshot
  const hasOpenApi = snap?.source === 'openapi'
  const balance = snap?.availableBalance
  const credit = snap?.creditLimit || 0
  const arrears = snap?.arrearsBalance || 0
  const audioQ = entry.modelQuotas.audio
  const imageQ = entry.modelQuotas.image

  const audioExhausted = audioQ.status === 'exhausted' && (audioQ.autoPaused || audioQ.cooldownUntil > now)
  const imageExhausted = imageQ.status === 'exhausted' && (imageQ.autoPaused || imageQ.cooldownUntil > now)
  const hasAnyPkgRemaining =
    (audioQ.source === 'openapi' && (audioQ.remaining ?? 0) > 0) ||
    (imageQ.source === 'openapi' && (imageQ.remaining ?? 0) > 0) ||
    (Array.isArray(snap?.packageSummary) && snap.packageSummary.some((p) => (p.remaining ?? 0) > 0 && !/expired|used|unavailable|失效|过期/i.test(p.status)))

  // 1. OpenAPI 明确欠费且无可用资源包
  if (hasOpenApi && arrears > 0 && !hasAnyPkgRemaining) {
    entry.autoPaused = true
    entry.status = 'exhausted'
    entry.autoPauseReason = `账户欠费 ${arrears} ${snap.currency || 'CNY'}，已临时暂停`
    return
  }

  // 2. OpenAPI 余额 <= 0（含信用额度 <= 0）且音频/生图均无剩余资源包
  if (hasOpenApi && balance !== null && balance + credit <= 0 && !hasAnyPkgRemaining) {
    // 若至少有一个模型手动配置了 > 0 的免费额度，则不误判全停
    const anyManualLeft =
      (audioQ.source === 'manual' && (audioQ.remaining ?? 0) > 0) ||
      (imageQ.source === 'manual' && (imageQ.remaining ?? 0) > 0)
    if (!anyManualLeft) {
      entry.autoPaused = true
      entry.status = 'exhausted'
      entry.autoPauseReason = '账户可用余额与资源包均已耗尽，等待充值后自动恢复'
      return
    }
  }

  // 3. 音频与生图两个关注模型都已无额度
  if (audioExhausted && imageExhausted) {
    entry.autoPaused = true
    entry.status = 'exhausted'
    entry.autoPauseReason = '音频与生图模型额度均已耗尽，已临时暂停'
    return
  }

  // 4. 仅当整把 Key 自身处于未过期的全局 exhausted 冷却时保持暂停
  if (entry.status === 'exhausted' && entry.cooldownUntil > now) {
    entry.autoPaused = true
    if (!entry.autoPauseReason) entry.autoPauseReason = '余额或免费额度不足（冷却中）'
    return
  }

  // 5. 若此前因无额度自动暂停，但现在已有余额/资源包/冷却到期且至少有一个模型可用 -> 自动恢复！
  if (entry.autoPaused && entry.status === 'exhausted') {
    entry.autoPaused = false
    entry.autoPauseReason = ''
    entry.status = 'healthy'
    entry.cooldownUntil = 0
    entry.consecutiveFails = 0
    if (/余额|额度|欠费|资源包/.test(entry.lastError || '')) {
      entry.lastError = ''
    }
  } else if (entry.status !== 'exhausted' && entry.status !== 'invalid') {
    entry.autoPaused = false
    entry.autoPauseReason = ''
  }
}

function writePoolAtomic(pool) {
  const file = getArkKeysFile()
  fs.mkdirSync(path.dirname(file), { recursive: true })
  const text = JSON.stringify(pool, null, 2)
  const tmpFile = `${file}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 6)}.tmp`
  fs.writeFileSync(tmpFile, text, { encoding: 'utf8', mode: 0o600 })
  try {
    fs.chmodSync(tmpFile, 0o600)
  } catch {}
  try {
    fs.renameSync(tmpFile, file)
  } catch {
    fs.writeFileSync(file, text, { encoding: 'utf8', mode: 0o600 })
    try { fs.rmSync(tmpFile, { force: true }) } catch {}
  }
  try {
    fs.chmodSync(file, 0o600)
  } catch {}
}

function bootstrapFromEnv() {
  loadLocalEnv(true)
  const modelIds = getConfiguredModelIds()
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
    }, idx, modelIds)
  ).filter(Boolean)

  const pool = {
    version: 1,
    strategy: 'random',
    rrCursor: 0,
    autoRefreshIntervalSec: DEFAULT_AUTO_REFRESH_INTERVAL_SEC,
    lastQuotaRefreshAt: '',
    keys,
  }
  if (keys.length > 0) {
    try { writePoolAtomic(pool) } catch {}
  }
  return pool
}

export function loadArkKeyPool() {
  const file = getArkKeysFile()
  if (!fs.existsSync(file)) {
    return bootstrapFromEnv()
  }
  try {
    const modelIds = getConfiguredModelIds()
    const raw = JSON.parse(fs.readFileSync(file, 'utf8'))
    const strategy = VALID_STRATEGIES.includes(raw?.strategy) ? raw.strategy : 'random'
    const keys = (Array.isArray(raw?.keys) ? raw.keys : [])
      .map((item, idx) => normalizeEntry(item, idx, modelIds))
      .filter(Boolean)
    return {
      version: 1,
      strategy,
      rrCursor: Number(raw?.rrCursor || 0) || 0,
      autoRefreshIntervalSec: normalizeAutoRefreshInterval(raw?.autoRefreshIntervalSec, DEFAULT_AUTO_REFRESH_INTERVAL_SEC),
      lastQuotaRefreshAt: String(raw?.lastQuotaRefreshAt || ''),
      keys,
    }
  } catch {
    return bootstrapFromEnv()
  }
}

/** 仅刷新已到期的冷却状态；绝不修改手动关闭的 `enabled=false`！ */
function refreshExpiredCooldowns(pool, now = Date.now()) {
  let mutated = false
  for (const k of pool.keys) {
    // 单模型冷却到期自动恢复（除非手动额度/OpenAPI 明确为 0）
    for (const mk of TRACKED_MODEL_KEYS) {
      const mq = k.modelQuotas[mk]
      if (mq.cooldownUntil > 0 && mq.cooldownUntil <= now) {
        mq.cooldownUntil = 0
        const hardZero = (mq.source === 'manual' || mq.source === 'openapi') && mq.remaining !== null && mq.remaining <= 0
        if (!hardZero && (mq.status === 'exhausted' || mq.status === 'rate_limited' || mq.status === 'unavailable')) {
          mq.status = mq.listed === false ? 'unavailable' : (mq.listed === true ? 'available' : 'unknown')
          mq.autoPaused = false
          mq.lastError = ''
        }
        mutated = true
      }
    }
    if (k.cooldownUntil > 0 && k.cooldownUntil <= now) {
      k.cooldownUntil = 0
      if (k.status !== 'healthy' && k.status !== 'invalid') {
        k.status = 'healthy'
        k.autoPaused = false
        k.autoPauseReason = ''
      }
      recomputeKeyAutoPause(k, now)
      mutated = true
    }
  }
  return mutated
}

export function sanitizeKeyEntry(k, now = Date.now()) {
  const cooling = k.cooldownUntil > now
  const remainingSec = cooling ? Math.ceil((k.cooldownUntil - now) / 1000) : 0
  const autoPaused = Boolean(k.enabled && (k.autoPaused || (k.status === 'exhausted' && cooling)))
  const effectiveStatus = !k.enabled
    ? 'disabled'
    : k.status === 'invalid'
      ? 'invalid'
      : autoPaused
        ? 'exhausted'
        : cooling
          ? (k.status || 'error')
          : 'healthy'

  const modelQuotas = {}
  for (const mk of TRACKED_MODEL_KEYS) {
    const mq = k.modelQuotas[mk]
    const mCooling = mq.cooldownUntil > now
    modelQuotas[mk] = {
      modelKey: mk,
      modelId: mq.modelId,
      label: mq.label,
      status: mq.status,
      listed: mq.listed,
      source: mq.source,
      unit: mq.unit,
      total: mq.total,
      used: mq.used,
      remaining: mq.remaining,
      localCalls: mq.localCalls,
      localUsedUnits: mq.localUsedUnits,
      expireTime: mq.expireTime,
      packageCount: mq.packageCount,
      cooldownRemainingSec: mCooling ? Math.ceil((mq.cooldownUntil - now) / 1000) : 0,
      autoPaused: Boolean(mq.autoPaused || (mq.status === 'exhausted' && mCooling)),
      lastError: mq.lastError,
      updatedAt: mq.updatedAt,
    }
  }

  return {
    id: k.id,
    label: k.label,
    maskedKey: maskSecret(k.apiKey),
    hasBillingCreds: Boolean(k.volcAccessKey && k.volcSecretKey),
    maskedAccessKey: k.volcAccessKey ? maskSecret(k.volcAccessKey) : '',
    volcRegion: k.volcRegion || 'cn-beijing',
    enabled: Boolean(k.enabled),
    autoPaused,
    autoPauseReason: autoPaused ? (k.autoPauseReason || '余额或免费额度不足') : '',
    status: effectiveStatus,
    healthyNow: Boolean(k.enabled && !autoPaused && !cooling && effectiveStatus === 'healthy'),
    cooldownUntil: cooling ? k.cooldownUntil : 0,
    cooldownRemainingSec: remainingSec,
    successCount: k.successCount,
    failCount: k.failCount,
    consecutiveFails: k.consecutiveFails,
    lastUsedAt: k.lastUsedAt || '',
    lastError: k.lastError || '',
    lastHttpStatus: k.lastHttpStatus || 0,
    manualLimits: k.manualLimits || {},
    modelQuotas,
    quotaSnapshot: k.quotaSnapshot || normalizeQuotaSnapshot(null),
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
  const autoPausedItems = enabledItems.filter((x) => x.autoPaused)
  const coolingItems = enabledItems.filter((x) => x.cooldownRemainingSec > 0 && !x.autoPaused)
  const exhaustedItems = enabledItems.filter((x) => x.status === 'exhausted')
  const invalidItems = enabledItems.filter((x) => x.status === 'invalid')
  const manualDisabledItems = items.filter((x) => !x.enabled)
  return {
    ok: true,
    strategy: pool.strategy,
    autoRefreshIntervalSec: pool.autoRefreshIntervalSec,
    lastQuotaRefreshAt: pool.lastQuotaRefreshAt || '',
    summary: {
      total: items.length,
      enabled: enabledItems.length,
      manualDisabled: manualDisabledItems.length,
      autoPaused: autoPausedItems.length,
      healthy: healthyItems.length,
      coolingDown: coolingItems.length + autoPausedItems.filter((x) => x.cooldownRemainingSec > 0).length,
      exhausted: exhaustedItems.length,
      invalid: invalidItems.length,
    },
    keys: items,
  }
}

export function addArkKeys(inputs = []) {
  const list = Array.isArray(inputs) ? inputs : [inputs]
  const pool = loadArkKeyPool()
  const modelIds = getConfiguredModelIds()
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
      volcAccessKey: typeof item === 'object' ? (item?.volcAccessKey || '') : '',
      volcSecretKey: typeof item === 'object' ? (item?.volcSecretKey || '') : '',
      volcRegion: typeof item === 'object' ? (item?.volcRegion || 'cn-beijing') : 'cn-beijing',
      manualLimits: typeof item === 'object' ? item?.manualLimits : undefined,
      enabled: typeof item === 'object' && item?.enabled !== undefined ? Boolean(item.enabled) : true,
      status: 'healthy',
    }, pool.keys.length, modelIds)
    pool.keys.push(entry)
    added.push(sanitizeKeyEntry(entry))
  }

  writePoolAtomic(pool)
  return { ok: true, added, skipped, state: getArkPoolPublicState() }
}

export function updateArkKey({
  id,
  label,
  enabled,
  apiKey,
  volcAccessKey,
  volcSecretKey,
  volcRegion,
  clearBillingCreds = false,
  manualLimits,
  resetLocalUsage = false,
} = {}) {
  const pool = loadArkKeyPool()
  const modelIds = getConfiguredModelIds()
  const entry = pool.keys.find((x) => x.id === id)
  if (!entry) throw new Error(`未找到密钥 ID: ${id}`)

  if (label !== undefined && label !== null && String(label).trim()) {
    entry.label = String(label).trim()
  }
  if (typeof enabled === 'boolean') {
    entry.enabled = enabled
  }
  if (apiKey !== undefined && apiKey !== null && String(apiKey).trim()) {
    const nextKey = String(apiKey).trim()
    const dup = pool.keys.find((x) => x.id !== id && x.apiKey === nextKey)
    if (dup) throw new Error(`该 API 密钥已存在于「${dup.label}」中`)
    entry.apiKey = nextKey
    entry.status = 'healthy'
    entry.autoPaused = false
    entry.autoPauseReason = ''
    entry.cooldownUntil = 0
    entry.consecutiveFails = 0
    entry.lastError = ''
  }
  if (clearBillingCreds) {
    entry.volcAccessKey = ''
    entry.volcSecretKey = ''
    if (entry.quotaSnapshot?.source === 'openapi') {
      entry.quotaSnapshot = normalizeQuotaSnapshot(null)
    }
    for (const mk of TRACKED_MODEL_KEYS) {
      if (entry.modelQuotas[mk].source === 'openapi') {
        entry.modelQuotas[mk].source = 'local'
        entry.modelQuotas[mk].packageCount = 0
        entry.modelQuotas[mk].total = null
        entry.modelQuotas[mk].remaining = null
        entry.modelQuotas[mk].expireTime = ''
      }
    }
  } else {
    if (volcAccessKey !== undefined && volcAccessKey !== null && String(volcAccessKey).replace(/\s+/g, '')) {
      entry.volcAccessKey = String(volcAccessKey).replace(/\s+/g, '')
    }
    if (volcSecretKey !== undefined && volcSecretKey !== null && String(volcSecretKey).replace(/\s+/g, '')) {
      entry.volcSecretKey = String(volcSecretKey).replace(/\s+/g, '')
    }
  }
  if (volcRegion !== undefined && volcRegion !== null && String(volcRegion).trim()) {
    entry.volcRegion = String(volcRegion).trim()
  }
  if (resetLocalUsage) {
    for (const mk of TRACKED_MODEL_KEYS) {
      entry.modelQuotas[mk].localCalls = 0
      entry.modelQuotas[mk].localUsedUnits = 0
      if (entry.modelQuotas[mk].source !== 'openapi') {
        entry.modelQuotas[mk].used = 0
      }
    }
  }
  if (manualLimits !== undefined && manualLimits !== null && typeof manualLimits === 'object') {
    const next = { ...(entry.manualLimits || {}) }
    for (const mk of TRACKED_MODEL_KEYS) {
      if (mk in manualLimits) {
        const parsed = normalizeManualLimitItem(manualLimits[mk], mk)
        if (parsed) next[mk] = parsed
        else delete next[mk]
      }
    }
    entry.manualLimits = next
  }

  syncManualLimitsIntoEntry(entry, modelIds)
  recomputeKeyAutoPause(entry)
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

export function setArkAutoRefreshInterval(intervalSec) {
  const next = normalizeAutoRefreshInterval(intervalSec, DEFAULT_AUTO_REFRESH_INTERVAL_SEC)
  const pool = loadArkKeyPool()
  pool.autoRefreshIntervalSec = next
  writePoolAtomic(pool)
  return { ok: true, autoRefreshIntervalSec: next, state: getArkPoolPublicState() }
}

export function resetArkKeyCooldown({ id = '', all = false } = {}) {
  const pool = loadArkKeyPool()
  let count = 0
  for (const k of pool.keys) {
    if (all || (id && k.id === id)) {
      // 注意：重置冷却绝不修改用户手动关闭的 enabled=false！
      k.status = 'healthy'
      k.autoPaused = false
      k.autoPauseReason = ''
      k.cooldownUntil = 0
      k.consecutiveFails = 0
      k.lastError = ''
      for (const mk of TRACKED_MODEL_KEYS) {
        const mq = k.modelQuotas[mk]
        mq.cooldownUntil = 0
        mq.autoPaused = false
        mq.lastError = ''
        if (mq.status === 'exhausted' || mq.status === 'rate_limited' || mq.status === 'unavailable') {
          mq.status = mq.listed === true ? 'available' : 'unknown'
        }
      }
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

  // 0. 内容安全审核 / 敏感词 / 版权拒答：非密钥故障，绝不冷却或熔断密钥！
  if (
    (status === 400 || status === 403 || status === 422) &&
    /sensitive|content.?filter|moderation|policy.?violat|copyright|risk.?control|unsafe|安全审核|敏感内容|内容违规|版权|违禁|不符合.*规范/.test(combined)
  ) {
    return {
      category: 'client_error',
      accountWide: false,
      failover: false,
      cooldownMs: 0,
      summary: '内容审核或版权拒答（非密钥故障）',
    }
  }

  // 1. 余额不足 / 欠费 / 免费额度或配额用完
  if (
    status === 402 ||
    /overdue|insufficient.?balance|quota.?exceeded|set.?limit.?exceeded|balance.?not.?enough|arrears|free.?tier|safe.?experience|credit|余额不足|欠费|额度不足|额度已用完|配额|超出限额|扣费失败/.test(combined)
  ) {
    const accountWide = status === 402 || /overdue|insufficient.?balance|balance.?not.?enough|arrears|余额不足|欠费|扣费失败/.test(combined)
    return {
      category: 'exhausted',
      accountWide,
      failover: true,
      cooldownMs: COOLDOWN_MS.exhausted,
      summary: accountWide ? '账户余额不足或欠费' : '该模型免费额度/配额已用完',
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
      accountWide: true,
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
      accountWide: false,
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
      accountWide: false,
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
      accountWide: false,
      failover: true,
      cooldownMs: COOLDOWN_MS.transient,
      summary: status >= 500 ? `服务端异常 HTTP ${status}` : '网络超时或抖动',
    }
  }

  // 6. 普通 400 参数错误：非密钥故障，不误熔断密钥
  return {
    category: 'client_error',
    accountWide: false,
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

function remainingScore(key, modelKey) {
  const mq = modelKey ? key.modelQuotas?.[modelKey] : null
  if (mq && mq.remaining !== null && Number.isFinite(mq.remaining)) {
    return mq.remaining
  }
  const bal = key.quotaSnapshot?.availableBalance
  if (bal !== null && bal !== undefined && Number.isFinite(bal)) {
    return bal
  }
  return null
}

function orderCandidates(keys, strategy, rrCursor = 0, modelKey = '') {
  const list = [...keys]
  if (list.length <= 1) return list
  if (strategy === 'round-robin') {
    const start = ((Number(rrCursor) || 0) % list.length + list.length) % list.length
    return [...list.slice(start), ...list.slice(0, start)]
  }
  if (strategy === 'least-used') {
    shuffleInPlace(list)
    return list.sort((a, b) => {
      const sa = remainingScore(a, modelKey)
      const sb = remainingScore(b, modelKey)
      // 当两把 Key 都有已知剩余额度时，优先用剩余额度更充裕且调用次数更少的 Key
      if (sa !== null && sb !== null && sa !== sb && (sa <= 0 || sb <= 0)) {
        return sb - sa
      }
      const ua = modelKey ? (a.modelQuotas?.[modelKey]?.localCalls ?? a.successCount) : a.successCount
      const ub = modelKey ? (b.modelQuotas?.[modelKey]?.localCalls ?? b.successCount) : b.successCount
      return (ua - ub) || (a.successCount - b.successCount) || (a.consecutiveFails - b.consecutiveFails)
    })
  }
  // default: 'random'
  return shuffleInPlace(list)
}

/**
 * 构建按目标模型 (`audio` / `image`) 感知的故障转移候选密钥序列：
 *   - 永远排除手动停用 (`enabled === false`) 与已失效 (`invalid`) 的密钥
 *   - Tier 1: 已启用、未全局自动暂停、未冷却，且目标模型未无额度/未停用
 *   - Tier 2: 短暂限流/网络抖动冷却中的密钥（仅 Tier 1 全部失败时兜底）
 *   - Tier 3: 仅当没有任何 Tier 1/2 时，对未明确 OpenAPI 欠费 / 手动归零的 `exhausted` 密钥最后兜底尝试
 */
export function selectCandidateKeys(pool, { modelKey = '', now = Date.now() } = {}) {
  const mk = TRACKED_MODEL_KEYS.includes(modelKey) ? modelKey : ''
  const enabled = pool.keys.filter((k) => k.enabled && k.apiKey)
  if (!enabled.length) return []

  const tier1 = []
  const tier2 = []
  const tier3 = []
  for (const k of enabled) {
    if (k.status === 'invalid') continue
    const globalCooling = k.cooldownUntil > now
    const mq = mk ? k.modelQuotas?.[mk] : null
    const modelCooling = mq ? mq.cooldownUntil > now : false
    const modelExhausted = Boolean(mq && mq.status === 'exhausted' && (mq.autoPaused || modelCooling))
    const modelUnavailable = Boolean(mq && (mq.status === 'unavailable' && modelCooling))
    const modelRateLimited = Boolean(mq && mq.status === 'rate_limited' && modelCooling)

    const hardManualZero = Boolean(mq && mq.source === 'manual' && mq.remaining !== null && mq.remaining <= 0)
    const hardOpenApiZero = Boolean(
      k.quotaSnapshot?.source === 'openapi' &&
      k.autoPaused &&
      k.status === 'exhausted'
    )

    if (!k.autoPaused && !globalCooling && !modelExhausted && !modelUnavailable && !modelRateLimited && !hardManualZero) {
      tier1.push(k)
    } else if (
      !k.autoPaused &&
      !modelExhausted &&
      !hardManualZero &&
      (k.status === 'rate_limited' || k.status === 'error' || modelRateLimited)
    ) {
      tier2.push(k)
    } else if (!hardManualZero && !hardOpenApiZero && (k.status === 'exhausted' || k.status === 'model_unavailable' || modelExhausted || modelUnavailable)) {
      tier3.push(k)
    }
  }

  const ordered1 = orderCandidates(tier1, pool.strategy, pool.rrCursor, mk)
  const ordered2 = tier2.sort((a, b) => a.cooldownUntil - b.cooldownUntil)
  const ordered3 = tier3.sort((a, b) => a.cooldownUntil - b.cooldownUntil)

  if (ordered1.length || ordered2.length) {
    return [...ordered1, ...ordered2]
  }
  return ordered3
}

/**
 * 核心按模型智能调度执行器：
 * 自动按策略挑选目标模型有额度的可用密钥执行 taskFn(apiKey, keyMeta)；
 * 成功后自动累计本地用量并扣减手动初始额度（归零时自动临时暂停，绝不改动手动 enabled 开关）；
 * 遇到余额耗尽/配额不足/429限流/鉴权失败/未开通模型等故障自动按模型或全局临时暂停并秒切下一把可用 Key。
 */
export async function executeWithArkKeyPool(taskFn, { modelKey = '', modelId = '', extractUsage = null } = {}) {
  const mk = TRACKED_MODEL_KEYS.includes(modelKey) ? modelKey : ''
  const pool = loadArkKeyPool()
  const modelIds = getConfiguredModelIds()
  refreshExpiredCooldowns(pool)

  const enabledKeys = pool.keys.filter((k) => k.enabled && k.apiKey)
  if (!enabledKeys.length) {
    throw new Error('未配置任何已启用的火山方舟 API 密钥（请在「方舟密钥池」添加或开启密钥；手动关闭的密钥不会自动启用）')
  }

  const candidates = selectCandidateKeys(pool, { modelKey: mk })
  if (!candidates.length) {
    const label = mk ? defaultModelLabel(mk) : '火山方舟'
    throw new Error(`${label}当前没有可用额度的密钥（已启用 ${enabledKeys.length} 把，均已因无额度/失效临时暂停，等待定时刷新恢复或请充值/重置）`)
  }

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
      const latest = loadArkKeyPool()
      const target = latest.keys.find((x) => x.id === candidate.id)
      if (target) {
        target.status = 'healthy'
        target.autoPaused = false
        target.autoPauseReason = ''
        target.cooldownUntil = 0
        target.consecutiveFails = 0
        target.successCount = (target.successCount || 0) + 1
        target.lastUsedAt = nowIso()
        target.lastError = ''
        target.lastHttpStatus = 200
        if (mk && target.modelQuotas?.[mk]) {
          const mq = target.modelQuotas[mk]
          mq.modelId = modelId || modelIds[mk]
          mq.localCalls = (mq.localCalls || 0) + 1
          const deltaUnits = typeof extractUsage === 'function'
            ? Math.max(0, Number(extractUsage(result) || 0) || 0)
            : (mk === 'image' ? 1 : 0)
          mq.localUsedUnits = roundNum((mq.localUsedUnits || 0) + deltaUnits, 2)
          mq.cooldownUntil = 0
          mq.autoPaused = false
          mq.status = 'available'
          mq.lastError = ''
          mq.updatedAt = nowIso()
        }
        syncManualLimitsIntoEntry(target, modelIds)
        recomputeKeyAutoPause(target)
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
        let cdMs = cls.cooldownMs
        if (cls.category === 'rate_limited') {
          cdMs = Math.min(180000, COOLDOWN_MS.rate_limited_base * Math.min(3, target.consecutiveFails))
        }
        const until = Date.now() + cdMs

        if (mk && target.modelQuotas?.[mk] && !cls.accountWide) {
          // 仅暂停/冷却当前模型，不影响同一把 Key 下其他还有额度的模型！
          const mq = target.modelQuotas[mk]
          mq.modelId = modelId || modelIds[mk]
          mq.cooldownUntil = until
          mq.lastError = `[${cls.summary}] ${errorMessage}`.slice(0, 180)
          mq.updatedAt = nowIso()
          if (cls.category === 'exhausted') {
            mq.status = 'exhausted'
            mq.autoPaused = true
          } else if (cls.category === 'model_unavailable') {
            mq.status = 'unavailable'
            mq.autoPaused = false
          } else if (cls.category === 'rate_limited') {
            mq.status = 'rate_limited'
          }
          // 若未区分多模型或所有关注模型均已耗尽，recomputeKeyAutoPause 会自动置顶全局 autoPaused
          if (cls.category === 'rate_limited' || cls.category === 'error') {
            target.status = cls.category
            target.cooldownUntil = until
          }
          recomputeKeyAutoPause(target)
        } else {
          target.status = cls.category
          target.cooldownUntil = until
          if (cls.category === 'exhausted') {
            target.autoPaused = true
            target.autoPauseReason = `${cls.summary}（自动临时暂停，待刷新恢复）`
            for (const keyName of ['audio', 'image']) {
              target.modelQuotas[keyName].status = 'exhausted'
              target.modelQuotas[keyName].autoPaused = true
              target.modelQuotas[keyName].cooldownUntil = until
              target.modelQuotas[keyName].updatedAt = nowIso()
            }
          }
        }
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
    }
  }

  const detail = failoverHistory
    .map((f) => `${f.label}(${f.maskedKey}): ${f.summary}${f.httpStatus ? ` [HTTP ${f.httpStatus}]` : ''}`)
    .join(' ; ')
  throw new Error(`火山方舟密钥池中全部 ${failoverHistory.length} 把可用密钥均调用失败：${detail}`)
}

// ==================== 火山引擎 OpenAPI V4 (HMAC-SHA256) 零依赖签名与查额 ====================

function sha256Hex(data) {
  return crypto.createHash('sha256').update(data, 'utf8').digest('hex')
}

function hmacSha256(key, data) {
  return crypto.createHmac('sha256', key).update(data, 'utf8').digest()
}

function rfc3986Encode(str) {
  return encodeURIComponent(String(str)).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`)
}

/**
 * 火山引擎 OpenAPI Signature V4 (HMAC-SHA256)，严格对齐官方 `volcengine/volc-openapi-demos`：
 * `kDate = hmac(secretKey, shortDate)`（无 AWS4/volc 前缀）。
 */
export function signVolcengineRequest({
  method = 'GET',
  host = 'open.volcengineapi.com',
  pathname = '/',
  query = {},
  headers = {},
  body = '',
  accessKeyId,
  secretKey,
  region = 'cn-beijing',
  service = 'billing',
  now = new Date(),
}) {
  const upperMethod = String(method || 'GET').toUpperCase()
  const xDate = now.toISOString().replace(/[:-]|\.\d{3}/g, '')
  const shortDate = xDate.slice(0, 8)
  const payload = typeof body === 'string' ? body : JSON.stringify(body ?? '')
  const contentSha256 = sha256Hex(payload)

  const normHeaders = {}
  for (const [k, v] of Object.entries(headers || {})) {
    if (v === undefined || v === null) continue
    normHeaders[k.toLowerCase()] = String(v).trim().replace(/\s+/g, ' ')
  }
  normHeaders.host = host
  normHeaders['x-date'] = xDate
  normHeaders['x-content-sha256'] = contentSha256

  const signedHeaderKeys = Object.keys(normHeaders).sort()
  const canonicalHeaders = signedHeaderKeys.map((k) => `${k}:${normHeaders[k]}\n`).join('')
  const signedHeaders = signedHeaderKeys.join(';')

  const canonicalQuery = Object.keys(query || {})
    .filter((k) => query[k] !== undefined && query[k] !== null)
    .sort()
    .map((k) => `${rfc3986Encode(k)}=${rfc3986Encode(query[k])}`)
    .join('&')

  const canonicalRequest = [
    upperMethod,
    pathname || '/',
    canonicalQuery,
    canonicalHeaders,
    signedHeaders,
    contentSha256,
  ].join('\n')

  const algorithm = 'HMAC-SHA256'
  const credentialScope = `${shortDate}/${region}/${service}/request`
  const stringToSign = [
    algorithm,
    xDate,
    credentialScope,
    sha256Hex(canonicalRequest),
  ].join('\n')

  const kDate = hmacSha256(Buffer.from(String(secretKey), 'utf8'), shortDate)
  const kRegion = hmacSha256(kDate, region)
  const kService = hmacSha256(kRegion, service)
  const kSigning = hmacSha256(kService, 'request')
  const signature = hmacSha256(kSigning, stringToSign).toString('hex')

  const authorization = `${algorithm} Credential=${accessKeyId}/${credentialScope}, SignedHeaders=${signedHeaders}, Signature=${signature}`

  return {
    url: `https://${host}${pathname || '/'}${canonicalQuery ? `?${canonicalQuery}` : ''}`,
    headers: {
      ...headers,
      Host: host,
      'X-Date': xDate,
      'X-Content-Sha256': contentSha256,
      Authorization: authorization,
    },
    canonicalRequest,
    stringToSign,
    signature,
    xDate,
  }
}

async function callVolcengineOpenApi({
  accessKeyId,
  secretKey,
  host = 'open.volcengineapi.com',
  service = 'billing',
  region = 'cn-beijing',
  action,
  version = '2022-01-01',
  method = 'GET',
  bodyObj = null,
  timeoutMs = 10000,
}) {
  const upperMethod = String(method || 'GET').toUpperCase()
  const body = upperMethod === 'POST' ? JSON.stringify(bodyObj || {}) : ''
  const baseHeaders = upperMethod === 'POST' ? { 'Content-Type': 'application/json; charset=UTF-8' } : {}
  const signed = signVolcengineRequest({
    method: upperMethod,
    host,
    pathname: '/',
    query: { Action: action, Version: version },
    headers: baseHeaders,
    body,
    accessKeyId,
    secretKey,
    region,
    service,
  })
  const ctrl = new AbortController()
  const timer = setTimeout(() => ctrl.abort(), timeoutMs)
  try {
    const resp = await fetch(signed.url, {
      method: upperMethod,
      headers: signed.headers,
      ...(upperMethod === 'POST' ? { body } : {}),
      signal: ctrl.signal,
    })
    const text = await resp.text()
    let data = null
    try { data = JSON.parse(text) } catch {}
    const apiErr = data?.ResponseMetadata?.Error
    if (!resp.ok || apiErr) {
      const code = apiErr?.Code || `HTTP_${resp.status}`
      const msg = apiErr?.Message || text.slice(0, 200)
      throw new Error(`${service}:${action} 失败 [${code}]: ${msg}`)
    }
    return data?.Result || {}
  } finally {
    clearTimeout(timer)
  }
}

/** 去除方舟模型 ID 末尾的日期版本号（如 `-261128`）并统一分隔符，便于匹配基础模型名。 */
function normalizeBaseModelName(raw = '') {
  return String(raw || '')
    .trim()
    .toLowerCase()
    .replace(/[-_]\d{6,8}$/, '')
    .replace(/[._]/g, '-')
}

/** 提取模型名中的主次版本号（如 `doubao-seed-audio-1-5` -> `1.5`，`Doubao-SeedAudio-1.5` -> `1.5`）。 */
function extractModelVersionTag(raw = '') {
  const s = String(raw || '').toLowerCase().replace(/[-_]\d{6,8}$/, '')
  const m = s.match(/(?:^|[^0-9])(\d+)[._-](\d+)(?:[^0-9]|$)/)
  return m ? `${m[1]}.${m[2]}` : ''
}

/** 将火山引擎资源包归类到本网关关注的模型（`tts` / `audio` / `image` / `ark` / `other`）。 */
export function classifyResourcePackageModel(pkg = {}) {
  const hay = [
    pkg.FoundationModelName,
    pkg.DisplayName,
    pkg.ResourceName,
    pkg.ResourceType,
    pkg.ResourceID,
    pkg.ConfigurationCode,
    pkg.ConfigurationName,
    pkg.Product,
    pkg.ProductName,
    pkg.Spec,
    pkg.SpecName,
    pkg.InstanceName,
    pkg.ModelName,
    pkg.Description,
    pkg.product,
    pkg.spec,
  ].filter(Boolean).join(' ')
  if (/seed[-_]?tts|seedtts\d*|megatts|\btts\b|语音合成|字数包|speech_saas|volc\.service_type\.10029|text[-_]?to[-_]?speech/i.test(hay)) return 'tts'
  if (/seed[-_]?audio|audio|音频|音效|bgm|music/i.test(hay)) return 'audio'
  if (/seedream|image|生图|文生图|图生图|视觉生成|画图|t2i|i2i/i.test(hay)) return 'image'
  if (/ark|方舟|doubao|豆包|大模型|推理|token/i.test(hay)) return 'ark'
  return 'other'
}

/**
 * 将 `ark:ListModelActivations` 单条模型记录精确匹配到当前配置的 `audio` / `image` 模型；
 * 未精确命中的同系列旧版模型（如 `seedream-4-5` vs 配置的 `seedream-5-5`）归为 `other`，避免串算免费额度。
 */
function resolveExactTrackedModelKey(item = {}, modelIds = getConfiguredModelIds()) {
  const names = [
    item.FoundationModelName,
    item.ModelName,
    item.DisplayName,
    item.ResourceID,
    item.ResourceName,
    item.Name,
  ].map(normalizeBaseModelName).filter(Boolean)
  const audioBase = normalizeBaseModelName(modelIds?.audio)
  const imageBase = normalizeBaseModelName(modelIds?.image)
  if (audioBase && names.some((n) => n === audioBase)) return 'audio'
  if (imageBase && names.some((n) => n === imageBase)) return 'image'
  return 'other'
}

/** 判断账单资源包是否精确归属于当前配置的 `audio` / `image` 模型（校验版本号防止 4.5 包混入 5.5）。 */
function matchesConfiguredBillingPackage(pkg, mk, targetModelId) {
  if (!pkg || pkg.matchedModel !== mk) return false
  const targetVer = extractModelVersionTag(targetModelId)
  const pkgVer = extractModelVersionTag(`${pkg.configCode || ''} ${pkg.spec || ''} ${pkg.product || ''}`)
  if (targetVer && pkgVer && targetVer !== pkgVer) return false
  return true
}

function normalizeVolcUnit(rawUnit = '') {
  const s = String(rawUnit || '').trim()
  if (/^(ms|msec|毫秒)$/i.test(s)) return 'ms'
  if (/并发|qps|concurrency/i.test(s)) return 'qps'
  if (/万\s*(?:字数?|字符)|wchar/i.test(s)) return 'wchar'
  if (/字数?|字符|text_words?|chars?/i.test(s)) return 'char'
  if (/百万\s*tokens?|mtoken/i.test(s)) return 'mtoken'
  if (/千\s*tokens?|ktoken/i.test(s)) return 'ktoken'
  if (/tokens?/i.test(s)) return 'token'
  if (/秒|sec/i.test(s)) return 'sec'
  if (/分|min/i.test(s)) return 'min'
  if (/张|次|个|count|image|req/i.test(s)) return 'count'
  if (/元|cny|rmb/i.test(s)) return 'cny'
  return s || 'count'
}

function speechResourceShortLabel(resourceId = '') {
  const id = String(resourceId || '').trim().toLowerCase()
  if (id === 'volc.seedtts3.default' || id.includes('seedtts3') || id.includes('3.0') || id.includes('3-0')) return 'TTS 3.0'
  if (id === 'volc.seedtts.default' || id === 'volc.seedtts2.default' || id.includes('seedtts2') || id.includes('2.0') || id.includes('2-0')) return 'TTS 2.0'
  if (id === 'volc.service_type.10029' || id === 'volc.seedtts1.default' || id.includes('1.0') || id.includes('1-0')) return 'TTS 1.0'
  return resourceId || 'TTS'
}

function parseLeadingAmount(raw) {
  if (typeof raw === 'number' && Number.isFinite(raw)) return raw
  const m = String(raw ?? '').replace(/,/g, '').match(/-?\d+(?:\.\d+)?/)
  return m ? Number(m[0]) : null
}

/**
 * 解析豆包语音管控面 `speech_saas_prod:ResourcePacksStatus`（`Version=2025-05-20`）返回的 TTS 资源包列表：
 *   - 兼容 `Harvest` 数值结构体与 `"20,000 字数"` / `"5,982 字数"` 文本字段；
 *   - 自动过滤纯并发 (`qps`) / 音色槽位 (`access` 无字数/时长) 包，防止与字数包混淆；
 *   - 自动将 `万字` 换算为 `char`、`ms` 换算为 `min`，便于多包统一累加。
 */
export function parseSpeechResourcePacks(result = {}) {
  const packs = Array.isArray(result?.Packs) ? result.Packs : []
  const out = []

  for (let i = 0; i < packs.length; i++) {
    const p = packs[i]
    if (!p || typeof p !== 'object') continue
    const state = String(p.State || 'active').trim()
    if (/expired|terminated|invalid|canceled|cancelled|失效|过期|退订/i.test(state)) continue

    const harvest = p.Harvest && typeof p.Harvest === 'object' ? p.Harvest : null
    const rawUnitHint = String(
      harvest?.Unit || harvest?.CropType || p.RawType || p.Type || p.PurchasedAmount || ''
    ).trim()
    const unitNorm = normalizeVolcUnit(rawUnitHint)
    // 跳过纯并发/音色开通类资源包，仅统计字数/字符/Token/时长/次数额度包
    if (unitNorm === 'qps' || /音色|timbre|tone|speaker|clone|复刻/i.test(rawUnitHint)) continue
    if (!['char', 'wchar', 'token', 'ktoken', 'mtoken', 'ms', 'sec', 'min', 'count'].includes(unitNorm)) continue

    const rawTotal = toFiniteNumber(harvest?.PurchasedAmount, parseLeadingAmount(p.PurchasedAmount))
    const rawUsed = toFiniteNumber(harvest?.CurrentUsage, parseLeadingAmount(p.CurrentUsage))
    if (rawTotal === null || rawTotal <= 0) continue

    const safeUsed = Math.max(0, rawUsed ?? 0)
    const rawRemaining = Math.max(0, rawTotal - safeUsed)
    let unit = unitNorm
    let factor = 1
    let precision = 2
    if (unitNorm === 'wchar') {
      unit = 'char'
      factor = 10000
      precision = 0
    } else if (unitNorm === 'char') {
      precision = 0
    } else if (unitNorm === 'ms') {
      unit = 'min'
      factor = 1 / 60000
      precision = 4
    }

    const resId = String(harvest?.ResourceID || p.ResourceID || '').trim()
    const verLabel = speechResourceShortLabel(resId)
    const code = String(p.ConfigurationCode || p.Code || '').trim()
    const isFree = /free|trial|免费|体验/i.test(`${code} ${p.Type || ''} ${p.Alias || ''}`)
    const expRaw = String(p.Expires || '').trim()
    const expireTime = expRaw && expRaw !== '-' && expRaw !== '无' ? expRaw : ''
    const displaySpec = String(
      p.Alias || p.ResourceDisplay || `${verLabel} ${isFree ? '免费' : ''}${p.Type || '字数包'}`
    ).trim()

    out.push({
      id: String(p.InstanceNumber || code || `speech:${resId}:${i}`),
      product: '豆包语音 TTS',
      spec: displaySpec,
      configCode: code,
      resourceId: resId,
      total: roundNum(rawTotal * factor, precision),
      used: roundNum(safeUsed * factor, precision),
      remaining: roundNum(rawRemaining * factor, precision),
      rawTotal: roundNum(rawTotal * factor, precision),
      rawRemaining: roundNum(rawRemaining * factor, precision),
      rawUnit: unit,
      unit,
      expireTime,
      status: state === 'active' ? 'Effective' : state,
      matchedModel: 'tts',
    })
  }

  // 若 Packs 为空但 TotalHarvests 返回了聚合统计，则兜底解析 TotalHarvests
  if (!out.length && Array.isArray(result?.TotalHarvests)) {
    for (let i = 0; i < result.TotalHarvests.length; i++) {
      const h = result.TotalHarvests[i]
      if (!h || typeof h !== 'object') continue
      const unitNorm = normalizeVolcUnit(String(h.Unit || h.CropType || ''))
      if (!['char', 'wchar', 'token', 'ms', 'sec', 'min', 'count'].includes(unitNorm)) continue
      const rawTotal = toFiniteNumber(h.PurchasedAmount, null)
      const rawUsed = Math.max(0, toFiniteNumber(h.CurrentUsage, 0) || 0)
      if (rawTotal === null || rawTotal <= 0) continue
      const factor = unitNorm === 'wchar' ? 10000 : unitNorm === 'ms' ? 1 / 60000 : 1
      const unit = unitNorm === 'wchar' ? 'char' : unitNorm === 'ms' ? 'min' : unitNorm
      const resId = String(h.ResourceID || '').trim()
      out.push({
        id: `speech:harvest:${resId}:${i}`,
        product: '豆包语音 TTS',
        spec: `${speechResourceShortLabel(resId)} 汇总额度`,
        configCode: '',
        resourceId: resId,
        total: roundNum(rawTotal * factor, unit === 'char' ? 0 : 2),
        used: roundNum(rawUsed * factor, unit === 'char' ? 0 : 2),
        remaining: Math.max(0, roundNum((rawTotal - rawUsed) * factor, unit === 'char' ? 0 : 2)),
        rawTotal: roundNum(rawTotal * factor, unit === 'char' ? 0 : 2),
        rawRemaining: Math.max(0, roundNum((rawTotal - rawUsed) * factor, unit === 'char' ? 0 : 2)),
        rawUnit: unit,
        unit,
        expireTime: '',
        status: 'Effective',
        matchedModel: 'tts',
      })
    }
  }

  return out
}

async function fetchSpeechTtsStatus({ accessKeyId, secretKey, region = 'cn-beijing' }) {
  // 豆包语音 OpenAPI (speech_saas_prod, 2025-05-20) 统一接入 open.volcengineapi.com
  // 仅请求 Types: ['prepaid', 'quota']（不含 'access'），避免大量免费音色包挤占分页
  const speechRegion = region || 'cn-beijing'
  const [packsSettled, ...statusSettled] = await Promise.allSettled([
    callVolcengineOpenApi({
      accessKeyId,
      secretKey,
      host: 'open.volcengineapi.com',
      service: 'speech_saas_prod',
      region: speechRegion,
      action: 'ResourcePacksStatus',
      version: '2025-05-20',
      method: 'POST',
      bodyObj: {
        ProjectName: 'default',
        ResourceIDs: SPEECH_TTS_RESOURCE_IDS,
        Types: ['prepaid', 'quota'],
        DisplayRule: 'by_expire',
        PageSize: 100,
        PageNumber: 1,
      },
    }),
    ...['volc.seedtts3.default', 'volc.seedtts.default', 'volc.service_type.10029'].map((rid) =>
      callVolcengineOpenApi({
        accessKeyId,
        secretKey,
        host: 'open.volcengineapi.com',
        service: 'speech_saas_prod',
        region: speechRegion,
        action: 'ServiceStatus',
        version: '2025-05-20',
        method: 'POST',
        bodyObj: { ProjectName: 'default', ResourceID: rid },
      }).then((res) => ({ rid, res }))
    ),
  ])

  const speechErrors = []
  let ok = false
  let packs = []
  if (packsSettled.status === 'fulfilled') {
    ok = true
    packs = parseSpeechResourcePacks(packsSettled.value)
  } else {
    speechErrors.push(String(packsSettled.reason?.message || packsSettled.reason))
  }

  const activeResourceIds = []
  for (const st of statusSettled) {
    if (st.status === 'fulfilled') {
      ok = true
      const { rid, res } = st.value || {}
      if (String(res?.Status || '').toLowerCase() === 'active') {
        activeResourceIds.push(String(res?.ResourceID || rid))
      }
    } else {
      speechErrors.push(String(st.reason?.message || st.reason))
    }
  }

  return {
    ok,
    packs,
    activeResourceIds: [...new Set(activeResourceIds)],
    error: ok ? '' : (speechErrors[0] || ''),
  }
}

/**
 * 推导 `ark:ListModelActivations` 免费额度字段的真实计量单位与换算倍率：
 *   - 实测 `doubao-seed-audio-1-5`：`ChargeItems[].UnitCode = "分钟"`，而 `InitialInferenceFreeUsage` / `FreeResourcePackItems` 原始值为 **毫秒 (`ms`)**，需 `/ 60000` 换算为分钟（与方舟控制台 `50.00 / 60.00 分钟` 一致）；
 *   - 实测 `doubao-seedream-*`：`UnitCode = "张"`，原始值直接为张 (`count`)；
 *   - 实测 LLM / 视频模型：`UnitCode = "千tokens"`，原始值直接为单个 `token`（如 `500000` = 50万 Token）。
 */
function resolveActivationUnitMeta(item = {}, explicitPackUnit = '', fallbackModelKey = 'other') {
  const explicit = String(explicitPackUnit || item.Unit || '').trim()
  if (explicit) {
    const nu = normalizeVolcUnit(explicit)
    if (nu === 'ms') return { unit: 'min', divisor: 60000, rawUnit: 'ms' }
    if (nu === 'ktoken' || nu === 'mtoken') return { unit: nu, divisor: 1, rawUnit: nu }
    return { unit: nu, divisor: 1, rawUnit: nu }
  }
  const chargeUnit = Array.isArray(item.ChargeItems)
    ? String(item.ChargeItems.find((c) => c?.UnitCode || c?.Unit)?.UnitCode || item.ChargeItems[0]?.Unit || '')
    : ''
  if (/分钟|min/i.test(chargeUnit)) return { unit: 'min', divisor: 60000, rawUnit: 'ms' }
  if (/秒|sec/i.test(chargeUnit)) return { unit: 'sec', divisor: 1, rawUnit: 'sec' }
  if (/张|次|个|image|count/i.test(chargeUnit)) return { unit: 'count', divisor: 1, rawUnit: 'count' }
  if (/token/i.test(chargeUnit)) return { unit: 'token', divisor: 1, rawUnit: 'token' }
  if (fallbackModelKey === 'image') return { unit: 'count', divisor: 1, rawUnit: 'count' }
  if (fallbackModelKey === 'audio') return { unit: 'min', divisor: 60000, rawUnit: 'ms' }
  return { unit: 'token', divisor: 1, rawUnit: 'token' }
}

function extractModelPriceHint(item = {}) {
  const list = Array.isArray(item.ChargeItems) ? item.ChargeItems : []
  if (!list.length) return ''
  const preferred =
    list.find((c) => /^(AudioCompletion|ToICompletion|T2ICompletion)$/i.test(String(c?.Type || ''))) ||
    list[0]
  const price = toFiniteNumber(preferred?.Price, null)
  const unitCode = String(preferred?.UnitCode || '').trim()
  if (price === null || !unitCode) return ''
  return `¥${price}/${unitCode}`
}

/**
 * 解析火山方舟管控面 `ark:ListModelActivations`（`WithFreeUsage: true, WithPrice: true`）返回的免费额度包：
 * 同时兼容 `InitialInferenceFreeUsage`（初始免费体验额度）、`FreeResourcePackItems`（免费推理资源包）与 `FreeResourcePack`。
 */
export function parseModelActivationFreePacks(items = [], modelIds = getConfiguredModelIds(), sourceTag = 'ark') {
  if (!Array.isArray(items) || !items.length) return []
  const out = []

  const pushPack = (item, pack, packKind, idx = 0) => {
    if (!pack || typeof pack !== 'object') return
    const rawTotal = toFiniteNumber(
      pack.Total ?? pack.TotalAmount ?? pack.Capacity ?? pack.Quota ?? pack.OriginalAmount ?? pack.Amount,
      null
    )
    const rawConsumed = toFiniteNumber(
      pack.Consumed ?? pack.Used ?? pack.UsedAmount ?? pack.ConsumeAmount ?? pack.ConsumedAmount,
      null
    )
    const rawReclaimed = Math.max(0, toFiniteNumber(pack.Reclaimed, 0) || 0)
    const rawExplicitRem = toFiniteNumber(
      pack.Remaining ?? pack.RemainingAmount ?? pack.AvailableAmount ?? pack.LeftAmount ?? pack.BalanceAmount ?? pack.RemainAmount,
      null
    )
    if (rawTotal === null && rawExplicitRem === null) return
    if (rawTotal !== null && rawTotal <= 0 && (rawExplicitRem === null || rawExplicitRem <= 0)) return

    const rawUsed = rawConsumed !== null
      ? Math.max(0, rawConsumed + rawReclaimed)
      : (rawTotal !== null && rawExplicitRem !== null ? Math.max(0, rawTotal - rawExplicitRem) : 0)
    const rawRemaining = rawExplicitRem !== null
      ? Math.max(0, rawExplicitRem)
      : (rawTotal !== null ? Math.max(0, rawTotal - rawUsed) : null)

    const exactKey = resolveExactTrackedModelKey(item, modelIds)
    const unitMeta = resolveActivationUnitMeta(
      item,
      pack.Unit || pack.MeasureUnit,
      exactKey !== 'other' ? exactKey : classifyResourcePackageModel(item)
    )
    const div = unitMeta.divisor || 1
    const precision = unitMeta.unit === 'min' ? 4 : 2

    const modelDisplay = String(
      item.DisplayName || item.FoundationModelName || item.ModelName || item.ResourceName || item.ResourceID || '方舟模型'
    ).trim()
    const baseName = normalizeBaseModelName(item.FoundationModelName || item.ModelName || item.ResourceID || modelDisplay)
    const packType = String(pack.Type || pack.Name || pack.SpecName || packKind || 'FreeInference').trim()
    const typeLabel =
      packKind === 'initial'
        ? '初始免费额度'
        : packType === 'FreeInference'
          ? '免费体验包'
          : packType
    const pkgId = String(
      pack.PackageId || pack.InstanceId || pack.Id ||
      `${sourceTag}:${baseName}:${packKind}:${packType}:${idx}`
    )

    out.push({
      id: pkgId,
      product: String(item.VendorName ? `火山方舟 · ${item.VendorName}` : '火山方舟免费额度'),
      spec: `${modelDisplay} · ${typeLabel}`,
      modelName: baseName,
      displayName: modelDisplay,
      total: rawTotal !== null ? roundNum(rawTotal / div, precision) : null,
      used: roundNum(rawUsed / div, precision),
      remaining: rawRemaining !== null ? roundNum(rawRemaining / div, precision) : null,
      rawTotal,
      rawRemaining,
      rawUnit: unitMeta.rawUnit,
      unit: unitMeta.unit,
      expireTime: String(pack.ExpiryTime || pack.ExpireTime || pack.ExpiredTime || pack.EndTime || item.ExpiredTime || ''),
      syncTime: String(pack.SyncTime || ''),
      status: String(pack.Status || item.State || item.Status || 'Effective'),
      packKind,
      matchedModel: exactKey,
    })
  }

  for (const item of items) {
    if (!item || typeof item !== 'object') continue
    if (item.InitialInferenceFreeUsage && typeof item.InitialInferenceFreeUsage === 'object') {
      pushPack(item, item.InitialInferenceFreeUsage, 'initial', 0)
    }
    const freeItems = [
      ...(Array.isArray(item.FreeResourcePackItems) ? item.FreeResourcePackItems : []),
      ...(Array.isArray(item.FreeResourcePacks) ? item.FreeResourcePacks : []),
      ...(Array.isArray(item.FreeResourcePack) ? item.FreeResourcePack : (item.FreeResourcePack ? [item.FreeResourcePack] : [])),
      ...(Array.isArray(item.FreeUsage) ? item.FreeUsage : (item.FreeUsage ? [item.FreeUsage] : [])),
    ]
    freeItems.forEach((p, idx) => pushPack(item, p, 'free_pack', idx))
  }
  return out
}

/** 合并来自 Billing 与 Ark 多个官方接口的资源包并去重，避免重复累加。 */
export function dedupeResourcePackages(packages = []) {
  const seenIds = new Set()
  const seenSigs = new Set()
  const out = []
  for (const p of packages) {
    if (!p || typeof p !== 'object') continue
    const id = String(p.id || '').trim()
    const isRealId = id && !/^(ark-model|ark-res|ark|merged|speech):/.test(id)
    if (isRealId && seenIds.has(id)) continue
    const sig = `${p.matchedModel}|${normalizeBaseModelName(p.spec)}|${p.total ?? ''}|${p.remaining ?? ''}|${p.unit}`
    if (seenSigs.has(sig)) continue
    if (isRealId) seenIds.add(id)
    seenSigs.add(sig)
    out.push(p)
  }
  return out
}

/** 解析 `billing:ListResourcePackages` 返回的单条资源包（自动将 `ms` 换算为 `min` 并读取 `ExpiryTime`）。 */
export function parseResourcePackageRow(raw) {
  const rawTotal = toFiniteNumber(
    raw?.Capacity ?? raw?.TotalAmount ?? raw?.OriginalAmount ?? raw?.SpecAmount ?? raw?.Specification ?? raw?.Amount,
    null
  )
  const rawRemaining = toFiniteNumber(
    raw?.AvailableAmount ?? raw?.RemainingAmount ?? raw?.LeftAmount ?? raw?.BalanceAmount ?? raw?.RemainAmount,
    null
  )
  let rawUsed = toFiniteNumber(raw?.UsedAmount ?? raw?.ConsumeAmount ?? raw?.ConsumedAmount, null)
  if (rawUsed === null && rawTotal !== null && rawRemaining !== null) {
    rawUsed = Math.max(0, rawTotal - rawRemaining)
  }
  const finalRawRem = rawRemaining !== null
    ? Math.max(0, rawRemaining)
    : (rawTotal !== null && rawUsed !== null ? Math.max(0, rawTotal - rawUsed) : null)

  const rawUnitNorm = normalizeVolcUnit(raw?.Unit || raw?.SpecificationUnit || raw?.MeasureUnit || raw?.SpecUnit || '')
  const isMs = rawUnitNorm === 'ms'
  const isWchar = rawUnitNorm === 'wchar'
  const unit = isMs ? 'min' : (isWchar ? 'char' : rawUnitNorm)
  const factor = isMs ? (1 / 60000) : (isWchar ? 10000 : 1)
  const precision = isMs ? 4 : (unit === 'char' ? 0 : 2)

  return {
    id: String(raw?.InstanceId || raw?.InstanceNo || raw?.PackageId || ''),
    product: String(raw?.ProductName || raw?.Product || ''),
    spec: String(raw?.ConfigurationName || raw?.SpecName || raw?.Spec || raw?.InstanceName || raw?.ConfigurationCode || ''),
    configCode: String(raw?.ConfigurationCode || ''),
    ownerName: String(raw?.UserName || ''),
    ownerId: String(raw?.OwnerID || ''),
    total: rawTotal !== null ? roundNum(rawTotal * factor, precision) : null,
    used: rawUsed !== null ? roundNum(rawUsed * factor, precision) : null,
    remaining: finalRawRem !== null ? roundNum(finalRawRem * factor, precision) : null,
    rawTotal: rawTotal !== null && isWchar ? roundNum(rawTotal * factor, 0) : rawTotal,
    rawRemaining: finalRawRem !== null && isWchar ? roundNum(finalRawRem * factor, 0) : finalRawRem,
    rawUnit: isWchar ? 'char' : rawUnitNorm,
    unit,
    expireTime: String(raw?.ExpiryTime || raw?.ExpireTime || raw?.ExpiredTime || raw?.EndTime || ''),
    status: String(raw?.Status || raw?.InstanceStatus || 'Effective'),
    matchedModel: classifyResourcePackageModel(raw),
  }
}

/**
 * 对账合并 `ark:ListModelActivations` 与 `billing:ListResourcePackages`：
 *   - 精确识别已配置的 `audio` / `image` 真实开通状态 (`Available` / `Unavailable`)；
 *   - 当 `billing` 中的免费体验包（如 `3590000 ms` `rpi-...`）与 `FreeResourcePackItems` 对应同一包时，
 *     **绝不重复相加**，而是采用 `billing` 的实时 `AvailableAmount` 与 `ExpiryTime`；
 *   - 将 `InitialInferenceFreeUsage`（如 `10000 ms`）与体验包（如 `3590000 ms`）合并为 `60.00 分钟` 总额、`50.00 分钟` 剩余，
 *     与火山方舟控制台右上角「免费额度剩余」完全一致；
 *   - 额外保留其他有效资源包与同系列生图/音频可领免费额度供弹窗参考。
 */
export function reconcileArkModelQuotas({
  activationItems = [],
  billingPackages = [],
  speechPacks = [],
  speechActiveIds = [],
  modelIds = getConfiguredModelIds(),
  hasActivationData = false,
  hasSpeechData = false,
  speechError = '',
} = {}) {
  const parsedActPacks = parseModelActivationFreePacks(activationItems, modelIds, 'ark-model')
  const activeBilling = billingPackages.filter((p) => !/expired|invalid|terminated|失效|过期/i.test(p.status))
  const consumedBillingIds = new Set()
  const models = {}
  const summaryRows = []

  for (const mk of ['audio', 'image']) {
    const targetId = modelIds[mk]
    const targetBase = normalizeBaseModelName(targetId)
    const actItem = activationItems.find((it) => normalizeBaseModelName(it?.FoundationModelName) === targetBase) || null
    const activated = actItem ? String(actItem.State || '') === 'Available' : null
    const isOverdue = Boolean(actItem?.IsOverdue)
    const priceHint = actItem ? extractModelPriceHint(actItem) : ''
    const displayName = String(actItem?.DisplayName || defaultModelLabel(mk))

    const modelActPacks = parsedActPacks.filter((p) => p.matchedModel === mk)
    const modelBillingPkgs = activeBilling.filter((p) => matchesConfiguredBillingPackage(p, mk, targetId))

    const matchedBillingIndices = new Set()
    const reconciledPacks = []
    let syncTime = ''

    // 1) 先处理 ark:ListModelActivations 的初始额度 + 免费资源包，并用 billing 实时余量/到期时间覆盖重复包
    for (const ap of modelActPacks) {
      if (ap.syncTime && ap.syncTime > syncTime) syncTime = ap.syncTime
      if (ap.packKind === 'free_pack') {
        const dupIdx = modelBillingPkgs.findIndex((bp, i) => {
          if (matchedBillingIndices.has(i)) return false
          if (bp.unit !== ap.unit) return false
          if (bp.rawTotal !== null && ap.rawTotal !== null) {
            return Math.abs(bp.rawTotal - ap.rawTotal) <= Math.max(1, ap.rawTotal * 0.001)
          }
          return bp.total !== null && ap.total !== null && Math.abs(bp.total - ap.total) <= 0.02
        })
        if (dupIdx >= 0) {
          const bp = modelBillingPkgs[dupIdx]
          matchedBillingIndices.add(dupIdx)
          if (bp.id) consumedBillingIds.add(bp.id)
          reconciledPacks.push({
            id: bp.id || ap.id,
            product: bp.product || ap.product,
            spec: bp.spec || ap.spec,
            total: bp.total ?? ap.total,
            used: bp.used ?? ap.used,
            remaining: bp.remaining ?? ap.remaining,
            unit: bp.unit || ap.unit,
            expireTime: bp.expireTime || ap.expireTime,
            status: bp.status || ap.status,
            matchedModel: mk,
          })
          continue
        }
      }
      reconciledPacks.push(ap)
    }

    // 2) 追加未重复的独立预付费/赠送资源包
    modelBillingPkgs.forEach((bp, i) => {
      if (matchedBillingIndices.has(i)) return
      if (bp.id) consumedBillingIds.add(bp.id)
      reconciledPacks.push({
        id: bp.id,
        product: bp.product,
        spec: bp.spec,
        total: bp.total,
        used: bp.used,
        remaining: bp.remaining,
        unit: bp.unit,
        expireTime: bp.expireTime,
        status: bp.status,
        matchedModel: mk,
      })
    })

    if (reconciledPacks.length > 0) {
      const primaryUnit = reconciledPacks[0].unit || defaultModelUnit(mk)
      const sameUnit = reconciledPacks.filter((p) => (p.unit || primaryUnit) === primaryUnit)
      const sumTotal = roundNum(sameUnit.reduce((s, p) => s + (p.total ?? 0), 0), 2)
      const sumRem = Math.max(0, roundNum(sameUnit.reduce((s, p) => s + (p.remaining ?? 0), 0), 2))
      const sumUsed = Math.max(0, roundNum(sumTotal - sumRem, 2))
      const earliestExp = sameUnit.map((p) => p.expireTime).filter(Boolean).sort()[0] || ''
      const hasInitial = modelActPacks.some((p) => p.packKind === 'initial')
      const hasFreePack = modelActPacks.some((p) => p.packKind === 'free_pack')
      const mergedLabel =
        hasInitial && hasFreePack
          ? `${displayName} 免费额度（含初始体验）`
          : sameUnit.length === 1
            ? sameUnit[0].spec
            : `${displayName} 合计额度（${sameUnit.length} 项）`

      models[mk] = {
        found: Boolean(actItem || reconciledPacks.length),
        activated,
        isOverdue,
        priceHint,
        syncTime,
        unit: primaryUnit,
        total: sumTotal,
        used: sumUsed,
        remaining: sumRem,
        expireTime: earliestExp,
        packageCount: sameUnit.length,
      }
      summaryRows.push({
        id: `merged:${mk}:${targetBase}`,
        product: '火山方舟',
        spec: mergedLabel,
        total: sumTotal,
        used: sumUsed,
        remaining: sumRem,
        unit: primaryUnit,
        expireTime: earliestExp,
        status: activated === false ? 'Unavailable' : 'Effective',
        matchedModel: mk,
      })
    } else if (hasActivationData && actItem) {
      models[mk] = {
        found: true,
        activated,
        isOverdue,
        priceHint,
        syncTime: '',
        unit: defaultModelUnit(mk),
        total: null,
        used: 0,
        remaining: null,
        expireTime: '',
        packageCount: 0,
      }
    } else {
      models[mk] = {
        found: false,
        activated: null,
        isOverdue: false,
        priceHint: '',
        syncTime: '',
        unit: defaultModelUnit(mk),
        total: null,
        used: 0,
        remaining: null,
        expireTime: '',
        packageCount: 0,
      }
    }
  }

  // 2.5) 对账豆包语音 TTS（speech_saas_prod:ResourcePacksStatus / ServiceStatus + billing 字数包去重合并）
  const activeSpeechPacks = (Array.isArray(speechPacks) ? speechPacks : []).filter(
    (p) => p && !/expired|invalid|terminated|失效|过期/i.test(p.status || '') && (p.total ?? 0) > 0
  )
  const ttsBillingPkgs = activeBilling.filter((p) => p.matchedModel === 'tts' && p.unit !== 'qps' && (p.total ?? 0) > 0)
  const matchedTtsBilling = new Set()
  const reconciledTtsPacks = []

  for (const sp of activeSpeechPacks) {
    const dupIdx = ttsBillingPkgs.findIndex((bp, i) => {
      if (matchedTtsBilling.has(i)) return false
      if (sp.id && bp.id && !/^speech:/.test(sp.id) && sp.id === bp.id) return true
      if (sp.configCode && bp.configCode) {
        return sp.configCode === bp.configCode && bp.unit === sp.unit
      }
      return bp.unit === sp.unit && bp.total !== null && sp.total !== null && Math.abs(bp.total - sp.total) <= Math.max(1, sp.total * 0.001)
    })
    if (dupIdx >= 0) {
      const bp = ttsBillingPkgs[dupIdx]
      matchedTtsBilling.add(dupIdx)
      if (bp.id) consumedBillingIds.add(bp.id)
      reconciledTtsPacks.push({
        ...sp,
        id: bp.id || sp.id,
        expireTime: sp.expireTime || bp.expireTime,
        remaining: sp.remaining ?? bp.remaining,
        total: sp.total ?? bp.total,
        used: sp.used ?? bp.used,
      })
    } else {
      reconciledTtsPacks.push(sp)
    }
  }
  ttsBillingPkgs.forEach((bp, i) => {
    if (matchedTtsBilling.has(i)) return
    if (bp.id) consumedBillingIds.add(bp.id)
    reconciledTtsPacks.push({
      id: bp.id,
      product: bp.product || '豆包语音 TTS',
      spec: bp.spec || 'TTS 资源包',
      total: bp.total,
      used: bp.used,
      remaining: bp.remaining,
      unit: bp.unit || 'char',
      expireTime: bp.expireTime,
      status: bp.status,
      matchedModel: 'tts',
    })
  })

  const activeTtsLabels = (Array.isArray(speechActiveIds) ? speechActiveIds : []).map(speechResourceShortLabel)
  if (reconciledTtsPacks.length > 0) {
    const primaryUnit = reconciledTtsPacks.find((p) => p.unit === 'char')?.unit || reconciledTtsPacks[0].unit || 'char'
    const sameUnit = reconciledTtsPacks.filter((p) => (p.unit || primaryUnit) === primaryUnit)
    const precision = primaryUnit === 'char' ? 0 : 2
    const sumTotal = roundNum(sameUnit.reduce((s, p) => s + (p.total ?? 0), 0), precision)
    const sumRem = Math.max(0, roundNum(sameUnit.reduce((s, p) => s + (p.remaining ?? 0), 0), precision))
    const sumUsed = Math.max(0, roundNum(sumTotal - sumRem, precision))
    const earliestExp = sameUnit.map((p) => p.expireTime).filter(Boolean).sort()[0] || ''
    models.tts = {
      found: true,
      activated: true,
      isOverdue: false,
      priceHint: activeTtsLabels.length ? activeTtsLabels.join(' / ') : '',
      syncTime: '',
      unit: primaryUnit,
      total: sumTotal,
      used: sumUsed,
      remaining: sumRem,
      expireTime: earliestExp,
      packageCount: sameUnit.length,
      errorHint: '',
    }
    for (const tp of reconciledTtsPacks) {
      summaryRows.push({
        id: tp.id || `merged:tts:${tp.spec}`,
        product: tp.product || '豆包语音 TTS',
        spec: tp.spec,
        total: tp.total !== null ? roundNum(tp.total, tp.unit === 'char' ? 0 : 2) : null,
        used: tp.used !== null ? roundNum(tp.used, tp.unit === 'char' ? 0 : 2) : null,
        remaining: tp.remaining !== null ? roundNum(tp.remaining, tp.unit === 'char' ? 0 : 2) : null,
        unit: tp.unit,
        expireTime: tp.expireTime || '',
        status: tp.status || 'Effective',
        matchedModel: 'tts',
      })
    }
  } else if (activeTtsLabels.length > 0) {
    models.tts = {
      found: true,
      activated: true,
      isOverdue: false,
      priceHint: `已开通 ${activeTtsLabels.join(' / ')}（无生效字数包，按量计费）`,
      syncTime: '',
      unit: 'char',
      total: null,
      used: 0,
      remaining: null,
      expireTime: '',
      packageCount: 0,
      errorHint: '',
    }
  } else if (hasSpeechData) {
    models.tts = {
      found: true,
      activated: false,
      isOverdue: false,
      priceHint: '',
      syncTime: '',
      unit: 'char',
      total: null,
      used: 0,
      remaining: null,
      expireTime: '',
      packageCount: 0,
      errorHint: '豆包语音控制台未开通 TTS 1.0/2.0/3.0 或暂无生效字数包（默认方舟配音消耗 Seed-Audio 分钟数）',
    }
  } else {
    models.tts = {
      found: false,
      activated: null,
      isOverdue: false,
      priceHint: '',
      syncTime: '',
      unit: 'char',
      total: null,
      used: 0,
      remaining: null,
      expireTime: '',
      packageCount: 0,
      errorHint: speechError ? `豆包语音 OpenAPI 暂不可用：${speechError.slice(0, 120)}` : '',
    }
  }

  // 3) 追加其他未归入主模型的有效账单资源包
  for (const bp of activeBilling) {
    if (bp.id && consumedBillingIds.has(bp.id)) continue
    summaryRows.push({
      id: bp.id,
      product: bp.product,
      spec: bp.spec,
      total: bp.total !== null ? roundNum(bp.total, 2) : null,
      used: bp.used !== null ? roundNum(bp.used, 2) : null,
      remaining: bp.remaining !== null ? roundNum(bp.remaining, 2) : null,
      unit: bp.unit,
      expireTime: bp.expireTime,
      status: bp.status,
      matchedModel: bp.matchedModel === 'audio' || bp.matchedModel === 'image' || bp.matchedModel === 'tts' ? 'other' : bp.matchedModel,
    })
  }

  // 4) 追加同系列其他音视频/生图模型的免费体验额度参考（如 Seedream 5.0 50张、4.5 200张，不计入主模型余量）
  for (const ap of parsedActPacks) {
    if (ap.matchedModel === 'audio' || ap.matchedModel === 'image') continue
    if (!/seed[-_]?audio|seedream/i.test(ap.modelName || ap.spec)) continue
    if ((ap.remaining ?? 0) <= 0) continue
    summaryRows.push({
      id: ap.id,
      product: ap.product,
      spec: `${ap.displayName}${/unavailable/i.test(ap.status) ? '（未开通可领）' : ''}`,
      total: ap.total !== null ? roundNum(ap.total, 2) : null,
      used: ap.used !== null ? roundNum(ap.used, 2) : null,
      remaining: ap.remaining !== null ? roundNum(ap.remaining, 2) : null,
      unit: ap.unit,
      expireTime: ap.expireTime,
      status: ap.status,
      matchedModel: 'other',
    })
  }

  return {
    models,
    packageSummary: dedupeResourcePackages(summaryRows).slice(0, 30),
  }
}

async function fetchAllBillingResourcePackages({ accessKeyId, secretKey, region = 'cn-beijing' }) {
  const allRows = []
  let nextToken = ''
  for (let page = 0; page < 5; page++) {
    const bodyObj = {
      ResourceType: 'Package',
      MaxResults: '20',
      ...(nextToken ? { NextToken: nextToken } : {}),
    }
    const res = await callVolcengineOpenApi({
      accessKeyId,
      secretKey,
      host: 'open.volcengineapi.com',
      service: 'billing',
      region,
      action: 'ListResourcePackages',
      version: '2022-01-01',
      method: 'POST',
      bodyObj,
    })
    const rows = Array.isArray(res?.List)
      ? res.List
      : (Array.isArray(res?.ResourcePackages) ? res.ResourcePackages : [])
    allRows.push(...rows)
    const nt = String(res?.NextToken || '')
    if (rows.length < 20 || !nt || nt === nextToken) break
    nextToken = nt
  }
  return allRows.map(parseResourcePackageRow)
}

function applyReconciledQuotasToModels(entry, reconciled, modelIds, nowStr) {
  const bal = entry.quotaSnapshot?.availableBalance
  const credit = entry.quotaSnapshot?.creditLimit || 0
  const hasCash = bal !== null && bal + credit > 0 && (entry.quotaSnapshot?.arrearsBalance || 0) <= 0

  for (const mk of TRACKED_MODEL_KEYS) {
    const mq = entry.modelQuotas[mk]
    mq.modelId = modelIds[mk]
    const info = reconciled.models?.[mk]
    if (!info || !info.found) {
      if (mq.source === 'openapi') {
        mq.source = 'local'
        mq.packageCount = 0
        mq.total = null
        mq.remaining = null
        mq.expireTime = ''
        syncManualLimitsIntoEntry(entry, modelIds)
      }
      if (info?.errorHint) {
        mq.lastError = info.errorHint
      }
      continue
    }

    if (typeof info.activated === 'boolean') {
      mq.listed = info.activated
    }
    mq.source = 'openapi'
    mq.updatedAt = nowStr

    if (info.total !== null && info.total > 0) {
      mq.unit = info.unit || defaultModelUnit(mk)
      mq.total = info.total
      mq.used = info.used
      mq.remaining = info.remaining
      mq.packageCount = info.packageCount
      mq.expireTime = info.expireTime || ''

      if (info.activated === false) {
        mq.status = 'unavailable'
        mq.autoPaused = false
        mq.lastError = info.priceHint ? `该账号尚未开通（按量 ${info.priceHint}）` : '该账号尚未开通此模型'
      } else if (info.isOverdue) {
        mq.status = 'exhausted'
        mq.autoPaused = true
        mq.lastError = '模型状态欠费，已临时暂停'
      } else if ((mq.remaining ?? 0) > 0) {
        mq.status = 'available'
        mq.autoPaused = false
        mq.cooldownUntil = 0
        mq.lastError = ''
      } else if (!hasCash) {
        mq.status = 'exhausted'
        mq.autoPaused = true
        mq.lastError = '免费额度与资源包均已耗尽'
      } else {
        // 免费额度已用完，但账户有现金余额可按量抵扣（若开启安心体验模式调用遇 402 仍会自动暂停）
        mq.status = 'available'
        mq.autoPaused = false
        mq.lastError = ''
      }
    } else {
      // 模型无官方免费包/资源包：记录真实开通状态（若用户设了手动额度则保留手动扣减）
      mq.packageCount = 0
      mq.total = null
      mq.remaining = null
      mq.expireTime = ''
      if (info.activated === false) {
        mq.status = 'unavailable'
        mq.autoPaused = false
        mq.lastError = info.errorHint || (info.priceHint ? `该账号尚未开通（无免费体验包，按量 ${info.priceHint}）` : '该账号尚未开通（无免费体验包）')
      } else if (info.isOverdue) {
        mq.status = 'exhausted'
        mq.autoPaused = true
        mq.lastError = '模型状态欠费'
      } else if (info.activated === true) {
        mq.status = 'available'
        mq.autoPaused = false
        mq.lastError = info.priceHint || ''
      }
    }
  }
}

/**
 * 双轨查询并刷新方舟密钥额度与模型可用性：
 *   - 始终先调用零扣费 `GET /api/v3/models` 校验 API Key 有效性与音频/生图模型上架状态；
 *   - 若该 Key 绑定了火山引擎只读 IAM AK/SK，并发调用 `ark:ListModelActivations (WithFreeUsage=true, WithPrice=true)`、`billing:ListResourcePackages (ResourceType="Package", MaxResults="20")` 与 `billing:QueryBalanceAcct` 拉取真实模型开通状态、免费额度余量及可选余额参考；
 *   - **严格遵守**：绝不修改用户的手动开关 `enabled`！
 *     * 传 `id` 时允许查询单把 Key（即使它被手动关闭，也只更新展示数据，绝不自动启用）；
 *     * 传 `all: true` 或定时自动刷新（`onlyEnabled: true`）时自动跳过手动关闭的 `enabled=false` 密钥。
 */
export async function refreshArkKeysQuota({
  id = '',
  all = false,
  onlyEnabled = true,
  baseUrl = '',
  audioModel = '',
  imageModel = '',
  fetchModels = true,
} = {}) {
  const pool = loadArkKeyPool()
  const resolvedBase = (baseUrl || getEnv('ARK_BASE_URL', DEFAULT_ARK_BASE_URL)).replace(/\/+$/, '')
  const modelIds = getConfiguredModelIds(audioModel, imageModel)

  const targets = pool.keys.filter((k) => {
    if (id) return k.id === id
    if (all) return onlyEnabled ? k.enabled : true
    return k.enabled
  })
  const nowStr = nowIso()
  if (!targets.length) {
    pool.lastQuotaRefreshAt = nowStr
    writePoolAtomic(pool)
    return { ok: true, results: [], recoveredCount: 0, autoPausedCount: 0, state: getArkPoolPublicState() }
  }

  let recoveredCount = 0
  let autoPausedCount = 0
  const results = []

  await Promise.all(targets.map(async (k) => {
    const wasAutoPaused = Boolean(k.autoPaused)
    const wasEnabled = Boolean(k.enabled)
    const t0 = Date.now()
    const itemRes = {
      id: k.id,
      label: k.label,
      maskedKey: maskSecret(k.apiKey),
      enabled: wasEnabled,
      ok: true,
      httpStatus: 0,
      latencyMs: 0,
      modelCount: 0,
      audioModelListed: null,
      imageModelListed: null,
      billingSource: 'probe',
      availableBalance: null,
      packageCount: 0,
      recovered: false,
      autoPaused: false,
      error: '',
      billingError: '',
    }

    // 1) 零扣费 /models 测活与模型上架检查
    if (fetchModels) {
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
        itemRes.httpStatus = resp.status
        k.lastHttpStatus = resp.status
        if (resp.ok) {
          const models = Array.isArray(data?.data) ? data.data : []
          const hasAudio = models.some((m) => m?.id === modelIds.audio || String(m?.id || '').includes('seed-audio'))
          const hasImage = models.some((m) => m?.id === modelIds.image || String(m?.id || '').includes('seedream'))
          itemRes.modelCount = models.length
          itemRes.audioModelListed = hasAudio
          itemRes.imageModelListed = hasImage

          k.modelQuotas.audio.listed = hasAudio
          k.modelQuotas.audio.modelId = modelIds.audio
          k.modelQuotas.audio.updatedAt = nowStr
          if (!hasAudio) {
            k.modelQuotas.audio.status = 'unavailable'
          } else if (k.modelQuotas.audio.status === 'unknown' || k.modelQuotas.audio.status === 'unavailable') {
            k.modelQuotas.audio.status = 'available'
          }

          k.modelQuotas.image.listed = hasImage
          k.modelQuotas.image.modelId = modelIds.image
          k.modelQuotas.image.updatedAt = nowStr
          if (!hasImage) {
            k.modelQuotas.image.status = 'unavailable'
          } else if (k.modelQuotas.image.status === 'unknown' || k.modelQuotas.image.status === 'unavailable') {
            k.modelQuotas.image.status = 'available'
          }

          // 冷却已到期或曾标记 invalid/error/rate_limited 时测活 200 自动恢复
          const now = Date.now()
          if (k.status === 'invalid' || k.status === 'error' || k.status === 'rate_limited' || (k.status === 'exhausted' && k.cooldownUntil <= now)) {
            k.status = 'healthy'
            k.cooldownUntil = 0
            k.consecutiveFails = 0
            k.lastError = ''
            k.autoPaused = false
            k.autoPauseReason = ''
          }
          if (k.quotaSnapshot.source === 'none') {
            k.quotaSnapshot.source = 'probe'
          }
          k.quotaSnapshot.lastCheckedAt = nowStr
        } else {
          const errCode = String(data?.error?.code || '')
          const errMsg = String(data?.error?.message || text.slice(0, 180))
          const cls = classifyArkFailure({ httpStatus: resp.status, errorCode: errCode, errorMessage: errMsg })
          itemRes.ok = false
          itemRes.error = errMsg
          k.status = cls.category
          k.lastError = `[测活失败: ${cls.summary}] ${errMsg}`.slice(0, 220)
          if (cls.cooldownMs > 0) k.cooldownUntil = Date.now() + cls.cooldownMs
          if (cls.category === 'exhausted') {
            k.autoPaused = true
            k.autoPauseReason = cls.summary
          }
        }
      } catch (e) {
        const msg = String(e?.message || e)
        itemRes.ok = false
        itemRes.error = msg
        // 仅在原状态健康时写短暂网络错误，不覆盖已有 exhausted 精确状态
        if (k.status === 'healthy') {
          k.status = 'error'
          k.cooldownUntil = Date.now() + COOLDOWN_MS.transient
        }
        k.lastError = `[测活网络异常] ${msg}`.slice(0, 220)
      } finally {
        clearTimeout(timer)
      }
    }

    // 2) 若绑定了火山引擎只读 IAM AK/SK，并发调用官方管控面 OpenAPI：
    //    主查模型真实开通状态与免费体验额度（ark:ListModelActivations + billing:ListResourcePackages），
    //    辅查按量兜底余额参考（billing:QueryBalanceAcct）；单接口无权限时静默降级。
    if (k.volcAccessKey && k.volcSecretKey) {
      const region = k.volcRegion || 'cn-beijing'
      const arkHost = `ark.${region}.volcengineapi.com`
      const errors = []
      let actItems = []
      let billingPkgs = []
      let balRes = null
      let speechRes = { ok: false, packs: [], activeResourceIds: [], error: '' }
      let modelActOk = false
      let pkgOk = false

      const [modelActSettled, pkgSettled, balSettled, speechSettled] = await Promise.allSettled([
        callVolcengineOpenApi({
          accessKeyId: k.volcAccessKey,
          secretKey: k.volcSecretKey,
          host: arkHost,
          service: 'ark',
          region,
          action: 'ListModelActivations',
          version: '2024-01-01',
          method: 'POST',
          bodyObj: {
            PageNumber: 1,
            PageSize: 100,
            WithFreeUsage: true,
            WithPrice: true,
          },
        }),
        fetchAllBillingResourcePackages({
          accessKeyId: k.volcAccessKey,
          secretKey: k.volcSecretKey,
          region,
        }),
        callVolcengineOpenApi({
          accessKeyId: k.volcAccessKey,
          secretKey: k.volcSecretKey,
          host: 'open.volcengineapi.com',
          service: 'billing',
          region,
          action: 'QueryBalanceAcct',
          version: '2022-01-01',
          method: 'GET',
        }),
        fetchSpeechTtsStatus({
          accessKeyId: k.volcAccessKey,
          secretKey: k.volcSecretKey,
          region,
        }),
      ])

      if (modelActSettled.status === 'fulfilled') {
        modelActOk = true
        actItems = Array.isArray(modelActSettled.value?.Items) ? modelActSettled.value.Items : []
      } else {
        errors.push(String(modelActSettled.reason?.message || modelActSettled.reason))
      }

      if (pkgSettled.status === 'fulfilled') {
        pkgOk = true
        billingPkgs = Array.isArray(pkgSettled.value) ? pkgSettled.value : []
      } else {
        errors.push(String(pkgSettled.reason?.message || pkgSettled.reason))
      }

      if (balSettled.status === 'fulfilled') {
        balRes = balSettled.value
      } else {
        errors.push(String(balSettled.reason?.message || balSettled.reason))
      }

      if (speechSettled.status === 'fulfilled' && speechSettled.value) {
        speechRes = speechSettled.value
      } else if (speechSettled.status === 'rejected') {
        speechRes = { ok: false, packs: [], activeResourceIds: [], error: String(speechSettled.reason?.message || speechSettled.reason) }
      }

      const anySuccess = modelActOk || pkgOk || balRes !== null || speechRes.ok
      if (anySuccess) {
        const reconciled = reconcileArkModelQuotas({
          activationItems: actItems,
          billingPackages: billingPkgs,
          speechPacks: speechRes.packs,
          speechActiveIds: speechRes.activeResourceIds,
          modelIds,
          hasActivationData: modelActOk,
          hasSpeechData: speechRes.ok,
          speechError: speechRes.error,
        })
        const prevSnap = k.quotaSnapshot || normalizeQuotaSnapshot(null)
        k.quotaSnapshot = {
          source: 'openapi',
          availableBalance: balRes !== null ? toFiniteNumber(balRes.AvailableBalance, null) : prevSnap.availableBalance,
          cashBalance: balRes !== null ? toFiniteNumber(balRes.CashBalance, null) : prevSnap.cashBalance,
          creditLimit: balRes !== null ? toFiniteNumber(balRes.CreditLimit, 0) : prevSnap.creditLimit,
          arrearsBalance: balRes !== null ? toFiniteNumber(balRes.ArrearsBalance, 0) : prevSnap.arrearsBalance,
          currency: balRes !== null ? String(balRes.Currency || 'CNY') : (prevSnap.currency || 'CNY'),
          packageSummary: reconciled.packageSummary,
          lastCheckedAt: nowStr,
          error: errors.join('；').slice(0, 220),
        }
        itemRes.billingSource = 'openapi'
        itemRes.availableBalance = k.quotaSnapshot.availableBalance
        itemRes.packageCount = reconciled.packageSummary.length
        if (modelActOk || pkgOk || speechRes.ok || speechRes.error) {
          applyReconciledQuotasToModels(k, reconciled, modelIds, nowStr)
        }
        itemRes.audioQuota = {
          status: k.modelQuotas.audio.status,
          remaining: k.modelQuotas.audio.remaining,
          total: k.modelQuotas.audio.total,
          unit: k.modelQuotas.audio.unit,
        }
        itemRes.imageQuota = {
          status: k.modelQuotas.image.status,
          remaining: k.modelQuotas.image.remaining,
          total: k.modelQuotas.image.total,
          unit: k.modelQuotas.image.unit,
        }
        itemRes.ttsQuota = {
          status: k.modelQuotas.tts.status,
          remaining: k.modelQuotas.tts.remaining,
          total: k.modelQuotas.tts.total,
          unit: k.modelQuotas.tts.unit,
        }

        // 若 OpenAPI 明确显示已充值无欠费，或存在剩余 > 0 的有效已开通资源包，提前解除此前 6h 的 exhausted 冷却！
        const hasFunds =
          k.quotaSnapshot.availableBalance !== null &&
          (k.quotaSnapshot.availableBalance + (k.quotaSnapshot.creditLimit ?? 0) > 0) &&
          (k.quotaSnapshot.arrearsBalance ?? 0) <= 0
        const hasActiveFreePack = reconciled.packageSummary.some(
          (p) => (p.remaining ?? 0) > 0 && !/expired|invalid|terminated|unavailable|失效|过期/i.test(p.status)
        )
        if ((hasFunds || hasActiveFreePack) && k.status === 'exhausted') {
          k.status = 'healthy'
          k.cooldownUntil = 0
          k.autoPaused = false
          k.autoPauseReason = ''
          k.consecutiveFails = 0
          k.lastError = ''
          for (const mk of TRACKED_MODEL_KEYS) {
            const mq = k.modelQuotas[mk]
            const modelHasPack = mq.source === 'openapi' && (mq.remaining ?? 0) > 0
            if (mq.status === 'exhausted' && (hasFunds || modelHasPack) && !(mq.source === 'manual' && (mq.remaining ?? 0) <= 0)) {
              mq.status = mq.listed === false ? 'unavailable' : 'available'
              mq.autoPaused = false
              mq.cooldownUntil = 0
              mq.lastError = ''
            }
          }
        }
      } else {
        k.quotaSnapshot.lastCheckedAt = nowStr
        k.quotaSnapshot.error = errors.join('；').slice(0, 220)
        itemRes.billingError = k.quotaSnapshot.error
      }
    }

    syncManualLimitsIntoEntry(k, modelIds)
    recomputeKeyAutoPause(k)
    // 二次保险：确保手动开关绝不被任何自动刷新修改
    k.enabled = wasEnabled

    itemRes.latencyMs = Date.now() - t0
    itemRes.autoPaused = Boolean(k.autoPaused)
    if (wasEnabled && wasAutoPaused && !k.autoPaused && k.status === 'healthy') {
      itemRes.recovered = true
      recoveredCount++
    }
    if (wasEnabled && !wasAutoPaused && k.autoPaused) {
      autoPausedCount++
    }
    results.push(itemRes)
  }))

  pool.lastQuotaRefreshAt = nowStr
  writePoolAtomic(pool)
  return {
    ok: true,
    checkedAt: nowStr,
    recoveredCount,
    autoPausedCount,
    results,
    state: getArkPoolPublicState(),
  }
}

/** 零扣费在线测活（调用 GET /api/v3/models 校验密钥有效性，同时同步模型上架状态）。 */
export async function testArkKeys({ id = '', all = false, baseUrl = '', audioModel = '', imageModel = '' } = {}) {
  const res = await refreshArkKeysQuota({
    id,
    all,
    onlyEnabled: !id,
    baseUrl,
    audioModel,
    imageModel,
    fetchModels: true,
  })
  return res
}

// 独立 CLI（供网关离线时 Rust 后端回退调用及脚本调试）
const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
if (isMain) {
  const cmd = String(process.argv[2] || 'list').toLowerCase()
  const args = {}
  const positionals = []
  for (let i = 3; i < process.argv.length; i++) {
    const a = process.argv[i]
    if (!a.startsWith('--')) {
      positionals.push(a)
      continue
    }
    const k = a.slice(2)
    const next = process.argv[i + 1]
    if (next === undefined || next.startsWith('--')) {
      args[k] = true
    } else {
      args[k] = next
      i++
    }
  }
  const readStdinJson = async () => {
    const chunks = []
    for await (const c of process.stdin) chunks.push(c)
    return JSON.parse(Buffer.concat(chunks).toString('utf8'))
  }
  try {
    let out
    if (cmd === 'list' || cmd === 'status') {
      out = getArkPoolPublicState()
    } else if (cmd === 'add') {
      if (args['stdin-json']) {
        const payload = await readStdinJson()
        out = addArkKeys(Array.isArray(payload) ? payload : (payload.items || [payload]))
      } else {
        out = addArkKeys([{ label: args.label || '', apiKey: args.key || '' }])
      }
    } else if (cmd === 'update') {
      if (args['stdin-json']) {
        const payload = await readStdinJson()
        out = updateArkKey(payload)
      } else {
        const enabled = args.enabled === undefined ? undefined : (args.enabled === 'true' || args.enabled === true || args.enabled === '1')
        out = updateArkKey({ id: args.id, label: args.label, enabled, apiKey: args.key })
      }
    } else if (cmd === 'delete' || cmd === 'remove') {
      out = deleteArkKey(args.id || positionals[0])
    } else if (cmd === 'strategy') {
      out = setArkStrategy(args.value || args.strategy || positionals[0])
    } else if (cmd === 'refresh-config') {
      out = setArkAutoRefreshInterval(args.interval ?? args.seconds ?? positionals[0])
    } else if (cmd === 'reset') {
      out = resetArkKeyCooldown({ id: args.id || '', all: Boolean(args.all || !args.id) })
    } else if (cmd === 'test') {
      out = await testArkKeys({ id: args.id || '', all: Boolean(args.all || !args.id) })
    } else if (cmd === 'quota') {
      out = await refreshArkKeysQuota({ id: args.id || '', all: Boolean(args.all || !args.id), onlyEnabled: !args.id })
    } else {
      throw new Error(`Unknown command: ${cmd}. Expected list|add|update|delete|strategy|refresh-config|reset|test|quota`)
    }
    console.log(JSON.stringify(out, null, 2))
  } catch (e) {
    console.error(JSON.stringify({ ok: false, error: String(e?.message || e) }, null, 2))
    process.exit(1)
  }
}
