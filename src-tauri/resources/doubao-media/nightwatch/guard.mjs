/**
 * Nightwatch 守卫 · WKWebView 版
 *
 * 与 Chrome 扩展版的区别（为什么不能直接复用扩展）：
 *   豆包工位跑在随心百宝自带的 WKWebView 里，不是 Chrome，装不了 Chrome 扩展。
 *   所以这里把"检测 → 截图 → 识别 → 操作 → 复检 → 重试"整条链路搬到 Node，
 *   通过软件已有的 CDP 兼容桥（127.0.0.1:<port>）驱动同一个窗口。
 *
 * 依赖的外部能力（都已存在或被本次改动补上）：
 *   - Runtime.evaluate   → 注入页内探针、读 DOM/几何
 *   - Page.captureScreenshot → 原生 WKWebView 快照（本次新增，走 takeSnapshot）
 *   - Nightwatch.dispatchNativeMouse → macOS 系统输入队列中的原生鼠标事件
 *   - Input.dispatchMouseEvent / Input.insertText → 页内合成鼠标与文本输入
 *
 * 原生拖拽需要辅助功能授权、可见且持有焦点的窗口。直接向窗口发送 NSEvent
 * 不会保持 WebKit 的鼠标按住状态，因此使用 CGEvent 的系统输入队列。
 * 事件已发送不代表页面已接受；九宫格逐格复核选中状态与提交点击回执。
 *
 * 边界：只操作本机、本人已登录会话里自己账号的验证弹窗；不绕过第三方鉴权，
 *       不伪造身份，不破解加密挑战。
 */

import { createVisionClient } from './lib/vision.mjs'
import { resolveModelChain } from './lib/config.mjs'
import { matchSignal, fuseSignals, guessTypeFromText } from './lib/signals.mjs'
import { buildDragTrajectory, delayForStep, toViewportPoint } from './lib/geometry.mjs'
import { createRetryBudget, createCircuitBreaker } from './lib/retry.mjs'
import { maskSecret, sanitizeDeep } from './lib/mask.mjs'
import { executeGridPlan, validateGridAnswer, GridActionError } from './grid.mjs'
import { captureChallengeShot } from './lib/screenshot.mjs'
import { installPageHud, pushPageHud, setPageHudState, setPageHudHidden } from './page_hud.mjs'

