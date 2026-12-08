#!/usr/bin/env node
/**
 * 端到端验收脚本：用真实浏览器把扩展装进去跑一遍。
 *
 * 为什么必须用真实浏览器：MV3 的 content script、MAIN world 注入、chrome.debugger
 * 在 Node 里全都模拟不出来。只有真的把扩展装进 Chrome 才能验收。
 *
 * 为什么用 Chrome for Testing：Google Chrome / Edge 从 137 版起禁用了
 * --load-extension（静默忽略），只有 Chrome for Testing / Chromium 还能加载未打包扩展。
 *
 * 为什么走 file:// 而不是本地 HTTP：
 *   本机环境（沙箱/代理）下 Chrome 子进程访问回环 HTTP 会 hang 住导航，
 *   但 file:// 完全正常。为了测的是"扩展逻辑"而不是"网络环境"，
 *   这里用 file:// 加载 mock 页面，并在临时扩展副本里补上 file:// 匹配与权限。
 *   生产 manifest 不含 file://（不需要，也不该有）。
 *
 * 为什么不用 Page.navigate：同环境下它可能永不返回；改为启动时直接带 URL。
 *
 * 用法：
 *   node tests/e2e.mjs            # 无头
 *   node tests/e2e.mjs --headful  # 有界面，便于人工观察
 */

import fs from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import { fileURLToPath } from 'node:url'
import { spawn } from 'node:child_process'

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '..')
const EXT_DIR = path.join(ROOT, 'extension')
const MOCK_DIR = path.join(ROOT, 'mock')

const CHROME_CANDIDATES = [
  path.join(
    os.homedir(),
    'Library',
    'Caches',
    'nightwatch',
    'chrome-for-testing',
    'Google Chrome for Testing.app',
    'Contents',
    'MacOS',
    'Google Chrome for Testing',
  ),
  '/Applications/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing',
  '/Applications/Chromium.app/Contents/MacOS/Chromium',
]

function findChrome() {
  for (const p of CHROME_CANDIDATES) if (fs.existsSync(p)) return p
  throw new Error(
    [
      '找不到支持 --load-extension 的浏览器。',
      'Google Chrome 与 Edge 从 137 版起禁用了该开关，端到端验收必须用 Chrome for Testing。',
      '装法：brew install --cask chrome-for-testing',
      `然后放到：${CHROME_CANDIDATES[0]}`,
    ].join('\n'),
  )
}

/**
 * 造一个测试专用的扩展副本，额外允许 file://。
 * 生产扩展不声明 file:// 权限（既不需要也应最小权限）。
 */
function makeTestExtension() {
  const dst = fs.mkdtempSync(path.join(os.tmpdir(), 'nw-ext-'))
  fs.cpSync(EXT_DIR, dst, { recursive: true })
  const mfPath = path.join(dst, 'manifest.json')
  const mf = JSON.parse(fs.readFileSync(mfPath, 'utf8'))
  for (const cs of mf.content_scripts || []) cs.matches = [...new Set([...(cs.matches || []), 'file:///*'])]
  for (const war of mf.web_accessible_resources || []) war.matches = [...new Set([...(war.matches || []), 'file:///*'])]
  mf.host_permissions = [...new Set([...(mf.host_permissions || []), 'file:///*'])]
  fs.writeFileSync(mfPath, JSON.stringify(mf, null, 2))
  return dst
}

/**
 * 唤醒扩展的 service worker（MV3 会闲置回收）。
 * 做法：打开扩展自己的一个页面，这会强制 SW 启动；然后再去找 service_worker target。
 */
