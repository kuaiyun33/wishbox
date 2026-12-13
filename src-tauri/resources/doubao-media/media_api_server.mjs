#!/usr/bin/env node
/**
 * WonderBox Atelier — 统一本地 OpenAI 兼容媒体 HTTP API 网关
 *
 * 默认监听 http://127.0.0.1:8787
 *
 * 路由总览：
 *   GET  /v1/health             — 查看各引擎状态（独立静默 Doubao CDP 9226 / 火山方舟 Seed-Audio-1.5 / 豆包 TTS 3.0 & 2.0 / 本地 SFX）
 *   GET  /v1/models             — OpenAI 兼容模型清单
 *   GET  /v1/audio/voices       — 14 套官方豆包角色声优预设清单（含《星梦拆盒间》5 角色）
 *   POST /v1/images/generations — 统一生图接口（固定独立静默豆包工位 Seedream 5.5 CDP 9226，支持透明背景/保留背景双模式、参考图自动防 40x40 预处理与可选 UrhoX .xml）
 *   POST /v1/videos/generations — 统一视频生成接口（独立静默豆包工位 Seedance 2.0 Mini / Fast / 2.0 / 2.5，支持多号轮询、比例、4~15s 时长、参考图垫图、自动确认与无水印 MP4 直下）
 *   POST /v1/audio/generations  — 统一音乐/音效接口（默认火山方舟 Doubao-Seed-Audio-1.5，支持 BGM / 拟真 SFX / 无缝循环；支持 provider="local-sfx"）
 *   POST /v1/audio/speech       — 统一游戏角色语音接口（配置了 DOUBAO_VOICE_API_KEY 时自动优先走 TTS 2.0/3.0 免费4万字额度，否则直连方舟 Seed-Audio-1.5 speaker:// 精品音色）
 */
import http from 'node:http'
import fs from 'node:fs'
import path from 'node:path'
import { spawn } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { getDataDir, getEnv } from './env_loader.mjs'
import {
  getAllDoubaoStatuses,
  refreshDoubaoAccountPool,
  runDoubaoImage,
  runDoubaoVideo,
  fetchDoubaoVideo,
  VIDEO_MODELS,
  continueDoubaoConversation,
  listDoubaoConversations,
  readDoubaoConversation,
  prepareRefImagesForDoubao,
  resolveTransparentIntent,
} from './doubao_media.mjs'
import {
  loadAccountPool,
  getAccountLockFile,
  getAccountPoolPublicState,
  addDoubaoAccount,
  updateDoubaoAccount,
  deleteDoubaoAccount,
  setAccountPoolStrategy,
  setAccountAutoRefreshInterval,
  resetAccountCooldown,
  classifyDoubaoAccountFailure,
} from './doubao_account_pool.mjs'
import { getArkStatus, generateArkAudio, generateArkSpeech, generateOpenSpeechTTS, generateArkImage } from './ark_media.mjs'
import {
  loadArkKeyPool,
  getArkPoolPublicState,
  addArkKeys,
  updateArkKey,
  deleteArkKey,
  setArkStrategy,
  setArkAutoRefreshInterval,
  resetArkKeyCooldown,
  testArkKeys,
  refreshArkKeysQuota,
} from './ark_key_pool.mjs'
import { VOICE_PRESETS } from './voice_presets.mjs'
import { readLiveAiConfig, readSettings, writeSettings, listTraces, readTrace, readTraceShot } from './nightwatch/settings.mjs'
import { discoverModels } from './nightwatch/lib/model_discovery.mjs'
import { listSfxPresets, synthesizeLocalSfx } from './sfx_synth.mjs'

const DATA_DIR = getDataDir()
const PORT = Number(getEnv('MEDIA_API_PORT', '27613'))
const HOST = '127.0.0.1'
const DOUBAO_CDP_PORT = Number(getEnv('DOUBAO_CDP_PORT', '9226'))
const MODULE_DIR = path.dirname(fileURLToPath(import.meta.url))
const TASK_NEW_SOUND_PATH = path.join(MODULE_DIR, 'sounds', 'task_new.wav')
const TASK_SOUND_COOLDOWN_MS = 450
let lastTaskSoundAt = 0

function isTaskSoundEnabled() {
  if (process.env.WISHBOX_DISABLE_TASK_SOUND === '1') return false
  try {
    const raw = fs.readFileSync(path.join(DATA_DIR, 'config.json'), 'utf8')
    const cfg = JSON.parse(raw)
    if (cfg && cfg.taskSoundEnabled === false) return false
  } catch {
    // 配置缺失或无法读取时默认开启新任务提示音
  }
  return true
}

/** 收到新的有效生成任务时异步播放轻提示音，带短冷却防止并发批次叠音。 */
function playNewTaskSound() {
  if (process.platform !== 'darwin') return
  const now = Date.now()
  if (now - lastTaskSoundAt < TASK_SOUND_COOLDOWN_MS) return
  if (!isTaskSoundEnabled() || !fs.existsSync(TASK_NEW_SOUND_PATH)) return
  lastTaskSoundAt = now
  try {
    const child = spawn('/usr/bin/afplay', ['-v', '0.76', TASK_NEW_SOUND_PATH], {
      stdio: 'ignore',
      detached: true,
    })
    child.on('error', () => {})
    child.unref()
  } catch {
    // 提示音播放失败不影响生成任务主流程
  }
}

class SerialQueue {
  constructor() {
    this.tail = Promise.resolve()
    this.pending = 0
  }
  run(fn) {
    this.pending++
    const job = this.tail.then(fn, fn)
    // 重要：this.tail 必须吃掉 rejection（绝不能用未 catch 的 finally），否则任一任务抛错会导致 Node 22 unhandledRejection 退出！
    this.tail = job.then(
      () => { this.pending-- },
      () => { this.pending-- }
    )
    return job
  }
}

/** 按账号 ID 隔离的串行队列：同一账号严格串行防抢输入框，不同账号可真正并发执行。 */
const accountQueues = new Map()
function getAccountQueue(accountId = 'default') {
  const key = String(accountId || 'default')
  let q = accountQueues.get(key)
  if (!q) {
    q = new SerialQueue()
    accountQueues.set(key, q)
  }
  return q
}
/** 按账号记录最近业务活跃时间与回收前累计任务数，用于空闲自动休眠及按任务数/内存水位回收 WebContent 进程。 */
const accountIdleState = new Map()
const IDLE_SLEEP_MS = 60 * 1000
const IDLE_RECYCLE_MS = 120 * 1000
const BATCH_RECYCLE_TASK_THRESHOLD = 8
const BATCH_RECYCLE_IDLE_MS = 5 * 1000
const MEMORY_RECYCLE_BYTES = 900 * 1024 * 1024
const MEMORY_RECYCLE_IDLE_MS = 5 * 1000
const IDLE_SWEEP_INTERVAL_MS = 30 * 1000
const POST_TASK_SWEEP_DELAY_MS = 6 * 1000
const DISK_MAINT_INTERVAL_MS = 6 * 60 * 60 * 1000
const MAX_LOG_BYTES = 5 * 1024 * 1024
const KEEP_LOG_TAIL_BYTES = 1 * 1024 * 1024
const ORPHAN_RAW_MAX_AGE_MS = 30 * 60 * 1000
const API_OUT_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000
const API_OUT_KEEP_MIN = 50
const NIGHTWATCH_KEEP_DIRS = 20

let postTaskSweepTimer = null
function schedulePostTaskIdleSweep() {
  if (postTaskSweepTimer) clearTimeout(postTaskSweepTimer)
  postTaskSweepTimer = setTimeout(() => {
    postTaskSweepTimer = null
    void runIdleWorkerMaintenance()
  }, POST_TASK_SWEEP_DELAY_MS)
  postTaskSweepTimer.unref()
}

function runInAccountQueue(accountId, fn) {
  const key = String(accountId || 'default')
  const queue = getAccountQueue(key)
  return queue.run(async () => {
    try {
      return await fn()
    } finally {
      const prev = accountIdleState.get(key) || { lastActivityAt: 0, tasksSinceRecycle: 0, slept: false, recycled: false }
      accountIdleState.set(key, {
        lastActivityAt: Date.now(),
        tasksSinceRecycle: prev.tasksSinceRecycle + 1,
        slept: false,
        recycled: false,
      })
      if (queue.pending <= 1) {
        schedulePostTaskIdleSweep()
      }
    }
  })
}

