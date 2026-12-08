#!/usr/bin/env node
/**
 * 随心百宝 · 豆包隔离浏览器多账号工位池与轮询调度引擎
 *
 * 特性：
 *   - 持久化在 `<DOUBAO_MEDIA_DATA_DIR>/doubao_accounts.json`（权限 0600，原子替换写盘）
 *   - 零迁移升级：首次加载自动以 `id="default"` 引导原有单工位（复用 `doubao-media` WKWebView 分舱、
 *     `chrome-profile` 目录与 `DOUBAO_CDP_PORT` 默认 9226），已登录 Cookie 与历史会话完全保留
 *   - 支持三种调度策略：`round-robin`（顺序轮询，默认）/ `least-used`（最少调用均衡）/ `random`（随机均衡）
 *   - 故障状态管理（仅针对新对话轮询；已绑定会话始终强路由到所属账号，绝不跨号串话）：
 *       * `VERIFICATION_REQUIRED`（人机/安全验证）：标记 `needs_verify` 暂停分配新任务，提示用户手动前台验证（绝不绕过或自动破解）
 *       * `QUOTA_EXHAUSTED`（生图额度用尽）：冷却 6h，新对话自动切下一可用账号
 *       * `LOGIN_REQUIRED`（未登录）：标记 `login_required`，新对话自动切下一已登录账号
 *       * `RATE_LIMITED`（频率限流）：递增冷却 60s~180s，新对话自动切下一可用账号
 *       * `OFFLINE` / `CDP_UNREACHABLE`（工位离线）：冷却 15s，新对话自动切下一在线账号
 *       * `TIMEOUT` / `TOOLBAR_SWITCH_FAILED`：短暂冷却 45s；`GENERATION_FAILED` / `TOAST_ERROR` 偶发 1 次不冷却（新对话仍可换号重试），连续 2 次才冷却 45s
 *       * `TEXT_ONLY_REPLY` / `POLICY_REFUSED` / `NEEDS_CLARIFICATION` / `REF_IMAGE_NOT_RECEIVED` 等非账号故障：不计失败、不冷却
 *       * 提示词拒答/反问/参考图问题：不误伤账号健康度
 */
import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { getDataDir, getEnv, getProfileDir } from './env_loader.mjs'

export const DEFAULT_ACCOUNT_ID = 'default'
export const DEFAULT_EMBEDDED_SESSION_ID = 'doubao-media'
export const DEFAULT_PROFILE_DIR_NAME = 'chrome-profile'
export const DEFAULT_ACCOUNT_REFRESH_INTERVAL_SEC = 600
export const VALID_ACCOUNT_STRATEGIES = ['round-robin', 'least-used', 'random']

export function normalizeAccountRefreshInterval(raw, fallback = DEFAULT_ACCOUNT_REFRESH_INTERVAL_SEC) {
  if (raw === undefined || raw === null || raw === '') return fallback
  const n = Math.floor(Number(raw))
  if (!Number.isFinite(n)) return fallback
  if (n <= 0) return 0
  return Math.max(60, Math.min(86400, n))
}

export function localDateKey(now = Date.now()) {
  const d = new Date(now)
  const y = d.getFullYear()
  const m = String(d.getMonth() + 1).padStart(2, '0')
  const day = String(d.getDate()).padStart(2, '0')
  return `${y}-${m}-${day}`
}

function nextLocalMidnightMs(now = Date.now()) {
  const d = new Date(now)
  d.setHours(24, 0, 5, 0)
  return d.getTime()
}

function normalizeDailyLimit(raw) {
  if (raw === undefined || raw === null || raw === '') return null
  const n = Math.floor(Number(raw))
  if (!Number.isFinite(n) || n <= 0) return null
  return Math.min(100000, n)
}

export const ACCOUNT_COOLDOWN_MS = {
  exhausted: 6 * 60 * 60 * 1000,     // 6h
  rate_limited_base: 60 * 1000,      // 60s（连续失败递增至 180s）
  offline: 15 * 1000,                // 15s
  transient: 45 * 1000,              // 45s
}

function nowIso() {
  return new Date().toISOString()
}

function makeAccountId() {
  return 'acc_' + crypto.randomBytes(4).toString('hex')
}

function getDefaultCdpPort() {
  const n = Number(getEnv('DOUBAO_CDP_PORT', '9226'))
  return Number.isInteger(n) && n >= 1024 && n <= 65535 ? n : 9226
}

function getGatewayPort() {
  const n = Number(getEnv('MEDIA_API_PORT', '27613'))
  return Number.isInteger(n) && n >= 1024 && n <= 65535 ? n : 27613
}

/** 动态获取多账号池持久化文件路径（兼容测试动态切换 DOUBAO_MEDIA_DATA_DIR）。 */
export function getAccountsFilePath() {
  return path.join(getDataDir(), 'doubao_accounts.json')
}

/** 返回指定账号对应的独立外部浏览器 Profile 目录路径。 */
export function getAccountProfileDir(account) {
  if (!account || account.id === DEFAULT_ACCOUNT_ID) {
    return getProfileDir()
  }
  const rel = String(account.profileDirName || `chrome-profiles/${account.id}`).trim()
  return path.isAbsolute(rel) ? rel : path.join(getDataDir(), rel)
}

/** 返回指定账号独立的文件锁路径（不同账号可真正并发执行，互不抢锁）。 */
export function getAccountLockFile(accountId = DEFAULT_ACCOUNT_ID) {
  const id = sanitizeAccountId(accountId)
  if (!id || id === DEFAULT_ACCOUNT_ID) {
    return path.join(getDataDir(), 'doubao-media.lock')
  }
  return path.join(getDataDir(), `doubao-media-${id}.lock`)
}

/** 返回指定账号独立的固定会话记录文件路径（用于 same_chat=true）。 */
export function getAccountSessionFile(accountId = DEFAULT_ACCOUNT_ID) {
  const id = sanitizeAccountId(accountId)
  if (!id || id === DEFAULT_ACCOUNT_ID) {
    return path.join(getDataDir(), 'doubao-silent-session.json')
  }
  return path.join(getDataDir(), `doubao-silent-session-${id}.json`)
}

