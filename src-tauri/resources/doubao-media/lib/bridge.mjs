/**
 * 豆包 CDP 桥 —— 把本机「豆包」桌面客户端当成一台可编程的生图机器。
 *
 * 原理：豆包客户端是 Electron 应用（Chromium 147）。用
 *   Doubao.exe --remote-debugging-port=9225
 * 启动后，它会在 127.0.0.1:9225 暴露 Chrome DevTools Protocol。
 * 本模块通过 CDP 操作聊天页（chrome://doubao-chat/chat）：
 *   1. 开新对话（不污染用户正在聊的会话）
 *   2. 在 ProseMirror 输入框里打字并回车发送
 *   3. 轮询 DOM，等新生成的图片 URL 出现
 *   4. 挑出 CDN 上「cgen 版本」的 URL —— 实测该版本是**无水印**的原图
 *   5. 下载到本地
 *
 * 水印说明（2026-10 实测，豆包 2.32.5）：
 *   - 同一张图在 CDN 上有多个 URL 变体：
 *       ~tplv-...-cthumb_lwm3:<b64>.png   → 384x216 缩略图，右下角烧了「豆包 AI生成」
 *       ~tplv-...-cgen_wm0_hflow:<b64>.png → 2848x1600 原图，**无水印**
 *   - 所以「去水印」不需要图像修复：直接取 cgen URL 即可，成本 0。
 *   - 若某天 cgen 也带水印，再走上层的本地兜底（见 utils）。
 *
 * 这就是「便宜的办法」：不花钱、不糊图、不猜。
 */

import fs from 'node:fs'
import path from 'node:path'
import { spawn, execFile, execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'
import { getProfileDir, resolveBrowserExe, resolveWishboxAppPath } from '../env_loader.mjs'

const execFileAsync = promisify(execFile)

const __dirname = path.dirname(fileURLToPath(import.meta.url))

export const DOUBAO_WEB_CHAT_URL = 'https://www.doubao.com/chat/'
const uaCache = new Map()

/** 动态读取本机 Chromium 浏览器真实主版本号构造正常 macOS UA，避免 UA 与 Sec-CH-UA 版本冲突。 */
export function resolveMacChromeUa(exe = resolveBrowserExe()) {
  const key = String(exe || '').trim()
  if (uaCache.has(key)) return uaCache.get(key)
  let major = '147'
  if (key && fs.existsSync(key) && process.platform !== 'win32') {
    try {
      const raw = execFileSync(key, ['--version'], { encoding: 'utf8', timeout: 2500 }).trim()
      const m = raw.match(/\b(\d{2,3})\.\d+/)
      if (m) major = m[1]
    } catch {}
  }
  const ua = `Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/${major}.0.0.0 Safari/537.36`
  uaCache.set(key, ua)
  return ua
}

export const MAC_CHROME_UA = resolveMacChromeUa()

/** 自动探测本机可用的豆包客户端或 Chromium 浏览器路径。 */
export function resolveDefaultDoubaoExe() {
  return resolveBrowserExe()
}
export const DEFAULT_APP_EXE = resolveDefaultDoubaoExe()
export const DEFAULT_CDP_PORT = 9226
export const CHAT_URL_MARK = 'doubao.com/chat'
export const CHAT_URL_MARKS = ['doubao.com/chat', 'doubao-chat/chat']

/** 清理豆包页面标题：剥离「- 豆包」后缀并过滤未刷新时的首页默认占位标题。 */
export function sanitizeConversationTitle(raw = '') {
  const s = String(raw || '').replace(/\s+/g, ' ').trim()
  if (!s) return ''
  const stripped = s.replace(/\s*[-–—]\s*豆包\s*$/, '').trim()
  if (!stripped) return ''
  if (/^(?:豆包|Doubao)(?:\s*[-–—]\s*(?:字节跳动|你的\s*AI|AI\s*智能助手).*)?$/i.test(stripped)) {
    return ''
  }
  return stripped.slice(0, 120)
}

/** 判断一个 target URL 是否为豆包聊天页（兼容网页版与桌面客户端）。 */
export function isDoubaoChatUrl(url = '') {
  const s = String(url || '')
  return CHAT_URL_MARKS.some((m) => s.includes(m))
}

/**
 * DSH 在豆包里单独开的「项目」（= 分类文件夹）。
 * 每张图都在这个项目里新开对话，用户自己的对话列表就不会被一堆生图任务刷屏。
 */
export const DEFAULT_PROJECT_NAME = 'DSH 和豆包的秘密画室'

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

/** 一个极简 CDP 客户端（只依赖 Node 内置全局 WebSocket）。 */
export class CdpSession {
  constructor(ws, target) {
    this.ws = ws
    this.target = target
    this._id = 0
    this._pending = new Map()
    this._closed = false
    ws.addEventListener('message', (ev) => {
      let msg
      try { msg = JSON.parse(typeof ev.data === 'string' ? ev.data : '') } catch { return }
      if (msg.id === undefined) return
      const p = this._pending.get(msg.id)
      if (!p) return
      this._pending.delete(msg.id)
      msg.error ? p.reject(new Error(`CDP ${p.method}: ${msg.error.message || JSON.stringify(msg.error)}`)) : p.resolve(msg.result)
    })
    ws.addEventListener('close', () => {
      this._closed = true
      for (const [, p] of this._pending) p.reject(new Error('CDP socket closed'))
      this._pending.clear()
    })
    ws.addEventListener('error', () => { /* close 事件会兜底 */ })
  }

  /** 发一条 CDP 命令，返回 result。 */
  send(method, params = {}, timeoutMs = 20000) {
    if (this._closed) return Promise.reject(new Error('CDP socket closed'))
    const id = ++this._id
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this._pending.delete(id)
        reject(new Error(`CDP ${method} 超时（${timeoutMs}ms）`))
      }, timeoutMs)
      this._pending.set(id, {
        resolve: (v) => { clearTimeout(timer); resolve(v) },
        reject: (e) => { clearTimeout(timer); reject(e) },
        method,
      })
      try { this.ws.send(JSON.stringify({ id, method, params })) }
      catch (e) { clearTimeout(timer); this._pending.delete(id); reject(e) }
    })
  }

  /** 在页面里执行一段 JS，返回其值。 */
  async evaluate(expression, timeoutMs = 30000, { userGesture = true } = {}) {
    const r = await this.send('Runtime.evaluate', {
      expression,
      returnByValue: true,
      awaitPromise: true,
      userGesture,
    }, timeoutMs)
    if (r.exceptionDetails) {
      const d = r.exceptionDetails
      throw new Error('页面脚本异常: ' + (d.exception?.description || d.text || JSON.stringify(d)).slice(0, 500))
    }
    return r.result?.value
  }

  close() {
    try { this.ws.close() } catch { /* ignore */ }
  }
}

/** 打开一个 WebSocket（带超时）。 */
export function openWebSocket(url, timeoutMs = 8000) {
  return new Promise((resolve, reject) => {
    if (typeof WebSocket === 'undefined') {
      reject(new Error('当前 Node 没有全局 WebSocket（需要 Node ≥ 22），无法连 CDP'))
      return
    }
    const ws = new WebSocket(url)
    const timer = setTimeout(() => { try { ws.close() } catch {} ; reject(new Error('连接 CDP 超时: ' + url)) }, timeoutMs)
    ws.addEventListener('open', () => { clearTimeout(timer); resolve(ws) })
    ws.addEventListener('error', () => { clearTimeout(timer); reject(new Error('连接 CDP 失败: ' + url)) })
  })
}

/** 探测 CDP 是否已就绪。 */
export async function isCdpAlive(port = DEFAULT_CDP_PORT, timeoutMs = 1500) {
  try {
    const ac = new AbortController()
    const t = setTimeout(() => ac.abort(), timeoutMs)
    const res = await fetch(`http://127.0.0.1:${port}/json/version`, { signal: ac.signal })
    clearTimeout(t)
    return res.ok
  } catch { return false }
}

/** 列出所有 CDP target。 */
export async function listTargets(port = DEFAULT_CDP_PORT, { signal } = {}) {
  const res = await fetch(`http://127.0.0.1:${port}/json/list`, { signal })
  if (!res.ok) throw new Error(`CDP /json/list 返回 ${res.status}`)
  return res.json()
}