function isExternalLockActive(accountId) {
  try {
    const lockPath = getAccountLockFile(accountId)
    if (!fs.existsSync(lockPath)) return false
    const raw = JSON.parse(fs.readFileSync(lockPath, 'utf8'))
    const pid = Number(raw?.pid || 0)
    if (!pid || pid === process.pid) return false
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

async function fetchLocalJson(url, timeoutMs = 2500) {
  const ac = new AbortController()
  const timer = setTimeout(() => ac.abort(), timeoutMs)
  try {
    const res = await fetch(url, { signal: ac.signal })
    if (!res.ok) return null
    return await res.json()
  } catch {
    return null
  } finally {
    clearTimeout(timer)
  }
}

let idleSweepRunning = false
async function runIdleWorkerMaintenance() {
  if (idleSweepRunning) return
  idleSweepRunning = true
  try {
    const pool = loadAccountPool()
    const now = Date.now()
    for (const acc of pool.accounts) {
      if (!acc?.enabled || !acc.cdpPort) continue
      if (acc.status === 'needs_verify' || acc.status === 'login_required') continue
      const key = String(acc.id || 'default')
      const queue = getAccountQueue(key)
      if (queue.pending > 0 || isExternalLockActive(key)) continue

      let st = accountIdleState.get(key)
      if (st?.recycled && (now - (st.lastCheckAt || st.lastActivityAt || 0)) < 5 * 60 * 1000) continue

      // 单次本地控制面查询即可同时确认内置浏览器身份、可见性、当前 URL 与真实物理内存占用
      const ctl = await fetchLocalJson(`http://127.0.0.1:${acc.cdpPort}/wishbox/control?action=status`, 1500)
      const session = ctl?.ok ? ctl.session : null
      if (!session || session.visible === true) continue

      const url = String(session.url || '').trim().toLowerCase()
      const isBlank = !url || url === 'about:blank'
      const memoryBytes = Number(ctl.memoryBytes || 0)

      if (st?.recycled) {
        if (isBlank) {
          accountIdleState.set(key, { ...st, lastCheckAt: now })
          continue
        }
        st = { lastActivityAt: now, tasksSinceRecycle: 0, slept: false, recycled: false, lastCheckAt: now }
        accountIdleState.set(key, st)
        continue
      }

      if (!st) {
        if (isBlank) continue
        // 网关重启后接管到仍停留在活跃页的工位，从首次巡检开始计算空闲时间
        st = { lastActivityAt: now, tasksSinceRecycle: 0, slept: false, recycled: false }
        accountIdleState.set(key, st)
        continue
      }

      const idleMs = now - st.lastActivityAt
      let action = ''
      let reason = ''
      if (!isBlank && memoryBytes >= MEMORY_RECYCLE_BYTES && idleMs >= MEMORY_RECYCLE_IDLE_MS) {
        action = 'recycle'
        reason = 'memory'
      } else if (!isBlank && st.tasksSinceRecycle >= BATCH_RECYCLE_TASK_THRESHOLD && idleMs >= BATCH_RECYCLE_IDLE_MS) {
        action = 'recycle'
        reason = 'batch'
      } else if (!isBlank && idleMs >= IDLE_SLEEP_MS) {
        action = 'sleep'
        reason = 'idle'
      } else if (isBlank && !st.recycled && idleMs >= IDLE_RECYCLE_MS) {
        action = 'recycle'
        reason = 'idle'
      }
      if (!action) continue

      await queue.run(async () => {
        if (queue.pending > 1 || isExternalLockActive(key)) return
        const latestAcc = loadAccountPool().accounts.find((a) => a.id === acc.id)
        if (!latestAcc || latestAcc.status === 'needs_verify' || latestAcc.status === 'login_required') return
        const resp = await fetchLocalJson(`http://127.0.0.1:${acc.cdpPort}/wishbox/control?action=${action}`, 6000)
        if (resp?.ok) {
          const cur = accountIdleState.get(key) || st
          const memoryMB = memoryBytes > 0 ? Math.round(memoryBytes / (1024 * 1024)) : null
          if (action === 'recycle' && resp.recycled) {
            accountIdleState.set(key, { ...cur, tasksSinceRecycle: 0, slept: true, recycled: true })
            invalidateHealthCache()
            appendServerLog({ event: 'worker_idle_recycled', reason, accountId: acc.id, cdpPort: acc.cdpPort, idleSec: Math.round(idleMs / 1000), ...(memoryMB != null ? { memoryMB } : {}) })
          } else if (action === 'sleep' && resp.slept) {
            accountIdleState.set(key, { ...cur, slept: true })
            invalidateHealthCache()
            appendServerLog({ event: 'worker_idle_slept', reason, accountId: acc.id, cdpPort: acc.cdpPort, idleSec: Math.round(idleMs / 1000), ...(memoryMB != null ? { memoryMB } : {}) })
          }
        }
      })
    }
  } catch {
    // 空闲回收失败不影响业务主流程
  } finally {
    idleSweepRunning = false
  }
}

function trimLogFileIfOversized(filePath) {
  try {
    const st = fs.statSync(filePath)
    if (!st.isFile() || st.size <= MAX_LOG_BYTES) return
    const fd = fs.openSync(filePath, 'r')
    try {
      const start = Math.max(0, st.size - KEEP_LOG_TAIL_BYTES)
      const len = st.size - start
      const buf = Buffer.alloc(len)
      fs.readSync(fd, buf, 0, len, start)
      const firstNl = buf.indexOf(0x0a)
      const trimmed = firstNl >= 0 && firstNl + 1 < buf.length ? buf.subarray(firstNl + 1) : buf
      fs.writeFileSync(filePath, trimmed)
    } finally {
      fs.closeSync(fd)
    }
  } catch {}
}

function runDiskMaintenance() {
  const now = Date.now()
  let removedRaw = 0
  let removedApiOut = 0
  let removedNightwatch = 0

  // 1) 清理超过 30 分钟的孤儿临时下载文件（正常情况下生成结束后已立即删除）
  try {
    const rawDir = path.join(DATA_DIR, 'doubao_raw')
    if (fs.existsSync(rawDir)) {
      for (const entry of fs.readdirSync(rawDir, { withFileTypes: true })) {
        if (!entry.isFile()) continue
        const full = path.join(rawDir, entry.name)
        try {
          const st = fs.statSync(full)
          if (now - st.mtimeMs >= ORPHAN_RAW_MAX_AGE_MS) {
            fs.rmSync(full, { force: true })
            removedRaw++
          }
        } catch {}
      }
    }
  } catch {}

  // 2) 默认输出目录 api_out 保留最近 50 个或 7 天内的文件（不影响调用方指定到项目目录的文件）
  try {
    const outDir = path.join(DATA_DIR, 'api_out')
    if (fs.existsSync(outDir)) {
      const mediaFiles = fs.readdirSync(outDir, { withFileTypes: true })
        .filter((e) => e.isFile() && !e.name.endsWith('.xml'))
        .map((e) => {
          const full = path.join(outDir, e.name)
          try { return { full, mtimeMs: fs.statSync(full).mtimeMs } } catch { return null }
        })
        .filter(Boolean)
        .sort((a, b) => b.mtimeMs - a.mtimeMs)
      for (const item of mediaFiles.slice(API_OUT_KEEP_MIN)) {
        if (now - item.mtimeMs < API_OUT_MAX_AGE_MS) continue
        try {
          fs.rmSync(item.full, { force: true })
          fs.rmSync(item.full.replace(/\.\w+$/, '.xml'), { force: true })
          removedApiOut++
        } catch {}
      }
    }
  } catch {}

  // 3) nightwatch 验证证据目录仅保留最近 20 次记录
  try {
    const nwDir = path.join(DATA_DIR, 'nightwatch')
    if (fs.existsSync(nwDir)) {
      const dirs = fs.readdirSync(nwDir, { withFileTypes: true })
        .filter((e) => e.isDirectory())
        .map((e) => {
          const full = path.join(nwDir, e.name)
          try { return { full, name: e.name, mtimeMs: fs.statSync(full).mtimeMs } } catch { return null }
        })
        .filter(Boolean)
        .sort((a, b) => b.mtimeMs - a.mtimeMs || b.name.localeCompare(a.name))
      for (const dir of dirs.slice(NIGHTWATCH_KEEP_DIRS)) {
        try {
          fs.rmSync(dir.full, { recursive: true, force: true })
          removedNightwatch++
        } catch {}
      }
    }
  } catch {}

  trimLogFileIfOversized(LOG_FILE)
  trimLogFileIfOversized(path.join(DATA_DIR, 'nightwatch.log'))

  if (removedRaw > 0 || removedApiOut > 0 || removedNightwatch > 0) {
    appendServerLog({ event: 'disk_maintenance', removedRaw, removedApiOut, removedNightwatch })
  }
}
function getPendingByAccount() {
  const out = {}
  for (const [id, q] of accountQueues.entries()) {
    if (q.pending > 0) out[id] = q.pending
  }
  return out
}
function getBusyAccountIds() {
  const set = new Set()
  for (const [id, q] of accountQueues.entries()) {
    if (q.pending > 0) set.add(id)
  }
  return set
}
function getTotalDoubaoPending() {
  let sum = 0
  for (const q of accountQueues.values()) sum += q.pending
  return sum
}
const stats = { startedAt: new Date().toISOString(), imagesOk: 0, videosOk: 0, audioOk: 0, speechOk: 0, errors: 0 }
const LOG_FILE = path.join(DATA_DIR, 'media_api_server.log')

let serverLogWrites = 0
function appendServerLog(obj) {
  try {
    fs.mkdirSync(path.dirname(LOG_FILE), { recursive: true })
    if (++serverLogWrites >= 50) {
      serverLogWrites = 0
      trimLogFileIfOversized(LOG_FILE)
    }
    fs.appendFileSync(LOG_FILE, JSON.stringify({ ts: new Date().toISOString(), ...obj }) + '\n', 'utf8')
  } catch {}
}

function sendJson(res, status, obj) {
  const body = JSON.stringify(obj, null, 2)
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Access-Control-Allow-Origin': '*',
    'Access-Control-Allow-Methods': 'GET,POST,OPTIONS',
    'Access-Control-Allow-Headers': 'Content-Type,Authorization',
  })
  res.end(body)
}

async function readJsonBody(req) {
  const chunks = []
  let total = 0
  for await (const c of req) {
    total += c.length
    if (total > 20 * 1024 * 1024) throw new Error('Request body too large (>20MB)')
    chunks.push(c)
  }
  const raw = Buffer.concat(chunks).toString('utf8').trim()
  if (!raw) return {}
  return JSON.parse(raw)
}

function defaultOutPath(prefix, ext) {
  const stamp = new Date().toISOString().replace(/[-:.TZ]/g, '').slice(0, 14)
  const rand = Math.random().toString(36).slice(2, 6)
  return path.join(DATA_DIR, 'api_out', `${prefix}_${stamp}_${rand}.${ext}`)
}

/** 跨工程路径解析：优先绝对路径，其次 body.workspace_root，其次存在的 DEFAULT_PROJECT_ROOT（对相对 assets/ 路径兜底），最后回退数据目录 */
function resolveCallerPath(p, workspaceRoot = '') {
  const raw = String(p || '').trim()
  if (!raw) return ''
  if (path.isAbsolute(raw)) return path.normalize(raw)
  if (workspaceRoot && fs.existsSync(workspaceRoot)) {
    return path.resolve(workspaceRoot, raw)
  }
  const defProj = getEnv('DEFAULT_PROJECT_ROOT', '').trim()
  if (defProj && fs.existsSync(defProj) && (/^(assets|scripts|\.tmp)[\\/]/i.test(raw) || fs.existsSync(path.resolve(defProj, raw)))) {
    return path.resolve(defProj, raw)
  }
  return path.resolve(DATA_DIR, raw)
}