/** 返回指定账号独立的工作模式标记文件路径。 */
export function getAccountWorkerModeFile(accountId = DEFAULT_ACCOUNT_ID) {
  const id = sanitizeAccountId(accountId)
  if (!id || id === DEFAULT_ACCOUNT_ID) {
    return path.join(getDataDir(), 'silent_worker_mode.txt')
  }
  return path.join(getDataDir(), `silent_worker_mode_${id}.txt`)
}

export function sanitizeAccountId(raw) {
  return String(raw || '')
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]/g, '')
}

function normalizePort(raw, fallback) {
  const n = Number(raw)
  if (Number.isInteger(n) && n >= 1024 && n <= 65535) return n
  return fallback
}

function pickNextFreePort(usedPorts, startFrom = 9226) {
  const gw = getGatewayPort()
  let cand = Math.max(1024, Math.min(65535, Number(startFrom) || 9226))
  for (let i = 0; i < 4000; i++) {
    if (cand !== gw && !usedPorts.has(cand)) return cand
    cand = cand >= 65535 ? 10000 : cand + 1
  }
  return 9226
}

function normalizeAccount(raw, idx = 0, usedPorts = new Set()) {
  const rawId = sanitizeAccountId(raw?.id)
  const id = rawId || (idx === 0 ? DEFAULT_ACCOUNT_ID : makeAccountId())
  const isDefault = id === DEFAULT_ACCOUNT_ID
  const defaultPort = getDefaultCdpPort()
  let cdpPort = normalizePort(raw?.cdpPort, isDefault ? defaultPort : pickNextFreePort(usedPorts, defaultPort + idx))
  if (cdpPort === getGatewayPort() || usedPorts.has(cdpPort)) {
    cdpPort = pickNextFreePort(usedPorts, Math.max(defaultPort, cdpPort + 1))
  }
  usedPorts.add(cdpPort)

  const sessionId = String(raw?.sessionId || (isDefault ? DEFAULT_EMBEDDED_SESSION_ID : `doubao-media-${id}`)).trim()
  const profileDirName = String(raw?.profileDirName || (isDefault ? DEFAULT_PROFILE_DIR_NAME : `chrome-profiles/${id}`)).trim()
  const defaultLabel = isDefault ? '主账号 #1' : `豆包账号 #${idx + 1}`

  const today = localDateKey()
  const storedDate = String(raw?.dailyUsedDate || today).trim() || today
  const dailyUsedToday = storedDate === today ? Math.max(0, Math.floor(Number(raw?.dailyUsedToday || 0) || 0)) : 0
  const dailyQuotaLimit = normalizeDailyLimit(raw?.dailyQuotaLimit)
  const status = String(raw?.status || 'healthy').trim() || 'healthy'
  const cooldownUntil = Number(raw?.cooldownUntil || 0) || 0
  const rawAutoPaused = Boolean(raw?.autoPaused || status === 'needs_verify' || (status === 'exhausted' && cooldownUntil > Date.now()))

  return {
    id,
    label: String(raw?.label || defaultLabel).trim() || defaultLabel,
    cdpPort,
    sessionId: sessionId || (isDefault ? DEFAULT_EMBEDDED_SESSION_ID : `doubao-media-${id}`),
    profileDirName: profileDirName || (isDefault ? DEFAULT_PROFILE_DIR_NAME : `chrome-profiles/${id}`),
    enabled: raw?.enabled !== false,
    autoPaused: rawAutoPaused,
    autoPauseReason: String(raw?.autoPauseReason || ''),
    status,
    cooldownUntil,
    successCount: Number(raw?.successCount || 0) || 0,
    failCount: Number(raw?.failCount || 0) || 0,
    consecutiveFails: Number(raw?.consecutiveFails || 0) || 0,
    dailyQuotaLimit,
    dailyUsedToday,
    dailyUsedDate: today,
    lastQuotaCheckedAt: String(raw?.lastQuotaCheckedAt || ''),
    lastUsedAt: String(raw?.lastUsedAt || ''),
    lastError: String(raw?.lastError || ''),
    lastErrorCode: String(raw?.lastErrorCode || ''),
    accountHint: String(raw?.accountHint || '').trim(),
    createdAt: String(raw?.createdAt || nowIso()),
  }
}

export function saveAccountPool(pool) {
  const filePath = getAccountsFilePath()
  fs.mkdirSync(path.dirname(filePath), { recursive: true })
  const payload = JSON.stringify(pool, null, 2)
  const tmpFile = `${filePath}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 6)}.tmp`
  fs.writeFileSync(tmpFile, payload, { encoding: 'utf8', mode: 0o600 })
  try {
    fs.chmodSync(tmpFile, 0o600)
  } catch {}
  try {
    fs.renameSync(tmpFile, filePath)
  } catch {
    fs.writeFileSync(filePath, payload, { encoding: 'utf8', mode: 0o600 })
    try { fs.rmSync(tmpFile, { force: true }) } catch {}
  }
}

function bootstrapDefaultPool() {
  const used = new Set()
  const def = normalizeAccount({
    id: DEFAULT_ACCOUNT_ID,
    label: '主账号 #1',
    cdpPort: getDefaultCdpPort(),
    sessionId: DEFAULT_EMBEDDED_SESSION_ID,
    profileDirName: DEFAULT_PROFILE_DIR_NAME,
    enabled: true,
    status: 'healthy',
  }, 0, used)
  return {
    version: 1,
    strategy: 'round-robin',
    rrCursor: 0,
    lastRrAccountId: '',
    lastAccountId: def.id,
    autoRefreshIntervalSec: DEFAULT_ACCOUNT_REFRESH_INTERVAL_SEC,
    lastQuotaRefreshAt: '',
    accounts: [def],
  }
}

