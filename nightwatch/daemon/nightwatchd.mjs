#!/usr/bin/env node
/**
 * Nightwatch 守护脚本。
 *
 * 为什么需要它：MV3 扩展不能写任意文件、不能可靠地在后台弹系统通知、
 * 也不能在自己被浏览器回收时留下证据。这些活交给本机 Node 脚本。
 *
 * 提供的能力：
 *   - 本地 HTTP 通道（127.0.0.1，随机 token）：截图落盘、追加 NDJSON 日志、系统通知、状态上报
 *   - 看门狗：扩展超过阈值没有心跳就报警（扩展被回收、卡死、页面被关）
 *   - 失败截图与日志的目录管理（按天分目录，自动清理旧文件）
 *
 * 安全：
 *   - 只监听 127.0.0.1，绝不 0.0.0.0
 *   - 所有写操作都经 token 校验
 *   - 路径做规范化，禁止越出数据目录（防 ../ 穿越）
 */

import fs from 'node:fs'
import http from 'node:http'
import os from 'node:os'
import path from 'node:path'
import crypto from 'node:crypto'
import { execFile } from 'node:child_process'

const DEFAULT_PORT = 1456
const DATA_DIR = path.resolve(
  process.env.NIGHTWATCH_DATA_DIR ||
    path.join(os.homedir(), 'Library', 'Application Support', 'nightwatch'),
)

// ---------------- 工具 ----------------

const log = (...args) => console.log(`[${new Date().toISOString()}]`, ...args)
const warn = (...args) => console.warn(`[${new Date().toISOString()}]`, ...args)

function ensureDir(dir) {
  fs.mkdirSync(dir, { recursive: true })
  return dir
}

/** 把外部传入的相对路径安全地拼进数据目录，拒绝穿越。 */
function safeJoin(rootDir, ...parts) {
  const target = path.resolve(rootDir, ...parts.map((p) => String(p ?? '').replace(/[/\\]+/g, '_')))
  const root = path.resolve(rootDir)
  if (target !== root && !target.startsWith(root + path.sep)) {
    throw new Error('路径越界')
  }
  return target
}

