/**
 * 弹窗逻辑：只做状态展示与三个动作（启停、设置、打开自测台）。
 * 复杂配置一律交给设置页，避免弹窗塞太多东西。
 */

const $ = (id) => document.getElementById(id)
const send = (msg) => chrome.runtime.sendMessage(msg)

let running = false

function paint(state) {
  const { runtime = {}, config = {} } = state || {}
  const dot = $('dot')
  const text = $('stateText')
  const meta = $('stateMeta')

  if (!runtime.running) {
    dot.className = 'dot'
    text.textContent = '未启动'
    meta.textContent = '点下方按钮开始监视'
    $('toggle').textContent = '开始监视'
    $('toggle').classList.add('primary')
  } else if (runtime.paused) {
    dot.className = 'dot err'
    text.textContent = '已停机'
    meta.textContent = '验证未能通过，需要人工处理后重置'
    $('toggle').textContent = '重新开始'
    $('toggle').classList.add('primary')
  } else {
    dot.className = 'dot on'
    text.textContent = '监视中'
    const outcome = runtime.lastOutcome
    meta.textContent = outcome
      ? `最近一次：${outcome.status}${outcome.attempt ? `（第 ${outcome.attempt} 次）` : ''}`
      : `已处理 ${runtime.challengeCount || 0} 次验证`
    $('toggle').textContent = '停止监视'
    $('toggle').classList.remove('primary')
  }
  running = Boolean(runtime.running)

  const ai = config.ai || {}
  $('aiBrief').textContent = ai.model ? `${ai.model} @ ${shortHost(ai.baseUrl)}` : '未配置（打开设置填写）'
}

const shortHost = (url) => {
  try {
    return new URL(url).host
  } catch {
    return url || '—'
  }
}

$('toggle').addEventListener('click', async () => {
  const btn = $('toggle')
  btn.disabled = true
  try {
    if (running) {
      await send({ type: 'NIGHTWATCH_STOP' })
    } else {
      const [tab] = await chrome.tabs.query({ active: true, currentWindow: true })
      await send({ type: 'NIGHTWATCH_START', tabId: tab?.id })
    }
    await refresh()
  } finally {
    btn.disabled = false
  }
})

$('settings').addEventListener('click', () => chrome.runtime.openOptionsPage())

$('openMock').addEventListener('click', (e) => {
  e.preventDefault()
  // 自测台不在扩展包内（mock 目录属于源码仓库），需要先跑 `npm run mock`。
  // 默认端口 14550；已开启就直接打开，没开就把提示留在弹窗里。
  const url = 'http://127.0.0.1:14550/index.html'
  chrome.tabs.create({ url }).catch(() => {
    $('stateMeta').textContent = '自测台未启动：先在项目目录执行 npm run mock'
  })
})

$('linkLogs').addEventListener('click', (e) => {
  e.preventDefault()
  chrome.runtime.openOptionsPage()
})

async function refresh() {
  const res = await send({ type: 'NIGHTWATCH_GET_STATE' })
  if (res?.ok) paint(res)
  else {
    $('stateText').textContent = '读取失败'
    $('stateMeta').textContent = '请重新加载扩展'
  }
}

refresh()
setInterval(refresh, 2_000)
