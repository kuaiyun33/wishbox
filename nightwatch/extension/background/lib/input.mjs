/**
 * 可信输入层：用 chrome.debugger 走真实 CDP Input 域。
 *
 * 为什么需要它：
 *   合成事件（dispatchEvent）在 event.isTrusted === false，主流风控都能识别。
 *   CDP 的 Input.dispatchMouseEvent 走浏览器输入管线，isTrusted === true，
 *   是目前扩展里能拿到的最接近"真人"的输入。
 *
 * 失败时（用户没允许调试、devtools 已占用、跨域 iframe 限制）返回明确原因，
 * 由编排层决定降级到合成事件还是停机——绝不静默失败。
 */

/** 我们把 debugger 挂到哪个 tab 上 */
const attached = new Map() // tabId -> { at, reason }

const debuggerApi = () => {
  const api = globalThis.chrome?.debugger
  if (!api) throw new Error('当前环境没有 chrome.debugger 权限')
  return api
}

/** 判断错误是否属于"可以换 tab 再试"的类型。 */
function classifyAttachError(message = '') {
  const m = String(message)
  if (/Cannot attach|already attached/i.test(m)) return { code: 'ALREADY_ATTACHED', retryable: true }
  if (/Another debugger|DevTools/i.test(m)) return { code: 'DEVTOOLS_OCCUPIED', retryable: false }
  if (/not allowed|permission/i.test(m)) return { code: 'PERMISSION_DENIED', retryable: false }
  return { code: 'ATTACH_FAILED', retryable: true }
}

/**
 * 确保 tab 已挂上 debugger。
 * @returns {Promise<{ok:boolean, code?:string, error?:string}>}
 */
export async function ensureAttached(tabId, { signal = null } = {}) {
  const api = debuggerApi()
  if (attached.has(tabId)) return { ok: true, reused: true }
  try {
    await new Promise((resolve, reject) => {
      let settled = false
      api.attach({ tabId }, '1.3', () => {
        if (settled) return
        settled = true
        const err = chrome.runtime.lastError
        if (err) reject(new Error(err.message))
        else resolve()
      })
      if (signal) {
        signal.addEventListener(
          'abort',
          () => {
            if (settled) return
            settled = true
            reject(new Error('aborted'))
          },
          { once: true },
        )
      }
    })
    attached.set(tabId, { at: Date.now() })
    return { ok: true, reused: false }
  } catch (e) {
    const info = classifyAttachError(e?.message)
    return { ok: false, ...info, error: e?.message || String(e) }
  }
}

/** 释放挂载 */
export async function detach(tabId) {
  const api = debuggerApi()
  if (!attached.has(tabId)) return { ok: true, already: true }
  try {
    await new Promise((resolve) => api.detach({ tabId }, () => resolve()))
  } catch {}
  attached.delete(tabId)
  return { ok: true }
}

export function isAttached(tabId) {
  return attached.has(tabId)
}

/** 发一条 CDP 命令 */
export function send(tabId, method, params = {}) {
  const api = debuggerApi()
  return new Promise((resolve, reject) => {
    api.sendCommand({ tabId }, method, params, (result) => {
      const err = chrome.runtime.lastError
      if (err) reject(new Error(err.message))
      else resolve(result)
    })
  })
}

/**
 * 可信拖拽：完整按下 → 分段移动 → 松开。
 * 每步之间按传入的 delayMs 等待，模拟人手速度。
 */
export async function trustedDrag(tabId, { from, points, grabDelayMs = 80, delays = [] }) {
  await send(tabId, 'Input.dispatchMouseEvent', {
    type: 'mouseMoved',
    x: Math.round(from.x),
    y: Math.round(from.y),
    button: 'none',
    buttons: 0,
  })
  if (grabDelayMs > 0) await sleep(grabDelayMs)

  await send(tabId, 'Input.dispatchMouseEvent', {
    type: 'mousePressed',
    x: Math.round(from.x),
    y: Math.round(from.y),
    button: 'left',
    buttons: 1,
    clickCount: 1,
  })

  for (let i = 0; i < points.length; i += 1) {
    const p = points[i]
    await send(tabId, 'Input.dispatchMouseEvent', {
      type: 'mouseMoved',
      x: Math.round(p.x),
      y: Math.round(p.y),
      button: 'left',
      buttons: 1,
    })
    const d = delays[i] ?? 8
    if (d > 0) await sleep(d)
  }

  const last = points[points.length - 1] || from
  await send(tabId, 'Input.dispatchMouseEvent', {
    type: 'mouseReleased',
    x: Math.round(last.x),
    y: Math.round(last.y),
    button: 'left',
    buttons: 0,
    clickCount: 1,
  })
  return { ok: true, end: last }
}

/** 可信点击 */
export async function trustedClick(tabId, { x, y, preDelayMs = 100 }) {
  await send(tabId, 'Input.dispatchMouseEvent', { type: 'mouseMoved', x: Math.round(x), y: Math.round(y), button: 'none', buttons: 0 })
  if (preDelayMs > 0) await sleep(preDelayMs)
  await send(tabId, 'Input.dispatchMouseEvent', {
    type: 'mousePressed',
    x: Math.round(x),
    y: Math.round(y),
    button: 'left',
    buttons: 1,
    clickCount: 1,
  })
  await sleep(40)
  await send(tabId, 'Input.dispatchMouseEvent', {
    type: 'mouseReleased',
    x: Math.round(x),
    y: Math.round(y),
    button: 'left',
    buttons: 0,
    clickCount: 1,
  })
  return { ok: true }
}

/** 可信输入文本（先点焦点，再逐字输入） */
export async function trustedType(tabId, { x, y, text }) {
  await trustedClick(tabId, { x, y, preDelayMs: 80 })
  await send(tabId, 'Input.insertText', { text })
  return { ok: true, length: String(text).length }
}

/** 截取可视区域，返回 base64（不含 data: 前缀） */
export async function captureViewport(tabId, { format = 'png', quality = 92 } = {}) {
  const res = await send(tabId, 'Page.captureScreenshot', {
    format,
    quality: format === 'jpeg' ? quality : undefined,
    fromSurface: true,
    captureBeyondViewport: false,
  })
  return res?.data || ''
}

/** 截取整页（用于留档；验证判定只用视口图） */
export async function captureFullPage(tabId, { format = 'png' } = {}) {
  const metrics = await send(tabId, 'Page.getLayoutMetrics').catch(() => null)
  const size = metrics?.cssContentSize
  const res = await send(tabId, 'Page.captureScreenshot', {
    format,
    fromSurface: true,
    captureBeyondViewport: Boolean(size),
    ...(size ? { clip: { x: 0, y: 0, width: Math.ceil(size.width), height: Math.ceil(size.height), scale: 1 } } : {}),
  })
  return res?.data || ''
}

/** 读取当前视口尺寸（含 dpr），用于把归一化坐标换算成像素 */
export async function getViewportMetrics(tabId) {
  const res = await send(tabId, 'Page.getLayoutMetrics').catch(() => null)
  const vv = res?.cssVisualViewport
  if (vv) return { width: Math.round(vv.clientWidth), height: Math.round(vv.clientHeight) }
  return null
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
