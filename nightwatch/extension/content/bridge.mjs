/**
 * 内容脚本（ISOLATED world）。
 *
 * 职责边界：
 *   - 以固定节奏轮询 MAIN world 探针，拿到候选/遮罩/滑块几何。
 *   - 挂钩 fetch / XHR / PerformanceObserver，收集"可疑的验证服务请求"。
 *   - 把原始信号发给 background，由 background 用 signals.mjs 做融合判定。
 *   - 收到 background 指令后，调用探针执行动作（兜底路径），或等 background 用 CDP 做可信输入。
 *
 * 这里不做判定，也不做重试：所有策略都在 background，保证单一决策点。
 *
 * ⚠️ 重要约束：MV3 的 content script 是【经典脚本】，不是 ES module。
 *    任何 `import` 都会让整个脚本抛 SyntaxError 而完全不执行。
 *    所以本文件不能引入 signals.mjs，需要的常量必须内联（下面 VERIFY_NETWORK_PATTERNS）。
 *    修改这里的模式列表时，请同步 signals.mjs，tests/unit.test.mjs 会校验两边一致。
 */

/** 与 background/lib/signals.mjs 的 VERIFY_NETWORK_PATTERNS 保持一致（content script 无法 import）。 */
const VERIFY_NETWORK_PATTERNS = Object.freeze([
  /captcha/i,
  /verify/i,
  /secsdk/i,
  /ttcaptcha/i,
  /geetest/i,
  /aliyuncaptcha/i,
  /baxia/i,
  /cf-challenge/i,
  /challenges\.cloudflare\.com/i,
  /hcaptcha/i,
  /recaptcha/i,
  /turnstile/i,
  /shumei/i,
  /fengkong/i,
  /riskcontrol/i,
  /smcaptcha/i,
])

const STATE = {
  running: true,
  networkUrls: [],
  lastProbe: null,
  pollTimer: null,
  injected: false,
  installRequested: false,
}

const NETWORK_BUFFER_MAX = 60

/** 保留最近的疑似验证请求（按配置窗口裁剪） */
function rememberNetworkUrl(url) {
  const s = String(url || '')
  if (!s) return
  if (!VERIFY_NETWORK_PATTERNS.some((re) => re.test(s))) return
  if (STATE.networkUrls.includes(s)) return
  STATE.networkUrls.push(s)
  if (STATE.networkUrls.length > NETWORK_BUFFER_MAX) STATE.networkUrls.shift()
}

/** 挂钩 fetch：只记录，不改变行为。 */
function hookFetch() {
  if (!window.fetch || window.fetch.__nightwatchHooked) return
  const original = window.fetch
  const wrapped = function (...args) {
    try {
      const input = args[0]
      const url = typeof input === 'string' ? input : input?.url || ''
      rememberNetworkUrl(url)
    } catch {}
    return original.apply(this, args)
  }
  wrapped.__nightwatchHooked = true
  window.fetch = wrapped
  try {
    window.fetch.toString = () => original.toString()
  } catch {}
}

/** 挂钩 XHR */
function hookXhr() {
  if (!window.XMLHttpRequest || window.XMLHttpRequest.prototype.open.__nightwatchHooked) return
  const originalOpen = window.XMLHttpRequest.prototype.open
  const wrappedOpen = function (method, url, ...rest) {
    try {
      rememberNetworkUrl(url)
    } catch {}
    return originalOpen.call(this, method, url, ...rest)
  }
  wrappedOpen.__nightwatchHooked = true
  window.XMLHttpRequest.prototype.open = wrappedOpen
}

/** 资源级兜底：有些验证 iframe 是在 HTML 里直接写的，fetch 钩不到。 */
function observeResources() {
  try {
    const obs = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) rememberNetworkUrl(entry.name)
    })
    obs.observe({ type: 'resource', buffered: true })
    STATE.resourceObserver = obs
  } catch {}
}

/**
 * 把探针脚本注入 MAIN world。
 * manifest 里用 content_scripts.world=MAIN 单独注入一份也可以，
 * 但那样拿不到 ISOLATED 侧的控制，所以统一在这里注入并做握手。
 */
function ensureInjected() {
  if (STATE.injected) return Promise.resolve(true)
  return new Promise((resolve) => {
    // manifest 已声明 web_accessible_resources，可直接 src 引入
    const url = chrome.runtime.getURL('injected/probe.mjs')
    const existing = document.querySelector('script[data-nightwatch-probe="1"]')
    const done = () => {
      const ready = typeof window.__NIGHTWATCH_PROBE__ !== 'undefined'
      STATE.injected = ready
      resolve(ready)
    }
    if (existing) return done()
    const s = document.createElement('script')
    s.src = url
    s.dataset.nightwatchProbe = '1'
    s.onload = done
    s.onerror = () => resolve(false)
    ;(document.head || document.documentElement).appendChild(s)
    // 兜底：有些 CSP 会拦 inline，但 src 一般放行；再给一个短超时
    setTimeout(done, 500)
  })
}