async function wakeServiceWorker(debugPort) {
  for (let round = 0; round < 3; round += 1) {
    // 通过扩展页面 URL 唤起 SW（扩展 id 从已出现的 target 里推）
    const res = await fetch(`http://127.0.0.1:${debugPort}/json/list`)
    const list = await res.json()
    const sw = list.find((t) => t.type === 'service_worker' && String(t.url).includes('service-worker.mjs'))
    if (sw) return sw

    const anyExt = list.find((t) => String(t.url).startsWith('chrome-extension://'))
    const extId = anyExt ? new URL(anyExt.url).host : null
    if (extId) {
      // 打开/关闭一个扩展页面来触发 SW
      try {
        const created = await fetch(`http://127.0.0.1:${debugPort}/json/new?${encodeURIComponent(`chrome-extension://${extId}/pages/popup.html`)}`, {
          method: 'PUT',
        })
        const t = await created.json()
        await sleep(1_500)
        if (t?.id) await fetch(`http://127.0.0.1:${debugPort}/json/close/${t.id}`).catch(() => {})
      } catch {}
    }
    for (let i = 0; i < 20; i += 1) {
      await sleep(200)
      const l = await (await fetch(`http://127.0.0.1:${debugPort}/json/list`)).json()
      const found = l.find((t) => t.type === 'service_worker' && String(t.url).includes('service-worker.mjs'))
      if (found) return found
    }
  }
  return null
}

/**
 * 浏览器池：整个验收共用一个 Chrome 进程，避免反复冷启动导致的资源竞争与端口冲突。
 * 每个用例用 Target.createTarget 开新标签页。
 */
function createBrowserPool({ chrome, extDir, headful }) {
  let child = null
  let profile = null
  let debugPort = 0
  let browserCdp = null

  const listTargets = async () => {
    const res = await fetch(`http://127.0.0.1:${debugPort}/json/list`)
    return res.json()
  }

  return {
    async start() {
      profile = fs.mkdtempSync(path.join(os.tmpdir(), 'nw-pool-'))
      debugPort = 9300 + Math.floor(Math.random() * 600)
      const args = [
        `--remote-debugging-port=${debugPort}`,
        `--user-data-dir=${profile}`,
        `--load-extension=${extDir}`,
        '--allow-file-access-from-files',
        '--no-first-run',
        '--no-default-browser-check',
        '--window-size=1280,900',
      ]
      if (!headful) args.push('--headless=new', '--mute-audio')
      args.push('about:blank')

      child = spawn(chrome, args, { stdio: 'ignore', detached: true })
      child.unref()

      let targets = null
      for (let i = 0; i < 150; i += 1) {
        try {
          targets = await listTargets()
          if (targets.find((t) => t.type === 'page')) break
        } catch {}
        await sleep(200)
      }
      if (!targets) throw new Error('浏览器没有启动')

      const page = targets.find((t) => t.type === 'page')
      browserCdp = createCdp(page.webSocketDebuggerUrl)
      await browserCdp.ready
      await browserCdp.send('Runtime.enable').catch(() => {})
    },

    /** 开一个新标签页并连上它 */
    async openPage(url, { settleMs = 2_200 } = {}) {
      const { targetId } = await browserCdp.send('Target.createTarget', { url })
      let info = null
      for (let i = 0; i < 80; i += 1) {
        const ts = await listTargets().catch(() => [])
        info = ts.find((t) => t.id === targetId && t.webSocketDebuggerUrl)
        if (info) break
        await sleep(150)
      }
      if (!info) throw new Error(`页面没有打开：${url}`)

      const cdp = createCdp(info.webSocketDebuggerUrl)
      await cdp.ready
      await cdp.send('Runtime.enable').catch(() => {})
      if (settleMs) await sleep(settleMs)

      const close = async () => {
        cdp.close()
        await fetch(`http://127.0.0.1:${debugPort}/json/close/${targetId}`).catch(() => {})
      }
      return { cdp, targetId, close }
    },

    /** 找（必要时唤醒）扩展的 service worker */
    async findServiceWorker() {
      for (let round = 0; round < 4; round += 1) {
        const ts = await listTargets().catch(() => [])
        const sw = ts.find((t) => t.type === 'service_worker' && String(t.url).includes('service-worker.mjs'))
        if (sw) return sw

        // 打开扩展页面来强制唤醒 SW
        const anyExt = ts.find((t) => String(t.url).startsWith('chrome-extension://'))
        const extId = anyExt ? new URL(anyExt.url).host : null
        if (extId) {
          const made = await fetch(
            `http://127.0.0.1:${debugPort}/json/new?${encodeURIComponent(`chrome-extension://${extId}/pages/popup.html`)}`,
            { method: 'PUT' },
          )
            .then((r) => r.json())
            .catch(() => null)
          await sleep(1_600)
          if (made?.id) await fetch(`http://127.0.0.1:${debugPort}/json/close/${made.id}`).catch(() => {})
        } else {
          await sleep(600)
        }
      }
      return null
    },

    stop() {
      try {
        browserCdp?.close()
      } catch {}
      try {
        process.kill(-child.pid, 'SIGKILL')
      } catch {
        try {
          child.kill('SIGKILL')
        } catch {}
      }
      try {
        fs.rmSync(profile, { recursive: true, force: true })
      } catch {}
    },
  }
}

