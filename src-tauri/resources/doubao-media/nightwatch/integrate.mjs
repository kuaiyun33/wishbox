/**
 * Nightwatch × 豆包账号池 集成层
 *
 * 负责故障分类、账号暂停、限时只读探测和处理结果留痕。
 * 上游报告验证拦截时先持久化 needs_verify；页面读取失败、超时或弹窗消失
 * 都不构成通过凭证。健康检查不启动操作；处理失败后保留暂停，交由人工检查。
 * 现有后台处理开关由 NIGHTWATCH_AUTOPASS 控制，设为 0 时仅检测和暂停。
 */

import fs from 'node:fs'
import path from 'node:path'
import crypto from 'node:crypto'
import { fileURLToPath } from 'node:url'
import { createGuard, GUARD_RESULT } from './guard.mjs'
import { finishPageHud } from './page_hud.mjs'
import { captureChallengeShot } from './lib/screenshot.mjs'
import { readLiveAiConfig } from './settings.mjs'
import { recordAccountFailure as defaultRecordFailure } from '../doubao_account_pool.mjs'
import { getEnv, getDataDir } from '../env_loader.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
/**
 * 把关键事件追加到 `<数据目录>/nightwatch.log`（NDJSON）。
 *
 * 为什么单独写一个文件：工作进程的 console.log 在生产环境里不落到任何地方，
 * 上次就是因此只能靠账号池的 lastError 反推。有了这个文件，
 * 下次问"为什么没触发"直接看它就行。
 */
/**
 * 本地时间字符串（带时区偏移）。
 *
 * 之前只写 UTC ISO，用户看日志要自己 +8 小时，经常对不上现实时间。
 * 现在同时写 `at`（UTC，便于机器排序）和 `local`（本地可读，便于人看）。
 */
function localStamp(d = new Date()) {
  const pad = (n) => String(n).padStart(2, '0')
  const offMin = -d.getTimezoneOffset()
  const sign = offMin >= 0 ? '+' : '-'
  const abs = Math.abs(offMin)
  return (
    `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ` +
    `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}` +
    ` UTC${sign}${pad(Math.floor(abs / 60))}:${pad(abs % 60)}`
  )
}

function logEvent(event, data = {}) {
  try {
    const nowDate = new Date()
    const line = `${JSON.stringify({ at: nowDate.toISOString(), local: localStamp(nowDate), event, ...data })}\n`
    fs.appendFileSync(path.join(getDataDir(), 'nightwatch.log'), line, 'utf8')
  } catch {}
}

/**
 * 每次验证处理生成一个独立目录，把**全部证据**存进去，方便事后排查。
 *
 *   <数据目录>/nightwatch/<时间戳>_<账号>/
 *     ├── trace.json      完整时间线（每个事件、每步耗时、AI 原始返回）
 *     ├── 01-before.png   发现弹窗时的截图
 *     ├── 02-attempt-1.png 每次尝试前的截图
 *     ├── 03-after.png    动作后的截图
 *     └── result.json     最终结论
 *
 * 为什么要单独目录而不是只写一行日志：
 *   出问题时最想知道的是"当时画面长什么样、AI 判成了什么、动作落在哪"。
 *   只有日志没有图，等于让人凭空想象。
 */