async function runLocalSfx({ prompt = '', preset = '', out, seed = 42, pitch = 1.0, durationScale = 1.0 }) {
  const absOut = path.resolve(DATA_DIR, out)
  const meta = synthesizeLocalSfx({ prompt, preset, out: absOut, seed, pitch, durationScale })
  return {
    ...meta,
    provider: 'local-sfx',
    model: 'wonderbox-sfx-synth-v1',
    file: meta.file,
    absFile: meta.file,
  }
}

function inferRatioFromSize(size = '', ratio = '') {
  if (ratio) return ratio
  const m = String(size || '').match(/^(\d+)x(\d+)$/i)
  if (!m) return '1:1'
  const w = Number(m[1])
  const h = Number(m[2])
  if (!w || !h) return '1:1'
  const r = w / h
  if (Math.abs(r - 1) < 0.08) return '1:1'
  if (Math.abs(r - 16 / 9) < 0.12) return '16:9'
  if (Math.abs(r - 9 / 16) < 0.08) return '9:16'
  if (Math.abs(r - 4 / 3) < 0.1) return '4:3'
  if (Math.abs(r - 3 / 4) < 0.1) return '3:4'
  return '1:1'
}

const HEALTH_CACHE_TTL_MS = 25000
const HEALTH_CACHE_DEGRADED_TTL_MS = 5000
let healthCacheEntry = null
let healthInflightPromise = null

function invalidateHealthCache() {
  healthCacheEntry = null
}

function isTruthyQueryParam(url, name) {
  const raw = String(url?.searchParams?.get(name) || '').trim().toLowerCase()
  return raw === '1' || raw === 'true' || raw === 'yes'
}

function emptyDoubaoPoolState() {
  return {
    ok: true,
    strategy: 'round-robin',
    lastAccountId: '',
    summary: {
      total: 0,
      enabled: 0,
      online: 0,
      loggedIn: 0,
      healthy: 0,
      coolingDown: 0,
      exhausted: 0,
      needsVerify: 0,
      loginRequired: 0,
      totalPending: 0,
    },
    accounts: [],
  }
}

async function computeFullHealthPayload() {
  const pendingById = getPendingByAccount()
  const [doubaoAll, ark] = await Promise.all([
    getAllDoubaoStatuses({ pendingById }).catch((e) => ({
      primaryStatus: { ok: false, cdpAlive: false, port: DOUBAO_CDP_PORT, error: String(e?.message || e) },
      poolState: emptyDoubaoPoolState(),
      imageReady: false,
      readyCount: 0,
      imageRecoveryHint: String(e?.message || e),
    })),
    Promise.resolve(getArkStatus()),
  ])
  const doubao = doubaoAll.primaryStatus
  const imageReady = Boolean(doubaoAll.imageReady)
  const imageRecoveryHint = doubaoAll.imageRecoveryHint || null
  const payload = {
    ok: true,
    pid: process.pid,
    startedAt: stats.startedAt,
    service: 'wishbox-doubao-media-api',
    endpoint: `http://${HOST}:${PORT}`,
    imageReady,
    videoReady: imageReady,
    imageRecoveryHint,
    defaults: {
      imageProvider: 'doubao-cdp',
      videoProvider: 'doubao-cdp',
      videoModel: 'seedance-2.0-mini',
      audioProvider: ark.configured ? 'ark' : 'local-sfx',
      speechProvider: ark.voiceTtsConfigured ? 'tts2' : (ark.configured ? 'ark' : 'none'),
    },
    providers: {
      doubaoCdp: doubao,
      doubaoAccounts: doubaoAll.poolState,
      volcengineArk: ark,
      localSfx: { ok: true, presets: listSfxPresets().length, engine: 'native-js' },
      voicePresets: Object.keys(VOICE_PRESETS).length,
    },
    queue: { doubaoPending: getTotalDoubaoPending(), byAccount: pendingById },
    stats,
  }
  healthCacheEntry = { payload, at: Date.now() }
  return payload
}

async function handleHealth(url, res) {
  // 轻量探活模式：不连 CDP、不扫 ps，毫秒级返回网关存活与多账号池基本信息
  if (isTruthyQueryParam(url, 'fast')) {
    const pendingById = getPendingByAccount()
    let poolState
    try {
      poolState = getAccountPoolPublicState()
    } catch {
      poolState = emptyDoubaoPoolState()
    }
    const cached = healthCacheEntry?.payload || null
    const ark = cached?.providers?.volcengineArk || getArkStatus()
    const imageReady = cached ? Boolean(cached.imageReady) : false
    return sendJson(res, 200, {
      ok: true,
      fast: true,
      pid: process.pid,
      startedAt: stats.startedAt,
      service: 'wishbox-doubao-media-api',
      endpoint: `http://${HOST}:${PORT}`,
      imageReady,
      videoReady: imageReady,
      imageRecoveryHint: cached?.imageRecoveryHint ?? null,
      defaults: {
        imageProvider: 'doubao-cdp',
        videoProvider: 'doubao-cdp',
        videoModel: 'seedance-2.0-mini',
        audioProvider: ark.configured ? 'ark' : 'local-sfx',
        speechProvider: ark.voiceTtsConfigured ? 'tts2' : (ark.configured ? 'ark' : 'none'),
      },
      providers: {
        doubaoCdp: cached?.providers?.doubaoCdp || { ok: false, cdpAlive: false, port: DOUBAO_CDP_PORT, fast: true },
        doubaoAccounts: poolState,
        volcengineArk: ark,
        localSfx: { ok: true, presets: listSfxPresets().length, engine: 'native-js' },
        voicePresets: Object.keys(VOICE_PRESETS).length,
      },
      queue: { doubaoPending: getTotalDoubaoPending(), byAccount: pendingById },
      stats,
    })
  }

  const forceRefresh = isTruthyQueryParam(url, 'refresh') || isTruthyQueryParam(url, 'nocache')
  const cacheTtl = healthCacheEntry?.payload?.imageReady ? HEALTH_CACHE_TTL_MS : HEALTH_CACHE_DEGRADED_TTL_MS
  if (!forceRefresh && healthCacheEntry && (Date.now() - healthCacheEntry.at) < cacheTtl) {
    const pendingById = getPendingByAccount()
    return sendJson(res, 200, {
      ...healthCacheEntry.payload,
      cached: true,
      queue: { doubaoPending: getTotalDoubaoPending(), byAccount: pendingById },
      stats,
    })
  }

  // 并发合并 in-flight 完整探活请求，避免前端/告警线程/MCP 同时打爆 CDP 与事件循环
  const promise = forceRefresh
    ? computeFullHealthPayload()
    : (healthInflightPromise || (healthInflightPromise = computeFullHealthPayload().finally(() => {
        healthInflightPromise = null
      })))
  const payload = await promise
  sendJson(res, 200, payload)
}

function handleModels(res) {
  const now = Math.floor(Date.now() / 1000)
  const ark = getArkStatus()
  const models = [
    { id: 'doubao-seedream-5-5', object: 'model', created: now, owned_by: `doubao-cdp (isolated silent desktop port ${DOUBAO_CDP_PORT})`, type: 'image' },
    ...VIDEO_MODELS.map((m) => ({
      id: m.id,
      object: 'model',
      created: now,
      owned_by: `doubao-cdp (${m.tier === 'free' ? 'free' : 'upgrade required'})`,
      label: m.label,
      tier: m.tier,
      type: 'video',
    })),
    { id: 'doubao-seed-audio-1-5-261128', object: 'model', created: now, owned_by: 'volcengine-ark', type: 'audio+speech' },
    { id: 'doubao-seed-tts-3.0', object: 'model', created: now, owned_by: 'volcengine-openspeech', type: 'speech' },
    { id: 'seed-tts-2.0', object: 'model', created: now, owned_by: 'volcengine-openspeech', type: 'speech' },
    { id: 'wonderbox-sfx-synth-v1', object: 'model', created: now, owned_by: 'local-sfx', type: 'audio' },
  ]
  if (ark.imageEnabled) {
    models.splice(1, 0, { id: 'doubao-seedream-5-5-261028', object: 'model', created: now, owned_by: 'volcengine-ark', type: 'image' })
  }
  sendJson(res, 200, { object: 'list', data: models })
}

