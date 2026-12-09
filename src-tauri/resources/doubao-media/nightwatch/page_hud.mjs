/**
 * 页面内实时日志 HUD。
 *
 * 用户在验证弹窗页面上只能看到验证码本身，看不到后台在做什么，出现等待时完全
 * 不知道卡在哪一步。这个模块把守卫的关键节点（尝试、截图、识别、动作、复核、
 * 刷新换题、等待、结束）直接渲染到页面右上角的一块半透明面板上，让过程可见。
 *
 * 设计约束：
 *   - 只读展示，不拦截任何页面事件（面板 pointer-events: none，绝不挡验证码）。
 *   - 幂等安装：重复调用只会复用已有面板，不会堆叠多个。
 *   - 每条日志通过 Runtime.evaluate 传入；发送 HUD 的 evaluate 带超时兜底，
 *     失败一律静默返回 null，HUD 故障绝不能反过来干扰过验证主链路。
 */

const HUD_SOURCE = `
(() => {
  const W = window
  W.__WISHBOX_NW_HUD__ = W.__WISHBOX_NW_HUD__ || { items: [] }
  const hud = W.__WISHBOX_NW_HUD__

  function mount() {
    if (hud.panel && document.documentElement.contains(hud.panel)) return true
    if (!document.getElementById('__wishbox-nw-hud-style__')) {
      const style = document.createElement('style')
      style.id = '__wishbox-nw-hud-style__'
      style.textContent = [
        '#__wishbox-nw-hud__{position:fixed;top:12px;right:12px;z-index:2147483646;',
        'width:330px;max-height:56vh;display:flex;flex-direction:column;',
        'background:rgba(17,24,39,0.92);color:#e5e7eb;border:1px solid rgba(99,102,241,0.55);',
        'border-radius:10px;font:11px/1.45 -apple-system,"PingFang SC",sans-serif;',
        'box-shadow:0 8px 28px rgba(0,0,0,0.35);pointer-events:none;overflow:hidden}',
        '#__wishbox-nw-hud__ .nw-hud-head{padding:7px 10px 5px;font-weight:600;font-size:12px;',
        'color:#a5b4fc;border-bottom:1px solid rgba(99,102,241,0.35);display:flex;justify-content:space-between;gap:8px}',
        '#__wishbox-nw-hud__ .nw-hud-head .nw-hud-state{color:#fbbf24;font-weight:500}',
        '#__wishbox-nw-hud__ .nw-hud-body{overflow:hidden;padding:4px 10px 8px}',
        '#__wishbox-nw-hud__ .nw-hud-line{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;',
        'padding:1.5px 0;opacity:0.92}',
        '#__wishbox-nw-hud__ .nw-hud-line .nw-t{color:#94a3b8;margin-right:5px}',
        '#__wishbox-nw-hud__ .nw-hud-line.nw-warn{color:#fbbf24}',
        '#__wishbox-nw-hud__ .nw-hud-line.nw-error{color:#f87171}',
        '#__wishbox-nw-hud__ .nw-hud-line.nw-ok{color:#34d399}',
        '#__wishbox-nw-hud__ .nw-hud-spin{display:inline-block;margin-right:5px;color:#818cf8;',
        'animation:nw-hud-rotate 1.2s linear infinite}',
        '@keyframes nw-hud-rotate{to{transform:rotate(360deg)}}',
      ].join('')
      document.documentElement.appendChild(style)
    }
    const panel = document.createElement('div')
    panel.id = '__wishbox-nw-hud__'
    const head = document.createElement('div')
    head.className = 'nw-hud-head'
    const title = document.createElement('span')
    title.textContent = '夜间守望 · 自动过验证'
    const state = document.createElement('span')
    state.className = 'nw-hud-state'
    state.textContent = '准备中'
    head.appendChild(title)
    head.appendChild(state)
    const body = document.createElement('div')
    body.className = 'nw-hud-body'
    panel.appendChild(head)
    panel.appendChild(body)
    document.documentElement.appendChild(panel)
    hud.panel = panel
    hud.body = body
    hud.stateEl = state
    return true
  }

  mount()
  if (!W.__wishboxNwHudPush) {
    W.__wishboxNwHudPush = (payload) => {
      const p = typeof payload === 'string' ? { text: payload } : (payload || {})
      if (!hud.panel || !document.documentElement.contains(hud.panel)) mount()
      if (p.state && hud.stateEl) hud.stateEl.textContent = String(p.state)
      if (p.text) {
        const line = document.createElement('div')
        line.className = 'nw-hud-line'
          + (p.level === 'warn' ? ' nw-warn' : p.level === 'error' ? ' nw-error' : p.level === 'ok' ? ' nw-ok' : '')
        const t = new Date()
        const ts = [t.getHours(), t.getMinutes(), t.getSeconds()].map((n) => String(n).padStart(2, '0')).join(':')
        const timeEl = document.createElement('span')
        timeEl.className = 'nw-t'
        timeEl.textContent = ts
        line.appendChild(timeEl)
        if (p.busy) {
          const spin = document.createElement('span')
          spin.className = 'nw-hud-spin'
          spin.textContent = ' ◐'
          line.appendChild(spin)
        }
        const textEl = document.createElement('span')
        textEl.textContent = String(p.text)
        line.appendChild(textEl)
        hud.body.appendChild(line)
        hud.items.push(ts)
        while (hud.body.children.length > 9) hud.body.removeChild(hud.body.firstChild)
        while (hud.items.length > 9) hud.items.shift()
      }
      return { ok: true, lines: hud.body.children.length, state: hud.stateEl?.textContent || null }
    }
  }
  return { ok: true, mounted: Boolean(hud.panel) }
})()
`

/** HUD 专用 evaluate：超时/异常都返回 null，永不向上抛。 */
async function hudEvaluate(session, expression, timeoutMs = 2500) {
  try {
    return await Promise.race([
      session.evaluate(expression),
      new Promise((resolve) => setTimeout(() => resolve(null), timeoutMs)),
    ])
  } catch {
    return null
  }
}

export async function installPageHud(session) {
  return hudEvaluate(session, HUD_SOURCE)
}

/** 推一条日志到页面 HUD。level: info | warn | error | ok；busy 显示旋转指示。 */
export async function pushPageHud(session, text, { level = 'info', state = null, busy = false } = {}) {
  const payload = JSON.stringify({ text: String(text).slice(0, 220), level, state, busy })
  return hudEvaluate(session, `window.__wishboxNwHudPush && window.__wishboxNwHudPush(${payload})`)
}

/** 只更新顶部状态条（不加日志行），例如「第 2/4 次尝试 · 识别中」。 */
export async function setPageHudState(session, state, busy = true) {
  return pushPageHud(session, '', { state, busy })
}

/** 截图前临时隐藏 HUD，避免面板内容进入视觉模型输入；截图后恢复。 */
export async function setPageHudHidden(session, hidden) {
  return hudEvaluate(session,
    `(() => { const p = document.getElementById('__wishbox-nw-hud__'); if (!p) return false; p.style.display = ${hidden ? 'none' : 'flex'}; return true })()`)
}

/** 结束时把面板定格为成功/失败，不再显示旋转。 */
export async function finishPageHud(session, passed, detail = '') {
  const text = passed ? `✅ 验证已通过 ${detail}`.trim() : `❌ 自动过验证未成功 ${detail}`.trim()
  return pushPageHud(session, text, { level: passed ? 'ok' : 'error', state: passed ? '已完成' : '需人工', busy: false })
}
