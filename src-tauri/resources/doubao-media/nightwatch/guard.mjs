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
import { matchSignal, fuseSignals, guessTypeFromText } from './lib/signals.mjs'
import { buildDragTrajectory, delayForStep, toViewportPoint } from './lib/geometry.mjs'
import { createRetryBudget, createCircuitBreaker } from './lib/retry.mjs'
import { maskSecret, sanitizeDeep } from './lib/mask.mjs'
import { executeGridPlan, validateGridAnswer, GridActionError } from './grid.mjs'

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
      const shot = await session.send('Page.captureScreenshot', { format: 'png' })
      await onStep?.({ type: 'screenshot', attempt, stage, base64: shot.data })
    } catch (error) { log.warn('nightwatch.diagnostics_failed', String(error?.message || error), { attempt, stage }) }
  }

  /** 截图，返回 base64（不带 data URL 前缀）。 */
  async function capture() {
    const r = await transport.send('Page.captureScreenshot', { format: 'png' })
    if (!r?.data) throw new Error('截图返回为空')
    return r.data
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
  async function recognizeWithRetry(opts, { maxAttempts = 3, baseMs = 900 } = {}) {
    let last = null
    for (let i = 1; i <= maxAttempts; i += 1) {
      let r
      try {
        r = await vision.recognize({ ...opts, signal: runSignal })
      } catch (e) {
        r = { ok: false, error: `视觉调用异常：${String(e?.message || e)}` }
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
      const retriable = transient || parseFail
      if (!retriable || i === maxAttempts) break

      const waitMs = baseMs * 2 ** (i - 1)
      logger_debug(`视觉调用失败（${r?.error || '未知'}），${waitMs}ms 后重试 ${i}/${maxAttempts - 1}`)
      await sleep(waitMs)
    }
    return last || { ok: false, error: '视觉调用失败' }
  }

  /** 内部调试输出，避免和主日志器耦合。 */
  function logger_debug(msg) {
    try {
      getConfig()?.__debugLog?.(msg)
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
            if (isVisible(f, 120, 80)) return JSON.stringify({ present: true, via: 'iframe', src: src.slice(0, 80) })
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

  async function waitForClear({ windowMs = 8000, stableTicks = 3, challengeId = null } = {}) {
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
      lastState = { present: st?.present, via: st?.via || null, cleared }
      if (cleared) {
        ok += 1
        if (ok >= stableTicks) {
          const receipt = challengeId ? await transport.evaluate(`window.__WISHBOX_GRID__.request('result', ${JSON.stringify({ challengeId })})`) : null
          if (receipt?.ok && receipt.challengeId === challengeId && receipt.status === 'success' && receipt.source === 'provider_message') {
            log.info('nightwatch.clear_confirmed', '站点成功回执与弹窗消失均已确认', { waitedMs: Date.now() - started, ticks, receipt })
            return { passed: true, waitedMs: Date.now() - started, receipt }
          }
        }
      } else {
        ok = 0
      }
    }
    log.warn('nightwatch.clear_failed', '复检未通过：验证仍在（或无法确认）', { waitedMs: Date.now() - started, ticks, lastState })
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

    const budget = createRetryBudget({
      maxAttempts: cfg?.retry?.maxAttemptsPerChallenge ?? 3,
      baseMs: cfg?.retry?.backoffBaseMs ?? 2000,
      factor: cfg?.retry?.backoffFactor ?? 2.2,
      maxMs: cfg?.retry?.backoffMaxMs ?? 45000,
    })

    let lastError = null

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
      await recordDiagnostics(attempt, 'elements_before')

      // 验证消失或布局仍被遮挡时，不把业务页面发给模型，也不猜测答案。
      if ((await challengeStillPresent())?.present !== true) {
        return { status: GUARD_RESULT.ERROR, code: 'verification_unconfirmed', error: '验证已不可见但没有成功凭证，保持暂停' }
      }
      if (gridState?.ok && !layoutReady) return { status: GUARD_RESULT.ERROR, code: 'layout_not_ready', error: '九宫格仍被遮挡，停止识别和操作' }

      // 1) 截图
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
      if (ident && ident.ok === false && /没有验证|未看到任何验证|不可能|not.*captcha/i.test(String(ident.error || ''))) {
        log.warn('nightwatch.no_challenge', `视觉未在画面中找到验证界面：${ident.error}`, { attempt })
        breaker.recordSuccess()
        return { status: GUARD_RESULT.NOT_DETECTED, error: ident.error, attempt }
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
        })
      } catch {}

      // 3) 视觉失败 → DOM 几何兜底
      let planSource = 'vision'
      if (!ident?.ok) {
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

      if (gridState?.ok && ident?.type !== 'grid') return { status: GUARD_RESULT.ERROR, code: 'answer_uncertain', error: '模型类型与九宫格元素不一致，停止操作' }
      let plan
      try { plan = buildPlan(ident, fresh || probe) }
      catch (error) {
        if (!(error instanceof GridActionError)) throw error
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
            readResult: (challengeId) => transport.evaluate(`window.__WISHBOX_GRID__.request('result', ${JSON.stringify({ challengeId })})`),
            armSubmission: (challengeId) => transport.evaluate(`window.__WISHBOX_GRID__.request('arm', ${JSON.stringify({ challengeId })})`),
            emit: async (detail) => {
              log.info(`nightwatch.${detail.stage}`, '九宫格状态回执', detail)
              if (detail.stage === 'submit_received') stats.clicks += 1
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
        if (plan.kind === 'grid' && e.code !== 'challenge_changed') {
          log.warn('nightwatch.grid_blocked', e.message, { code: e.code, attempt })
          await recordDiagnostics(attempt, 'blocked')
          await onStep?.({ type: 'grid', stage: 'blocked', attempt, code: e.code, error: e.message })
          return { status: GUARD_RESULT.ERROR, code: e.code, error: e.message }
        }
        lastError = `动作执行失败：${String(e?.message || e)}`
        log.warn('nightwatch.action_failed', lastError)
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
