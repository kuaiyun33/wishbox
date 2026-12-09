/**
 * 设置页逻辑。
 * 约定：所有写操作都走 service worker（它持有唯一真相源），页面只做展示与编辑。
 */

const $ = (id) => document.getElementById(id)
const send = (msg) => chrome.runtime.sendMessage(msg)

let current = null // 归一化后的配置
let dirty = false

const FIELDS = {
  // ai
  baseUrl: 'ai.baseUrl',
  apiKey: 'ai.apiKey',
  model: 'ai.model',
  chatPath: 'ai.chatPath',
  timeoutMs: 'ai.timeoutMs',
  // detection
  pollIntervalMs: 'detection.pollIntervalMs',
  triggerScore: 'detection.triggerScore',
  cooldownMs: 'detection.cooldownMs',
  settleMs: 'detection.settleMs',
  // retry
  maxAttemptsPerChallenge: 'retry.maxAttemptsPerChallenge',
  maxConsecutiveTaskFailures: 'retry.maxConsecutiveTaskFailures',
  backoffBaseMs: 'retry.backoffBaseMs',
  backoffFactor: 'retry.backoffFactor',
  backoffMaxMs: 'retry.backoffMaxMs',
  passWindowMs: 'verify.passWindowMs',
  passStableTicks: 'verify.passStableTicks',
  // action
  maxTrajectorySteps: 'action.maxTrajectorySteps',
  settleAfterReleaseMs: 'action.settleAfterReleaseMs',
  // logging
  logLevel: 'logging.level',
  // daemon
  daemonEndpoint: 'daemon.endpoint',
}

const CHECKS = {
  preferTrustedInput: 'action.preferTrustedInput',
  reconcileInflight: 'resume.reconcileInflight',
  captureFailures: 'logging.captureFailures',
  daemonEnabled: 'daemon.enabled',
}

const getPath = (obj, path) => path.split('.').reduce((o, k) => (o == null ? o : o[k]), obj)

function setPath(obj, path, value) {
  const keys = path.split('.')
  let node = obj
  for (let i = 0; i < keys.length - 1; i += 1) {
    if (node[keys[i]] == null || typeof node[keys[i]] !== 'object') node[keys[i]] = {}
    node = node[keys[i]]
  }
  node[keys.at(-1)] = value
}

/** 把配置灌进表单 */
function fillForm(cfg) {
  current = cfg
  for (const [id, path] of Object.entries(FIELDS)) {
    const el = $(id)
    if (!el) continue
    const v = getPath(cfg, path)
    if (el.type === 'number') el.value = v ?? ''
    else el.value = v ?? ''
  }
  for (const [id, path] of Object.entries(CHECKS)) {
    const el = $(id)
    if (el) el.checked = Boolean(getPath(cfg, path))
  }
  $('extraHeaders').value = Object.keys(cfg.ai.extraHeaders || {}).length ? JSON.stringify(cfg.ai.extraHeaders, null, 2) : ''
  $('scopeHosts').value = (cfg.scope.hosts || []).join(', ')
  updateBackoffPreview()
  updateSaveState('', false)
}

/** 从表单收集配置（不校验，交给后台） */
function collectForm() {
  const cfg = JSON.parse(JSON.stringify(current || {}))
  for (const [id, path] of Object.entries(FIELDS)) {
    const el = $(id)
    if (!el) continue
    let v = el.value
    if (el.type === 'number') v = Number(v)
    if (v === '' && el.type === 'number') v = undefined
    setPath(cfg, path, v)
  }
  for (const [id, path] of Object.entries(CHECKS)) {
    const el = $(id)
    if (el) setPath(cfg, path, el.checked)
  }
  // 附加头
  const rawHeaders = $('extraHeaders').value.trim()
  if (!rawHeaders) {
    cfg.ai.extraHeaders = {}
  } else {
    try {
      const parsed = JSON.parse(rawHeaders)
      cfg.ai.extraHeaders = parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {}
    } catch {
      cfg.ai.extraHeaders = {}
      setResult('testResult', '附加请求头不是合法 JSON，已忽略', 'warn')
    }
  }
  // 作用范围
  cfg.scope = cfg.scope || {}
  cfg.scope.hosts = $('scopeHosts')
    .value.split(',')
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean)
  return cfg
}

function updateSaveState(text, isDirty = true) {
  const el = $('saveState')
  el.textContent = text || (isDirty ? '有未保存的修改' : '已同步')
  el.className = isDirty ? 'dirty' : 'saved'
  dirty = isDirty
}

function setResult(id, text, kind = '') {
  const el = $(id)
  if (!el) return
  el.textContent = text
  el.className = `result ${kind}`.trim()
}