export function createTrace({ accountId, cdpPort, trigger }) {
  const dirRoot = path.join(getDataDir(), 'nightwatch')
  // 目录名用**本地时间**，方便和现实时间对照（原来用 UTC，差 8 小时很难找）
  const nowD = new Date()
  const pad2 = (n) => String(n).padStart(2, '0')
  const stamp =
    `${nowD.getFullYear()}${pad2(nowD.getMonth() + 1)}${pad2(nowD.getDate())}-` +
    `${pad2(nowD.getHours())}${pad2(nowD.getMinutes())}${pad2(nowD.getSeconds())}`
  // 清洗账号名：只留字母数字下划线连字符。
  // 注意必须把 `.` 也去掉——否则 `../evil` 这种能穿越出数据目录。
  const safeId = String(accountId || 'unknown')
    .replace(/[^a-zA-Z0-9_-]/g, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 48) || 'unknown'
  const dir = path.join(dirRoot, `${stamp}_${safeId}`)
  try {
    fs.mkdirSync(dir, { recursive: true })
  } catch {}

  const timeline = []
  let seq = 0

  return {
    dir,
    /** 记录一条时间线事件（同时写主日志） */
    add(event, data = {}) {
      seq += 1
      const nowD = new Date()
      const entry = { seq, ms: nowD.getTime(), at: nowD.toISOString(), local: localStamp(nowD), event, ...data }
      timeline.push(entry)
      logEvent(event, { accountId, cdpPort, trace: dir, ...data })
      return entry
    },
    /** 存一张截图，返回相对文件名 */
    saveShot(name, base64) {
      if (!base64) return null
      try {
        const file = `${String(++seq).padStart(2, '0')}-${name}.png`
        fs.writeFileSync(path.join(dir, file), Buffer.from(base64, 'base64'))
        return file
      } catch {
        return null
      }
    },
    /** 元素与原始事件单独存档，避免完整 HTML 混入 UI 日志。 */
    saveData(name, data) {
      const safeName = String(name).replace(/[^a-zA-Z0-9_-]/g, '_').slice(0, 80)
      const file = `${String(++seq).padStart(2, '0')}-${safeName}.json`
      fs.writeFileSync(path.join(dir, file), JSON.stringify(data, null, 2), { mode: 0o600 })
      return file
    },
    /** 写完整 trace.json（含时间线）与 result.json */
    finish(result) {
      try {
        fs.writeFileSync(
          path.join(dir, 'trace.json'),
          JSON.stringify({ accountId, cdpPort, trigger, startedAt: timeline[0]?.at || null, timeline }, null, 2),
          'utf8',
        )
        fs.writeFileSync(path.join(dir, 'result.json'), JSON.stringify(result, null, 2), 'utf8')
      } catch {}
      return dir
    },
  }
}


/** 触发自动通过的故障码。 */
const VERIFY_CODES = new Set(['VERIFICATION_REQUIRED'])
/** 没有故障码时，用文案兜底识别。 */
const VERIFY_TEXT_RE = /人机验证|安全验证|滑块验证|验证码/

let cachedProbeSource = null
function probeSource() {
  if (cachedProbeSource) return cachedProbeSource
  const p = path.join(__dirname, 'injected', 'probe.mjs')
  cachedProbeSource = fs.readFileSync(p, 'utf8')
  return cachedProbeSource
}

/** 只保留日志分析需要的字段；任何密钥、Cookie、验证 token 都不落盘。 */
function sha256(text) {
  return crypto.createHash('sha256').update(text).digest('hex')
}

function redactUrl(value) {
  try {
    const url = new URL(String(value))
    return `${url.protocol}//${url.host}${url.pathname}`
  } catch {
    return String(value || '').slice(0, 200)
  }
}

function safeDeep(value, depth = 0) {
  if (value == null || depth > 4) return value
  if (typeof value === 'string') return value.length > 4000 ? `${value.slice(0, 4000)}…` : value
  if (typeof value === 'number' || typeof value === 'boolean') return value
  if (Array.isArray(value)) return value.slice(0, 80).map((item) => safeDeep(item, depth + 1))
  if (typeof value === 'object') {
    const out = {}
    for (const [key, item] of Object.entries(value)) {
      // 只脱敏“字符串型密钥”。不要把 maxTokens / total_tokens 这类
      // 纯计数也当成密钥，否则最需要分析的用量字段会消失。
      const secretKey = /api.?key|secret|token|cookie|authorization|verify_data/i.test(key)
      if (secretKey && typeof item === 'string') {
        out[key] = item ? '<redacted>' : item
      } else {
        out[key] = safeDeep(item, depth + 1)
      }
    }
    return out
  }
  return String(value)
}

