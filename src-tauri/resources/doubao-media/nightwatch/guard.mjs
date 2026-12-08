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
 *   - Input.dispatchMouseEvent / Input.insertText → 操作
 *
 * 已知的硬限制（来自实测与 WebKit 源码）：
 *   1. WKWebView 不转发 NSEventTypeMouseMoved，桥接的鼠标移动走的是合成事件，
 *      event.isTrusted === false。滑块类验证如果需要可信移动轨迹，在 WKWebView 里
 *      无法只靠公开 API 做到（WebKit 自己的 safaridriver 用了私有 API）。
 *   2. 因此本模块对"点选/输入"类验证成功率显著高于"滑块"类。
 *      滑块类会尽力尝试，但必须配合有界重试与最终停机，不能假装一定成功。
 *
 * 边界：只操作本机、本人已登录会话里自己账号的验证弹窗；不绕过第三方鉴权，
 *       不伪造身份，不破解加密挑战。
 */

import { createVisionClient } from './lib/vision.mjs'
import { matchSignal, fuseSignals, guessTypeFromText } from './lib/signals.mjs'
import { buildDragTrajectory, delayForStep, toViewportPoint } from './lib/geometry.mjs'
import { createRetryBudget, createCircuitBreaker } from './lib/retry.mjs'
import { maskSecret, sanitizeDeep } from './lib/mask.mjs'

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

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
function createTransportFromSession(session) {
  return {
    send: (method, params = {}) => session.send(method, params),
    evaluate: async (expression) => {
      const r = await session.evaluate(expression)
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
  const transport = createTransportFromSession(session)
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
        r = await vision.recognize(opts)
      } catch (e) {
        r = { ok: false, error: `视觉调用异常：${String(e?.message || e)}` }
      }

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

    if (ident.type === 'click' || ident.type === 'grid') {
      const pts = (ident.points?.length ? ident.points : [ident.target]).filter(Boolean)
      const mapped = pts.map((p) => toViewportPoint(p, { width: vw, height: vh })).filter(Boolean)
      if (!mapped.length) return null

      // "选出所有符合的，并拖拽到下方"这类题：必须逐个把图拖到投放区，
      // 只点击是过不去的（真实豆包验证就是这个形态）。
      if (ident.mode === 'drag' && ident.dropZone) {
        const zone = toViewportPoint(ident.dropZone, { width: vw, height: vh })
        const submit = ident.submitTarget
          ? toViewportPoint(ident.submitTarget, { width: vw, height: vh })
          : null
        if (!zone) return null
        return { kind: 'grid_drag', points: mapped, dropZone: zone, submitTarget: submit }
      }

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
   * nativeMode 为真时走 `Nightwatch.dispatchNativeMouse`（真实 NSEvent），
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
    if (nativeMode) {
      await transport.send('Nightwatch.dispatchNativeMouse', {
        type: kind,
        x: px,
        y: py,
        buttons,
        viewportHeight: nativeViewportHeight || undefined,
      })
      const dt = Date.now() - t0
      stats.lastEventAt = Date.now()
      if (dt > stats.slowestEventMs) stats.slowestEventMs = dt
      if (dt > 300) log.warn('nightwatch.slow_event', `原生事件慢：${kind} ${dt}ms`, { x: px, y: py })
      return
    }
    await transport.send('Input.dispatchMouseEvent', { type: kind, x: px, y: py, button: kind === 'mouseMoved' && buttons === 0 ? 'none' : 'left', buttons })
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
   * 兜底定位「提交」按钮。
   *
   * 视觉模型偶尔会漏给 submitTarget，但界面上按钮位置很固定：
   * 弹窗右下角。这时直接按相对位置推算，比"没有坐标就不点"要好——
   * 停在未确认状态等于白做一轮。
   *
   * 用 0.72 / 0.90 这组经验值之前先在真实界面上核对过：
   * 豆包九宫格弹窗的「提交」在弹窗右下角，约占视口宽 0.7、高 0.9。
   */
  function guessSubmitPoint(vw, vh) {
    return { x: Math.round(vw * 0.72), y: Math.round(vh * 0.90) }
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
      log.info('nightwatch.click_submit', '已点提交', {
        x: Math.round(submitTarget.x), y: Math.round(submitTarget.y),
      })
    } else {
      log.warn('nightwatch.no_submit', '没有提交按钮坐标，可能停在未确认状态')
    }
  }

  /**
   * 逐个把选中的图拖到投放区，最后点提交。
   *
   * 为什么要"拖"而不是"点"：豆包这类验证要求把图片移动到下方接收区，
   * 单击只会选中，不会提交，验证永远不通过。
   */
  async function dispatchGridDrag(points, dropZone, submitTarget) {
    const cfg = getConfig()
    const tStart = Date.now()
    log.info('nightwatch.griddrag_begin', `开始逐个拖拽 ${points.length} 个目标到投放区`, {
      count: points.length,
      dropZone: { x: Math.round(dropZone.x), y: Math.round(dropZone.y) },
      submit: submitTarget ? { x: Math.round(submitTarget.x), y: Math.round(submitTarget.y) } : null,
      native: nativeMode,
    })
    for (const [idx, from] of points.entries()) {
      const tItem = Date.now()
      // 每次落点都轻微错开，避免完全重合（真实用户不会精确叠在同一像素）
      const jitterX = ((idx % 3) - 1) * 6
      const jitterY = (Math.floor(idx / 3) % 3 - 1) * 4
      const to = { x: dropZone.x + jitterX, y: dropZone.y + jitterY }

      const steps = Math.max(8, cfg?.action?.maxTrajectorySteps ?? 32)

      // 关键：绝不能从格子中心直线拖到投放区。
      // 直线会**穿过其他格子**，那些格子被路过的指针"蹭"上，于是出现
      // "洗衣机/炉子也被选中"——实测截图里正是这个现象。
      //
      // 绕行策略：
      //   1) 先按住并原地小幅上移（触发拖拽开始）
      //   2) 横向移到网格**外侧**的走廊（避开所有格子）
      //   3) 沿走廊向下走到底部
      //   4) 再横向回到投放区落点
      // 全程只经过空白区域，不会误选别的图。
      const corridorX = Math.max(dropZone.x, from.x) + 60  // 网格右侧空白带
      const topY = Math.max(8, Math.min(from.y, dropZone.y) - 40)

      const leg1 = buildDragTrajectory({ fromX: from.x, fromY: from.y, toX: from.x, toY: topY, steps: Math.max(4, Math.round(steps / 6)) })
      const leg2 = buildDragTrajectory({ fromX: from.x, fromY: topY, toX: corridorX, toY: topY, steps: Math.max(4, Math.round(steps / 3)) })
      const leg3 = buildDragTrajectory({ fromX: corridorX, fromY: topY, toX: corridorX, toY: to.y, steps: Math.max(6, Math.round(steps / 3)) })
      const leg4 = buildDragTrajectory({ fromX: corridorX, fromY: to.y, toX: to.x, toY: to.y, steps: Math.max(4, Math.round(steps / 6)) })

      await mouseEvent('mouseMoved', from.x, from.y, 0)
      await mouseEvent('mousePressed', from.x, from.y, 1)
      let sent = 0
      for (const leg of [leg1, leg2, leg3, leg4]) {
        for (const p of leg.slice(1)) {
          await mouseEvent('mouseMoved', p.x, p.y, 1)
          sent += 1
          await sleep(Math.min(14, delayForStep(sent, steps * 2)))
        }
      }
      await mouseEvent('mouseReleased', to.x, to.y, 0)
      await sleep(320)
      log.info('nightwatch.griddrag_item', `第 ${idx + 1}/${points.length} 个拖拽完成 ${Date.now() - tItem}ms`, {
        from: { x: Math.round(from.x), y: Math.round(from.y) },
        to: { x: Math.round(to.x), y: Math.round(to.y) },
      })
      stats.drags += 1
    }
    log.info('nightwatch.griddrag_end', `全部拖拽完成，总耗时 ${Date.now() - tStart}ms`, {
      drags: stats.drags, events: stats.events, slowestEventMs: stats.slowestEventMs,
    })

    if (submitTarget) {
      await sleep(260)
      await mouseEvent('mouseMoved', submitTarget.x, submitTarget.y, 0)
      await mouseEvent('mousePressed', submitTarget.x, submitTarget.y, 1)
      await sleep(80)
      await mouseEvent('mouseReleased', submitTarget.x, submitTarget.y, 0)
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

  async function waitForClear({ windowMs = 8000, stableTicks = 3 } = {}) {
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
          log.info('nightwatch.clear_confirmed', `复检通过（连续 ${ok} 次确认真无验证）`, { waitedMs: Date.now() - started, ticks })
          return { passed: true, waitedMs: Date.now() - started }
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

  async function handleOnce({ force = false } = {}) {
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
      log.info('nightwatch.native_input', '检测到跨域 iframe，改用原生鼠标事件（NSEvent）', {
        frames: crossOrigin.map((f) => f.src).slice(0, 2),
      })
    }

    const verdict = judge(probe)

    if (!verdict.triggered && !force) {
      return { status: GUARD_RESULT.NOT_DETECTED, score: verdict.score, reasons: verdict.reasons }
    }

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
      const attempt = budget.attempts + 1
      log.info('nightwatch.attempt', `第 ${attempt} 次尝试`, { attempt })

      // 1) 截图
      let imageDataUrl = null
      try {
        const b64 = await capture()
        imageDataUrl = `data:image/png;base64,${b64}`
        // 上报原始截图，供 trace 存档（排查时最想看的其实是"当时画面"）
        try { await onStep?.({ type: 'screenshot', attempt, base64: b64 }) } catch {}
      } catch (e) {
        lastError = `截图失败：${String(e?.message || e)}`
        log.warn('nightwatch.capture_failed', lastError)
        const st = budget.recordFailure()
        if (st.exhausted) break
        await sleep(st.delayMs)
        continue
      }

      // 2) 识别
      const fresh = await readProbe()
      const typeHint = guessTypeFromText(fresh?.texts || [])
      let ident = await recognizeWithRetry({
        imageDataUrl,
        typeHint,
        viewport: fresh?.viewport || probe?.viewport || null,
      })

      // 视觉明确说"画面里没有验证"时，不再重复截图重试——
      // 页面不会因为我们多试两次就长出验证弹窗，继续试只会白烧时间与额度。
      if (ident && ident.ok === false && /没有验证|未看到任何验证|不可能|not.*captcha/i.test(String(ident.error || ''))) {
        log.warn('nightwatch.no_challenge', `视觉未在画面中找到验证界面：${ident.error}`, { attempt })
        breaker.recordSuccess()
        await restoreQuietly('no_challenge')
        return { status: GUARD_RESULT.NOT_DETECTED, error: ident.error, attempt }
      }

      // 配置类错误：重试没有意义，立刻停下并把话说清楚
      if (ident?.fatal) {
        log.error('nightwatch.config_error', ident.error || '视觉接口配置有问题')
        breaker.recordFailure(ident.error)
        await restoreQuietly('config_error')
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

      const plan = buildPlan(ident, fresh || probe)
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
        if (plan.kind === 'slide') {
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
        } else if (plan.kind === 'grid_drag') {
          const submit =
            plan.submitTarget ||
            guessSubmitPoint(probe?.viewport?.width || 1280, probe?.viewport?.height || 800)
          if (!plan.submitTarget) {
            log.warn('nightwatch.submit_guessed', '视觉未给提交按钮，使用兜底位置', submit)
          }
          await dispatchGridDrag(plan.points, plan.dropZone, submit)
        } else if (plan.kind === 'click') {
          const submitC =
            plan.submitTarget ||
            guessSubmitPoint(probe?.viewport?.width || 1280, probe?.viewport?.height || 800)
          if (!plan.submitTarget) {
            log.warn('nightwatch.submit_guessed', '视觉未给提交按钮，使用兜底位置', submitC)
          }
          await dispatchClick(plan.points, submitC)
        } else if (plan.kind === 'text') {
          await dispatchText(plan.at, plan.answer)
        }
      } catch (e) {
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
        await restoreQuietly(`passed:${finalStatus}`)
        return { status: finalStatus, attempt, plan: plan.kind }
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
    await restoreQuietly('exhausted')
    return { status: GUARD_RESULT.EXHAUSTED, attempts: budget.attempts, error: lastError }
  }

  return {
    handleOnce,
    judge,
    readProbe,
    ensureProbe,
    capture,
              _internal: { buildPlan, dispatchDrag, dispatchClick, dispatchText, dispatchGridDrag, waitForClear, recognizeWithRetry, restoreQuietly, guessSubmitPoint },
  }
}