/** 极简 CDP 客户端（只依赖 Node 内置 WebSocket） */
function createCdp(wsUrl) {
  const ws = new WebSocket(wsUrl)
  let nextId = 0
  const pending = new Map()

  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data)
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id)
      pending.delete(msg.id)
      msg.error ? reject(new Error(JSON.stringify(msg.error))) : resolve(msg.result)
    }
  }

  return {
    ready: new Promise((resolve, reject) => {
      ws.onopen = resolve
      ws.onerror = () => reject(new Error('CDP WebSocket 连接失败'))
    }),
    close: () => {
      try {
        ws.close()
      } catch {}
    },
    send(method, params = {}, timeoutMs = 20_000) {
      const id = ++nextId
      return new Promise((resolve, reject) => {
        pending.set(id, { resolve, reject })
        ws.send(JSON.stringify({ id, method, params }))
        setTimeout(() => {
          if (pending.has(id)) {
            pending.delete(id)
            reject(new Error(`CDP 超时：${method}`))
          }
        }, timeoutMs)
      })
    },
    async evaluate(expression) {
      const r = await this.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text)
      return r.result?.value
    },
  }
}

const results = []
const record = (name, ok, detail = '') => {
  results.push({ name, ok, detail })
  console.log(`${ok ? '✔' : '✘'} ${name}${detail ? `  —  ${detail}` : ''}`)
}

/** 用可信输入（CDP Input 域）做一次拖拽 */
async function cdpDrag(cdp, from, to, { steps = 26, stepDelayMs = 12 } = {}) {
  const fx = Math.round(from.x)
  const fy = Math.round(from.y)
  const tx = Math.round(to.x)
  const ty = Math.round(to.y)

  await cdp.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: fx, y: fy, button: 'none', buttons: 0 })
  await cdp.send('Input.dispatchMouseEvent', { type: 'mousePressed', x: fx, y: fy, button: 'left', buttons: 1, clickCount: 1 })
  for (let i = 1; i <= steps; i += 1) {
    const t = i / steps
    await cdp.send('Input.dispatchMouseEvent', {
      type: 'mouseMoved',
      x: Math.round(fx + (tx - fx) * t),
      y: Math.round(fy + (ty - fy) * t),
      button: 'left',
      buttons: 1,
    })
    await sleep(stepDelayMs)
  }
  await cdp.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: tx, y: ty, button: 'left', buttons: 0, clickCount: 1 })
}

const readMockEvents = async (cdp) => {
  const raw = await cdp.evaluate('localStorage.getItem("nightwatch:mock:events")')
  try {
    return JSON.parse(raw || '[]')
  } catch {
    return []
  }
}

const fileUrl = (rel, query = '') => `file://${path.join(MOCK_DIR, rel)}${query}`

/**
 * 启动一个浏览器并打开指定页面，返回 { cdp, sw }。
 * 每次用独立 profile，互不干扰。
 */