/** 读取并归一化多账号池配置（文件不存在时自动生成默认主账号，保证零迁移升级）。 */
export function loadAccountPool({ persistIfMissing = false } = {}) {
  const filePath = getAccountsFilePath()
  if (!fs.existsSync(filePath)) {
    const boot = bootstrapDefaultPool()
    if (persistIfMissing) {
      try { saveAccountPool(boot) } catch {}
    }
    return boot
  }
  try {
    const raw = JSON.parse(fs.readFileSync(filePath, 'utf8'))
    const strategy = VALID_ACCOUNT_STRATEGIES.includes(raw?.strategy) ? raw.strategy : 'round-robin'
    const usedPorts = new Set()
    const seenIds = new Set()
    const accounts = []
    const rawList = Array.isArray(raw?.accounts) ? raw.accounts : []
    for (let i = 0; i < rawList.length; i++) {
      const norm = normalizeAccount(rawList[i], i, usedPorts)
      if (seenIds.has(norm.id)) continue
      seenIds.add(norm.id)
      accounts.push(norm)
    }
    if (!accounts.length) {
      return bootstrapDefaultPool()
    }
    return {
      version: 1,
      strategy,
      rrCursor: Number(raw?.rrCursor || 0) || 0,
      lastRrAccountId: String(raw?.lastRrAccountId || ''),
      lastAccountId: String(raw?.lastAccountId || accounts[0].id),
      autoRefreshIntervalSec: normalizeAccountRefreshInterval(raw?.autoRefreshIntervalSec, DEFAULT_ACCOUNT_REFRESH_INTERVAL_SEC),
      lastQuotaRefreshAt: String(raw?.lastQuotaRefreshAt || ''),
      accounts,
    }
  } catch {
    return bootstrapDefaultPool()
  }
}

/** 仅刷新已到期的临时冷却与跨天每日额度；`needs_verify`、`login_required` 与手动关闭 `enabled=false` 绝不自动解封/启用。 */
export function refreshExpiredAccountCooldowns(pool, now = Date.now()) {
  const today = localDateKey(now)
  let mutated = false
  for (const acc of pool.accounts) {
    if (acc.dailyUsedDate && acc.dailyUsedDate !== today) {
      acc.dailyUsedDate = today
      acc.dailyUsedToday = 0
      if (acc.status === 'exhausted') {
        acc.status = 'healthy'
        acc.cooldownUntil = 0
        acc.autoPaused = false
        acc.autoPauseReason = ''
        acc.consecutiveFails = 0
        if (/额度|上限|配额/.test(acc.lastError || '')) acc.lastError = ''
      }
      mutated = true
    }
    if (acc.cooldownUntil > 0 && acc.cooldownUntil <= now) {
      acc.cooldownUntil = 0
      if (acc.status !== 'needs_verify' && acc.status !== 'login_required' && acc.status !== 'healthy') {
        const wasTransient = acc.status === 'error' || acc.status === 'rate_limited' || acc.status === 'offline'
        acc.status = 'healthy'
        acc.autoPaused = false
        acc.autoPauseReason = ''
        if (wasTransient) {
          acc.consecutiveFails = 0
          acc.lastError = ''
          acc.lastErrorCode = ''
        }
      }
      mutated = true
    }
  }
  return mutated
}

export function getAccountById(id) {
  const target = sanitizeAccountId(id)
  if (!target) return null
  return loadAccountPool().accounts.find((a) => a.id === target) || null
}

export function getDefaultAccount() {
  const pool = loadAccountPool()
  return pool.accounts.find((a) => a.id === DEFAULT_ACCOUNT_ID) || pool.accounts[0]
}

export function findAccountByPort(port) {
  const p = Number(port)
  if (!Number.isInteger(p) || p <= 0) return null
  return loadAccountPool().accounts.find((a) => a.cdpPort === p) || null
}

export function sanitizeAccountEntry(acc, live = null, now = Date.now()) {
  const cooling = acc.cooldownUntil > now
  const remainingSec = cooling ? Math.ceil((acc.cooldownUntil - now) / 1000) : 0
  const hasVerification = Boolean(live?.hasVerification)
  const cdpAlive = live ? Boolean(live.cdpAlive ?? live.ok) : undefined
  const loggedIn = live ? (live.loggedIn ?? null) : undefined

  let effectiveStatus = acc.status || 'healthy'
  if (!acc.enabled) {
    effectiveStatus = 'disabled'
  } else if (hasVerification || effectiveStatus === 'needs_verify') {
    effectiveStatus = 'needs_verify'
  } else if (loggedIn === false || effectiveStatus === 'login_required') {
    effectiveStatus = loggedIn === true ? 'healthy' : 'login_required'
  } else if (cooling) {
    effectiveStatus = acc.status || 'error'
  } else if (cdpAlive === false) {
    effectiveStatus = 'offline'
  } else if (effectiveStatus === 'offline' && cdpAlive === true) {
    effectiveStatus = 'healthy'
  } else if (effectiveStatus !== 'healthy' && !cooling) {
    effectiveStatus = 'healthy'
  }

  const today = localDateKey(now)
  const usedToday = acc.dailyUsedDate === today ? (Number(acc.dailyUsedToday || 0) || 0) : 0
  const limit = normalizeDailyLimit(acc.dailyQuotaLimit)
  const dailyExhausted = Boolean(limit !== null && usedToday >= limit)
  if (acc.enabled && dailyExhausted && effectiveStatus === 'healthy') {
    effectiveStatus = 'exhausted'
  }
  const autoPaused = Boolean(
    acc.enabled &&
    (acc.autoPaused || effectiveStatus === 'exhausted' || effectiveStatus === 'needs_verify' || dailyExhausted)
  )
  const autoPauseReason = !autoPaused
    ? ''
    : (acc.autoPauseReason || (
        effectiveStatus === 'needs_verify'
          ? '触发人机验证，待手动前台完成'
          : dailyExhausted
            ? `已达今日参考上限（${usedToday}/${limit}），次日自动恢复`
            : '生图额度已达上限，自动临时暂停'
      ))

  const healthyNow = Boolean(
    acc.enabled &&
    !autoPaused &&
    !cooling &&
    effectiveStatus === 'healthy' &&
    !hasVerification &&
    (loggedIn === undefined || loggedIn === true) &&
    (cdpAlive === undefined || cdpAlive === true)
  )

  return {
    id: acc.id,
    label: acc.label,
    cdpPort: acc.cdpPort,
    cdpUrl: `http://127.0.0.1:${acc.cdpPort}`,
    sessionId: acc.sessionId,
    profileDirName: acc.profileDirName,
    profileDir: getAccountProfileDir(acc),
    isDefault: acc.id === DEFAULT_ACCOUNT_ID,
    enabled: Boolean(acc.enabled),
    autoPaused,
    autoPauseReason,
    status: effectiveStatus,
    healthyNow,
    cooldownUntil: cooling ? acc.cooldownUntil : 0,
    cooldownRemainingSec: remainingSec,
    dailyQuotaLimit: limit,
    dailyUsedToday: usedToday,
    dailyUsedDate: today,
    dailyQuota: {
      limit,
      usedToday,
      remaining: limit !== null ? Math.max(0, limit - usedToday) : null,
      date: today,
    },
    lastQuotaCheckedAt: acc.lastQuotaCheckedAt || '',
    successCount: acc.successCount,
    failCount: acc.failCount,
    consecutiveFails: acc.consecutiveFails,
    lastUsedAt: acc.lastUsedAt || '',
    lastError: acc.lastError || '',
    lastErrorCode: acc.lastErrorCode || '',
    accountHint: String(live?.accountHint || acc.accountHint || ''),
    createdAt: acc.createdAt || '',
    ...(live ? {
      running: Boolean(live.running ?? live.cdpAlive ?? live.ok),
      cdpAlive: Boolean(live.cdpAlive ?? live.ok),
      loggedIn: live.loggedIn ?? null,
      hasVerification,
      href: String(live.href || ''),
      pending: Number(live.pending || 0) || 0,
      ...(live.mode ? { mode: String(live.mode) } : {}),
      ...(live.error ? { liveError: String(live.error) } : {}),
    } : {}),
  }
}

