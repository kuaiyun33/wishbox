/**
 * Nightwatch × 豆包账号池 集成层
 *
 * 作用：把"人机验证"从 **终止性故障** 改成 **可自愈的中断**。
 *
 * 原来的行为：
 *   任意任务撞上人机验证 → `recordAccountFailure` → 账号被标 `needs_verify` + `autoPaused`
 *   → 之后再也不派新任务，只能人工去前台点一下。夜里没人，这一晚就废了。
 *
 * 现在：
 *   撞上验证 → 先在同一个 WKWebView 里尝试自动通过（有界重试）→
 *     · 通过：**不**记账号失败，账号保持 healthy，让上层的重试/换号逻辑接着跑；
 *     · 没通过：照旧记 `needs_verify` 暂停，等人介入。
 *
 * 为什么必须"有界"：无限重试在风控眼里等于自曝，而且会把账号越推越深。
 * 失败就停，是刻意设计。
 *
 * 配置来源（优先级从高到低）：
 *   1. 环境变量 NIGHTWATCH_AI_BASE_URL / NIGHTWATCH_AI_API_KEY / NIGHTWATCH_AI_MODEL
 *   2. 同目录下 nightwatch.config.json
 *   3. 都没有 → 不做自动通过，退化为原来的"暂停等人"，绝不假装成功
 *
 * 关闭方式：NIGHTWATCH_AUTOPASS=0
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { createGuard, GUARD_RESULT } from './guard.mjs'
import { describeAi } from './lib/config.mjs'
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

let cachedConfig = null
function loadConfig() {
  // 注意：getEnv 的优先级是 **数据目录 .env.local 优先于 process.env**
  //（按 mtime 热重载，改完下一次触发即生效，不用重启软件）。
  // 也就是说 .env.local 是唯一权威配置位置。
  const liveAi = readLiveAiConfig({ maxTokens: 512, temperature: 0 })
  if (liveAi.baseUrl) {
    return {
      ai: liveAi,
      detection: { triggerScore: 3, cooldownMs: 3000, pollIntervalMs: 2000 },
      retry: { maxAttemptsPerChallenge: 3, backoffBaseMs: 1500, backoffFactor: 2.0, backoffMaxMs: 20_000 },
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
 * 运行期间又有新验证时，不丢请求：记一个"待补跑"标记，等当前这轮结束后再来一轮。
 * 之前的实现直接 skip，等于把一次真实验证机会扔掉了。
 */