/** 主 world 探针里跑一个方法，返回 Promise。 */
function callProbe(method, arg) {
  return new Promise((resolve) => {
    if (typeof window.__NIGHTWATCH_PROBE__?.[method] !== 'function') {
      return resolve({ ok: false, error: 'probe-not-ready' })
    }
    try {
      const result = window.__NIGHTWATCH_PROBE__[method](arg)
      if (result && typeof result.then === 'function') {
        result.then(
          (v) => resolve(v ?? { ok: true }),
          (e) => resolve({ ok: false, error: String(e?.message || e) }),
        )
      } else {
        resolve(result ?? { ok: true })
      }
    } catch (e) {
      resolve({ ok: false, error: String(e?.message || e) })
    }
  })
}

/** 组装一次探测结果并上报。 */
async function tick() {
  if (!STATE.running) return
  const probeReady = await ensureInjected()
  if (!probeReady) {
    scheduleNext(2000)
    return
  }
  const probe = await callProbe('probe')
  if (!probe || probe.error) {
    scheduleNext(2000)
    return
  }
  STATE.lastProbe = probe

  // 网络窗口裁剪：只保留最近 networkWindowMs 内出现的（缓冲本身没有时间戳时直接用长度控制）
  const payload = {
    kind: 'probe',
    url: probe.url,
    title: probe.title,
    viewport: probe.viewport,
    candidates: probe.candidates,
    texts: probe.texts,
    overlay: probe.overlay,
    vendor: probe.vendor,
    focusState: probe.focusState,
    hasLoginForm: probe.hasLoginForm,
    networkUrls: STATE.networkUrls.slice(-20),
    at: Date.now(),
  }

  try {
    const res = await chrome.runtime.sendMessage({ type: 'NIGHTWATCH_PROBE', payload })
    if (res?.nextPollMs && res.nextPollMs !== STATE.currentPollMs) {
      scheduleNext(res.nextPollMs)
      return
    }
    // 后台可以在响应里带上"请执行的动作"
    if (res?.actions?.length) {
      for (const action of res.actions) await runAction(action)
    }
  } catch {
    // background 未唤醒或扩展重载，忽略这一拍
  }
  scheduleNext(STATE.currentPollMs || 800)
}

function scheduleNext(ms) {
  STATE.currentPollMs = ms
  clearTimeout(STATE.pollTimer)
  STATE.pollTimer = setTimeout(tick, Math.max(200, ms))
}

/** 执行 background 指定的动作，走合成事件路径。 */
async function runAction(action) {
  const { op } = action || {}
  if (op === 'drag') {
    const r = await callProbe('syntheticDrag', {
      fromX: action.fromX,
      fromY: action.fromY,
      points: action.points || [],
      stepDelayMinMs: action.stepDelayMinMs,
      stepDelayMaxMs: action.stepDelayMaxMs,
    })
    return reportActionResult(action, r)
  }
  if (op === 'click') {
    const r = await callProbe('syntheticClick', { x: action.x, y: action.y })
    return reportActionResult(action, r)
  }
  if (op === 'type') {
    const r = await callProbe('syntheticType', { x: action.x, y: action.y, text: action.text })
    return reportActionResult(action, r)
  }
  if (op === 'sliderGeometry') {
    return callProbe('findSliderGeometry')
  }
  return { ok: false, error: `未知动作 ${op}` }
}

function reportActionResult(action, result) {
  try {
    chrome.runtime.sendMessage({
      type: 'NIGHTWATCH_ACTION_RESULT',
      payload: { actionId: action.id, op: action.op, path: 'synthetic', result, at: Date.now() },
    })
  } catch {}
  return result
}

/** 后台主动请求：同步执行、拿结果。 */
chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg?.type === 'NIGHTWATCH_CALL') {
    const { method, arg } = msg
    callProbe(method, arg).then((r) => sendResponse(r))
    return true
  }
  if (msg?.type === 'NIGHTWATCH_SET_POLL') {
    STATE.currentPollMs = Math.max(200, Number(msg.ms) || 800)
    scheduleNext(STATE.currentPollMs)
    sendResponse({ ok: true, pollMs: STATE.currentPollMs })
    return false
  }
  if (msg?.type === 'NIGHTWATCH_PAUSE') {
    STATE.running = false
    clearTimeout(STATE.pollTimer)
    sendResponse({ ok: true })
    return false
  }
  if (msg?.type === 'NIGHTWATCH_RESUME') {
    STATE.running = true
    tick()
    sendResponse({ ok: true })
    return false
  }
  return false
})

/** 启动：先挂钩网络，再开始轮询。 */
hookFetch()
hookXhr()
observeResources()

chrome.runtime
  .sendMessage({ type: 'NIGHTWATCH_CONTENT_READY', payload: { url: location.href, at: Date.now() } })
  .catch(() => {})

scheduleNext(600)
