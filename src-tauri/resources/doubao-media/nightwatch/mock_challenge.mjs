/**
 * 模拟九宫格验证（Mock Challenge）。
 *
 * 目的：不等豆包真实弹出验证码，也能完整演练"截图 → AI 识别 → 点选 → 提交 →
 * 复检 → HUD 日志"整条链路。模拟弹窗完全按照真实验证码的探针协议
 * （window.__WISHBOX_GRID__.request(op)）实现，guard 无需任何特殊分支。
 *
 * 与真实验证的边界（重要）：
 *   - 只注入到本机工位页面的顶层文档，不碰跨域 frame，不绕过任何真实鉴权；
 *   - 回执的 source 仍是 'provider_message'，但这个"provider"是本地模拟器，
 *     结果只用于演练与演示，绝不写入真实账号状态以外的任何外部系统；
 *   - 演练结束自动拆除弹窗并恢复真实探针（如果存在）。
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { getDataDir } from '../env_loader.mjs'
import { readLiveAiConfig } from './settings.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

/** 题库：四类目标 + 每类若干 emoji。AI 需要按题面挑出对应类别的格子。 */
const KIND_LIBRARY = [
  { key: 'animal', label: '动物', items: ['🐱', '🐶', '🐰', '🦊', '🐼', '🐸'] },
  { key: 'plant', label: '植物', items: ['🌳', '🌻', '🍀', '🌵', '🌷', '🍁'] },
  { key: 'vehicle', label: '交通工具', items: ['🚗', '🚌', '✈️', '🚲', '🚂', '🚁'] },
  { key: 'fruit', label: '水果', items: ['🍎', '🍌', '🍇', '🍉', '🍓', '🍍'] },
]

/**
 * 生成一次题目：随机目标类别 + 9 格内容（保证 2~4 个正确答案）。
 * 纯函数，便于单测。
 */
export function buildMockRound(rand = Math.random) {
  const target = KIND_LIBRARY[Math.floor(rand() * KIND_LIBRARY.length)]
  const others = KIND_LIBRARY.filter((k) => k !== target)
  const cells = []
  let correct = 0
  for (let i = 0; i < 9; i += 1) {
    const wantCorrect = correct < 2 && (9 - i <= 4 - correct || rand() < 0.4)
    const takeTarget = correct < 2 ? wantCorrect || i === 8 && correct < 2 : rand() < 0.25 && correct < 4
    if (takeTarget) {
      correct += 1
      cells.push(target.items[Math.floor(rand() * target.items.length)])
    } else {
      const pool = others[Math.floor(rand() * others.length)]
      cells.push(pool.items[Math.floor(rand() * pool.items.length)])
    }
  }
  return { target, cells, answerCount: correct }
}