function handleDashboard(res) {
  const html = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>豆包本地媒体 API 网关 (127.0.0.1:${PORT})</title>
<style>
  :root { color-scheme: dark; }
  body { margin:0; font-family:"Microsoft YaHei UI",system-ui,sans-serif; background:#11131d; color:#eef0f8; padding:28px; }
  .wrap { max-width:860px; margin:0 auto; }
  h1 { margin:0 0 6px; font-size:22px; color:#f6d9ff; }
  .sub { color:#9aa3bd; font-size:13px; margin-bottom:20px; }
  .grid { display:grid; grid-template-columns:repeat(auto-fit,minmax(250px,1fr)); gap:14px; }
  .card { background:#1a1e2e; border:1px solid #2b324a; border-radius:12px; padding:16px; }
  .card h3 { margin:0 0 8px; font-size:14px; color:#c8d0ea; }
  .badge { display:inline-block; padding:3px 9px; border-radius:999px; font-size:12px; font-weight:600; }
  .ok { background:#163b2a; color:#6ee7b7; border:1px solid #236446; }
  .bad { background:#451a22; color:#fda4af; border:1px solid #7f1d2d; }
  .kv { font-size:12px; color:#a9b3cf; margin-top:8px; line-height:1.7; word-break:break-all; }
  pre { background:#0d1018; border:1px solid #252c42; border-radius:10px; padding:14px; font-size:12px; overflow:auto; max-height:360px; color:#cfe0ff; }
  button { background:#6d4aff; color:#fff; border:none; border-radius:8px; padding:8px 14px; cursor:pointer; font-size:13px; }
  button:hover { background:#7d5eff; }
  .bar { display:flex; align-items:center; justify-content:space-between; margin-bottom:14px; }
</style>
</head>
<body>
<div class="wrap">
  <div class="bar">
    <div>
      <h1>豆包本地媒体 API 网关（纯后台静默版）</h1>
      <div class="sub">Endpoint: http://${HOST}:${PORT} · 生图走独立隐藏桌面豆包工位 (CDP ${DOUBAO_CDP_PORT}，绝不打扰日常豆包) · 音频/语音走火山方舟 Seed-Audio-1.5</div>
    </div>
    <button onclick="load()">刷新状态</button>
  </div>
  <div class="grid" id="cards"></div>
  <h3 style="margin:20px 0 8px;font-size:14px;color:#c8d0ea;">完整 /v1/health JSON</h3>
  <pre id="raw">加载中...</pre>
</div>
<script>
async function load() {
  try {
    const r = await fetch('/v1/health');
    const d = await r.json();
    const dp = d.providers?.doubaoCdp || {};
    const da = d.providers?.doubaoAccounts || {};
    const ds = da.summary || {};
    const ak = d.providers?.volcengineArk || {};
    const cards = [
      { title:'豆包多账号生图池 (' + (ds.healthy ?? (dp.ready ? 1 : 0)) + '/' + (ds.total ?? 1) + ' 可用)', ok:!!d.imageReady, text: d.imageReady ? ('静默就绪 · ' + (da.strategy || 'round-robin')) : (ds.needsVerify > 0 ? '需手动验证' : (dp.ok ? '待登录' : '未启动')), kv:'在线/已登录: ' + (ds.online ?? (dp.ok?1:0)) + ' / ' + (ds.loggedIn ?? (dp.loggedIn?1:0)) + (ds.needsVerify ? (' · 待验证 ' + ds.needsVerify) : '') + '<br>模型: Seedream 5.5 (多号轮询 + 会话强绑定)' },
      { title:'本地媒体网关 (HTTP ${PORT})', ok:!!d.ok, text:'运行中', kv:'排队: ' + (d.queue?.doubaoPending||0) + '<br>计数: 图 ' + (d.stats?.imagesOk||0) + ' / 视 ' + (d.stats?.videosOk||0) + ' / 音 ' + (d.stats?.audioOk||0) + ' / 语 ' + (d.stats?.speechOk||0) },
      { title:'火山方舟音频/语音', ok:!!ak.configured, text: ak.configured ? ('已配置 · ' + (ak.keyPool?.healthy ?? 1) + '/' + (ak.keyPool?.total ?? 1) + ' 可用') : '未配置', kv:'模型: ' + (ak.audioModel||'-') + '<br>调度策略: ' + (ak.keyPool?.strategy || 'random') + ' (遇无额度自动切换)' }
    ];
    document.getElementById('cards').innerHTML = cards.map(c =>
      '<div class="card"><h3>' + c.title + '</h3><span class="badge ' + (c.ok?'ok':'bad') + '">' + c.text + '</span><div class="kv">' + c.kv + '</div></div>'
    ).join('');
    document.getElementById('raw').textContent = JSON.stringify(d, null, 2);
  } catch (e) {
    document.getElementById('raw').textContent = '读取失败: ' + e;
  }
}
load();
setInterval(() => { if (!document.hidden) load(); }, 10000);
document.addEventListener('visibilitychange', () => { if (!document.hidden) load(); });
</script>
</body>
</html>`
  res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
  res.end(html)
}

async function handleImageGeneration(req, res) {
  const body = await readJsonBody(req)
  const prompt = String(body.prompt || '').trim()
  if (!prompt) return sendJson(res, 400, { ok: false, error: 'prompt is required' })

  const providerReq = String(body.provider || 'auto').toLowerCase()
  const arkStatus = getArkStatus()
  const provider = providerReq === 'auto' ? 'doubao-cdp' : providerReq
  if (provider === 'ark' && !arkStatus.imageEnabled) {
    return sendJson(res, 400, {
      ok: false,
      error: `火山方舟云端生图未启用（默认走独立静默豆包工位 CDP ${DOUBAO_CDP_PORT} 免费生图）。请传 provider="doubao-cdp" 或省略 provider；如需云端生图请在「随心百宝 → 豆包媒体 → 方舟密钥池」开启开关。`,
    })
  }

  const conversationId = String(body.conversation_id || body.conversationId || '').trim()
  const accountId = String(body.account_id || body.accountId || '').trim()
  const hasExplicitBg = typeof body.transparent === 'boolean' || (body.background !== undefined && String(body.background).trim() !== '')
  const bgIntent = resolveTransparentIntent({
    prompt,
    transparent: typeof body.transparent === 'boolean' ? body.transparent : undefined,
    background: body.background,
  })
  const transparent = conversationId && !hasExplicitBg ? undefined : bgIntent.transparent
  const background = conversationId && !hasExplicitBg ? undefined : body.background
  const size = String(body.size || '')
  const ratio = conversationId && !size && !body.ratio ? '' : inferRatioFromSize(size, body.ratio || '')
  const callerRoot = String(body.workspace_root || body.base_dir || '').trim()
  const rawOut = body.output_path || body.out || ''
  const out = rawOut ? resolveCallerPath(rawOut, callerRoot) : defaultOutPath('img', 'png')
  const writeXml = body.urhox_srgb !== false
  const rawRefs = Array.isArray(body.refs) ? body.refs : (Array.isArray(body.image_paths) ? body.image_paths : [])
  const resolvedRawRefs = rawRefs.map((r) => (/^(https?:\/\/|data:)/i.test(String(r)) ? r : resolveCallerPath(r, callerRoot)))
  let refs = resolvedRawRefs
  if (resolvedRawRefs.length) {
    try {
      refs = prepareRefImagesForDoubao(resolvedRawRefs)
    } catch (e) {
      return sendJson(res, 400, { ok: false, errorCode: 'REF_PREPARE_FAILED', error: `参考图预处理失败: ${String(e?.message || e)}` })
    }
  }
  // 默认每次独立新对话，彻底杜绝豆包懒加载历史图错位与跨图参考污染；仅当显式 same_chat=true 或传 conversation_id 时复用
  const useSameChat = body.same_chat === true
  const useNewChat = conversationId ? false : (useSameChat ? false : (body.new_chat !== false))
  const autoRetryOnRefDrop = body.auto_retry_ref_drop !== false

  let result
  if (provider === 'ark') {
    playNewTaskSound()
    result = await generateArkImage({ prompt, out, size: size || '1024x1024', transparent: Boolean(transparent), refs, model: body.model || '', writeXml })
  } else if (provider === 'doubao-cdp' || provider === 'doubao') {
    playNewTaskSound()
    result = await runDoubaoImage({
      prompt,
      out,
      ratio,
      transparent,
      background,
      size,
      refs,
      timeout: Number(body.timeout_ms || 180000),
      newChat: useNewChat,
      sameChat: useSameChat,
      conversationId,
      accountId,
      autoRetryOnRefDrop,
      writeXml,
      runInAccountQueue,
      pendingById: getPendingByAccount(),
      busyAccountIds: getBusyAccountIds(),
    })
  } else {
    return sendJson(res, 400, { ok: false, error: `Unknown image provider: ${provider}` })
  }

  stats.imagesOk++
  appendServerLog({
    event: 'image_ok',
    provider: result.provider,
    model: result.model,
    accountId: result.accountId || null,
    accountLabel: result.accountLabel || '',
    cdpPort: result.cdpPort || null,
    ...(result.failoverCount ? { failoverCount: result.failoverCount, failoverHistory: result.failoverHistory } : {}),
    ...(result.autoRecovered ? { autoRecovered: true, autoRecoveryReason: result.autoRecoveryReason || 'retry' } : {}),
    seconds: result.seconds,
    conversationId: result.conversationId || null,
    file: result.absFile || result.file,
    hasAlpha: Boolean(result.hasAlpha),
  })
  const item = {
    file: result.file,
    width: result.width,
    height: result.height,
    mode: result.mode,
    hasAlpha: result.hasAlpha,
    backgroundMode: result.backgroundMode,
    transparentSource: result.transparentSource,
  }
  if (body.response_format === 'b64_json') item.b64_json = fs.readFileSync(result.absFile).toString('base64')
  sendJson(res, 200, {
    ok: true,
    created: Math.floor(Date.now() / 1000),
    provider: result.provider,
    model: result.model,
    accountId: result.accountId || null,
    accountLabel: result.accountLabel || '',
    cdpPort: result.cdpPort || null,
    failoverCount: result.failoverCount || 0,
    seconds: result.seconds,
    conversationId: result.conversationId || null,
    conversationTitle: result.conversationTitle || '',
    assistantReply: result.assistantReply || '',
    followUp: result.followUp || null,
    turnCount: result.turnCount || 1,
    autoRecovered: Boolean(result.autoRecovered),
    canContinue: Boolean(result.conversationId),
    data: [item],
    meta: result,
  })
}

async function handleVideoGeneration(req, res, { forceDownloadExisting = false } = {}) {
  const body = await readJsonBody(req)
  const downloadExisting = forceDownloadExisting || body.download_existing === true || body.downloadExisting === true
  const waitIfRendering = body.wait_if_rendering !== false && body.waitIfRendering !== false
  const prompt = String(body.prompt || '').trim()
  const conversationId = String(body.conversation_id || body.conversationId || '').trim()

  if (downloadExisting) {
    if (!conversationId) {
      return sendJson(res, 400, { ok: false, errorCode: 'MISSING_CONVERSATION_ID', error: 'conversation_id is required when download_existing=true' })
    }
  } else if (!prompt) {
    return sendJson(res, 400, { ok: false, errorCode: 'MISSING_PROMPT', error: 'prompt is required' })
  }

  const providerReq = String(body.provider || 'auto').toLowerCase()
  const provider = providerReq === 'auto' ? 'doubao-cdp' : providerReq
  if (provider !== 'doubao-cdp' && provider !== 'doubao') {
    return sendJson(res, 400, { ok: false, errorCode: 'INVALID_ARGUMENT', error: `Unknown video provider: ${provider} (expected auto|doubao-cdp)` })
  }

  const accountId = String(body.account_id || body.accountId || '').trim()
  const model = String(body.model || 'auto').trim() || 'auto'
  const ratio = String(body.ratio || '').trim()
  const rawDuration = body.duration_seconds !== undefined
    ? body.duration_seconds
    : (body.duration !== undefined ? body.duration : body.durationSec)
  const durationSec = rawDuration !== undefined && rawDuration !== null && String(rawDuration).trim() !== ''
    ? rawDuration
    : null
  const callerRoot = String(body.workspace_root || body.base_dir || '').trim()
  const rawOut = body.output_path || body.out || ''
  const out = rawOut
    ? resolveCallerPath(rawOut, callerRoot)
    : defaultOutPath(downloadExisting ? 'vid_fetch' : 'vid', 'mp4')
  const rawRefs = downloadExisting
    ? []
    : (Array.isArray(body.refs) ? body.refs : (Array.isArray(body.image_paths) ? body.image_paths : []))
  const resolvedRawRefs = rawRefs.map((r) => (/^(https?:\/\/|data:)/i.test(String(r)) ? r : resolveCallerPath(r, callerRoot)))
  let refs = resolvedRawRefs
  if (resolvedRawRefs.length) {
    try {
      refs = prepareRefImagesForDoubao(resolvedRawRefs)
    } catch (e) {
      return sendJson(res, 400, { ok: false, errorCode: 'REF_PREPARE_FAILED', error: `参考图预处理失败: ${String(e?.message || e)}` })
    }
  }
  const useSameChat = body.same_chat === true
  const useNewChat = conversationId ? false : (useSameChat ? false : (body.new_chat !== false))
  const autoConfirm = body.auto_confirm !== false
  const preferUnwatermarked = body.prefer_unwatermarked !== false
  const autoRetryOnRefDrop = body.auto_retry_ref_drop !== false
  const timeout = Number(body.timeout_ms || 360000)

  if (!downloadExisting) playNewTaskSound()

  const result = downloadExisting
    ? await fetchDoubaoVideo({
        conversationId,
        out,
        accountId,
        preferUnwatermarked,
        waitIfRendering,
        timeout,
        runInAccountQueue,
        busyAccountIds: getBusyAccountIds(),
      })
    : await runDoubaoVideo({
        prompt,
        out,
        model,
        ratio,
        durationSec,
        refs,
        autoConfirm,
        preferUnwatermarked,
        downloadExisting: false,
        waitIfRendering,
        timeout,
        newChat: useNewChat,
        sameChat: useSameChat,
        conversationId,
        accountId,
        autoRetryOnRefDrop,
        runInAccountQueue,
        pendingById: getPendingByAccount(),
        busyAccountIds: getBusyAccountIds(),
      })

  if (result.status !== 'awaiting_confirmation') {
    stats.videosOk++
    appendServerLog({
      event: 'video_ok',
      provider: result.provider,
      model: result.model,
      modelLabel: result.modelLabel || '',
      accountId: result.accountId || null,
      accountLabel: result.accountLabel || '',
      cdpPort: result.cdpPort || null,
      ...(result.fetchedExisting ? { fetchedExisting: true, waitedForRender: Boolean(result.waitedForRender) } : {}),
      ...(result.failoverCount ? { failoverCount: result.failoverCount, failoverHistory: result.failoverHistory } : {}),
      ...(result.autoConfirmed ? { autoConfirmed: true } : {}),
      ...(result.autoRecovered ? { autoRecovered: true, autoRecoveryReason: result.autoRecoveryReason || 'retry' } : {}),
      width: result.width || 0,
      height: result.height || 0,
      durationSec: result.durationSec || null,
      bytes: result.bytes || 0,
      unwatermarked: Boolean(result.unwatermarked),
      seconds: result.seconds,
      conversationId: result.conversationId || null,
      file: result.absFile || result.file,
    })
  } else {
    appendServerLog({
      event: 'video_awaiting_confirm',
      provider: result.provider,
      model: result.model,
      modelLabel: result.modelLabel || '',
      accountId: result.accountId || null,
      accountLabel: result.accountLabel || '',
      cdpPort: result.cdpPort || null,
      seconds: result.seconds,
      conversationId: result.conversationId || null,
    })
  }

  const data = result.absFile
    ? [{
        file: result.file,
        width: result.width,
        height: result.height,
        duration_seconds: result.durationSec,
        bytes: result.bytes,
        unwatermarked: result.unwatermarked,
        ratio: result.ratio,
        cover_url: result.coverUrl,
      }]
    : []
  sendJson(res, 200, {
    ok: true,
    created: Math.floor(Date.now() / 1000),
    ...(result.status ? { status: result.status } : {}),
    ...(result.fetchedExisting ? { fetchedExisting: true, waitedForRender: Boolean(result.waitedForRender) } : {}),
    kind: result.kind || 'video',
    provider: result.provider,
    model: result.model,
    modelLabel: result.modelLabel || '',
    accountId: result.accountId || null,
    accountLabel: result.accountLabel || '',
    cdpPort: result.cdpPort || null,
    failoverCount: result.failoverCount || 0,
    seconds: result.seconds,
    conversationId: result.conversationId || null,
    conversationTitle: result.conversationTitle || '',
    assistantReply: result.assistantReply || '',
    followUp: result.followUp || null,
    turnCount: result.turnCount || 1,
    autoConfirmed: Boolean(result.autoConfirmed),
    autoRecovered: Boolean(result.autoRecovered),
    canContinue: Boolean(result.conversationId),
    data,
    meta: result,
  })
}

async function handleDoubaoContinue(req, res) {
  const body = await readJsonBody(req)
  const conversationId = String(body.conversation_id || body.conversationId || '').trim()
  const accountId = String(body.account_id || body.accountId || '').trim()
  const prompt = String(body.prompt || body.message || '').trim()
  if (!conversationId) return sendJson(res, 400, { ok: false, errorCode: 'MISSING_CONVERSATION_ID', error: 'conversation_id is required' })
  if (!prompt) return sendJson(res, 400, { ok: false, errorCode: 'MISSING_PROMPT', error: 'prompt is required' })

  const expectVideo = body.expect_video === true
  const expectImage = expectVideo ? false : (body.expect_image !== false)
  const callerRoot = String(body.workspace_root || body.base_dir || '').trim()
  const rawOut = body.output_path || body.out || ''
  const out = rawOut
    ? resolveCallerPath(rawOut, callerRoot)
    : (expectVideo ? defaultOutPath('cont_vid', 'mp4') : (expectImage ? defaultOutPath('cont', 'png') : ''))
  const size = String(body.size || '')
  const ratio = expectVideo
    ? String(body.ratio || '').trim()
    : (size || body.ratio ? inferRatioFromSize(size, body.ratio || '') : '')
  const rawDuration = body.duration_seconds !== undefined
    ? body.duration_seconds
    : (body.duration !== undefined ? body.duration : body.durationSec)
  const durationSec = rawDuration !== undefined && rawDuration !== null && String(rawDuration).trim() !== ''
    ? rawDuration
    : null
  const writeXml = body.urhox_srgb === true
  const rawRefs = Array.isArray(body.refs) ? body.refs : (Array.isArray(body.image_paths) ? body.image_paths : [])
  const resolvedRawRefs = rawRefs.map((r) => (/^(https?:\/\/|data:)/i.test(String(r)) ? r : resolveCallerPath(r, callerRoot)))
  let refs = resolvedRawRefs
  if (resolvedRawRefs.length) {
    try {
      refs = prepareRefImagesForDoubao(resolvedRawRefs)
    } catch (e) {
      return sendJson(res, 400, { ok: false, errorCode: 'REF_PREPARE_FAILED', error: `参考图预处理失败: ${String(e?.message || e)}` })
    }
  }

  if (expectImage || expectVideo) playNewTaskSound()

  const result = await continueDoubaoConversation({
    conversationId,
    accountId,
    prompt,
    out,
    expectImage,
    expectVideo,
    model: String(body.model || 'auto'),
    ratio,
    durationSec,
    autoConfirm: body.auto_confirm !== false,
    preferUnwatermarked: body.prefer_unwatermarked !== false,
    transparent: typeof body.transparent === 'boolean' ? body.transparent : undefined,
    background: body.background,
    size,
    refs,
    timeout: Number(body.timeout_ms || (expectVideo ? 360000 : 180000)),
    autoRetryOnRefDrop: body.auto_retry_ref_drop !== false,
    writeXml,
    runInAccountQueue,
    busyAccountIds: getBusyAccountIds(),
  })

  if (result.absFile) {
    if (expectVideo || result.kind === 'video') stats.videosOk++
    else stats.imagesOk++
  }
  appendServerLog({
    event: expectVideo && result.absFile ? 'video_ok' : 'continue_ok',
    ...(expectVideo ? {
      model: result.model,
      modelLabel: result.modelLabel || '',
      width: result.width || 0,
      height: result.height || 0,
      durationSec: result.durationSec || null,
      unwatermarked: Boolean(result.unwatermarked),
    } : {}),
    accountId: result.accountId || null,
    accountLabel: result.accountLabel || '',
    cdpPort: result.cdpPort || null,
    conversationId: result.conversationId || conversationId,
    seconds: result.seconds,
    file: result.absFile || result.file || '',
  })
  sendJson(res, 200, {
    ok: true,
    created: Math.floor(Date.now() / 1000),
    ...result,
    ...(result.absFile ? {
      data: [expectVideo || result.kind === 'video'
        ? {
            file: result.file,
            width: result.width,
            height: result.height,
            duration_seconds: result.durationSec,
            bytes: result.bytes,
            unwatermarked: result.unwatermarked,
            ratio: result.ratio,
            cover_url: result.coverUrl,
          }
        : {
            file: result.file,
            width: result.width,
            height: result.height,
            mode: result.mode,
            hasAlpha: result.hasAlpha,
            backgroundMode: result.backgroundMode,
            transparentSource: result.transparentSource,
          }],
    } : {}),
    meta: result,
  })
}

async function handleDoubaoConversations(url, res) {
  const limit = Number(url.searchParams.get('limit') || 30)
  const accountId = String(url.searchParams.get('account_id') || url.searchParams.get('accountId') || '').trim()
  const includeLiveSidebar = url.searchParams.get('live') !== '0'
  const result = await listDoubaoConversations({
    limit,
    includeLiveSidebar,
    accountId,
    busyAccountIds: getBusyAccountIds(),
  })
  sendJson(res, 200, result)
}

async function handleDoubaoConversationRead(url, res) {
  const id = String(url.searchParams.get('id') || url.searchParams.get('conversation_id') || '').trim()
  const accountId = String(url.searchParams.get('account_id') || url.searchParams.get('accountId') || '').trim()
  const lastTurns = Number(url.searchParams.get('turns') || 6)
  const result = await readDoubaoConversation({
    conversationId: id,
    accountId,
    lastTurns,
    runInAccountQueue,
    busyAccountIds: getBusyAccountIds(),
  })
  sendJson(res, 200, result)
}

async function handleAudioGeneration(req, res) {
  const body = await readJsonBody(req)
  const prompt = String(body.prompt || body.input || '').trim()
  const preset = String(body.preset || '').trim()
  if (!prompt && !preset) return sendJson(res, 400, { ok: false, error: 'prompt (or preset) is required' })

  const kind = String(body.kind || body.type || 'auto').toLowerCase()
  const arkStatus = getArkStatus()
  const providerReq = String(body.provider || 'auto').toLowerCase()
  const provider = providerReq === 'auto' ? (arkStatus.configured ? 'ark' : 'local-sfx') : providerReq

  const fmt = String(body.output_format || body.format || 'ogg').toLowerCase().replace(/^\./, '')
  const callerRoot = String(body.workspace_root || body.base_dir || '').trim()
  const rawOut = body.output_path || body.out || ''
  const out = rawOut ? resolveCallerPath(rawOut, callerRoot) : defaultOutPath(kind === 'sfx' ? 'sfx' : 'bgm', fmt)

  let result
  if (provider === 'ark') {
    playNewTaskSound()
    result = await generateArkAudio({
      prompt,
      out,
      kind,
      durationSec: Number(body.duration_seconds || body.duration || 0),
      instrumental: body.instrumental !== false,
      model: body.model || '',
      sampleRate: Number(body.sample_rate || 44100),
      loudnessRate: Number(body.loudness_rate || 0),
      pitchRate: Number(body.pitch_rate || 0),
      speechRate: Number(body.speech_rate || 0),
      watermark: Boolean(body.watermark),
      lufs: body.lufs !== undefined ? Number(body.lufs) : null,
      loopCrossfadeSec: Number(body.loop_crossfade || 0),
      trimSec: Number(body.trim_seconds || 0),
      timeoutMs: Number(body.timeout_ms || 180000),
    })
  } else if (provider === 'local-sfx' || provider === 'local') {
    playNewTaskSound()
    result = await runLocalSfx({ prompt, preset, out, seed: Number(body.seed || 42), pitch: Number(body.pitch || 1.0), durationScale: Number(body.duration_scale || 1.0) })
  } else {
    return sendJson(res, 400, { ok: false, error: `Unknown audio provider: ${provider}` })
  }

  stats.audioOk++
  appendServerLog({
    event: 'audio_ok',
    provider: result.provider,
    model: result.model,
    seconds: result.seconds || 0,
    durationSec: result.durationSec || 0,
    file: result.absFile || result.file,
  })
  const item = { file: result.file, duration_seconds: result.durationSec, sample_rate: result.sampleRate, channels: result.channels, bytes: result.bytes }
  if (body.response_format === 'b64_json') item.b64_json = fs.readFileSync(result.absFile).toString('base64')
  sendJson(res, 200, { ok: true, created: Math.floor(Date.now() / 1000), provider: result.provider, model: result.model, seconds: result.seconds || 0, data: [item], meta: result })
}

async function handleSpeechGeneration(req, res) {
  const body = await readJsonBody(req)
  const text = String(body.input || body.text || body.prompt || '').trim()
  if (!text) return sendJson(res, 400, { ok: false, error: 'input (or text) is required' })

  const arkStatus = getArkStatus()
  const providerReq = String(body.provider || 'auto').toLowerCase()
  const provider = providerReq === 'auto'
    ? (arkStatus.voiceTtsConfigured ? 'tts2' : 'ark')
    : providerReq

  const voice = String(body.voice || 'atelier_host')
  const emotion = String(body.emotion || '')
  const fmt = String(body.output_format || body.response_format_audio || 'ogg').toLowerCase().replace(/^\./, '')
  const callerRoot = String(body.workspace_root || body.base_dir || '').trim()
  const rawOut = body.output_path || body.out || ''
  const out = rawOut ? resolveCallerPath(rawOut, callerRoot) : defaultOutPath(`vo_${voice}`, fmt)
  const lufs = body.lufs !== undefined ? Number(body.lufs) : -12

  let result
  if (provider === 'tts3' || provider === 'tts2') {
    playNewTaskSound()
    result = await generateOpenSpeechTTS({
      text,
      out,
      voice,
      version: provider,
      emotion,
      speed: Number(body.speed || 1.0),
      pitch: Number(body.pitch || 0),
      lufs,
      timeoutMs: Number(body.timeout_ms || 60000),
    })
  } else if (provider === 'ark') {
    playNewTaskSound()
    result = await generateArkSpeech({
      text,
      out,
      voice,
      emotion,
      speechRate: Number(body.speech_rate || 0),
      pitchRate: Number(body.pitch_rate || body.pitch || 0),
      loudnessRate: Number(body.loudness_rate || 0),
      lufs,
      watermark: Boolean(body.watermark),
      model: body.model || '',
      timeoutMs: Number(body.timeout_ms || 120000),
    })
  } else {
    return sendJson(res, 400, { ok: false, error: `Unknown speech provider: ${provider} (expected auto|ark|tts2|tts3)` })
  }

  stats.speechOk++
  appendServerLog({
    event: 'speech_ok',
    provider: result.provider,
    model: result.model,
    voice: result.voicePreset,
    seconds: result.seconds || 0,
    durationSec: result.durationSec || 0,
    file: result.absFile || result.file,
  })
  const item = {
    file: result.file,
    voice: result.voicePreset,
    speaker_id: result.speakerId,
    duration_seconds: result.durationSec,
    sample_rate: result.sampleRate,
    channels: result.channels,
    bytes: result.bytes,
  }
  if (body.response_format === 'b64_json') item.b64_json = fs.readFileSync(result.absFile).toString('base64')
  sendJson(res, 200, { ok: true, created: Math.floor(Date.now() / 1000), provider: result.provider, model: result.model, seconds: result.seconds || 0, data: [item], meta: result })
}

const server = http.createServer(async (req, res) => {
  try {
    if (req.method === 'OPTIONS') {
      res.writeHead(204, {
        'Access-Control-Allow-Origin': '*',
        'Access-Control-Allow-Methods': 'GET,POST,OPTIONS',
        'Access-Control-Allow-Headers': 'Content-Type,Authorization',
      })
      res.end()
      return
    }
    const url = new URL(req.url || '/', `http://${HOST}:${PORT}`)
    if (req.method === 'GET' && url.pathname === '/') {
      return handleDashboard(res)
    }
    if (req.method === 'GET' && (url.pathname === '/v1/health' || url.pathname === '/health')) {
      return await handleHealth(url, res)
    }
    if (req.method === 'GET' && url.pathname === '/v1/models') {
      return handleModels(res)
    }
    if (req.method === 'GET' && url.pathname === '/v1/audio/voices') {
      return sendJson(res, 200, { ok: true, voices: VOICE_PRESETS })
    }
    if (req.method === 'GET' && url.pathname === '/v1/sfx/presets') {
      return sendJson(res, 200, { ok: true, presets: listSfxPresets() })
    }
    if (req.method === 'GET' && url.pathname === '/v1/ark/keys') {
      return sendJson(res, 200, getArkPoolPublicState())
    }
    if (req.method === 'POST' && url.pathname === '/v1/ark/keys') {
      const body = await readJsonBody(req)
      const items = Array.isArray(body.items) ? body.items : [{ label: body.label || '', apiKey: body.apiKey || body.key || '' }]
      invalidateHealthCache()
      return sendJson(res, 200, addArkKeys(items))
    }
    if (req.method === 'POST' && url.pathname === '/v1/ark/keys/update') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, updateArkKey({
        id: body.id,
        label: body.label,
        enabled: body.enabled,
        apiKey: body.apiKey || body.key,
        volcAccessKey: body.volcAccessKey ?? body.volc_access_key,
        volcSecretKey: body.volcSecretKey ?? body.volc_secret_key,
        volcRegion: body.volcRegion ?? body.volc_region,
        clearBillingCreds: Boolean(body.clearBillingCreds ?? body.clear_billing_creds),
        manualLimits: body.manualLimits ?? body.manual_limits,
        resetLocalUsage: Boolean(body.resetLocalUsage ?? body.reset_local_usage),
      }))
    }
    if (req.method === 'POST' && url.pathname === '/v1/ark/keys/delete') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, deleteArkKey(body.id))
    }
    if (req.method === 'POST' && url.pathname === '/v1/ark/keys/strategy') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, setArkStrategy(body.strategy))
    }
    if (req.method === 'POST' && url.pathname === '/v1/ark/keys/refresh-config') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, setArkAutoRefreshInterval(body.intervalSec ?? body.interval_sec ?? body.autoRefreshIntervalSec))
    }
    if (req.method === 'POST' && url.pathname === '/v1/ark/keys/reset') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, resetArkKeyCooldown({ id: body.id || '', all: Boolean(body.all || !body.id) }))
    }
    if (req.method === 'POST' && url.pathname === '/v1/ark/keys/test') {
      const body = await readJsonBody(req)
      const result = await testArkKeys({ id: body.id || '', all: Boolean(body.all || !body.id) })
      invalidateHealthCache()
      return sendJson(res, 200, result)
    }
    if (req.method === 'POST' && url.pathname === '/v1/ark/keys/quota') {
      const body = await readJsonBody(req)
      const result = await refreshArkKeysQuota({
        id: body.id || '',
        all: Boolean(body.all || !body.id),
        onlyEnabled: !body.id,
      })
      invalidateHealthCache()
      return sendJson(res, 200, result)
    }
    if (req.method === 'GET' && url.pathname === '/v1/doubao/accounts') {
      const live = await getAllDoubaoStatuses({ pendingById: getPendingByAccount() })
      return sendJson(res, 200, live.poolState)
    }
    if (req.method === 'POST' && url.pathname === '/v1/doubao/accounts') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, addDoubaoAccount({ label: body.label || '', cdpPort: body.cdpPort ?? body.cdp_port, enabled: body.enabled !== false }))
    }
    if (req.method === 'POST' && url.pathname === '/v1/doubao/accounts/update') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, updateDoubaoAccount({
        id: body.id,
        label: body.label,
        enabled: body.enabled,
        cdpPort: body.cdpPort ?? body.cdp_port,
        dailyQuotaLimit: body.dailyQuotaLimit !== undefined ? body.dailyQuotaLimit : body.daily_quota_limit,
        resetDailyUsed: Boolean(body.resetDailyUsed ?? body.reset_daily_used),
      }))
    }
    if (req.method === 'POST' && url.pathname === '/v1/doubao/accounts/delete') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, deleteDoubaoAccount(body.id))
    }
    if (req.method === 'POST' && url.pathname === '/v1/doubao/accounts/strategy') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, setAccountPoolStrategy(body.strategy))
    }
    if (req.method === 'POST' && url.pathname === '/v1/doubao/accounts/refresh-config') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, setAccountAutoRefreshInterval(body.intervalSec ?? body.interval_sec ?? body.autoRefreshIntervalSec))
    }
    if (req.method === 'POST' && url.pathname === '/v1/doubao/accounts/refresh') {
      const body = await readJsonBody(req)
      const result = await refreshDoubaoAccountPool({
        id: body.id || '',
        pendingById: getPendingByAccount(),
        onlyEnabled: !body.id,
      })
      invalidateHealthCache()
      return sendJson(res, 200, result)
    }
    if (req.method === 'POST' && url.pathname === '/v1/doubao/accounts/reset') {
      const body = await readJsonBody(req)
      invalidateHealthCache()
      return sendJson(res, 200, resetAccountCooldown({ id: body.id || '', all: Boolean(body.all || !body.id) }))
    }
    // ---- Nightwatch 人机验证设置 ----
    if (req.method === 'GET' && url.pathname === '/v1/nightwatch/config') {
      return sendJson(res, 200, readSettings())
    }
    if (req.method === 'POST' && url.pathname === '/v1/nightwatch/config') {
      let body = {}
      try {
        body = (await readJsonBody(req)) || {}
      } catch (e) {
        return sendJson(res, 400, { ok: false, error: `请求体不是合法 JSON：${String(e?.message || e)}` })
      }
      try {
        return sendJson(res, 200, writeSettings(body))
      } catch (e) {
        return sendJson(res, 500, { ok: false, error: `写入配置失败：${String(e?.message || e)}` })
      }
    }
    if (req.method === 'POST' && url.pathname === '/v1/nightwatch/models') {
      let body = {}
      try {
        body = (await readJsonBody(req)) || {}
      } catch (e) {
        return sendJson(res, 400, { ok: false, error: `请求体不是合法 JSON：${String(e?.message || e)}`, models: [], attempts: [] })
      }
      try {
        const liveAi = readLiveAiConfig(body)
        const result = await discoverModels({
          baseUrl: liveAi.baseUrl,
          apiKey: liveAi.apiKey,
          protocol: liveAi.protocol,
          timeoutMs: liveAi.timeoutMs,
        })
        return sendJson(res, 200, result)
      } catch (e) {
        return sendJson(res, 200, { ok: false, error: `获取模型失败：${String(e?.message || e)}`, models: [], attempts: [] })
      }
    }
    // ---- 验证日志（每次验证的证据包）----
    if (req.method === 'GET' && url.pathname === '/v1/nightwatch/traces') {
      const limit = Number(url.searchParams.get('limit') || 50)
      return sendJson(res, 200, listTraces({ limit: Math.max(1, Math.min(200, limit)) }))
    }
    if (req.method === 'GET' && url.pathname === '/v1/nightwatch/trace') {
      return sendJson(res, 200, readTrace(url.searchParams.get('id') || ''))
    }
    if (req.method === 'GET' && url.pathname === '/v1/nightwatch/trace-shot') {
      return sendJson(
        res,
        200,
        readTraceShot(url.searchParams.get('id') || '', url.searchParams.get('file') || ''),
      )
    }
    if (req.method === 'GET' && url.pathname === '/v1/nightwatch/log') {
      // 原始 NDJSON 日志尾部，方便直接看
      try {
        const fsMod = await import('node:fs')
        const pathMod = await import('node:path')
        const p = pathMod.join(getDataDir(), 'nightwatch.log')
        const raw = fsMod.existsSync(p) ? fsMod.readFileSync(p, 'utf8') : ''
        const lines = raw.trim().split('\n').filter(Boolean).slice(-Number(url.searchParams.get('lines') || 200))
        return sendJson(res, 200, { ok: true, lines })
      } catch (e) {
        return sendJson(res, 200, { ok: false, error: String(e?.message || e) })
      }
    }
    if (req.method === 'POST' && url.pathname === '/v1/nightwatch/test') {
      // 支持直接传入当前表单草稿测试（未传新 key 时自动复用已保存密钥）
      let body = {}
      try {
        body = (await readJsonBody(req)) || {}
      } catch (e) {
        return sendJson(res, 400, { ok: false, error: `请求体不是合法 JSON：${String(e?.message || e)}` })
      }
      try {
        const liveAi = readLiveAiConfig({ ...body, maxTokens: 64, temperature: 0 })
        const probeModel = typeof body.targetModel === 'string' && body.targetModel.trim() ? body.targetModel.trim() : ''
        if (!liveAi.baseUrl || (!probeModel && !liveAi.model && !liveAi.fallbackModels.length)) {
          return sendJson(res, 200, { ok: false, error: '请先填写接口地址并选择或输入模型名' })
        }
        const { createVisionClient } = await import('./nightwatch/lib/vision.mjs')
        const client = createVisionClient({
          getConfig: () => ({ ai: liveAi }),
          logger: { info() {}, warn() {}, error() {}, debug() {} },
        })
        const r = await client.testConnection({
          model: probeModel,
          singleModelOnly: Boolean(body.singleModelOnly || probeModel),
        })
        return sendJson(res, 200, {
          ok: Boolean(r?.ok),
          status: r?.status ?? 0,
          elapsedMs: r?.elapsedMs ?? 0,
          model: r?.model || probeModel || liveAi.model,
          protocol: r?.protocol || liveAi.protocol,
          endpointUrl: r?.endpointUrl || '',
          fallbackUsed: Boolean(r?.fallbackUsed),
          attemptedModels: Array.isArray(r?.attemptedModels) ? r.attemptedModels : [],
          reply: r?.reply ?? null,
          error: r?.ok ? null : r?.error || '未知错误',
        })
      } catch (e) {
        return sendJson(res, 200, { ok: false, error: `测试失败：${String(e?.message || e)}` })
      }
    }
    if (req.method === 'POST' && url.pathname === '/v1/nightwatch/mock-verify') {
      // 模拟验证：往指定工位页面注入一个假的九宫格弹窗，完整演练
      // "截图 → AI 识别 → 点选 → 提交 → 复检 → HUD" 整条链路。不碰真实账号状态。
      let body = {}
      try {
        body = (await readJsonBody(req)) || {}
      } catch (e) {
        return sendJson(res, 400, { ok: false, error: `请求体不是合法 JSON：${String(e?.message || e)}` })
      }
      try {
        const pool = loadAccountPool()
        const accounts = Array.isArray(pool?.accounts) ? pool.accounts : []
        let target = null
        if (body.accountId) target = accounts.find((a) => a.id === body.accountId)
        if (!target && body.cdpPort) target = accounts.find((a) => Number(a.cdpPort) === Number(body.cdpPort))
        if (!target) target = accounts.find((a) => a.enabled !== false && Number(a.cdpPort) > 0)
        if (!target) return sendJson(res, 200, { ok: false, error: '没有可用工位账号（先在工位里登录并启用账号）' })
        const { runMockVerification } = await import('./nightwatch/mock_challenge.mjs')
        const result = await runMockVerification({
          cdpPort: Number(target.cdpPort), accountId: target.id,
          log: (level, message, data) => console.log(`[mock-verify][${level}] ${message}`),
        })
        return sendJson(res, 200, { ok: Boolean(result?.passed), ...result })
      } catch (e) {
        return sendJson(res, 200, { ok: false, error: `模拟验证失败：${String(e?.message || e)}` })
      }
    }
    if (req.method === 'POST' && url.pathname === '/v1/images/generations') {
      return await handleImageGeneration(req, res)
    }
    if (req.method === 'POST' && url.pathname === '/v1/videos/generations') {
      return await handleVideoGeneration(req, res)
    }
    if (req.method === 'POST' && url.pathname === '/v1/videos/fetch') {
      return await handleVideoGeneration(req, res, { forceDownloadExisting: true })
    }
    if (req.method === 'POST' && url.pathname === '/v1/doubao/continue') {
      return await handleDoubaoContinue(req, res)
    }
    if (req.method === 'GET' && url.pathname === '/v1/doubao/conversations') {
      return await handleDoubaoConversations(url, res)
    }
    if (req.method === 'GET' && url.pathname === '/v1/doubao/conversation') {
      return await handleDoubaoConversationRead(url, res)
    }
    if (req.method === 'POST' && (url.pathname === '/v1/audio/generations' || url.pathname === '/v1/audio/music' || url.pathname === '/v1/audio/sfx')) {
      return await handleAudioGeneration(req, res)
    }
    if (req.method === 'POST' && url.pathname === '/v1/audio/speech') {
      return await handleSpeechGeneration(req, res)
    }
    sendJson(res, 404, { ok: false, error: `Route not found: ${req.method} ${url.pathname}` })
  } catch (e) {
    const structured = e?.structured && typeof e.structured === 'object' ? e.structured : null
    const errCode = String(structured?.errorCode || '')
    const isClientError = ['INVALID_ARGUMENT', 'MISSING_PROMPT', 'MISSING_CONVERSATION_ID', 'REF_PREPARE_FAILED'].includes(errCode)
    const isNonErrorReply = ['TEXT_ONLY_REPLY', 'POLICY_REFUSED', 'NEEDS_CLARIFICATION', 'NEEDS_CONFIRMATION', 'MODEL_UPGRADE_REQUIRED', 'NO_VIDEO_RETURNED'].includes(errCode)
    const isVideoRoute = String(req.url || '').includes('/videos/')
    const logEvent = isClientError
      ? 'client_error'
      : errCode === 'MODEL_UPGRADE_REQUIRED'
        ? 'video_upgrade_required'
        : isNonErrorReply
          ? (isVideoRoute || errCode === 'NO_VIDEO_RETURNED' ? 'reply_no_video' : 'reply_no_image')
          : 'error'
    const acctCls = errCode ? classifyDoubaoAccountFailure(errCode, String(e?.message || e)) : null
    if (acctCls?.affectsAccount) invalidateHealthCache()
    if (!isClientError && !isNonErrorReply) stats.errors++
    appendServerLog({
      event: logEvent,
      method: req.method,
      url: req.url,
      errorCode: structured?.errorCode,
      accountAffected: Boolean(acctCls?.affectsAccount),
      accountId: structured?.accountId || null,
      accountLabel: structured?.accountLabel || '',
      cdpPort: structured?.cdpPort || null,
      ...(structured?.failoverCount ? { failoverCount: structured.failoverCount, failoverHistory: structured.failoverHistory } : {}),
      conversationId: structured?.conversationId,
      error: String(e?.message || e),
    })
    const httpStatus = isClientError
      ? (errCode === 'INVALID_ARGUMENT' ? 422 : 400)
      : structured && [
          'REF_IMAGE_NOT_RECEIVED',
          'POLICY_REFUSED',
          'NEEDS_CLARIFICATION',
          'NEEDS_CONFIRMATION',
          'MODEL_UPGRADE_REQUIRED',
          'NO_VIDEO_RETURNED',
          'TEXT_ONLY_REPLY',
          'QUOTA_EXHAUSTED',
          'RATE_LIMITED',
          'VERIFICATION_REQUIRED',
          'LOGIN_REQUIRED',
          'CONVERSATION_NOT_FOUND',
          'CONVERSATION_OWNER_UNKNOWN',
          'ACCOUNT_NOT_FOUND',
          'ACCOUNT_DISABLED',
          'ACCOUNT_MISMATCH',
          'BOUND_ACCOUNT_NOT_FOUND',
          'BOUND_ACCOUNT_DISABLED',
          'BOUND_ACCOUNT_OFFLINE',
          'NO_ENABLED_ACCOUNTS',
          'ALL_ACCOUNTS_UNAVAILABLE',
          'UPLOAD_REJECTED',
        ].includes(structured.errorCode) ? 422 : 500
    sendJson(res, httpStatus, structured || { ok: false, error: String(e?.message || e) })
  }
})