function configSnapshot(config) {
  const ai = config?.ai || {}
  return safeDeep({
    ai: {
      baseUrl: redactUrl(ai.baseUrl),
      model: ai.model || '',
      fallbackModels: ai.fallbackModels || [],
      protocol: ai.protocol || '',
      temperature: ai.temperature,
      maxTokens: ai.maxTokens,
      timeoutMs: ai.timeoutMs,
      hasApiKey: Boolean(ai.apiKey),
    },
    detection: config?.detection,
    retry: config?.retry,
    action: config?.action,
    verify: config?.verify,
  })
}

let cachedConfig = null
function loadConfig() {
  // 注意：getEnv 的优先级是 **数据目录 .env.local 优先于 process.env**
  //（按 mtime 热重载，改完下一次触发即生效，不用重启软件）。
  // 也就是说 .env.local 是唯一权威配置位置。
  const liveAi = readLiveAiConfig({ maxTokens: 1800, temperature: 0 })
  if (liveAi.baseUrl) {
    return {
      ai: liveAi,
      detection: { triggerScore: 3, cooldownMs: 3000, pollIntervalMs: 2000 },
      retry: { maxAttemptsPerChallenge: 4, backoffBaseMs: 1500, backoffFactor: 2.0, backoffMaxMs: 20_000 },
      action: { settleAfterReleaseMs: 1200, maxTrajectorySteps: 32, preferTrustedInput: true },
      verify: { passWindowMs: 8000, passStableTicks: 3 },
    }
  }
  if (cachedConfig) return cachedConfig

  const cfgPath = path.join(__dirname, 'nightwatch.config.json')
  if (fs.existsSync(cfgPath)) {
    try {
      cachedConfig = JSON.parse(fs.readFileSync(cfgPath, 'utf8'))
      return cachedConfig
    } catch {
      // 配置坏了就当没有，走"暂停等人"的安全路径
    }
  }
  cachedConfig = {}
  return cachedConfig
}

/** 测试用覆盖值；生产代码不会设置它。 */
let autopassOverride = null
/** 仅供测试：强制指定开关，null 表示回到读配置。 */
export function __setAutopassOverride(v) {
  autopassOverride = v
}

/** 自动通过是否启用：默认开；显式设为 0/false 才关。 */
export function isAutoPassEnabled() {
  if (autopassOverride !== null) return autopassOverride
  const v = String(getEnv('NIGHTWATCH_AUTOPASS', '')).trim().toLowerCase()
  if (v === '0' || v === 'false' || v === 'off') return false
  return true
}

/**
 * 判断这次故障是不是"人机验证"。
 * 单独抽出来是为了让 4 个调用点行为完全一致，也方便单测。
 */
export function isVerificationFailure(err) {
  const code = String(err?.structured?.errorCode || err?.errorCode || '').toUpperCase()
  if (VERIFY_CODES.has(code)) return true
  if (code) return false // 有明确故障码但不是验证码，不猜
  return VERIFY_TEXT_RE.test(String(err?.message || ''))
}

/**
 * 撞上人机验证时的统一处理入口。
 *
 * @param {object} p
 * @param {string} p.accountId 账号 id
 * @param {object} p.bridge 当前仍存活的 DoubaoBridge（需要 `.session`）
 * @param {object} p.err 原始错误
 * @param {(id: string, info: object) => any} [p.recordFailure] 注入以便测试
 * @param {(level: string, msg: string, extra?: object) => void} [p.log]
 * @returns {Promise<{autoPassed: boolean, recorded: boolean, detail?: object}>}
 */
// ---------------- 超时与后台执行 ----------------

/** 给任意 promise 套一个超时，超时后返回 fallback（绝不抛）。 */
function withTimeout(promise, ms, fallback = null) {
  let timer = null
  const guard = new Promise((resolve) => {
    timer = setTimeout(() => resolve(fallback), ms)
  })
  return Promise.race([Promise.resolve(promise).catch(() => fallback), guard]).finally(() => {
    if (timer) clearTimeout(timer)
  })
}