export function getAccountPoolPublicState(liveById = null) {
  const pool = loadAccountPool()
  if (refreshExpiredAccountCooldowns(pool)) {
    try { saveAccountPool(pool) } catch {}
  }
  const now = Date.now()
  const items = pool.accounts.map((acc) => {
    const live = liveById instanceof Map ? liveById.get(acc.id) : (liveById?.[acc.id] || null)
    return sanitizeAccountEntry(acc, live, now)
  })
  const enabledItems = items.filter((x) => x.enabled)
  return {
    ok: true,
    strategy: pool.strategy,
    lastAccountId: pool.lastAccountId || '',
    autoRefreshIntervalSec: normalizeAccountRefreshInterval(pool.autoRefreshIntervalSec, DEFAULT_ACCOUNT_REFRESH_INTERVAL_SEC),
    lastQuotaRefreshAt: pool.lastQuotaRefreshAt || '',
    summary: {
      total: items.length,
      enabled: enabledItems.length,
      manualDisabled: items.filter((x) => !x.enabled).length,
      autoPaused: enabledItems.filter((x) => x.autoPaused).length,
      online: enabledItems.filter((x) => x.cdpAlive === true).length,
      loggedIn: enabledItems.filter((x) => x.cdpAlive === true && x.loggedIn === true).length,
      healthy: enabledItems.filter((x) => x.healthyNow).length,
      coolingDown: enabledItems.filter((x) => x.cooldownRemainingSec > 0).length,
      exhausted: enabledItems.filter((x) => x.status === 'exhausted').length,
      needsVerify: enabledItems.filter((x) => x.status === 'needs_verify').length,
      loginRequired: enabledItems.filter((x) => x.status === 'login_required').length,
      totalPending: items.reduce((sum, x) => sum + (Number(x.pending || 0) || 0), 0),
    },
    accounts: items,
  }
}

export function addDoubaoAccount({ label = '', cdpPort = undefined, enabled = true } = {}) {
  const pool = loadAccountPool()
  const usedPorts = new Set(pool.accounts.map((a) => a.cdpPort))
  const gw = getGatewayPort()

  let port
  if (cdpPort !== undefined && cdpPort !== null && String(cdpPort).trim() !== '') {
    const n = Number(cdpPort)
    if (!Number.isInteger(n) || n < 1024 || n > 65535) {
      throw new Error(`CDP 端口无效：${cdpPort}（需在 1024~65535 之间）`)
    }
    if (n === gw) {
      throw new Error(`CDP 端口 ${n} 与本地 HTTP 网关端口冲突`)
    }
    if (usedPorts.has(n)) {
      throw new Error(`CDP 端口 ${n} 已被其他豆包账号占用`)
    }
    port = n
  } else {
    const maxPort = pool.accounts.reduce((m, a) => Math.max(m, a.cdpPort), getDefaultCdpPort())
    port = pickNextFreePort(usedPorts, maxPort + 1)
  }

  let id = makeAccountId()
  while (pool.accounts.some((a) => a.id === id)) {
    id = makeAccountId()
  }
  const finalLabel = String(label || '').trim() || `豆包账号 #${pool.accounts.length + 1}`
  const entry = {
    id,
    label: finalLabel,
    cdpPort: port,
    sessionId: `doubao-media-${id}`,
    profileDirName: `chrome-profiles/${id}`,
    enabled: Boolean(enabled),
    autoPaused: false,
    autoPauseReason: '',
    status: 'healthy',
    cooldownUntil: 0,
    dailyQuotaLimit: null,
    dailyUsedToday: 0,
    dailyUsedDate: localDateKey(),
    lastQuotaCheckedAt: '',
    successCount: 0,
    failCount: 0,
    consecutiveFails: 0,
    lastUsedAt: '',
    lastError: '',
    lastErrorCode: '',
    accountHint: '',
    createdAt: nowIso(),
  }
  pool.accounts.push(entry)
  saveAccountPool(pool)
  return { ok: true, account: sanitizeAccountEntry(entry), state: getAccountPoolPublicState() }
}

