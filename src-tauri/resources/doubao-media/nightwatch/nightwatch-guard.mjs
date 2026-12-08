#!/usr/bin/env node
/**
 * 真机验收：对着运行中的豆包工位跑一遍完整链路。
 *
 * 它测的是真东西，不是模拟：
 *   - 真的连 127.0.0.1:9226 的 CDP 桥
 *   - 真的往豆包页面注入探针
 *   - 真的调 Page.captureScreenshot 抓 WKWebView
 *   - 真的把截图发给视觉模型
 *
 * 用法：
 *   node nightwatch-guard.mjs --port 9226            # 只探测 + 截图 + 识别，不动手
 *   node nightwatch-guard.mjs --port 9226 --act      # 检测到验证时真的去操作
 *   node nightwatch-guard.mjs --port 9226 --watch    # 持续轮询
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { createGuard } from './guard.mjs'
import { describeAi } from './lib/config.mjs'
import { readLiveAiConfig } from './settings.mjs'
import { getEnvFilePath } from '../env_loader.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

function parseArgs(argv) {
  const out = { port: 9226, act: false, watch: false, json: false }
  for (let i = 2; i < argv.length; i += 1) {
    const a = argv[i]
    if (a === '--port') out.port = Number(argv[++i])
    else if (a === '--act') out.act = true
    else if (a === '--watch') out.watch = true
    else if (a === '--json') out.json = true
  }
  return out
}

/** 读配置：优先环境变量，其次本地配置文件，都没有就返回空（AI 未配置）。 */
function loadConfig() {
  // 与软件内集成层一致：readLiveAiConfig 读取数据目录的 .env.local（按 mtime 热重载）
  const liveAi = readLiveAiConfig({ maxTokens: 1800, temperature: 0 })
  const fromEnv = liveAi.baseUrl
    ? {
        ai: liveAi,
        detection: { triggerScore: 3, cooldownMs: 3000, pollIntervalMs: 2000 },
        retry: { maxAttemptsPerChallenge: 3, backoffBaseMs: 1500, backoffFactor: 2.0, backoffMaxMs: 20_000 },
        action: { settleAfterReleaseMs: 1200, maxTrajectorySteps: 32, preferTrustedInput: true },
        verify: { passWindowMs: 8000, passStableTicks: 3 },
      }
    : null
  if (fromEnv) return { config: fromEnv, source: getEnvFilePath() }

  const cfgPath = path.join(__dirname, 'nightwatch.config.json')
  if (fs.existsSync(cfgPath)) {
    try {
      return { config: JSON.parse(fs.readFileSync(cfgPath, 'utf8')), source: cfgPath }
    } catch (e) {
      return { config: {}, source: `配置解析失败: ${e.message}` }
    }
  }
  return { config: {}, source: 'none' }
}

/** 极简 CDP 客户端，兼容内置换 WKWebView 桥。 */
async function connect(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()
  const page = list.find((t) => t.type === 'page')
  if (!page) throw new Error(`端口 ${port} 上没有页面`)

  const ws = new WebSocket(page.webSocketDebuggerUrl)
  await new Promise((res, rej) => {
    ws.onopen = res
    ws.onerror = () => rej(new Error('CDP WebSocket 连接失败'))
  })

  let id = 0
  const pending = new Map()
  ws.onmessage = (ev) => {
    let m
    try {
      m = JSON.parse(ev.data)
    } catch {
      return
    }
    if (m.id && pending.has(m.id)) {
      const { resolve, reject } = pending.get(m.id)
      pending.delete(m.id)
      m.error ? reject(new Error(m.error.message || JSON.stringify(m.error))) : resolve(m.result)
    }
  }

  const send = (method, params = {}, timeoutMs = 30_000) =>
    new Promise((resolve, reject) => {
      const i = ++id
      pending.set(i, { resolve, reject })
      ws.send(JSON.stringify({ id: i, method, params }))
      setTimeout(() => {
        if (pending.has(i)) {
          pending.delete(i)
          reject(new Error(`CDP 超时：${method}`))
        }
      }, timeoutMs)
    })

  const session = {
    url: page.url,
    title: page.title,
    send,
    evaluate: async (expression) => {
      const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
      if (r.exceptionDetails) {
        throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text)
      }
      return r.result?.value
    },
    close: () => {
      try {
        ws.close()
      } catch {}
    },
  }
  return session
}

