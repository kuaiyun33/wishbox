/**
 * mock 公共件：样式、日志、成功/失败模式、验证记录。
 * 四个 mock 页面共用，保证行为一致、可断言。
 */

export const MOCK_LOG_KEY = 'nightwatch:mock:events'

export function injectStyles() {
  const style = document.createElement('style')
  style.textContent = `
    :root { color-scheme: light dark; --bg:#f6f7f9; --fg:#16181d; --muted:#6b7280; --card:#fff; --line:#e5e7eb; --accent:#2563eb; --danger:#dc2626; --ok:#16a34a; }
    @media (prefers-color-scheme: dark) { :root { --bg:#0f1115; --fg:#e6e8ec; --muted:#9aa1ad; --card:#171a21; --line:#262b36; --accent:#60a5fa; } }
    * { box-sizing: border-box; }
    body { margin:0; min-height:100vh; background:var(--bg); color:var(--fg); font:14px/1.6 -apple-system,"PingFang SC","Segoe UI",sans-serif; display:grid; place-items:center; padding:28px 16px; }
    .panel { width:min(680px,100%); }
    .bar { display:flex; align-items:center; justify-content:space-between; gap:12px; margin-bottom:14px; }
    .bar h1 { font-size:17px; margin:0; }
    .bar a { color:var(--muted); font-size:12.5px; text-decoration:none; }
    .bar a:hover { color:var(--accent); }
    .card { background:var(--card); border:1px solid var(--line); border-radius:12px; padding:18px; }
    .hint { color:var(--muted); font-size:13px; margin:0 0 16px; }
    .cta { display:flex; flex-wrap:wrap; gap:10px; margin-top:16px; }
    button { font:inherit; padding:7px 14px; border-radius:8px; border:1px solid var(--line); background:var(--card); color:var(--fg); cursor:pointer; }
    button:hover { border-color:var(--accent); }
    button.primary { background:var(--accent); border-color:var(--accent); color:#fff; }
    .status { margin-top:14px; font-size:13px; min-height:22px; }
    .status.ok { color:var(--ok); }
    .status.err { color:var(--danger); }
    .log { margin-top:14px; padding:10px 12px; background:color-mix(in srgb, var(--fg) 4%, transparent); border-radius:8px; font:11.5px/1.7 ui-monospace,"SF Mono",Menlo,monospace; white-space:pre-wrap; max-height:180px; overflow:auto; }
    .mask { position:fixed; inset:0; background:rgba(10,12,16,.55); display:none; place-items:center; z-index:50; }
    .mask.show { display:grid; }
    .modal { width:min(420px,92vw); background:var(--card); border:1px solid var(--line); border-radius:14px; padding:20px; }
    .modal h2 { font-size:16px; margin:0 0 6px; }
    .modal p { margin:0 0 16px; color:var(--muted); font-size:13px; }
  `
  document.head.appendChild(style)
}

/** 把状态推到页面与 localStorage，便于守护脚本/外部观察。 */
export function setStatus(el, text, kind = '') {
  el.textContent = text
  el.className = `status ${kind}`.trim()
  recordEvent({ type: 'status', text, kind })
}

/** 事件只存 localStorage，不另建模块级数组。
 *  这样外部（比如端到端测试）清空 localStorage 就能真正清空，
 *  不会出现"清了又被打回旧记录"的假象。 */
export function recordEvent(evt) {
  const entry = { at: Date.now(), ...evt }
  try {
    const prev = JSON.parse(localStorage.getItem(MOCK_LOG_KEY) || '[]')
    const next = Array.isArray(prev) ? prev : []
    next.push(entry)
    localStorage.setItem(MOCK_LOG_KEY, JSON.stringify(next.slice(-200)))
  } catch {}
  const logEl = document.getElementById('log')
  if (logEl) {
    const line = `${new Date(entry.at).toLocaleTimeString()}  ${evt.type || 'event'}  ${evt.text || JSON.stringify(evt).slice(0, 120)}`
    logEl.textContent = `${logEl.textContent === '等待事件…' ? '' : logEl.textContent}\n${line}`.trim()
    logEl.scrollTop = logEl.scrollHeight
  }
  // 抛个自定义事件，方便外部脚本监听
  try {
    window.dispatchEvent(new CustomEvent('nw-mock-event', { detail: entry }))
  } catch {}
}

export function readEvents() {
  try {
    return JSON.parse(localStorage.getItem(MOCK_LOG_KEY) || '[]')
  } catch {
    return []
  }
}

/** 读取 URL 参数里的模式开关，默认成功。 */
export function readMode() {
  const q = new URLSearchParams(location.search)
  return {
    mode: q.get('mode') || 'success', // success | fail-always | fail-first
    tolerance: Number(q.get('tolerance') || 6),
    attemptsBeforeSuccess: Number(q.get('attempts') || 1),
  }
}

/** 统一页面骨架 */
export function mountShell({ title, hint, body }) {
  injectStyles()
  document.body.innerHTML = `
    <div class="panel">
      <div class="bar">
        <h1>${title}</h1>
        <a href="./index.html">← 返回自测台</a>
      </div>
      <div class="card">
        <p class="hint">${hint}</p>
        ${body}
        <div class="status" id="status">等待操作…</div>
        <div class="log" id="log">等待事件…</div>
      </div>
    </div>
  `
}

/**
 * 带失败计数的判定器：支持 fail-first（前 N 次必失败）与 fail-always。
 * 这是验收"有界重试 + 最终停机通知"的关键开关。
 */
export function createVerdictGate({ mode = 'success', attemptsBeforeSuccess = 1 } = {}) {
  let attempts = 0
  return {
    get attempts() {
      return attempts
    },
    check(passed) {
      attempts += 1
      recordEvent({ type: 'verdict', attempts, passed, mode })
      if (mode === 'fail-always') return { ok: false, reason: '模拟：始终失败' }
      if (mode === 'fail-first' && attempts < attemptsBeforeSuccess) {
        return { ok: false, reason: `模拟：第 ${attempts} 次故意失败` }
      }
      return passed ? { ok: true } : { ok: false, reason: '校验未通过' }
    },
  }
}