export function updateDoubaoAccount({ id, label, enabled, cdpPort, accountHint, dailyQuotaLimit, resetDailyUsed = false } = {}) {
  const pool = loadAccountPool()
  const targetId = sanitizeAccountId(id)
  const entry = pool.accounts.find((a) => a.id === targetId)
  if (!entry) throw new Error(`未找到豆包账号 ID: ${id}`)

  if (label !== undefined && String(label).trim()) {
    entry.label = String(label).trim()
  }
  if (typeof enabled === 'boolean') {
    entry.enabled = enabled
  }
  if (accountHint !== undefined) {
    entry.accountHint = String(accountHint || '').trim().slice(0, 64)
  }
  if (resetDailyUsed) {
    entry.dailyUsedToday = 0
    entry.dailyUsedDate = localDateKey()
  }
  if (dailyQuotaLimit !== undefined) {
    entry.dailyQuotaLimit = normalizeDailyLimit(dailyQuotaLimit)
    const today = localDateKey()
    if (entry.dailyUsedDate !== today) {
      entry.dailyUsedDate = today
      entry.dailyUsedToday = 0
    }
    if (entry.dailyQuotaLimit !== null && entry.dailyUsedToday >= entry.dailyQuotaLimit) {
      entry.status = 'exhausted'
      entry.autoPaused = true
      entry.autoPauseReason = `已达今日参考上限（${entry.dailyUsedToday}/${entry.dailyQuotaLimit}），次日自动恢复`
      entry.cooldownUntil = nextLocalMidnightMs()
    } else if (entry.status === 'exhausted' && /今日参考上限/.test(entry.autoPauseReason || '')) {
      entry.status = 'healthy'
      entry.autoPaused = false
      entry.autoPauseReason = ''
      entry.cooldownUntil = 0
    }
  }
  if (cdpPort !== undefined && cdpPort !== null && String(cdpPort).trim() !== '') {
    const n = Number(cdpPort)
    if (!Number.isInteger(n) || n < 1024 || n > 65535) {
      throw new Error(`CDP 端口无效：${cdpPort}（需在 1024~65535 之间）`)
    }
    if (n === getGatewayPort()) {
      throw new Error(`CDP 端口 ${n} 与本地 HTTP 网关端口冲突`)
    }
    const dup = pool.accounts.find((a) => a.id !== targetId && a.cdpPort === n)
    if (dup) {
      throw new Error(`CDP 端口 ${n} 已被账号「${dup.label}」占用`)
    }
    entry.cdpPort = n
  }

  saveAccountPool(pool)
  return { ok: true, account: sanitizeAccountEntry(entry), state: getAccountPoolPublicState() }
}

export function deleteDoubaoAccount(id) {
  const pool = loadAccountPool()
  const targetId = sanitizeAccountId(id)
  if (targetId === DEFAULT_ACCOUNT_ID) {
    throw new Error('默认主账号不可删除（如暂不参与轮询，可关闭其「启用」开关）')
  }
  const idx = pool.accounts.findIndex((a) => a.id === targetId)
  if (idx < 0) throw new Error(`未找到豆包账号 ID: ${id}`)
  if (pool.accounts.length <= 1) {
    throw new Error('至少需要保留 1 个豆包账号')
  }
  const [removed] = pool.accounts.splice(idx, 1)
  if (pool.lastAccountId === targetId) {
    pool.lastAccountId = pool.accounts[0]?.id || DEFAULT_ACCOUNT_ID
  }
  if (pool.lastRrAccountId === targetId) {
    pool.lastRrAccountId = ''
  }
  saveAccountPool(pool)
  return { ok: true, removed: sanitizeAccountEntry(removed), state: getAccountPoolPublicState() }
}

export function setAccountPoolStrategy(strategy) {
  const s = String(strategy || '').trim().toLowerCase()
  if (!VALID_ACCOUNT_STRATEGIES.includes(s)) {
    throw new Error(`不支持的调度策略: ${strategy}（可选: ${VALID_ACCOUNT_STRATEGIES.join(' | ')}）`)
  }
  const pool = loadAccountPool()
  pool.strategy = s
  saveAccountPool(pool)
  return { ok: true, strategy: s, state: getAccountPoolPublicState() }
}

export function setAccountAutoRefreshInterval(intervalSec) {
  const next = normalizeAccountRefreshInterval(intervalSec, DEFAULT_ACCOUNT_REFRESH_INTERVAL_SEC)
  const pool = loadAccountPool()
  pool.autoRefreshIntervalSec = next
  saveAccountPool(pool)
  return { ok: true, autoRefreshIntervalSec: next, state: getAccountPoolPublicState() }
}

export function touchAccountPoolRefreshed(checkedAccountIds = []) {
  const pool = loadAccountPool()
  const nowStr = nowIso()
  refreshExpiredAccountCooldowns(pool)
  pool.lastQuotaRefreshAt = nowStr
  const idSet = new Set((Array.isArray(checkedAccountIds) ? checkedAccountIds : []).map(sanitizeAccountId))
  for (const acc of pool.accounts) {
    if (idSet.size === 0 || idSet.has(acc.id)) {
      if (acc.enabled) {
        acc.lastQuotaCheckedAt = nowStr
      }
    }
  }
  try { saveAccountPool(pool) } catch {}
  return nowStr
}

export function resetAccountCooldown({ id = '', all = false } = {}) {
  const pool = loadAccountPool()
  const targetId = sanitizeAccountId(id)
  let count = 0
  for (const acc of pool.accounts) {
    if (all || (targetId && acc.id === targetId)) {
      // 重置绝不修改用户手动关闭的 enabled=false！
      acc.status = 'healthy'
      acc.autoPaused = false
      acc.autoPauseReason = ''
      acc.cooldownUntil = 0
      acc.consecutiveFails = 0
      acc.lastError = ''
      acc.lastErrorCode = ''
      count++
    }
  }
  saveAccountPool(pool)
  return { ok: true, resetCount: count, state: getAccountPoolPublicState() }
}

/**
 * 明确属于提示词/版权安全拒答/模型文字回复/网页工具栏 UI 波动/业务归属的错误码：
 * 这些**都不是账号本身故障**，绝不计入 `failCount`、绝不冷却、绝不把账号标红！
 */
const NON_ACCOUNT_ERROR_CODES = new Set([
  'TEXT_ONLY_REPLY',
  'CAPABILITY_LIMIT',
  'POLICY_REFUSED',
  'NEEDS_CLARIFICATION',
  'REF_IMAGE_NOT_RECEIVED',
  'NO_IMAGE_RETURNED',
  'NO_VIDEO_RETURNED',
  'MODEL_UPGRADE_REQUIRED',
  'NEEDS_CONFIRMATION',
  'VIDEO_DOWNLOAD_FAILED',
  'GENERATION_FAILED',
  'TOAST_ERROR',
  'TOOLBAR_SWITCH_FAILED',
  'SEND_FAILED',
  'UPLOAD_TIMEOUT',
  'UPLOAD_REJECTED',
  'CONVERSATION_NOT_FOUND',
  'ACCOUNT_MISMATCH',
  'BOUND_ACCOUNT_DISABLED',
  'BOUND_ACCOUNT_NOT_FOUND',
  'CONVERSATION_OWNER_UNKNOWN',
  'INVALID_ARGUMENT',
  'CLIENT_ERROR',
])