async function launchPage({ chrome, extDir, url, headful, keepOpenMs = 0 }) {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'nw-profile-'))
  const debugPort = 9300 + Math.floor(Math.random() * 600)
  const args = [
    `--remote-debugging-port=${debugPort}`,
    `--user-data-dir=${profile}`,
    `--load-extension=${extDir}`,
    '--allow-file-access-from-files',
    '--no-first-run',
    '--no-default-browser-check',
    '--window-size=1280,900',
  ]
  if (!headful) args.push('--headless=new', '--mute-audio')
  args.push(url)

  const child = spawn(chrome, args, { stdio: 'ignore', detached: true })
  child.unref()

  const kill = () => {
    try {
      process.kill(-child.pid, 'SIGKILL')
    } catch {
      try {
        child.kill('SIGKILL')
      } catch {}
    }
    try {
      fs.rmSync(profile, { recursive: true, force: true })
    } catch {}
  }

  // 等 page target 出现且 URL 对上
  let target = null
  let sw = null
  for (let i = 0; i < 120; i += 1) {
    try {
      const res = await fetch(`http://127.0.0.1:${debugPort}/json/list`)
      const list = await res.json()
      target = list.find((t) => t.type === 'page' && String(t.url).startsWith('file://'))
      sw = sw || list.find((t) => t.type === 'service_worker' && String(t.url).includes('service-worker.mjs'))
      if (target?.webSocketDebuggerUrl) break
    } catch {}
    await sleep(200)
  }
  if (!target) {
    kill()
    throw new Error('页面没有打开')
  }

  const cdp = createCdp(target.webSocketDebuggerUrl)
  await cdp.ready
  await cdp.send('Runtime.enable').catch(() => {})

  // 给扩展注入 + mock 初始化留时间
  await sleep(keepOpenMs || 2_200)
  // MV3 的 SW 会休眠，需要时可主动唤醒
  sw = sw || (await wakeServiceWorker(debugPort))
  return { cdp, sw, kill, debugPort }
}