async function main() {
  const args = parseArgs(process.argv)
  const { config, source } = loadConfig()
  const probeSource = fs.readFileSync(path.join(__dirname, 'injected', 'probe.mjs'), 'utf8')

  console.log(`目标端口: ${args.port}`)
  console.log(`AI 配置:  ${JSON.stringify(describeAi(config))}  (来源 ${source})`)

  const session = await connect(args.port)
  console.log(`已连接:   ${session.title}  ←  ${session.url}\n`)

  const logger = {
    info: (e, m, d) => console.log(`  [info] ${e} ${m}`, d ? JSON.stringify(d) : ''),
    warn: (e, m, d) => console.log(`  [warn] ${e} ${m}`, d ? JSON.stringify(d) : ''),
    error: (e, m, d) => console.log(`  [err ] ${e} ${m}`, d ? JSON.stringify(d) : ''),
    debug: () => {},
  }

  const guard = createGuard({
    session,
    getConfig: () => config,
    probeSource,
    logger,
  })

  try {
    // ---- 1. 探针注入 ----
    const ok = await guard.ensureProbe()
    console.log(`✔ 探针注入: ${ok}`)
    if (!ok) process.exit(2)

    // ---- 2. 当前状态 ----
    const probe = await guard.readProbe()
    console.log(`✔ 页面快照: viewport=${probe?.viewport?.width}x${probe?.viewport?.height} ` +
      `candidates=${probe?.candidates?.length} vendor=${probe?.vendor || '-'}`)

    const verdict = guard.judge(probe)
    console.log(`✔ 判定: triggered=${verdict.triggered} score=${verdict.score} reasons=${JSON.stringify(verdict.reasons)}`)

    // ---- 3. 截图 ----
    let shotPath = null
    try {
      const b64 = await guard.capture()
      shotPath = path.join(__dirname, 'last-capture.png')
      fs.writeFileSync(shotPath, Buffer.from(b64, 'base64'))
      const kb = (b64.length * 0.75 / 1024).toFixed(0)
      console.log(`✔ 截图: ${kb}KB → ${shotPath}`)
    } catch (e) {
      console.log(`✘ 截图失败: ${String(e.message).slice(0, 160)}`)
      console.log(`   → 说明桥接还没实现 Page.captureScreenshot，或 App 未重新构建`)
    }

    // ---- 4. 视觉识别（只有截图成功才做） ----
    if (shotPath && config?.ai?.model) {
      const b64 = fs.readFileSync(shotPath).toString('base64')
      const { createVisionClient } = await import('./lib/vision.mjs')
      const vision = createVisionClient({ getConfig: () => config, logger })
      const r = await vision.recognize({
        imageDataUrl: `data:image/png;base64,${b64}`,
        viewport: probe?.viewport || null,
      })
      console.log(`✔ 识别: type=${r.type} ok=${r.ok} conf=${r.confidence}`)
      console.log(`   target=${JSON.stringify(r.target)} release=${JSON.stringify(r.releaseTarget)}`)
      console.log(`   answer=${JSON.stringify(r.answer)} reason=${r.reason}`)
    }

    // ---- 5. 动手（只在显式 --act 且真的检测到验证时） ----
    if (args.act) {
      if (!verdict.triggered) {
        console.log('\n未检测到验证，--act 不触发（避免误操作普通页面）')
      } else {
        console.log('\n开始处理验证…')
        const result = await guard.handleOnce()
        console.log('结果:', JSON.stringify(result))
      }
    }

    if (args.watch) {
      console.log('\n进入轮询（Ctrl-C 退出）…')
      for (;;) {
        await sleep(config?.detection?.pollIntervalMs ?? 3000)
        const r = await guard.handleOnce()
        if (r.status !== 'not_detected' && r.status !== 'cooldown') {
          console.log(`  ${new Date().toLocaleTimeString()}  ${JSON.stringify(r)}`)
        }
      }
    }
  } finally {
    session.close()
  }
}

main().catch((e) => {
  console.error('失败:', e.message)
  process.exit(1)
})