/** 同一账号同时只允许一个后台任务，避免叠加把工位挤爆。 */
const backgroundRunning = new Set()
/**
 * 在**后台**跑一次自动通过，绝不阻塞调用方。
 *
 * 为什么必须放后台（这是上次把网关拖死的教训）：
 *   handleVerificationFailure 是在任务失败的 catch 里同步调用的，
 *   而失败路径整体处于账号锁 + 该 HTTP 请求的生命周期内。
 *   之前我把 10~20 秒的视觉识别 + 多次重试直接 await 在里面，
 *   结果整个网关的事件循环被拖住，23078 直接不响应，前端报"网关已离线"。
 *   验证处理本来就不需要阻塞请求返回，所以改成 fire-and-forget。
 *
 * 自己新建一条 CDP 连接：原来那条 bridge 会在 finally 里被 close()，
 * 后台任务不能依赖它。
 */
export function startBackgroundAutoPass({ accountId, cdpPort, log = null, trigger = 'unknown' }) {
  if (!accountId || !cdpPort) return false
  if (backgroundRunning.has(accountId)) {
    // 重复故障不登记补跑，避免失败后无界自我重启。
    logEvent('background_skip', { accountId, reason: 'already_running', rerunQueued: false })
    return false
  }
  backgroundRunning.add(accountId)
  // 每次验证建一个证据包目录：trace.json + 各阶段截图 + result.json
  const trace = createTrace({ accountId, cdpPort, trigger })
  const probe = probeSource()
  const gridProbePath = path.join(__dirname, 'injected', 'grid-probe.js')
  const gridProbe = fs.existsSync(gridProbePath) ? fs.readFileSync(gridProbePath, 'utf8') : ''
  const bootAt = Date.now()
  trace.add('background_start', { cdpPort, trigger, dir: trace.dir })
  trace.add('run_start', {
    accountId, cdpPort, trigger,
    node: process.version, pid: process.pid, platform: process.platform, arch: process.arch,
    probe: { bytes: Buffer.byteLength(probe), sha256: sha256(probe) },
    gridProbe: { bytes: Buffer.byteLength(gridProbe), sha256: sha256(gridProbe) },
    config: configSnapshot(loadConfig()),
  })

  ;(async () => {
    let br = null
    try {
      const { DoubaoBridge } = await import('../lib/bridge.mjs')
      br = new DoubaoBridge({ port: cdpPort, autoLaunch: false })
      const connected = await withTimeout(br.connect(), 20_000, null)
      if (!connected && !br.session) throw new Error('后台连接工位失败')
      trace.add('bridge_connected', { elapsedMs: Date.now() - bootAt, connected: Boolean(connected) })
      try {
        const raw = await br.session.send('Runtime.evaluate', {
          expression: `JSON.stringify({
            url: location.href.split('?')[0],
            title: document.title,
            viewport: { width: innerWidth, height: innerHeight, dpr: devicePixelRatio },
            iframes: [...document.querySelectorAll('iframe')].map((f) => ({
              src: String(f.src || '').split('?')[0],
              width: f.offsetWidth, height: f.offsetHeight,
              visible: Boolean(f.offsetWidth && f.offsetHeight),
            })),
          })`,
          returnByValue: true,
        })
        const value = raw?.result?.value ?? raw?.value ?? null
        trace.add('page_snapshot', value ? JSON.parse(value) : { ok: false, reason: 'empty' })
      } catch (error) {
        trace.add('page_snapshot_failed', { error: String(error?.message || error).slice(0, 300) })
      }

      const traceLog = (level, event, message, data) => {
        trace.add('log', { level, event, message, data: safeDeep(data) })
        try { log?.(level, `[nightwatch] ${event} ${message}`, data) } catch {}
      }

      const guard = createGuard({
        session: br.session,
        getConfig: loadConfig,
        probeSource: probeSource(),
        onStep: async (step) => {
          if (step.type === 'screenshot') {
            const f = trace.saveShot(`attempt-${step.attempt}-${step.stage || 'before'}`, step.base64)
            trace.add('screenshot_saved', { attempt: step.attempt, file: f })
          } else if (step.type === 'diagnostics') {
            const file = trace.saveData(`attempt-${step.attempt}-${step.stage}`, step.details)
            trace.add('diagnostics_saved', { attempt: step.attempt, stage: step.stage, file })
          } else if (step.type === 'input') {
            trace.add('input_dispatched', step)
          } else if (step.type === 'vision') {
            trace.add('vision_result', {
              attempt: step.attempt, ok: step.ok, type: step.challengeType,
              mode: step.mode, confidence: step.confidence, reason: step.reason,
              target: step.target, releaseTarget: step.releaseTarget,
              dropZone: step.dropZone, submitTarget: step.submitTarget,
              pointsCount: (step.points || []).length, points: step.points,
              answer: step.answer, selectedCells: step.selectedCells, cells: step.cells,
              model: step.model, elapsedMs: step.elapsedMs, error: step.error,
              status: step.status, fallbackUsed: step.fallbackUsed,
              attemptedModels: step.attemptedModels, usage: step.usage,
              emptyCompletion: step.emptyCompletion,
              rawText: safeDeep(step.rawText),
            })
          } else if (step.type === 'grid') {
            trace.add('grid_step', step)
          } else if (step.type === 'action') {
            trace.add('action_executed', {
              attempt: step.attempt, kind: step.kind, native: step.native,
              pointsCount: (step.points || []).length,
              dropZone: step.dropZone, submitTarget: step.submitTarget,
              stats: step.stats, selectedCells: step.selectedCells, submission: step.submission,
            })
          } else if (step.type === 'challenge') {
            trace.add('challenge_snapshot', step)
          } else if (step.type === 'plan') {
            trace.add('action_plan', step)
          } else if (step.type === 'clear_tick') {
            trace.add('clear_tick', step)
          } else if (step.type === 'vision_retry') {
            trace.add('vision_retry', step)
          } else if (step.type === 'vision_verify') {
            trace.add('vision_verify', step)
          } else if (step.type === 'challenge_stale') {
            trace.add('challenge_stale', step)
          } else if (step.type === 'challenge_refresh') {
            trace.add('challenge_refresh', step)
          } else if (step.type === 'attempt_start') {
            trace.add('attempt_start', step)
          } else {
            trace.add('step', step)
          }
        },
        logger: {
          info: (e, m, d) => traceLog('info', e, m, d),
          warn: (e, m, d) => traceLog('warn', e, m, d),
          error: (e, m, d) => traceLog('error', e, m, d),
          debug: (e, m, d) => traceLog('debug', e, m, d),
        },
      })

      // 总时限：即便内部有界重试，也不允许无限期占着工位
      const controller = new AbortController()
      const deadline = setTimeout(() => controller.abort(new Error('后台处理超时')), 240_000)
      let result
      try {
        result = await guard.handleOnce({ force: true, signal: controller.signal })
      } catch (error) {
        if (!controller.signal.aborted) throw error
        result = { status: 'timeout', error: '后台处理超时，已取消并结束本轮操作' }
      } finally { clearTimeout(deadline) }

      const passed =
        (result?.status === GUARD_RESULT.PASSED || result?.status === GUARD_RESULT.PASSED_BY_DOM)
        && result?.receipt?.status === 'success' && result?.receipt?.source === 'provider_message'
      trace.add('background_result', {
        status: result?.status, code: result?.code || null, passed,
        receipt: result?.receipt || null, error: result?.error || null,
        attempts: result?.attempts ?? null, plan: result?.plan || null,
        elapsedMs: Date.now() - bootAt,
      })
      // 收尾时再抓一张，便于对比"动作前后画面差异"
      try {
        const finalShot = await captureChallengeShot(br.session)
        const f = trace.saveShot('final', finalShot?.data)
        trace.add('final_screenshot_saved', { file: f, bytes: Math.round((finalShot?.data?.length || 0) * 0.75), crop: finalShot?.crop || null })
      } catch (e) {
        trace.add('final_screenshot_failed', { error: String(e?.message || e).slice(0, 160) })
      }
      try {
        const raw = await br.session.send('Runtime.evaluate', {
          expression: `JSON.stringify({
            url: location.href.split('?')[0],
            title: document.title,
            viewport: { width: innerWidth, height: innerHeight },
            iframes: [...document.querySelectorAll('iframe')].map((f) => String(f.src || '').split('?')[0]),
          })`,
          returnByValue: true,
        })
        const value = raw?.result?.value ?? raw?.value ?? null
        trace.add('final_page_snapshot', value ? JSON.parse(value) : { ok: false, reason: 'empty' })
      } catch (e) {
        trace.add('final_page_snapshot_failed', { error: String(e?.message || e).slice(0, 200) })
      }
      trace.add('run_end', { elapsedMs: Date.now() - bootAt, status: result?.status || 'unknown', passed })
      trace.finish({ status: result?.status, code: result?.code || null, passed, receipt: result?.receipt || null, error: result?.error || null, dir: trace.dir, elapsedMs: Date.now() - bootAt })

      if (passed) {
        // 自动通过成功 → 解除 needs_verify / autoPaused，让账号立刻回到可用池
        try {
          const { resetAccountCooldown } = await import('../doubao_account_pool.mjs')
          resetAccountCooldown({ id: accountId })
          logEvent('account_restored', { accountId })
        log?.('info', `[nightwatch] 账号 ${accountId} 已自动通过验证并恢复可用`)
        } catch (e) {
          logEvent('account_restore_failed', { accountId, error: String(e?.message || e) })
        }
        try { await finishPageHud(br.session, true, `，第 ${result?.attempts ?? '?'} 次尝试通过`) } catch {}
      } else {
        logEvent('manual_verification_required', {
          accountId, reason: result?.status || 'unknown_result', retryScheduled: false,
        })
        log?.('warn', `[nightwatch] 账号 ${accountId} 后台自动通过未成功（${result?.status}），保持暂停`)
        try {
          const detail = `${result?.status || '未知状态'}${result?.error ? '：' + String(result.error).slice(0, 80) : ''}`
          await finishPageHud(br.session, false, `（${detail}），请人工处理验证`)
        } catch {}
      }
    } catch (e) {
      trace.add('background_error', {
        error: String(e?.message || e).slice(0, 300),
        stack: String(e?.stack || '').slice(0, 4000),
        elapsedMs: Date.now() - bootAt,
      })
      trace.finish({ status: 'error', passed: false, error: String(e?.message || e).slice(0, 300), dir: trace.dir })
      logEvent('manual_verification_required', { accountId, reason: 'background_error', retryScheduled: false })
    } finally {
      try {
        br?.close()
      } catch {}
      backgroundRunning.delete(accountId)
    }
  })()

  return true
}