async function main() {
  const headful = process.argv.includes('--headful')
  const chrome = findChrome()
  const testExt = makeTestExtension()

  console.log(`浏览器: ${path.basename(chrome)}`)
  console.log(`测试扩展: ${testExt}\n`)

  const pool = createBrowserPool({ chrome, extDir: testExt, headful })
  await pool.start()

  // 统一用例包装：开页 -> 清空事件日志 -> 跑 -> 关页
  // 清空是必要的：所有 file:// 页面共享同一个 localStorage 源，
  // 上一个用例的通过记录会污染下一个用例的断言。
  const withPage = async (rel, query, fn, settleMs) => {
    const page = await pool.openPage(fileUrl(rel, query), { settleMs: settleMs ?? 2_200 })
    try {
      await page.cdp.evaluate('localStorage.removeItem("nightwatch:mock:events")').catch(() => {})
      return await fn(page)
    } finally {
      await page.close()
    }
  }

  try {
    // ---- 1. 扩展加载 + 探针注入 ----
    const sw = await pool.findServiceWorker()

    await withPage('pages/slide.html', '?mode=success', async ({ cdp }) => {
      record('扩展 service worker 已加载', Boolean(sw), sw ? 'service-worker.mjs' : '未找到')

      const probeReady = await cdp.evaluate('typeof window.__NIGHTWATCH_PROBE__ !== "undefined"')
      record('MAIN world 探针注入成功', probeReady === true, String(probeReady))

      if (!probeReady) return

      const probe = await cdp.evaluate('JSON.parse(JSON.stringify(window.__NIGHTWATCH_PROBE__.probe()))')
      record(
        '探针发现验证控件',
        Array.isArray(probe?.candidates) && probe.candidates.length > 0,
        `candidates=${probe?.candidates?.length}`,
      )
      record(
        '探针识别出验证文案',
        (probe?.texts || []).some((t) => /拖动滑块|拼图/.test(t)),
        '拖动滑块完成拼图',
      )

      const geo = await cdp.evaluate('JSON.parse(JSON.stringify(window.__NIGHTWATCH_PROBE__.findSliderGeometry()))')
      record('定位到滑块手柄与轨道', geo?.found === true, geo?.found ? `maxDx=${Math.round(geo.maxDx)}` : '未找到')

      // ---- 2. 可信输入拖拽 -> 必须通过 ----
      if (geo?.found) {
        const target = await cdp.evaluate('window.__NW_MOCK__.targetLeft()')
        await cdpDrag(cdp, { x: geo.handle.centerX, y: geo.handle.centerY }, { x: geo.track.x + target + 20, y: geo.handle.centerY })
        await sleep(1_200)

        const events = await readMockEvents(cdp)
        const passed = events.some((e) => e.type === 'slide.result' && e.verdict?.ok)
        const last = events.filter((e) => e.type === 'slide.result').at(-1)
        record('可信输入拖拽通过滑块验证', passed, `偏差 ${Math.round(last?.diff ?? -1)}px / 容差 ${last?.tolerance ?? '?'}px`)

        await sleep(800)
        const cleared = await cdp.evaluate('JSON.parse(JSON.stringify(window.__NIGHTWATCH_PROBE__.isCleared()))')
        record('通过后控件消失（复检依据）', cleared?.cleared === true, JSON.stringify(cleared).slice(0, 80))
      }
    })

    // ---- 3. 拖错必须判失败（防止"永远通过"的假阳性） ----
    await withPage('pages/slide.html', '?mode=success&tolerance=2', async ({ cdp }) => {
      const geo = await cdp.evaluate('JSON.parse(JSON.stringify(window.__NIGHTWATCH_PROBE__.findSliderGeometry()))')
      if (!geo?.found) return record('拖错时正确判失败', false, '找不到滑块')
      await cdpDrag(cdp, { x: geo.handle.centerX, y: geo.handle.centerY }, { x: geo.handle.centerX + 40, y: geo.handle.centerY }, { steps: 10 })
      await sleep(900)
      const events = await readMockEvents(cdp)
      const failed = events.some((e) => e.type === 'slide.result' && e.verdict && e.verdict.ok === false)
      const last = events.filter((e) => e.type === 'slide.result').at(-1)
      record('拖错时正确判失败', failed, `偏差 ${Math.round(last?.diff ?? -1)}px / 容差 ${last?.tolerance ?? '?'}px`)
    })

    // ---- 4. 文字点选：按顺序点 ----
    await withPage('pages/click.html', '?mode=success', async ({ cdp }) => {
      const order = await cdp.evaluate('JSON.parse(JSON.stringify(window.__NW_MOCK__.order))')
      if (!Array.isArray(order)) return record('文字点选按序通过', false, '拿不到顺序')

      for (const ch of order) {
        const box = await cdp.evaluate(`(() => {
          const el = [...document.querySelectorAll('.click-item')].find(b => b.dataset.char === ${JSON.stringify(ch)})
          if (!el) return null
          const r = el.getBoundingClientRect()
          return { x: r.x + r.width / 2, y: r.y + r.height / 2 }
        })()`)
        if (!box) continue
        await cdp.send('Input.dispatchMouseEvent', { type: 'mousePressed', x: Math.round(box.x), y: Math.round(box.y), button: 'left', buttons: 1, clickCount: 1 })
        await cdp.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: Math.round(box.x), y: Math.round(box.y), button: 'left', buttons: 0, clickCount: 1 })
        await sleep(350)
      }
      await sleep(900)
      const events = await readMockEvents(cdp)
      const passed = events.some((e) => e.type === 'click.result' && e.verdict?.ok)
      record('文字点选按序通过', passed, `顺序 ${order.join('')}`)
    })

    // ---- 5. 网格点选 ----
    await withPage('pages/grid.html', '?mode=success', async ({ cdp }) => {
      const targets = await cdp.evaluate('JSON.parse(JSON.stringify(window.__NW_MOCK__.targets))')
      if (!Array.isArray(targets)) return record('网格点选按序通过', false, '拿不到目标')
      for (const emoji of targets) {
        const box = await cdp.evaluate(`(() => {
          const el = [...document.querySelectorAll('.grid-cell')].find(b => b.dataset.emoji === ${JSON.stringify(emoji)})
          if (!el) return null
          const r = el.getBoundingClientRect()
          return { x: r.x + r.width / 2, y: r.y + r.height / 2 }
        })()`)
        if (!box) continue
        await cdp.send('Input.dispatchMouseEvent', { type: 'mousePressed', x: Math.round(box.x), y: Math.round(box.y), button: 'left', buttons: 1, clickCount: 1 })
        await cdp.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: Math.round(box.x), y: Math.round(box.y), button: 'left', buttons: 0, clickCount: 1 })
        await sleep(320)
      }
      await sleep(900)
      const events = await readMockEvents(cdp)
      record('网格点选按序通过', events.some((e) => e.type === 'grid.result' && e.verdict?.ok), targets.join(' '))
    })

    // ---- 6. 文字输入 ----
    await withPage('pages/text.html', '?mode=success', async ({ cdp }) => {
      const answer = await cdp.evaluate('window.__NW_MOCK__.answer')
      if (!answer) return record('文字输入填对并通过', false, '拿不到答案')
      await cdp.evaluate(`(() => {
        const i = document.getElementById('answer')
        i.value = ${JSON.stringify(String(answer))}
        i.dispatchEvent(new Event('input', { bubbles: true }))
        document.getElementById('submit').click()
        return true
      })()`)
      await sleep(900)
      const events = await readMockEvents(cdp)
      record('文字输入填对并通过', events.some((e) => e.type === 'text.result' && e.verdict?.ok), `答案=${answer}`)
    })

    // ---- 7. 失败模式：fail-always 必须一直判失败 ----
    await withPage('pages/slide.html', '?mode=fail-always', async ({ cdp }) => {
      const geo = await cdp.evaluate('JSON.parse(JSON.stringify(window.__NIGHTWATCH_PROBE__.findSliderGeometry()))')
      const target = await cdp.evaluate('window.__NW_MOCK__.targetLeft()')
      if (!geo?.found) return record('fail-always 模式恒判失败', false, '找不到滑块')
      await cdpDrag(cdp, { x: geo.handle.centerX, y: geo.handle.centerY }, { x: geo.track.x + target + 20, y: geo.handle.centerY })
      await sleep(1_100)
      const events = await readMockEvents(cdp)
      const allFailed = events.filter((e) => e.type === 'slide.result' || e.type === 'challenge.failed').every((e) => !e.verdict?.ok)
      record('fail-always 模式恒判失败（用于验证重试上限）', allFailed && events.some((e) => e.type === 'slide.result'), JSON.stringify(events.at(-1) || {}).slice(0, 90))
    })

    // ---- 8. 普通页面不误报 ----
    await withPage('pages/task.html', '', async ({ cdp }) => {
      const probe = await cdp.evaluate('JSON.parse(JSON.stringify(window.__NIGHTWATCH_PROBE__.probe()))')
      record('普通页面未误报为验证', (probe?.candidates?.length || 0) === 0, `candidates=${probe?.candidates?.length}`)
    })

    // ---- 9. 断点续跑：inflight 不自动重放 ----
    await withPage('pages/task.html', '', async ({ cdp }) => {
      await cdp.evaluate(`(() => {
        localStorage.setItem('nightwatch:task-mock', JSON.stringify({
          steps: { 0: { state: 'done' }, 1: { state: 'inflight', attempt: 1 } },
          cursor: 1, state: 'running',
        }))
        return true
      })()`)
      await cdp.evaluate('location.reload()').catch(() => {})
      await sleep(2_200)
      const journal = await cdp.evaluate('(() => { try { return JSON.parse(localStorage.getItem("nightwatch:task-mock")) } catch { return null } })()')
      const s1 = journal?.steps?.[1]?.state
      const s0 = journal?.steps?.[0]?.state
      record('中断步骤标为待确认而非自动重跑', s1 === 'uncertain', `state=${s1}`)
      record('已完成步骤保持 done 不被重放', s0 === 'done', `state=${s0}`)
    })

    // ---- 10. 扩展内置自检 ----
    await withPage('pages/task.html', '', async () => {
      if (!sw) return record('扩展内置自检通过', false, 'service worker 未找到')
      const swCdp = createCdp(sw.webSocketDebuggerUrl)
      try {
        await swCdp.ready
        const raw = await swCdp.evaluate(
          `(async () => { const r = await globalThis.__NIGHTWATCH__.runSelfTest(); return JSON.stringify(r) })()`,
        )
        const parsed = JSON.parse(raw)
        record('扩展内置自检通过', parsed?.ok === true, `${
          (parsed?.results || []).filter((x) => x.ok).length
        }/${(parsed?.results || []).length} 项`)
        if (!parsed?.ok) {
          for (const bad of (parsed?.results || []).filter((x) => !x.ok)) console.log(`     ✘ ${bad.name}: ${bad.detail}`)
        }
      } finally {
        swCdp.close()
      }
    })
  } catch (e) {
    record('端到端流程未抛异常', false, String(e?.message || e).slice(0, 300))
  } finally {
    pool.stop()
    try {
      fs.rmSync(testExt, { recursive: true, force: true })
    } catch {}
  }

  const failed = results.filter((r) => !r.ok)
  console.log(`\n结果：${results.length - failed.length}/${results.length} 通过`)
  if (failed.length) {
    console.log('失败项：')
    for (const f of failed) console.log(`  - ${f.name}: ${f.detail}`)
  }
  process.exit(failed.length ? 1 : 0)
}

main()