/** 退避预览：让用户直观看到"最多等多久" */
function updateBackoffPreview() {
  const base = Number($('backoffBaseMs').value) || 2000
  const factor = Number($('backoffFactor').value) || 2.2
  const max = Number($('backoffMaxMs').value) || 45000
  const attempts = Number($('maxAttemptsPerChallenge').value) || 4
  const lines = []
  for (let i = 1; i < attempts; i += 1) {
    const d = Math.round(Math.min(max, base * Math.pow(factor, i - 1)))
    lines.push(`第 ${i} 次失败 → 等待约 ${(d / 1000).toFixed(1)} 秒后重试`)
  }
  lines.push(`第 ${attempts} 次失败 → 停止并通知（不再重试）`)
  $('backoffPreview').textContent = lines.join('\n')
}

// ---------------- 标签切换 ----------------

document.querySelectorAll('.nav-item').forEach((btn) => {
  btn.addEventListener('click', () => {
    document.querySelectorAll('.nav-item').forEach((b) => b.classList.toggle('active', b === btn))
    document.querySelectorAll('.tab').forEach((t) => t.classList.toggle('active', t.dataset.tab === btn.dataset.tab))
  })
})

// ---------------- 加载 ----------------

async function loadAll() {
  const res = await send({ type: 'NIGHTWATCH_GET_STATE' })
  if (!res?.ok) {
    setResult('testResult', '无法读取配置，请重新加载扩展', 'err')
    return
  }
  fillForm(res.config)
  renderRuntime(res.runtime)
  renderJournal(res.journal)
  renderLogs(res.logs)
}

function renderRuntime(rt) {
  if (!rt) return
  const state = rt.paused ? '已停机（等待人工）' : rt.running ? '监视中' : '未启动'
  $('statState').textContent = state
  $('statChallenges').textContent = String(rt.challengeCount ?? 0)
  const outcome = rt.lastOutcome
  $('statOutcome').textContent = outcome
    ? `${outcome.status}${outcome.attempt ? ` · 第 ${outcome.attempt} 次` : ''}`
    : '—'
}

function renderJournal(journal) {
  const tbody = $('journalTable').querySelector('tbody')
  if (!journal || !journal.stepOrder?.length) {
    tbody.innerHTML = '<tr><td colspan="5" style="color:var(--muted)">还没有任务记录</td></tr>'
    return
  }
  const fmt = (ts) => (ts ? new Date(ts).toLocaleString() : '—')
  tbody.innerHTML = journal.stepOrder
    .map((id) => {
      const s = journal.steps[id] || {}
      return `<tr>
        <td><code>${id}</code></td>
        <td>${s.state || '—'}</td>
        <td>${s.attempt || 0}</td>
        <td>${fmt(s.startedAt)}</td>
        <td>${fmt(s.finishedAt)}</td>
      </tr>`
    })
    .join('')
}

function renderLogs(entries) {
  const box = $('logBox')
  if (!entries?.length) {
    box.textContent = '暂无日志'
    return
  }
  box.innerHTML = entries
    .slice(-300)
    .map((e) => {
      const time = new Date(e.ts).toLocaleTimeString()
      const data = e.data && Object.keys(e.data).length ? `  ${JSON.stringify(e.data)}` : ''
      const esc = (s) => String(s).replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' })[c])
      return `<span class="lv-${e.level}">${time}  [${esc(e.level)}]  ${esc(e.event)}  ${esc(e.msg)}${esc(data)}</span>`
    })
    .join('\n')
  box.scrollTop = box.scrollHeight
}

// ---------------- 脏标记与保存 ----------------

document.querySelectorAll('input, textarea, select').forEach((el) => {
  el.addEventListener('input', () => {
    updateSaveState('', true)
    if (['backoffBaseMs', 'backoffFactor', 'backoffMaxMs', 'maxAttemptsPerChallenge'].includes(el.id)) updateBackoffPreview()
  })
})

$('saveBtn').addEventListener('click', async () => {
  const cfg = collectForm()
  const res = await send({ type: 'NIGHTWATCH_SAVE_CONFIG', payload: cfg })
  if (res?.ok) {
    fillForm(res.config)
    updateSaveState('已保存', false)
    if (res.validation && !res.validation.ok) {
      setResult('testResult', `已保存，但还有 ${res.validation.issues.length} 项待填：${res.validation.issues[0].message}`, 'warn')
    }
  } else {
    updateSaveState('保存失败', true)
  }
})

// ---------------- 测试连接 ----------------