/**
 * 撞上人机验证时的统一处理入口。
 *
 * **契约：这个函数必须快速返回**（目标 < 7 秒），因为它跑在 HTTP 请求路径里。
 * 任何耗时动作（截图/视觉/拖拽/重试）都交给 startBackgroundAutoPass。
 *
 * @returns {Promise<{autoPassed:boolean, recorded:boolean, detail?:object, scheduled?:boolean}>}
 */
export async function handleVerificationFailure({
  accountId,
  bridge,
  err,
  recordFailure = defaultRecordFailure,
  log = null,
}) {
  const errCode = err?.structured?.errorCode || err?.errorCode || ''
  const errMessage = String(err?.message || err)

  const say = (level, msg, extra) => {
    try {
      log?.(level, msg, extra)
    } catch {}
  }

  if (!isVerificationFailure(err)) {
    recordFailure(accountId, { errorCode: errCode, errorMessage: errMessage })
    return { autoPassed: false, recorded: true, detail: { reason: 'not_verification' } }
  }

  logEvent('verification_failure', { accountId, errorCode: errCode })
  // 上游已报告验证拦截，先持久化暂停；弹窗消失或探测失败都不是通过凭证。
  recordFailure(accountId, { errorCode: 'VERIFICATION_REQUIRED', errorMessage: errMessage })

  // 没有会话 = 根本没法检查。这种情况要保守：记失败让账号停下来，
  // 绝不能因为"看不见"就当成"已经好了"，否则会无限派发、无限失败。
  if (!bridge?.session) {
    logEvent('no_session', { accountId, errorCode: errCode })
    say('warn', `[nightwatch] 账号 ${accountId} 触发验证，但没有可用的浏览器会话，已暂停等人`)
    return { autoPassed: false, recorded: true, detail: { reason: 'no_session' } }
  }

  // 只读探测有明确时限；超时、读取失败与明确不存在必须分别留痕。
  const startedAt = Date.now()
  logEvent('verification_probe_start', { accountId, timeoutMs: 6_000 })
  const probe = await withTimeout(
    Promise.resolve().then(() => bridge.detectVerificationChallenge()).then(
      (present) => present === true
        ? { state: 'present', reason: 'challenge_present' }
        : present === false
          ? { state: 'absent', reason: 'challenge_not_visible' }
          : { state: 'unknown', reason: 'probe_invalid_result' },
      () => ({ state: 'unknown', reason: 'probe_failed' }),
    ),
    6_000,
    { state: 'unknown', reason: 'probe_timeout' },
  )
  logEvent('verification_probe_result', { accountId, ...probe, elapsedMs: Date.now() - startedAt })

  if (probe.state !== 'present') {
    logEvent('manual_verification_required', { accountId, reason: probe.reason, retryScheduled: false })
    say('warn', `[nightwatch] 账号 ${accountId} 验证结果未确认（${probe.reason}），保持暂停，请在前台检查`)
    return { autoPassed: false, recorded: true, detail: { reason: probe.reason, state: probe.state } }
  }

  logEvent('verification_confirmed', { accountId, errorCode: errCode })

  const config = loadConfig()
  if (!isAutoPassEnabled() || !config?.ai?.model) {
    logEvent('autopass_unavailable', {
      accountId,
      enabled: isAutoPassEnabled(),
      aiConfigured: Boolean(config?.ai?.model),
    })
    say('warn', `[nightwatch] 账号 ${accountId} 触发验证，但自动通过未启用或未配置 AI，已暂停等人`)
    return {
      autoPassed: false,
      recorded: true,
      detail: { reason: isAutoPassEnabled() ? 'ai_not_configured' : 'autopass_disabled' },
    }
  }

  const cdpPort = bridge?.port
  if (!cdpPort) {
    say('warn', `[nightwatch] 账号 ${accountId} 触发验证，但拿不到工位端口，无法后台处理，已暂停等人`)
    return { autoPassed: false, recorded: true, detail: { reason: 'no_port' } }
  }

  // 关键：不 await。请求立刻返回，网关保持可用。
  const scheduled = startBackgroundAutoPass({ accountId, cdpPort, log, trigger: 'task_failure' })
  say('info', `[nightwatch] 账号 ${accountId} 验证已确认，已转入后台自动通过（不阻塞请求）`)
  return { autoPassed: false, recorded: true, detail: { reason: 'scheduled' }, scheduled }
}

/** 仅供测试：等后台任务跑完（生产代码不要用）。 */
export async function __waitBackgroundIdle(timeoutMs = 10_000) {
  const t0 = Date.now()
  while (backgroundRunning.size && Date.now() - t0 < timeoutMs) {
    await new Promise((r) => setTimeout(r, 50))
  }
  return backgroundRunning.size === 0
}

/** 仅供测试：清掉配置缓存，便于同一进程内切换环境变量。 */
export function __resetCaches() {
  cachedConfig = null
  cachedProbeSource = null
}