/** 虽不惩罚/冷却账号，但在「全新对话」场景下仍允许自动换另一个健康账号兜底重试的错误码。 */
const SOFT_FAILOVER_CODES = new Set([
  'MODEL_UPGRADE_REQUIRED',
  'GENERATION_FAILED',
  'TOAST_ERROR',
  'TOOLBAR_SWITCH_FAILED',
  'SEND_FAILED',
  'UPLOAD_TIMEOUT',
])

/**
 * 严格白名单分类豆包账号调用故障：
 *   - 版权拒答 (`POLICY_REFUSED`)、纯文字回复 (`TEXT_ONLY_REPLY`)、反问 (`NEEDS_CLARIFICATION`)、
 *     参考图未收到 (`REF_IMAGE_NOT_RECEIVED`)、单次生成失败 (`GENERATION_FAILED`)、普通 Toast (`TOAST_ERROR`)、
 *     工具栏开关未命中 (`TOOLBAR_SWITCH_FAILED`) 均返回 `affectsAccount: false`，**绝不冷却账号**！
 *   - 仅真正的账号/工位级故障才影响账号状态：
 *       1) `VERIFICATION_REQUIRED`：人机/安全验证弹窗 → 暂停派发新任务 (`needs_verify`，绝不自动绕过)
 *       2) `QUOTA_EXHAUSTED`：账号额度耗尽 → 自动临时暂停 (`exhausted`)
 *       3) `LOGIN_REQUIRED`：未登录/掉登录 → 待登录 (`login_required`，探活登录后秒恢复)
 *       4) `RATE_LIMITED`：明确频率限流 → 短暂冷却 (`60s~180s`)
 *       5) `OFFLINE` / `CDP_UNREACHABLE` / `BOUND_ACCOUNT_OFFLINE` / `NETWORK_ERROR` → 离线冷却 `30s`（探活秒恢复）
 *       6) `TIMEOUT`：整页卡死超时 → 单次不冷却（新对话先换号兜底 1 次），连续 2 次才冷却 `30s`
 */