/** 注入到顶层文档的模拟器源码（字符串，通过 Runtime.evaluate 执行）。 */
export function buildMockSource() {
  const kindsJson = JSON.stringify(KIND_LIBRARY)
  return `
(() => {
  if (window.__WB_MOCK__) return { ok: true, already: true }
  const KINDS = ${kindsJson}
  const S = {
    revision: 0, challengeId: '', target: null, cells: [],
    clicks: 0, receipt: null, armed: false,
    savedGrid: window.__WISHBOX_GRID__ || null,
    errorTimer: null,
  }
  const CSS = [
    '#__wb-mock__{position:fixed;inset:0;z-index:2147483640;display:flex;align-items:center;justify-content:center;',
    'background:rgba(15,23,42,0.55);font:14px -apple-system,"PingFang SC",sans-serif}',
    '#__wb-mock__ .wbm-card{background:#fff;border-radius:14px;padding:18px 22px;box-shadow:0 18px 60px rgba(0,0,0,.35);',
    'display:flex;flex-direction:column;gap:12px;min-width:420px}',
    '#__wb-mock__ .wbm-head{display:flex;justify-content:space-between;align-items:center;gap:16px}',
    '#__wb-mock__ .wbm-prompt{font-size:15px;font-weight:600;color:#111}',
    '#__wb-mock__ .wbm-refresh{border:1px solid #d1d5db;border-radius:8px;background:#f9fafb;padding:5px 14px;',
    'font-size:13px;cursor:pointer}',
    '#__wb-mock__ .wbm-refresh:hover{background:#f3f4f6}',
    '#__wb-mock__ .wbm-grid{display:grid;grid-template-columns:repeat(3,110px);gap:10px;justify-content:center}',
    '#__wb-mock__ .wbm-cell{width:110px;height:110px;border:2px solid #e5e7eb;border-radius:10px;overflow:hidden;',
    'cursor:pointer;background:#fff;padding:0}',
    '#__wb-mock__ .wbm-cell.selected{border-color:#3b82f6;box-shadow:0 0 0 2px rgba(59,130,246,.35)}',
    '#__wb-mock__ .wbm-cell canvas{display:block;width:106px;height:106px}',
    '#__wb-mock__ .wbm-foot{display:flex;justify-content:space-between;align-items:center;gap:16px}',
    '#__wb-mock__ .wbm-error{color:#dc2626;font-size:13px;min-height:18px}',
    '#__wb-mock__ .wbm-submit{border:0;border-radius:9px;background:#2563eb;color:#fff;font-size:14px;',
    'padding:8px 26px;cursor:pointer}',
    '#__wb-mock__ .wbm-submit:hover{background:#1d4ed8}',
    '#__wb-mock__ .wbm-tag{font-size:11px;color:#9ca3af}',
  ].join('')

  const el = (tag, cls, text) => {
    const node = document.createElement(tag)
    if (cls) node.className = cls
    if (text != null) node.textContent = text
    return node
  }

  function drawCell(canvas, emoji) {
    const ctx = canvas.getContext('2d')
    ctx.fillStyle = '#ffffff'
    ctx.fillRect(0, 0, canvas.width, canvas.height)
    ctx.font = '58px "Apple Color Emoji",sans-serif'
    ctx.textAlign = 'center'
    ctx.textBaseline = 'middle'
    ctx.fillText(emoji, canvas.width / 2, canvas.height / 2 + 4)
  }

  function build() {
    const rand = Math.random
    S.target = KINDS[Math.floor(rand() * KINDS.length)]
    const others = KINDS.filter((k) => k !== S.target)
    S.cells = []
    let correct = 0
    for (let i = 0; i < 9; i += 1) {
      const wantMore = correct < 2 || (correct < 4 && rand() < 0.22)
      if (wantMore) {
        correct += 1
        S.cells.push(S.target.items[Math.floor(rand() * S.target.items.length)])
      } else {
        const pool = others[Math.floor(rand() * others.length)]
        S.cells.push(pool.items[Math.floor(rand() * pool.items.length)])
      }
    }
  }

  function render() {
    S.revision += 1
    S.challengeId = 'mock-challenge-' + S.revision
    S.clicks = 0
    S.receipt = null
    S.armed = false
    document.getElementById('__wb-mock__')?.remove()
    const root = el('div')
    root.id = '__wb-mock__'
    root.className = 'wb-mock-captcha captcha'   // 类名带 captcha，命中"弹层存在"检测
    const style = el('style')
    style.textContent = CSS
    root.appendChild(style)
    const card = el('div', 'wbm-card')
    const head = el('div', 'wbm-head')
    const prompt = el('div', 'wbm-prompt', '请选择所有包含' + S.target.label + '的图片，并点击提交')
    prompt.id = '__wb-mock-prompt__'
    const refresh = el('button', 'wbm-refresh', '刷新')
    refresh.type = 'button'
    refresh.id = '__wb-mock-refresh__'
    refresh.addEventListener('click', () => { build(); render() })
    head.appendChild(prompt)
    head.appendChild(refresh)
    const grid = el('div', 'wbm-grid')
    grid.id = '__wb-mock-grid__'
    S.cells.forEach((emoji, index) => {
      const cell = el('button', 'wbm-cell')
      cell.type = 'button'
      cell.dataset.index = String(index + 1)
      cell.dataset.kind = emoji
      cell.setAttribute('aria-checked', 'false')
      cell.setAttribute('role', 'checkbox')
      const canvas = el('canvas')
      canvas.width = 106; canvas.height = 106
      drawCell(canvas, emoji)
      cell.appendChild(canvas)
      cell.addEventListener('click', () => {
        const on = cell.getAttribute('aria-checked') === 'true'
        cell.setAttribute('aria-checked', on ? 'false' : 'true')
        cell.classList.toggle('selected', !on)
      })
      grid.appendChild(cell)
    })
    const foot = el('div', 'wbm-foot')
    const err = el('div', 'wbm-error')
    err.id = '__wb-mock-error__'
    const submit = el('button', 'wbm-submit', '提交')
    submit.type = 'button'
    submit.id = '__wb-mock-submit__'
    submit.addEventListener('click', () => {
      S.clicks += 1
      const chosen = selectedKinds()
      const ok = chosen.length >= 2 && chosen.every((k) => S.target.items.includes(k))
      if (ok) {
        err.textContent = ''
        S.receipt = { challengeId: S.challengeId, status: 'success', source: 'provider_message', at: Date.now() }
        setTimeout(() => { root.style.display = 'none' }, 600)
      } else {
        err.textContent = '验证失败，请重试（选择的图片不符合题意）'
        clearTimeout(S.errorTimer)
        S.errorTimer = setTimeout(() => { err.textContent = '' }, 2500)
        grid.querySelectorAll('.wbm-cell').forEach((c) => {
          c.setAttribute('aria-checked', 'false'); c.classList.remove('selected')
        })
      }
    })
    const tag = el('div', 'wbm-tag', '模拟验证 · 仅用于本机演练')
    foot.appendChild(err)
    foot.appendChild(tag)
    foot.appendChild(submit)
    card.appendChild(head)
    card.appendChild(grid)
    card.appendChild(foot)
    root.appendChild(card)
    document.documentElement.appendChild(root)
  }

  function selectedKinds() {
    return [...gridNode().querySelectorAll('.wbm-cell[aria-checked="true"]')]
      .map((c) => c.dataset.kind)
  }
  function gridNode() { return document.getElementById('__wb-mock-grid__') }
  const rectOf = (node) => {
    const r = node.getBoundingClientRect()
    return { x: r.left, y: r.top, width: r.width, height: r.height }
  }

  function snapshot() {
    const grid = gridNode()
    if (!grid || !document.documentElement.contains(grid)) return { ok: false, reason: '模拟验证未显示' }
    const submit = document.getElementById('__wb-mock-submit__')
    const promptEl = document.getElementById('__wb-mock-prompt__')
    const cells = [...grid.querySelectorAll('.wbm-cell')].map((cell, i) => ({
      index: i + 1,
      rect: rectOf(cell),
      selected: cell.getAttribute('aria-checked') === 'true',
      hit: true,
    }))
    return {
      ok: true,
      challengeId: S.challengeId,
      prompt: (promptEl?.textContent || '').replace(/\\s+/g, ' ').trim(),
      mode: 'click',
      viewport: { width: innerWidth, height: innerHeight },
      cells,
      dropZone: null,
      submit: { rect: rectOf(submit), enabled: true, hit: true, clicks: S.clicks, trustedClicks: 0 },
      errorText: document.getElementById('__wb-mock-error__')?.textContent || '',
    }
  }

  function composeSheet(large) {
    const state = snapshot()
    if (!state.ok) return state
    const cells = [...gridNode().querySelectorAll('.wbm-cell')]
    const tile = large ? 340 : 300
    const gap = 20
    const labelH = 34
    const sheet = document.createElement('canvas')
    sheet.width = tile * 3 + gap * 4
    sheet.height = (tile + labelH) * 3 + gap * 4
    const ctx = sheet.getContext('2d')
    ctx.fillStyle = '#ffffff'
    ctx.fillRect(0, 0, sheet.width, sheet.height)
    ctx.font = 'bold ' + (large ? 26 : 20) + 'px sans-serif'
    cells.forEach((cell, index) => {
      const x = (index % 3) * (tile + gap) + gap
      const y = Math.floor(index / 3) * (tile + labelH + gap) + gap
      ctx.fillStyle = '#111111'
      ctx.fillText(String(index + 1), x, y + (large ? 26 : 22))
      ctx.drawImage(cell.querySelector('canvas'), x, y + labelH, tile, tile)
    })
    return { ok: true, challengeId: S.challengeId, data: sheet.toDataURL('image/png').split(',')[1] }
  }

  function submitOp(expected) {
    const state = snapshot()
    if (!state.ok) return { ok: false, reason: '模拟验证未显示' }
    const chosen = state.cells.filter((c) => c.selected).map((c) => c.index)
    if (state.challengeId !== expected.challengeId
      || JSON.stringify(chosen) !== JSON.stringify(expected.selected)
      || state.submit.clicks !== expected.clicks) {
      return { ok: false, reason: '提交前置条件变化，取消兜底点击' }
    }
    document.getElementById('__wb-mock-submit__').click()
    return { ok: true, dispatched: true }
  }

  window.__WB_MOCK__ = {
    request(op = 'read', expected = {}) {
      try {
        if (op === 'read') return snapshot()
        if (op === 'image') return composeSheet(Boolean(expected.large))
        if (op === 'arm') {
          if (S.challengeId !== expected.challengeId) return { ok: false, reason: '提交题目已变化' }
          S.armed = true
          return { ok: true }
        }
        if (op === 'submit') return submitOp(expected)
        if (op === 'result') {
          if (!expected.challengeId) {
            return S.receipt ? { ok: true, ...S.receipt } : { ok: false, reason: '未收到本题的验证成功回执' }
          }
          return S.receipt && S.receipt.challengeId === expected.challengeId
            ? { ok: true, ...S.receipt } : { ok: false, reason: '未收到本题的验证成功回执' }
        }
        if (op === 'refresh') {
          const before = S.challengeId
          build(); render()
          return { ok: true, action: 'click', label: '刷新', challengeId: before, nextChallengeId: S.challengeId }
        }
        if (op === 'diagnostics') {
          const state = snapshot()
          return state.ok ? { ok: true, snapshot: state, at: Date.now(), events: [], images: [], controls: [] } : state
        }
        return { ok: false, reason: '不支持的操作: ' + op }
      } catch (error) { return { ok: false, reason: String(error) } }
    },
    teardown() {
      document.getElementById('__wb-mock__')?.remove()
      if (S.savedGrid) window.__WISHBOX_GRID__ = S.savedGrid
      else { try { delete window.__WISHBOX_GRID__ } catch { window.__WISHBOX_GRID__ = undefined } }
      try { delete window.__WB_MOCK__ } catch { window.__WB_MOCK__ = undefined }
      return { ok: true }
    },
    state: () => ({ challengeId: S.challengeId, clicks: S.clicks, hasReceipt: Boolean(S.receipt) }),
  }
  // 模拟探针覆盖真实探针（真实探针在无验证弹窗时本来就返回 ok:false）
  window.__WISHBOX_GRID__ = { request: (op, expected) => window.__WB_MOCK__.request(op, expected) }
  build(); render()
  return { ok: true, challengeId: S.challengeId, prompt: document.getElementById('__wb-mock-prompt__').textContent }
})()
`
}

