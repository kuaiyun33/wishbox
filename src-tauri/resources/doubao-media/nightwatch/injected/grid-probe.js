/**
 * 九宫格元素探针：在每个 frame 的自身文档内读取布局、选中状态和提交点击回执。
 * 跨域通信仅提供快照与受前置条件约束的提交，不接受任意脚本或任意元素点击。
 */
(() => {
  if (window.__WISHBOX_GRID__) return
  const channel = 'wishbox-grid-v1'
  const localOrigin = (value) => {
    try { const url = new URL(value); return url.protocol === 'http:' && ['localhost', '127.0.0.1'].includes(url.hostname) }
    catch { return false }
  }
  const trustedParent = (origin) => (location.origin === 'https://rmc.bytedance.com'
    && location.pathname.startsWith('/verifycenter/captcha/') && origin === 'https://www.doubao.com')
    || (localOrigin(location.origin) && localOrigin(origin))
  const instance = crypto.randomUUID()
  let activeChallenge = null
  let providerResult = null
  // 当前 SDK 的父窗口协议为 JSON 字符串 {type:"success",data:...}。
  // 只保留事件类型；不读取或记录 data 中的验证凭据。
  if (window === window.top) window.addEventListener('message', (event) => {
    if (!event.isTrusted || !activeChallenge?.armed || event.source !== activeChallenge.source
      || event.origin !== activeChallenge.origin) return
    let message
    try { message = JSON.parse(event.data) } catch { return }
    if (!['success', 'close', 'error'].includes(message?.type)) return
    providerResult = { challengeId: activeChallenge.id, status: message.type, source: 'provider_message', at: Date.now() }
  })
  let revision = 0
  let identity = ''
  let submitElement = null
  let submitClicks = 0
  let trustedClicks = 0
  let eventSequence = 0
  const inputEvents = []
  const describe = (el) => el?.nodeType === 1 ? {
    tag: el.tagName, id: el.id, className: String(el.className?.baseVal ?? el.className ?? ''),
    role: el.getAttribute('role'), draggable: el.getAttribute('draggable'),
    selected: el.getAttribute('aria-selected'), checked: el.getAttribute('aria-checked'),
    rect: rect(el),
  } : null
  for (const type of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel', 'mousedown', 'mousemove', 'mouseup', 'dragstart', 'dragenter', 'dragover', 'drop', 'dragend', 'click']) {
    document.addEventListener(type, (event) => {
      if ((type === 'mousemove' || type === 'pointermove') && !event.buttons) return
      inputEvents.push({ seq: ++eventSequence, at: Date.now(), type, x: event.clientX, y: event.clientY,
        buttons: event.buttons, trusted: event.isTrusted, defaultPrevented: event.defaultPrevented,
        target: describe(event.target) })
      if (inputEvents.length > 512) inputEvents.shift()
    }, true)
  }
  const rect = (el) => {
    const r = el.getBoundingClientRect()
    return { x: r.left, y: r.top, width: r.width, height: r.height }
  }
  const visible = (el) => {
    const r = el.getBoundingClientRect()
    const s = getComputedStyle(el)
    let opacity = 1
    for (let node = el; node; node = node.parentElement) opacity *= Number(getComputedStyle(node).opacity)
    return r.width > 2 && r.height > 2 && r.right > 0 && r.bottom > 0 && r.left < innerWidth && r.top < innerHeight
      && s.display !== 'none' && s.visibility === 'visible' && opacity >= 0.1
  }
  const hit = (el) => {
    const r = el.getBoundingClientRect()
    const target = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)
    return Boolean(target && (el === target || el.contains(target)))
  }
  const label = (el) => (el.innerText || el.getAttribute('aria-label') || el.value || '').trim()

  /** 按实际行列验证 3×3；豆包实测使用 canvas，不能只查 img。 */
  function gridImages() {
    const images = [...document.querySelectorAll('img,canvas')].filter((el) => {
      if (el.matches('canvas.drager') || el.closest('.play-guide-mask')) return false
      const r = el.getBoundingClientRect()
      return visible(el) && r.width >= 40 && r.height >= 40 && Math.abs(r.width - r.height) <= Math.max(r.width, r.height) * 0.25
    })
    const groups = []
    for (const seed of images) {
      const size = seed.getBoundingClientRect()
      const group = images.filter((el) => {
        const r = el.getBoundingClientRect()
        return Math.abs(r.width - size.width) <= size.width * 0.22 && Math.abs(r.height - size.height) <= size.height * 0.22
      })
      if (group.length !== 9 || groups.some((g) => g.every((cell) => group.includes(cell.img)))) continue
      const cells = group.map((img) => {
        let el = img
        while (el.parentElement && el.parentElement !== document.body) {
          const p = el.parentElement
          const r = p.getBoundingClientRect()
          if (p.querySelectorAll('img,canvas').length !== 1 || r.width > size.width * 1.3 || r.height > size.height * 1.3) break
          el = p
        }
        return { el, img, r: rect(el) }
      }).sort((a, b) => (a.r.y + a.r.height / 2) - (b.r.y + b.r.height / 2))
      for (let row = 0; row < 3; row++) {
        const line = cells.slice(row * 3, row * 3 + 3).sort((a, b) => a.r.x - b.r.x)
        cells.splice(row * 3, 3, ...line)
      }
      const close = (a, b) => Math.abs(a - b) <= 8
      const valid = cells.every((cell, i) => {
        const row = Math.floor(i / 3), col = i % 3
        return close(cell.r.y, cells[row * 3].r.y) && close(cell.r.x, cells[col].r.x)
          && (col === 0 || cell.r.x >= cells[i - 1].r.x + cells[i - 1].r.width)
          && (row === 0 || cell.r.y >= cells[i - 3].r.y + cells[i - 3].r.height)
      })
      if (valid) groups.push(cells)
    }
    return groups.length === 1 ? groups[0] : null
  }

  /** canvas 内容指纹用于识别换题；不读取组件内部答案或请求凭据。 */
  function imageIdentity(image) {
    if (image.tagName !== 'CANVAS') return image.currentSrc || image.src
    const pixels = image.getContext('2d').getImageData(0, 0, image.width, image.height).data
    let hash = 2166136261
    for (const byte of pixels) hash = Math.imul(hash ^ byte, 16777619)
    return `${image.width}x${image.height}:${hash >>> 0}`
  }

  /** 读取控件语义；字节图块的蓝框仅在同时存在移除标记时计为已选中。 */
  function selected(cell) {
    const nodes = [cell.el, ...cell.el.querySelectorAll('*')]
    for (const node of nodes) {
      if (node.matches('input[type="checkbox"]')) return node.checked
      for (const name of ['aria-checked', 'aria-selected', 'data-selected']) {
        if (node.getAttribute(name) === 'true') return true
      }
      if (/(?:^|[\s_-])(?:selected|checked)(?:$|[\s_-])/i.test(node.className?.baseVal ?? node.className ?? '')) return true
    }
    const style = getComputedStyle(cell.el)
    const rgb = style.borderTopColor.match(/[\d.]+/g)?.map(Number) || []
    const blue = parseFloat(style.borderTopWidth) >= 2 && rgb[2] > 150 && rgb[2] > rgb[0] * 1.4
    const remove = nodes.some((n) => /close|remove|delete/i.test(`${n.className?.baseVal ?? n.className ?? ''} ${n.getAttribute('aria-label') || ''}`) || /^[×✕✖x]$/i.test(label(n)))
    return Boolean(blue && remove)
  }

  /** 同一挑战的图片与题面决定版本；选中样式变化不会使版本失效。 */
  function snapshot() {
    const grid = gridImages()
    if (!grid) return { ok: false, reason: '未找到唯一且规则的九宫格图片元素' }
    // 实测 .vc-captcha-verify-pc-button 是左上角 opacity=.01 的透明副本；
    // 可见按钮 .vc-captcha-verify-pb 通过伪元素绘制文字，没有 innerText。
    const paintedButtons = [...document.querySelectorAll('.vc-captcha-verify-pb')].filter(visible)
    const buttons = paintedButtons.length ? paintedButtons : [...document.querySelectorAll('button,[role="button"],input[type="submit"],a,div,span')]
      .filter((el) => visible(el) && /^(提交|确认|确定|验证|Submit|Verify)$/i.test(label(el)))
      .filter((el, _, all) => !all.some((other) => other !== el && el.contains(other)))
    if (buttons.length !== 1) return { ok: false, reason: '无法唯一确定提交按钮' }
    const button = buttons[0].closest('button,[role="button"],input[type="submit"],.vc-captcha-verify-pb') || buttons[0]
    const zones = [...document.querySelectorAll('div,span')].filter((el) => visible(el) && /^拖拽到这里$/.test(label(el)))
      .filter((el, _, all) => !all.some((other) => other !== el && el.contains(other)))
    if (zones.length > 1) return { ok: false, reason: '投放区不唯一' }
    const zone = zones[0]?.closest('.drag-area') || zones[0] || null
    const text = (document.body.innerText || '').split('\n').map((s) => s.trim()).filter(Boolean)
    const rawPrompt = text.filter((s) => !/^(提交|确认|确定|刷新|反馈|拖拽到这里|[\da-f]{16,})$/i.test(s)).slice(0, 4).join(' ').slice(0, 400)
    // 题目指纹只应包含“题目本身”。豆包在每次选中后会把“已选数量”拼到题目末尾
    // （例如“…并拖拽到下方 1”），如果把它算进指纹，选第 1 格就会让 challengeId 变化，
    // 随后 guard 会误判为“题目已刷新”并放弃本轮。这里剔除所有动态计数/会话串。
    const prompt = rawPrompt
      .replace(/\b[0-9a-f]{16,}\b/gi, ' ')
      .replace(/(下方|拖拽到这里)\s*\d{1,2}\s*$/, '$1')
      .replace(/已选(?:择)?\s*\d+\s*(?:个|张)?/g, ' ')
      .replace(/\s+/g, ' ')
      .trim()
    let nextIdentity
    try { nextIdentity = JSON.stringify([prompt, grid.map((c) => imageIdentity(c.img))]) }
    catch { return { ok: false, reason: '无法读取题目图片指纹，不能确认是否换题' } }
    if (identity !== nextIdentity) {
      identity = nextIdentity
      revision++
      submitClicks = 0
      trustedClicks = 0
    }
    submitElement = button
    const disabled = Boolean(button.matches(':disabled') || button.closest('[aria-disabled="true"],[disabled]') || /(?:^|[\s_-])disable(?:d)?(?:$|[\s_-])/i.test(button.className))
    return {
      ok: true, challengeId: `${instance}:${revision}`, prompt, mode: zone ? 'drag' : 'click',
      viewport: { width: innerWidth, height: innerHeight },
      cells: grid.map((c, i) => ({ index: i + 1, rect: c.r, selected: selected(c), hit: hit(c.el) })),
      dropZone: zone ? { rect: rect(zone), hit: hit(zone) } : null,
      submit: { rect: rect(button), enabled: !disabled, hit: hit(button), clicks: submitClicks, trustedClicks },
      errorText: text.filter((s) => /验证失败|请重试|操作超时|验证超时/.test(s)).join(' ').slice(0, 200),
    }
  }

  document.addEventListener('click', (event) => {
    if (submitElement && (event.target === submitElement || submitElement.contains(event.target))) {
      submitClicks++
      if (event.isTrusted) trustedClicks++
    }
  }, true)

  /** DOM 提交兜底只允许在题目与选中集合仍完全一致、按钮可点击时执行。 */
  function execute(request) {
    // 兜底换题：答案不确定、题面看错或模型空响应时，点击站点自带的“刷新”。
    // 这是站点自己的按钮，不绕过验证，只是换一张更容易识别的题。
    if (request.op === 'refresh') {
      const candidates = [...document.querySelectorAll('button,[role="button"],a,span,div')]
        .map((el) => {
          let rect
          try { rect = el.getBoundingClientRect() } catch { return null }
          const text = String(el.innerText || el.textContent || el.getAttribute?.('aria-label') || el.getAttribute?.('title') || '').replace(/\s+/g, ' ').trim()
          return { el, text, rect }
        })
        .filter((item) => item && item.text && item.rect.width > 10 && item.rect.height > 10
          && item.rect.width < 240 && item.rect.height < 80
          && /^(刷新|换一张|换一题|刷新验证码|重新加载)$/.test(item.text))
      const hit = candidates[0]
      if (!hit) return { ok: false, reason: '未找到可见的刷新按钮' }
      const target = hit.el.closest('button,[role="button"],a') || hit.el
      const current = snapshot()
      target.click()
      return { ok: true, action: 'click', label: hit.text, challengeId: current?.challengeId || null }
    }
    const state = snapshot()
    if (request.op === 'read') return state
    // 只从当前题目的九个可见图块生成编号图，避免整页截图缩小后难以辨认。
    if (request.op === 'image') {
      if (!state.ok || state.challengeId !== request.challengeId) return { ok: false, reason: '题目已变化，取消图块采集' }
      const cells = gridImages()
      const sheet = document.createElement('canvas')
      // 复核图默认放大到 300px/格，便于第二个模型看清室内器材、家具等小主体。
      const tile = request.large ? 340 : 300
      const gap = 20
      const labelH = 34
      sheet.width = tile * 3 + gap * 4
      sheet.height = (tile + labelH) * 3 + gap * 4
      const context = sheet.getContext('2d')
      context.fillStyle = '#ffffff'
      context.fillRect(0, 0, sheet.width, sheet.height)
      context.font = `bold ${request.large ? 26 : 20}px sans-serif`
      for (const [index, cell] of cells.entries()) {
        const x = (index % 3) * (tile + gap) + gap
        const y = Math.floor(index / 3) * (tile + labelH + gap) + gap
        context.fillStyle = '#111111'
        context.fillText(String(index + 1), x, y + (request.large ? 26 : 22))
        context.drawImage(cell.img, x, y + labelH, tile, tile)
      }
      return { ok: true, challengeId: state.challengeId, data: sheet.toDataURL('image/png').split(',')[1] }
    }
    if (request.op === 'diagnostics' && !state.ok) return { ok: false, reason: state.reason }
    if (request.op === 'diagnostics') return {
      ok: true, snapshot: state, at: Date.now(), location: location.origin + location.pathname,
      viewport: { width: innerWidth, height: innerHeight, dpr: devicePixelRatio },
      events: [...inputEvents], lastEventSequence: eventSequence,
      images: [...document.querySelectorAll('img,canvas')].map((el) => ({ element: describe(el), parent: describe(el.parentElement), ancestor: describe(el.parentElement?.parentElement) })),
      controls: [...document.querySelectorAll('button,[role="button"],input,[draggable]')].map(describe),
      // 只记录元素描述与事件，避免外层页面借诊断接口读取 frame 的 HTML 或凭据。
    }
    if (request.op !== 'submit' || !state.ok) return { ok: false, reason: '不支持的操作或布局' }
    const chosen = state.cells.filter((c) => c.selected).map((c) => c.index)
    if (state.challengeId !== request.challengeId || JSON.stringify(chosen) !== JSON.stringify(request.selected)
      || state.submit.clicks !== request.clicks || !state.submit.enabled || !state.submit.hit) {
      return { ok: false, reason: '提交前置条件变化，取消兜底点击' }
    }
    submitElement.click()
    return { ok: true, dispatched: true }
  }

  if (window !== window.top) {
    window.addEventListener('message', (event) => {
      if (event.source !== window.parent || !trustedParent(event.origin) || event.data?.channel !== channel || !event.ports[0]) return
      try { event.ports[0].postMessage(execute(event.data)) }
      catch (error) { event.ports[0].postMessage({ ok: false, reason: String(error) }) }
      finally { event.ports[0].close() }
    })
  }

  /** 将子 frame 的 CSS 矩形映射到顶层视口；旋转或嵌套的未知布局不猜。 */
  async function request(op = 'read', expected = {}) {
    if (op === 'result') return providerResult?.challengeId === expected.challengeId
      ? { ok: true, ...providerResult } : { ok: false, reason: '未收到本题的验证成功回执' }
    if (op === 'arm') {
      if (!activeChallenge || activeChallenge.id !== expected.challengeId) return { ok: false, reason: '提交题目已变化' }
      activeChallenge.armed = true
      return { ok: true }
    }
    const frames = [...document.querySelectorAll('iframe')].filter((f) => visible(f) && /captcha|verifycenter|verify/i.test(f.src))
    if (!frames.length) {
      if (op === 'diagnostics' && window === window.top && !snapshot().ok) return { ok: false, reason: '当前没有验证文档，不采集业务页面 HTML' }
      return execute({ op, ...expected })
    }
    if (frames.length !== 1) return { ok: false, reason: '同时存在多个验证 frame' }
    const frame = frames[0]
    const transform = getComputedStyle(frame).transform
    if (transform !== 'none') {
      const m = new DOMMatrixReadOnly(transform)
      if (!m.is2D || m.b !== 0 || m.c !== 0 || m.a <= 0 || m.d <= 0) return { ok: false, reason: '不支持旋转的验证 frame' }
    }
    const url = new URL(frame.src, location.href)
    if (!/^https?:$/.test(url.protocol)) return { ok: false, reason: '验证 frame 来源不可读取' }
    if (!(location.origin === 'https://www.doubao.com' && url.origin === 'https://rmc.bytedance.com'
      && url.pathname.startsWith('/verifycenter/captcha/'))
      && !(localOrigin(location.origin) && localOrigin(url.origin))) return { ok: false, reason: '验证来源不在允许范围内' }
    const state = await new Promise((resolve) => {
      const ports = new MessageChannel()
      const finish = (value) => { clearTimeout(timer); ports.port1.close(); resolve(value) }
      const timer = setTimeout(() => finish({ ok: false, reason: '验证 frame 元素探针未响应' }), 1500)
      ports.port1.onmessage = (event) => finish(event.data)
      frame.contentWindow.postMessage({ channel, op, ...expected }, url.origin, [ports.port2])
    })
    if (state?.ok && op === 'read') {
      // iframe 可能在子文档生成快照后失去布局。旧快照的坐标此时不可用于命中检测。
      const r = frame.getBoundingClientRect()
      const sx = r.width / frame.offsetWidth
      const sy = r.height / frame.offsetHeight
      const layoutError = '验证窗口布局已失效，请在工位前台确认验证结果'
      if (!frame.isConnected || !Number.isFinite(sx) || sx <= 0 || !Number.isFinite(sy) || sy <= 0) {
        throw new Error(layoutError)
      }
      for (const item of [...state.cells, state.dropZone, state.submit].filter(Boolean)) {
        const box = item.rect
        const x = r.left + (frame.clientLeft + box.x) * sx
        const y = r.top + (frame.clientTop + box.y) * sy
        const width = box.width * sx
        const height = box.height * sy
        const centerX = x + width / 2
        const centerY = y + height / 2
        if (!Number.isFinite(centerX) || !Number.isFinite(centerY)) throw new Error(layoutError)
        item.rect = { x, y, width, height }
        item.hit = item.hit && document.elementFromPoint(centerX, centerY) === frame
      }
    }
    if (state?.ok && (op === 'image' || (op === 'read' && !activeChallenge?.armed))) {
      if (activeChallenge?.id !== state.challengeId) providerResult = null
      activeChallenge = { id: state.challengeId, source: frame.contentWindow, origin: url.origin, armed: false }
    }
    if (op === 'diagnostics') return { ...state, frameRect: rect(frame), parentViewport: { width: innerWidth, height: innerHeight } }
    if (state?.ok && op === 'read') return { ...state, viewport: { width: innerWidth, height: innerHeight } }
    return state
  }
  window.__WISHBOX_GRID__ = Object.freeze({ request })
})()