export function classifyDoubaoAccountFailure(errorCode = '', errorMessage = '') {
  const code = String(errorCode || '').trim().toUpperCase()
  if (code && NON_ACCOUNT_ERROR_CODES.has(code)) {
    return {
      affectsAccount: false,
      status: 'healthy',
      failoverNewChat: SOFT_FAILOVER_CODES.has(code),
      cooldownMs: 0,
      cooldownAfterConsecutive: 0,
      summary: '非账号级故障（不冷却）',
    }
  }
  // 剥离「（豆包回复：...）」之后的模型引用正文，仅对框架/系统错误前缀做兜底匹配
  const rawMsg = String(errorMessage || '')
  const systemMsg = rawMsg.split(/[（(]豆包回复[：:]/)[0] || ''
  const allowMsgFallback = !code

  if (code === 'VERIFICATION_REQUIRED' || (allowMsgFallback && /人机验证|安全验证|滑块验证|验证码/.test(systemMsg))) {
    return {
      affectsAccount: true,
      status: 'needs_verify',
      failoverNewChat: false,
      cooldownMs: 0,
      cooldownAfterConsecutive: 1,
      summary: '触发人机/安全验证，需手动切到前台完成验证',
    }
  }
  if (code === 'QUOTA_EXHAUSTED' || (allowMsgFallback && /额度不足|次数已用完|今日.*上限|配额.*用完/.test(systemMsg))) {
    return {
      affectsAccount: true,
      status: 'exhausted',
      failoverNewChat: true,
      cooldownMs: ACCOUNT_COOLDOWN_MS.exhausted,
      cooldownAfterConsecutive: 1,
      summary: '账号生图额度已达上限',
    }
  }
  if (code === 'LOGIN_REQUIRED' || (allowMsgFallback && /尚未登录|待登录/.test(systemMsg))) {
    return {
      affectsAccount: true,
      status: 'login_required',
      failoverNewChat: true,
      cooldownMs: 0,
      cooldownAfterConsecutive: 1,
      summary: '账号尚未登录',
    }
  }
  if (code === 'RATE_LIMITED' || (allowMsgFallback && /过于频繁|操作太频繁|发送太快|限流/.test(systemMsg))) {
    return {
      affectsAccount: true,
      status: 'rate_limited',
      failoverNewChat: true,
      cooldownMs: ACCOUNT_COOLDOWN_MS.rate_limited_base,
      cooldownAfterConsecutive: 1,
      summary: '账号触发频率限流',
    }
  }
  if (
    code === 'OFFLINE' ||
    code === 'CDP_UNREACHABLE' ||
    code === 'BOUND_ACCOUNT_OFFLINE' ||
    code === 'NETWORK_ERROR' ||
    /未启动|无响应|连接 CDP 失败|CDP socket closed|ECONNRESET|ECONNREFUSED|socket hang up|WebSocket/i.test(systemMsg)
  ) {
    return {
      affectsAccount: true,
      status: 'offline',
      failoverNewChat: true,
      cooldownMs: ACCOUNT_COOLDOWN_MS.offline,
      cooldownAfterConsecutive: 1,
      summary: '隔离工位未启动或 CDP 连接中断',
    }
  }
  if (code === 'TIMEOUT') {
    return {
      affectsAccount: true,
      status: 'error',
      failoverNewChat: true,
      cooldownMs: ACCOUNT_COOLDOWN_MS.transient,
      cooldownAfterConsecutive: 2,
      summary: '连续响应超时（可能页面卡顿）',
    }
  }
  return {
    affectsAccount: false,
    status: 'healthy',
    failoverNewChat: false,
    cooldownMs: 0,
    cooldownAfterConsecutive: 0,
    summary: '非账号级故障（不冷却）',
  }
}

export function recordAccountSuccess(accountId, { accountHint = '', countAsImage = true } = {}) {
  const targetId = sanitizeAccountId(accountId)
  if (!targetId) return null
  const pool = loadAccountPool()
  const acc = pool.accounts.find((a) => a.id === targetId)
  if (!acc) return null
  const today = localDateKey()
  if (acc.dailyUsedDate !== today) {
    acc.dailyUsedDate = today
    acc.dailyUsedToday = 0
  }
  if (countAsImage) {
    acc.dailyUsedToday = (Number(acc.dailyUsedToday || 0) || 0) + 1
  }
  acc.status = 'healthy'
  acc.autoPaused = false
  acc.autoPauseReason = ''
  acc.cooldownUntil = 0
  acc.consecutiveFails = 0
  acc.successCount = (acc.successCount || 0) + 1
  acc.lastUsedAt = nowIso()
  acc.lastError = ''
  acc.lastErrorCode = ''
  if (accountHint && String(accountHint).trim()) {
    acc.accountHint = String(accountHint).trim().slice(0, 64)
  }
  if (acc.dailyQuotaLimit !== null && acc.dailyQuotaLimit > 0 && acc.dailyUsedToday >= acc.dailyQuotaLimit) {
    acc.status = 'exhausted'
    acc.autoPaused = true
    acc.autoPauseReason = `已达今日参考上限（${acc.dailyUsedToday}/${acc.dailyQuotaLimit}），次日自动恢复`
    acc.cooldownUntil = nextLocalMidnightMs()
  }
  pool.lastAccountId = acc.id
  try { saveAccountPool(pool) } catch {}
  return acc
}

export function recordAccountFailure(accountId, { errorCode = '', errorMessage = '' } = {}) {
  const cls = classifyDoubaoAccountFailure(errorCode, errorMessage)
  const targetId = sanitizeAccountId(accountId)
  if (!targetId || !cls.affectsAccount) return cls
  const pool = loadAccountPool()
  const acc = pool.accounts.find((a) => a.id === targetId)
  if (!acc) return cls

  acc.failCount = (acc.failCount || 0) + 1
  acc.consecutiveFails = (acc.consecutiveFails || 0) + 1
  acc.lastUsedAt = nowIso()

  // 偶发单次 GENERATION_FAILED / TOAST_ERROR 不立即拉黑冷却，保持 healthy（连续达到阈值才冷却）
  const minConsecutive = Math.max(1, Number(cls.cooldownAfterConsecutive || 1))
  if (cls.status === 'error' && acc.consecutiveFails < minConsecutive) {
    acc.cooldownUntil = 0
    try { saveAccountPool(pool) } catch {}
    return { ...cls, cooledDown: false }
  }

  acc.status = cls.status
  acc.lastErrorCode = String(errorCode || '').toUpperCase() || cls.status.toUpperCase()
  acc.lastError = `[${cls.summary}] ${String(errorMessage || '')}`.slice(0, 260)

  if (cls.status === 'exhausted') {
    acc.autoPaused = true
    acc.autoPauseReason = '生图额度已达上限，自动临时暂停（冷却到期或次日自动恢复）'
  } else if (cls.status === 'needs_verify') {
    acc.autoPaused = true
    acc.autoPauseReason = '触发人机/安全验证，已暂停派发新任务（待手动前台验证）'
  }

  if (cls.status === 'rate_limited') {
    const mult = Math.min(3, Math.max(1, acc.consecutiveFails))
    acc.cooldownUntil = Date.now() + Math.min(180000, ACCOUNT_COOLDOWN_MS.rate_limited_base * mult)
  } else if (cls.cooldownMs > 0) {
    acc.cooldownUntil = Date.now() + cls.cooldownMs
  } else {
    acc.cooldownUntil = 0
  }
  try { saveAccountPool(pool) } catch {}
  return cls
}

/**
 * 根据只读实时探活结果同步账号持久化健康态（仅在状态确实变化时写盘）：
 *   - 检测到人机/安全验证弹窗：主动标记 `needs_verify` 暂停分配新任务（提前止损，绝不绕过）；
 *   - 之前为 `login_required` 或 `offline` 且现已在线登录无验证：自动自愈恢复为 `healthy`；
 *   - 绝不自动解除 `needs_verify`（需用户手动前台验证后点恢复/切后台或成功续接）。
 */
export function syncAccountLiveProbe(
  accountId,
  { cdpAlive = false, loggedIn = null, hasVerification = false, accountHint = '' } = {}
) {
  const targetId = sanitizeAccountId(accountId)
  if (!targetId) return false
  const pool = loadAccountPool()
  const acc = pool.accounts.find((a) => a.id === targetId)
  if (!acc) return false
  let changed = false

  if (cdpAlive && hasVerification) {
    if (acc.status !== 'needs_verify') {
      acc.status = 'needs_verify'
      acc.autoPaused = true
      acc.autoPauseReason = '探活检测到人机/安全验证，待手动前台完成'
      acc.cooldownUntil = 0
      acc.lastErrorCode = 'VERIFICATION_REQUIRED'
      acc.lastError = '[探活检测到人机/安全验证] 已暂停分配新轮询任务，请切到前台窗口手动完成验证'
      changed = true
    }
  } else if (cdpAlive && loggedIn === true && !hasVerification) {
    if (acc.status === 'login_required' || acc.status === 'offline') {
      acc.status = 'healthy'
      acc.autoPaused = false
      acc.autoPauseReason = ''
      acc.cooldownUntil = 0
      acc.consecutiveFails = 0
      acc.lastError = ''
      acc.lastErrorCode = ''
      changed = true
    }
  }

  const hint = String(accountHint || '').trim().slice(0, 64)
  if (hint && acc.accountHint !== hint) {
    acc.accountHint = hint
    changed = true
  }

  if (changed) {
    try { saveAccountPool(pool) } catch {}
  }
  return changed
}

/** 将 round-robin 游标对齐到实际成功承接请求的账号，避免空闲优先或故障接管导致连续命中同一账号。 */
export function markRoundRobinCursor(accountId) {
  const targetId = sanitizeAccountId(accountId)
  if (!targetId) return
  const pool = loadAccountPool()
  if (pool.strategy !== 'round-robin') return
  if (pool.lastRrAccountId === targetId) return
  if (!pool.accounts.some((a) => a.id === targetId)) return
  pool.lastRrAccountId = targetId
  try { saveAccountPool(pool) } catch {}
}

function shuffleInPlace(arr) {
  for (let i = arr.length - 1; i > 0; i--) {
    const j = crypto.randomInt(0, i + 1)
    ;[arr[i], arr[j]] = [arr[j], arr[i]]
  }
  return arr
}

function orderAccountCandidates(list, strategy, pool, pendingById = null) {
  const items = [...list]
  if (items.length <= 1) return items
  const getPending = (a) => {
    if (!pendingById) return 0
    return pendingById instanceof Map ? (pendingById.get(a.id) || 0) : (Number(pendingById[a.id]) || 0)
  }
  if (strategy === 'round-robin') {
    let start = 0
    if (pool.lastRrAccountId) {
      const prevIdx = items.findIndex((a) => a.id === pool.lastRrAccountId)
      if (prevIdx >= 0) {
        start = (prevIdx + 1) % items.length
      } else {
        start = ((Number(pool.rrCursor) || 0) % items.length + items.length) % items.length
      }
    } else {
      start = ((Number(pool.rrCursor) || 0) % items.length + items.length) % items.length
    }
    return [...items.slice(start), ...items.slice(0, start)]
  }
  if (strategy === 'least-used') {
    shuffleInPlace(items)
    return items.sort((a, b) =>
      (getPending(a) - getPending(b)) ||
      ((a.successCount || 0) - (b.successCount || 0)) ||
      ((a.consecutiveFails || 0) - (b.consecutiveFails || 0)) ||
      String(a.lastUsedAt || '').localeCompare(String(b.lastUsedAt || ''))
    )
  }
  // random
  return shuffleInPlace(items)
}

/**
 * 为「全新对话」挑选按策略排序的候选账号列表：
 *   - `tier1`：已启用且当前健康（未冷却、非 needs_verify、非 login_required、非 exhausted）
 *   - `blocked`：被跳过的账号及原因（便于全部不可用时向用户给出精准诊断）
 *   - 当 `advanceCursor=true` 且策略为 `round-robin` 时，立即推进游标，确保并发请求也能均匀分摊到不同账号！
 */
export function selectCandidateAccounts({ advanceCursor = true, pendingById = null, now = Date.now() } = {}) {
  const pool = loadAccountPool()
  const refreshed = refreshExpiredAccountCooldowns(pool, now)
  const enabled = pool.accounts.filter((a) => a.enabled)
  const tier1 = []
  const transientCooling = []
  const blocked = []

  for (const acc of enabled) {
    const cooling = acc.cooldownUntil > now
    if (acc.status === 'needs_verify') {
      blocked.push({ id: acc.id, label: acc.label, cdpPort: acc.cdpPort, status: 'needs_verify', reason: '需手动前台完成人机验证' })
      continue
    }
    if (acc.status === 'login_required') {
      blocked.push({ id: acc.id, label: acc.label, cdpPort: acc.cdpPort, status: 'login_required', reason: '尚未登录豆包账号' })
      continue
    }
    if (acc.status === 'exhausted' && (cooling || acc.autoPaused)) {
      const rem = cooling ? Math.ceil((acc.cooldownUntil - now) / 1000) : 0
      blocked.push({
        id: acc.id,
        label: acc.label,
        cdpPort: acc.cdpPort,
        status: 'exhausted',
        reason: acc.autoPauseReason || (rem > 0 ? `今日额度已达上限（冷却 ${rem}s）` : '今日额度已达上限（自动临时暂停）'),
      })
      continue
    }
    if (cooling) {
      const rem = Math.ceil((acc.cooldownUntil - now) / 1000)
      transientCooling.push(acc)
      blocked.push({ id: acc.id, label: acc.label, cdpPort: acc.cdpPort, status: acc.status, reason: `冷却中（剩余 ${rem}s）` })
      continue
    }
    tier1.push(acc)
  }

  const ordered = orderAccountCandidates(tier1, pool.strategy, pool, pendingById)
  // 若无完全健康账号但仅有短暂冷却（rate_limited/error/offline），按最早解冻时间排序作为兜底候选；
  // 绝不把 needs_verify / login_required / exhausted 塞回自动候选！
  const candidates = ordered.length
    ? ordered
    : [...transientCooling].sort((a, b) => a.cooldownUntil - b.cooldownUntil)

  if (advanceCursor && ordered.length > 0 && pool.strategy === 'round-robin') {
    pool.lastRrAccountId = ordered[0].id
    pool.rrCursor = ((pool.rrCursor || 0) + 1) % Math.max(1, pool.accounts.length)
    try { saveAccountPool(pool) } catch {}
  } else if (refreshed) {
    try { saveAccountPool(pool) } catch {}
  }

  const earliestRetryAfterSec = transientCooling.length
    ? Math.max(1, Math.ceil((Math.min(...transientCooling.map((a) => a.cooldownUntil)) - now) / 1000))
    : 0

  return {
    strategy: pool.strategy,
    totalCount: pool.accounts.length,
    enabledCount: enabled.length,
    candidates,
    healthyCount: ordered.length,
    transientCoolingCount: transientCooling.length,
    earliestRetryAfterSec,
    blocked,
    allAccounts: pool.accounts,
  }
}

// 独立 CLI（供离线管理或脚本调试，与 ark_key_pool.mjs 风格一致）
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
      out = getAccountPoolPublicState()
    } else if (cmd === 'add') {
      out = addDoubaoAccount({
        label: args.label || '',
        cdpPort: args.port !== undefined ? Number(args.port) : undefined,
        enabled: args.enabled === undefined ? true : (args.enabled === 'true' || args.enabled === true || args.enabled === '1'),
      })
    } else if (cmd === 'update') {
      const enabled = args.enabled === undefined ? undefined : (args.enabled === 'true' || args.enabled === true || args.enabled === '1')
      out = updateDoubaoAccount({
        id: args.id,
        label: args.label,
        enabled,
        cdpPort: args.port !== undefined ? Number(args.port) : undefined,
      })
    } else if (cmd === 'delete' || cmd === 'remove') {
      out = deleteDoubaoAccount(args.id)
    } else if (cmd === 'strategy') {
      out = setAccountPoolStrategy(args.value || args.strategy || process.argv[3])
    } else if (cmd === 'reset') {
      out = resetAccountCooldown({ id: args.id || '', all: Boolean(args.all || !args.id) })
    } else {
      throw new Error(`Unknown command: ${cmd}. Expected list|add|update|delete|strategy|reset`)
    }
    console.log(JSON.stringify(out, null, 2))
  } catch (e) {
    console.error(JSON.stringify({ ok: false, error: String(e?.message || e) }, null, 2))
    process.exit(1)
  }
}