/** 轻量 trace：目录 + timeline + 截图 + result.json。 */
function createMockTrace(accountId) {
  const base = path.join(getDataDir(), 'nightwatch')
  fs.mkdirSync(base, { recursive: true })
  const stamp = new Date().toISOString().replace(/[-:T]/g, '').slice(0, 14)
  const dir = path.join(base, `${stamp}_${accountId || 'default'}_mock`)
  fs.mkdirSync(dir, { recursive: true })
  const events = []
  const startedAt = Date.now()
  const add = (event, data) => {
    events.push({ at: Date.now(), elapsedMs: Date.now() - startedAt, event, data })
    try { fs.writeFileSync(path.join(dir, 'trace.json'), JSON.stringify({ mock: true, startedAt, timeline: events }, null, 2)) } catch {}
  }
  const saveShot = (name, base64) => {
    if (!base64) return null
    const file = path.join(dir, `${name}.png`)
    try { fs.writeFileSync(file, Buffer.from(base64, 'base64')); return path.basename(file) } catch { return null }
  }
  const finish = (result) => {
    try { fs.writeFileSync(path.join(dir, 'result.json'), JSON.stringify({ ...result, dir, elapsedMs: Date.now() - startedAt }, null, 2)) } catch {}
  }
  return { dir, add, saveShot, finish }
}

