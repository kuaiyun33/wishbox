/**
 * Service worker：组装所有模块，维护单一真相源。
 *
 * MV3 的 service worker 随时可能被回收，所以：
 *   - 内存只放"当前活着的会话状态"，其它一切都从 chrome.storage 读。
 *   - onStartup / onInstalled / 每次唤醒都先做一次 reconcile。
 *   - 用 alarms 保活心跳，避免长时间休眠导致守护脚本误判。
 */

import {
  DEFAULT_CONFIG,
  normalizeConfig,
  validateConfig,
  buildChatUrl,
  exportConfig,
  importConfig,
  cloneDefaultConfig,
} from './lib/config.mjs'
import { createLogger, EVENTS } from './lib/log.mjs'
import { maskSecret } from './lib/mask.mjs'
import { backoffDelayMs } from './lib/retry.mjs'
import { createJournal, createChromeStore, TASK_STATE, STEP_STATE, fingerprint } from './lib/state.mjs'
import { createVisionClient } from './lib/vision.mjs'
import { createDaemonClient } from './lib/daemon-client.mjs'
import { createOrchestrator } from './lib/orchestrator.mjs'
import { fuseSignals, guessTypeFromText } from './lib/signals.mjs'
import {
  ensureAttached,
  detach,
  isAttached,
  trustedDrag,
  trustedClick,
  trustedType,
  captureViewport as cdpCaptureViewport,
} from './lib/input.mjs'
import { buildDragTrajectory } from './lib/geometry.mjs'

const KEYS = {
  config: 'nightwatch:config',
  runtime: 'nightwatch:runtime',
  taskPrefix: 'nightwatch:task:',
  logs: 'nightwatch:logs',
}

const store = createChromeStore('local')

// ---------------- 配置 ----------------

let configCache = null

async function loadConfig() {
  if (configCache) return configCache
  const raw = await store.read(KEYS.config)
  configCache = normalizeConfig(raw || cloneDefaultConfig())
  return configCache
}

function getConfig() {
  // 同步访问是编排器需要的；如果缓存还没灌好，先给默认值避免崩溃，
  // 真正的配置会在 init 里灌进去。
  return configCache || normalizeConfig(cloneDefaultConfig())
}

async function saveConfig(next) {
  const normalized = normalizeConfig(next)
  await store.write(KEYS.config, normalized)
  configCache = normalized
  logger.setLevel(normalized.logging.level)
  return normalized
}

// ---------------- 日志 ----------------

const logger = createLogger({
  level: DEFAULT_CONFIG.logging.level,
  maskKeep: DEFAULT_CONFIG.logging.maskKeep,
  sink: (entry) => {
    // 落盘交给去抖后的 flushLogs，避免每条都写 storage
    pendingLogs.push(entry)
    scheduleLogFlush()
  },
})

const pendingLogs = []
let logFlushTimer = null
let logFlushSeq = 0

function scheduleLogFlush() {
  if (logFlushTimer) return
  logFlushTimer = setTimeout(flushLogs, 1_200)
  logFlushSeq += 1
}

async function flushLogs() {
  logFlushTimer = null
  if (!pendingLogs.length) return
  const batch = pendingLogs.splice(0, pendingLogs.length)
  try {
    const prev = (await store.read(KEYS.logs)) || { entries: [] }
    const entries = Array.isArray(prev.entries) ? prev.entries : []
    entries.push(...batch)
    // 只留最近 1500 条，防止 storage 无限膨胀
    const trimmed = entries.slice(-1500)
    await store.write(KEYS.logs, { entries: trimmed, updatedAt: Date.now() })
  } catch {}
  // 同时转发给守护脚本，由它写 NDJSON 文件（扩展无法直接写盘）
  try {
    await daemon.appendLog(batch)
  } catch {}
}

// ---------------- 守护脚本与视觉客户端 ----------------

const daemon = createDaemonClient({ getConfig, logger })

const vision = createVisionClient({ getConfig, logger })

// ---------------- 运行时状态 ----------------

const runtime = {
  running: false,
  paused: false,
  activeTabId: null,
  lastProbeAt: 0,
  challengeCount: 0,
  lastOutcome: null,
  extensionId: null,
}

let orchestrator = null

// ---------------- 页面探针调用 ----------------

/** 向 tab 内的 content script 要一次探针结果 */
async function readProbe(tabId = runtime.activeTabId) {
  if (!tabId) return null
  try {
    const res = await chrome.tabs.sendMessage(tabId, { type: 'NIGHTWATCH_CALL', method: 'probe' })
    if (res && !res.error) return res
  } catch {}
  return null
}