process.on('unhandledRejection', (err) => {
  appendServerLog({ event: 'unhandledRejection', error: String(err?.stack || err) })
})
process.on('uncaughtException', (err) => {
  appendServerLog({ event: 'uncaughtException', error: String(err?.stack || err) })
})

let arkRefreshRunning = false
let doubaoRefreshRunning = false

/** 双池定时自动刷新调度器：严格跳过手动停用 (enabled=false) 项，有额度或冷却到期时自动恢复可用。 */
async function runScheduledQuotaChecks({ forceInitialArk = false } = {}) {
  const now = Date.now()

  // 1) 火山方舟密钥池定时查额与自动恢复
  if (!arkRefreshRunning) {
    try {
      const arkPool = loadArkKeyPool()
      const intervalMs = (Number(arkPool.autoRefreshIntervalSec || 0) || 0) * 1000
      const enabledKeys = arkPool.keys.filter((k) => k.enabled)
      const lastAt = arkPool.lastQuotaRefreshAt ? Date.parse(arkPool.lastQuotaRefreshAt) : 0
      const needsInitial = forceInitialArk && enabledKeys.some((k) =>
        k.quotaSnapshot?.source === 'none' || k.autoPaused || (k.volcAccessKey && k.volcSecretKey)
      )
      if (enabledKeys.length > 0 && ((intervalMs > 0 && (!lastAt || now - lastAt >= intervalMs)) || needsInitial)) {
        arkRefreshRunning = true
        refreshArkKeysQuota({ all: true, onlyEnabled: true })
          .then((res) => {
            if (res.recoveredCount > 0 || res.autoPausedCount > 0) {
              appendServerLog({
                event: 'ark_quota_auto_refresh',
                checked: res.results.length,
                recoveredCount: res.recoveredCount,
                autoPausedCount: res.autoPausedCount,
              })
            }
          })
          .catch((e) => appendServerLog({ event: 'ark_quota_auto_refresh_error', error: String(e?.message || e) }))
          .finally(() => { arkRefreshRunning = false })
      }
    } catch {
      arkRefreshRunning = false
    }
  }

  // 2) 豆包多账号池定时状态/跨天额度刷新
  //
  //    注意（已随 Nightwatch 自动通过调整）：
  //      - 仍然**绝不**启用手动关闭的账号（enabled=false 由用户决定）
  //      - 但人机验证 needs_verify 现在会由 Nightwatch 自动尝试解除：
  //        · 撞验证的瞬间就会派发（不等这个 10 分钟周期）
  //        · 通过后由 integrate.mjs 调 resetAccountCooldown 恢复
  //        · 这里这个定时刷新只是**兜底**，保证"某次没接住"最多 10 分钟内补上
  if (!doubaoRefreshRunning) {
    try {
      const accPool = loadAccountPool()
      const intervalMs = (Number(accPool.autoRefreshIntervalSec || 0) || 0) * 1000
      const enabledAccs = accPool.accounts.filter((a) => a.enabled)
      const lastAt = accPool.lastQuotaRefreshAt ? Date.parse(accPool.lastQuotaRefreshAt) : 0
      if (enabledAccs.length > 0 && intervalMs > 0 && (!lastAt || now - lastAt >= intervalMs)) {
        doubaoRefreshRunning = true
        refreshDoubaoAccountPool({ pendingById: getPendingByAccount(), onlyEnabled: true })
          .then((res) => {
            if (res.recoveredCount > 0 || res.autoPausedCount > 0) {
              appendServerLog({
                event: 'doubao_accounts_auto_refresh',
                checked: res.checkedCount,
                recoveredCount: res.recoveredCount,
                autoPausedCount: res.autoPausedCount,
              })
            }
          })
          .catch((e) => appendServerLog({ event: 'doubao_accounts_auto_refresh_error', error: String(e?.message || e) }))
          .finally(() => { doubaoRefreshRunning = false })
      }
    } catch {
      doubaoRefreshRunning = false
    }
  }
}