/**
 * 跑一轮模拟验证：注入 → guard 强制处理 → 拆除。
 * 返回 { passed, status, receipt, error, dir, elapsedMs }。
 */
export async function runMockVerification({ cdpPort, accountId = 'default', rounds = 1, log = () => {} } = {}) {
  if (!cdpPort) throw new Error('缺少 cdpPort')
  const trace = createMockTrace(accountId)
  const bootAt = Date.now()
  trace.add('mock_start', { cdpPort, accountId, rounds })
  const liveAi = readLiveAiConfig({ maxTokens: 1800, temperature: 0 })
  if (!liveAi.baseUrl) {
    trace.finish({ passed: false, status: 'config_error', error: 'AI 视觉配置为空，先在设置里配好模型' })
    throw new Error('AI 视觉配置为空')
  }

  const { DoubaoBridge } = await import('../lib/bridge.mjs')
  const br = new DoubaoBridge({ port: cdpPort, autoLaunch: false })
  if (!(await br.connect())) throw new Error(`连接工位失败（端口 ${cdpPort}）`)

  const probePath = path.join(__dirname, 'injected', 'probe.mjs')
  const probeSource = fs.existsSync(probePath) ? fs.readFileSync(probePath, 'utf8') : ''
  const { createGuard, GUARD_RESULT } = await import('./guard.mjs')
  const { finishPageHud } = await import('./page_hud.mjs')

  let injected = null
  let result = null
  try {
    injected = await br.session.evaluate(buildMockSource())
    trace.add('mock_injected', injected)
    log('info', `[mock] 模拟弹窗已注入：${injected?.challengeId} ${injected?.prompt || ''}`)

    const guard = createGuard({
      session: br.session,
      getConfig: () => ({
        ai: liveAi,
        detection: { triggerScore: 3, cooldownMs: 3000, pollIntervalMs: 2000 },
        retry: { maxAttemptsPerChallenge: 4, backoffBaseMs: 1200, backoffFactor: 2.0, backoffMaxMs: 12_000 },
        action: { settleAfterReleaseMs: 900, maxTrajectorySteps: 32, preferTrustedInput: false },
        verify: { passWindowMs: 8000, passStableTicks: 3 },
      }),
      probeSource,
      logger: {
        info: (e, m, d) => { log('info', `[nightwatch] ${e} ${m}`, d); trace.add('log', { level: 'info', event: e, message: m, data: d }) },
        warn: (e, m, d) => { log('warn', `[nightwatch] ${e} ${m}`, d); trace.add('log', { level: 'warn', event: e, message: m, data: d }) },
        error: (e, m, d) => { log('error', `[nightwatch] ${e} ${m}`, d); trace.add('log', { level: 'error', event: e, message: m, data: d }) },
        debug: (e, m, d) => trace.add('log', { level: 'debug', event: e, message: m, data: d }),
      },
      onStep: async (step) => {
        if (step.type === 'screenshot') trace.saveShot(`attempt-${step.attempt}-${step.stage || 'before'}`, step.base64)
        trace.add(step.type, { ...step, base64: undefined })
      },
    })

    result = await guard.handleOnce({ force: true })
    const passed = (result?.status === GUARD_RESULT.PASSED || result?.status === GUARD_RESULT.PASSED_BY_DOM)
      && result?.receipt?.status === 'success' && result?.receipt?.source === 'provider_message'
    trace.add('mock_result', { status: result?.status, passed, receipt: result?.receipt || null, error: result?.error || null })
    try { await finishPageHud(br.session, passed, passed ? '（模拟验证）' : `（模拟 ${result?.status || '未知'}）`) } catch {}
    trace.finish({ passed, status: result?.status, code: result?.code || null, receipt: result?.receipt || null, error: result?.error || null })
    return {
      passed, status: result?.status || 'unknown', code: result?.code || null,
      receipt: result?.receipt || null, error: result?.error || null,
      attempts: result?.attempts ?? null, dir: trace.dir, elapsedMs: Date.now() - bootAt,
    }
  } catch (error) {
    const message = String(error?.message || error)
    trace.add('mock_error', { error: message })
    trace.finish({ passed: false, status: 'error', error: message })
    try { await finishPageHud(br.session, false, `（模拟异常：${message.slice(0, 60)}）`) } catch {}
    return { passed: false, status: 'error', error: message, dir: trace.dir, elapsedMs: Date.now() - bootAt }
  } finally {
    try { await br.session.evaluate('window.__WB_MOCK__ && window.__WB_MOCK__.teardown()') } catch {}
    try { br.close() } catch {}
  }
}