$('testConn').addEventListener('click', async () => {
  const btn = $('testConn')
  btn.disabled = true
  setResult('testResult', '正在请求…', '')
  try {
    // 先保存再测，避免"测的是旧配置"
    await send({ type: 'NIGHTWATCH_SAVE_CONFIG', payload: collectForm() })
    const r = await send({ type: 'NIGHTWATCH_TEST_CONNECTION' })
    if (r?.ok) {
      setResult('testResult', `连接成功 · ${r.elapsedMs}ms · ${r.model} · 回复「${String(r.reply || '').slice(0, 20)}」`, 'ok')
    } else {
      setResult('testResult', `失败：${r?.error || '未知错误'}`, 'err')
    }
  } finally {
    btn.disabled = false
  }
})

$('toggleKey').addEventListener('click', () => {
  const el = $('apiKey')
  const show = el.type === 'password'
  el.type = show ? 'text' : 'password'
  $('toggleKey').textContent = show ? '隐藏' : '显示'
})

// ---------------- 运行控制 ----------------

$('startBtn').addEventListener('click', async () => {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true })
  const r = await send({ type: 'NIGHTWATCH_START', tabId: tab?.id })
  if (r?.ok) setResult('daemonResult', '已开始监视', 'ok')
  await loadAll()
})

$('stopBtn').addEventListener('click', async () => {
  await send({ type: 'NIGHTWATCH_STOP' })
  await loadAll()
})

$('resetBtn').addEventListener('click', async () => {
  await send({ type: 'NIGHTWATCH_RESET_TASK' })
  await loadAll()
  setResult('selfTestResult', '任务记录已重置', 'ok')
})

$('pingDaemon').addEventListener('click', async () => {
  const r = await send({ type: 'NIGHTWATCH_DAEMON_PING' })
  if (r?.ok) setResult('daemonResult', `已连接 · 运行 ${Math.round((r.json?.uptimeMs || 0) / 1000)}s`, 'ok')
  else setResult('daemonResult', `未连接：${r?.error || '请先启动守护脚本'}`, 'err')
})

$('selfTest').addEventListener('click', async () => {
  const btn = $('selfTest')
  btn.disabled = true
  try {
    const r = await send({ type: 'NIGHTWATCH_ROBUSTNESS_SELFTEST' })
    if (r?.ok) setResult('selfTestResult', `自检通过（${r.results.length} 项）`, 'ok')
    else {
      const bad = (r?.results || []).filter((x) => !x.ok)
      setResult('selfTestResult', `自检失败：${bad.map((b) => b.name).join('、') || '未知'}`, 'err')
    }
  } finally {
    btn.disabled = false
  }
})

// ---------------- 日志 ----------------

$('refreshLogs').addEventListener('click', loadAll)

$('clearLogs').addEventListener('click', () => {
  $('logBox').textContent = '暂无日志'
})

$('downloadLogs').addEventListener('click', async () => {
  const res = await send({ type: 'NIGHTWATCH_GET_STATE' })
  const ndjson = (res?.logs || []).map((e) => JSON.stringify(e)).join('\n')
  download(`nightwatch-logs-${Date.now()}.ndjson`, ndjson)
})

function download(filename, text) {
  const blob = new Blob([text], { type: 'application/json;charset=utf-8' })
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  a.click()
  setTimeout(() => URL.revokeObjectURL(url), 2_000)
}

// ---------------- 导入导出 ----------------

$('exportBtn').addEventListener('click', async () => {
  const r = await send({ type: 'NIGHTWATCH_EXPORT_CONFIG', includeSecret: $('includeSecret').checked })
  if (r?.ok) {
    $('ioText').value = JSON.stringify(r.data, null, 2)
    setResult('ioResult', '已导出到下方文本框', 'ok')
  }
})

$('copyBtn').addEventListener('click', async () => {
  await navigator.clipboard.writeText($('ioText').value)
  setResult('ioResult', '已复制', 'ok')
})

$('downloadCfg').addEventListener('click', () => {
  download(`nightwatch-config-${Date.now()}.json`, $('ioText').value)
  setResult('ioResult', '已下载', 'ok')
})

$('importBtn').addEventListener('click', async () => {
  const text = $('ioText').value.trim()
  if (!text) return setResult('ioResult', '请先粘贴配置', 'warn')
  const r = await send({ type: 'NIGHTWATCH_IMPORT_CONFIG', payload: text })
  if (!r?.ok) return setResult('ioResult', r.error || '导入失败', 'err')
  fillForm(r.config)
  if (r.valid) setResult('ioResult', '已导入并生效', 'ok')
  else setResult('ioResult', `已导入，但还有 ${r.issues.length} 项需要补填（如 API Key）`, 'warn')
})

// ---------------- 启动 ----------------

loadAll()

// 页面打开时若已经有运行状态，定时刷新一下
setInterval(async () => {
  if (dirty) return
  const res = await send({ type: 'NIGHTWATCH_GET_STATE' })
  if (res?.ok) {
    renderRuntime(res.runtime)
    renderJournal(res.journal)
  }
}, 4_000)