const dateKey = (d = new Date()) => {
  const p = (n) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`
}

/** 只保留最近 N 天的留档目录 */
function pruneOldDays(baseDir, keepDays = 14) {
  try {
    const entries = fs.readdirSync(baseDir, { withFileTypes: true }).filter((e) => e.isDirectory())
    const cutoff = Date.now() - keepDays * 86_400_000
    for (const e of entries) {
      if (!/^\d{4}-\d{2}-\d{2}$/.test(e.name)) continue
      const dir = path.join(baseDir, e.name)
      const stat = fs.statSync(dir)
      if (stat.mtimeMs < cutoff) {
        fs.rmSync(dir, { recursive: true, force: true })
        log(`清理过期留档：${e.name}`)
      }
    }
  } catch {}
}

/** macOS 系统通知（osascript）。失败不影响主流程。 */
function notifyMac(title, message, { sound = true } = {}) {
  if (process.platform !== 'darwin') return Promise.resolve({ ok: false, error: '仅支持 macOS 通知' })
  const safe = (s) => String(s ?? '').replace(/["\\]/g, ' ').slice(0, 240)
  const soundClause = sound ? ' sound name "Ping"' : ''
  const script = `display notification "${safe(message)}" with title "${safe(title)}"${soundClause}`
  return new Promise((resolve) => {
    execFile('osascript', ['-e', script], { timeout: 5_000 }, (err) => {
      if (err) {
        warn(`系统通知失败：${err.message}`)
        resolve({ ok: false, error: err.message })
      } else {
        log(`已发送通知：${title} / ${message}`)
        resolve({ ok: true })
      }
    })
  })
}

/** 读 JSON 请求体，带体积上限。 */
function readBody(req, limitBytes = 32 * 1024 * 1024) {
  return new Promise((resolve, reject) => {
    const chunks = []
    let size = 0
    req.on('data', (chunk) => {
      size += chunk.length
      if (size > limitBytes) {
        reject(new Error(`请求体过大（>${limitBytes} 字节）`))
        req.destroy()
        return
      }
      chunks.push(chunk)
    })
    req.on('end', () => {
      if (!chunks.length) return resolve({})
      try {
        resolve(JSON.parse(Buffer.concat(chunks).toString('utf8')))
      } catch (e) {
        reject(new Error(`JSON 解析失败：${e.message}`))
      }
    })
    req.on('error', reject)
  })
}

function reply(res, status, obj) {
  const body = JSON.stringify(obj)
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    'Cache-Control': 'no-store',
  })
  res.end(body)
}

// ---------------- 状态 ----------------

const state = {
  token: crypto.randomBytes(24).toString('hex'),
  startedAt: Date.now(),
  lastHeartbeatAt: 0,
  lastHeartbeat: null,
  extensionState: null,
  notifiedStall: false,
  watchdogTimer: null,
  counts: { screenshots: 0, logs: 0, notifications: 0 },
}

// ---------------- 路由 ----------------

const routes = {
  'GET /ping': (req, res) => {
    reply(res, 200, {
      ok: true,
      app: 'nightwatch-daemon',
      version: '0.1.0',
      token: state.token,
      pid: process.pid,
      startedAt: state.startedAt,
      dataDir: DATA_DIR,
      platform: process.platform,
    })
  },
  'GET /health': (req, res) => {
    reply(res, 200, {
      ok: true,
      uptimeMs: Date.now() - state.startedAt,
      lastHeartbeatAt: state.lastHeartbeatAt,
      extensionState: state.extensionState,
      counts: state.counts,
    })
  },
  'POST /heartbeat': async (req, res) => {
    const body = await readBody(req)
    state.lastHeartbeatAt = Date.now()
    state.lastHeartbeat = body
    if (state.notifiedStall) {
      state.notifiedStall = false
      log('扩展心跳恢复')
    }
    reply(res, 200, { ok: true, at: state.lastHeartbeatAt })
  },
  'POST /state': async (req, res) => {
    const body = await readBody(req)
    state.extensionState = body.state || null
    reply(res, 200, { ok: true })
  },
  'POST /screenshot': async (req, res) => {
    const body = await readBody(req)
    const { dataBase64, taskId = 'default', step = 'step', label = 'capture', ext = 'png' } = body
    if (!dataBase64 || typeof dataBase64 !== 'string') {
      return reply(res, 400, { ok: false, error: '缺少 dataBase64' })
    }
    const buf = Buffer.from(dataBase64, 'base64')
    if (!buf.length) return reply(res, 400, { ok: false, error: '截图内容为空' })

    const dir = ensureDir(path.join(DATA_DIR, 'screenshots', dateKey()))
    const stamp = new Date().toISOString().replace(/[:.]/g, '-')
    const name = safeJoin(dir, `${stamp}_${String(taskId)}_${String(step)}_${String(label)}.${ext === 'jpeg' ? 'jpg' : 'png'}`)
    fs.writeFileSync(name, buf)
    state.counts.screenshots += 1
    log(`截图已保存：${name}（${buf.length} 字节）`)
    reply(res, 200, { ok: true, path: name, bytes: buf.length })
  },
  'POST /log': async (req, res) => {
    const body = await readBody(req)
    const entries = Array.isArray(body.entries) ? body.entries : [body.entries]
    const dir = ensureDir(path.join(DATA_DIR, 'logs'))
    const file = path.join(dir, `${dateKey()}.ndjson`)
    const lines = entries
      .filter(Boolean)
      .map((e) => JSON.stringify(e))
      .join('\n')
    if (lines) {
      fs.appendFileSync(file, `${lines}\n`, 'utf8')
      state.counts.logs += entries.length
    }
    reply(res, 200, { ok: true, path: file, appended: entries.length })
  },
  'POST /notify': async (req, res) => {
    const body = await readBody(req)
    const { title = 'Nightwatch', message = '', sound = true } = body
    const r = await notifyMac(title, message, { sound })
    if (r.ok) state.counts.notifications += 1
    reply(res, r.ok ? 200 : 500, r)
  },
}

// ---------------- 服务器 ----------------

function startServer(port = DEFAULT_PORT) {
  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, `http://127.0.0.1:${port}`)
    const key = `${req.method} ${url.pathname}`

    // 只允许本机访问（双保险：绑定地址 + 检查来源）
    const remote = req.socket.remoteAddress || ''
    if (!/^(127\.0\.0\.1|::1|::ffff:127\.0\.0\.1)$/.test(remote)) {
      return reply(res, 403, { ok: false, error: '只允许本机访问' })
    }

    const handler = routes[key]
    if (!handler) return reply(res, 404, { ok: false, error: `未知路由 ${key}` })

    // /ping 不校验 token（扩展要拿 token 才能继续）
    if (url.pathname !== '/ping') {
      const token = req.headers['x-nightwatch-token']
      if (token !== state.token) return reply(res, 401, { ok: false, error: 'token 无效' })
    }

    try {
      await handler(req, res)
    } catch (e) {
      warn(`处理 ${key} 失败：${e.message}`)
      if (!res.headersSent) reply(res, 400, { ok: false, error: e.message })
    }
  })

  server.on('error', (e) => {
    if (e.code === 'EADDRINUSE') {
      warn(`端口 ${port} 已被占用，说明守护脚本可能已在运行。`)
      process.exit(2)
    }
    warn(`服务器错误：${e.message}`)
    process.exit(1)
  })

  server.listen(port, '127.0.0.1', () => {
    log('----------------------------------------------')
    log('Nightwatch 守护脚本已启动')
    log(`地址：http://127.0.0.1:${port}`)
    log(`token：${state.token.slice(0, 8)}…（完整值写在 data/token.txt）`)
    log(`数据目录：${DATA_DIR}`)
    log('----------------------------------------------')
    ensureDir(DATA_DIR)
    fs.writeFileSync(path.join(DATA_DIR, 'token.txt'), state.token, { mode: 0o600 })
    // 顺手清理旧留档
    pruneOldDays(path.join(DATA_DIR, 'screenshots'), 14)
  })

  return server
}

