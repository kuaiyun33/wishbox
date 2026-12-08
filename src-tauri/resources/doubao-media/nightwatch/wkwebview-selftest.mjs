#!/usr/bin/env node
/**
 * WKWebView 传输层自测
 *
 * 为什么单独做这一个：豆包工位是 WKWebView，不是 Chrome。扩展那套 16 项 e2e 证明的是
 * Chrome 里的逻辑，但**传输层完全不同**：
 *   - Chrome：chrome.debugger → 原生 CDP，事件 isTrusted=true
 *   - WKWebView：自研 Rust 桥 → 页面内 dispatchEvent，事件 isTrusted=false
 *
 * 所以必须单独验证：在本软件的 WKWebView 里，探针 / 截图 / 合成拖拽 / 复检 到底能不能跑通。
 *
 * 本脚本为了快，**不用视觉模型**（视觉链路已由 nightwatch-guard.mjs 单独验证过），
 * 直接用页面自报的正确答案当作"识别结果"，专门测传输与操作。
 *
 * 用法：
 *   node wkwebview-selftest.mjs --port 9227 --url http://127.0.0.1:14550/pages/slide.html
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { buildDragTrajectory, delayForStep } from './lib/geometry.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const args = process.argv.slice(2)
const getArg = (name, def) => {
  const i = args.indexOf(`--${name}`)
  return i >= 0 && args[i + 1] ? args[i + 1] : def
}
const PORT = Number(getArg('port', '9227'))
const PAGE_URL = getArg('url', 'http://127.0.0.1:14550/pages/slide.html')

const results = []
const check = (name, ok, detail = '') => {
  results.push({ name, ok, detail })
  console.log(`${ok ? '✔' : '✘'} ${name}${detail ? `  —  ${detail}` : ''}`)
}

function connect(port) {
  return (async () => {
    const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()
    const page = list.find((t) => t.type === 'page')
    const ws = new WebSocket(page.webSocketDebuggerUrl)
    await new Promise((res, rej) => {
      ws.onopen = res
      ws.onerror = () => rej(new Error('连接失败'))
    })
    let id = 0
    const pend = new Map()
    ws.onmessage = (ev) => {
      const m = JSON.parse(ev.data)
      if (m.id && pend.has(m.id)) {
        const p = pend.get(m.id)
        pend.delete(m.id)
        m.error ? p.rej(new Error(m.error.message || JSON.stringify(m.error))) : p.res(m.result)
      }
    }
    const send = (method, params = {}, timeoutMs = 30_000) =>
      new Promise((res, rej) => {
        const i = ++id
        pend.set(i, { res, rej })
        ws.send(JSON.stringify({ id: i, method, params }))
        setTimeout(() => {
          if (pend.has(i)) {
            pend.delete(i)
            rej(new Error(`超时 ${method}`))
          }
        }, timeoutMs)
      })
    const ev = async (expr) => {
      const r = await send('Runtime.evaluate', { expression: expr, returnByValue: true, awaitPromise: true })
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text)
      return r.result?.value
    }
    return { send, ev, close: () => ws.close() }
  })()
}

async function main() {
  console.log(`目标: WKWebView CDP ${PORT}`)
  const cdp = await connect(PORT)

  try {
    // ---- 1. 导航到验证页 ----
    try {
      await cdp.send('Page.navigate', { url: PAGE_URL })
    } catch {
      await cdp.ev(`location.href = ${JSON.stringify(PAGE_URL)}`)
    }
    await sleep(2500)
    const info = await cdp.ev('JSON.stringify({url:location.href,title:document.title,len:document.body.innerText.length})')
    const page = JSON.parse(info)
    check('导航到验证页成功', page.url.includes('slide.html'), `${page.url.slice(0, 60)} len=${page.len}`)

    // ---- 2. 探针注入 ----
    const probeSrc = fs.readFileSync(path.join(__dirname, 'injected', 'probe.mjs'), 'utf8')
    await cdp.ev(probeSrc)
    const hasProbe = await cdp.ev('typeof window.__NIGHTWATCH_PROBE__ === "object"')
    check('探针注入 WKWebView 成功', hasProbe === true, String(hasProbe))
    if (!hasProbe) return

    const probeRaw = await cdp.ev('JSON.stringify(window.__NIGHTWATCH_PROBE__.probe())')
    const probe = JSON.parse(probeRaw)
    check(
      '探针在 WKWebView 里能发现验证控件',
      (probe?.candidates?.length || 0) > 0,
      `candidates=${probe?.candidates?.length} viewport=${probe?.viewport?.width}x${probe?.viewport?.height}`,
    )

    // ---- 3. 截图（WKWebView 原生快照） ----
    let shotOk = false
    try {
      const s = await cdp.send('Page.captureScreenshot', { format: 'png' })
      const bytes = Buffer.from(s.data || '', 'base64')
      shotOk = bytes.length > 1000
      fs.writeFileSync(path.join(__dirname, 'wkwebview-selftest-capture.png'), bytes)
      check('Page.captureScreenshot 可用', shotOk, `${(bytes.length / 1024).toFixed(0)}KB 通道=${s.xNightwatchCapture}`)
    } catch (e) {
      check('Page.captureScreenshot 可用', false, String(e.message).slice(0, 100))
    }

    // ---- 4. 合成拖拽（isTrusted=false 的那条路） ----
    const geoRaw = await cdp.ev('JSON.stringify(window.__NIGHTWATCH_PROBE__.findSliderGeometry())')
    const geo = JSON.parse(geoRaw)
    check('定位到滑块手柄与轨道', geo?.found === true, geo?.found ? `maxDx=${Math.round(geo.maxDx)}` : '未找到')

    // 页面自报的正确答案（仅本测试用，替代视觉模型）
    const targetLeft = await cdp.ev('window.__NW_MOCK__.targetLeft()')
    const fromX = geo.handle.centerX
    const fromY = geo.handle.centerY
    const toX = geo.track.x + Number(targetLeft) + 20

    const pts = buildDragTrajectory({ fromX, fromY, toX, toY: fromY, steps: 26 })
    await cdp.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: Math.round(fromX), y: Math.round(fromY), button: 'none' })
    await cdp.send('Input.dispatchMouseEvent', { type: 'mousePressed', x: Math.round(fromX), y: Math.round(fromY), button: 'left', buttons: 1, clickCount: 1 })
    for (const [i, p] of pts.slice(1).entries()) {
      await cdp.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: Math.round(p.x), y: Math.round(p.y), button: 'left', buttons: 1 })
      await sleep(delayForStep(i, pts.length))
    }
    await cdp.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: Math.round(toX), y: Math.round(fromY), button: 'left', buttons: 0, clickCount: 1 })
    await sleep(1200)

    // ---- 5. 结果核对（读页面自己的判定记录） ----
    const evRaw = await cdp.ev('localStorage.getItem("nightwatch:mock:events") || "[]"')
    let events = []
    try {
      events = JSON.parse(evRaw)
    } catch {}
    const slideResults = events.filter((e) => e.type === 'slide.result')
    const last = slideResults.at(-1)
    check(
      '合成拖拽在 WKWebView 里被页面接受',
      Boolean(last?.verdict?.ok),
      last ? `偏差 ${Math.round(last.diff)}px / 容差 ${last.tolerance}px` : '无结果事件',
    )

    // ---- 6. 复检通道 ----
    await sleep(600)
    const clearedRaw = await cdp.ev('JSON.stringify(window.__NIGHTWATCH_PROBE__.isCleared())')
    const cleared = JSON.parse(clearedRaw)
    check('复检通道可读（通过后控件消失）', cleared?.cleared === true, JSON.stringify(cleared).slice(0, 70))
  } finally {
    cdp.close()
  }

  const failed = results.filter((r) => !r.ok)
  console.log(`\n结果：${results.length - failed.length}/${results.length} 通过`)
  if (failed.length) for (const f of failed) console.log(`  - ${f.name}: ${f.detail}`)
  process.exit(failed.length ? 1 : 0)
}

main().catch((e) => {
  console.error('失败:', e.message)
  process.exit(1)
})