/** 页面内 elementFromPoint 反验 */
async function hitTest(tabId, { x, y }) {
  try {
    const [{ result }] = await chrome.scripting.executeScript({
      target: { tabId, allFrames: false },
      world: 'MAIN',
      func: (px, py) => {
        const el = document.elementFromPoint(px, py)
        if (!el) return { error: '该位置没有元素' }
        return {
          element: {
            tag: el.tagName,
            id: el.id || '',
            className: typeof el.className === 'string' ? el.className.slice(0, 120) : '',
            text: (el.innerText || '').slice(0, 80),
          },
        }
      },
      args: [Math.round(x), Math.round(y)],
    })
    return result || { error: '没有返回值' }
  } catch (e) {
    return { error: String(e?.message || e) }
  }
}

/** 通过 content script 执行合成事件动作 */
async function syntheticAction(tabId, args) {
  try {
    const res = await chrome.tabs.sendMessage(tabId, { type: 'NIGHTWATCH_CALL', method: methodForOp(args.op), arg: args })
    return res || { ok: false, error: '没有返回值' }
  } catch (e) {
    return { ok: false, error: String(e?.message || e) }
  }
}

function methodForOp(op) {
  if (op === 'drag') return 'syntheticDrag'
  if (op === 'click') return 'syntheticClick'
  if (op === 'type') return 'syntheticType'
  if (op === 'sliderGeometry') return 'findSliderGeometry'
  return 'probe'
}

/** 可信输入（CDP） */
async function trustedInput(tabId, args) {
  const cfg = getConfig()
  if (!cfg.action.preferTrustedInput) return { ok: false, error: '配置里关闭了可信输入' }
  const attach = await ensureAttached(tabId)
  if (!attach.ok) {
    logger.warn('action.trusted_unavailable', `无法挂载调试器：${attach.error}`, { code: attach.code })
    return { ok: false, error: attach.error, code: attach.code }
  }
  if (args.op === 'drag') return trustedDrag(tabId, args)
  if (args.op === 'click') return trustedClick(tabId, args)
  if (args.op === 'type') return trustedType(tabId, args)
  return { ok: false, error: `未知可信输入动作 ${args.op}` }
}

/** 截图：优先 CDP（能拿到未压缩原图），失败退回 content 侧 */
async function captureViewport(tabId) {
  try {
    const attach = await ensureAttached(tabId)
    if (attach.ok) {
      const data = await cdpCaptureViewport(tabId)
      if (data) return data
    }
  } catch {}
  // 退路：MV3 的 captureVisibleTab 不需要 debugger 权限
  try {
    const tab = await chrome.tabs.get(tabId)
    if (tab?.windowId != null) {
      const dataUrl = await chrome.tabs.captureVisibleTab(tab.windowId, { format: 'png' })
      return String(dataUrl || '').replace(/^data:image\/\w+;base64,/, '')
    }
  } catch (e) {
    logger.warn('action.fail', `截屏失败：${String(e?.message || e)}`)
  }
  return ''
}

// ---------------- 编排器单例 ----------------

function getOrchestrator() {
  if (orchestrator) return orchestrator
  const cfg = getConfig()
  orchestrator = createOrchestrator({
    getConfig,
    logger,
    vision,
    daemon,
    captureViewport: ({ tabId }) => captureViewport(tabId),
    trustedInput: (args) => trustedInput(args.tabId, args),
    syntheticAction: (args) => syntheticAction(runtime.activeTabId, args),
    hitTest: (pt) => hitTest(runtime.activeTabId, pt),
    readProbe: () => readProbe(),
    onNotify: async ({ title, message, level }) => {
      // chrome.notifications 作为系统通知的补充
      if (level === 'error') {
        try {
          await chrome.notifications.create('nightwatch-alert', {
            type: 'basic',
            iconUrl: 'assets/icon128.png',
            title: String(title).slice(0, 60),
            message: String(message).slice(0, 200),
            priority: 2,
          })
        } catch {}
      }
      broadcast({ type: 'NIGHTWATCH_ALERT', title, message, level })
    },
  })
  return orchestrator
}

// ---------------- 任务 journal（按 tab 维度的任务） ----------------

const journals = new Map()
const TAB_TASK_ID = 'doubao-night'

function getJournal(taskId = TAB_TASK_ID) {
  if (!journals.has(taskId)) {
    journals.set(
      taskId,
      createJournal({
        read: store.read,
        write: store.write,
        taskId,
      }),
    )
  }
  return journals.get(taskId)
}

// ---------------- 广播 ----------------