const backgroundRerun = new Set()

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
    // 不丢：登记待补跑，当前这轮结束后自动再来一次
    backgroundRerun.add(accountId)
    logEvent('background_skip', { accountId, reason: 'already_running', rerunQueued: true })
    return false
  }
  backgroundRunning.add(accountId)
  // 每次验证建一个证据包目录：trace.json + 各阶段截图 + result.json
  const trace = createTrace({ accountId, cdpPort, trigger })
  trace.add('background_start', { cdpPort, trigger, dir: trace.dir })

  ;(async () => {
    let br = null
    let thisPassed = false
    try {
      const { DoubaoBridge } = await import('../lib/bridge.mjs')
      br = new DoubaoBridge({ port: cdpPort, autoLaunch: false })
      const connected = await withTimeout(br.connect(), 20_000, null)
      if (!connected && !br.session) throw new Error('后台连接工位失败')

      const guard = createGuard({
        session: br.session,
        getConfig: loadConfig,
        probeSource: probeSource(),
        onStep: async (step) => {
          if (step.type === 'screenshot') {
            const f = trace.saveShot(`attempt-${step.attempt}-before`, step.base64)
            trace.add('screenshot_saved', { attempt: step.attempt, file: f })
          } else if (step.type === 'vision') {
            trace.add('vision_result', {
              attempt: step.attempt, ok: step.ok, type: step.challengeType,
              mode: step.mode, confidence: step.confidence, reason: step.reason,
              target: step.target, releaseTarget: step.releaseTarget,
              dropZone: step.dropZone, submitTarget: step.submitTarget,
              pointsCount: (step.points || []).length, points: step.points,
              answer: step.answer, error: step.error,
            })
          } else if (step.type === 'action') {
            trace.add('action_executed', {
              attempt: step.attempt, kind: step.kind, native: step.native,
              pointsCount: (step.points || []).length,
              dropZone: step.dropZone, submitTarget: step.submitTarget,
              stats: step.stats,
            })
          }
        },
        logger: {
          info: (e, m, d) => log?.('info', `[nightwatch] ${e} ${m}`, d),
          warn: (e, m, d) => log?.('warn', `[nightwatch] ${e} ${m}`, d),
          error: (e, m, d) => log?.('error', `[nightwatch] ${e} ${m}`, d),
          debug: () => {},
        },
      })

      // 总时限：即便内部有界重试，也不允许无限期占着工位
      const result = await withTimeout(guard.handleOnce({ force: true }), 150_000, {
        status: 'timeout',
        error: '后台处理超时',
      })

      const passed =
        result?.status === GUARD_RESULT.PASSED || result?.status === GUARD_RESULT.PASSED_BY_DOM
      thisPassed = passed
      trace.add('background_result', { status: result?.status, passed, error: result?.error || null })
      // 收尾时再抓一张，便于对比"动作前后画面差异"
      try {
        const finalShot = await br.session.send('Page.captureScreenshot', { format: 'png' })
        const f = trace.saveShot('final', finalShot?.data)
        trace.add('final_screenshot_saved', { file: f })
      } catch (e) {
        trace.add('final_screenshot_failed', { error: String(e?.message || e).slice(0, 160) })
      }
      trace.finish({ status: result?.status, passed, error: result?.error || null, dir: trace.dir })
      // 成功后走较长冷却（避免探活反复触发），失败则短时间内允许重试
      proactiveLastAt.set(accountId, { at: Date.now(), passed })

      if (passed) {
        // 自动通过成功 → 解除 needs_verify / autoPaused，让账号立刻回到可用池
        try {
          const { resetAccountCooldown } = await import('../doubao_account_pool.mjs')
          resetAccountCooldown({ id: accountId })
          logEvent('account_restored', { accountId })
          // 已通过：清掉可能残留的补跑标记，避免又跑一轮空转
        backgroundRerun.delete(accountId)
        log?.('info', `[nightwatch] 账号 ${accountId} 已自动通过验证并恢复可用`)
        } catch (e) {
          logEvent('account_restore_failed', { accountId, error: String(e?.message || e) })
        }
      } else {
        log?.('warn', `[nightwatch] 账号 ${accountId} 后台自动通过未成功（${result?.status}），保持暂停`)
      }
    } catch (e) {
      trace.add('background_error', { error: String(e?.message || e).slice(0, 300) })
      trace.finish({ status: 'error', passed: false, error: String(e?.message || e).slice(0, 300) })
    } finally {
      try {
        br?.close()
      } catch {}
      backgroundRunning.delete(accountId)
      // 运行期间来过新验证 → 补跑一轮（仍然受单飞约束，不会叠加）
      //
      // 注意：**本轮已经通过就不再补跑**。
      // 之前无条件补跑，导致刚通过 2 秒后又跑一轮，日志里出现一条刺眼的
      // `not_detected`（其实验证早就过了），看起来像失败。
      if (backgroundRerun.has(accountId) && !thisPassed) {
        backgroundRerun.delete(accountId)
        logEvent('background_rerun', { accountId, cdpPort })
        // 延后一点，别紧接着又抢同一个工位
        setTimeout(() => {
          startBackgroundAutoPass({ accountId, cdpPort, log, trigger: 'rerun' }).catch?.(() => {})
        }, 1500)
      }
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

  // 没有会话 = 根本没法检查。这种情况要保守：记失败让账号停下来，
  // 绝不能因为"看不见"就当成"已经好了"，否则会无限派发、无限失败。
  if (!bridge?.session) {
    recordFailure(accountId, { errorCode: errCode, errorMessage: errMessage })
    logEvent('no_session', { accountId, errorCode: errCode })
    say('warn', `[nightwatch] 账号 ${accountId} 触发验证，但没有可用的浏览器会话，已暂停等人`)
    return { autoPassed: false, recorded: true, detail: { reason: 'no_session' } }
  }

  // 快速确认弹窗是否还在（限时，绝不无限等）
  const confirmed = Boolean(await withTimeout(bridge.detectVerificationChallenge(), 6_000, false))

  if (!confirmed) {
    // 弹窗已不在：可能刚通过、也可能只是瞬时拦截 → 不拉黑账号，让任务重试
    logEvent('challenge_gone', { accountId, errorCode: errCode })
    say('info', `[nightwatch] 账号 ${accountId} 报告验证失败，但当前页面已无验证弹窗，按瞬时拦截处理，不暂停账号`)
    return { autoPassed: false, recorded: false, detail: { reason: 'challenge_gone' } }
  }

  // 确认有弹窗 → 先按原逻辑落盘暂停（这一步很快），保证状态诚实
  recordFailure(accountId, { errorCode: errCode, errorMessage: errMessage })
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

// ---------------- 主动触发（探活时顺手处理） ----------------

const proactiveLastAt = new Map()
/**
 * 探活触发的冷却。
 *
 * 但要注意：这是"防止健康检查被拖慢"的保护，不是"两次验证要隔 5 分钟"。
 * 所以只在**成功**后设较长冷却；失败后账号已被暂停、不会再有任务堆积，
 * 应该允许尽快重试（否则一次失败会白白浪费 5 分钟）。
 */
const PROACTIVE_COOLDOWN_PASSED_MS = 5 * 60_000
const PROACTIVE_COOLDOWN_FAILED_MS = 45_000

/**
 * 探活发现验证弹窗时，把它转给后台处理。
 *
 * 同样不 await：`getAllDoubaoStatuses()` 会并行探所有账号，
 * 在里面同步等 10~20 秒的视觉识别会直接把健康检查拖垮。
 *
 * @returns {Promise<boolean>} 是否已派发后台任务（不代表已通过）
 */
export async function tryProactiveAutoPass({ accountId, bridge, now = () => Date.now(), log = null }) {
  if (!isAutoPassEnabled()) return false
  const config = loadConfig()
  if (!config?.ai?.model) return false
  if (!bridge?.session) return false

  const lastInfo = proactiveLastAt.get(accountId) || { at: 0, passed: false }
  const cooldown = lastInfo.passed ? PROACTIVE_COOLDOWN_PASSED_MS : PROACTIVE_COOLDOWN_FAILED_MS
  if (now() - lastInfo.at < cooldown) return false
  proactiveLastAt.set(accountId, { at: now(), passed: false })

  logEvent('proactive_dispatch', { accountId, cdpPort: bridge?.port || null })
  return startBackgroundAutoPass({ accountId, cdpPort: bridge?.port, log, trigger: 'live_probe' })
}

/** 仅供测试：清掉主动触发冷却。 */
export function __resetProactiveCooldown() {
  proactiveLastAt.clear()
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