server.on('error', (err) => {
  if (err?.code === 'EADDRINUSE') {
    // 端口已被同款运行中网关占用（如 tauri dev 热重载重复拉起），静默退出避免用 uncaughtException 刷屏运行日志
    process.exit(0)
  }
  appendServerLog({ event: 'server_error', code: err?.code || '', error: String(err?.stack || err) })
  process.exit(1)
})

server.listen(PORT, HOST, () => {
  const readyInfo = {
    event: 'media_api_ready',
    pid: process.pid,
    url: `http://${HOST}:${PORT}`,
    endpoints: ['/', '/v1/health', '/v1/models', '/v1/audio/voices', '/v1/images/generations', '/v1/videos/generations', '/v1/videos/fetch', '/v1/doubao/continue', '/v1/doubao/conversations', '/v1/doubao/conversation', '/v1/doubao/accounts', '/v1/doubao/accounts/refresh', '/v1/ark/keys', '/v1/ark/keys/quota', '/v1/audio/generations', '/v1/audio/speech'],
    ark: getArkStatus(),
    doubaoCdpPort: DOUBAO_CDP_PORT,
  }
  appendServerLog(readyInfo)
  console.log(JSON.stringify(readyInfo))

  // 启动后延迟 12 秒执行首次未探测密钥轻探活，此后每 30 秒检查一次是否到达配置的刷新周期
  const initTimer = setTimeout(() => { void runScheduledQuotaChecks({ forceInitialArk: true }) }, 12000)
  initTimer.unref()
  const loopTimer = setInterval(() => { void runScheduledQuotaChecks() }, 30000)
  loopTimer.unref()

  // 定时巡检空闲内置工位（3 分钟休眠至 about:blank，6 分钟或每满 12 次任务后回收 WebContent 进程）
  const idleTimer = setInterval(() => { void runIdleWorkerMaintenance() }, IDLE_SWEEP_INTERVAL_MS)
  idleTimer.unref()

  // 启动后延迟 15 秒及每 6 小时清理孤儿临时下载文件、过期默认产物与超大日志
  const diskInitTimer = setTimeout(() => { runDiskMaintenance() }, 15000)
  diskInitTimer.unref()
  const diskLoopTimer = setInterval(() => { runDiskMaintenance() }, DISK_MAINT_INTERVAL_MS)
  diskLoopTimer.unref()
})