/** 拉起独立隔离的豆包浏览器工位（macOS 默认唤醒随心百宝内置 WKWebView，严禁静默拉起系统 Chrome 抢占 Dock）。 */
export function launchDoubao({ exe = resolveBrowserExe(), port = DEFAULT_CDP_PORT, visible = false, profileDir = getProfileDir() } = {}) {
  const targetExe = (exe && String(exe).trim().toLowerCase() !== 'embedded') ? exe : resolveBrowserExe()
  if (!targetExe) {
    if (process.platform === 'darwin') {
      const appPath = resolveWishboxAppPath()
      if (appPath) {
        const child = spawn('/usr/bin/open', ['-g', '-a', appPath], {
          detached: true,
          stdio: 'ignore',
        })
        child.unref()
        return child
      }
      throw new Error(`随心百宝内置浏览器工位未启动（端口 ${port}）。为避免占用日常 Chrome 程序坞图标，已禁止自动拉起系统 Chrome；请先打开「随心百宝 → 豆包媒体」点击一键启动。`)
    }
    throw new Error(`找不到可用的浏览器或豆包程序：(未配置)\n请在配置中指定路径。`)
  }
  if (!fs.existsSync(targetExe)) {
    throw new Error(`找不到指定的浏览器或豆包程序：${targetExe}\n请在配置中重新选择或切回内置浏览器（WKWebView）。`)
  }
  fs.mkdirSync(profileDir, { recursive: true })
  const args = [
    '--remote-debugging-address=127.0.0.1',
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${profileDir}`,
    '--window-size=1280,860',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-blink-features=AutomationControlled',
    '--disable-renderer-backgrounding',
    '--disable-background-timer-throttling',
    '--disable-backgrounding-occluded-windows',
  ]
  const ua = resolveMacChromeUa(targetExe)
  if (!visible) {
    args.push('--headless=new', '--mute-audio', `--user-agent=${ua}`)
  } else {
    args.push(`--user-agent=${ua}`)
  }
  // 浏览器引擎（Chrome / Edge / Brave / Chromium）需显式打开豆包网页版聊天页
  if (!/Doubao\.exe$/i.test(targetExe)) {
    args.push(DOUBAO_WEB_CHAT_URL)
  }
  const child = spawn(targetExe, args, {
    detached: true,
    stdio: 'ignore',
    windowsHide: !visible,
  })
  child.unref()
  return child
}

/** 独立隔离豆包工位进程是否已经在运行（异步实现，避免阻塞 Node 主事件循环；跨平台兼容 macOS / Linux / Windows）。 */
export async function isDoubaoProcessRunning(port = DEFAULT_CDP_PORT, profileDir = getProfileDir()) {
  if (process.platform === 'darwin' || process.platform === 'linux') {
    try {
      const targetProfile = profileDir || getProfileDir()
      const { stdout } = await execFileAsync('ps', ['-ax', '-o', 'command='], {
        encoding: 'utf8',
        timeout: 5000,
        maxBuffer: 8 * 1024 * 1024,
      })
      const out = String(stdout || '')
      return (Boolean(targetProfile) && out.includes(targetProfile)) || out.includes(`--remote-debugging-port=${port}`)
    } catch {
      return false
    }
  }
  if (process.platform === 'win32') {
    try {
      const { stdout } = await execFileAsync('tasklist', ['/FI', 'IMAGENAME eq Doubao.exe', '/NH'], {
        encoding: 'utf8',
        windowsHide: true,
        timeout: 8000,
        maxBuffer: 4 * 1024 * 1024,
      })
      return /Doubao\.exe/i.test(String(stdout || ''))
    } catch { return false }
  }
  return false
}

/** 等到 CDP 可用（或超时）。 */
export async function waitForCdp(port = DEFAULT_CDP_PORT, timeoutMs = 45000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (await isCdpAlive(port)) return true
    await sleep(700)
  }
  return false
}

/** 从 URL 列表里挑出「无水印原图」候选。 */
export function pickBestImageUrls(urls) {
  const gen = [...new Set(urls.filter((u) => typeof u === 'string' && u.includes('rc_gen_image')))]
  if (gen.length === 0) return []
  // cgen = 生成图原图；实测无水印
  const cgen = gen.filter((u) => u.includes('cgen_'))
  if (cgen.length) return cgen
  // 退一步：非缩略图
  const nonThumb = gen.filter((u) => !u.includes('cthumb'))
  return nonThumb.length ? nonThumb : gen
}

/** 用图片路径（rc_gen_image/<hash>.<ext>）做去重键，忽略签名参数。 */
export function imageKey(url) {
  try {
    const m = String(url).match(/rc_gen_image\/([^~?]+)/)
    return m ? m[1] : String(url).slice(0, 200)
  } catch { return String(url).slice(0, 200) }
}

/** 下载图片到本地，返回 { file, bytes }。扩展名按响应头的真实格式纠正（豆包 CDN 会返回 webp）。 */
export async function downloadImage(url, filePath, { referer = 'https://www.doubao.com/', timeoutMs = 60000 } = {}) {
  const ac = new AbortController()
  const t = setTimeout(() => ac.abort(), timeoutMs)
  let res
  try {
    res = await fetch(url, {
      signal: ac.signal,
      headers: {
        'User-Agent': MAC_CHROME_UA,
        Referer: referer,
      },
    })
  } finally { clearTimeout(t) }
  if (!res.ok) throw new Error(`下载图片失败 HTTP ${res.status}: ${url.slice(0, 160)}`)
  const buf = Buffer.from(await res.arrayBuffer())
  // URL 里的后缀（.jpeg~tplv-xxx.webp）不可靠，以 content-type 为准
  const ct = String(res.headers.get('content-type') || '').toLowerCase()
  let real = filePath
  const wantExt = ct.includes('webp') ? '.webp' : (ct.includes('jpeg') || ct.includes('jpg')) ? '.jpg' : ct.includes('png') ? '.png' : ''
  if (wantExt && !filePath.toLowerCase().endsWith(wantExt)) {
    real = filePath.replace(/\.\w+$/, wantExt)
  }
  fs.mkdirSync(path.dirname(real), { recursive: true })
  fs.writeFileSync(real, buf)
  return { file: real, bytes: buf.length }
}

/** 生成视频去重键：优先 video_id / creation_id，其次 TOS 对象路径，忽略动态签名参数。 */
export function videoKey(itemOrUrl) {
  try {
    if (itemOrUrl && typeof itemOrUrl === 'object') {
      const vid = String(itemOrUrl.videoId || itemOrUrl.video_id || '').trim()
      if (vid) return `vid:${vid}`
      const cid = String(itemOrUrl.creationId || itemOrUrl.id || '').trim()
      if (cid) return `cid:${cid}`
      const rawUrl = String(itemOrUrl.url || itemOrUrl.unwatermarkedUrl || itemOrUrl.watermarkedUrl || '')
      if (rawUrl) return videoKey(rawUrl)
    }
    const s = String(itemOrUrl || '')
    const tos = s.match(/tos-[^/]+\/([^/?]+)/i)
    if (tos) return `tos:${tos[1]}`
    const clean = s.split('?')[0]
    return clean.slice(-160) || s.slice(0, 160)
  } catch {
    return String(itemOrUrl || '').slice(0, 160)
  }
}

/** 判断视频 URL 是否为豆包无水印版本。 */
export function isUnwatermarkedVideoUrl(url = '') {
  const s = String(url || '').toLowerCase()
  if (!s) return false
  if (s.includes('lr=unwatermarked') || s.includes('unwatermarked')) return true
  if (s.includes('video_gen_watermark')) return false
  return false
}

/** 从一条视频记录的多路候选 URL 中挑选最佳下载地址（默认优先无水印原片 MP4，再按分辨率/码率择优）。 */
export function pickBestVideoCandidate(candidates = [], { preferUnwatermarked = true } = {}) {
  const valid = (Array.isArray(candidates) ? candidates : [])
    .filter((c) => c && typeof c.url === 'string' && /^https?:\/\//i.test(c.url))
    .map((c) => {
      const url = c.url.trim()
      const unwatermarked = typeof c.unwatermarked === 'boolean'
        ? c.unwatermarked
        : isUnwatermarkedVideoUrl(url)
      const isDirectDownload = Boolean(c.isDirectDownload || /[?&]download=true\b/i.test(url))
      const pixels = (Number(c.width) || 0) * (Number(c.height) || 0)
      const bitrate = Number(c.bitrate) || 0
      const priority = Number(c.priority) || 0
      return { ...c, url, unwatermarked, isDirectDownload, pixels, bitrate, priority }
    })
  if (!valid.length) return null
  valid.sort((a, b) => {
    if (preferUnwatermarked && a.unwatermarked !== b.unwatermarked) {
      return a.unwatermarked ? -1 : 1
    }
    if (a.isDirectDownload !== b.isDirectDownload) {
      return a.isDirectDownload ? -1 : 1
    }
    if (a.priority !== b.priority) return b.priority - a.priority
    if (a.pixels !== b.pixels) return b.pixels - a.pixels
    if (a.bitrate !== b.bitrate) return b.bitrate - a.bitrate
    return 0
  })
  return valid[0]
}

/** 零依赖解析 MP4/MOV 容器的真实分辨率与时长（读取 moov/mvhd/tkhd atom）。 */
export function parseMp4Metadata(filePathOrBuffer) {
  try {
    const buf = Buffer.isBuffer(filePathOrBuffer)
      ? filePathOrBuffer
      : fs.readFileSync(filePathOrBuffer)
    let width = 0
    let height = 0
    let durationSec = null
    const containerTypes = new Set(['moov', 'trak', 'mdia', 'minf', 'stbl'])

    const walk = (start, end, depth = 0) => {
      if (depth > 8) return
      let pos = start
      while (pos + 8 <= end) {
        let size = buf.readUInt32BE(pos)
        const type = buf.subarray(pos + 4, pos + 8).toString('ascii')
        let headerLen = 8
        if (size === 1) {
          if (pos + 16 > end) break
          const big = buf.readBigUInt64BE(pos + 8)
          size = Number(big)
          headerLen = 16
        } else if (size === 0) {
          size = end - pos
        }
        if (!Number.isFinite(size) || size < headerLen || pos + size > end) break

        const bodyStart = pos + headerLen
        const boxEnd = pos + size
        if (containerTypes.has(type)) {
          walk(bodyStart, boxEnd, depth + 1)
        } else if (type === 'mvhd' && bodyStart + 20 <= boxEnd) {
          const ver = buf[bodyStart]
          if (ver === 0 && bodyStart + 20 <= boxEnd) {
            const timescale = buf.readUInt32BE(bodyStart + 12)
            const dur = buf.readUInt32BE(bodyStart + 16)
            if (timescale > 0 && dur > 0) {
              durationSec = Number((dur / timescale).toFixed(3))
            }
          } else if (ver === 1 && bodyStart + 32 <= boxEnd) {
            const timescale = buf.readUInt32BE(bodyStart + 20)
            const dur = Number(buf.readBigUInt64BE(bodyStart + 24))
            if (timescale > 0 && dur > 0) {
              durationSec = Number((dur / timescale).toFixed(3))
            }
          }
        } else if (type === 'tkhd') {
          const ver = buf[bodyStart]
          const dimOff = bodyStart + (ver === 1 ? 88 : 76)
          if (dimOff + 8 <= boxEnd) {
            const w = Math.round(buf.readUInt32BE(dimOff) / 65536)
            const h = Math.round(buf.readUInt32BE(dimOff + 4) / 65536)
            if (w > 0 && h > 0 && w * h > width * height) {
              width = w
              height = h
            }
          }
        }
        pos = boxEnd
      }
    }

    walk(0, buf.length, 0)
    return { width, height, durationSec }
  } catch {
    return { width: 0, height: 0, durationSec: null }
  }
}

/** 下载豆包生成视频到本地，校验响应头与 MP4/WebM 魔数，返回 { file, bytes, contentType }。 */
export async function downloadVideo(url, filePath, { referer = 'https://www.doubao.com/', timeoutMs = 180000 } = {}) {
  const ac = new AbortController()
  const t = setTimeout(() => ac.abort(), timeoutMs)
  let res
  try {
    res = await fetch(url, {
      signal: ac.signal,
      headers: {
        'User-Agent': MAC_CHROME_UA,
        Referer: referer,
      },
    })
  } finally { clearTimeout(t) }
  if (!res.ok) throw new Error(`下载视频失败 HTTP ${res.status}: ${String(url).slice(0, 160)}`)
  const ct = String(res.headers.get('content-type') || '').toLowerCase()
  if (ct.includes('text/html') || ct.includes('application/json') || ct.includes('text/plain')) {
    throw new Error(`视频下载链接返回了非视频内容 (${ct}): ${String(url).slice(0, 160)}`)
  }
  const buf = Buffer.from(await res.arrayBuffer())
  const isFtyp = buf.length >= 12 && buf.subarray(4, 8).toString('ascii') === 'ftyp'
  const isWebm = buf.length >= 4 && buf[0] === 0x1a && buf[1] === 0x45 && buf[2] === 0xdf && buf[3] === 0xa3
  if (buf.length < 8192 || (!isFtyp && !isWebm && !ct.startsWith('video/'))) {
    throw new Error(`下载的视频内容无效或体积过小 (${buf.length} bytes, content-type=${ct || 'unknown'})`)
  }
  let real = filePath
  const wantExt = isWebm || ct.includes('webm')
    ? '.webm'
    : (ct.includes('quicktime') ? '.mov' : '.mp4')
  if (!/\.(mp4|webm|mov)$/i.test(real)) {
    real = `${real}${wantExt}`
  }
  fs.mkdirSync(path.dirname(real), { recursive: true })
  const tmpFile = `${real}.${process.pid}.${Date.now()}.tmp`
  fs.writeFileSync(tmpFile, buf)
  fs.renameSync(tmpFile, real)
  return { file: real, bytes: buf.length, contentType: ct || (isWebm ? 'video/webm' : 'video/mp4') }
}

/**
 * 单实例锁：豆包只有一个界面，同一时刻只能跑一个生图任务。
 * 用文件锁 + 过期时间，避免两个 agent 同时抢输入框。
 */
export class FileLock {
  constructor(lockFile, staleMs = 15 * 60 * 1000) {
    this.lockFile = lockFile
    this.staleMs = staleMs
    this.held = false
  }
  async acquire({ waitMs, timeoutMs, pollMs = 800 } = {}) {
    const effectiveWait = Number.isFinite(waitMs) ? waitMs : (Number.isFinite(timeoutMs) ? timeoutMs : 10 * 60 * 1000)
    const deadline = Date.now() + effectiveWait
    const isPidAlive = (pid) => {
      const n = Number(pid)
      if (!Number.isInteger(n) || n <= 0) return false
      try {
        process.kill(n, 0)
        return true
      } catch (err) {
        return err?.code === 'EPERM'
      }
    }
    for (;;) {
      try {
        fs.mkdirSync(path.dirname(this.lockFile), { recursive: true })
        fs.writeFileSync(this.lockFile, JSON.stringify({ pid: process.pid, at: Date.now() }), { flag: 'wx' })
        this.held = true
        return true
      } catch (e) {
        if (e.code !== 'EEXIST') throw e
        // 过期锁或已退出进程的残留死锁立即清理，避免网关重启后阻塞
        try {
          const st = fs.statSync(this.lockFile)
          let stale = Date.now() - st.mtimeMs > this.staleMs
          if (!stale) {
            try {
              const j = JSON.parse(fs.readFileSync(this.lockFile, 'utf8'))
              if (j?.at && Date.now() - j.at > this.staleMs) stale = true
              else if (j?.pid && j.pid !== process.pid && !isPidAlive(j.pid)) stale = true
            } catch { stale = true }
          }
          if (stale) { fs.unlinkSync(this.lockFile); continue }
        } catch { /* 被别人先删了，重试 */ }
        if (Date.now() > deadline) throw new Error('豆包正在被另一个任务占用（等待超时）')
        await sleep(pollMs)
      }
    }
  }
  release() {
    if (!this.held) return
    this.held = false
    try { fs.unlinkSync(this.lockFile) } catch { /* ignore */ }
  }
}

/**
 * 解析豆包纯文本回复的语义错误分类，让上层 Agent 立刻明白失败原因与最佳自愈策略。
 * 注意：长篇对话/提示词正文（如 UI 规范中包含「超时/网络异常/验证码/额度不足」文案）绝不能误判为账号或服务端故障。
 * @param {string} replyText
 * @param {{ isToast?: boolean }} [options]
 */
export function classifyDoubaoReplyError(replyText = '', { isToast = false, mediaType = 'image' } = {}) {
  const t = String(replyText || '').replace(/\s+/g, ' ').trim()
  const isLongReply = !isToast && t.length > 180
  // 长回复仅检查开头 140 字，避免 AI 撰写的提示词或设计稿正文里的词样触发误判
  const scan = isLongReply ? t.slice(0, 140) : t
  const isVideo = mediaType === 'video'

  if (/没有拿到.*图|未拿到.*图|没收到.*图|未收到.*图|未能拿到.*图|图片检索.*没有|重新上传.*图|重新上传|未能读取.*图|看不到.*图|无法查看.*图|未检测到.*图|图片.*丢失|没有上传.*图|请上传.*图/i.test(scan)) {
    return {
      errorCode: 'REF_IMAGE_NOT_RECEIVED',
      retryable: true,
      suggestedAction: 'reattach_refs_and_retry',
      summary: '豆包回复未拿到参考图，需要重新上传参考图并续接重试',
    }
  }
  if (isVideo && !isToast && /视频生成参数确认|确认后我再开始生成视频|确认以上参数后.*生成|是否确认.*生成视频|确认无误后.*开始生成/i.test(t)) {
    return {
      errorCode: 'NEEDS_CONFIRMATION',
      retryable: false,
      suggestedAction: 'continue_conversation_to_confirm_video',
      summary: '豆包返回了视频生成参数确认清单，等待确认后开始渲染',
    }
  }
  if (isVideo && /(?:升级|开通).*(?:会员|VIP|套餐|版本)|该模型需要升级|暂不支持免费使用.*Seedance/i.test(scan)) {
    return {
      errorCode: 'MODEL_UPGRADE_REQUIRED',
      retryable: false,
      suggestedAction: 'switch_to_free_seedance_model_or_upgrade_account',
      summary: '当前豆包账号需升级会员才能使用该视频模型，可改用 Seedance 2.0 Mini 或 Seedance 2.0 Fast',
    }
  }
  // 模型主动说明无法直接做像素级局部编辑 / 改给精修提示词：纯文字能力边界回复，绝非账号或服务端故障！
  if (
    !isToast &&
    (/(?:没办法|无法|不能|不支持|做不到)直接(?:对这?张|对原图|对参考图|在原图|进行|做|调用|执行|生成).*(?:编辑|修改|精修|替换|对齐|抠图|改字|p图|修图|调整|画图|绘图|图像生成|图片迭代|图片|视频生成|视频)|(?:帮你|为你)(?:整理|生成|撰写|写出?).*(?:提示词|prompt)|喂给\s*ai\s*(?:绘图|视频)|没有直接生成(?:图像|视频)的?(?:绘图|视频)?(?:调用)?能力|^已生成代码/i.test(scan) ||
      (isLongReply && /(?:精修|完整|绘画|生图|视频)提示词|prompt\s*[：:]/i.test(t.slice(0, 260))))
  ) {
    return {
      errorCode: 'TEXT_ONLY_REPLY',
      retryable: false,
      suggestedAction: isVideo
        ? 'continue_conversation_or_explicitly_ask_to_generate_video'
        : 'continue_conversation_or_explicitly_ask_to_draw',
      summary: isVideo
        ? '豆包未生成视频（说明暂不支持直接生成并改以文字/提示词答复，非账号故障）'
        : '豆包未出图（说明暂不支持此类局部编辑并改以文字/提示词答复，非账号故障）',
    }
  }
  if (/人机验证|安全验证|滑动.*验证|拖动滑块|完成验证后继续|请先完成验证/i.test(scan)) {
    return {
      errorCode: 'VERIFICATION_REQUIRED',
      retryable: false,
      suggestedAction: 'open_visible_window_and_verify_manually',
      summary: '当前豆包账号触发人机/安全验证，请切到前台窗口手动完成验证',
    }
  }
  if (/额度不足|额度已用完|次数已用完|今日.*上限|免费额度.*用完|配额.*用完|生成次数.*上限|试用.*次数|积分不足/i.test(scan)) {
    return {
      errorCode: 'QUOTA_EXHAUSTED',
      retryable: false,
      suggestedAction: 'checkin_or_switch_account',
      summary: isVideo ? '豆包账号当前视频生成额度已达上限' : '豆包账号当前生图额度已达上限',
    }
  }
  if (/请求过于频繁|操作太频繁|发送太快|触发限流|访问频繁|频率过高/i.test(scan)) {
    return {
      errorCode: 'RATE_LIMITED',
      retryable: true,
      suggestedAction: 'wait_or_switch_account',
      summary: '当前豆包账号触发频率限流，将自动冷却',
    }
  }
  if (/违规|敏感内容|安全规范|无法为您生成|不能生成此类|不符合.*规范|涉及.*版权|版权保护|人物肖像|无法绘制.*内容|无法满足.*需求|真人.*限制|不支持.*真人/i.test(scan)) {
    return {
      errorCode: 'POLICY_REFUSED',
      retryable: false,
      suggestedAction: 'rephrase_prompt_avoid_restricted_terms',
      summary: '提示词触发豆包内容安全或版权限制，需改写提示词',
    }
  }
  if (/请问|你想|你是想|需要.*哪一种|选\s*1|还是\s*2|请告诉我|请补充|请确认|可以告诉我|更偏向哪/i.test(scan)) {
    return {
      errorCode: 'NEEDS_CLARIFICATION',
      retryable: false,
      suggestedAction: 'continue_conversation_with_clarification',
      summary: isVideo
        ? '豆包未直接生成视频而是反问确认需求，请用 conversation_id 续接会话明确答复'
        : '豆包未直接出图而是反问确认需求，请用 conversation_id 续接会话明确答复',
    }
  }
  // 仅短系统/Toast 错误才判定为服务端临时生成失败；长回复归为普通纯文本答复（不触发账号冷却）
  if ((isToast || t.length <= 140) && /生成失败|无法生成|请稍后再试|服务繁忙|系统繁忙|网络异常|出了一点小问题|暂时无法|请求失败|超时/i.test(t)) {
    return {
      errorCode: 'GENERATION_FAILED',
      retryable: true,
      suggestedAction: 'retry_in_same_or_new_chat',
      summary: '豆包服务端临时生成失败，可直接重试',
    }
  }
  return {
    errorCode: 'TEXT_ONLY_REPLY',
    retryable: false,
    suggestedAction: isVideo
      ? 'continue_conversation_or_explicitly_ask_to_generate_video'
      : 'continue_conversation_or_explicitly_ask_to_draw',
    summary: isVideo
      ? '豆包仅返回文字回复而未生成视频，请阅读 assistantReply 并续接会话或调整提示词'
      : '豆包仅返回文字回复而未出图，请阅读 assistantReply 并续接会话或调整提示词',
  }
}

/** 从豆包回复中提取后续交互建议（兼容编号列表与 HTML <ol>/<ul> 无编号多行建议），便于 Agent 决定是否续接。 */
export function extractFollowUpSuggestions(replyText = '') {
  const raw = String(replyText || '').trim()
  if (!raw) return { hasFollowUpOptions: false, options: [] }
  const lines = raw.split(/\r?\n/).map((l) => l.trim()).filter(Boolean)
  const options = []
  let inSuggestionBlock = false
  for (const line of lines) {
    if (/(?:接下来可以继续做|下一步可以继续|可以继续做|建议下一步|可以统一补一套|你想继续做|你希望我继续|还可以继续)[：:?？]?$/i.test(line)) {
      inSuggestionBlock = true
      continue
    }
    const m = line.match(/^(?:\d+[.、)）]|[•\-*])\s*(.+)$/)
    if (m && m[1] && m[1].length >= 4 && m[1].length <= 160) {
      options.push(m[1].trim())
      continue
    }
    if (inSuggestionBlock) {
      if (/[？?]$|你想继续做|选\s*1|还是\s*2/.test(line)) {
        inSuggestionBlock = false
        continue
      }
      if (line.length >= 4 && line.length <= 160) {
        options.push(line)
      }
    }
  }
  const hasQuestion = /[？?]$|你想继续做|需要我.*吗|选\s*1|还是\s*2|接下来可以继续做|下一步可以继续|建议下一步/.test(raw)
  return {
    hasFollowUpOptions: options.length > 0 || hasQuestion,
    options: [...new Set(options)].slice(0, 6),
  }
}

/**
 * 豆包桥：一次 connect → 一次生成。
 * 用法：
 *   const b = new DoubaoBridge({ port })
 *   await b.generate({ prompt, outDir })
 */
export class DoubaoBridge {
  constructor(options = {}) {
    this.port = options.port ?? DEFAULT_CDP_PORT
    this.appExe = options.appExe ?? DEFAULT_APP_EXE
    this.autoLaunch = options.autoLaunch ?? true
    /** 项目名（归档用）：默认空 = 不归档。所有出图都在一个会话里，没有列表混乱问题 */
    this.projectName = typeof options.projectName === 'string'
      ? options.projectName.trim()
      : ''
    /** 复用同一个固定会话（默认 true）：所有出图都在一个对话里，不会把列表堆满 */
    this.reuseSession = options.reuseSession === undefined ? true : Boolean(options.reuseSession)
    this.profileDir = options.profileDir || getProfileDir()
    this._sessionFile = options.sessionFile || null
    this.session = null
  }

  /** 确保独立静默豆包工位带 CDP 端口运行，并连上聊天页（绝不干扰日常浏览器与个人豆包）。 */
  async connect({ launchTimeoutMs = 60000 } = {}) {
    if (!(await isCdpAlive(this.port))) {
      if (!this.autoLaunch) {
        throw new Error(`独立静默豆包工位未启动（127.0.0.1:${this.port} 无响应）。请在「随心百宝 → 豆包媒体」点击「一键启动」。`)
      }
      launchDoubao({ exe: this.appExe, port: this.port, visible: false, profileDir: this.profileDir })
      const ok = await waitForCdp(this.port, launchTimeoutMs)
      if (!ok) throw new Error(`静默拉起独立豆包工位后 ${launchTimeoutMs / 1000}s 内 CDP 仍不可用（端口 ${this.port}）。请检查启动日志。`)
    }
    let targets = await listTargets(this.port)
    let chat = targets.find((t) => t.type === 'page' && isDoubaoChatUrl(t.url))
      || targets.find((t) => isDoubaoChatUrl(t.url))
    if (!chat) {
      // 若浏览器刚启动停留在空白页/新标签页，自动导航至豆包网页版聊天页
      const fallbackPage = targets.find((t) => t.type === 'page' && t.webSocketDebuggerUrl && !String(t.url || '').startsWith('devtools://'))
      if (fallbackPage) {
        const navWs = await openWebSocket(fallbackPage.webSocketDebuggerUrl)
        const navSess = new CdpSession(navWs, fallbackPage)
        try {
          await navSess.send('Page.enable').catch(() => {})
          await navSess.send('Page.navigate', { url: DOUBAO_WEB_CHAT_URL })
          const deadline = Date.now() + 18000
          while (Date.now() < deadline) {
            await sleep(500)
            const cur = await navSess.evaluate('location.href').catch(() => '')
            if (isDoubaoChatUrl(cur)) break
          }
        } finally {
          navSess.close()
        }
        targets = await listTargets(this.port)
        chat = targets.find((t) => t.type === 'page' && isDoubaoChatUrl(t.url))
          || targets.find((t) => isDoubaoChatUrl(t.url))
      }
    }
    if (!chat) throw new Error('连上了静默工位 CDP，但没找到豆包聊天页（https://www.doubao.com/chat/）。请稍候重试或重启静默工位。')
    const ws = await openWebSocket(chat.webSocketDebuggerUrl)
    this.session = new CdpSession(ws, chat)
    await this.session.send('Runtime.enable').catch(() => {})
    await this.session.send('Page.enable').catch(() => {})
    // 防止后台/无头 Chromium 对渲染器降频或丢失焦点状态
    await this.session.send('Emulation.setFocusEmulationEnabled', { enabled: true }).catch(() => {})
    await this.session.send('Page.setWebLifecycleState', { state: 'active' }).catch(() => {})
    return this.session
  }

  close() {
    this.session?.close()
    this.session = null
  }

  /** 当前聊天页是否已登录（优先检查登录按钮是否存在，再校验 localStorage 标记）。 */
  async isLoggedIn() {
    try {
      return await this.session.evaluate(`(() => {
        try {
          if (document.readyState === 'loading') return null
          const explicit = document.querySelector('[data-testid="to_login_button"]')
          if (explicit) {
            const r = explicit.getBoundingClientRect()
            if (r.width > 20 && r.height > 16) return false
          }
          const hasLoginBtn = [...document.querySelectorAll('button,[role="button"]')].some((b) => {
            if ((b.textContent || '').trim() !== '登录') return false
            const r = b.getBoundingClientRect()
            return r.width > 40 && r.height > 20
          })
          if (hasLoginBtn) return false
          if (localStorage.getItem('flow_web_has_login') === 'true') return true
          if (/用户\\d+/.test(document.body?.innerText || document.body?.textContent || '')) return true
          return null
        } catch { return null }
      })()`)
    } catch { return null }
  }

  /** 只读检测当前页面是否出现人机/安全验证浮层；读取失败抛错，不能伪装成没有弹窗。 */
  async detectVerificationChallenge() {
    const present = await this.session.evaluate(`(() => {
      const isVisible = (el, minW = 120, minH = 80) => {
        if (!el) return false
        const st = getComputedStyle(el)
        if (st.display === 'none' || st.visibility === 'hidden' || Number(st.opacity) === 0) return false
        const r = el.getBoundingClientRect()
        return r.width >= minW && r.height >= minH && r.bottom > 0 && r.right > 0
      }
      const widgets = document.querySelectorAll(
        'iframe[src*="captcha"],iframe[src*="verify"],[id*="captcha" i],[class*="captcha" i],[class*="secsdk" i],[class*="verify-modal" i],[class*="tt-verify" i]'
      )
      for (const el of widgets) {
        if (isVisible(el, 120, 80)) return true
      }
      const modals = document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="modal" i],[class*="dialog" i],[class*="popup" i],[class*="overlay" i]')
      const re = /安全验证|人机验证|请完成.*验证|拖动滑块|向右滑动|请按顺序点击|点击.*完成验证|验证你是真人|请选择所有符合.*描述的图片|并拖拽到下方|拖拽到这里/
      for (const m of modals) {
        const rawTxt = m.textContent || ''
        if (!rawTxt || rawTxt.length > 1600) continue
        const txt = rawTxt.replace(/\\s+/g, ' ').trim()
        if (!txt || txt.length >= 600 || !re.test(txt)) continue
        if (isVisible(m, 180, 100)) return true
      }
      return false
    })()`)
    if (typeof present !== 'boolean') throw new Error('验证状态读取失败：返回值不是布尔值')
    return present
  }

  /** 只读获取当前登录账号的简短昵称提示（仅用于多账号列表区分，绝不读取敏感凭据）。 */
  async getAccountHint() {
    try {
      const val = await this.session.evaluate(`(() => {
        try {
          const sidebar = document.querySelector('[data-testid="flow_chat_sidebar"], nav, aside') || document.body
          const btn = sidebar?.querySelector?.('[data-testid*="user_info"],[data-testid*="avatar"],[data-testid*="account"]')
          const raw = (btn?.innerText || btn?.getAttribute?.('aria-label') || btn?.getAttribute?.('title') || '').replace(/\\s+/g, ' ').trim()
          if (raw && raw.length >= 2 && raw.length <= 32 && !/^(登录|注册|设置|头像)$/.test(raw)) return raw
          const bodyHead = (sidebar?.innerText || '').slice(-300)
          const m = bodyHead.match(/用户\\d{4,}/)
          return m ? m[0] : ''
        } catch { return '' }
      })()`)
      return typeof val === 'string' ? val.trim().slice(0, 40) : ''
    } catch { return '' }
  }

  /** 从已发现的聊天页单次只读采集登录态、验证弹窗、账号昵称与 URL。 */
  static async probePageSnapshot(target, timeoutMs) {
    const ws = await openWebSocket(target.webSocketDebuggerUrl, timeoutMs)
    const session = new CdpSession(ws, target)
    try {
      const snap = await session.evaluate(`(() => {
      if (document.readyState === 'loading') throw new Error('豆包聊天页仍在加载')
      const href = String(location.href || '')
      let loggedIn = null
      try {
        const explicit = document.querySelector('[data-testid="to_login_button"]')
        if (explicit) {
          const r = explicit.getBoundingClientRect()
          if (r.width > 20 && r.height > 16) loggedIn = false
        }
        if (loggedIn === null) {
          const hasLoginBtn = [...document.querySelectorAll('button,[role="button"]')].some((b) => {
            if ((b.textContent || '').trim() !== '登录') return false
            const r = b.getBoundingClientRect()
            return r.width > 40 && r.height > 20
          })
          if (hasLoginBtn) loggedIn = false
        }
        if (loggedIn === null) {
          if (localStorage.getItem('flow_web_has_login') === 'true') loggedIn = true
          else if (/用户\\d+/.test(document.body?.innerText || document.body?.textContent || '')) loggedIn = true
        }
      } catch { loggedIn = null }
      const isVisible = (el, minW = 120, minH = 80) => {
        if (!el) return false
        const st = getComputedStyle(el)
        if (st.display === 'none' || st.visibility === 'hidden' || Number(st.opacity) === 0) return false
        const r = el.getBoundingClientRect()
        return r.width >= minW && r.height >= minH && r.bottom > 0 && r.right > 0
      }
      let hasVerification = false
      const widgets = document.querySelectorAll(
        'iframe[src*="captcha"],iframe[src*="verify"],[id*="captcha" i],[class*="captcha" i],[class*="secsdk" i],[class*="verify-modal" i],[class*="tt-verify" i]'
      )
      for (const el of widgets) {
        if (isVisible(el, 120, 80)) { hasVerification = true; break }
      }
      if (!hasVerification) {
        const modals = document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="modal" i],[class*="dialog" i],[class*="popup" i],[class*="overlay" i]')
        const re = /安全验证|人机验证|请完成.*验证|拖动滑块|向右滑动|请按顺序点击|点击.*完成验证|验证你是真人|请选择所有符合.*描述的图片|并拖拽到下方|拖拽到这里/
        for (const m of modals) {
          const rawTxt = m.textContent || ''
          if (!rawTxt || rawTxt.length > 1600) continue
          const txt = rawTxt.replace(/\\s+/g, ' ').trim()
          if (!txt || txt.length >= 600 || !re.test(txt)) continue
          if (isVisible(m, 180, 100)) { hasVerification = true; break }
        }
      }
      let accountHint = ''
      if (loggedIn === true) {
        try {
          const sidebar = document.querySelector('[data-testid="flow_chat_sidebar"], nav, aside') || document.body
          const btn = sidebar?.querySelector?.('[data-testid*="user_info"],[data-testid*="avatar"],[data-testid*="account"]')
          const raw = (btn?.innerText || btn?.getAttribute?.('aria-label') || btn?.getAttribute?.('title') || '').replace(/\\s+/g, ' ').trim()
          if (raw && raw.length >= 2 && raw.length <= 32 && !/^(登录|注册|设置|头像)$/.test(raw)) {
            accountHint = raw.slice(0, 40)
          } else {
            const m = (sidebar?.innerText || '').slice(-300).match(/用户\\d{4,}/)
            if (m) accountHint = m[0].slice(0, 40)
          }
        } catch {}
      }
      return { loggedIn, hasVerification, accountHint, href }
    })()`, timeoutMs, { userGesture: false })
      if (!snap || typeof snap.hasVerification !== 'boolean') {
        throw new Error('验证状态读取失败：返回值结构异常')
      }
      if (!isDoubaoChatUrl(snap.href)) {
        throw new Error('验证状态读取期间已离开豆包聊天页')
      }
      return snap
    } finally {
      session.close()
    }
  }

  /** 开一个新对话（避免污染用户正在聊的会话，同时彻底清理残留草稿与参考图）。 */
  async newChat() {
    const beforeUrl = String((await this.session.evaluate('location.href').catch(() => '')) || '')
    const isOnConv = /\/chat\/(?:local_)?\d+/.test(beforeUrl)
    // 若已停在 /chat/ 首页，直接清理可能残留的旧草稿与参考图（避免点「新对话」URL 不变白等 20s 且保留旧草稿）
    if (!isOnConv && /\/chat\/?(?:[?#].*)?$/.test(beforeUrl)) {
      const ready = await this.waitForComposer()
      const cleared = await this.clearComposer({ clearAttachments: true }).catch(() => null)
      if (!cleared || (cleared.remainingTextLen === 0 && cleared.remainingAttachments === 0)) {
        return ready
      }
      // 首页草稿/附件无法通过 DOM 清理时，强制刷新回干净的新对话页
      await this.session.send('Page.navigate', { url: DOUBAO_WEB_CHAT_URL }).catch(async () => {
        await this.session.evaluate(`location.href = ${JSON.stringify(DOUBAO_WEB_CHAT_URL)}`).catch(() => {})
      })
      await sleep(1200)
      const ready2 = await this.waitForComposer()
      await this.clearComposer({ clearAttachments: true }).catch(() => {})
      return ready2
    }

    const ensureCleanHomeComposer = async () => {
      const ready = await this.waitForComposer()
      const cleared = await this.clearComposer({ clearAttachments: true }).catch(() => null)
      if (cleared && (cleared.remainingTextLen > 0 || cleared.remainingAttachments > 0)) {
        await this.session.send('Page.navigate', { url: DOUBAO_WEB_CHAT_URL }).catch(async () => {
          await this.session.evaluate(`location.href = ${JSON.stringify(DOUBAO_WEB_CHAT_URL)}`).catch(() => {})
        })
        await sleep(1200)
        const r2 = await this.waitForComposer()
        await this.clearComposer({ clearAttachments: true }).catch(() => {})
        return r2
      }
      return ready
    }

    for (let attempt = 0; attempt < 2; attempt++) {
      const clicked = await this.session.evaluate(`(() => {
        const cands = [...document.querySelectorAll('div,a,button')].filter((el) => {
          const r = el.getBoundingClientRect()
          if (!(r.width > 0 && r.height > 0)) return false
          const t = (el.innerText || el.textContent || '').trim()
          return t === '新对话' || t.startsWith('新对话 ') || t.startsWith('新对话\\n')
        })
        if (!cands.length) return { ok: false, reason: 'no-button' }
        // 取最后一个：前面的可能是外层容器
        cands[cands.length - 1].click()
        return { ok: true }
      })()`)
      if (!clicked?.ok) {
        // 兜底：macOS 为 Cmd+Shift+K (modifiers=12)，Windows/Linux 为 Ctrl+Shift+K (modifiers=10)
        const mod = process.platform === 'darwin' ? 12 : 10
        await this.session.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'K', code: 'KeyK', windowsVirtualKeyCode: 75, modifiers: mod })
        await this.session.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'K', code: 'KeyK', windowsVirtualKeyCode: 75, modifiers: mod })
      }
      // 等 URL 真的换掉（豆包对话 URL 末尾带 conversation id）
      for (let i = 0; i < 25; i++) {
        await sleep(400)
        const st = await this.session.evaluate(`({ href: location.href })`).catch(() => null)
        if (st && st.href !== beforeUrl) return await ensureCleanHomeComposer()
      }
    }
    // 兜底：若 2 次点击/快捷键后仍停留在具体旧会话（如侧边栏收起导致未命中按钮），强制导航回干净的新对话页
    const curUrl = await this.session.evaluate('location.href').catch(() => '')
    if (/\/chat\/(?:local_)?\d+/.test(String(curUrl || ''))) {
      await this.session.send('Page.navigate', { url: DOUBAO_WEB_CHAT_URL }).catch(async () => {
        await this.session.evaluate(`location.href = ${JSON.stringify(DOUBAO_WEB_CHAT_URL)}`).catch(() => {})
      })
      for (let i = 0; i < 25; i++) {
        await sleep(400)
        const u = await this.session.evaluate('location.href').catch(() => '')
        if (u && !/\/chat\/(?:local_)?\d+/.test(String(u))) break
      }
    }
    return await ensureCleanHomeComposer()
  }

  /** 固定会话记录文件（项目局部路径，避免污染全局目录）。 */
  get sessionFile() {
    if (this._sessionFile) return this._sessionFile
    const home = process.env.USERPROFILE || process.env.HOME || '.'
    return path.join(home, '.dsh', 'doubao-session.json')
  }

  /** 当前页面对应的 conversation id。 */
  async currentConversationId() {
    const href = await this.session.evaluate('location.href').catch(() => '')
    const m = String(href || '').match(/\/chat\/(\d+)/)
    return m ? m[1] : null
  }

  async readSessionId() {
    try {
      const j = JSON.parse(fs.readFileSync(this.sessionFile, 'utf8'))
      return j && j.id ? String(j.id) : null
    } catch { return null }
  }

  async writeSessionId(id) {
    try {
      fs.mkdirSync(path.dirname(this.sessionFile), { recursive: true })
      fs.writeFileSync(this.sessionFile, JSON.stringify({ id: String(id), at: new Date().toISOString() }, null, 2))
    } catch { /* 写不进去就算了，不影响出图 */ }
  }

  /** 等待当前页面 URL 分配出 conversation id（不依赖 reuseSession，确保每次对话都能返回真实 ID）。 */
  async waitForConversationId(timeoutMs = 8000) {
    const deadline = Date.now() + timeoutMs
    while (Date.now() < deadline) {
      const id = await this.currentConversationId()
      if (id) return id
      await sleep(350)
    }
    return await this.currentConversationId()
  }

  /** 按 id 打开对话（优先直接点左侧栏 SPA 切换无整页刷新，兜底 Page.navigate 兼容 chrome:// 与 doubao://）。 */
  async openSessionById(id) {
    if (!id) return false
    const targetId = String(id).trim()
    const cur = await this.currentConversationId()
    if (cur === targetId) {
      return await this.waitForComposer(6000)
    }
    // 1) 优先在侧边栏直接点击目标会话本体（兼容桌面版 data-id 与网页版 data-conversation-id / a[href] / #conversation_<id>）
    const clicked = await this.session.evaluate(`(() => {
      const tid = ${JSON.stringify(targetId)}
      const item =
        document.querySelector('[data-testid="conversation-list-v2-item"][data-conversation-id="' + tid + '"]') ||
        document.querySelector('[data-testid="conversation-list-v2-item"][data-id="' + tid + '"]') ||
        document.getElementById('conversation_' + tid) ||
        document.querySelector('[data-testid="chat_list_wrapper"] a[href="/chat/' + tid + '"], [data-testid="flow_chat_sidebar"] a[href="/chat/' + tid + '"]')
      if (!item) return false
      try { item.scrollIntoView({ block: 'center' }) } catch {}
      const target = item.tagName === 'A' ? item : (item.closest('a') || item.querySelector('a') || item)
      target.click()
      return true
    })()`).catch(() => false)
    if (clicked) {
      const deadline = Date.now() + 4500
      while (Date.now() < deadline) {
        if ((await this.currentConversationId()) === targetId) {
          await sleep(600)
          return await this.waitForComposer(6000)
        }
        await sleep(250)
      }
    }
    // 2) 兜底直跳协议 URL（兼容网页版 https://www.doubao.com/chat/<id> 与客户端 doubao:// / chrome://）
    const curHref = await this.session.evaluate('location.href').catch(() => '')
    const target = String(curHref).startsWith('http')
      ? `https://www.doubao.com/chat/${targetId}`
      : `${String(curHref).startsWith('doubao://') ? 'doubao' : 'chrome'}://doubao-chat/chat/${targetId}`
    await this.session.send('Page.navigate', { url: target }).catch(() => {})
    const navDeadline = Date.now() + 7000
    while (Date.now() < navDeadline) {
      await sleep(350)
      if ((await this.currentConversationId()) === targetId) break
    }
    const now = await this.currentConversationId()
    if (now !== targetId) return false
    await sleep(800)
    return await this.waitForComposer(8000)
  }

  /** 读取左侧栏可见会话列表（兼容网页版 data-conversation-id / href 与桌面版 data-id）。 */
  async listConversations(limit = 20) {
    const curId = await this.currentConversationId()
    const rows = await this.session.evaluate(`(() => {
      const maxN = ${Number(limit) || 20}
      const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
      const extractId = (el) => {
        if (!el) return ''
        const direct = el.getAttribute('data-conversation-id') || el.getAttribute('data-id') || ''
        if (direct.trim()) return direct.trim()
        const parentId = el.parentElement?.getAttribute('id') || el.getAttribute('id') || ''
        const pm = parentId.match(/^conversation_(\\d{6,})$/)
        if (pm) return pm[1]
        const link = el.tagName === 'A' ? el : (el.closest('a') || el.querySelector('a'))
        const href = link?.getAttribute('href') || ''
        const hm = href.match(/\\/chat\\/(\\d{6,})(?:[/?#]|$)/)
        return hm ? hm[1] : ''
      }
      const extractTitle = (el) => {
        const raw = clean(el.innerText)
        if (raw) {
          // 防止网页版内置渐隐遮罩/无障碍副本导致同一标题重复拼接
          const firstLine = String(el.innerText || '')
            .split(/\\r?\\n/)
            .map((s) => clean(s))
            .find((s) => s.length > 0 && s !== '更多' && s !== '隐藏' && s !== '删除')
          return (firstLine || raw).slice(0, 80)
        }
        const titled = el.querySelector('[title]')?.getAttribute('title') || ''
        return clean(titled).slice(0, 80)
      }
      const primary = [...document.querySelectorAll('[data-testid="conversation-list-v2-item"]')]
      const fallback = primary.length
        ? []
        : [...document.querySelectorAll('[data-testid="chat_list_wrapper"] a[href*="/chat/"], [data-testid="flow_chat_sidebar"] a[href*="/chat/"]')]
      const out = []
      const seen = new Set()
      for (const el of [...primary, ...fallback]) {
        const id = extractId(el)
        if (!id || seen.has(id)) continue
        seen.add(id)
        const title = extractTitle(el)
        if (!title) continue
        out.push({ conversationId: id, title })
        if (out.length >= maxN) break
      }
      return out
    })()`).catch(() => [])
    return rows.map((r) => ({ ...r, active: r.conversationId === curId }))
  }

  /** 读取当前已打开对话的最近若干轮消息（供 Agent 回溯上下文、查看已生成视频或排查失败原因）。 */
  async readConversationHistory(lastTurns = 6) {
    const convId = await this.currentConversationId()
    const title = await this.getCurrentConversationTitle()
    const allVideos = await this.collectVideos({ preferUnwatermarked: true }).catch(() => [])
    const videosByMsgIdx = new Map()
    for (const v of allVideos) {
      const idx = Number(v.messageIndex)
      if (Number.isInteger(idx) && idx >= 0) {
        videosByMsgIdx.set(idx, (videosByMsgIdx.get(idx) || 0) + 1)
      }
    }
    const data = await this.session.evaluate(`(() => {
      const clean = (s) => (s || '').replace(/\\n{3,}/g, '\\n\\n').trim()
      const nodes = [...document.querySelectorAll('[data-testid="send_message"], [data-testid="receive_message"]')]
      const extractAssistantText = (el) => {
        const blocks = [...el.querySelectorAll('[data-testid="message_text_content"]')]
          .filter((b) => !b.closest('[data-testid="message_thinking"]'))
        if (blocks.length) {
          return clean(blocks.map((b) => b.innerText || '').join('\\n'))
        }
        const clone = el.cloneNode(true)
        for (const rm of clone.querySelectorAll('[data-testid="message_thinking"],[data-testid="message_action_bar"],button')) {
          rm.remove()
        }
        return clean(clone.innerText || '')
      }
      let receiveIdx = 0
      const messages = nodes.map((el) => {
        const tid = el.getAttribute('data-testid')
        const isUser = tid === 'send_message'
        const curReceiveIdx = isUser ? -1 : receiveIdx++
        const text = isUser ? clean(el.innerText || '') : extractAssistantText(el)
        const genImgs = [...el.querySelectorAll('img')].filter((i) => (i.currentSrc || i.src || '').includes('rc_gen_image')).length
        const refImgs = isUser ? [...el.querySelectorAll('img')].filter((i) => {
          const r = i.getBoundingClientRect()
          return r.width >= 24 && r.height >= 24
        }).length : 0
        const hasActionBar = !isUser && Boolean(el.querySelector('[data-testid="message_action_bar"]')?.getBoundingClientRect().width > 0)
        return { role: isUser ? 'user' : 'assistant', _receiveIdx: curReceiveIdx, text: text.slice(0, 1200), imageCount: isUser ? refImgs : genImgs, hasActionBar }
      })
      const maxItems = Math.max(2, (${Number(lastTurns) || 6}) * 2)
      return { totalMessages: messages.length, messages: messages.slice(-maxItems) }
    })()`).catch(() => ({ totalMessages: 0, messages: [] }))
    const messages = data.messages.map(({ _receiveIdx, ...m }) => ({
      ...m,
      videoCount: _receiveIdx >= 0 ? (videosByMsgIdx.get(_receiveIdx) || 0) : 0,
    }))
    const videoSummaries = allVideos.map((v) => ({
      videoId: v.videoId || '',
      creationId: v.creationId || '',
      width: v.width || 0,
      height: v.height || 0,
      durationSec: v.durationSec ?? null,
      unwatermarked: Boolean(v.unwatermarked),
      downloadName: v.downloadName || '',
      coverUrl: v.coverUrl || '',
    }))
    return {
      conversationId: convId,
      conversationTitle: title || videoSummaries[videoSummaries.length - 1]?.downloadName || '',
      totalMessages: data.totalMessages,
      messages,
      ...(videoSummaries.length ? { videoCount: videoSummaries.length, videos: videoSummaries } : {}),
    }
  }

  /**
   * 打开（或创建）固定的出图会话。
   *
   * 注意：豆包的新对话在**发出第一条消息后**才有 conversation id
   * （发消息前 URL 是 chrome://doubao-chat/chat，没有 id），
   * 所以这里只负责「导航到已保存的会话」或「开一个空白新对话」，
   * id 的落盘交给 generate/generateBatch 在 submit 之后做。
   * @returns {Promise<string|null>} 复用的会话 id（新开时为 null）
   */
  async ensureSession() {
    const saved = await this.readSessionId()
    if (saved && await this.openSessionById(saved)) return saved
    await this.exitProjectContext()
    await this.newChat()
    return null
  }

  /** 发完消息后把当前会话 id 记下来（下次就能直接跳回来）。 */
  async rememberSession() {
    if (!this.reuseSession) return null
    for (let i = 0; i < 12; i++) {
      const id = await this.currentConversationId()
      if (id) { await this.writeSessionId(id); return id }
      await sleep(400)
    }
    return null
  }

  /** 等输入框（ProseMirror）就绪。 */
  async waitForComposer(timeoutMs = 9000) {
    const deadline = Date.now() + timeoutMs
    while (Date.now() < deadline) {
      const ok = await this.session.evaluate(`(() => {
        const el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
        return !!(el && el.getBoundingClientRect().width > 0)
      })()`).catch(() => false)
      if (ok) return true
      await sleep(300)
    }
    return false
  }

  /** 在侧边栏里找项目行，返回它的位置；找不到返回 null。 */
  async findProjectRow() {
    return await this.session.evaluate(`(() => {
      const target = ${JSON.stringify(this.projectName)}
      const rows = [...document.querySelectorAll('[class*="project-row"]')]
      const row = rows.find((r) => (r.innerText || '').includes(target))
      if (!row) return null
      const b = row.getBoundingClientRect()
      if (b.width === 0) return null
      return { x: Math.round(b.left + 8), y: Math.round(b.top + b.height / 2), w: Math.round(b.width), h: Math.round(b.height) }
    })()`).catch(() => null)
  }

  /**
   * 确保豆包里存在 DSH 专属项目；没有就现场建一个。
   * 项目就是豆包侧边栏的「分类文件夹」——所有 DSH 发起的对话都往里塞。
   * @returns {Promise<boolean>} 项目是否就绪
   */
  async ensureProject() {
    if (await this.findProjectRow()) return true

    // hover「项目」分区，让「新建项目」按钮从 opacity-0 变成可点，然后点它
    const opened = await this.session.evaluate(`(() => {
      const h = [...document.querySelectorAll('div')].find((el) => el.getBoundingClientRect().width > 0 && (el.innerText || '').trim() === '项目')
      if (h) {
        const sec = h.closest('[role="button"]') || h.parentElement
        for (const t of ['mouseover', 'mouseenter', 'mousemove']) sec.dispatchEvent(new MouseEvent(t, { bubbles: true, view: window }))
      }
      const btn = document.querySelector('[aria-label="新建项目"]')
      if (btn) btn.click()
      return !!btn
    })()`)
    if (!opened) throw new Error('找不到「新建项目」按钮（豆包界面可能改版了）')
    await sleep(1400)

    const focused = await this.session.evaluate(`(() => {
      const vis = [...document.querySelectorAll('input, textarea')].filter((el) => {
        const r = el.getBoundingClientRect()
        return r.width > 40 && r.height > 16
      })
      const input = vis.find((el) => /项目名称|输入项目/i.test(el.getAttribute('placeholder') || '')) || vis[0]
      if (!input) return false
      input.focus()
      return true
    })()`)
    if (!focused) throw new Error('创建项目时没找到名称输入框（豆包界面可能改版了）')

    await this.session.send('Input.insertText', { text: this.projectName })
    await sleep(500)
    const created = await this.session.evaluate(`(() => {
      const btns = [...document.querySelectorAll('button')].filter((b) => {
        const r = b.getBoundingClientRect()
        return r.width > 0 && r.height > 0 && (b.innerText || '').trim() === '创建'
      })
      if (!btns.length) return false
      btns[btns.length - 1].click()
      return true
    })()`)
    if (!created) throw new Error('创建项目时没找到「创建」按钮')
    await sleep(2200)
    return Boolean(await this.findProjectRow())
  }

  /**
   * 回到普通空间（点侧边栏「主对话」）。
   * 豆包一旦处于项目上下文里，连「新对话」也会继承项目的工作台流程，
   * 所以关掉项目隔离时要先把上下文退出来。
   */
  async exitProjectContext() {
    const clicked = await this.session.evaluate(`(() => {
      const el = [...document.querySelectorAll('a,div,button')].find((x) => {
        const t = (x.innerText || '').trim()
        return t === '主对话' && x.getBoundingClientRect().width > 0
      })
      if (!el) return false
      el.click()
      return true
    })()`).catch(() => false)
    if (clicked) await sleep(1200)
    return clicked
  }

  /**
   * 模拟一次指针拖拽。豆包侧边栏用 dnd-kit（pointer 事件驱动），
   * 关键点：按下后要「立刻」移动超过 5px 激活阈值，否则会被识别成点击。
   */
  async dragByPointer(x1, y1, x2, y2) {
    const s = this.session
    const dx = x2 - x1
    const dy = y2 - y1
    const len = Math.hypot(dx, dy) || 1
    // 1) 先把鼠标挪到起点，触发 hover，让这一行进入稳定状态
    await s.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: x1, y: y1, button: 'none' })
    await sleep(220)
    // 2) 按下
    await s.send('Input.dispatchMouseEvent', { type: 'mousePressed', x: x1, y: y1, button: 'left', buttons: 1, clickCount: 1 })
    // 3) 第一跳直接 16px，越过 dnd-kit 的 distance 激活约束
    await s.send('Input.dispatchMouseEvent', {
      type: 'mouseMoved',
      x: Math.round(x1 + (dx / len) * 16),
      y: Math.round(y1 + (dy / len) * 16),
      button: 'left',
      buttons: 1,
    })
    await sleep(40)
    // 4) 快速走完剩下的路：拖太慢会触发 dnd-kit 的 auto-scroll，
    //    侧边栏一滚，项目行的落点就漂了。
    const steps = 8
    for (let i = 1; i <= steps; i++) {
      const t = i / steps
      await s.send('Input.dispatchMouseEvent', {
        type: 'mouseMoved',
        x: Math.round(x1 + dx * t),
        y: Math.round(y1 + dy * t),
        button: 'left',
        buttons: 1,
      })
      await sleep(28)
    }
    // 5) 在目标上停一下再松手，给 drop 留出判定时间
    await sleep(420)
    await s.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: x2, y: y2, button: 'left', buttons: 0, clickCount: 1 })
    await sleep(1800)
  }

  /** 等侧边栏布局静止（连续两次采样的对话行位置一致），刚出完图时很关键。 */
  async waitSidebarStable(timeoutMs = 7000) {
    const deadline = Date.now() + timeoutMs
    let prev = null
    while (Date.now() < deadline) {
      const sig = await this.session.evaluate(`(() => {
        const rows = [...document.querySelectorAll('[class*="conversation-item"]')].slice(0, 10)
        return rows.map((el) => {
          const r = el.getBoundingClientRect()
          return Math.round(r.top) + ':' + Math.round(r.height)
        }).join('|')
      })()`).catch(() => '')
      if (sig && sig === prev) return true
      prev = sig
      await sleep(320)
    }
    return false
  }

  /** 检查某个标题是不是已经在项目里、且不在「最近」里了。 */
  async isArchivedToProject(name) {
    const key = String(name).slice(0, 24)
    return await this.session.evaluate(`(() => {
      const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
      const key = ${JSON.stringify(key)}
      const headers = [...document.querySelectorAll('[class*="section-header"]')]
      const recent = headers.find((s) => clean(s.innerText) === '最近')
      const recentTop = recent ? recent.getBoundingClientRect().bottom : 1e9
      const proj = [...document.querySelectorAll('[class*="project-row"]')].find((r) => {
        const b = r.getBoundingClientRect()
        return b.width > 0 && (r.innerText || '').includes(${JSON.stringify(this.projectName)})
      })
      if (!proj) return false
      const projTop = proj.getBoundingClientRect().top
      let inProject = false
      let stillRecent = false
      for (const el of document.querySelectorAll('[class*="conversation-item"]')) {
        const r = el.getBoundingClientRect()
        if (!clean(el.innerText).includes(key)) continue
        if (r.top > projTop && r.top < recentTop) inProject = true
        else if (r.top >= recentTop) stillRecent = true
      }
      return inProject && !stillRecent
    })()`).catch(() => false)
  }

  /** 列出「最近」区里的对话标题（用来找出刚生成的那个）。 */
  async listRecentNames() {
    return await this.session.evaluate(`(() => {
      const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
      const headers = [...document.querySelectorAll('[class*="section-header"]')]
      const recent = headers.find((s) => clean(s.innerText) === '最近')
      const ry = recent ? recent.getBoundingClientRect().bottom : 0
      return [...document.querySelectorAll('[class*="conversation-item"]')]
        .filter((el) => {
          const r = el.getBoundingClientRect()
          return r.width > 0 && r.top > ry && clean(el.innerText)
        })
        .map((el) => clean(el.innerText).slice(0, 40))
    })()`).catch(() => [])
  }

  /**
   * 把「最近」里新出现的那个对话拖进 DSH 项目。
   *
   * 出图走普通对话（20 来秒），归档这一步靠拖拽（1 秒）。
   * 稳定性靠三件事：
   *   1. 拖之前等侧边栏布局静止（刚出完图时会插入新行、位置在变）
   *   2. 拖完校验「项目区有它 + 最近区没它」，不成立就重试（最多 3 次）
   *   3. 重试用 beforeNames 差集重新定位，不会越拖越偏
   *
   * @param {string[]} [beforeNames] 生成前的「最近」列表；用来精确找出这次新建的对话
   * @returns {Promise<string|null>} 被移动的对话标题
   */
  async moveLatestConversationToProject(beforeNames = []) {
    const before = new Set(beforeNames || [])

    // 1) 先等「刚生成的那条对话」真的出现在侧边栏里——它刚出来时列表还在长，
    //    此时去拖必然拖空。这一步比任何坐标校准都关键。
    let target = null
    for (let i = 0; i < 22; i++) {
      const names = await this.listRecentNames()
      const fresh = names.filter((n) => !before.has(n))
      if (fresh.length) { target = fresh[0]; break }
      await sleep(400)
    }
    if (!target) { console.error('[archive] 等不到新对话出现在「最近」'); return null }
    console.error('[archive] 目标对话:', target)

    // 2) 刚出完图界面还在刷新，先静一静；然后反复「拖最近区第一行 → 校验第一行变了」
    await sleep(2500)
    for (let attempt = 0; attempt < 4; attempt++) {
      await this.waitSidebarStable(attempt === 0 ? 4000 : 2500)
      // 源行贴到窗口底部（y > 700）时拖拽容易失手，先把它滚到视口中间
      const recentName = (await this.listRecentNames())[0] || ''
      if (recentName) {
        await this.session.evaluate(`(() => {
          const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
          const item = [...document.querySelectorAll('[class*="conversation-item"]')]
            .find((el) => clean(el.innerText).includes(${JSON.stringify(recentName.slice(0, 18))}))
          if (item) {
            const r = item.getBoundingClientRect()
            if (r.top > window.innerHeight * 0.82) item.scrollIntoView({ block: 'center' })
          }
          return true
        })()`).catch(() => {})
        await sleep(500)
      }
      const beforeFirst = (await this.listRecentNames())[0] || null
      const geo = await this.session.evaluate(`(() => {
        const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
        const H = window.innerHeight
        const headers = [...document.querySelectorAll('[class*="section-header"]')]
        const recent = headers.find((s) => clean(s.innerText) === '最近')
        const ry = recent ? recent.getBoundingClientRect().bottom : 0
        const rows = [...document.querySelectorAll('[class*="conversation-item"]')].filter((el) => {
          const r = el.getBoundingClientRect()
          return r.width > 0 && r.top >= 0 && r.bottom <= H && clean(el.innerText)
        })
        const item = rows.filter((el) => el.getBoundingClientRect().top > ry)[0] || rows[0]
        const proj = [...document.querySelectorAll('[class*="project-row"]')].find((r) => {
          const b = r.getBoundingClientRect()
          return b.width > 0 && (r.innerText || '').includes(${JSON.stringify(this.projectName)})
        })
        if (!item || !proj) return { ok: false, hasItem: !!item, hasProj: !!proj }
        const ir = item.getBoundingClientRect()
        const pr = proj.getBoundingClientRect()
        return {
          ok: true,
          name: clean(item.innerText).slice(0, 40),
          src: { x: Math.round(ir.left + ir.width / 2), y: Math.round(ir.top + ir.height / 2) },
          // 落点压在项目行的名字区域（避开最左的展开箭头和右侧按钮）
          dst: { x: Math.round(pr.left + 70), y: Math.round(pr.top + pr.height / 2) },
        }
      })()`).catch(() => null)
      if (!geo?.ok) { console.error('[archive] 定位失败:', JSON.stringify(geo)); return null }
      console.error('[archive] 尝试', attempt + 1, 'src=', JSON.stringify(geo.src), 'dst=', JSON.stringify(geo.dst), 'name=', geo.name)
      const countBefore = (await this.listRecentNames()).length
      await this.dragByPointer(geo.src.x, geo.src.y, geo.dst.x, geo.dst.y)
      await sleep(1000)
      // 校验：最近区少了一行 = 这一行被拖走了。
      // 用「数量减少」而不是「第一行变了」——批量模式下可能有好几个同名对话，
      // 拖走第一个后第一行标题不变，用标题判断会误判失败。
      const countAfter = (await this.listRecentNames()).length
      const moved = countAfter < countBefore
      console.error('[archive] 结果:', moved, '| 最近区', countBefore, '->', countAfter)
      if (moved) return geo.name || beforeFirst
      await sleep(1200 + attempt * 600)
    }
    return null
  }

  /** 读当前对话的标题（去掉「- 豆包」后缀并过滤首页默认占位标题）。 */
  async getCurrentConversationTitle() {
    const raw = await this.session.evaluate(`(() => String(document.title || ''))()`).catch(() => '')
    const cleaned = sanitizeConversationTitle(raw)
    if (cleaned) return cleaned
    // 若 document.title 尚未刷新，尝试从左侧栏当前高亮会话读取真实标题
    const curId = await this.currentConversationId().catch(() => null)
    if (!curId) return ''
    const sideTitle = await this.session.evaluate(`(() => {
      const tid = ${JSON.stringify(curId)}
      const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
      const item =
        document.querySelector('[data-testid="conversation-list-v2-item"][data-conversation-id="' + tid + '"]') ||
        document.querySelector('[data-testid="conversation-list-v2-item"][data-id="' + tid + '"]') ||
        document.getElementById('conversation_' + tid)
      if (!item) return ''
      const firstLine = String(item.innerText || '').split(/\\r?\\n/).map(clean).find((l) => l && l !== '更多' && l !== '隐藏' && l !== '删除')
      return firstLine || clean(item.querySelector('[title]')?.getAttribute('title') || '')
    })()`).catch(() => '')
    return sanitizeConversationTitle(sideTitle)
  }

  /**
   * 按标题把「最近」里的某个对话拖进项目。
   *
   * 比差集法可靠：批量模式下对话是跑之前就建好的，标题又是异步生成的，
   * 差集经常找不到；而「当前打开的对话标题」一定是对的（跑完就在这个对话里）。
   * @param {string} title
   * @returns {Promise<string|null>}
   */
  async archiveConversationByTitle(title) {
    if (!title) return null
    const key = title.slice(0, 24)
    // 先点开它，让目标对话成为「当前项」——实测当前项拖拽成功率明显更高
    try {
      await this.session.evaluate(`(() => {
        const key = ${JSON.stringify(key)}
        const row = [...document.querySelectorAll('[class*="conversation-item"]')].find((el) => {
          const r = el.getBoundingClientRect()
          return r.width > 0 && (el.innerText || '').includes(key)
        })
        if (!row) return false
        const btn = row.querySelector('button') || row
        btn.click()
        return true
      })()`)
    } catch { /* 点不到就继续 */ }
    await sleep(1800)
    for (let attempt = 0; attempt < 3; attempt++) {
      await this.waitSidebarStable(attempt === 0 ? 5000 : 3000)
      const geo = await this.session.evaluate(`(() => {
        const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
        const key = ${JSON.stringify(key)}
        const H = window.innerHeight
        const rows = [...document.querySelectorAll('[class*="conversation-item"]')].filter((el) => {
          const r = el.getBoundingClientRect()
          return r.width > 0 && r.top >= 0 && r.bottom <= H && clean(el.innerText).includes(key)
        })
        const item = rows[0]
        const proj = [...document.querySelectorAll('[class*="project-row"]')].find((r) => {
          const b = r.getBoundingClientRect()
          return b.width > 0 && (r.innerText || '').includes(${JSON.stringify(this.projectName)})
        })
        if (!item || !proj) return { ok: false, hasItem: !!item, hasProj: !!proj }
        const ir = item.getBoundingClientRect()
        const pr = proj.getBoundingClientRect()
        return {
          ok: true,
          name: clean(item.innerText).slice(0, 40),
          src: { x: Math.round(ir.left + ir.width / 2), y: Math.round(ir.top + ir.height / 2) },
          dst: { x: Math.round(pr.left + 70), y: Math.round(pr.top + pr.height / 2) },
        }
      })()`).catch(() => null)
      if (!geo?.ok) { console.error('[archive] 按标题定位失败:', JSON.stringify(geo)); return null }
      const countBefore = (await this.listRecentNames()).length
      await this.dragByPointer(geo.src.x, geo.src.y, geo.dst.x, geo.dst.y)
      await sleep(1000)
      const countAfter = (await this.listRecentNames()).length
      const moved = countAfter < countBefore
      console.error('[archive] 按标题归档:', moved, '|', geo.name, '| 最近区', countBefore, '->', countAfter)
      if (moved) return geo.name || title
      await sleep(1200 + attempt * 600)
    }
    return null
  }


  /**
   * 清掉豆包侧边栏「草稿」区里没用的草稿（失败的任务会在那里堆残留）。
   * @param {{matchText?: string}} [opts] 只删包含该片段的草稿（防止误删用户自己的草稿）
   * @returns {Promise<number>} 删掉几条
   */
  async deleteDrafts(opts = {}) {
    const matchText = typeof opts.matchText === 'string' ? opts.matchText.trim() : ''
    let total = 0
    for (let round = 0; round < 5; round++) {
      const n = await this.session.evaluate(`(() => {
        const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
        const match = ${JSON.stringify(matchText)}
        const headers = [...document.querySelectorAll('[class*="section-header"]')]
        const draft = headers.find((s) => clean(s.innerText) === '草稿')
        if (!draft) return 0
        const top = draft.getBoundingClientRect().bottom
        const next = headers.find((s) => {
          const t = clean(s.innerText)
          return (t === '置顶' || t === '项目' || t === '最近') && s.getBoundingClientRect().top > top
        })
        const limit = next ? next.getBoundingClientRect().top : top + 400
        const items = [...document.querySelectorAll('[class*="conversation-item"]')].filter((el) => {
          const r = el.getBoundingClientRect()
          if (!(r.width > 0 && r.top > top && r.top < limit)) return false
          if (match && !(el.innerText || '').includes(match)) return false
          return true
        })
        let n = 0
        for (const el of items) {
          const r = el.getBoundingClientRect()
          for (const t of ['mouseover', 'mouseenter', 'mousemove']) {
            el.dispatchEvent(new MouseEvent(t, { bubbles: true, clientX: r.left + 5, clientY: r.top + 5, view: window }))
          }
          const btn = el.querySelector('[aria-label="从对话列表删除"]')
          if (btn) { btn.click(); n++ }
        }
        return n
      })()`).catch(() => 0)
      total += n
      if (!n) break
      await sleep(900)
      // 可能的二次确认
      await this.session.evaluate(`(() => {
        const b = [...document.querySelectorAll('button')].find((x) => /^(删除|确认|确定)$/.test((x.innerText || '').trim()) && x.getBoundingClientRect().width > 0)
        if (b) b.click()
        return !!b
      })()`).catch(() => false)
      await sleep(600)
    }
    return total
  }

  /**
   * 在 DSH 专属项目里开新对话。
   * 对话会挂在项目下，用户的「最近」列表不会被一堆生图任务刷屏。
   * @returns {Promise<boolean>} 是否成功在项目内开了对话
   */
  async newChatInProject() {
    await this.ensureProject()
    // 先关掉可能残留的弹层/菜单，免得挡住点击
    for (const type of ['keyDown', 'keyUp']) {
      await this.session.send('Input.dispatchKeyEvent', { type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 }).catch(() => {})
    }
    await sleep(300)
    const clicked = await this.session.evaluate(`(() => {
      const target = ${JSON.stringify(this.projectName)}
      const rows = [...document.querySelectorAll('[class*="project-row"]')]
      const row = rows.find((r) => (r.innerText || '').includes(target))
      if (!row) return { ok: false, reason: 'no-row' }
      const b = row.getBoundingClientRect()
      // 行内按钮默认 opacity-0 + pointer-events-none，先派发 hover 让它们可点
      for (const t of ['mouseover', 'mouseenter', 'mousemove']) {
        row.dispatchEvent(new MouseEvent(t, { bubbles: true, clientX: b.left + 8, clientY: b.top + 8, view: window }))
      }
      const btn = row.querySelector('[aria-label="新对话"]')
      if (!btn) return { ok: false, reason: 'no-new-chat-btn' }
      btn.click()
      return { ok: true }
    })()`)
    if (!clicked?.ok) {
      // 兜底：没有项目内按钮就退回普通新对话，至少别把图生成到别的会话里
      await this.newChat()
      return false
    }
    await sleep(1800)
    return await this.waitForComposer()
  }

  /**
   * 彻底清空豆包输入框中的旧草稿文本，以及可选清理残留的参考图附件卡。
   * 兼容后台隐藏 WKWebView（execCommand 可能静默失效），优先使用 ProseMirror 事务与附件官方删除按钮。
   */
  async clearComposer({ clearAttachments = true } = {}) {
    const clearTextOnce = async () => await this.session.evaluate(`(() => {
      const el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
      if (!el) return { hasEditor: false, len: 0 }
      const readLen = () => Math.max((el.innerText || '').trim().length, (el.textContent || '').trim().length)
      if (readLen() === 0) return { hasEditor: true, len: 0 }
      try { el.focus() } catch {}
      // 1) ProseMirror 原生事务清空（隐藏 WKWebView 下最可靠）
      try {
        const view = el.pmViewDesc?.view || el.editor?.view
        if (view && view.state && typeof view.dispatch === 'function' && view.state.doc?.content?.size > 0) {
          view.dispatch(view.state.tr.delete(0, view.state.doc.content.size))
        }
      } catch {}
      if (readLen() === 0) return { hasEditor: true, len: 0 }
      // 2) 全选 + execCommand('delete')
      try {
        const sel = window.getSelection()
        const range = document.createRange()
        range.selectNodeContents(el)
        sel.removeAllRanges()
        sel.addRange(range)
        document.execCommand('delete', false, null)
      } catch {}
      return { hasEditor: true, len: readLen() }
    })()`).catch(() => ({ hasEditor: false, len: 0 }))

    let tRes = await clearTextOnce()
    if (tRes.hasEditor && tRes.len > 0) {
      // 3) 合成快捷键 Cmd/Ctrl+A + Backspace 兜底
      const selectAllMod = process.platform === 'darwin' ? 4 : 2
      await this.session.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'a', code: 'KeyA', modifiers: selectAllMod, windowsVirtualKeyCode: 65 }).catch(() => {})
      await this.session.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'a', code: 'KeyA', modifiers: selectAllMod, windowsVirtualKeyCode: 65 }).catch(() => {})
      await this.session.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Backspace', code: 'Backspace', windowsVirtualKeyCode: 8 }).catch(() => {})
      await this.session.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Backspace', code: 'Backspace', windowsVirtualKeyCode: 8 }).catch(() => {})
      await sleep(120)
      // 4) 若仍残留（例如冷启动隐藏态 FocusController 未激活），直接清空 DOM 并派发 input 事件同步 Tiptap
      tRes = await this.session.evaluate(`(() => {
        const el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
        if (!el) return { hasEditor: false, len: 0 }
        const readLen = () => Math.max((el.innerText || '').trim().length, (el.textContent || '').trim().length)
        if (readLen() > 0) {
          try {
            const sel = window.getSelection()
            const range = document.createRange()
            range.selectNodeContents(el)
            sel.removeAllRanges()
            sel.addRange(range)
            el.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, cancelable: true, composed: true, inputType: 'deleteContentBackward' }))
          } catch {}
          if (readLen() > 0) {
            el.innerHTML = '<p><br class="ProseMirror-trailingBreak"></p>'
            el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, inputType: 'deleteContentBackward' }))
          }
        }
        return { hasEditor: true, len: readLen() }
      })()`).catch(() => tRes)
    }

    let removedAttachments = 0
    let remainingAttachments = 0
    const countCardsExpr = `document.querySelectorAll('[data-testid="attachment-image-card"]').length`
    if (clearAttachments) {
      for (let i = 0; i < 16; i++) {
        const rm = await this.session.evaluate(`(() => {
          const cards = [...document.querySelectorAll('[data-testid="attachment-image-card"]')]
          if (!cards.length) return { count: 0, clicked: false }
          const card = cards[0]
          const r = card.getBoundingClientRect()
          for (const t of ['pointerover', 'mouseover', 'mouseenter']) {
            try { card.dispatchEvent(new MouseEvent(t, { bubbles: true, clientX: r.left + 8, clientY: r.top + 8, view: window })) } catch {}
          }
          const delBtn = card.querySelector('[data-testid="attachment-delete-btn"], [aria-label="delete"], [aria-label*="删除"], [aria-label*="移除"]')
          if (delBtn) {
            const br = delBtn.getBoundingClientRect()
            const cx = br.width > 0 ? br.left + br.width / 2 : r.right - 4
            const cy = br.height > 0 ? br.top + br.height / 2 : r.top + 4
            const ev = { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, button: 0, view: window }
            try { delBtn.dispatchEvent(new PointerEvent('pointerdown', { ...ev, pointerId: 1, pointerType: 'mouse', isPrimary: true })) } catch {}
            try { delBtn.dispatchEvent(new MouseEvent('mousedown', ev)) } catch {}
            try { delBtn.dispatchEvent(new PointerEvent('pointerup', { ...ev, pointerId: 1, pointerType: 'mouse', isPrimary: true })) } catch {}
            try { delBtn.dispatchEvent(new MouseEvent('mouseup', ev)) } catch {}
            try { delBtn.dispatchEvent(new MouseEvent('click', { ...ev, detail: 1 })) } catch {}
            if (typeof delBtn.click === 'function') {
              try { delBtn.click() } catch {}
            }
            return { count: cards.length, clicked: true, via: 'dom' }
          }
          // 兜底：调用附件卡 React Fiber 的 onDelete 回调
          try {
            const fk = Object.keys(card).find((k) => k.includes('Fiber'))
            let f = fk ? card[fk] : null
            for (let d = 0; d < 8 && f; d++, f = f.return) {
              const fn = f.memoizedProps?.onDelete || f.memoizedProps?.onRemove
              if (typeof fn === 'function') {
                fn()
                return { count: cards.length, clicked: true, via: 'fiber' }
              }
            }
          } catch {}
          return { count: cards.length, clicked: false }
        })()`).catch(() => ({ count: 0, clicked: false }))
        if (rm.count === 0) {
          remainingAttachments = 0
          break
        }
        if (!rm.clicked) {
          remainingAttachments = rm.count
          break
        }
        removedAttachments++
        await sleep(160)
        remainingAttachments = await this.session.evaluate(countCardsExpr).catch(() => 0)
        if (remainingAttachments === 0) break
        // 若 DOM 点击未移除（例如 SVG 事件被拦截），兜底调用一次 Fiber onDelete
        if (remainingAttachments >= rm.count) {
          await this.session.evaluate(`(() => {
            const card = document.querySelector('[data-testid="attachment-image-card"]')
            if (!card) return false
            const fk = Object.keys(card).find((k) => k.includes('Fiber'))
            let f = fk ? card[fk] : null
            for (let d = 0; d < 8 && f; d++, f = f.return) {
              const fn = f.memoizedProps?.onDelete || f.memoizedProps?.onRemove
              if (typeof fn === 'function') { fn(); return true }
            }
            return false
          })()`).catch(() => false)
          await sleep(160)
          remainingAttachments = await this.session.evaluate(countCardsExpr).catch(() => 0)
          if (remainingAttachments >= rm.count) break
        }
      }
    } else {
      remainingAttachments = await this.session.evaluate(countCardsExpr).catch(() => 0)
    }

    return {
      remainingTextLen: tRes.len || 0,
      removedAttachments,
      remainingAttachments,
    }
  }

  /** 把文字写进输入框（先彻底清空旧草稿，绝不把新提示词追加拼接到旧草稿末尾）。 */
  async type(text) {
    const str = String(text ?? '')
    const hasInput = await this.session.evaluate(`Boolean(document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]'))`).catch(() => false)
    if (!hasInput) throw new Error('找不到豆包输入框（可能页面结构变了，或豆包没停在聊天页）')
    // 清空旧草稿文本，保留刚刚 attachImages 挂载的参考图
    await this.clearComposer({ clearAttachments: false })
    await this.session.evaluate(`(() => {
      const el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
      if (!el) return false
      el.focus()
      const sel = window.getSelection()
      const range = document.createRange()
      range.selectNodeContents(el)
      range.collapse(false)
      sel.removeAllRanges()
      sel.addRange(range)
      return true
    })()`)
    // insertText 会触发 ProseMirror 的 beforeinput，比直接改 innerText 可靠
    await this.session.send('Input.insertText', { text: str })
    await sleep(320)
    // 若冷启动隐藏 WKWebView 下 insertText 未写入 ProseMirror，使用原生事务兜底同步
    if (str.trim().length > 0) {
      await this.session.evaluate(`(() => {
        const textVal = ${JSON.stringify(str)}
        const el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
        if (!el) return false
        const len = Math.max((el.innerText || '').trim().length, (el.textContent || '').trim().length)
        if (len > 0) return true
        try {
          const view = el.pmViewDesc?.view || el.editor?.view
          if (view && view.state && typeof view.dispatch === 'function') {
            view.dispatch(view.state.tr.insertText(textVal, 0, view.state.doc.content.size))
            return true
          }
        } catch {}
        return false
      })()`).catch(() => false)
      await sleep(220)
    }
    return true
  }

  /** 读取输入框、附件上传状态与发送按钮的实时状态（兼容后台隐藏 WKWebView）。 */
  async getComposerSendState({ requireButton = true } = {}) {
    return await this.session.evaluate(`(() => {
      const mustHaveBtn = ${JSON.stringify(Boolean(requireButton))}
      const composer = document.querySelector('[data-testid="chat_input"]') || document.body
      const ed = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
      const textLen = ed ? Math.max((ed.innerText || '').trim().length, (ed.textContent || '').trim().length) : 0
      const cards = [...document.querySelectorAll('[data-testid="attachment-image-card"]')]
      let uploadingCards = 0
      let failedCards = 0
      for (const card of cards) {
        try {
          const fk = Object.keys(card).find((k) => k.includes('Fiber'))
          let f = fk ? card[fk] : null
          for (let d = 0; d < 6 && f; d++, f = f.return) {
            const mp = f.memoizedProps
            if (mp && ('status' in mp || 'progressPercent' in mp)) {
              const st = String(mp.status || '')
              const pct = mp.progressPercent
              if (/fail|error|reject|invalid/i.test(st)) {
                failedCards++
              } else if (/upload|load|pend|process|init|wait/i.test(st) || (typeof pct === 'number' && pct >= 0 && pct < 100)) {
                uploadingCards++
              }
              break
            }
          }
        } catch {}
      }
      const btn = document.querySelector('[data-testid="chat_input_send_button"], #flow-end-msg-send, button[data-chat-action="send"]')
      const br = btn ? btn.getBoundingClientRect() : null
      const hasBtn = Boolean(btn && br && br.width > 0 && br.height > 0)
      let disableToSend = false
      if (btn) {
        try {
          const fk = Object.keys(btn).find((k) => k.includes('Fiber'))
          let f = fk ? btn[fk] : null
          for (let d = 0; d < 10 && f; d++, f = f.return) {
            if (f.memoizedProps && f.memoizedProps.disableToSend === true) {
              disableToSend = true
              break
            }
          }
        } catch {}
      }
      const hasContent = textLen > 0 || cards.length > 0
      const btnDisabledAttr = Boolean(
        btn && (
          btn.disabled ||
          btn.getAttribute('aria-disabled') === 'true' ||
          btn.getAttribute('aria-busy') === 'true' ||
          /disabled/i.test(String(btn.className || '')) ||
          disableToSend
        )
      )
      const disabled = hasBtn ? btnDisabledAttr : (mustHaveBtn && hasContent)
      const spinners = [...composer.querySelectorAll('[class*="loading"],[class*="Loading"],[class*="spinner"],[class*="Spinner"],[class*="progress"],[role="progressbar"],[aria-busy="true"]')]
        .filter((el) => {
          const r = el.getBoundingClientRect()
          return r.width > 4 && r.height > 4
        }).length
      const composerText = (composer.innerText || '') + ' ' + (composer.textContent || '')
      const uploadingText = /上传中|解析中|加载中/.test(composerText)
      const breakBtn = document.querySelector('[data-testid="chat_input_local_break_button"]')
      const isGenerating = Boolean(breakBtn && breakBtn.getBoundingClientRect().width > 0)
      const sendCount = document.querySelectorAll('[data-testid="send_message"]').length
      const toast = [...document.querySelectorAll('[class*="toast"],[class*="Toast"],[class*="notice"],[role="alert"]')]
        .map((e) => (e.innerText || e.textContent || '').replace(/\\s+/g, ' ').trim())
        .find((t) => /正在上传|上传中|不能小于|小于\\s*40|上传失败|格式不支持|文件过大|不支持该格式|超出.*限制|最多上传|字数.*超|内容过长|操作太频繁|请求过于频繁|发送太快|发送过于频繁|触发限流|访问频繁|额度不足|次数已用完|安全验证|人机验证/.test(t)) || ''
      const ready = !disabled && uploadingCards === 0 && failedCards === 0 && spinners === 0 && !uploadingText
      return {
        href: location.href || '',
        hidden: Boolean(document.hidden),
        hasEditor: Boolean(ed),
        textLen,
        cardCount: cards.length,
        uploadingCards,
        failedCards,
        hasBtn,
        btnX: hasBtn ? Math.round(br.left + br.width / 2) : 0,
        btnY: hasBtn ? Math.round(br.top + br.height / 2) : 0,
        disabled,
        disableToSend,
        spinners,
        uploadingText,
        isGenerating,
        sendCount,
        toast,
        ready,
      }
    })()`).catch(() => null)
  }

  /** 发完消息前确认参考图已全部上传完成、发送按钮已渲染且处于可点击状态。 */
  async waitForSendReady(timeoutMs = 25000, { requireButton = true, pollIntervalMs = 300 } = {}) {
    const deadline = Date.now() + timeoutMs
    while (Date.now() < deadline) {
      const st = await this.getComposerSendState({ requireButton })
      if (!st) return false
      if (st.failedCards > 0) return false
      if (st.isGenerating) return true
      if (st.ready) return true
      await sleep(pollIntervalMs)
    }
    return false
  }

  /**
   * 可靠发送消息并校验是否真正发出（彻底避免隐藏 WKWebView 静默吞发送导致干等 180s TIMEOUT 与草稿叠加）。
   * 递进策略：按钮完整 Pointer/Mouse+click → CDP 坐标点击 → Enter 快捷键 → 再次等待上传就绪后重试点击。
   * 若发送期间弹出安全验证弹窗，立即只读中止并抛出 VERIFICATION_REQUIRED（绝不点击或绕过验证）。
   */
  async submit(options = {}) {
    const {
      readyTimeoutMs = 15000,
      retryReadyMs = 10000,
      settleWaitMs = 950,
      pollIntervalMs = 190,
      throwOnFailure = true,
    } = options
    const startedAt = Date.now()
    const before = await this.getComposerSendState({ requireButton: false })
    if (!before) return { ok: false, reason: 'state_unavailable' }
    if (before.textLen === 0 && before.cardCount === 0) {
      return { ok: true, skipped: 'empty' }
    }
    const beforeOnHome = !/\/chat\/(?:local_)?\d+/.test(String(before.href || ''))

    const classifySendToast = (toast) => {
      const t = String(toast || '').trim()
      if (!t) return null
      if (/安全验证|人机验证|拖动滑块|验证你是真人/.test(t)) {
        return { code: 'VERIFICATION_REQUIRED', retryable: false, msg: `豆包弹出安全验证，请前台手动完成验证: ${t}` }
      }
      if (/操作太频繁|请求过于频繁|发送太快|发送过于频繁|触发限流|访问频繁/.test(t)) {
        return { code: 'RATE_LIMITED', retryable: true, msg: `豆包发送频率受限: ${t}` }
      }
      if (/额度不足|次数已用完/.test(t)) {
        return { code: 'QUOTA_EXHAUSTED', retryable: true, msg: `豆包账号额度不足: ${t}` }
      }
      if (/不能小于|小于\s*40|上传失败|格式不支持|文件过大|不支持该格式|超出.*限制|最多上传/.test(t)) {
        return { code: 'UPLOAD_REJECTED', retryable: false, msg: `豆包拒绝发送附件: ${t}` }
      }
      if (/字数.*超|内容过长/.test(t)) {
        return { code: 'INVALID_ARGUMENT', retryable: false, msg: `提示词长度超出豆包限制: ${t}` }
      }
      return null
    }

    const throwCoded = (code, message, retryable = true, extra = {}) => {
      const err = new Error(message)
      err.errorCode = code
      err.retryable = retryable
      Object.assign(err, extra)
      throw err
    }

    const checkSubmitted = async () => {
      if (await this.detectVerificationChallenge()) {
        throwCoded('VERIFICATION_REQUIRED', '发送消息时触发豆包安全验证，请前台手动完成验证（绝不自动绕过）', false)
      }
      const cur = await this.getComposerSendState({ requireButton: true })
      if (!cur) return { sent: false, state: null }
      const fatalToast = classifySendToast(cur.toast)
      if (fatalToast) {
        throwCoded(fatalToast.code, fatalToast.msg, fatalToast.retryable, { toast: cur.toast })
      }
      if (cur.failedCards > 0) {
        throwCoded('UPLOAD_REJECTED', '参考图上传失败，豆包无法发送该消息', false, { failedCards: cur.failedCards })
      }
      const nowOnConv = /\/chat\/(?:local_)?\d+/.test(String(cur.href || ''))
      const clearedText = before.textLen > 0 && cur.textLen === 0 && cur.cardCount === 0
      const clearedCardsOnly = before.textLen === 0 && before.cardCount > 0 && cur.cardCount === 0
      const sent =
        cur.sendCount > before.sendCount ||
        cur.isGenerating ||
        (beforeOnHome && nowOnConv) ||
        clearedText ||
        clearedCardsOnly
      return { sent, state: cur }
    }

    const waitUntilSubmitted = async (waitMs) => {
      const end = Date.now() + waitMs
      let last = null
      while (true) {
        const chk = await checkSubmitted()
        last = chk.state
        if (chk.sent) return { sent: true, state: last }
        if (Date.now() >= end) return { sent: false, state: last }
        await sleep(Math.min(pollIntervalMs, Math.max(5, end - Date.now())))
      }
    }

    const domClickSendBtn = async ({ allowFiberFallback = false } = {}) => {
      return await this.session.evaluate(`(() => {
        const btn = document.querySelector('[data-testid="chat_input_send_button"], #flow-end-msg-send, button[data-chat-action="send"]')
        if (!btn) return { clicked: false, reason: 'no_btn' }
        const r = btn.getBoundingClientRect()
        if (r.width <= 0 || r.height <= 0) return { clicked: false, reason: 'hidden_btn' }
        let disableToSend = false
        let onClickSendButton = null
        try {
          const fk = Object.keys(btn).find((k) => k.includes('Fiber'))
          let f = fk ? btn[fk] : null
          for (let d = 0; d < 10 && f; d++, f = f.return) {
            const mp = f.memoizedProps
            if (mp && mp.disableToSend === true) disableToSend = true
            if (!onClickSendButton && typeof mp?.onClickSendButton === 'function') {
              onClickSendButton = mp.onClickSendButton
            }
          }
        } catch {}
        if (btn.disabled || btn.getAttribute('aria-disabled') === 'true' || btn.getAttribute('aria-busy') === 'true' || disableToSend) {
          return { clicked: false, reason: 'disabled', disableToSend }
        }
        if (${JSON.stringify(Boolean(allowFiberFallback))} && onClickSendButton) {
          try { onClickSendButton(); return { clicked: true, via: 'fiber' } } catch {}
        }
        const cx = r.left + r.width / 2
        const cy = r.top + r.height / 2
        const ev = { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, screenX: cx, screenY: cy, button: 0, view: window }
        try { btn.dispatchEvent(new PointerEvent('pointerdown', { ...ev, buttons: 1, pointerId: 1, pointerType: 'mouse', isPrimary: true })) } catch {}
        try { btn.dispatchEvent(new MouseEvent('mousedown', { ...ev, buttons: 1 })) } catch {}
        try { btn.focus() } catch {}
        try { btn.dispatchEvent(new PointerEvent('pointerup', { ...ev, buttons: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true })) } catch {}
        try { btn.dispatchEvent(new MouseEvent('mouseup', { ...ev, buttons: 0 })) } catch {}
        btn.click()
        return { clicked: true, via: 'dom_click' }
      })()`).catch(() => ({ clicked: false, reason: 'eval_error' }))
    }

    const wakeEditorIfNoBtn = async (st) => {
      if (!st || st.hasBtn || st.textLen === 0) return
      await this.session.evaluate(`(() => {
        const el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
        if (!el) return false
        try { el.focus() } catch {}
        el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, inputType: 'insertText', data: '' }))
        return true
      })()`).catch(() => false)
      await sleep(Math.min(250, Math.max(10, pollIntervalMs)))
    }

    const readyPoll = Math.min(300, Math.max(5, pollIntervalMs))
    // 先等待附件上传完成且发送按钮渲染解锁
    await this.waitForSendReady(readyTimeoutMs, { requireButton: true, pollIntervalMs: readyPoll })
    let curChk = await checkSubmitted()
    if (curChk.sent) return { ok: true, method: 'already_sent', elapsedMs: Date.now() - startedAt }
    await wakeEditorIfNoBtn(curChk.state)

    // 第 1 轮：完整 Pointer/Mouse 序列 + button.click()（避免 Enter 在隐藏态误插空段落）
    const c1 = await domClickSendBtn()
    if (c1?.clicked) {
      const w1 = await waitUntilSubmitted(settleWaitMs)
      if (w1.sent) return { ok: true, method: 'button_dom_click', elapsedMs: Date.now() - startedAt }
      curChk = w1
    } else {
      curChk = await checkSubmitted()
      if (curChk.sent) return { ok: true, method: 'already_sent', elapsedMs: Date.now() - startedAt }
    }

    // 第 2 轮：CDP 坐标点击发送按钮
    if (curChk.state?.hasBtn && !curChk.state?.disabled) {
      const { btnX, btnY } = curChk.state
      await this.session.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: btnX, y: btnY, button: 'none' }).catch(() => {})
      await this.session.send('Input.dispatchMouseEvent', { type: 'mousePressed', x: btnX, y: btnY, button: 'left', buttons: 1, clickCount: 1 }).catch(() => {})
      await this.session.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: btnX, y: btnY, button: 'left', buttons: 0, clickCount: 1 }).catch(() => {})
      const w2 = await waitUntilSubmitted(settleWaitMs)
      if (w2.sent) return { ok: true, method: 'button_cdp_mouse', elapsedMs: Date.now() - startedAt }
      curChk = w2
    }

    // 第 3 轮：聚焦输入框派发 Enter 快捷键
    await this.session.evaluate(`(() => { const el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]'); if (el) el.focus(); })()`).catch(() => {})
    for (const type of ['keyDown', 'keyUp']) {
      await this.session.send('Input.dispatchKeyEvent', {
        type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13,
      }).catch(() => {})
    }
    const w3 = await waitUntilSubmitted(settleWaitMs)
    if (w3.sent) return { ok: true, method: 'enter_key', elapsedMs: Date.now() - startedAt }

    // 第 4 轮：再等待一次大图后台上传解锁，尝试按钮点击 + Fiber onClickSendButton 兜底
    await this.waitForSendReady(retryReadyMs, { requireButton: true, pollIntervalMs: readyPoll })
    const pre4 = await checkSubmitted()
    if (pre4.sent) return { ok: true, method: 'delayed_after_enter', elapsedMs: Date.now() - startedAt }
    await wakeEditorIfNoBtn(pre4.state)

    const c4 = await domClickSendBtn()
    if (c4?.clicked) {
      const w4a = await waitUntilSubmitted(Math.max(pollIntervalMs * 2, Math.round(settleWaitMs * 0.7)))
      if (w4a.sent) return { ok: true, method: 'retry_dom_click', elapsedMs: Date.now() - startedAt }
    }
    const c4f = await domClickSendBtn({ allowFiberFallback: true })
    const finalChk = await waitUntilSubmitted(Math.max(settleWaitMs, pollIntervalMs * 3))
    if (finalChk.sent) {
      return { ok: true, method: c4f?.via === 'fiber' ? 'fiber_on_send' : 'retry_final', elapsedMs: Date.now() - startedAt }
    }

    const s = finalChk.state || {}
    const diag = [
      `btn=${s.hasBtn ? (s.disabled ? 'disabled' : 'enabled') : 'missing'}`,
      s.disableToSend ? 'disableToSend=true' : '',
      s.uploadingCards > 0 ? `uploadingCards=${s.uploadingCards}` : '',
      s.spinners > 0 ? `spinners=${s.spinners}` : '',
      s.uploadingText ? 'uploadingText=true' : '',
      `textLen=${s.textLen ?? '?'}`,
      `cards=${s.cardCount ?? '?'}`,
      `hidden=${Boolean(s.hidden)}`,
      s.toast ? `toast=${s.toast}` : '',
    ].filter(Boolean).join(', ')
    const msg = `豆包消息未能成功发送（已自动重试 4 轮并核验未发出，${diag}；非账号故障，未触发冷却）`
    if (throwOnFailure) {
      throwCoded('SEND_FAILED', msg, true, { diagnostics: s })
    }
    return { ok: false, errorCode: 'SEND_FAILED', error: msg, diagnostics: s }
  }

  /** 读取当前聊天流里的语义化轮次快照（消息数、生成状态、完整助手回复、操作栏落地状态、错误提示）。 */
  async getTurnSnapshot() {
    return await this.session.evaluate(`(() => {
      const clean = (s) => (s || '').replace(/\\n{3,}/g, '\\n\\n').trim()
      const receives = [...document.querySelectorAll('[data-testid="receive_message"]')]
      const sends = [...document.querySelectorAll('[data-testid="send_message"]')]
      const last = receives.length ? receives[receives.length - 1] : null
      const breakBtn = document.querySelector('[data-testid="chat_input_local_break_button"]')
      const isGenerating = !!(breakBtn && breakBtn.getBoundingClientRect().width > 0)

      let latestReply = ''
      let hasActionBar = false
      let hasImageContent = false
      let hasLoadedGenImage = false
      let hasImageSkeleton = false
      let hasVideoPending = false
      let hasVideoConfirmPrompt = false

      if (last) {
        const bar = last.querySelector('[data-testid="message_action_bar"]')
        hasActionBar = !!(bar && bar.getBoundingClientRect().width > 0)

        const blocks = [...last.querySelectorAll('[data-testid="message_text_content"]')]
          .filter((b) => !b.closest('[data-testid="message_thinking"]'))
        if (blocks.length) {
          latestReply = clean(blocks.map((b) => b.innerText || b.textContent || '').join('\\n'))
        } else {
          const clone = last.cloneNode(true)
          for (const rm of clone.querySelectorAll('[data-testid="message_thinking"],[data-testid="message_action_bar"],button')) {
            rm.remove()
          }
          latestReply = clean(clone.innerText || clone.textContent || '')
        }

        hasImageContent = Boolean(last.querySelector('[data-testid="message_image_content"]'))
        hasLoadedGenImage = [...last.querySelectorAll('img')].some((img) => {
          const u = img.currentSrc || img.src || ''
          const r = img.getBoundingClientRect()
          return u.includes('rc_gen_image') && r.width >= 60 && r.height >= 60
        })
        const lastRawText = last.innerText || last.textContent || ''
        hasImageSkeleton = !hasLoadedGenImage && (
          hasImageContent || /正在生成图片|图片生成中|正在绘制|绘制中|正在画/.test(lastRawText)
        )
        const compactReply = (latestReply || lastRawText).replace(/\\s+/g, ' ').trim()
        hasVideoConfirmPrompt = /视频生成参数确认|确认后我再开始生成视频|确认以上参数后.*生成|是否确认.*生成视频|确认无误后.*开始生成/.test(compactReply)
        hasVideoPending = !hasVideoConfirmPrompt && (
          /大约需要\\s*\\d+(?:\\s*[-–~～到至]\\s*\\d+)?\\s*分钟|视频生成好后.*(?:主动发送|发给你|通知)|正在(?:为你)?生成.*视频|视频生成中|视频排队|已开始生成视频|视频制作中|生成完成后.*主动发送/.test(compactReply) ||
          Boolean(last.querySelector('[data-testid*="video_loading"],[data-testid*="video_generating"]'))
        )
      }

      const toastEls = [...document.querySelectorAll('[class*="toast"],[class*="Toast"],[class*="notice"],[role="alert"]')]
      const toastError = toastEls
        .map((e) => (e.innerText || e.textContent || '').replace(/\\s+/g, ' ').trim())
        .find((t) => /不能小于|小于\\s*40|图片尺寸.*小于|上传失败|格式不支持|文件过大|额度不足|次数已用完|操作太频繁|请求过于频繁|发送太快|触发限流|访问频繁|安全验证|人机验证/.test(t)) || ''

      const isVisBox = (el, minW, minH) => {
        if (!el) return false
        const st = getComputedStyle(el)
        if (st.display === 'none' || st.visibility === 'hidden' || Number(st.opacity) === 0) return false
        const r = el.getBoundingClientRect()
        return r.width >= minW && r.height >= minH && r.bottom > 0 && r.right > 0
      }
      let hasVerification = false
      for (const el of document.querySelectorAll('iframe[src*="captcha"],iframe[src*="verify"],[id*="captcha" i],[class*="captcha" i],[class*="secsdk" i],[class*="verify-modal" i],[class*="tt-verify" i]')) {
        if (isVisBox(el, 120, 80)) { hasVerification = true; break }
      }
      if (!hasVerification) {
        for (const el of document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="modal" i],[class*="dialog" i],[class*="popup" i],[class*="overlay" i]')) {
          if (!isVisBox(el, 180, 100)) continue
          const txt = (el.innerText || el.textContent || '').replace(/\\s+/g, ' ').trim()
          if (txt && txt.length < 600 && /安全验证|人机验证|请完成.*验证|拖动滑块|向右滑动|请按顺序点击|点击.*完成验证|验证你是真人|请选择所有符合.*描述的图片|并拖拽到下方|拖拽到这里/.test(txt)) {
            hasVerification = true
            break
          }
        }
      }

      const href = location.href || ''
      const m = href.match(/\\/chat\\/(\\d+)/)
      const conversationId = m ? m[1] : null
      const rawTitle = (document.title || '').replace(/\\s*[-–—]\\s*豆包\\s*$/, '').trim()
      const conversationTitle = /^(?:豆包|Doubao)(?:\\s*[-–—]\\s*(?:字节跳动|你的\\s*AI|AI\\s*智能助手).*)?$/i.test(rawTitle) ? '' : rawTitle

      return {
        receiveCount: receives.length,
        sendCount: sends.length,
        isGenerating,
        hasActionBar,
        latestReply,
        hasImageContent,
        hasLoadedGenImage,
        hasImageSkeleton,
        hasVideoPending,
        hasVideoConfirmPrompt,
        hasVerification,
        toastError,
        conversationId,
        conversationTitle,
      }
    })()`).catch(() => ({
      receiveCount: 0,
      sendCount: 0,
      isGenerating: false,
      hasActionBar: false,
      latestReply: '',
      hasImageContent: false,
      hasLoadedGenImage: false,
      hasImageSkeleton: false,
      hasVideoPending: false,
      hasVideoConfirmPrompt: false,
      hasVerification: false,
      toastError: '',
      conversationId: null,
      conversationTitle: '',
    }))
  }

  /**
   * 语义化等待本轮豆包回复完成（彻底告别 180s 盲等，且兼容虚拟滚动列表与 Seedream 无 action_bar 的纯文本拒答）：
   *  - expectImage=true ：出现新图后短暂等待操作栏落地以抓全 assistantReply（含后续 1/2 建议）；
   *                       若豆包已结束回复（!isGenerating）且无图片占位、回复文本稳定 2.5~3.5s 仍无图，
   *                       **立即快速失败**，返回结构化 errorCode、完整 assistantReply、suggestedAction 与 conversationId！
   *  - expectImage=false：用于纯文字续接或确认方案，等助手文字回复落地即返回。
   */
  async waitForTurnResult(beforeKeys, beforeReceiveCount = 0, { expectImage = true, beforeReply = '', timeoutMs = 180000, pollMs = 1200 } = {}) {
    const before = new Set(beforeKeys || [])
    const prevReply = String(beforeReply || '').trim()
    const deadline = Date.now() + timeoutMs
    let lastUrls = []
    let lastSnap = null
    let sawGenerating = false
    let lastStableReply = ''
    let replyStableSince = 0

    while (Date.now() < deadline) {
      await sleep(pollMs)
      let urls = []
      try { urls = await this.collectImageUrls() } catch { continue }
      const snap = await this.getTurnSnapshot()
      lastUrls = urls
      lastSnap = snap

      if (snap.isGenerating || snap.hasImageSkeleton) sawGenerating = true
      const fresh = urls.filter((u) => !before.has(imageKey(u)))

      // 情况 1：检测到了新生成的图片
      if (fresh.length > 0 && expectImage) {
        // 最多额外等 3.5s 让豆包把图片下方文案（如「接下来可以继续做 1/2」）与操作栏全部吐完
        const replyWaitEnd = Date.now() + 3500
        let finalSnap = snap
        let finalFresh = fresh
        let finalUrls = urls
        while (Date.now() < replyWaitEnd) {
          await sleep(450)
          finalSnap = await this.getTurnSnapshot()
          const u2 = await this.collectImageUrls().catch(() => finalUrls)
          const f2 = u2.filter((u) => !before.has(imageKey(u)))
          if (f2.length > 0) {
            finalUrls = u2
            finalFresh = f2
          }
          if (!finalSnap.isGenerating && finalSnap.hasActionBar) break
        }
        return {
          ok: true,
          kind: 'image',
          urls: pickBestImageUrls(finalFresh),
          keys: [...new Set(finalFresh.map(imageKey))],
          all: finalUrls,
          assistantReply: finalSnap.latestReply || '',
          followUp: extractFollowUpSuggestions(finalSnap.latestReply || ''),
          conversationId: finalSnap.conversationId,
          conversationTitle: finalSnap.conversationTitle,
          pageText: finalSnap.latestReply || '',
        }
      }

      // 情况 1.5：检测到人机/安全验证浮层立即快速失败，绝不尝试自动点击或绕过
      if (snap.hasVerification) {
        return {
          ok: false,
          kind: 'verification_required',
          urls: [],
          keys: [],
          all: urls,
          errorCode: 'VERIFICATION_REQUIRED',
          retryable: false,
          suggestedAction: 'open_visible_window_and_verify_manually',
          error: '当前豆包账号页面弹出人机/安全验证，请切到前台可见窗口手动完成验证后重试或续接',
          assistantReply: '',
          conversationId: snap.conversationId,
          conversationTitle: snap.conversationTitle,
          canContinue: Boolean(snap.conversationId),
          pageText: '',
        }
      }

      // 情况 2：实时 Toast 错误立即中止（保留语义错误码以便账号池精准处理）
      if (snap.toastError) {
        const tCls = classifyDoubaoReplyError(snap.toastError, { isToast: true })
        const errorCode = ['VERIFICATION_REQUIRED', 'QUOTA_EXHAUSTED', 'RATE_LIMITED'].includes(tCls.errorCode)
          ? tCls.errorCode
          : 'TOAST_ERROR'
        return {
          ok: false,
          kind: 'toast_error',
          urls: [],
          keys: [],
          all: urls,
          errorCode,
          retryable: errorCode === 'RATE_LIMITED',
          suggestedAction: errorCode === 'TOAST_ERROR' ? 'check_input_and_retry' : tCls.suggestedAction,
          error: `豆包前端提示错误: ${snap.toastError}`,
          assistantReply: snap.toastError,
          conversationId: snap.conversationId,
          conversationTitle: snap.conversationTitle,
          canContinue: Boolean(snap.conversationId),
          pageText: snap.toastError,
        }
      }

      // 兼容虚拟滚动列表：用「消息数增长 / 末尾回复文案变化 / 经历过生成中」联合判定是否进入本轮新回复
      const replyChanged = Boolean(snap.latestReply) && snap.latestReply !== prevReply
      const hasNewTurn = snap.receiveCount > beforeReceiveCount || replyChanged || sawGenerating

      // 跟踪非生成状态下的回复稳定时长
      if (hasNewTurn && !snap.isGenerating && !snap.hasImageSkeleton) {
        if (snap.latestReply !== lastStableReply) {
          lastStableReply = snap.latestReply
          replyStableSince = Date.now()
        } else if (!replyStableSince) {
          replyStableSince = Date.now()
        }
      } else {
        lastStableReply = ''
        replyStableSince = 0
      }
      const stableMs = replyStableSince ? (Date.now() - replyStableSince) : 0

      // 情况 3：纯文字对话模式（expectImage === false）
      if (!expectImage) {
        const turnDone = hasNewTurn && !snap.isGenerating && (
          snap.hasActionBar || (snap.latestReply.length > 0 && stableMs >= 2200)
        )
        if (turnDone && (snap.latestReply.length > 0 || fresh.length > 0)) {
          return {
            ok: true,
            kind: fresh.length > 0 ? 'image_and_text' : 'text',
            urls: pickBestImageUrls(fresh),
            keys: [...new Set(fresh.map(imageKey))],
            all: urls,
            assistantReply: snap.latestReply,
            followUp: extractFollowUpSuggestions(snap.latestReply),
            conversationId: snap.conversationId,
            conversationTitle: snap.conversationTitle,
            pageText: snap.latestReply,
          }
        }
        continue
      }

      // 情况 4：expectImage === true，但豆包本轮已结束回复（停止按钮消失 + 无图片占位 + 文本已稳定）且无新图
      // 注意：Seedream 图片生成模式下，豆包纯文字拒答/提示重传参考图时不会渲染 message_action_bar，
      // 因此必须同时支持「有 action_bar（稳 2.5s）」与「无 action_bar 但非空回复已稳定 3.5s」！
      const needStableMs = snap.hasActionBar ? 2500 : 3500
      const turnDoneWithoutImg =
        hasNewTurn &&
        !snap.isGenerating &&
        !snap.hasImageSkeleton &&
        !snap.hasLoadedGenImage &&
        (snap.hasActionBar || replyChanged || (sawGenerating && snap.latestReply.length > 0))

      if (turnDoneWithoutImg && stableMs >= needStableMs) {
        // 二次确认仍无新图：立刻结构化分类并快速失败！
        const urlsFinal = await this.collectImageUrls().catch(() => urls)
        const freshFinal = urlsFinal.filter((u) => !before.has(imageKey(u)))
        if (freshFinal.length > 0) {
          return {
            ok: true,
            kind: 'image',
            urls: pickBestImageUrls(freshFinal),
            keys: [...new Set(freshFinal.map(imageKey))],
            all: urlsFinal,
            assistantReply: snap.latestReply || '',
            followUp: extractFollowUpSuggestions(snap.latestReply || ''),
            conversationId: snap.conversationId,
            conversationTitle: snap.conversationTitle,
            pageText: snap.latestReply || '',
          }
        }
        const cls = classifyDoubaoReplyError(snap.latestReply)
        return {
          ok: false,
          kind: 'text_only',
          urls: [],
          keys: [],
          all: urlsFinal,
          errorCode: cls.errorCode,
          retryable: cls.retryable,
          suggestedAction: cls.suggestedAction,
          error: `${cls.summary}（豆包回复：${(snap.latestReply || '(无文本)').slice(0, 220)}）`,
          assistantReply: snap.latestReply || '',
          followUp: extractFollowUpSuggestions(snap.latestReply || ''),
          conversationId: snap.conversationId,
          conversationTitle: snap.conversationTitle,
          canContinue: Boolean(snap.conversationId),
          pageText: snap.latestReply || '',
        }
      }
    }

    const fresh = lastUrls.filter((u) => !before.has(imageKey(u)))
    if (fresh.length > 0) {
      return {
        ok: true,
        kind: 'image',
        urls: pickBestImageUrls(fresh),
        keys: [...new Set(fresh.map(imageKey))],
        all: lastUrls,
        assistantReply: lastSnap?.latestReply || '',
        followUp: extractFollowUpSuggestions(lastSnap?.latestReply || ''),
        conversationId: lastSnap?.conversationId || null,
        conversationTitle: lastSnap?.conversationTitle || '',
        pageText: lastSnap?.latestReply || '',
      }
    }
    return {
      ok: false,
      kind: 'timeout',
      urls: [],
      keys: [],
      all: lastUrls,
      timeout: true,
      errorCode: 'TIMEOUT',
      retryable: true,
      suggestedAction: 'retry_or_inspect_conversation',
      error: `等待豆包响应超时（${Math.round(timeoutMs / 1000)}s）`,
      assistantReply: lastSnap?.latestReply || '',
      conversationId: lastSnap?.conversationId || null,
      conversationTitle: lastSnap?.conversationTitle || '',
      canContinue: Boolean(lastSnap?.conversationId),
      pageText: lastSnap?.latestReply || '',
    }
  }

    /** 读出主聊天流里的生成图 URL（排除侧边栏、小图标和不可见占位图）。 */
  async collectImageUrls() {
    return await this.session.evaluate(`(() => {
      const out = []
      for (const el of document.querySelectorAll('img')) {
        const u = el.currentSrc || el.src || ''
        if (!u || !u.includes('rc_gen_image')) continue
        const r = el.getBoundingClientRect()
        if (r.width < 60 || r.height < 60 || r.left < 220) continue
        out.push(u)
      }
      return out
    })()`)
  }

  /**
   * 读出主聊天流里已生成的 Seedance 视频条目（优先 React Fiber 无水印直链 removeAiWatermarkVideoUrl，
   * 兼容 creationsVideoList / videoList / display_content block_type=2074 / video_model / DOM <video>）。
   */
  async collectVideos({ preferUnwatermarked = true } = {}) {
    const rawItems = await this.session.evaluate(`(() => {
      const tryDecodeUrl = (raw) => {
        if (typeof raw !== 'string') return ''
        const s = raw.trim()
        if (!s) return ''
        if (/^https?:\\/\\//i.test(s)) return s
        if (/^[A-Za-z0-9+/=_-]{24,}$/.test(s)) {
          try {
            const norm = s.replace(/-/g, '+').replace(/_/g, '/')
            const dec = atob(norm)
            if (/^https?:\\/\\//i.test(dec)) return dec.trim()
          } catch {}
        }
        return ''
      }
      const tryJson = (val) => {
        if (!val) return null
        if (typeof val === 'object') return val
        if (typeof val === 'string' && val.trim().startsWith('{') || (typeof val === 'string' && val.trim().startsWith('['))) {
          try { return JSON.parse(val) } catch { return null }
        }
        return null
      }
      const isVideoLikeUrl = (u) => {
        if (!u || !/^https?:\\/\\//i.test(u)) return false
        if (/\\.(png|jpe?g|webp|gif|svg|js|css|woff2?)(\\?|$)/i.test(u)) return false
        return true
      }

      const records = []
      const byGroup = new Map()
      const ensureRec = (msgIdx, videoId, creationId, fallbackKey) => {
        const key = videoId
          ? ('vid:' + videoId)
          : (creationId ? ('cid:' + creationId) : ('msg:' + msgIdx + ':' + (fallbackKey || '0')))
        let rec = byGroup.get(key)
        if (!rec && videoId) {
          // 合并同一消息中先前未带 videoId 的临时条目
          for (const [k, v] of byGroup.entries()) {
            if (v.messageIndex === msgIdx && !v.videoId && (!creationId || !v.creationId || v.creationId === creationId)) {
              rec = v
              byGroup.delete(k)
              byGroup.set(key, rec)
              break
            }
          }
        }
        if (!rec) {
          rec = {
            messageIndex: msgIdx,
            videoId: videoId || '',
            creationId: creationId || '',
            width: 0,
            height: 0,
            durationSec: null,
            videoType: 'mp4',
            coverUrl: '',
            downloadName: '',
            candidates: [],
            _seenUrls: new Set(),
          }
          byGroup.set(key, rec)
          records.push(rec)
        }
        if (videoId && !rec.videoId) rec.videoId = videoId
        if (creationId && !rec.creationId) rec.creationId = creationId
        return rec
      }
      const addCand = (rec, rawUrl, meta = {}) => {
        const u = tryDecodeUrl(rawUrl)
        if (!isVideoLikeUrl(u)) return
        if (rec._seenUrls.has(u)) return
        rec._seenUrls.add(u)
        const low = u.toLowerCase()
        const unwm = typeof meta.unwatermarked === 'boolean'
          ? meta.unwatermarked
          : (low.includes('lr=unwatermarked') || (low.includes('unwatermarked') && !low.includes('video_gen_watermark')))
        rec.candidates.push({
          url: u,
          unwatermarked: unwm,
          isDirectDownload: Boolean(meta.isDirectDownload || /[?&]download=true\\b/i.test(u)),
          priority: Number(meta.priority || 0),
          width: Number(meta.width || 0),
          height: Number(meta.height || 0),
          bitrate: Number(meta.bitrate || 0),
          source: String(meta.source || 'fiber'),
        })
      }
      const ingestVideoModel = (rec, rawModel, unwatermarked, basePriority, srcLabel) => {
        const vm = tryJson(rawModel)
        if (!vm || typeof vm !== 'object') return ''
        const vid = String(vm.video_id || vm.videoId || '').trim()
        if (vid && !rec.videoId) rec.videoId = vid
        const dur = Number(vm.video_duration || vm.duration || 0)
        if (dur > 0 && (!rec.durationSec || dur > rec.durationSec)) rec.durationSec = dur
        const vlist = vm.video_list
        if (vlist && typeof vlist === 'object') {
          const entries = Array.isArray(vlist) ? vlist : Object.values(vlist)
          for (const item of entries) {
            if (!item || typeof item !== 'object') continue
            const w = Number(item.vwidth || item.width || 0)
            const h = Number(item.vheight || item.height || 0)
            const br = Number(item.bitrate || item.real_bitrate || 0)
            if (w * h > rec.width * rec.height) {
              rec.width = w
              rec.height = h
            }
            if (item.vtype && !rec.videoType) rec.videoType = String(item.vtype)
            for (const f of ['main_url', 'backup_url_1', 'backup_url_2', 'url']) {
              if (item[f]) {
                addCand(rec, item[f], {
                  unwatermarked,
                  priority: basePriority,
                  width: w,
                  height: h,
                  bitrate: br,
                  source: srcLabel + ':' + (item.definition || f),
                })
              }
            }
          }
        }
        return vid
      }
      const extractModelVid = (rawModel) => {
        const vm = tryJson(rawModel)
        return vm && typeof vm === 'object' ? String(vm.video_id || vm.videoId || '').trim() : ''
      }
      const ingestVideoObj = (msgIdx, obj, opts = {}) => {
        if (!obj || typeof obj !== 'object') return
        const v = obj.video && typeof obj.video === 'object' ? obj.video : obj
        const creationId = String(obj.id || obj.creation_id || v.creation_id || opts.creationId || '').trim()
        const rawVm = v.video_model || v.videoModel || obj.videoModel || obj.video_model
        const rawUnwmVm = opts.removeModel || obj.removeAiWatermarkVideoModel || obj.remove_ai_watermark_video_model || v.remove_ai_watermark_video_model || v.removeAiWatermarkVideoModel
        const videoId = String(
          v.video_id || v.videoId || obj.video_id || obj.videoId ||
          extractModelVid(rawUnwmVm) || extractModelVid(rawVm) || ''
        ).trim()
        const rec = ensureRec(msgIdx, videoId, creationId, opts.slot || '0')
        const unwmUrl = opts.removeUrl || obj.removeAiWatermarkVideoUrl || obj.remove_ai_watermark_video_url || v.remove_ai_watermark_video_url || v.removeAiWatermarkVideoUrl || ''
        if (unwmUrl) {
          addCand(rec, unwmUrl, { unwatermarked: true, isDirectDownload: true, priority: 100, source: 'removeAiWatermarkVideoUrl' })
        }
        const dlUrl = v.download_url || v.downloadUrl || obj.download_url || obj.downloadUrl || ''
        if (dlUrl) {
          addCand(rec, dlUrl, { isDirectDownload: true, priority: 60, source: 'download_url' })
        }
        const playUrl = v.play_url || v.playUrl || v.url || ''
        if (playUrl && !/aka\\.doubaocdn\\.com/i.test(playUrl)) {
          addCand(rec, playUrl, { priority: 40, source: 'play_url' })
        }
        if (rawUnwmVm) ingestVideoModel(rec, rawUnwmVm, true, 80, 'unwm_model')
        if (rawVm) ingestVideoModel(rec, rawVm, false, 30, 'video_model')

        const dur = Number(v.duration || obj.duration || 0)
        if (dur > 0 && !rec.durationSec) rec.durationSec = dur
        const vt = String(v.video_type || v.videoType || obj.videoType || '').trim()
        if (vt) rec.videoType = vt
        const pw = Number(v.cover?.image_preview?.width || v.origin_width || v.width || obj.width || 0)
        const ph = Number(v.cover?.image_preview?.height || v.origin_height || v.height || obj.height || 0)
        if (pw * ph > rec.width * rec.height) {
          rec.width = pw
          rec.height = ph
        }
        const cover = String(v.cover?.image_preview?.url || v.previewCoverUrl || v.cover?.image_thumb?.url || v.thumbCoverUrl || obj.previewCoverUrl || obj.thumbCoverUrl || '').trim()
        if (cover && !rec.coverUrl) rec.coverUrl = cover
        const dn = String(opts.downloadName || obj.downloadName || v.download_name || '').trim()
        if (dn && !rec.downloadName) rec.downloadName = dn
      }

      const receives = [...document.querySelectorAll('[data-testid="receive_message"]')]
      receives.forEach((msgEl, msgIdx) => {
        const nodes = [msgEl, ...msgEl.querySelectorAll('[data-testid*="video"],[class*="video" i],video,img,[data-plugin-identifier],[data-block-id]')].slice(0, 120)
        if (nodes.length < 12) {
          for (const extra of msgEl.querySelectorAll('div')) {
            nodes.push(extra)
            if (nodes.length >= 60) break
          }
        }
        const seenFibers = new Set()
        for (const node of nodes) {
          if (!node) continue
          const fk = Object.keys(node).find((k) => k.includes('Fiber'))
          let f = fk ? node[fk] : null
          for (let d = 0; d < 12 && f; d++, f = f.return) {
            if (seenFibers.has(f)) continue
            seenFibers.add(f)
            const mp = f.memoizedProps
            if (!mp || typeof mp !== 'object') continue
            if (mp.removeAiWatermarkVideoUrl || mp.removeAiWatermarkVideoModel) {
              ingestVideoObj(msgIdx, mp.video || mp.media || mp, {
                removeUrl: mp.removeAiWatermarkVideoUrl,
                removeModel: mp.removeAiWatermarkVideoModel,
                downloadName: mp.downloadName,
                slot: 'mp',
              })
            }
            if (Array.isArray(mp.creationsVideoList)) {
              mp.creationsVideoList.forEach((c, ci) => ingestVideoObj(msgIdx, c, { downloadName: mp.downloadName, slot: 'cv_' + ci }))
            }
            if (Array.isArray(mp.videoList)) {
              mp.videoList.forEach((c, ci) => ingestVideoObj(msgIdx, c, { downloadName: mp.downloadName, slot: 'vl_' + ci }))
            }
            if (mp.video && typeof mp.video === 'object' && (mp.video.videoModel || mp.video.video_model || mp.video.download_url || mp.video.downloadUrl)) {
              ingestVideoObj(msgIdx, mp.video, { downloadName: mp.downloadName, slot: 'v' })
            }
            if (mp.message?.display_content) {
              const blocks = tryJson(mp.message.display_content)
              if (Array.isArray(blocks)) {
                for (const blk of blocks) {
                  const creations = blk?.content?.creation_block?.creations
                  if (!Array.isArray(creations)) continue
                  creations.forEach((c, ci) => {
                    if (c && (Number(c.type) === 2 || c.video)) {
                      ingestVideoObj(msgIdx, c, { creationId: c.id, downloadName: mp.downloadName, slot: 'blk_' + ci })
                    }
                  })
                }
              }
            }
          }
        }
        // DOM <video> 兜底通道
        msgEl.querySelectorAll('video').forEach((vEl, vi) => {
          const srcs = [vEl.currentSrc, vEl.src, vEl.getAttribute('src'), ...[...vEl.querySelectorAll('source')].map((s) => s.src || s.getAttribute('src'))]
            .filter((u) => typeof u === 'string' && /^https?:\\/\\//i.test(u))
          if (!srcs.length) return
          const rec = ensureRec(msgIdx, '', '', 'dom_' + vi)
          for (const u of srcs) {
            addCand(rec, u, { priority: 10, width: vEl.videoWidth || 0, height: vEl.videoHeight || 0, source: 'dom_video' })
          }
          if (vEl.videoWidth * vEl.videoHeight > rec.width * rec.height) {
            rec.width = vEl.videoWidth
            rec.height = vEl.videoHeight
          }
          if (Number.isFinite(vEl.duration) && vEl.duration > 0 && !rec.durationSec) {
            rec.durationSec = Number(vEl.duration.toFixed(3))
          }
          if (vEl.poster && !rec.coverUrl) rec.coverUrl = vEl.poster
        })
      })

      return records
        .filter((r) => r.candidates.length > 0)
        .map(({ _seenUrls, ...rest }) => rest)
    })()`).catch(() => [])

    const merged = []
    const byKey = new Map()
    for (const item of Array.isArray(rawItems) ? rawItems : []) {
      const best = pickBestVideoCandidate(item.candidates, { preferUnwatermarked })
      if (!best) continue
      const key = videoKey({ videoId: item.videoId, creationId: item.creationId, url: best.url })
      let existing = byKey.get(key)
      if (!existing) {
        existing = { ...item, key, candidates: [...item.candidates] }
        byKey.set(key, existing)
        merged.push(existing)
      } else {
        const seen = new Set(existing.candidates.map((c) => c.url))
        for (const c of item.candidates) {
          if (!seen.has(c.url)) {
            seen.add(c.url)
            existing.candidates.push(c)
          }
        }
        if (item.videoId && !existing.videoId) existing.videoId = item.videoId
        if (item.creationId && !existing.creationId) existing.creationId = item.creationId
        if (item.width * item.height > existing.width * existing.height) {
          existing.width = item.width
          existing.height = item.height
        }
        if (item.durationSec && !existing.durationSec) existing.durationSec = item.durationSec
        if (item.coverUrl && !existing.coverUrl) existing.coverUrl = item.coverUrl
        if (item.downloadName && !existing.downloadName) existing.downloadName = item.downloadName
        if (item.messageIndex > existing.messageIndex) existing.messageIndex = item.messageIndex
      }
    }

    return merged.map((rec) => {
      const best = pickBestVideoCandidate(rec.candidates, { preferUnwatermarked })
      const unwm = pickBestVideoCandidate(rec.candidates.filter((c) => c.unwatermarked), { preferUnwatermarked: true })
      const wm = pickBestVideoCandidate(rec.candidates.filter((c) => !c.unwatermarked), { preferUnwatermarked: false })
      return {
        key: rec.key,
        messageIndex: rec.messageIndex,
        videoId: rec.videoId || '',
        creationId: rec.creationId || '',
        url: best?.url || '',
        unwatermarked: Boolean(best?.unwatermarked),
        unwatermarkedUrl: unwm?.url || '',
        watermarkedUrl: wm?.url || '',
        width: rec.width || best?.width || 0,
        height: rec.height || best?.height || 0,
        durationSec: rec.durationSec || null,
        videoType: rec.videoType || 'mp4',
        coverUrl: rec.coverUrl || '',
        downloadName: rec.downloadName || '',
        candidates: rec.candidates,
      }
    })
  }

  /** 等待会话历史视频卡片稳定挂载再采基线。 */
  async waitForVideosStable({ quietMs = 900, maxMs = 4500, pollMs = 350 } = {}) {
    const deadline = Date.now() + maxMs
    let prev = -1
    let stableSince = Date.now()
    while (Date.now() < deadline) {
      const n = (await this.collectVideos().catch(() => [])).length
      if (n !== prev) {
        prev = n
        stableSince = Date.now()
      } else if (Date.now() - stableSince >= quietMs) {
        return n
      }
      await sleep(pollMs)
    }
    return prev
  }

  /**
   * 语义化等待豆包 Seedance 视频生成三阶段结果：
   *  - 阶段 1（可选参数确认）：收到「视频生成参数确认 / 确认后我再开始生成视频」时立即返回 `confirmation_required`；
   *  - 阶段 2（异步后台渲染）：收到「大约需要 1-3 分钟，视频生成好后我会主动发送给你」时即使停止按钮已消失也不误判失败，持续轮询；
   *  - 阶段 3（异步推送完成）：检测到新视频条目（优先含 `removeAiWatermarkVideoUrl` 无水印 MP4）稳定后立即返回。
   */
  async waitForVideoTurnResult(beforeKeys, beforeReceiveCount = 0, {
    beforeReply = '',
    preferUnwatermarked = true,
    timeoutMs = 360000,
    pollMs = 2000,
  } = {}) {
    const before = new Set(beforeKeys || [])
    const prevReply = String(beforeReply || '').trim()
    const deadline = Date.now() + timeoutMs
    let lastVideos = []
    let lastSnap = null
    let sawGenerating = false
    let sawVideoPending = false
    let pendingReceiveCount = 0
    let pendingReply = ''
    let lastStableReply = ''
    let replyStableSince = 0

    while (Date.now() < deadline) {
      await sleep(pollMs)
      let videos = []
      try {
        videos = await this.collectVideos({ preferUnwatermarked })
      } catch {
        continue
      }
      const snap = await this.getTurnSnapshot()
      lastVideos = videos
      lastSnap = snap

      if (snap.isGenerating) sawGenerating = true
      const fresh = videos.filter((v) => !before.has(v.key) && v.url)

      // 情况 1：检测到新生成的视频条目
      if (fresh.length > 0) {
        let finalVideos = videos
        let finalFresh = fresh
        let finalSnap = snap
        // 短暂等待最多 2.5s，确保 removeAiWatermarkVideoUrl 与完成文案已完整挂载到 Fiber
        const settleEnd = Date.now() + (fresh[fresh.length - 1].unwatermarked ? 1200 : 2800)
        while (Date.now() < settleEnd) {
          await sleep(500)
          const v2 = await this.collectVideos({ preferUnwatermarked }).catch(() => finalVideos)
          const f2 = v2.filter((v) => !before.has(v.key) && v.url)
          if (f2.length > 0) {
            finalVideos = v2
            finalFresh = f2
          }
          finalSnap = await this.getTurnSnapshot()
          if (finalFresh[finalFresh.length - 1]?.unwatermarked && !finalSnap.isGenerating) break
        }
        const latest = finalFresh[finalFresh.length - 1]
        return {
          ok: true,
          kind: 'video',
          video: latest,
          videos: finalFresh,
          keys: finalFresh.map((v) => v.key),
          all: finalVideos,
          assistantReply: finalSnap.latestReply || '',
          pendingReply,
          followUp: extractFollowUpSuggestions(finalSnap.latestReply || ''),
          conversationId: finalSnap.conversationId,
          conversationTitle: finalSnap.conversationTitle,
          pageText: finalSnap.latestReply || '',
        }
      }

      // 情况 1.5：人机/安全验证浮层立即快速失败，绝不自动点击或绕过
      if (snap.hasVerification) {
        return {
          ok: false,
          kind: 'verification_required',
          videos: [],
          keys: [],
          errorCode: 'VERIFICATION_REQUIRED',
          retryable: false,
          suggestedAction: 'open_visible_window_and_verify_manually',
          error: '当前豆包账号页面弹出人机/安全验证，请切到前台可见窗口手动完成验证后重试或续接',
          assistantReply: '',
          conversationId: snap.conversationId,
          conversationTitle: snap.conversationTitle,
          canContinue: Boolean(snap.conversationId),
          pageText: '',
        }
      }

      // 情况 2：实时 Toast 错误立即中止
      if (snap.toastError) {
        const tCls = classifyDoubaoReplyError(snap.toastError, { isToast: true, mediaType: 'video' })
        const errorCode = ['VERIFICATION_REQUIRED', 'QUOTA_EXHAUSTED', 'RATE_LIMITED', 'MODEL_UPGRADE_REQUIRED'].includes(tCls.errorCode)
          ? tCls.errorCode
          : 'TOAST_ERROR'
        return {
          ok: false,
          kind: 'toast_error',
          videos: [],
          keys: [],
          errorCode,
          retryable: errorCode === 'RATE_LIMITED',
          suggestedAction: errorCode === 'TOAST_ERROR' ? 'check_input_and_retry' : tCls.suggestedAction,
          error: `豆包前端提示错误: ${snap.toastError}`,
          assistantReply: snap.toastError,
          conversationId: snap.conversationId,
          conversationTitle: snap.conversationTitle,
          canContinue: Boolean(snap.conversationId),
          pageText: snap.toastError,
        }
      }

      const replyChanged = Boolean(snap.latestReply) && snap.latestReply !== prevReply
      const hasNewTurn = snap.receiveCount > beforeReceiveCount || replyChanged || sawGenerating

      // 情况 3：识别异步后台渲染受理消息（此时 isGenerating=false，必须持续安静等待推送）
      if (hasNewTurn && snap.hasVideoPending) {
        if (!sawVideoPending) {
          sawVideoPending = true
          pendingReceiveCount = snap.receiveCount
          pendingReply = snap.latestReply || ''
        } else if (snap.receiveCount >= pendingReceiveCount && snap.latestReply) {
          pendingReceiveCount = snap.receiveCount
          pendingReply = snap.latestReply
        }
        lastStableReply = ''
        replyStableSince = 0
        continue
      }

      // 若已进入异步渲染中，且仍在同一条受理消息上，继续等待下一条完成/失败推送
      if (sawVideoPending) {
        const pushedNewMsg =
          snap.receiveCount > pendingReceiveCount ||
          (Boolean(snap.latestReply) && snap.latestReply !== pendingReply && !snap.hasVideoPending)
        if (!pushedNewMsg || snap.isGenerating) {
          lastStableReply = ''
          replyStableSince = 0
          continue
        }
        // 收到了异步推送后的新消息但暂未解析到视频 URL：给 Fiber 挂载留足 6s 稳定窗口
        if (snap.latestReply !== lastStableReply) {
          lastStableReply = snap.latestReply
          replyStableSince = Date.now()
          continue
        }
        if (Date.now() - replyStableSince < 6000) continue
        const vCheck = await this.collectVideos({ preferUnwatermarked }).catch(() => [])
        const fCheck = vCheck.filter((v) => !before.has(v.key) && v.url)
        if (fCheck.length > 0) {
          const latest = fCheck[fCheck.length - 1]
          return {
            ok: true,
            kind: 'video',
            video: latest,
            videos: fCheck,
            keys: fCheck.map((v) => v.key),
            all: vCheck,
            assistantReply: snap.latestReply || '',
            pendingReply,
            followUp: extractFollowUpSuggestions(snap.latestReply || ''),
            conversationId: snap.conversationId,
            conversationTitle: snap.conversationTitle,
            pageText: snap.latestReply || '',
          }
        }
        // 若推送文案明确说「视频生成好了」但暂未抓到 URL，继续多等一会儿再失败
        if (/视频(?:已经)?生成好了|视频已生成|视频制作完成/.test(snap.latestReply) && Date.now() - replyStableSince < 14000) {
          continue
        }
        const cls = classifyDoubaoReplyError(snap.latestReply, { mediaType: 'video' })
        const code = /视频(?:已经)?生成好了|视频已生成/.test(snap.latestReply) ? 'NO_VIDEO_RETURNED' : cls.errorCode
        return {
          ok: false,
          kind: code === 'NO_VIDEO_RETURNED' ? 'no_video_url' : 'text_only',
          videos: [],
          keys: [],
          errorCode: code,
          retryable: code === 'NO_VIDEO_RETURNED' ? true : cls.retryable,
          suggestedAction: code === 'NO_VIDEO_RETURNED' ? 'inspect_conversation_and_retry' : cls.suggestedAction,
          error: code === 'NO_VIDEO_RETURNED'
            ? `豆包提示视频已生成，但未能从页面 Fiber/DOM 提取到 MP4 下载链接（豆包回复：${(snap.latestReply || '').slice(0, 180)}）`
            : `${cls.summary}（豆包回复：${(snap.latestReply || '(无文本)').slice(0, 220)}）`,
          assistantReply: snap.latestReply || '',
          pendingReply,
          followUp: extractFollowUpSuggestions(snap.latestReply || ''),
          conversationId: snap.conversationId,
          conversationTitle: snap.conversationTitle,
          canContinue: Boolean(snap.conversationId),
          pageText: snap.latestReply || '',
        }
      }

      // 跟踪非生成状态下的回复稳定时长
      if (hasNewTurn && !snap.isGenerating) {
        if (snap.latestReply !== lastStableReply) {
          lastStableReply = snap.latestReply
          replyStableSince = Date.now()
        } else if (!replyStableSince) {
          replyStableSince = Date.now()
        }
      } else {
        lastStableReply = ''
        replyStableSince = 0
      }
      const stableMs = replyStableSince ? (Date.now() - replyStableSince) : 0

      // 情况 4：豆包弹出「视频生成参数确认」清单，立即返回给上层自动确认或交由用户确认
      if (hasNewTurn && !snap.isGenerating && snap.hasVideoConfirmPrompt && stableMs >= 1600) {
        return {
          ok: false,
          kind: 'confirmation_required',
          videos: [],
          keys: [],
          errorCode: 'NEEDS_CONFIRMATION',
          retryable: false,
          suggestedAction: 'continue_conversation_to_confirm_video',
          error: `豆包要求确认视频生成参数后开始生成（${(snap.latestReply || '').slice(0, 220)}）`,
          assistantReply: snap.latestReply || '',
          followUp: extractFollowUpSuggestions(snap.latestReply || ''),
          conversationId: snap.conversationId,
          conversationTitle: snap.conversationTitle,
          canContinue: Boolean(snap.conversationId),
          pageText: snap.latestReply || '',
        }
      }

      // 情况 5：未进入异步生成且回复已稳定 3.5s（有 action_bar 时 2.5s），快速分类失败
      const needStableMs = snap.hasActionBar ? 2500 : 3800
      const turnDoneWithoutVideo =
        hasNewTurn &&
        !snap.isGenerating &&
        (snap.hasActionBar || replyChanged || (sawGenerating && snap.latestReply.length > 0))
      if (turnDoneWithoutVideo && stableMs >= needStableMs) {
        const vFinal = await this.collectVideos({ preferUnwatermarked }).catch(() => videos)
        const fFinal = vFinal.filter((v) => !before.has(v.key) && v.url)
        if (fFinal.length > 0) {
          const latest = fFinal[fFinal.length - 1]
          return {
            ok: true,
            kind: 'video',
            video: latest,
            videos: fFinal,
            keys: fFinal.map((v) => v.key),
            all: vFinal,
            assistantReply: snap.latestReply || '',
            followUp: extractFollowUpSuggestions(snap.latestReply || ''),
            conversationId: snap.conversationId,
            conversationTitle: snap.conversationTitle,
            pageText: snap.latestReply || '',
          }
        }
        const cls = classifyDoubaoReplyError(snap.latestReply, { mediaType: 'video' })
        return {
          ok: false,
          kind: cls.errorCode === 'NEEDS_CONFIRMATION' ? 'confirmation_required' : 'text_only',
          videos: [],
          keys: [],
          errorCode: cls.errorCode,
          retryable: cls.retryable,
          suggestedAction: cls.suggestedAction,
          error: `${cls.summary}（豆包回复：${(snap.latestReply || '(无文本)').slice(0, 220)}）`,
          assistantReply: snap.latestReply || '',
          followUp: extractFollowUpSuggestions(snap.latestReply || ''),
          conversationId: snap.conversationId,
          conversationTitle: snap.conversationTitle,
          canContinue: Boolean(snap.conversationId),
          pageText: snap.latestReply || '',
        }
      }
    }

    const freshEnd = lastVideos.filter((v) => !before.has(v.key) && v.url)
    if (freshEnd.length > 0) {
      const latest = freshEnd[freshEnd.length - 1]
      return {
        ok: true,
        kind: 'video',
        video: latest,
        videos: freshEnd,
        keys: freshEnd.map((v) => v.key),
        all: lastVideos,
        assistantReply: lastSnap?.latestReply || '',
        pendingReply,
        followUp: extractFollowUpSuggestions(lastSnap?.latestReply || ''),
        conversationId: lastSnap?.conversationId || null,
        conversationTitle: lastSnap?.conversationTitle || '',
        pageText: lastSnap?.latestReply || '',
      }
    }
    return {
      ok: false,
      kind: 'timeout',
      videos: [],
      keys: [],
      timeout: true,
      stillRendering: sawVideoPending,
      errorCode: 'TIMEOUT',
      retryable: true,
      suggestedAction: sawVideoPending ? 'download_existing_video_later_with_conversation_id' : 'retry_or_inspect_conversation',
      error: sawVideoPending
        ? `豆包视频仍在后台渲染，等待超时（${Math.round(timeoutMs / 1000)}s）；请勿重复发消息扣额，可传入该 conversation_id 与 download_existing: true 零扣费继续等待并下载成品`
        : `等待豆包视频生成响应超时（${Math.round(timeoutMs / 1000)}s）`,
      assistantReply: lastSnap?.latestReply || pendingReply || '',
      pendingReply,
      conversationId: lastSnap?.conversationId || null,
      conversationTitle: lastSnap?.conversationTitle || '',
      canContinue: Boolean(lastSnap?.conversationId),
      pageText: lastSnap?.latestReply || pendingReply || '',
    }
  }

  /**
   * 等页面上的生成图数量稳定下来（会话历史异步渲染完再抓基线）。
   * 冷启动 / 刚跳回固定会话时，历史图片是分批挂进 DOM 的，数量会持续上涨；
   * 不等稳定就抓 beforeKeys，之后渲染出来的旧图会被误判成本次的新图
   * （v0.5.0 冷启动第一次出图偶尔抓到上一张图，就是这个原因）。
   */
  async waitForImagesStable({ quietMs = 1200, maxMs = 8000, pollMs = 400 } = {}) {
    const deadline = Date.now() + maxMs
    let prev = -1
    let stableSince = Date.now()
    while (Date.now() < deadline) {
      const n = (await this.collectImageUrls().catch(() => [])).length
      if (n !== prev) {
        prev = n
        stableSince = Date.now()
      } else if (Date.now() - stableSince >= quietMs) {
        return n
      }
      await sleep(pollMs)
    }
    return prev
  }

  /** 等生成完成：出现新的生成图 URL 且稳定下来。 */
  async waitForNewImages(beforeKeys, { timeoutMs = 180000, pollMs = 1500 } = {}) {
    const before = new Set(beforeKeys || [])
    const deadline = Date.now() + timeoutMs
    let last = []
    let lastText = ''
    while (Date.now() < deadline) {
      await sleep(pollMs)
      let urls = []
      try { urls = await this.collectImageUrls() } catch { continue }
      const fresh = urls.filter((u) => !before.has(imageKey(u)))
      last = urls
      try {
        lastText = await this.session.evaluate(`(document.body?.innerText || '').slice(-600)`)
      } catch { /* ignore */ }
      if (fresh.length > 0) {
        // 图片出现即视为生成完毕（豆包是生成完才挂图的）；
        // 「图片已生成」文案只是加分项——不同技能的文案不一样，不能只靠它。
        const hinted = /图片已生成|生成完成|已完成/.test(lastText || '')
        await sleep(hinted ? 700 : 1100)
        const urls2 = await this.collectImageUrls().catch(() => urls)
        const fresh2 = urls2.filter((u) => !before.has(imageKey(u)))
        if (fresh2.length > 0) {
          return {
            urls: pickBestImageUrls(fresh2),
            keys: [...new Set(fresh2.map(imageKey))],
            all: urls2,
            pageText: lastText,
          }
        }
        continue
      }
      // 出错提示提前结束（含 40x40 尺寸校验/上传失败提示）
      if (/不能小于\s*40|小于\s*40x40|图片尺寸.*小于|上传失败|生成失败|无法生成|请稍后再试|额度不足|次数已用完/.test(lastText || '')) {
        return { urls: [], keys: [], all: last, pageText: lastText, error: (lastText || '').slice(-260) }
      }
    }
    const fresh = last.filter((u) => !before.has(imageKey(u)))
    return { urls: pickBestImageUrls(fresh), keys: [...new Set(fresh.map(imageKey))], all: last, pageText: lastText, timeout: true }
  }

  /** 点开一张生成图，让豆包把「原图 URL」挂进 DOM。 */
  async openPreviewForKey(key) {
    const ok = await this.session.evaluate(`(() => {
      const key = ${JSON.stringify(String(key))}
      const imgs = [...document.querySelectorAll('img')].filter((i) => (i.currentSrc || i.src || '').includes('rc_gen_image') && (i.currentSrc || i.src || '').includes(key))
      if (!imgs.length) return false
      const el = imgs[imgs.length - 1]
      try { el.scrollIntoView({ block: 'center' }) } catch {}
      const r = el.getBoundingClientRect()
      const x = r.left + r.width / 2, y = r.top + r.height / 2
      for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) {
        el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, view: window }))
      }
      return true
    })()`)
    return Boolean(ok)
  }

  /** 关掉图片预览面板（Esc 优先，兜底点关闭按钮）。 */
  async closePreview() {
    for (const type of ['keyDown', 'keyUp']) {
      await this.session.send('Input.dispatchKeyEvent', { type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 }).catch(() => {})
    }
    await sleep(500)
    const still = await this.session.evaluate(`(() => {
      const btn = [...document.querySelectorAll('button,[role="button"]')].find((b) => {
        const t = (b.getAttribute('aria-label') || b.innerText || '').trim()
        return b.offsetParent && /^(关闭|close)$/i.test(t)
      })
      if (btn) { btn.click(); return 'clicked-close' }
      return 'no-close-button'
    })()`).catch(() => 'err')
    await sleep(400)
    return still
  }

  /**
   * 把缩略图 URL 升级成无水印原图 URL。
   * 豆包聊天流里默认只挂缩略图（cthumb = 带水印）；点开图片后才会挂 cgen（原图，无水印）。
   */
  async ensureOriginalUrls(keys) {
    if (!keys?.length) return []
    const current = await this.collectImageUrls()
    const have = current.filter((u) => u.includes('cgen_'))
    const haveKeys = new Set(have.map(imageKey))
    const missing = keys.filter((k) => !haveKeys.has(k))
    if (!missing.length) return have
    for (const k of missing) {
      const opened = await this.openPreviewForKey(k).catch(() => false)
      if (!opened) continue
      await sleep(2000)
      const urls = await this.collectImageUrls().catch(() => [])
      for (const u of urls) {
        if (u.includes('cgen_') && !have.includes(u)) have.push(u)
      }
      await this.closePreview().catch(() => {})
      await sleep(500)
    }
    return have
  }

  /** 上传参考图（图生图用）：强制绝对路径、精准匹配图片上传框、等待全部 N 张缩略图与上传动画彻底完成并拦截前端报错。 */
  async attachImages(filePaths) {
    if (!filePaths?.length) return false
    const resolved = []
    for (const raw of filePaths) {
      const abs = path.resolve(String(raw || ''))
      if (!fs.existsSync(abs)) throw new Error('参考图不存在: ' + abs)
      const st = fs.statSync(abs)
      if (!st.isFile() || st.size <= 0) throw new Error('参考图为空或无效文件: ' + abs)
      resolved.push(abs)
    }

    const doc = await this.session.send('DOM.getDocument', { depth: -1 })
    const q = await this.session.send('DOM.querySelectorAll', {
      nodeId: doc.root.nodeId,
      selector: 'input[type="file"]',
    })
    if (!q.nodeIds?.length) throw new Error('没找到豆包的文件上传入口（页面结构可能变了）')

    // 精准选择支持图片上传的 input（优先 data-testid="upload-file-input" 且 accept 含 png/jpg/webp/image）
    let chosenNodeId = q.nodeIds[0]
    let bestScore = -1
    for (const nid of q.nodeIds) {
      try {
        const { attributes = [] } = await this.session.send('DOM.getAttributes', { nodeId: nid })
        const map = {}
        for (let i = 0; i + 1 < attributes.length; i += 2) map[attributes[i]] = attributes[i + 1]
        const accept = String(map.accept || '').toLowerCase()
        const testId = String(map['data-testid'] || '').toLowerCase()
        let score = 0
        if (testId.includes('upload-file')) score += 10
        if (/png|jpg|jpeg|webp|image/.test(accept)) score += 5
        if (!accept.includes('.pdf') && /png|jpg|jpeg|webp/.test(accept)) score += 4
        if (score > bestScore) {
          bestScore = score
          chosenNodeId = nid
        }
      } catch { /* ignore */ }
    }

    const countComposerThumbsJs = `(() => {
      const composer = document.querySelector('[data-testid="chat_input"]')
      const cards = [...document.querySelectorAll('[data-testid="attachment-image-card"]')]
      let uploadingCards = 0
      let failedCards = 0
      for (const card of cards) {
        try {
          const fk = Object.keys(card).find((k) => k.includes('Fiber'))
          let f = fk ? card[fk] : null
          for (let d = 0; d < 6 && f; d++, f = f.return) {
            const mp = f.memoizedProps
            if (mp && ('status' in mp || 'progressPercent' in mp)) {
              const st = String(mp.status || '')
              const pct = mp.progressPercent
              if (/fail|error|reject|invalid/i.test(st)) failedCards++
              else if (/upload|load|pend|process|init|wait/i.test(st) || (typeof pct === 'number' && pct >= 0 && pct < 100)) uploadingCards++
              break
            }
          }
        } catch {}
      }
      const imgs = composer
        ? [...composer.querySelectorAll('img')]
        : [...document.querySelectorAll('img')].filter((i) => {
            const r = i.getBoundingClientRect()
            return r.left > 220 && r.top > window.innerHeight * 0.35 && r.width >= 24 && r.width <= 180
          })
      // 排除 mdbox/Next.js 内置的 data:image/svg+xml 与 aria-hidden 占位图，避免 1 张图被重复计数为 2 张
      const valid = imgs.filter((i) => {
        if (i.getAttribute('aria-hidden') === 'true') return false
        const r = i.getBoundingClientRect()
        const s = i.currentSrc || i.src || ''
        if (!s || s.startsWith('data:image/svg+xml')) return false
        return r.width >= 20 && r.width <= 220 && r.height >= 20 && (s.startsWith('blob:') || s.startsWith('data:image/') || s.includes('tos-') || s.includes('byteimg') || s.includes('http'))
      })
      const loaded = valid.filter((i) => i.complete && i.naturalWidth > 0).length
      const scope = composer || document.body
      const spinners = [...scope.querySelectorAll('[class*="loading"],[class*="Loading"],[class*="spinner"],[class*="Spinner"],[class*="progress"],[role="progressbar"],[aria-busy="true"]')]
        .filter((el) => {
          const r = el.getBoundingClientRect()
          return r.width > 4 && r.height > 4
        }).length
      const uploadingText = /上传中|解析中|加载中/.test((scope.innerText || '') + ' ' + (scope.textContent || ''))
      return { total: valid.length, loaded, cardCount: cards.length, uploadingCards, failedCards, spinners, uploadingText }
    })()`

    const beforeState = await this.session.evaluate(countComposerThumbsJs).catch(() => ({ total: 0, loaded: 0, cardCount: 0, uploadingCards: 0, failedCards: 0, spinners: 0, uploadingText: false }))
    const expectedTotal = beforeState.total + resolved.length
    const expectedCards = beforeState.cardCount + resolved.length

    await this.session.send('DOM.setFileInputFiles', {
      nodeId: chosenNodeId,
      files: resolved,
    })

    // 等待全部 resolved.length 张参考图缩略图落地 + TOS 上传完成（status=Normal）+ 无转圈，并实时拦截豆包拒收 Toast
    const deadline = Date.now() + 35000
    let stableReadySince = 0
    let lastSt = { total: beforeState.total, loaded: 0, cardCount: beforeState.cardCount, uploadingCards: 0, failedCards: 0, spinners: 0, uploadingText: false, errToast: '' }
    while (Date.now() < deadline) {
      await sleep(380)
      const st = await this.session.evaluate(`(() => {
        const toastEls = [...document.querySelectorAll('[class*="toast"],[class*="Toast"],[class*="notice"],[class*="message"],[role="alert"]')]
        const errToast = toastEls
          .map(e => (e.innerText || e.textContent || '').trim())
          .find(t => /不能小于|小于\\s*40|上传失败|格式不支持|文件过大|不支持该格式|超出.*限制|最多上传/.test(t)) || ''
        const base = ${countComposerThumbsJs}
        return { ...base, errToast }
      })()`).catch(() => lastSt)
      lastSt = st

      if (st.errToast) {
        const err = new Error(`豆包拒绝了参考图上传: ${st.errToast} (files=${resolved.join(', ')})`)
        err.errorCode = 'UPLOAD_REJECTED'
        throw err
      }
      if (st.failedCards > beforeState.failedCards) {
        const err = new Error(`豆包参考图上传失败（failedCards=${st.failedCards}, files=${resolved.join(', ')}）`)
        err.errorCode = 'UPLOAD_REJECTED'
        throw err
      }

      const useCards = st.cardCount > 0 || beforeState.cardCount > 0
      const allAttached = useCards
        ? (st.cardCount >= expectedCards && (st.total === 0 || st.loaded >= Math.min(expectedTotal, st.cardCount)))
        : (st.total >= expectedTotal && st.loaded >= expectedTotal)
      const uploadIdle = st.uploadingCards === 0 && st.spinners === 0 && !st.uploadingText
      if (allAttached && uploadIdle) {
        if (!stableReadySince) stableReadySince = Date.now()
        // 连续稳定超过 900ms（多图 1400ms）确认 TOS 后台绑定完成，彻底杜绝提前发送导致「图片检索没有拿到图」
        const settleMs = resolved.length > 1 ? 1400 : 900
        if (Date.now() - stableReadySince >= settleMs) {
          const attached = useCards ? (st.cardCount - beforeState.cardCount) : (st.total - beforeState.total)
          return { attached, expected: resolved.length }
        }
      } else {
        stableReadySince = 0
      }
    }

    // 超时兜底：若完全一张都没挂上则直接报错，否则给额外缓冲
    const attachedCount = (lastSt.cardCount > 0 || beforeState.cardCount > 0)
      ? (lastSt.cardCount - beforeState.cardCount)
      : (lastSt.total - beforeState.total)
    if (attachedCount <= 0) {
      const err = new Error(`参考图上传超时未在输入框出现预览 (expected=${resolved.length}, files=${resolved.join(', ')})`)
      err.errorCode = 'UPLOAD_TIMEOUT'
      throw err
    }
    await sleep(1600)
    return { attached: lastSt.total - beforeState.total, expected: resolved.length, partialWarning: lastSt.total < expectedTotal }
  }

  /**
   * 生成一张图（或图生图）。
   * @param {object} req
   * @param {string} req.prompt 提示词
   * @param {string} [req.outDir] 输出目录
   * @param {string[]} [req.refImages] 参考图绝对路径（图生图）
   * @param {boolean} [req.newChat] 是否开新对话（默认 true）
   * @param {boolean} [req.archiveToProject] 出图后把对话拖进项目（默认 true，需 projectName 非空）
   * @param {number} [req.timeoutMs]
   * @returns {Promise<{files: string[], urls: string[], pageText: string}>}
   */
  async generate(req) {
    const {
      prompt,
      outDir,
      refImages = [],
      newChat = true,
      archiveToProject = true,
      timeoutMs = 180000,
      fileNamePrefix = 'doubao',
    } = req
    if (!prompt || !String(prompt).trim()) throw new Error('prompt 不能为空')

    if (!this.session) await this.connect()
    // 出图一律走普通对话（快）；默认复用同一个固定会话，避免把对话列表堆满
    if (newChat) {
      if (this.reuseSession) {
        await this.ensureSession()
      } else {
        await this.exitProjectContext()
        await this.newChat()
      }
    }
    // 记下「最近」里已有的对话，出图后靠差集找出这次新建的那个再拖走
    const beforeRecent = this.projectName ? await this.listRecentNames() : []

    if (refImages.length) await this.attachImages(refImages)

    // 等会话历史渲染稳定再抓基线。刚冷启动、或刚 Page.navigate 跳回固定会话时，
    // 历史消息是异步挂上来的；抓早了，稍后才渲染出来的旧图会被当成「这次的新图」。
    await this.waitForImagesStable()

    const beforeKeys = (await this.collectImageUrls().catch(() => [])).map(imageKey)
    await this.type(prompt)
    await this.submit()
    // 发出第一条消息后才有 conversation id，这时候记下来，下次直接跳回来
    await this.rememberSession()

    // 提交后再采一次基线：豆包偶尔在发送之后才把历史消息渲染完，把这些「迟到的旧图」
    // 也并进基线。新图至少要十几秒才出现，这里不会把本次结果误伤掉。
    const baseline = new Set(beforeKeys)
    await sleep(1500)
    for (const u of await this.collectImageUrls().catch(() => [])) baseline.add(imageKey(u))

    const result = await this.waitForNewImages([...baseline], { timeoutMs })
    if (!result.urls.length) {
      throw new Error(
        '豆包没有返回图片。' +
        (result.error ? `页面提示：${result.error}` : result.timeout ? '等待超时。' : '') +
        `\n页面尾部文本：${String(result.pageText || '').slice(-300)}`
      )
    }

    // 聊天流里先出现的是带水印缩略图；点开图片拿无水印原图（cgen）。
    let urls = result.urls
    let resolution = 'thumb'
    try {
      const originals = await this.ensureOriginalUrls(result.keys)
      const keySet = new Set(result.keys)
      const matched = originals.filter((u) => keySet.has(imageKey(u)))
      if (matched.length) {
        urls = matched
        resolution = 'original'
      }
    } catch { /* 拿不到原图就退回缩略图，至少别让任务失败 */ }

    const dir = outDir || path.resolve(process.cwd(), 'doubao-images')
    fs.mkdirSync(dir, { recursive: true })
    const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)
    const files = []
    let i = 0
    for (const url of urls) {
      const ext = /\.png/i.test(url) ? 'png' : (/\.jpe?g/i.test(url) ? 'jpg' : 'png')
      const file = path.join(dir, `${fileNamePrefix}-${stamp}-${++i}.${ext}`)
      try {
        const got = await downloadImage(url, file)
        files.push(got.file)
      } catch (e) {
        // 一张失败不影响其它
        if (i === 1) throw e
      }
    }
    if (!files.length) throw new Error('图片 URL 拿到了，但下载全部失败')

    // 出图完成后，把这次对话拖进 DSH 项目（普通对话出图 20 来秒，比项目工作台快 2~4 倍）
    let archived = null
    if (archiveToProject && this.projectName) {
      try {
        await this.ensureProject()
        archived = await this.moveLatestConversationToProject(beforeRecent)
      } catch { /* 归档失败不影响出图 */ }
    }
    return { files, urls, pageText: result.pageText || '', resolution, archived }
  }

  /**
   * 批量出图：**同一个对话**里连续投多个 prompt，跑完归档一次。
   *
   * 为什么要这样：每张图都开新对话 + 归档，开销大（切对话 1.8s + 拖拽 5s×重试）。
   * 实测同对话连投不同主题不会串上下文（水彩猫 → 油画柴犬，各自独立），
   * 所以一次开一个对话、连投 4~6 张、最后拖一次，能省掉一大半操作。
   *
   * 注意：
   *   - 同批次里主题越接近越好（同一角色系列图反而更稳）
   *   - 长对话里抓图靠「生成前后的图集差集」，所以每张都重新采样 beforeKeys
   *
   * @param {object} req
   * @param {string[]} req.prompts 提示词数组
   * @param {string} [req.outDir]
   * @param {boolean} [req.archiveToProject] 跑完把整个对话拖进项目（默认 true）
   * @param {number} [req.timeoutMs] 单张等待上限
   * @returns {Promise<{items: Array, archived: string|null}>}
   */
  async generateBatch(req) {
    const {
      prompts = [],
      outDir,
      archiveToProject = true,
      timeoutMs = 180000,
      fileNamePrefix = 'doubao',
    } = req
    if (!Array.isArray(prompts) || !prompts.length) throw new Error('prompts 不能为空')
    const clean = prompts.map((p) => String(p ?? '').trim()).filter(Boolean)
    if (!clean.length) throw new Error('prompts 里没有有效内容')

    if (!this.session) await this.connect()
    if (this.reuseSession) {
      await this.ensureSession()
    } else {
      await this.exitProjectContext()
      await this.newChat()
    }
    const beforeRecent = this.projectName ? await this.listRecentNames() : []

    const dir = outDir || path.resolve(process.cwd(), 'doubao-images')
    fs.mkdirSync(dir, { recursive: true })
    const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)
    const items = []

    for (let idx = 0; idx < clean.length; idx++) {
      const prompt = clean[idx]
      const item = { index: idx, prompt, files: [], urls: [], error: null, ms: 0 }
      const t0 = Date.now()
      try {
        // 同上：先等已有图片稳定，避免把历史图当成这一张的新图
        await this.waitForImagesStable({ quietMs: 900, maxMs: 6000 })
        const beforeKeys = (await this.collectImageUrls().catch(() => [])).map(imageKey)
        await this.type(prompt)
        await this.submit()
        if (idx === 0) await this.rememberSession()
        const result = await this.waitForNewImages(beforeKeys, { timeoutMs })
        if (!result.urls.length) {
          item.error = result.error || (result.timeout ? '等待超时' : '没等到图片')
          // 额度用完时提前收工，不白跑后面的
          if (/额度|订阅|次数/.test(String(result.pageText || ''))) {
            item.error = '额度用完'
            items.push(item)
            for (let k = idx + 1; k < clean.length; k++) items.push({ index: k, prompt: clean[k], files: [], urls: [], error: '额度用完，未执行', ms: 0 })
            break
          }
          items.push(item)
          continue
        }
        // 缩略图 → 无水印原图
        let urls = result.urls
        try {
          const originals = await this.ensureOriginalUrls(result.keys)
          const keySet = new Set(result.keys)
          const matched = originals.filter((u) => keySet.has(imageKey(u)))
          if (matched.length) urls = matched
        } catch { /* 退回缩略图 */ }
        item.urls = urls
        let n = 0
        for (const url of urls) {
          const ext = /\.png/i.test(url) ? 'png' : (/\.jpe?g/i.test(url) ? 'jpg' : 'png')
          const file = path.join(dir, `${fileNamePrefix}-${stamp}-b${idx + 1}-${++n}.${ext}`)
          try {
            const got = await downloadImage(url, file)
            item.files.push(got.file)
          } catch { /* 单张下载失败不影响批次 */ }
        }
      } catch (e) {
        item.error = String(e?.message || e).slice(0, 300)
      }
      item.ms = Date.now() - t0
      items.push(item)
      await sleep(900) // 给下一轮留点喘息，别把输入框顶满
    }

    let archived = null
    if (archiveToProject && this.projectName) {
      try {
        await this.ensureProject()
        // 批量跑完就停在这次的新对话里，用「当前对话标题」定位最可靠
        await sleep(1500)
        const title = await this.getCurrentConversationTitle()
        archived = await this.archiveConversationByTitle(title)
      } catch { /* 归档失败不影响出图 */ }
    }
    return { items, archived }
  }
}