function broadcast(message) {
  // 广播给 popup / options / 守护脚本；失败忽略（没有监听者很正常）
  try {
    chrome.runtime.sendMessage(message).catch(() => {})
  } catch {}
  // 同步给守护脚本，让外部也能看到实时状态
  if (message?.type === 'NIGHTWATCH_STATE') {
    daemon.reportState(message.payload).catch(() => {})
  }
}

// ---------------- 探针消息处理 ----------------

let handleInFlight = false

async function onProbe(tabId, payload) {
  runtime.lastProbeAt = Date.now()
  runtime.activeTabId = tabId

  const cfg = getConfig()
  // 作用域过滤
  if (cfg.scope.hosts.length) {
    try {
      const host = new URL(payload.url).hostname.toLowerCase()
      if (!cfg.scope.hosts.some((h) => host === h || host.endsWith(`.${h}`))) {
        return { nextPollMs: cfg.detection.pollIntervalMs }
      }
    } catch {}
  }

  // 指定了目标 tab 时只处理它
  if (runtime.targetTabId && runtime.targetTabId !== tabId) {
    return { nextPollMs: cfg.detection.pollIntervalMs }
  }

  const fused = fuseSignals(
    {
      url: payload.url,
      networkUrls: payload.networkUrls || [],
      domSelectors: (payload.candidates || []).map((c) => `${c.kind}:${c.id || c.className || c.tag}`),
      texts: payload.texts || [],
      fullscreenOverlay: payload.overlay?.overlay,
      pageStalled: false,
    },
    { triggerScore: cfg.detection.triggerScore },
  )

  // 记录信号（低频率记录，避免刷屏）
  if (fused.hits.length) {
    logger.debug('detect.signal', '命中检测信号', { score: fused.score, hits: fused.hits.map((h) => h.kind) })
  }

  if (!fused.triggered) {
    return { nextPollMs: cfg.detection.pollIntervalMs }
  }

  // 命中但正在处理：不重入
  if (handleInFlight || !runtime.running || runtime.paused) {
    return { nextPollMs: cfg.detection.pollIntervalMs }
  }

  handleInFlight = true
  runtime.challengeCount += 1
  const journal = getJournal()
  const stepId = `challenge-${runtime.challengeCount}`

  try {
    await journal.declareSteps([stepId], { vendor: payload.vendor, targetTab: tabId })
    await journal.setState(TASK_STATE.RUNNING)
    const began = await journal.beginStep(stepId, { fingerprint: fingerprint(payload.url) })
    await logger.info(
      EVENTS.DETECT_TRIGGER,
      '检测到验证弹窗',
      { score: fused.score, hits: fused.hits, vendor: payload.vendor, typeHint: guessTypeFromText(payload.texts) },
      { taskId: TAB_TASK_ID, step: stepId },
    )
    broadcast({ type: 'NIGHTWATCH_STATE', payload: { ...runtime, lastSignals: fused } })

    const probe = { ...payload, fused, viewport: payload.viewport }
    const outcome = await getOrchestrator().handleChallenge({
      tabId,
      probe,
      journal,
      taskId: TAB_TASK_ID,
      stepId,
    })

    runtime.lastOutcome = outcome
    if (outcome.status === 'passed' || outcome.status === 'resolved_by_dom') {
      await journal.completeStep(stepId, { token: began.token, result: outcome.status })
      await journal.setMeta({ lastPassedAt: Date.now(), lastVendor: payload.vendor })
      logger.info(EVENTS.VERIFY_PASSED, '验证通过，继续原任务', { attempt: outcome.attempt, path: outcome.path, source: outcome.planSource })
    } else {
      await journal.failStep(stepId, { error: outcome.status, terminal: true })
      await journal.setState(TASK_STATE.HALTED, { reason: `验证未通过（${outcome.status}）` })
      runtime.paused = true
      logger.error(EVENTS.TASK_HALTED, '任务已停机，等待人工介入', { outcome })
    }
    broadcast({ type: 'NIGHTWATCH_STATE', payload: { ...runtime, lastOutcome: outcome } })
  } catch (e) {
    logger.error('task.step_failed', `处理验证时异常：${String(e?.message || e)}`, { stack: String(e?.stack || '').slice(0, 800) })
  } finally {
    handleInFlight = false
  }

  return { nextPollMs: cfg.detection.pollIntervalMs }
}

// ---------------- 消息路由 ----------------

chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  const tabId = sender.tab?.id

  if (msg?.type === 'NIGHTWATCH_PROBE') {
    onProbe(tabId, msg.payload).then((res) => sendResponse(res))
    return true
  }

  if (msg?.type === 'NIGHTWATCH_CONTENT_READY') {
    if (runtime.running && !runtime.targetTabId) runtime.activeTabId = tabId
    sendResponse({ ok: true, running: runtime.running })
    return false
  }

  if (msg?.type === 'NIGHTWATCH_ACTION_RESULT') {
    logger.debug('action.click', '动作结果回报', msg.payload)
    sendResponse({ ok: true })
    return false
  }

  if (msg?.type === 'NIGHTWATCH_GET_STATE') {
    Promise.all([loadConfig(), store.read(KEYS.logs)]).then(async ([cfg, logs]) => {
      const journal = getJournal()
      sendResponse({
        ok: true,
        runtime: { ...runtime },
        config: cfg,
        validation: validateConfig(cfg),
        journal: await journal.snapshot(),
        logs: logs?.entries?.slice(-200) || [],
        attached: runtime.activeTabId ? isAttached(runtime.activeTabId) : false,
      })
    })
    return true
  }

  if (msg?.type === 'NIGHTWATCH_SAVE_CONFIG') {
    saveConfig(msg.payload).then(async (cfg) => {
      logger.info(EVENTS.CONFIG_SAVED, '配置已保存', {
        baseUrl: cfg.ai.baseUrl,
        model: cfg.ai.model,
        hasKey: Boolean(cfg.ai.apiKey),
      })
      sendResponse({ ok: true, config: cfg, validation: validateConfig(cfg) })
    })
    return true
  }

  if (msg?.type === 'NIGHTWATCH_TEST_CONNECTION') {
    loadConfig()
      .then(() => vision.testConnection())
      .then((res) => sendResponse(res))
    return true
  }

  if (msg?.type === 'NIGHTWATCH_EXPORT_CONFIG') {
    loadConfig().then((cfg) => {
      const data = exportConfig(cfg, { includeSecret: Boolean(msg.includeSecret) })
      logger.info(EVENTS.CONFIG_EXPORTED, '配置已导出', { includeSecret: Boolean(msg.includeSecret) })
      sendResponse({ ok: true, data })
    })
    return true
  }

  if (msg?.type === 'NIGHTWATCH_IMPORT_CONFIG') {
    const parsed = importConfig(msg.payload)
    if (!parsed.ok) return sendResponse(parsed), false
    saveConfig(parsed.config).then((cfg) => {
      logger.info(EVENTS.CONFIG_IMPORTED, '配置已导入', { valid: parsed.valid })
      sendResponse({ ok: true, config: cfg, validation: validateConfig(cfg), issues: parsed.issues })
    })
    return true
  }

  if (msg?.type === 'NIGHTWATCH_START') {
    startWatching(msg.tabId).then((r) => sendResponse(r))
    return true
  }

  if (msg?.type === 'NIGHTWATCH_STOP') {
    stopWatching().then((r) => sendResponse(r))
    return true
  }

  if (msg?.type === 'NIGHTWATCH_RESET_TASK') {
    getJournal().reset().then(async () => {
      runtime.challengeCount = 0
      runtime.lastOutcome = null
      getOrchestrator().resetCooldown()
      logger.info('task.resume', '任务记录已重置')
      sendResponse({ ok: true })
    })
    return true
  }

  if (msg?.type === 'NIGHTWATCH_DAEMON_PING') {
    daemon.ping().then((r) => sendResponse(r))
    return true
  }

  if (msg?.type === 'NIGHTWATCH_APPLY_DAEMON_TOKEN') {
    loadConfig().then(async (cfg) => {
      const r = await daemon.resolveToken()
      sendResponse({ ok: Boolean(r), token: r ? '已获取' : null })
    })
    return true
  }

  if (msg?.type === 'NIGHTWATCH_ROBUSTNESS_SELFTEST') {
    runSelfTest().then((r) => sendResponse(r))
    return true
  }

  return false
})

// ---------------- 启停 ----------------

async function startWatching(tabId = null) {
  await loadConfig()
  runtime.running = true
  runtime.paused = false
  runtime.targetTabId = tabId || null
  runtime.activeTabId = tabId || runtime.activeTabId
  getOrchestrator()
  await getJournal().setState(TASK_STATE.RUNNING)
  logger.info(EVENTS.TASK_START, '开始监视验证弹窗', { tabId: runtime.targetTabId })
  broadcast({ type: 'NIGHTWATCH_STATE', payload: { ...runtime } })
  await daemon.notify({ title: 'Nightwatch', message: '已开始监视验证弹窗', level: 'info' })
  return { ok: true, runtime }
}

