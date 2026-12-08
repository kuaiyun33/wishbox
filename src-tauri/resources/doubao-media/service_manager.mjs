#!/usr/bin/env node
/**
 * 随心百宝 · 豆包媒体网关跨平台/macOS 原生服务编排器
 *
 * 替代原 Windows 专属的 media_service.ps1 与 launch_silent_doubao.ps1，
 * 供 MCP Server (`doubao_service_control`)、LaunchAgent 开机自启与命令行直接调用：
 *   node service_manager.mjs status|start-all|stop-all|start-doubao|stop-doubao|restart-doubao|login-worker|show-worker|start-gateway|stop-gateway|restart-gateway|isolation-check
 */
import fs from 'node:fs'
import net from 'node:net'
import path from 'node:path'
import { spawn, execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { getDataDir, getEnv, getProfileDir, resolveBrowserExe, resolveWishboxAppPath } from './env_loader.mjs'
import { isCdpAlive, waitForCdp, launchDoubao } from './lib/bridge.mjs'
import { getDoubaoStatus, getAllDoubaoStatuses } from './doubao_media.mjs'
import {
  DEFAULT_ACCOUNT_ID,
  loadAccountPool,
  getAccountById,
  getDefaultAccount,
  getAccountProfileDir,
  getAccountWorkerModeFile,
} from './doubao_account_pool.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

function getPorts() {
  return {
    cdpPort: Number(getEnv('DOUBAO_CDP_PORT', '9226')) || 9226,
    gatewayPort: Number(getEnv('MEDIA_API_PORT', '27613')) || 27613,
  }
}

/** 格式化本地时间为 `YYYY-MM-DD HH:MM:SS`（与 Rust `chrono::Local` 写入的 `media_boot.log` 保持同一时区格式）。 */
export function formatLocalTimestamp(date = new Date()) {
  const d = date instanceof Date ? date : new Date(date)
  const pad = (n) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

function appendBootLog(message) {
  try {
    const dir = getDataDir()
    fs.mkdirSync(dir, { recursive: true })
    const ts = formatLocalTimestamp()
    const cleaned = String(message || '').replace(/。+$/, '')
    fs.appendFileSync(path.join(dir, 'media_boot.log'), `[${ts}] ${cleaned}\n`, 'utf8')
  } catch {
    // 忽略日志写失败
  }
}

function isPortInUse(port, host = '127.0.0.1') {
  return new Promise((resolve) => {
    const srv = net.createServer()
    srv.unref()
    srv.once('error', (err) => {
      resolve(err?.code === 'EADDRINUSE' || err?.code === 'EACCES')
    })
    srv.once('listening', () => {
      srv.close(() => resolve(false))
    })
    srv.listen(port, host)
  })
}

function writeWorkerMode(mode, accountId = DEFAULT_ACCOUNT_ID) {
  try {
    const f = getAccountWorkerModeFile(accountId)
    fs.mkdirSync(path.dirname(f), { recursive: true })
    fs.writeFileSync(f, String(mode), 'utf8')
  } catch {}
}

export function readWorkerMode(accountId = DEFAULT_ACCOUNT_ID) {
  try {
    const f = getAccountWorkerModeFile(accountId)
    if (!fs.existsSync(f)) return 'headless'
    return fs.readFileSync(f, 'utf8').trim() || 'headless'
  } catch {
    return 'headless'
  }
}

/** 扫描进程列表，识别隔离工位进程树与个人豆包进程数（零干扰用户日常 Chrome / Doubao）。 */
export function inspectProcesses(cdpPort = getPorts().cdpPort, profileDir = getProfileDir()) {
  const workerPids = new Set()
  const rootPids = new Set()
  const allRows = []
  let personalDoubaoCount = 0

  if (process.platform === 'darwin' || process.platform === 'linux') {
    try {
      const out = execFileSync('ps', ['-ax', '-o', 'pid=,ppid=,command='], { encoding: 'utf8', timeout: 5000 })
      for (const line of out.split(/\r?\n/)) {
        const m = line.trim().match(/^(\d+)\s+(\d+)\s+(.*)$/)
        if (!m) continue
        const pid = Number(m[1])
        const ppid = Number(m[2])
        const cmd = m[3] || ''
        allRows.push({ pid, ppid, cmd })
        if (cmd.includes(profileDir) || cmd.includes(`--remote-debugging-port=${cdpPort}`)) {
          workerPids.add(pid)
          if (!cmd.includes('--type=')) rootPids.add(pid)
        }
      }
      // 递归纳入所有子进程
      let changed = true
      while (changed) {
        changed = false
        for (const r of allRows) {
          if (workerPids.has(r.ppid) && !workerPids.has(r.pid)) {
            workerPids.add(r.pid)
            changed = true
          }
        }
      }
      for (const r of allRows) {
        if (!workerPids.has(r.pid) && /\/Doubao\.app\//i.test(r.cmd)) {
          personalDoubaoCount++
        }
      }
    } catch {
      // 忽略 ps 失败
    }
  }

  return {
    workerPids: [...workerPids],
    rootPids: [...rootPids],
    workerCount: workerPids.size,
    personalDoubaoCount,
    profileDir,
  }
}

const AUTH_COOKIE_NAMES = new Set([
  'sessionid',
  'sessionid_ss',
  'sid_tt',
  'sid_guard',
  'uid_tt',
  'uid_tt_ss',
  'passport_auth_status',
  'passport_auth_status_ss',
  'sso_uid_tt',
  'sso_uid_tt_ss',
])

async function sendBrowserCdp(cdpPort, method, params = {}, timeoutMs = 2500) {
  try {
    const ac = new AbortController()
    const t = setTimeout(() => ac.abort(), 1500)
    const ver = await fetch(`http://127.0.0.1:${cdpPort}/json/version`, { signal: ac.signal }).then((r) => r.json())
    clearTimeout(t)
    if (!ver?.webSocketDebuggerUrl) return null
    const ws = new WebSocket(ver.webSocketDebuggerUrl)
    return await new Promise((resolve) => {
      const timer = setTimeout(() => { try { ws.close() } catch {} ; resolve(null) }, timeoutMs)
      ws.addEventListener('open', () => {
        ws.send(JSON.stringify({ id: 1, method, params }))
      })
      ws.addEventListener('message', (ev) => {
        try {
          const msg = JSON.parse(String(ev.data))
          if (msg.id === 1) {
            clearTimeout(timer)
            try { ws.close() } catch {}
            resolve(msg.result ?? null)
          }
        } catch {}
      })
      ws.addEventListener('close', () => { clearTimeout(timer); resolve(null) })
      ws.addEventListener('error', () => { clearTimeout(timer); resolve(null) })
    })
  } catch {
    return null
  }
}

async function countDoubaoAuthCookies(cdpPort) {
  const res = await sendBrowserCdp(cdpPort, 'Storage.getCookies')
  const list = Array.isArray(res?.cookies) ? res.cookies : []
  return list.filter((c) => {
    const d = String(c?.domain || '').toLowerCase()
    return (
      Boolean(c?.value) &&
      (d.endsWith('doubao.com') || d.endsWith('bytedance.com')) &&
      AUTH_COOKIE_NAMES.has(String(c?.name || ''))
    )
  }).length
}

async function fetchCdpVersion(cdpPort, timeoutMs = 1500) {
  try {
    const ac = new AbortController()
    const t = setTimeout(() => ac.abort(), timeoutMs)
    const resp = await fetch(`http://127.0.0.1:${cdpPort}/json/version`, { signal: ac.signal })
    clearTimeout(t)
    if (!resp.ok) return null
    return await resp.json()
  } catch {
    return null
  }
}

async function controlEmbeddedBridge(cdpPort, action) {
  try {
    const ac = new AbortController()
    const t = setTimeout(() => ac.abort(), 3000)
    const resp = await fetch(`http://127.0.0.1:${cdpPort}/wishbox/control?action=${encodeURIComponent(action)}`, {
      signal: ac.signal,
    })
    clearTimeout(t)
    return resp.ok
  } catch {
    return false
  }
}

/** 优雅停止指定隔离工位进程树（内置 WKWebView 走 CDP Browser.close，绝不碰用户日常浏览器或个人豆包）。 */
export async function stopWorker(cdpPort = getPorts().cdpPort, { accountId = DEFAULT_ACCOUNT_ID, profileDir = getProfileDir(), label = '' } = {}) {
  const ver = await fetchCdpVersion(cdpPort)
  const embedded = Boolean(ver?.wishboxEmbedded)
  let stoppedCount = 0

  if (embedded) {
    await sendBrowserCdp(cdpPort, 'Browser.close', {}, 1800)
    const end = Date.now() + 4000
    while (Date.now() < end) {
      await sleep(150)
      if (!(await isCdpAlive(cdpPort, 800))) break
    }
    stoppedCount += 1
  }

  const { workerPids } = inspectProcesses(cdpPort, profileDir)
  stoppedCount += workerPids.length
  if (workerPids.length > 0) {
    // 1. 优先发 CDP Browser.close 触发 Chrome Network Service 有序 flush Cookie
    await sendBrowserCdp(cdpPort, 'Browser.close', {}, 1800)
    const gracefulEnd = Date.now() + 6000
    while (Date.now() < gracefulEnd) {
      await sleep(150)
      if (inspectProcesses(cdpPort, profileDir).workerPids.length === 0) break
    }
    // 2. 仍有残留时仅向主浏览器进程发 SIGTERM
    const rem = inspectProcesses(cdpPort, profileDir)
    if (rem.workerPids.length > 0) {
      const targets = rem.rootPids.length > 0 ? rem.rootPids : rem.workerPids
      for (const pid of targets) {
        try { process.kill(pid, 'SIGTERM') } catch {}
      }
      const termEnd = Date.now() + 3000
      while (Date.now() < termEnd) {
        await sleep(150)
        if (inspectProcesses(cdpPort, profileDir).workerPids.length === 0) break
      }
    }
    // 3. 彻底僵死才 SIGKILL 兜底
    for (const pid of inspectProcesses(cdpPort, profileDir).workerPids) {
      try { process.kill(pid, 'SIGKILL') } catch {}
    }
  }
  writeWorkerMode('stopped', accountId)
  const who = label ? `「${label}」(CDP ${cdpPort})` : `(CDP ${cdpPort})`
  appendBootLog(`已优雅停止隔离豆包工位 ${who}（清理 ${stoppedCount} 个隔离实例，Cookie 已落盘）`)
  return { ok: true, accountId, cdpPort, stoppedCount }
}

/** 以纯后台静默模式（或前台可见模式）启动隔离工位。macOS 默认复用随心百宝内置 WKWebView，严禁静默拉起系统 Chrome。 */
export async function startWorker({ visible = false, cdpPort = getPorts().cdpPort, accountId = DEFAULT_ACCOUNT_ID, profileDir = getProfileDir(), label = '' } = {}) {
  const desiredMode = visible ? 'visible' : 'headless'
  const liveVer = await fetchCdpVersion(cdpPort)
  if (liveVer) {
    if (liveVer.wishboxEmbedded) {
      // 内置 WKWebView 支持零重启显隐切换
      await controlEmbeddedBridge(cdpPort, visible ? 'show' : 'hide')
      writeWorkerMode(desiredMode, accountId)
      return {
        ok: true,
        alreadyRunning: true,
        embedded: true,
        mode: desiredMode,
        accountId,
        cdpPort,
        browserExe: 'embedded',
      }
    }
    const curMode = readWorkerMode(accountId)
    if (curMode === desiredMode) {
      return { ok: true, alreadyRunning: true, mode: curMode, accountId, cdpPort, browserExe: resolveBrowserExe() }
    }
    await stopWorker(cdpPort, { accountId, profileDir, label })
  }

  const browserExe = resolveBrowserExe()
  if (!browserExe) {
    if (process.platform === 'darwin') {
      const appPath = resolveWishboxAppPath()
      if (appPath) {
        try {
          const child = spawn('/usr/bin/open', ['-g', '-a', appPath], {
            detached: true,
            stdio: 'ignore',
          })
          child.unref()
        } catch {}
        const ready = await waitForCdp(cdpPort, 20000)
        if (ready) {
          const afterVer = await fetchCdpVersion(cdpPort)
          if (afterVer?.wishboxEmbedded && visible) {
            await controlEmbeddedBridge(cdpPort, 'show')
          }
          writeWorkerMode(desiredMode, accountId)
          appendBootLog(`已通过随心百宝内置 WKWebView 就绪隔离豆包工位（账号：${label || accountId}，模式：${desiredMode}，端口：${cdpPort}）`)
          return { ok: true, embedded: true, launchedWishboxApp: true, mode: desiredMode, accountId, cdpPort, browserExe: 'embedded' }
        }
      }
      throw new Error(
        `随心百宝内置浏览器工位未启动（${label || accountId} · 127.0.0.1:${cdpPort} 无响应）。为避免占用日常 Chrome 程序坞图标，已禁止自动拉起系统 Chrome；请先打开「随心百宝 → 豆包媒体」点击一键启动，或在配置中手动指定外部浏览器。`
      )
    }
    throw new Error('未检测到可用浏览器，请在配置中指定路径。')
  }

  if (!fs.existsSync(browserExe)) {
    throw new Error(`指定的外部浏览器路径不存在：${browserExe}`)
  }

  writeWorkerMode(desiredMode, accountId)
  launchDoubao({ exe: browserExe, port: cdpPort, visible, profileDir })
  const ready = await waitForCdp(cdpPort, 30000)
  if (!ready) {
    throw new Error(`启动隔离豆包工位失败（${label || accountId}）：30 秒内端口 ${cdpPort} 无 CDP 响应。`)
  }
  appendBootLog(`已启动隔离豆包工位（账号：${label || accountId}，模式：${desiredMode}，端口：${cdpPort}）`)
  return { ok: true, mode: desiredMode, accountId, cdpPort, browserExe }
}

/** 启动前台登录窗，等待登录完成后自动切回静默模式（内置 WKWebView 零重启直接隐藏）。 */
export async function loginWorker({ cdpPort = getPorts().cdpPort, accountId = DEFAULT_ACCOUNT_ID, profileDir = getProfileDir(), label = '', waitTimeoutMs = 180000 } = {}) {
  const preVer = await fetchCdpVersion(cdpPort)
  const started = preVer?.wishboxEmbedded
    ? await startWorker({ visible: true, cdpPort, accountId, profileDir, label })
    : (await stopWorker(cdpPort, { accountId, profileDir, label }), await startWorker({ visible: true, cdpPort, accountId, profileDir, label }))
  const isEmbedded = Boolean(started?.embedded)
  const deadline = Date.now() + waitTimeoutMs
  let loggedIn = false
  let domStreak = 0
  let cookieStreak = 0
  while (Date.now() < deadline) {
    await sleep(1500)
    const ver = await fetchCdpVersion(cdpPort)
    if (!ver) break
    if (isEmbedded && ver.visible === false) break
    const st = await getDoubaoStatus({ id: accountId, label, cdpPort, profileDirName: profileDir }).catch(() => null)
    if (st?.loggedIn === true) {
      domStreak++
      const authCnt = await countDoubaoAuthCookies(cdpPort)
      cookieStreak = authCnt > 0 ? cookieStreak + 1 : 0
      if (cookieStreak >= 2 || domStreak >= 5) {
        loggedIn = true
        break
      }
    } else {
      domStreak = 0
      cookieStreak = 0
    }
  }
  if (isEmbedded) {
    if (loggedIn) await sleep(1500)
    await controlEmbeddedBridge(cdpPort, 'hide')
    writeWorkerMode('headless', accountId)
    return { ok: true, embedded: true, loggedIn, mode: 'headless', accountId, cdpPort }
  }
  if (loggedIn) await sleep(2500)
  await stopWorker(cdpPort, { accountId, profileDir, label })
  await startWorker({ visible: false, cdpPort, accountId, profileDir, label })
  return { ok: true, loggedIn, mode: 'headless', accountId, cdpPort }
}

export async function isGatewayAlive(port = getPorts().gatewayPort, timeoutMs = 3000) {
  try {
    const ac = new AbortController()
    const t = setTimeout(() => ac.abort(), timeoutMs)
    const resp = await fetch(`http://127.0.0.1:${port}/v1/health?fast=1`, { signal: ac.signal })
    clearTimeout(t)
    if (!resp.ok) return null
    return await resp.json()
  } catch {
    return null
  }
}

function findGatewayPids() {
  const pids = []
  if (process.platform === 'darwin' || process.platform === 'linux') {
    try {
      const out = execFileSync('ps', ['-ax', '-o', 'pid=,stat=,command='], { encoding: 'utf8', timeout: 5000 })
      for (const line of out.split(/\r?\n/)) {
        const m = line.trim().match(/^(\d+)\s+(\S+)\s+(.*)$/)
        if (!m) continue
        const pid = Number(m[1])
        const stat = m[2] || ''
        const cmd = m[3] || ''
        if (stat.startsWith('Z')) continue
        if (pid !== process.pid && cmd.includes('media_api_server.mjs')) {
          pids.push(pid)
        }
      }
    } catch {}
  }
  return pids
}

export async function stopGateway() {
  const pids = findGatewayPids()
  for (const pid of pids) {
    try { process.kill(pid, 'SIGTERM') } catch {}
  }
  if (pids.length) {
    await sleep(600)
    for (const pid of findGatewayPids()) {
      try { process.kill(pid, 'SIGKILL') } catch {}
    }
  }
  appendBootLog(`已停止本地媒体网关（清理 ${pids.length} 个进程）`)
  return { ok: true, stoppedCount: pids.length }
}

export async function startGateway(gatewayPort = getPorts().gatewayPort, { waitExistingMs = 6000, waitAppBootMs = 0 } = {}) {
  const alive = await isGatewayAlive(gatewayPort)
  if (alive) return { ok: true, alreadyRunning: true, port: gatewayPort, health: alive }

  // 若刚通过 `open -g -a` 拉起随心百宝.app，短暂等待 App init() 自行启动网关并优先复用，避免双边竞态
  if (waitAppBootMs > 0) {
    const appDeadline = Date.now() + waitAppBootMs
    while (Date.now() < appDeadline) {
      await sleep(350)
      const health = await isGatewayAlive(gatewayPort)
      if (health) {
        return { ok: true, alreadyRunning: true, port: gatewayPort, health }
      }
    }
  }

  // spawn 前先检查是否已有运行中网关进程或端口已被占用，优先等待探活复用，绝不盲目重复拉起
  const existingPids = findGatewayPids()
  const portBusy = await isPortInUse(gatewayPort)
  if (existingPids.length > 0 || portBusy) {
    const waitDeadline = Date.now() + waitExistingMs
    while (Date.now() < waitDeadline) {
      const health = await isGatewayAlive(gatewayPort)
      if (health) {
        return { ok: true, alreadyRunning: true, port: gatewayPort, health }
      }
      await sleep(300)
    }
    const stillPids = findGatewayPids()
    const stillBusy = await isPortInUse(gatewayPort)
    if (stillPids.length > 0) {
      throw new Error(`检测到本地媒体网关进程已在运行（PID: ${stillPids.join(', ')}），但端口 ${gatewayPort} 在 ${Math.ceil(waitExistingMs / 1000)} 秒内探活无响应`)
    }
    if (stillBusy) {
      throw new Error(`启动本地媒体网关失败：端口 ${gatewayPort} 已被其他进程占用且健康检查无响应`)
    }
  }

  const serverScript = path.join(__dirname, 'media_api_server.mjs')
  const child = spawn(process.execPath, [serverScript], {
    detached: true,
    stdio: 'ignore',
    env: {
      ...process.env,
      DOUBAO_MEDIA_DATA_DIR: getDataDir(),
      MEDIA_API_PORT: String(gatewayPort),
    },
  })
  const spawnedPid = child.pid
  let exited = false
  let exitCode = null
  const onExit = (code) => {
    exited = true
    exitCode = code
  }
  child.once('exit', onExit)
  child.unref()

  try {
    const deadline = Date.now() + 15000
    while (Date.now() < deadline) {
      await sleep(350)
      const health = await isGatewayAlive(gatewayPort)
      if (health) {
        const healthPid = Number(health.pid || 0)
        if (healthPid > 0 && spawnedPid && healthPid !== spawnedPid) {
          // 命中并发/既有网关 PID，绝不误写本次「已启动」假日志
          return { ok: true, alreadyRunning: true, port: gatewayPort, health }
        }
        if (exited && exitCode === 0) {
          return { ok: true, alreadyRunning: true, port: gatewayPort, health }
        }
        appendBootLog(`本地媒体网关已启动（http://127.0.0.1:${gatewayPort}）`)
        return { ok: true, port: gatewayPort, health }
      }
      if (exited) {
        throw new Error(`本地媒体网关进程提前退出（exit=${exitCode}），端口 ${gatewayPort} 未就绪`)
      }
    }
    throw new Error(`启动本地媒体网关失败：15 秒内端口 ${gatewayPort} 未就绪`)
  } finally {
    child.removeListener('exit', onExit)
  }
}

function resolveTargetAccounts(accountId = '', { includeDisabled = false } = {}) {
  if (accountId && String(accountId).trim()) {
    const acc = getAccountById(accountId)
    if (!acc) throw new Error(`未找到豆包账号 ID: ${accountId}`)
    return [acc]
  }
  const pool = loadAccountPool()
  if (includeDisabled) return pool.accounts
  const enabled = pool.accounts.filter((a) => a.enabled)
  return enabled.length ? enabled : [getDefaultAccount()]
}

async function runWorkersBatch(accounts, fn) {
  const results = []
  for (const acc of accounts) {
    const opts = {
      accountId: acc.id,
      cdpPort: acc.cdpPort,
      profileDir: getAccountProfileDir(acc),
      label: acc.label,
    }
    try {
      results.push({ ok: true, accountId: acc.id, label: acc.label, cdpPort: acc.cdpPort, ...(await fn(acc, opts)) })
    } catch (e) {
      results.push({ ok: false, accountId: acc.id, label: acc.label, cdpPort: acc.cdpPort, error: String(e?.message || e) })
    }
  }
  return results
}

export async function runServiceAction(action, { accountId = '' } = {}) {
  const { cdpPort, gatewayPort } = getPorts()
  switch (action) {
    case 'status': {
      const all = await getAllDoubaoStatuses().catch((e) => ({
        primaryStatus: { ok: false, cdpAlive: false, error: String(e?.message || e) },
        poolState: null,
        imageReady: false,
      }))
      const gw = await isGatewayAlive(gatewayPort)
      const procs = inspectProcesses(cdpPort)
      return {
        ok: true,
        action,
        cdpPort,
        gatewayPort,
        workerMode: readWorkerMode(),
        imageReady: all.imageReady,
        doubao: all.primaryStatus,
        doubaoAccounts: all.poolState,
        gatewayRunning: Boolean(gw),
        gatewayHealth: gw,
        isolation: procs,
      }
    }
    case 'start-all': {
      const targets = resolveTargetAccounts(accountId)
      const workers = await runWorkersBatch(targets, (_, opts) => startWorker({ visible: false, ...opts }))
      const launchedApp = workers.some((w) => w.launchedWishboxApp)
      const gateway = await startGateway(gatewayPort, { waitAppBootMs: launchedApp ? 4500 : 0 })
      const anyOk = workers.some((w) => w.ok)
      if (!anyOk && workers[0]?.error) throw new Error(workers[0].error)
      return { ok: true, action, worker: workers[0], workers, gateway }
    }
    case 'stop-all': {
      const gateway = await stopGateway()
      const targets = resolveTargetAccounts(accountId, { includeDisabled: true })
      const workers = await runWorkersBatch(targets, (acc, opts) => stopWorker(acc.cdpPort, opts))
      return { ok: true, action, worker: workers[0], workers, gateway }
    }
    case 'start-doubao': {
      const targets = resolveTargetAccounts(accountId)
      const workers = await runWorkersBatch(targets, (_, opts) => startWorker({ visible: false, ...opts }))
      if (!workers.some((w) => w.ok) && workers[0]?.error) throw new Error(workers[0].error)
      return { ok: true, action, ...(workers.length === 1 ? workers[0] : { workers }) }
    }
    case 'stop-doubao': {
      const targets = resolveTargetAccounts(accountId, { includeDisabled: true })
      const workers = await runWorkersBatch(targets, (acc, opts) => stopWorker(acc.cdpPort, opts))
      return { ok: true, action, ...(workers.length === 1 ? workers[0] : { workers }) }
    }
    case 'restart-doubao': {
      const targets = resolveTargetAccounts(accountId)
      const workers = await runWorkersBatch(targets, async (acc, opts) => {
        await stopWorker(acc.cdpPort, opts)
        return await startWorker({ visible: false, ...opts })
      })
      if (!workers.some((w) => w.ok) && workers[0]?.error) throw new Error(workers[0].error)
      return { ok: true, action, ...(workers.length === 1 ? workers[0] : { workers }) }
    }
    case 'show-worker': {
      const acc = accountId ? resolveTargetAccounts(accountId, { includeDisabled: true })[0] : getDefaultAccount()
      return {
        ...(await startWorker({ visible: true, accountId: acc.id, cdpPort: acc.cdpPort, profileDir: getAccountProfileDir(acc), label: acc.label })),
        action,
      }
    }
    case 'login-worker': {
      const acc = accountId ? resolveTargetAccounts(accountId, { includeDisabled: true })[0] : getDefaultAccount()
      return {
        ...(await loginWorker({ accountId: acc.id, cdpPort: acc.cdpPort, profileDir: getAccountProfileDir(acc), label: acc.label })),
        action,
      }
    }
    case 'start-gateway':
      return { ...(await startGateway(gatewayPort)), action }
    case 'stop-gateway':
      return { ...(await stopGateway()), action }
    case 'restart-gateway': {
      await stopGateway()
      return { ...(await startGateway(gatewayPort)), action }
    }
    case 'isolation-check': {
      const pool = loadAccountPool()
      const perAccount = pool.accounts.map((acc) => ({
        accountId: acc.id,
        label: acc.label,
        cdpPort: acc.cdpPort,
        workerMode: readWorkerMode(acc.id),
        ...inspectProcesses(acc.cdpPort, getAccountProfileDir(acc)),
      }))
      const totalWorkerPids = new Set(perAccount.flatMap((x) => x.workerPids))
      return {
        ok: true,
        action,
        workerMode: readWorkerMode(),
        workerCount: totalWorkerPids.size,
        personalDoubaoCount: perAccount[0]?.personalDoubaoCount || 0,
        accounts: perAccount,
      }
    }
    default:
      throw new Error(`未知服务动作：${action}`)
  }
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))
if (isMain) {
  const action = process.argv[2] || 'status'
  let accountId = ''
  for (let i = 3; i < process.argv.length; i++) {
    if ((process.argv[i] === '--account' || process.argv[i] === '--account-id') && process.argv[i + 1]) {
      accountId = process.argv[++i]
    }
  }
  runServiceAction(action, { accountId })
    .then((res) => {
      console.log(JSON.stringify(res, null, 2))
    })
    .catch((err) => {
      console.error(JSON.stringify({ ok: false, error: String(err?.message || err) }, null, 2))
      process.exit(1)
    })
}