/** 九宫格阶段 → 页面 HUD 文案：让用户在验证窗口上直接看到当前动作。 */
const GRID_STAGE_HUD = {
  challenge_id_rebased: () => '题目已刷新，重新绑定当前题',
  grid_start: (d) => `开始执行：${d.mode === 'drag' ? '拖拽' : '点选'} [${(d.selectedCells || []).join(',')}]`,
  selection_skipped: (d) => `第 ${d.index} 格已是选中状态，跳过`,
  selection_confirmed: (d) => `第 ${d.index} 格已点中并复核 [${(d.selected || []).join(',')}]`,
  submit_attempt: (d) => `点击提交（${d.method === 'native' ? '原生点击' : d.method === 'dom' ? 'DOM 兜底' : d.method || '页面点击'}）`,
  verification_received: () => '验证服务已确认收到提交',
  submit_received: () => '提交已送达，等待验证结果…',
  verification_received_latest: () => '已读到最新提交回执',
  submit_not_received: () => '提交点击未生效，准备重试',
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

/** 原生鼠标共享桌面焦点，所有账号必须串行持有；排队超时可取消。 */
let nativeInputTail = Promise.resolve()
export async function acquireNativeInput(signal) {
  signal?.throwIfAborted()
  const previous = nativeInputTail
  let release
  nativeInputTail = new Promise((resolve) => { release = resolve })
  let abort
  try {
    await Promise.race([
      previous,
      new Promise((_, reject) => {
        abort = () => reject(signal.reason)
        signal?.addEventListener('abort', abort, { once: true })
      }),
    ])
    signal?.throwIfAborted()
    return release
  } catch (error) {
    // 取消排队也不能让后面的账号越过仍在操作的前驱。
    previous.then(release)
    throw error
  } finally { signal?.removeEventListener('abort', abort) }
}

/** 探针源码路径（相对本文件）。调用方也可以用 probeSource 直接传入。 */
export const PROBE_RELATIVE_PATH = '../../../nightwatch/extension/injected/probe.mjs'

/** 本次守卫工作的结果状态。 */
export const GUARD_RESULT = Object.freeze({
  PASSED: 'passed',
  PASSED_BY_DOM: 'passed_by_dom',
  NOT_DETECTED: 'not_detected',
  EXHAUSTED: 'exhausted',
  CIRCUIT_OPEN: 'circuit_open',
  CAPTURE_FAILED: 'capture_failed',
  NO_PLAN: 'no_plan',
  CONFIG_ERROR: 'config_error',
  ERROR: 'error',
})

/**
 * 一个极简的 CDP 客户端，只实现本项目要用的几个方法。
 * 与 `lib/bridge.mjs` 里的会话对象接口保持一致（send / evaluate），
 * 这样可以复用它已有的连接管理，而不必重造一条 WebSocket。
 */
function createTransportFromSession(session, getSignal) {
  return {
    send: async (method, params = {}) => {
      const cleanup = method === 'Nightwatch.restoreHidden' || params?.type === 'mouseReleased'
      if (!cleanup) getSignal()?.throwIfAborted()
      const result = await session.send(method, params)
      // 鼠标事件返回后由上层记录回执并执行释放清理，再处理取消。
      if (!cleanup && !params?.type?.startsWith('mouse')) getSignal()?.throwIfAborted()
      return result
    },
    evaluate: async (expression) => {
      getSignal()?.throwIfAborted()
      const r = await session.evaluate(expression)
      getSignal()?.throwIfAborted()
      return r
    },
  }
}

/**
 * 创建守卫。
 *
 * @param {object} p
 * @param {object} p.session 已有 CDP 会话（`lib/bridge.mjs` 的 session，需有 send/evaluate）
 * @param {() => object} p.getConfig 返回 Nightwatch 配置
 * @param {string} [p.probeSource] 探针源码；不传则按 PROBE_RELATIVE_PATH 读取
 * @param {object} [p.logger] 日志器（info/warn/error/debug）
 */
export function createGuard({ session, getConfig, probeSource, logger = null, onStep = null }) {
  let runSignal = null
  let releaseNativeInput = null
  let pressedPoint = null
  const transport = createTransportFromSession(session, () => runSignal)
  // 连续 N 次挑战都失败就整体停机，等人介入；不与单次重试次数混为一个维度
  const breaker = createCircuitBreaker({ maxConsecutive: 4 })

  const log = {
    info: (e, m, d) => logger?.info?.(e, m, sanitizeDeep(d)),
    warn: (e, m, d) => logger?.warn?.(e, m, sanitizeDeep(d)),
    error: (e, m, d) => logger?.error?.(e, m, sanitizeDeep(d)),
    debug: (e, m, d) => logger?.debug?.(e, m, sanitizeDeep(d)),
  }

  // ---- 页面 HUD：把执行过程实时画到验证弹窗所在页面，用户不用干等 ----
  let hudReady = false
  async function ensureHud() {
    if (hudReady) return true
    try {
      const installed = await installPageHud(session)
      hudReady = Boolean(installed?.ok)
    } catch { hudReady = false }
    return hudReady
  }
  async function hudLine(text, { level = 'info', state = null, busy = false } = {}) {
    try {
      if (!(await ensureHud())) return
      const out = await pushPageHud(session, text, { level, state, busy })
      if (!out) hudReady = false
    } catch { hudReady = false }
  }
  async function hudState(state, busy = true) {
    try {
      if (!(await ensureHud())) return
      const out = await setPageHudState(session, state, busy)
      if (!out) hudReady = false
    } catch { hudReady = false }
  }

  let probeInstalled = false
  let lastHandledAt = 0
  // 是否使用原生鼠标事件（跨域 iframe 验证码必须用它）
  let nativeMode = false
  // 原生事件的 Y 翻转基准（页面视口高度，不是窗口高度）
  let nativeViewportHeight = null

  const vision = createVisionClient({
    getConfig: () => {
      const cfg = getConfig()
      // vision 客户端只关心 ai 段
      return { ...cfg, ai: cfg?.ai || {} }
    },
    logger: {
      info: (e, m, d) => log.info(e, m, d),
      warn: (e, m, d) => log.warn(e, m, d),
      error: (e, m, d) => log.error(e, m, d),
      debug: (e, m, d) => log.debug(e, m, d),
    },
  })

  /** 注入页内探针（MAIN world）。幂等。 */
  async function ensureProbe() {
    if (probeInstalled) {
      const still = await transport.evaluate('typeof window.__NIGHTWATCH_PROBE__ === "object"')
      if (still === true) return true
      probeInstalled = false
    }
    if (!probeSource) throw new Error('缺少探针源码（probeSource）')
    // 直接求值：WKWebView 的 Runtime.evaluate 在页面主世界执行
    await transport.evaluate(probeSource)
    const ok = await transport.evaluate('typeof window.__NIGHTWATCH_PROBE__ === "object"')
    probeInstalled = ok === true
    return probeInstalled
  }

  /** 读取一次探针快照。 */
  async function readProbe() {
    const raw = await transport.evaluate(
      '(() => { try { return JSON.stringify(window.__NIGHTWATCH_PROBE__.probe()) } catch (e) { return JSON.stringify({ error: String(e) }) } })()',
    )
    if (typeof raw !== 'string') return null
    try {
      return JSON.parse(raw)
    } catch {
      return null
    }
  }

  /** 保存元素、事件和画面证据；诊断失败不改变动作结果。 */
  async function recordDiagnostics(attempt, stage) {
    try {
      const details = await session.evaluate("window.__WISHBOX_GRID__ ? window.__WISHBOX_GRID__.request('diagnostics') : ({ok:false,reason:'未安装 frame 探针'})")
      await onStep?.({ type: 'diagnostics', attempt, stage, details })
      const shotData = await capture()
      await onStep?.({ type: 'screenshot', attempt, stage, base64: shotData })
    } catch (error) { log.warn('nightwatch.diagnostics_failed', String(error?.message || error), { attempt, stage }) }
  }

  /** 点击验证码自带的“刷新”，换一道题继续重试；不绕过验证。 */
  async function refreshChallenge(reason = 'unknown') {
    try {
      const result = await transport.evaluate("window.__WISHBOX_GRID__.request('refresh')")
      log.info('nightwatch.challenge_refresh', `答案/识别异常，点击刷新换题：${reason}`, {
        reason, result: result || null,
      })
      await onStep?.({ type: 'challenge_refresh', reason, result: result || null })
      await hudLine(result?.ok
        ? `已点击“刷新”换题（${reason}），等新题加载…`
        : `没找到刷新按钮，继续用当前题重试`, { level: result?.ok ? 'info' : 'warn', state: '换题中', busy: true })
      if (result?.ok) await sleep(700)
      return result || { ok: false, reason: 'empty' }
    } catch (error) {
      const result = { ok: false, error: String(error?.message || error) }
      log.warn('nightwatch.challenge_refresh_failed', `刷新换题失败：${result.error}`, { reason })
      await onStep?.({ type: 'challenge_refresh', reason, result })
      await hudLine(`刷新换题失败（${result.error}），继续用当前题重试`, { level: 'warn' })
      return result
    }
  }

  /** 截图，返回 base64（不带 data URL 前缀）。 */
  async function capture() {
    // HUD 只给人看，不能混进发给视觉模型的截图里；拍前隐藏，拍后恢复。
    await setPageHudHidden(session, true).catch(() => {})
    let shot = null
    try {
      shot = await captureChallengeShot(transport)
    } finally {
      await setPageHudHidden(session, false).catch(() => {})
    }
    if (!shot?.data) throw new Error('截图返回为空')
    if (shot.crop) {
      log.info('nightwatch.capture_cropped', '已裁剪到验证弹窗区域', {
        crop: shot.crop, error: shot.error || null,
      })
    } else if (shot.error) {
      log.debug('nightwatch.capture_crop_skipped', shot.error, { error: shot.error })
    }
    return shot.data
  }

  /**
   * 判定当前是否出现验证。四路信号融合，达到阈值才算。
   * 这里只做"要不要动手"的判断，具体是什么类型交给视觉模型。
   */
  function judge(probe) {
    if (!probe || probe.error) return { triggered: false, score: 0, reasons: ['probe_unavailable'] }
    const cfg = getConfig()

    // 只把「可见文案」当作 DOM 信号。
    // 刻意不把 probe.candidates 的选择器直接算命中：候选是探针按宽松规则捞出来的，
    // 一个聊天页也可能有疑似容器，直接给 5 分会造成误报。
    const texts = []
    for (const c of probe.candidates || []) {
      if (c.text) texts.push(c.text)
    }
    for (const t of probe.texts || []) texts.push(t)

    const fused = fuseSignals(
      {
        url: probe.url,
        networkUrls: probe.networkUrls || [],
        texts,
        fullscreenOverlay: Boolean(probe.overlay?.overlay),
        pageStalled: false,
      },
      { triggerScore: cfg?.detection?.triggerScore ?? 3 },
    )

    // 厂商特征（如 bytedance / secsdk）单独不足以动作，但可以在文案已命中时佐证
    const vendor = probe.vendor || null

    return {
      triggered: fused.triggered,
      score: fused.score,
      reasons: fused.reasons,
      vendor,
      candidates: probe.candidates?.length || 0,
    }
  }

  /**
   * 视觉调用 + 分类重试。
   *
   * 为什么要单独分一层，而不是直接扔进挑战重试：
   *   - 401/403（密钥过期/无权限）、404（模型名或路径写错）属于**配置问题**，
   *     重试三次纯属浪费时间，还会把"该去改配置"的信号淹没在重试日志里 → 立即放弃。
   *   - 429（限流）、5xx、超时、网络抖动属于**瞬时问题** → 可以重试。
   *   - 返回不是 JSON / 解析失败 → 模型偶发抽风，值得重试一次。
   *
   * @returns {{ok:boolean, fatal?:boolean, error?:string, [key:string]:any}}
   */
  async function recognizeWithRetry(opts, { maxAttempts = 2, baseMs = 900 } = {}) {
    let last = null
    for (let i = 1; i <= maxAttempts; i += 1) {
      let r
      const retryExtra = i > 1
        ? `${opts.extra || ''}\n【第 ${i}/${maxAttempts} 次复核】请重新逐格查看，不要沿用上一次答案；特别核对“不/非/没有/所有”等限定词。`
        : opts.extra
      try {
        r = await vision.recognize({ ...opts, extra: retryExtra, signal: runSignal })
      } catch (e) {
        r = { ok: false, error: `视觉调用异常：${String(e?.message || e)}`, stack: String(e?.stack || '') }
      }

      runSignal?.throwIfAborted()
      if (r?.ok) return r

      const status = Number(r?.status || 0)
      const isAuth = status === 401 || status === 403
      const isNotFound = status === 404
      // 有些网关把"模型不支持"报成 400，而不是 404，这里一并当配置问题处理
      const isBadModel = status === 400 && /model|unsupported|not support/i.test(String(r?.error || ''))
      const transient = status === 0 || status === 408 || status === 429 || status >= 500
      const parseFail = !status && /解析|JSON/i.test(String(r?.error || ''))
      // HTTP 200 空流：不是配置错误，也不是立即重试就能好；但网关已按 502
      // 冷却坏账号，等一轮退避后再试很可能换到健康账号，所以必须可重试。
      const emptyCompletion = Boolean(r?.emptyCompletion) || /空响应|empty completion|no content/i.test(String(r?.error || ''))

      // 配置问题：不重试，直接上报，让上层停止烧重试次数
      if (isAuth || isNotFound || isBadModel) {
        return {
          ok: false,
          fatal: true,
          status,
          error:
            status === 401 || status === 403
              ? `视觉接口鉴权失败（HTTP ${status}）：密钥过期或无效，请更新 NIGHTWATCH_AI_API_KEY`
              : `视觉接口或模型不可用（HTTP ${status}）：请检查 NIGHTWATCH_AI_BASE_URL / NIGHTWATCH_AI_MODEL（${String(r?.error || '').slice(0, 160)}）`,
        }
      }

      last = r
      const retriable = transient || parseFail || emptyCompletion
      const waitMs = retriable && i < maxAttempts ? baseMs * 2 ** (i - 1) : 0
      try {
        await onStep?.({
          type: 'vision_retry', attempt: i, maxAttempts, status,
          error: String(r?.error || '').slice(0, 500), emptyCompletion,
          transient, parseFail, retriable, waitMs,
          attemptedModels: r?.attemptedModels || [], usage: r?.usage || null,
        })
      } catch {}
      if (!retriable || i === maxAttempts) break

      logger_debug(`视觉调用失败（${r?.error || '未知'}），${waitMs}ms 后重试 ${i}/${maxAttempts - 1}`, {
        status, emptyCompletion, transient, parseFail, attemptedModels: r?.attemptedModels || [],
      })
      await sleep(waitMs)
    }
    return last || { ok: false, error: '视觉调用失败' }
  }

  /** 内部调试输出：走统一 logger，集成层会把它写进 trace 与 nightwatch.log。 */
  function logger_debug(msg, data = null) {
    try {
      log.debug('nightwatch.retry_debug', msg, data)
    } catch {}
  }

  /** 把视觉结果转成一个可执行方案。 */
  function buildPlan(ident, probe) {
    if (!ident?.ok) return null
    const vw = probe?.viewport?.width || 1280
    const vh = probe?.viewport?.height || 800

    if (ident.type === 'slide') {
      if (!ident.target) return null
      // 滑块必须有终点；要么视觉给了缺口，要么交给 DOM 几何兜底
      if (!ident.releaseTarget) return { kind: 'slide_needs_geometry', ident }
      const from = toViewportPoint(ident.target, { width: vw, height: vh })
      const to = toViewportPoint(ident.releaseTarget, { width: vw, height: vh })
      if (!from || !to) return null
      return { kind: 'slide', from, to }
    }

    if (ident.type === 'grid') return { kind: 'grid', selectedCells: validateGridAnswer(ident) }

    if (ident.type === 'click') {
      const pts = (ident.points?.length ? ident.points : [ident.target]).filter(Boolean)
      const mapped = pts.map((p) => toViewportPoint(p, { width: vw, height: vh })).filter(Boolean)
      if (!mapped.length) return null

      if (ident.mode === 'drag') return null

      // 即便是纯点击型，只要有"提交/确认"按钮就必须带上——
      // 否则会停在"已选中但没提交"的状态，验证永远不过。
      const submitForClick = ident.submitTarget
        ? toViewportPoint(ident.submitTarget, { width: vw, height: vh })
        : null
      return { kind: 'click', points: mapped, submitTarget: submitForClick }
    }

    if (ident.type === 'text') {
      if (!ident.answer) return null
      const at = toViewportPoint(ident.target || { x: 0.5, y: 0.5 }, { width: vw, height: vh })
      return { kind: 'text', at, answer: String(ident.answer) }
    }

    return null
  }

  /**
   * 统一鼠标事件入口。
   *
   * nativeMode 为真时走 `Nightwatch.dispatchNativeMouse`（系统 CGEvent），
   * 否则走桥接的 `Input.dispatchMouseEvent`（页面内合成事件）。
   *
   * 为什么必须区分：验证码在**跨域 iframe** 里时，合成事件只能打到
   * `<iframe>` 外壳上，内部收不到。只有原生事件才由 WebKit 路由进去。
   */
  // 动作计数器与耗时统计，用于事后定位"卡在哪一步"
  const stats = { events: 0, drags: 0, clicks: 0, lastEventAt: 0, slowestEventMs: 0 }

  async function mouseEvent(kind, x, y, buttons = 0) {
    const px = Math.round(Number(x) || 0)
    const py = Math.round(Number(y) || 0)
    const t0 = Date.now()
    stats.events += 1
    await onStep?.({ type: 'input', phase: 'before', event: kind, requested: { x: px, y: py }, buttons, native: nativeMode })
    if (kind === 'mousePressed') pressedPoint = { x: px, y: py }
    if (pressedPoint && kind === 'mouseMoved') pressedPoint = { x: px, y: py }
    if (nativeMode) {
      const result = await transport.send('Nightwatch.dispatchNativeMouse', {
        type: kind,
        x: px,
        y: py,
        buttons,
        viewportHeight: nativeViewportHeight || undefined,
      })
      if (kind === 'mouseReleased') pressedPoint = null
      await onStep?.({ type: 'input', phase: 'sent', event: kind, requested: { x: px, y: py }, buttons, native: true, result: result || null })
      const dt = Date.now() - t0
      stats.lastEventAt = Date.now()
      if (dt > stats.slowestEventMs) stats.slowestEventMs = dt
      if (dt > 300) log.warn('nightwatch.slow_event', `原生事件慢：${kind} ${dt}ms`, { x: px, y: py })
      return
    }
    await transport.send('Input.dispatchMouseEvent', { type: kind, x: px, y: py, button: kind === 'mouseMoved' && buttons === 0 ? 'none' : 'left', buttons })
    if (kind === 'mouseReleased') pressedPoint = null
    await onStep?.({ type: 'input', phase: 'sent', event: kind, requested: { x: px, y: py }, buttons, native: false })
    const dt2 = Date.now() - t0
    stats.lastEventAt = Date.now()
    if (dt2 > stats.slowestEventMs) stats.slowestEventMs = dt2
  }

  /** 可信程度有限：这里走桥接的 Input 域，WKWebView 下 isTrusted 可能为 false。 */
  async function dispatchDrag(from, to) {
    const cfg = getConfig()
    const steps = Math.max(8, cfg?.action?.maxTrajectorySteps ?? 32)
    const pts = buildDragTrajectory({ fromX: from.x, fromY: from.y, toX: to.x, toY: to.y, steps })

    await mouseEvent('mouseMoved', from.x, from.y, 0)
    await mouseEvent('mousePressed', from.x, from.y, 1)
    for (const [idx, p] of pts.slice(1).entries()) {
      await mouseEvent('mouseMoved', p.x, p.y, 1)
      await sleep(delayForStep(idx, pts.length))
    }
    await mouseEvent('mouseReleased', to.x, to.y, 0)
  }

  /**
   * 逐个点击目标，**最后点提交**。
   *
   * 之前的实现只点选不打提交，导致界面停在"已选中 6 个但没确认"的状态，
   * 验证永远不过——这是实测截图里"选中了却不点确认"的直接原因。
   */
  async function dispatchClick(points, submitTarget = null) {
    log.info('nightwatch.click_begin', `开始点击 ${points.length} 个目标`, {
      count: points.length,
      submit: submitTarget ? { x: Math.round(submitTarget.x), y: Math.round(submitTarget.y) } : null,
      native: nativeMode,
    })
    for (const [i, p] of points.entries()) {
      await mouseEvent('mouseMoved', p.x, p.y, 0)
      await mouseEvent('mousePressed', p.x, p.y, 1)
      await sleep(80)
      await mouseEvent('mouseReleased', p.x, p.y, 0)
      await sleep(220)
      stats.clicks += 1
      log.info('nightwatch.click_item', `第 ${i + 1}/${points.length} 个已点`, {
        x: Math.round(p.x), y: Math.round(p.y),
      })
    }
    if (submitTarget) {
      await sleep(260)
      await mouseEvent('mouseMoved', submitTarget.x, submitTarget.y, 0)
      await mouseEvent('mousePressed', submitTarget.x, submitTarget.y, 1)
      await sleep(90)
      await mouseEvent('mouseReleased', submitTarget.x, submitTarget.y, 0)
      stats.clicks += 1
      log.info('nightwatch.click_submit', '已发送提交点击，仍需确认页面结果', {
        x: Math.round(submitTarget.x), y: Math.round(submitTarget.y),
      })
    } else {
      log.warn('nightwatch.no_submit', '没有提交按钮坐标，可能停在未确认状态')
    }
  }

  async function dispatchText(at, answer) {
    if (at) {
      await mouseEvent('mousePressed', at.x, at.y, 1)
      await mouseEvent('mouseReleased', at.x, at.y, 0)
      await sleep(120)
    }
    await transport.send('Input.insertText', { text: answer })
  }

  /** 复检：连续若干次都读不到验证，才算通过。 */
  /**
   * 判断验证是否**真的还在**。
   *
   * 上一版这里用的是 `readProbe()`：`candidates.length === 0` 就认为清除了。
   * 这是**致命错误**——豆包的验证弹窗在跨域 iframe 里，探针读不到它的内容，
   * candidates 永远是 0，于是每次都被判成"已通过"，账号被错误恢复成正常。
   * 实测证据：09:16:00 报 passed=true，但弹窗其实还在。
   *
   * 现在改为直接看 iframe 是否真的不存在了（和应用的 detectVerificationChallenge
   * 用同一套判据），并且要求**连续多次**都确认不在。
   */
  async function challengeStillPresent() {
    try {
      const raw = await transport.evaluate(`(() => {
        try {
          const isVisible = (el, minW, minH) => {
            if (!el) return false
            const st = getComputedStyle(el)
            if (st.display === 'none' || st.visibility === 'hidden' || Number(st.opacity) === 0) return false
            const r = el.getBoundingClientRect()
            return r.width >= minW && r.height >= minH && r.bottom > 0 && r.right > 0
          }
          // 1) 验证 iframe（字节 rmc / 各种 captcha 域）
          for (const f of document.querySelectorAll('iframe')) {
            const src = String(f.src || '')
            if (!/rmc\.bytedance|verifycenter|captcha|verify/i.test(src)) continue
            if (isVisible(f, 120, 80)) return JSON.stringify({ present: true, via: 'iframe', src: src.split('?')[0].slice(0, 120) })
          }
          // 2) 同源容器/弹层
          const widgets = document.querySelectorAll('[id*="captcha" i],[class*="captcha" i],[class*="secsdk" i],[class*="tt-verify" i],[class*="verify-modal" i]')
          for (const el of widgets) {
            if (isVisible(el, 120, 80)) return JSON.stringify({ present: true, via: 'widget' })
          }
          // 3) 文案兜底
          const re = /安全验证|人机验证|请完成.*验证|拖动滑块|请按顺序点击|请选择所有符合|并拖拽到下方|拖拽到这里|验证你是真人/
          for (const m of document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="modal" i],[class*="dialog" i]')) {
            if (!isVisible(m, 180, 100)) continue
            const t = (m.innerText || '').replace(/\s+/g, ' ').trim()
            if (t && t.length < 600 && re.test(t)) return JSON.stringify({ present: true, via: 'modal-text' })
          }
          return JSON.stringify({ present: false })
        } catch (e) { return JSON.stringify({ present: null, error: String(e) }) }
      })()`)
      const parsed = typeof raw === 'string' ? JSON.parse(raw) : raw
      return parsed
    } catch (e) {
      return { present: null, error: String(e?.message || e) }
    }
  }

  async function waitForClear({ windowMs = 8000, stableTicks = 3, challengeId = null, onTick = null } = {}) {
    const started = Date.now()
    let ok = 0
    let ticks = 0
    let lastState = null
    while (Date.now() - started < windowMs) {
      await sleep(400)
      ticks += 1
      const st = await challengeStillPresent()
      // present === false 才算"确实没了"；null（读不到）一律不算通过——
      // 宁可判失败交回人工，也不能再出现"没通过却标正常"。
      const cleared = st?.present === false
      const tick = {
        tick: ticks, present: st?.present, via: st?.via || null, cleared,
        stable: cleared ? ok + 1 : 0, elapsedMs: Date.now() - started,
      }
      lastState = tick
      log.debug('nightwatch.clear_tick', '复检 tick', tick)
      try { await onTick?.(tick) } catch {}
      if (cleared) {
        ok += 1
        if (ok >= stableTicks) {
          let receipt = null
          let receiptSource = 'challenge'
          try {
            receipt = challengeId
              ? await transport.evaluate(`window.__WISHBOX_GRID__.request('result', ${JSON.stringify({ challengeId })})`)
              : null
          } catch (error) {
            log.warn('nightwatch.clear_receipt_failed', '读取指定题目回执失败', { challengeId, error: String(error?.message || error) })
          }
          // 兜底：challengeId 可能因为“已选数量”变化被重新绑定，或站点在成功
          // 动画里换了 id。再读一次“当前最新回执”，只要站点明确返回 success 就认。
          if (!receipt?.ok || receipt.status !== 'success') {
            try {
              const latest = await transport.evaluate("window.__WISHBOX_GRID__.request('result')")
              if (latest?.ok) { receipt = latest; receiptSource = 'latest' }
            } catch (error) {
              log.warn('nightwatch.clear_latest_receipt_failed', '读取最新回执失败', { error: String(error?.message || error) })
            }
          }
          const accepted = receipt?.ok && receipt.status === 'success' && receipt.source === 'provider_message'
            && (!challengeId || receipt.challengeId === challengeId || receiptSource === 'latest')
          if (accepted) {
            log.info('nightwatch.clear_confirmed', '站点成功回执与弹窗消失均已确认', {
              waitedMs: Date.now() - started, ticks, receiptSource, receipt, lastState: tick,
            })
            try { await onTick?.({ ...tick, receipt, receiptSource, final: true }) } catch {}
            return { passed: true, waitedMs: Date.now() - started, receipt, receiptSource }
          }
          log.warn('nightwatch.clear_without_receipt', '弹窗已消失但未拿到站点 success 回执，保持暂停', {
            waitedMs: Date.now() - started, ticks, challengeId, receiptSource, receipt, lastState: tick,
          })
        }
      } else {
        ok = 0
      }
    }
    log.warn('nightwatch.clear_failed', '复检未通过：验证仍在（或无法确认）', { waitedMs: Date.now() - started, ticks, lastState })
    try { await onTick?.({ ...(lastState || {}), final: true, cleared: false }) } catch {}
    return { passed: false, waitedMs: Date.now() - started, lastState }
  }

  /**
   * 主入口：检测并尝试通过一次验证。
   * @returns {Promise<{status: string, attempt?: number, plan?: string, error?: string}>}
   */
  /**
   * 处理一次验证。
   *
   * @param {object} [opts]
   * @param {boolean} [opts.force] 调用方已经**确定**这是验证（例如任务以
   *   VERIFICATION_REQUIRED 失败、或既有检测器 detectVerificationChallenge() 返回 true）。
   *   此时不再让守卫二次猜——直接进去截图+识别。守卫自己的信号融合只用来记日志与解释。
   *
   *   为什么必须这样：豆包的验证弹窗可能整个画在 canvas / 跨域 iframe 里，
   *   页面里既没有被我的选择器捞到的容器，也没有可读文案。守卫"看不见"不等于"不是验证"。
   *   过去的实现因此判成 not_detected 直接放弃，账号被白白拉黑——就是这次的根因。
   */
  /**
   * 收尾：把工位窗口还原成后台静默。
   *
   * 为什么必须做：原生输入要求窗口可见并成为 key window（否则 AppKit 丢事件）。
   * 验证结束后如果不管，夜间无人值守就会一直有个窗口敞在前台，
   * 而且会把用户的桌面焦点抢走——这既不合理也不像"正常运行"。
   *
   * 失败也不能跳过：无论结果如何，只要我们把窗口弄到了前台，就得还原。
   */
  async function restoreQuietly(reason = '') {
    try {
      // 通过后给一个短暂的"完成可见期"：人能瞥见验证已过，
      // 而不是窗口一闪消失，感觉像程序抽风。
      // 失败则立刻收起，不让人对着失败的窗口发呆。
      const visibleMs = String(reason).startsWith('passed') ? 1200 : 400
      await sleep(visibleMs)
      await transport.send('Nightwatch.restoreHidden', {})
      log.info('nightwatch.restored', '已把工位切回后台静默', { reason, visibleMs })
    } catch (e) {
      log.warn('nightwatch.restore_failed', `切回后台失败：${String(e?.message || e)}`, { reason })
    }
  }

  async function handleOnceInternal({ force = false } = {}) {
    const cfg = getConfig()
    const now = Date.now()

    if (breaker.isOpen) {
      log.warn('nightwatch.circuit_open', '熔断器打开，跳过本轮', { lastError: breaker.lastError })
      return { status: GUARD_RESULT.CIRCUIT_OPEN, error: breaker.lastError }
    }
    if (now - lastHandledAt < (cfg?.detection?.cooldownMs ?? 4000)) {
      return { status: 'cooldown' }
    }

    const installed = await ensureProbe()
    if (!installed) {
      return { status: GUARD_RESULT.ERROR, error: '探针注入失败' }
    }

    const probe = await readProbe()
    if (probe?.viewport?.height) nativeViewportHeight = probe.viewport.height

    // 诊断：记录验证是否落在跨域 iframe 里。
    // 跨域 iframe 的内容我们读不到、也无法用页面内合成事件触达
    //（elementFromPoint 只会返回 <iframe> 外壳），必须靠原生输入。
    // 把这条记下来，以后再遇到类似情况一眼就能判断，不用反复试。
    let frameInfo = null
    try {
      frameInfo = await transport.evaluate(`(() => {
        try {
          const out = []
          for (const f of document.querySelectorAll('iframe')) {
            const r = f.getBoundingClientRect()
            if (r.width < 100 || r.height < 80) continue
            let sameOrigin = false
            try { sameOrigin = Boolean(f.contentDocument) } catch { sameOrigin = false }
            out.push({ src: String(f.src || '').slice(0, 100), sameOrigin, w: Math.round(r.width), h: Math.round(r.height) })
          }
          return JSON.stringify(out)
        } catch { return '[]' }
      })()`)
    } catch {}
    let iframes = []
    try {
      iframes = JSON.parse(frameInfo || '[]')
    } catch {}
    const crossOrigin = iframes.filter((f) => !f.sameOrigin)
    if (iframes.length) {
      log.info('nightwatch.frames', '验证可能位于 iframe 内', {
        iframes,
        crossOrigin: crossOrigin.length,
      })
    }
    // 跨域 iframe 里只能用原生事件：页面内合成事件打不进去
    nativeMode = crossOrigin.length > 0
    if (nativeMode) {
      const capabilities = await transport.send('Nightwatch.debugGeometry', {})
      await onStep?.({ type: 'grid', stage: 'input_capabilities', canPostInput: capabilities?.canPostInput ?? null })
      if (capabilities?.canPostInput === false) {
        return { status: GUARD_RESULT.ERROR, code: 'input_permission_required', error: '系统辅助功能权限未开启，无法发送真实拖拽；请允许随心百宝控制电脑' }
      }
      log.info('nightwatch.native_input', '检测到跨域 iframe，使用系统原生鼠标事件', {
        frames: crossOrigin.map((f) => f.src).slice(0, 2),
      })
    }

    const verdict = judge(probe)

    if (!verdict.triggered && !force) {
      return { status: GUARD_RESULT.NOT_DETECTED, score: verdict.score, reasons: verdict.reasons }
    }

    if (nativeMode) releaseNativeInput = await acquireNativeInput(runSignal)
    lastHandledAt = now

    if (verdict.triggered) {
      log.info('nightwatch.detected', '检测到验证界面', {
        score: verdict.score,
        reasons: verdict.reasons,
        vendor: verdict.vendor,
      })
    } else {
      // force 路径：外部已确认为验证，但页面上没抓到可读特征。
      // 这种情况在 canvas / 跨域 iframe 里很常见，仍然要截图让视觉模型去看。
      log.info('nightwatch.forced', '外部已确认为验证，跳过本地信号判定直接尝试', {
        score: verdict.score,
        candidates: verdict.candidates ?? 0,
        reasons: verdict.reasons,
        url: probe?.url || '',
      })
    }

    await hudState(verdict.triggered ? '检测到验证' : '开始处理验证', true)
    await hudLine(verdict.triggered
      ? '检测到验证弹窗，开始自动处理'
      : '外部已确认是验证（页面特征未命中），直接开始处理')
    const budget = createRetryBudget({
      maxAttempts: cfg?.retry?.maxAttemptsPerChallenge ?? 4,
      baseMs: cfg?.retry?.backoffBaseMs ?? 2000,
      factor: cfg?.retry?.backoffFactor ?? 2.2,
      maxMs: cfg?.retry?.backoffMaxMs ?? 45000,
    })

    let lastError = null
    let lastChallengeId = null
    let challengeStartedAt = 0

    // 提交后页面刷新/加载下一题时，旧实现会把“读不到元素”当硬错误停机。
    // 这些错误都可能是站点在换题或成功动画，允许用新题重新识别。
    const retryableGridCodes = new Set([
      'challenge_changed', 'submit_state_unknown', 'submit_precondition_changed',
      'submission_unconfirmed', 'submit_not_received',
    ])
    // 0 = 不按“题目停留时长”提前放弃。实测豆包弹窗可以停留数分钟，
    // 真正过期会在提交时返回换题/无回执，由 challenge_changed 重试处理。
    const maxChallengeAgeMs = Number(cfg?.verify?.maxChallengeAgeMs ?? 0)

    while (budget.canRetry) {
      runSignal?.throwIfAborted()
      const attempt = budget.attempts + 1
      log.info('nightwatch.attempt', `第 ${attempt} 次尝试`, { attempt })

      // 原生窗口先就绪再读取几何，禁止截图之后才改变窗口尺寸。
      if (nativeMode) await transport.send('Nightwatch.prepareNativeInput', {})
      const actionProbe = await readProbe()
      nativeViewportHeight = actionProbe?.viewport?.height || null
      // 新题会先播放拖拽教学动画，额外 canvas 与遮罩消失前不能识别或操作。
      const probeStartedAt = Date.now()
      let gridState
      let layoutReady = false
      do {
        gridState = await transport.evaluate('window.__WISHBOX_GRID__ ? window.__WISHBOX_GRID__.request() : ({ok:false,reason:"缺少九宫格元素探针，请更新并重启工位"})')
        layoutReady = Boolean(gridState?.ok && gridState.cells.every((cell) => cell.hit) && gridState.submit.hit)
        if (layoutReady) break
        await sleep(250)
      } while (Date.now() - probeStartedAt < 8000)
      await onStep?.({ type: 'grid', stage: 'layout_ready', attempt, elapsedMs: Date.now() - probeStartedAt,
        ok: layoutReady, timedOut: !layoutReady, reason: gridState?.reason || null, state: gridState })
      await hudLine(layoutReady
        ? '题目元素就绪，开始截图识别'
        : `题目元素未就绪（${gridState?.reason || '布局被遮挡'}），等待页面稳定…`,
      { level: layoutReady ? 'info' : 'warn' })
      await onStep?.({
        type: 'challenge', attempt, layoutReady, gridState: gridState || null,
        probe: {
          url: String(probe?.url || '').split('?')[0], viewport: probe?.viewport || null,
          candidates: (probe?.candidates || []).length, texts: (probe?.texts || []).slice(0, 20),
        },
      })
      const maxAttemptsShown = cfg?.retry?.maxAttemptsPerChallenge ?? 4
      await onStep?.({ type: 'attempt_start', attempt, maxAttempts: maxAttemptsShown,
        gridStateOk: Boolean(gridState?.ok), layoutReady, nativeMode })
      await hudState(`第 ${attempt}/${maxAttemptsShown} 次尝试`, true)
      if (gridState?.ok && gridState.challengeId !== lastChallengeId) {
        lastChallengeId = gridState.challengeId
        challengeStartedAt = Date.now()
        log.info('nightwatch.challenge_timer_start', '开始计算当前题目停留时间', {
          attempt, challengeId: gridState.challengeId, prompt: gridState.prompt,
        })
      }
      // 同一道题已经停留超时：先别浪费一次视觉调用，直接等下一轮/下一题。
      if (maxChallengeAgeMs > 0 && gridState?.ok && challengeStartedAt && Date.now() - challengeStartedAt > maxChallengeAgeMs) {
        const ageMs = Date.now() - challengeStartedAt
        lastError = `题目已停留 ${ageMs}ms，超过安全时限 ${maxChallengeAgeMs}ms，放弃旧答案`
        log.warn('nightwatch.challenge_stale_before_vision', lastError, {
          attempt, challengeId: gridState.challengeId, ageMs, maxChallengeAgeMs,
        })
        try { await onStep?.({ type: 'challenge_stale', attempt, challengeId: gridState.challengeId, ageMs, maxChallengeAgeMs, beforeVision: true }) } catch {}
        const st = budget.recordFailure()
        if (st.exhausted) break
        await sleep(st.delayMs)
        continue
      }
      await recordDiagnostics(attempt, 'elements_before')

      // 验证消失或布局仍被遮挡时，不把业务页面发给模型，也不猜测答案。
      if ((await challengeStillPresent())?.present !== true) {
        await hudLine('验证已不在页面上，结束本轮处理', { level: 'warn', state: '检查中', busy: false })
        return { status: GUARD_RESULT.ERROR, code: 'verification_unconfirmed', error: '验证已不可见但没有成功凭证，保持暂停' }
      }
      if (gridState?.ok && !layoutReady) return { status: GUARD_RESULT.ERROR, code: 'layout_not_ready', error: '九宫格仍被遮挡，停止识别和操作' }

      // 1) 截图
      await hudLine('正在截图，发给 AI 识别…', { state: '识别中', busy: true })
      let imageDataUrl = null
      try {
        const b64 = await capture()
        imageDataUrl = `data:image/png;base64,${b64}`
        // 上报原始截图，供 trace 存档（排查时最想看的其实是"当时画面"）
        try { await onStep?.({ type: 'screenshot', attempt, base64: b64 }) } catch {}
        if (layoutReady) {
          const tiles = await transport.evaluate(`window.__WISHBOX_GRID__.request('image', ${JSON.stringify({ challengeId: gridState.challengeId })})`)
          if (!tiles?.ok || !tiles.data || tiles.challengeId !== gridState.challengeId) {
            return { status: GUARD_RESULT.ERROR, code: 'challenge_changed', error: tiles?.reason || '图块采集结果不完整' }
          }
          imageDataUrl = `data:image/png;base64,${tiles.data}`
          await onStep?.({ type: 'screenshot', attempt, stage: 'vision-grid', base64: tiles.data })
        }
      } catch (e) {
        lastError = `截图失败：${String(e?.message || e)}`
        log.warn('nightwatch.capture_failed', lastError)
        const st = budget.recordFailure()
        if (st.exhausted) break
        await sleep(st.delayMs)
        continue
      }

      // 2) 识别
      const fresh = actionProbe
      const typeHint = guessTypeFromText(fresh?.texts || [])
      let ident = await recognizeWithRetry({
        imageDataUrl,
        typeHint,
        viewport: fresh?.viewport || probe?.viewport || null,
        extra: gridState?.ok ? `元素已确认规则九宫格，操作方式为 ${gridState.mode}。题面：${gridState.prompt}。附图只包含当前题目的九个原始图块，每格上方已标明编号；题目以本段文字为准。输出逐格 cells 观察及 selectedCells（1~9 编号），不要输出坐标。` : '',
      })

      // 视觉明确说"画面里没有验证"时，不再重复截图重试——
      // 页面不会因为我们多试两次就长出验证弹窗，继续试只会白烧时间与额度。
      if (!gridState?.ok && ident && ident.ok === false && /没有验证|未看到任何验证|不可能|not.*captcha/i.test(String(ident.error || ''))) {
        log.warn('nightwatch.no_challenge', `视觉未在画面中找到验证界面：${ident.error}`, { attempt })
        breaker.recordSuccess()
        return { status: GUARD_RESULT.NOT_DETECTED, error: ident.error, attempt }
      }

      // 题目停留太久：视觉重试/上游空流会把答案拖到验证码超时之后。
      // 这时绝不能把旧答案提交到新题上，直接放弃本轮、等下一题重新识别。
      if (maxChallengeAgeMs > 0 && gridState?.ok && challengeStartedAt && Date.now() - challengeStartedAt > maxChallengeAgeMs) {
        const ageMs = Date.now() - challengeStartedAt
        lastError = `题目已停留 ${ageMs}ms，超过安全时限 ${maxChallengeAgeMs}ms，放弃旧答案`
        log.warn('nightwatch.challenge_stale', lastError, {
          attempt, challengeId: gridState.challengeId, ageMs, maxChallengeAgeMs, prompt: gridState.prompt,
        })
        try { await onStep?.({ type: 'challenge_stale', attempt, challengeId: gridState.challengeId, ageMs, maxChallengeAgeMs }) } catch {}
        const st = budget.recordFailure()
        if (st.exhausted) break
        await sleep(st.delayMs)
        continue
      }

      // 交叉复核：首次识别可能把小图看成题面里的类别（例如把室内健身器材看成鸟）。
      // 只在时间还充裕时，用另一个模型看放大图做独立复核；复核失败不阻断主流程。
      const primaryVisionMs = Number(ident?.elapsedMs) || 0
      const challengeAgeMs = challengeStartedAt ? Date.now() - challengeStartedAt : 0
      if (ident?.ok && ident.type === 'grid' && gridState?.ok &&
          Array.isArray(ident.selectedCells) && ident.selectedCells.length &&
          challengeAgeMs < 90_000 && primaryVisionMs < 60_000) {
        try {
          const large = await transport.evaluate(
            `window.__WISHBOX_GRID__.request('image', ${JSON.stringify({ challengeId: gridState.challengeId, large: true })})`,
          )
          if (large?.ok && large.data && large.challengeId === gridState.challengeId) {
            const chain = resolveModelChain(cfg?.ai)
            const verifyModels = chain.filter((m) => m !== ident.model)
            const verifier = await vision.verifyGrid({
              imageDataUrl: `data:image/png;base64,${large.data}`,
              question: gridState.prompt,
              selectedCells: ident.selectedCells,
              // 复核只用一个备用模型，避免一次复核又把整条模型链全等一遍。
              models: verifyModels.length ? verifyModels.slice(0, 1) : chain.slice(0, 1),
              ctx: { attempt, challengeId: gridState.challengeId },
            })
            const primarySelected = [...ident.selectedCells]
            if (verifier?.ok) {
              const verdicts = new Map((verifier.cells || []).map((c) => [c.index, c.match]))
              const dropped = []
              const next = new Set(primarySelected)
              const confident = (verifier.confidence ?? 0) >= 0.5
              for (const [index, match] of verdicts.entries()) {
                if (match === false && confident) { next.delete(index); dropped.push(index) }
              }
              const added = []
              for (const index of verifier.missed || []) {
                if (confident && !next.has(index)) { next.add(index); added.push(index) }
              }
              if (dropped.length || added.length) {
                ident.selectedCells = [...next].sort((a, b) => a - b)
                for (const cell of ident.cells || []) {
                  if (verdicts.has(cell.index) && verdicts.get(cell.index) !== null) cell.match = verdicts.get(cell.index)
                  if (added.includes(cell.index)) cell.match = true
                }
                ident.verify = { model: verifier.model, dropped, added, confidence: verifier.confidence, changed: true }
                log.warn('nightwatch.vision_verify_changed', '二次复核修正了首次选择', {
                  attempt, challengeId: gridState.challengeId, primarySelected,
                  selectedCells: ident.selectedCells, dropped, added,
                  verifyModel: verifier.model, verifyConfidence: verifier.confidence,
                  primaryModel: ident.model, primaryConfidence: ident.confidence,
                })
                await hudLine(`二次复核修正选择：去掉 [${dropped.join(',') || '无'}]，补上 [${added.join(',') || '无'}]`, { level: 'warn' })
              } else {
                await hudLine(`二次复核一致（${verifier.model}）`, { level: 'ok' })
                ident.verify = { model: verifier.model, dropped: [], added: [], confidence: verifier.confidence, changed: false }
                log.info('nightwatch.vision_verify_agree', '二次复核与首次选择一致', {
                  attempt, challengeId: gridState.challengeId, selectedCells: ident.selectedCells,
                  verifyModel: verifier.model, verifyConfidence: verifier.confidence,
                })
              }
              await onStep?.({
                type: 'vision_verify', attempt, ok: true, changed: Boolean(ident.verify?.changed),
                primarySelected, selectedCells: ident.selectedCells,
                dropped, added, model: verifier.model, confidence: verifier.confidence,
                rawText: verifier.rawText, usage: verifier.usage, elapsedMs: verifier.elapsedMs,
              })
            } else {
              log.warn('nightwatch.vision_verify_unavailable', '二次复核不可用，保留首次识别', {
                attempt, challengeId: gridState.challengeId, error: verifier?.error || '无结果',
                status: verifier?.status || null, emptyCompletion: Boolean(verifier?.emptyCompletion),
              })
              await hudLine(`二次复核不可用（${verifier?.error || '无结果'}），按首次识别执行`, { level: 'warn' })
              await onStep?.({ type: 'vision_verify', attempt, ok: false, error: verifier?.error || '无结果', status: verifier?.status || null })
            }
          }
        } catch (verifyError) {
          log.warn('nightwatch.vision_verify_error', `二次复核异常，保留首次识别：${String(verifyError?.message || verifyError)}`, { attempt })
          await onStep?.({ type: 'vision_verify', attempt, ok: false, error: String(verifyError?.message || verifyError) })
        }
      }

      // 配置类错误：重试没有意义，立刻停下并把话说清楚
      if (ident?.fatal) {
        log.error('nightwatch.config_error', ident.error || '视觉接口配置有问题')
        breaker.recordFailure(ident.error)
        return { status: GUARD_RESULT.CONFIG_ERROR, error: ident.error, fatal: true }
      }

      // 上报 AI 识别结果（含原始返回），这是判断"AI 选错没"的关键证据
      try {
        await onStep?.({
          type: 'vision',
          attempt,
          ok: Boolean(ident?.ok),
          challengeType: ident?.type || null,
          mode: ident?.mode || null,
          confidence: ident?.confidence ?? null,
          reason: ident?.reason || null,
          target: ident?.target || null,
          releaseTarget: ident?.releaseTarget || null,
          dropZone: ident?.dropZone || null,
          submitTarget: ident?.submitTarget || null,
          points: ident?.points || [],
          selectedCells: ident?.selectedCells || [],
          cells: ident?.cells || [],
          model: ident?.model || null,
          elapsedMs: ident?.elapsedMs || null,
          answer: ident?.answer || null,
          error: ident?.error || null,
          status: ident?.status ?? null,
          fallbackUsed: ident?.fallbackUsed ?? null,
          attemptedModels: ident?.attemptedModels || [],
          usage: ident?.usage || null,
          emptyCompletion: Boolean(ident?.emptyCompletion),
          rawText: ident?.rawText || null,
        })
      } catch {}
      {
        const typeTxt = ident?.type === 'grid' ? `九宫格${ident?.mode === 'drag' ? '拖拽' : '点选'}`
          : ident?.type === 'slide' ? '滑块' : ident?.type === 'text' ? '文本题' : String(ident?.type || '未知类型')
        const confTxt = Number.isFinite(ident?.confidence) ? `（置信度 ${ident.confidence.toFixed(2)}）` : ''
        if (ident?.ok) {
          const cellsTxt = Array.isArray(ident?.selectedCells) && ident.selectedCells.length
            ? `，选中 [${ident.selectedCells.join(',')}]` : ''
          await hudLine(`AI 识别成功：${typeTxt}${cellsTxt}${confTxt}`, { level: 'ok' })
        } else if (ident) {
          await hudLine(`AI 识别失败：${ident?.error || '未知原因'}`, { level: 'warn' })
        }
      }

      // 3) 视觉失败 → DOM 几何兜底
      let planSource = 'vision'
      if (!ident?.ok && !gridState?.ok) {
        const geoRaw = await transport.evaluate(
          '(() => { try { return JSON.stringify(window.__NIGHTWATCH_PROBE__.findSliderGeometry()) } catch (e) { return "null" } })()',
        )
        let geo = null
        try {
          geo = JSON.parse(geoRaw)
        } catch {}
        if (geo?.found) {
          ident = {
            ok: true,
            type: 'slide',
            target: { x: geo.handle.centerX, y: geo.handle.centerY },
            releaseTarget: { x: geo.track.x + geo.maxDx, y: geo.handle.centerY },
            confidence: 0.5,
            reason: `DOM 几何兜底：maxDx=${geo.maxDx}`,
          }
          planSource = 'dom'
        }
      }

      // DOM 已确认规则九宫格时，九宫格是事实来源：模型说“没有验证/不是九宫格”
      // 不能反过来否定 DOM。若模型给了 9 格观察和选中格，按 grid 继续；
      // 否则明确记成视觉失败并重试，不再报误导性的“模型类型不一致”。
      if (gridState?.ok && ident?.ok && ident.type !== 'grid') {
        const cells = Array.isArray(ident.cells) ? ident.cells : []
        const selectedCells = Array.isArray(ident.selectedCells) ? ident.selectedCells : []
        if (cells.length === 9 && selectedCells.length > 0) {
          const originalType = ident.type
          ident = {
            ...ident,
            type: 'grid',
            mode: gridState.mode,
            reason: `${ident.reason || ''}（DOM 已确认九宫格，按视觉 cells 继续）`,
          }
          planSource = 'dom+vision'
          log.info('nightwatch.grid_authority', 'DOM 已确认九宫格，按视觉 cells 继续执行', {
            attempt, originalType, selectedCells,
          })
        } else {
          const message = `模型类型与九宫格元素不一致，且没有可用单元格：${ident.error || ident.type}`
          log.warn('nightwatch.answer_uncertain', message, { attempt, type: ident.type })
          await hudLine(`识别结果与页面不符（${ident.type}），刷新换题后重试`, { level: 'warn' })
          await refreshChallenge('type_mismatch')
          const st = budget.recordFailure()
          if (st.exhausted) break
          await sleep(st.delayMs)
          continue
        }
      }
      if (gridState?.ok && !ident?.ok) {
        lastError = `视觉识别失败：${ident?.error || '未知错误'}`
        log.warn('nightwatch.vision_failed', lastError, { attempt })
        // 模型空响应不一定换题就好，但换一张更清晰的题能排除“题目本身太难”；
        // 刷新失败也无妨，下一轮会继续用原题重试。
        await refreshChallenge('vision_failed')
      }
      let plan
      try { plan = buildPlan(ident, fresh || probe) }
      catch (error) {
        if (!(error instanceof GridActionError)) throw error
        if (error.code === 'answer_uncertain') {
          log.warn('nightwatch.answer_uncertain', error.message, {
            attempt, confidence: ident?.confidence ?? null, selectedCells: ident?.selectedCells || [],
          })
          await hudLine(`AI 对答案把握不足（置信度 ${Number.isFinite(ident?.confidence) ? ident.confidence.toFixed(2) : '?'}），刷新换题重试`, { level: 'warn' })
          await recordDiagnostics(attempt, 'answer_uncertain')
          await refreshChallenge('answer_uncertain')
          const st = budget.recordFailure()
          if (st.exhausted) break
          await sleep(st.delayMs)
          continue
        }
        return { status: GUARD_RESULT.ERROR, error: error.message, code: error.code }
      }
      if (plan?.kind === 'grid' && !gridState?.ok) {
        return { status: GUARD_RESULT.ERROR, code: 'grid_probe_unavailable', error: gridState?.reason || '无法确认九宫格元素，停止操作' }
      }
      if (!plan) {
        lastError = ident?.error || '无法生成动作方案'
        log.warn('nightwatch.no_plan', lastError, { type: ident?.type })
        const st = budget.recordFailure()
        if (st.exhausted) break
        await sleep(st.delayMs)
        continue
      }

      // 4) 执行
      try {
        await onStep?.({
          type: 'plan', attempt, planSource, kind: plan.kind,
          selectedCells: plan.selectedCells || [], points: plan.points || [],
          dropZone: plan.dropZone || null, submitTarget: plan.submitTarget || null,
          mode: ident?.mode || null, visionType: ident?.type || null,
          confidence: ident?.confidence ?? null, reason: ident?.reason || null,
          answer: ident?.answer || null,
        })
        if (plan.kind === 'grid') {
          await hudLine(`开始操作：${ident?.mode === 'drag' ? '拖拽' : '点选'}格子 [${(plan.selectedCells || []).join(',')}] → 提交`,
            { state: '执行动作中', busy: true })
        } else if (plan.kind === 'slide') {
          await hudLine('开始操作：拖动滑块到缺口', { state: '执行动作中', busy: true })
        } else if (plan.kind === 'click') {
          await hudLine(`开始操作：点击坐标点选 ${plan.points?.length || 0} 处`, { state: '执行动作中', busy: true })
        } else if (plan.kind === 'text') {
          await hudLine('开始操作：输入文本答案', { state: '执行动作中', busy: true })
        }
        if (plan.kind === 'grid') {
          plan.submission = await executeGridPlan({
            initial: gridState, selectedCells: plan.selectedCells,
            prepare: async () => { if (nativeMode) await transport.send('Nightwatch.prepareNativeInput', {}) },
            read: async () => {
              const state = await transport.evaluate('window.__WISHBOX_GRID__.request()')
              if (state?.ok) nativeViewportHeight = state.viewport.height
              return state
            },
            mouse: mouseEvent,
            domSubmit: (expected) => transport.evaluate(`window.__WISHBOX_GRID__.request('submit', ${JSON.stringify(expected)})`),
            isClear: async () => (await challengeStillPresent())?.present === false,
            readResult: (challengeId) => transport.evaluate(challengeId
              ? `window.__WISHBOX_GRID__.request('result', ${JSON.stringify({ challengeId })})`
              : "window.__WISHBOX_GRID__.request('result')"),
            armSubmission: (challengeId) => transport.evaluate(`window.__WISHBOX_GRID__.request('arm', ${JSON.stringify({ challengeId })})`),
            emit: async (detail) => {
              log.info(`nightwatch.${detail.stage}`, '九宫格状态回执', detail)
              if (detail.stage === 'submit_received') stats.clicks += 1
              try {
                const hudText = GRID_STAGE_HUD[detail.stage]?.(detail)
                if (hudText) await hudLine(hudText, {
                  level: ['submit_not_received', 'challenge_id_rebased'].includes(detail.stage) ? 'warn' : 'info',
                  state: detail.stage === 'submit_received' ? '等待验证结果…' : null,
                  busy: detail.stage !== 'submit_not_received',
                })
              } catch {}
              await onStep?.({ type: 'grid', attempt, ...detail })
              if (['selection_confirmed', 'submit_received', 'submit_not_received'].includes(detail.stage)) await recordDiagnostics(attempt, `${detail.stage}${detail.index ? '-' + detail.index : ''}`)
            },
          })
        } else if (plan.kind === 'slide') {
          await dispatchDrag(plan.from, plan.to)
        } else if (plan.kind === 'slide_needs_geometry') {
          // 视觉只给了手柄没给缺口：退回 DOM 几何
          const geoRaw = await transport.evaluate(
            '(() => { try { return JSON.stringify(window.__NIGHTWATCH_PROBE__.findSliderGeometry()) } catch (e) { return "null" } })()',
          )
          let geo = null
          try {
            geo = JSON.parse(geoRaw)
          } catch {}
          if (!geo?.found) {
            lastError = '滑块缺少缺口坐标，且 DOM 几何不可用'
            const st = budget.recordFailure()
            if (st.exhausted) break
            await sleep(st.delayMs)
            continue
          }
          await dispatchDrag(geo.handle, { x: geo.track.x + geo.maxDx, y: geo.handle.centerY })
          planSource = 'dom'
        } else if (plan.kind === 'click') {
          await dispatchClick(plan.points, plan.submitTarget)
        } else if (plan.kind === 'text') {
          await dispatchText(plan.at, plan.answer)
        }
      } catch (e) {
        runSignal?.throwIfAborted()
        if (plan.kind === 'grid' && !retryableGridCodes.has(e.code)) {
          log.warn('nightwatch.grid_blocked', e.message, { code: e.code, attempt })
          await hudLine(`停止：${e.message}`, { level: 'error', state: '需人工', busy: false })
          await recordDiagnostics(attempt, 'blocked')
          await onStep?.({ type: 'grid', stage: 'blocked', attempt, code: e.code, error: e.message })
          return { status: GUARD_RESULT.ERROR, code: e.code, error: e.message }
        }
        lastError = `动作执行失败（可重试 ${e.code || 'unknown'}）：${String(e?.message || e)}`
        log.warn('nightwatch.action_retry', lastError, {
          code: e.code || null, attempt, retryable: true,
        })
        await hudLine(`动作失败可重试（${e.code || 'unknown'}），稍后自动重试…`, { level: 'warn', state: '重试等待中', busy: true })
        await recordDiagnostics(attempt, `retry-${e.code || 'unknown'}`)
        await onStep?.({ type: 'grid', stage: 'retry', attempt, code: e.code || null, error: e.message })
        const st = budget.recordFailure()
        if (st.exhausted) break
        await sleep(st.delayMs)
        continue
      }

      try {
        await onStep?.({
          type: 'action',
          attempt,
          kind: plan.kind,
          points: plan.points || [],
          selectedCells: plan.selectedCells || [],
          submission: plan.submission || null,
          dropZone: plan.dropZone || null,
          submitTarget: plan.submitTarget || null,
          native: nativeMode,
          stats: { ...stats },
        })
      } catch {}

      // 5) 复检
      log.info('nightwatch.action_done', '动作执行完毕，开始复检', {
        kind: plan.kind, attempt,
        stats: { events: stats.events, drags: stats.drags, slowestEventMs: stats.slowestEventMs },
      })
      await hudLine('动作完成，正在复检页面…', { state: '复检中', busy: true })
      // 动作后立刻看一眼弹窗还在不在（不等 settle），这样日志能区分
      // "动作生效但复检太早" 与 "动作完全没生效"
      {
        const quick = await transport.evaluate(`(() => {
          try {
            const f = [...document.querySelectorAll('iframe')].find(x => (x.src||'').includes('rmc.bytedance'))
            if (!f) return JSON.stringify({ present: false })
            const r = f.getBoundingClientRect()
            return JSON.stringify({ present: true, w: Math.round(r.width), h: Math.round(r.height) })
          } catch { return 'null' }
        })()`)
        log.info('nightwatch.after_action_probe', '动作后 iframe 状态', { probe: quick })
      }

      await sleep(cfg?.action?.settleAfterReleaseMs ?? 1200)
      const cleared = await waitForClear({
        windowMs: cfg?.verify?.passWindowMs ?? 8000,
        stableTicks: cfg?.verify?.passStableTicks ?? 3,
        challengeId: gridState?.challengeId || null,
        onTick: async (tick) => { try { await onStep?.({ type: 'clear_tick', attempt, ...tick }) } catch {} },
      })

      if (cleared.passed) {
        breaker.recordSuccess()
        log.info('nightwatch.passed', '验证已通过', {
          attempt,
          planSource,
          kind: plan.kind,
          waitedMs: cleared.waitedMs,
        })
        const finalStatus =
          planSource === 'dom' ? GUARD_RESULT.PASSED_BY_DOM : GUARD_RESULT.PASSED
        // 先收尾再返回：窗口不能留在前台
        return { status: finalStatus, attempt, plan: plan.kind, receipt: cleared.receipt }
      }

      if (plan.kind === 'grid' && plan.submission?.acknowledged) {
        return { status: GUARD_RESULT.ERROR, code: 'submission_unconfirmed', error: '提交按钮已收到点击，但验证结果未确认；停止重复操作' }
      }

      // ---- 兜底：区分「动作没生效」和「挑战刷新了」 ----
      // 豆包的九宫格在超时或多次失败后会换一批图（challenge 刷新）。
      // 这时候沿用上一次的判断必然是错的，要在下一轮重新截图识别——
      // 而不是把它当成"同样的失败"记一次。
      let refreshed = false
      try {
        const after = await readProbe()
        const beforeCandidates = (probe?.candidates || []).length
        const afterCandidates = (after?.candidates || []).length
        refreshed = beforeCandidates !== afterCandidates
        log.info('nightwatch.challenge_state', '复检后挑战状态', {
          beforeCandidates, afterCandidates, refreshed,
        })
      } catch {}

      lastError = refreshed ? '挑战已刷新，需重新识别' : '操作后仍在验证界面'
      log.warn('nightwatch.verify_failed', lastError, { attempt, refreshed })

      // 刷新后不计入"动作失败"，只是重来一次；但总次数仍受 budget 限制
      const st = budget.recordFailure()
      if (st.exhausted) break
      await sleep(st.delayMs)
    }

    breaker.recordFailure(lastError)
    log.warn('nightwatch.exhausted', '重试用尽，停机等人介入', {
      attempts: budget.attempts,
      lastError,
    })
    return { status: GUARD_RESULT.EXHAUSTED, attempts: budget.attempts, error: lastError }
  }

  /** 取消后等待当前操作退出再收尾，不允许同一工位出现残留点击。 */
  async function handleOnce({ signal = null, ...options } = {}) {
    runSignal = signal
    try { return await handleOnceInternal(options) }
    finally {
      try {
        if (pressedPoint) {
          try { await mouseEvent('mouseReleased', pressedPoint.x, pressedPoint.y, 0) }
          catch (error) { await onStep?.({ type: 'input', phase: 'cleanup_failed', error: String(error) }) }
        }
        if (signal?.aborted) await recordDiagnostics(0, 'cancelled')
        if (releaseNativeInput) await restoreQuietly(signal?.aborted ? 'aborted' : 'finished') }
      finally { releaseNativeInput?.(); releaseNativeInput = null }
    }
  }

  return {
    handleOnce,
    judge,
    readProbe,
    ensureProbe,
    capture,
    _internal: { buildPlan, dispatchDrag, dispatchClick, dispatchText, waitForClear, recognizeWithRetry, restoreQuietly },
  }
}