async function stopWatching() {
  runtime.running = false
  runtime.paused = false
  if (runtime.activeTabId) await detach(runtime.activeTabId).catch(() => {})
  await getJournal().setState(TASK_STATE.PAUSED, { reason: '用户手动停止' })
  logger.info(EVENTS.TASK_HALTED, '已停止监视')
  broadcast({ type: 'NIGHTWATCH_STATE', payload: { ...runtime } })
  return { ok: true, runtime }
}

// ---------------- 自检 ----------------

/**
 * 内置自检：不依赖网络，验证"几何/退避/打码/journal"这些核心不变量还在。
 * 设置页可以一键跑，验收清单里会引用它的结果。
 */
async function runSelfTest() {
  const results = []
  const check = async (name, fn) => {
    try {
      const r = await fn()
      results.push({ name, ok: Boolean(r?.ok), detail: r?.detail })
    } catch (e) {
      results.push({ name, ok: false, detail: String(e?.message || e) })
    }
  }

  await check('crypto/random 可用', () => ({
    ok: typeof crypto?.getRandomValues === 'function',
    detail: 'MV3 需要 crypto.getRandomValues',
  }))

  await check('退避单调递增且封顶', () => {
    const a = backoffDelayMs(1, { baseMs: 1000, factor: 2, maxMs: 10000, jitter: 0 })
    const b = backoffDelayMs(3, { baseMs: 1000, factor: 2, maxMs: 10000, jitter: 0 })
    const c = backoffDelayMs(20, { baseMs: 1000, factor: 2, maxMs: 10000, jitter: 0 })
    return { ok: a === 1000 && b === 4000 && c === 10000, detail: `a=${a} b=${b} c=${c}` }
  })

  await check('拖拽轨迹落点精确', () => {
    const pts = buildDragTrajectory({ fromX: 0, fromY: 0, toX: 120, toY: 0, steps: 20, random: () => 0.5 })
    const last = pts[pts.length - 1]
    return { ok: Math.abs(last.x - 120) < 0.001 && Math.abs(last.y) < 0.001, detail: `落点 ${last.x},${last.y}` }
  })

  await check('journal 可读且结构完整', async () => {
    const j = getJournal()
    const snap = await j.snapshot()
    return { ok: typeof snap.stepOrder?.length === 'number', detail: `已记录 ${snap.stepOrder?.length ?? 0} 步` }
  })

  await check('密钥打码生效', () => {
    const masked = maskSecret('sk-test-1234567890abcdef', 4)
    return { ok: masked.includes('*') && !masked.includes('1234567890abcdef'), detail: masked }
  })

  return { ok: results.every((r) => r.ok), results, at: new Date().toISOString() }
}

// ---------------- 生命周期 ----------------

chrome.runtime.onInstalled.addListener(async (details) => {
  runtime.extensionId = chrome.runtime.id
  await loadConfig()
  logger.info('app.event', `扩展已安装/更新（${details.reason}）`)
  // 首次安装时打开设置页，便于立刻填接口
  if (details.reason === 'install') {
    chrome.tabs.create({ url: chrome.runtime.getURL('pages/options.html') }).catch(() => {})
  }
})

chrome.runtime.onStartup.addListener(async () => {
  await loadConfig()
  const journal = getJournal()
  const { uncertain } = await journal.reconcile()
  if (uncertain.length) {
    logger.warn('task.resume', '上次退出时有步骤处于执行中，已暂停待确认', { uncertain })
    await daemon.notify({
      title: 'Nightwatch：需要确认',
      message: `上次有 ${uncertain.length} 个步骤执行中被中断，已暂停以免重复执行。`,
      level: 'warn',
    })
  } else {
    logger.info('task.resume', '启动对账完成，没有未决步骤')
  }
})

// service worker 每次被唤醒时也会走一遍（MV3 无 onStartup 的常态）
loadConfig().then(() => {
  runtime.extensionId = chrome.runtime.id
})

// 心跳：让守护脚本知道扩展还活着
chrome.alarms.create('nightwatch-heartbeat', { periodInMinutes: 1 })
chrome.alarms.onAlarm.addListener(async (alarm) => {
  if (alarm.name !== 'nightwatch-heartbeat') return
  try {
    await daemon.heartbeat({
      running: runtime.running,
      paused: runtime.paused,
      activeTabId: runtime.activeTabId,
      lastProbeAt: runtime.lastProbeAt,
      challengeCount: runtime.challengeCount,
    })
  } catch {}
  await flushLogs()
})

// 调试入口：在 service worker 控制台可调用
globalThis.__NIGHTWATCH__ = {
  getConfig,
  loadConfig,
  saveConfig,
  runtime,
  logger,
  vision,
  daemon,
  getJournal,
  getOrchestrator,
  readProbe,
  startWatching,
  stopWatching,
  runSelfTest,
  fuseSignals,
}