/** 看门狗：扩展启动过心跳后，超过 gapMs 没动静就报警（每次停机只报一次）。 */
function startWatchdog({ gapMs = 180_000 } = {}) {
  state.watchdogTimer = setInterval(async () => {
    if (!state.lastHeartbeatAt) return
    const silent = Date.now() - state.lastHeartbeatAt
    if (silent > gapMs && !state.notifiedStall) {
      state.notifiedStall = true
      warn(`扩展已 ${Math.round(silent / 1000)} 秒没有心跳`)
      await notifyMac('Nightwatch：扩展失去响应', `已 ${Math.round(silent / 1000)} 秒没有心跳，请检查浏览器与标签页。`, {
        sound: true,
      })
    }
  }, 30_000)
  state.watchdogTimer.unref?.()
}

// ---------------- 入口 ----------------

const portArg = Number(process.argv.find((a) => a.startsWith('--port='))?.split('=')[1] || process.env.NIGHTWATCH_PORT || DEFAULT_PORT)
const server = startServer(portArg)
startWatchdog({ gapMs: Number(process.env.NIGHTWATCH_STALL_MS || 180_000) })

const shutdown = () => {
  log('正在关闭守护脚本…')
  clearInterval(state.watchdogTimer)
  server.close(() => process.exit(0))
  setTimeout(() => process.exit(0), 2_000).unref?.()
}
process.on('SIGINT', shutdown)
process.on('SIGTERM', shutdown)

export { startServer, startWatchdog, state, DATA_DIR }
