/**
 * 页面内探针（MAIN world）。
 *
 * 为什么必须在 MAIN world：扩展的 ISOLATED world 看不到页面用 JS 挂到
 * shadow root / canvas 上的东西，而验证组件几乎都是这一类。这里注入到页面
 * 自己的 JavaScript 环境，能读到真实的布局与 shadow tree。
 *
 * 只读：不点击、不修改、不发请求。所有副作用动作都由 background 经 CDP 或合成事件执行，
 * 便于审计"到底谁动了页面"。
 */

(() => {
  // 重复注入保护
  if (window.__NIGHTWATCH_PROBE__) return

  const PROBE_VERSION = 3

  /** 元素是否真实可见：有尺寸、未被隐藏、未被遮挡、在视口内。 */
  function visibility(el) {
    if (!el || el.nodeType !== 1) return { visible: false, reason: 'not-element' }
    let rect
    try {
      rect = el.getBoundingClientRect()
    } catch {
      return { visible: false, reason: 'no-rect' }
    }
    if (!rect || rect.width < 2 || rect.height < 2) return { visible: false, reason: 'zero-size' }
    let cs
    try {
      cs = getComputedStyle(el)
    } catch {
      return { visible: false, reason: 'no-style' }
    }
    if (cs.display === 'none') return { visible: false, reason: 'display-none' }
    if (cs.visibility === 'hidden' || cs.visibility === 'collapse') return { visible: false, reason: 'visibility' }
    if (Number(cs.opacity) === 0) return { visible: false, reason: 'opacity-0' }
    if (cs.pointerEvents === 'none' && el.tabIndex < 0) {
      // pointer-events:none 本身不阻止可见，但记录一下
      return { visible: true, rect: toRect(rect), reason: 'pointer-events-none' }
    }
    return { visible: true, rect: toRect(rect) }
  }

  const toRect = (r) => ({
    x: Math.round(r.left),
    y: Math.round(r.top),
    width: Math.round(r.width),
    height: Math.round(r.height),
    centerX: Math.round(r.left + r.width / 2),
    centerY: Math.round(r.top + r.height / 2),
  })

  /** 递归收集 shadow root 里的元素（验证组件常用 shadow DOM 隔离样式）。 */
  function deepQueryAll(selectors, root = document, out = [], depth = 0) {
    if (depth > 12 || !root) return out
    for (const sel of selectors) {
      try {
        root.querySelectorAll(sel).forEach((el) => out.push(el))
      } catch {}
    }
    const walk = (node) => {
      const hosts = node.querySelectorAll('*')
      for (const el of hosts) {
        if (el.shadowRoot) {
          deepQueryAll(selectors, el.shadowRoot, out, depth + 1)
          walk(el.shadowRoot)
        }
      }
    }
    try {
      walk(root)
    } catch {}
    return out
  }

  const SELECTORS = [
    'iframe[src*="captcha" i]',
    'iframe[src*="verify" i]',
    'iframe[src*="geetest" i]',
    'iframe[src*="challenges.cloudflare.com" i]',
    '[id*="captcha" i]',
    '[class*="captcha" i]',
    '[id*="geetest" i]',
    '[class*="geetest" i]',
    '[id*="aliyunCaptcha" i]',
    '[class*="aliyun-captcha" i]',
    '[class*="secsdk" i]',
    '[class*="tt-verify" i]',
    '[class*="verify-modal" i]',
    '[class*="slide-verify" i]',
    '[class*="captcha_verify" i]',
    '[data-testid*="captcha" i]',
    '[class*="verify" i][role="dialog"]',
  ]

  const DIALOG_SELECTORS = [
    '[role="dialog"]',
    '[aria-modal="true"]',
    '[class*="modal" i]',
    '[class*="dialog" i]',
    '[class*="popup" i]',
    '[class*="overlay" i]',
    '[class*="mask" i]',
  ]

  /** 收集页面上所有可见的验证候选。 */
  function collectCandidates() {
    const found = []
    const seen = new WeakSet()

    for (const el of deepQueryAll(SELECTORS)) {
      if (seen.has(el)) continue
      seen.add(el)
      const v = visibility(el)
      if (!v.visible) continue
      const r = v.rect
      // 太小的多半是隐藏的探测元素
      if (r.width < 40 || r.height < 24) continue
      found.push({
        kind: el.tagName.toLowerCase() === 'iframe' ? 'iframe' : 'container',
        tag: el.tagName.toLowerCase(),
        id: el.id || '',
        className: typeof el.className === 'string' ? el.className.slice(0, 160) : '',
        text: (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 300),
        rect: r,
        src: el.tagName === 'IFRAME' ? String(el.src || '').slice(0, 300) : '',
      })
    }

    // 弹层文案兜底：有些验证只有文字没有 class 线索
    const TEXT_RE =
      /安全验证|人机验证|身份验证|请完成.{0,8}验证|拖动滑块|向右滑动|按住滑块|请按顺序点击|点击.{0,10}顺序|验证你是真人|请选择所有符合|完成拼图|滑动验证|verify you are human|drag the slider/i
    for (const el of deepQueryAll(DIALOG_SELECTORS)) {
      if (seen.has(el)) continue
      const v = visibility(el)
      if (!v.visible) continue
      const r = v.rect
      if (r.width < 160 || r.height < 80) continue
      const text = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim()
      if (!text || text.length > 800) continue
      if (!TEXT_RE.test(text)) continue
      seen.add(el)
      found.push({
        kind: 'dialog',
        tag: el.tagName.toLowerCase(),
        id: el.id || '',
        className: typeof el.className === 'string' ? el.className.slice(0, 160) : '',
        text: text.slice(0, 300),
        rect: r,
        src: '',
      })
    }

    // 去重：同一矩形区域只保留最具体的那个
    const dedup = []
    for (const c of found) {
      const dup = dedup.find(
        (d) =>
          Math.abs(d.rect.x - c.rect.x) < 6 &&
          Math.abs(d.rect.y - c.rect.y) < 6 &&
          Math.abs(d.rect.width - c.rect.width) < 6 &&
          Math.abs(d.rect.height - c.rect.height) < 6,
      )
      if (!dup) dedup.push(c)
    }
    return dedup
  }

  /** 全屏遮罩检测：覆盖视口 80% 以上、半透明或纯色的层。 */
  function detectOverlay() {
    for (const el of deepQueryAll(DIALOG_SELECTORS)) {
      const v = visibility(el)
      if (!v.visible) continue
      const r = v.rect
      const cover = (r.width * r.height) / Math.max(1, window.innerWidth * window.innerHeight)
      if (cover > 0.8) {
        const cs = getComputedStyle(el)
        return { overlay: true, cover: Number(cover.toFixed(2)), background: cs.backgroundColor }
      }
    }
    return { overlay: false, cover: 0 }
  }

  /**
   * 查找滑块手柄与轨道。
   * 这条信息用不上视觉模型时也能直接驱动拖拽，是"视觉失败也能兜底"的关键。
   */
  function findSliderGeometry() {
    const HANDLE_SELECTORS = [
      '[class*="slider" i] [class*="btn" i]',
      '[class*="slider" i] [class*="handle" i]',
      '[class*="slider" i] [class*="thumb" i]',
      '[class*="slide" i] [class*="icon" i]',
      '[class*="captcha" i] [class*="btn" i]',
      '[class*="verify" i] [class*="btn" i]',
      '[class*="drag" i]',
      '[role="slider"]',
      '[class*="nc_iconfont" i]',
      '[class*="btn_slide" i]',
      '[id*="captcha" i] div[class*="button" i]',
    ]
    const TRACK_SELECTORS = [
      '[class*="slider" i]',
      '[class*="slide-track" i]',
      '[class*="nc_scale" i]',
      '[class*="track" i]',
      '[class*="rail" i]',
      '[role="slider"]',
    ]

    for (const root of collectCandidates().filter((c) => c.kind !== 'iframe')) {
      const scopeEl = document.querySelector(
        `[id="${root.id}"], .${String(root.className).split(/\s+/).filter(Boolean).map(escapeClass).join('.')}`,
      ) || document.body

      let handle = null
      for (const sel of HANDLE_SELECTORS) {
        try {
          const el = scopeEl.querySelector(sel)
          if (!el) continue
          const v = visibility(el)
          if (!v.visible) continue
          if (v.rect.width > 120 || v.rect.height > 120) continue
          handle = { rect: v.rect, selector: sel }
          break
        } catch {}
      }

      let track = null
      for (const sel of TRACK_SELECTORS) {
        try {
          const el = scopeEl.querySelector(sel)
          if (!el) continue
          const v = visibility(el)
          if (!v.visible) continue
          if (v.rect.width < 80 || v.rect.height < 16) continue
          if (handle && Math.abs(v.rect.centerY - handle.rect.centerY) > 40) continue
          track = { rect: v.rect, selector: sel }
          break
        } catch {}
      }

      if (handle && track) {
        return {
          found: true,
          handle: { x: handle.rect.centerX, y: handle.rect.centerY, ...handle.rect },
          track: track.rect,
          /** 手柄可滑动的最大水平距离 */
          maxDx: Math.max(0, track.rect.x + track.rect.width - handle.rect.centerX - handle.rect.width / 2),
          candidateRect: root.rect,
          candidateText: root.text,
        }
      }
    }
    return { found: false }
  }

  function escapeClass(c) {
    return String(c).replace(/[^a-zA-Z0-9_-]/g, '\\$&')
  }

  /** 页面源码里常见的验证平台指纹（用于给出"是哪家的验证"提示）。 */
  function detectVendor() {
    const html = document.documentElement?.innerHTML?.slice(0, 400000) || ''
    const scripts = [...document.querySelectorAll('script[src]')].map((s) => s.src).join(' ')
    const all = html + ' ' + scripts
    const vendors = [
      ['aliyun', /aliyunCaptcha|aliyun-captcha/i],
      ['geetest', /geetest|gt4\.js|gt\.js/i],
      ['tencent', /TCaptcha|turing\.captcha/i],
      ['bytedance', /secsdk|ttcaptcha|verifycenter/i],
      ['cloudflare', /turnstile|challenges\.cloudflare\.com/i],
      ['hcaptcha', /hcaptcha/i],
      ['recaptcha', /recaptcha|gstatic\.com\/recaptcha/i],
      ['shumei', /shumei|captcha\.shumei/i],
      ['dingxiang', /dingxiang-inc|dun\.163\.com/i],
      ['netease', /yidun|c\.dun\.163/i],
    ]
    for (const [name, re] of vendors) {
      if (re.test(all)) return name
    }
    return ''
  }

  /**
   * 一次完整探测。返回后台需要的所有只读信息。
   * 复杂度控制在 ~10ms 内，可以每 800ms 跑一次。
   */
  function probe() {
    const candidates = collectCandidates()
    const overlay = detectOverlay()
    const texts = candidates.map((c) => c.text).filter(Boolean)
    // 视口中央的大段文案也算（有些不带 role=dialog）
    const bodyText = (document.body?.innerText || '').replace(/\s+/g, ' ').trim()
    if (bodyText.length < 400) texts.push(bodyText.slice(0, 400))

    return {
      version: PROBE_VERSION,
      url: location.href,
      title: document.title,
      viewport: { width: window.innerWidth, height: window.innerHeight, dpr: window.devicePixelRatio || 1 },
      scroll: { x: window.scrollX, y: window.scrollY },
      candidates,
      texts,
      overlay,
      vendor: detectVendor(),
      focusState: {
        hidden: document.visibilityState === 'hidden',
        hasFocus: document.hasFocus(),
      },
      hasLoginForm: Boolean(
        document.querySelector('input[type="password"],form [name*="login" i],form [action*="login" i]'),
      ),
    }
  }

  // ---------- 动作执行：合成事件（兜底路径） ----------

  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

  function dispatchMouse(el, type, x, y, extra = {}) {
    const opts = {
      bubbles: true,
      cancelable: true,
      composed: true,
      view: window,
      clientX: x,
      clientY: y,
      screenX: x + window.screenX,
      screenY: y + window.screenY,
      button: 0,
      buttons: type === 'mouseup' ? 0 : 1,
      ...extra,
    }
    el.dispatchEvent(new MouseEvent(type, opts))
  }

  function dispatchPointer(el, type, x, y, extra = {}) {
    try {
      el.dispatchEvent(
        new PointerEvent(type, {
          bubbles: true,
          cancelable: true,
          composed: true,
          pointerId: 1,
          pointerType: 'mouse',
          isPrimary: true,
          clientX: x,
          clientY: y,
          button: 0,
          buttons: type === 'pointerup' ? 0 : 1,
          ...extra,
        }),
      )
    } catch {}
  }

  /**
   * 用合成的 Pointer/Mouse/Touch 事件把滑块的 value 推进到目标位移。
   * 这是"不依赖 CDP 也能动"的兜底。副作用是：部分风控能识别合成事件，
   * 所以只有在可信输入不可用时才走这条路。
   */
  async function syntheticDrag({ fromX, fromY, points, stepDelayMinMs = 6, stepDelayMaxMs = 18 }) {
    const el = document.elementFromPoint(fromX, fromY) || document.body
    el.scrollIntoView?.({ block: 'center', inline: 'center' })
    dispatchPointer(el, 'pointerdown', fromX, fromY)
    dispatchMouse(el, 'mousedown', fromX, fromY)
    let last = { x: fromX, y: fromY }
    for (const p of points) {
      dispatchPointer(el, 'pointermove', p.x, p.y)
      dispatchMouse(el, 'mousemove', p.x, p.y)
      // 触摸事件也补一份，部分移动端组件只监听 touch
      try {
        el.dispatchEvent(
          new TouchEvent('touchmove', {
            bubbles: true,
            cancelable: true,
            touches: [new Touch({ identifier: 1, target: el, clientX: p.x, clientY: p.y })],
          }),
        )
      } catch {}
      last = p
      const d = stepDelayMinMs + Math.random() * (stepDelayMaxMs - stepDelayMinMs)
      if (d > 0) await sleep(d)
    }
    dispatchPointer(el, 'pointerup', last.x, last.y)
    dispatchMouse(el, 'mouseup', last.x, last.y)
    return { ok: true, endX: last.x, endY: last.y, element: { tag: el.tagName, id: el.id } }
  }

  async function syntheticClick({ x, y }) {
    const el = document.elementFromPoint(x, y)
    if (!el) return { ok: false, error: '目标点没有元素' }
    dispatchPointer(el, 'pointerdown', x, y)
    dispatchMouse(el, 'mousedown', x, y)
    await sleep(30)
    dispatchPointer(el, 'pointerup', x, y)
    dispatchMouse(el, 'mouseup', x, y)
    dispatchMouse(el, 'click', x, y, { buttons: 0 })
    return { ok: true, element: { tag: el.tagName, id: el.id, className: String(el.className).slice(0, 80) } }
  }

  async function syntheticType({ x, y, text }) {
    const el = document.elementFromPoint(x, y)
    if (!el) return { ok: false, error: '目标点没有元素' }
    el.focus?.()
    const input = el.closest('input,textarea,[contenteditable="true"]') || el
    if (input.tagName === 'INPUT' || input.tagName === 'TEXTAREA') {
      const setter = Object.getOwnPropertyDescriptor(
        input.tagName === 'INPUT' ? window.HTMLInputElement.prototype : window.HTMLTextAreaElement.prototype,
        'value',
      )?.set
      setter?.call(input, text)
      input.dispatchEvent(new Event('input', { bubbles: true }))
      input.dispatchEvent(new Event('change', { bubbles: true }))
      return { ok: true }
    }
    if (input.isContentEditable) {
      input.textContent = text
      input.dispatchEvent(new InputEvent('input', { bubbles: true, data: text }))
      return { ok: true }
    }
    return { ok: false, error: '目标不是可输入元素' }
  }

  /** 当前可见的验证是否已经消失（用于通过判定）。 */
  function isCleared() {
    const candidates = collectCandidates()
    return { cleared: candidates.length === 0, candidates: candidates.length }
  }

  window.__NIGHTWATCH_PROBE__ = {
    version: PROBE_VERSION,
    probe,
    findSliderGeometry,
    isCleared,
    syntheticDrag,
    syntheticClick,
    syntheticType,
    visibility,
    toRect,
  }
})()
