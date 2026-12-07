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
import { spawn, execSync, execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { getProfileDir, resolveBrowserExe, resolveWishboxAppPath } from '../env_loader.mjs'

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
  async evaluate(expression, timeoutMs = 30000) {
    const r = await this.send('Runtime.evaluate', {
      expression,
      returnByValue: true,
      awaitPromise: true,
      userGesture: true,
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
function openWebSocket(url, timeoutMs = 8000) {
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
export async function listTargets(port = DEFAULT_CDP_PORT) {
  const res = await fetch(`http://127.0.0.1:${port}/json/list`)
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

/** 独立隔离豆包工位进程是否已经在运行（跨平台兼容 macOS / Linux / Windows）。 */
export function isDoubaoProcessRunning(port = DEFAULT_CDP_PORT, profileDir = getProfileDir()) {
  if (process.platform === 'darwin' || process.platform === 'linux') {
    try {
      const targetProfile = profileDir || getProfileDir()
      const out = execSync('ps -ax -o command=', { encoding: 'utf8', timeout: 5000 })
      return (Boolean(targetProfile) && out.includes(targetProfile)) || out.includes(`--remote-debugging-port=${port}`)
    } catch {
      return false
    }
  }
  if (process.platform === 'win32') {
    try {
      const out = execSync('tasklist /FI "IMAGENAME eq Doubao.exe" /NH', {
        encoding: 'utf8', windowsHide: true, timeout: 8000,
      })
      return /Doubao\.exe/i.test(out)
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
 * @param {string} replyText
 */
export function classifyDoubaoReplyError(replyText = '') {
  const t = String(replyText || '').replace(/\s+/g, ' ').trim()
  if (/没有拿到.*图|未拿到.*图|没收到.*图|未收到.*图|未能拿到.*图|图片检索.*没有|重新上传.*图|重新上传|未能读取.*图|看不到.*图|无法查看.*图|未检测到.*图|图片.*丢失|没有上传.*图|请上传.*图/i.test(t)) {
    return {
      errorCode: 'REF_IMAGE_NOT_RECEIVED',
      retryable: true,
      suggestedAction: 'reattach_refs_and_retry',
      summary: '豆包回复未拿到参考图，需要重新上传参考图并续接重试',
    }
  }
  if (/人机验证|安全验证|滑动.*验证|拖动滑块|完成验证后继续|请先完成验证/i.test(t)) {
    return {
      errorCode: 'VERIFICATION_REQUIRED',
      retryable: false,
      suggestedAction: 'open_visible_window_and_verify_manually',
      summary: '当前豆包账号触发人机/安全验证，请切到前台窗口手动完成验证',
    }
  }
  if (/额度不足|次数已用完|今日.*上限|免费额度.*用完|配额.*用完|生成次数.*上限|试用.*次数/i.test(t)) {
    return {
      errorCode: 'QUOTA_EXHAUSTED',
      retryable: false,
      suggestedAction: 'checkin_or_switch_account',
      summary: '豆包账号当前生图额度已达上限',
    }
  }
  if (/请求过于频繁|操作太频繁|发送太快|触发限流|访问频繁|频率过高/i.test(t)) {
    return {
      errorCode: 'RATE_LIMITED',
      retryable: true,
      suggestedAction: 'wait_or_switch_account',
      summary: '当前豆包账号触发频率限流，将自动冷却',
    }
  }
  if (/违规|敏感内容|安全规范|无法为您生成|不能生成此类|不符合.*规范|涉及.*版权|版权保护|人物肖像|无法绘制.*内容|无法满足.*需求/i.test(t)) {
    return {
      errorCode: 'POLICY_REFUSED',
      retryable: false,
      suggestedAction: 'rephrase_prompt_avoid_restricted_terms',
      summary: '提示词触发豆包内容安全或版权限制，需改写提示词',
    }
  }
  if (/请问|你想|你是想|需要.*哪一种|选\s*1|还是\s*2|请告诉我|请补充|请确认|可以告诉我|更偏向哪/i.test(t)) {
    return {
      errorCode: 'NEEDS_CLARIFICATION',
      retryable: false,
      suggestedAction: 'continue_conversation_with_clarification',
      summary: '豆包未直接出图而是反问确认需求，请用 conversation_id 续接会话明确答复',
    }
  }
  if (/生成失败|无法生成|请稍后再试|服务繁忙|系统繁忙|网络异常|出了一点小问题|暂时无法|请求失败|超时/i.test(t)) {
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
    suggestedAction: 'continue_conversation_or_explicitly_ask_to_draw',
    summary: '豆包仅返回文字回复而未出图，请阅读 assistantReply 并续接会话或调整提示词',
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
            const r = b.getBoundingClientRect()
            return r.width > 40 && r.height > 20 && (b.innerText || '').trim() === '登录'
          })
          if (hasLoginBtn) return false
          if (localStorage.getItem('flow_web_has_login') === 'true') return true
          if (/用户\\d+/.test(document.body?.innerText || '')) return true
          return null
        } catch { return null }
      })()`)
    } catch { return null }
  }

  /** 只读检测当前页面是否出现人机/安全验证浮层（绝不点击或绕过，仅用于快速失败并提示用户手动验证）。 */
  async detectVerificationChallenge() {
    try {
      return Boolean(await this.session.evaluate(`(() => {
        try {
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
          const modals = document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="modal" i],[class*="overlay" i]')
          const re = /安全验证|人机验证|请完成.*验证|拖动滑块|向右滑动|请按顺序点击|点击.*完成验证|验证你是真人/
          for (const m of modals) {
            if (!isVisible(m, 180, 100)) continue
            const txt = (m.innerText || '').replace(/\\s+/g, ' ').trim()
            if (txt && txt.length < 600 && re.test(txt)) return true
          }
          return false
        } catch { return false }
      })()`))
    } catch { return false }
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

  /** 开一个新对话（避免污染用户正在聊的会话）。返回是否真的换到了一个新对话。 */
  async newChat() {
    const beforeUrl = await this.session.evaluate('location.href').catch(() => '')
    for (let attempt = 0; attempt < 2; attempt++) {
      const clicked = await this.session.evaluate(`(() => {
        const cands = [...document.querySelectorAll('div,a,button')].filter((el) => {
          const r = el.getBoundingClientRect()
          if (!(r.width > 0 && r.height > 0)) return false
          const t = (el.innerText || '').trim()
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
        if (st && st.href !== beforeUrl) return await this.waitForComposer()
      }
    }
    // URL 没变：可能本来就是新对话，也可能点击没生效——交给调用方判断
    return await this.waitForComposer()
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

  /** 读取当前已打开对话的最近若干轮消息（供 Agent 回溯上下文或排查失败原因）。 */
  async readConversationHistory(lastTurns = 6) {
    const convId = await this.currentConversationId()
    const title = await this.getCurrentConversationTitle()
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
      const messages = nodes.map((el) => {
        const tid = el.getAttribute('data-testid')
        const isUser = tid === 'send_message'
        const text = isUser ? clean(el.innerText || '') : extractAssistantText(el)
        const genImgs = [...el.querySelectorAll('img')].filter((i) => (i.currentSrc || i.src || '').includes('rc_gen_image')).length
        const refImgs = isUser ? [...el.querySelectorAll('img')].filter((i) => {
          const r = i.getBoundingClientRect()
          return r.width >= 24 && r.height >= 24
        }).length : 0
        const hasActionBar = !isUser && Boolean(el.querySelector('[data-testid="message_action_bar"]')?.getBoundingClientRect().width > 0)
        return { role: isUser ? 'user' : 'assistant', text: text.slice(0, 1200), imageCount: isUser ? refImgs : genImgs, hasActionBar }
      })
      const maxItems = Math.max(2, (${Number(lastTurns) || 6}) * 2)
      return { totalMessages: messages.length, messages: messages.slice(-maxItems) }
    })()`).catch(() => ({ totalMessages: 0, messages: [] }))
    return {
      conversationId: convId,
      conversationTitle: title,
      totalMessages: data.totalMessages,
      messages: data.messages,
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

  /** 读当前对话的标题（页面标题去掉「- 豆包」后缀）。 */
  async getCurrentConversationTitle() {
    return await this.session.evaluate(`(() => (document.title || '').replace(/\\s*[-–—]\\s*豆包\\s*$/, '').trim())()`).catch(() => '')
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

  /** 把文字写进输入框（先清空旧草稿）。 */
  async type(text) {
    const focused = await this.session.evaluate(`(() => {
      const el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
      if (!el) return { ok: false, reason: 'no-input' }
      el.focus()
      // 清空已有内容（草稿）
      try {
        const sel = window.getSelection()
        const range = document.createRange()
        range.selectNodeContents(el)
        sel.removeAllRanges()
        sel.addRange(range)
        document.execCommand('delete', false, null)
      } catch {}
      const sel = window.getSelection()
      const range = document.createRange()
      range.selectNodeContents(el)
      range.collapse(false)
      sel.removeAllRanges()
      sel.addRange(range)
      return { ok: true }
    })()`)
    if (!focused?.ok) throw new Error('找不到豆包输入框（可能页面结构变了，或豆包没停在聊天页）')
    // insertText 会触发 ProseMirror 的 beforeinput，比直接改 innerText 可靠
    await this.session.send('Input.insertText', { text })
    await sleep(500)
    return true
  }

  /** 发完消息前确认输入框没有处于上传中且发送按钮可用。 */
  async waitForSendReady(timeoutMs = 10000) {
    const deadline = Date.now() + timeoutMs
    while (Date.now() < deadline) {
      const st = await this.session.evaluate(`(() => {
        const composer = document.querySelector('[data-testid="chat_input"]') || document.body
        const btn = document.querySelector('[data-testid="chat_input_send_button"]')
        const disabled = !!(btn && (btn.disabled || btn.getAttribute('aria-disabled') === 'true' || /disabled/i.test(String(btn.className || ''))))
        const spinners = [...composer.querySelectorAll('[class*="loading"],[class*="Loading"],[class*="spinner"],[class*="Spinner"],[class*="progress"],[role="progressbar"],[aria-busy="true"]')]
          .filter((el) => {
            const r = el.getBoundingClientRect()
            return r.width > 4 && r.height > 4
          }).length
        const uploadingText = /上传中|解析中|加载中/.test(composer.innerText || '')
        return { ready: !disabled && spinners === 0 && !uploadingText, disabled, spinners, uploadingText }
      })()`).catch(() => ({ ready: true }))
      if (st.ready) return true
      await sleep(300)
    }
    return false
  }

  /** 回车发送（若内置 WKWebView 忽略合成 Enter，则自动点击发送按钮兜底）。 */
  async submit() {
    for (const type of ['keyDown', 'keyUp']) {
      await this.session.send('Input.dispatchKeyEvent', {
        type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13,
      })
    }
    await sleep(260)
    await this.session.evaluate(`(() => {
      const ed = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
      const hasText = Boolean(ed && (ed.innerText || '').trim().length > 0)
      if (!hasText) return false
      const btn = document.querySelector('[data-testid="chat_input_send_button"]')
      if (!btn || btn.disabled || btn.getAttribute('aria-disabled') === 'true') return false
      const r = btn.getBoundingClientRect()
      if (r.width <= 0 || r.height <= 0) return false
      btn.click()
      return true
    })()`).catch(() => false)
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

      if (last) {
        const bar = last.querySelector('[data-testid="message_action_bar"]')
        hasActionBar = !!(bar && bar.getBoundingClientRect().width > 0)

        const blocks = [...last.querySelectorAll('[data-testid="message_text_content"]')]
          .filter((b) => !b.closest('[data-testid="message_thinking"]'))
        if (blocks.length) {
          latestReply = clean(blocks.map((b) => b.innerText || '').join('\\n'))
        } else {
          const clone = last.cloneNode(true)
          for (const rm of clone.querySelectorAll('[data-testid="message_thinking"],[data-testid="message_action_bar"],button')) {
            rm.remove()
          }
          latestReply = clean(clone.innerText || '')
        }

        hasImageContent = Boolean(last.querySelector('[data-testid="message_image_content"]'))
        hasLoadedGenImage = [...last.querySelectorAll('img')].some((img) => {
          const u = img.currentSrc || img.src || ''
          const r = img.getBoundingClientRect()
          return u.includes('rc_gen_image') && r.width >= 60 && r.height >= 60
        })
        const lastRawText = last.innerText || ''
        hasImageSkeleton = !hasLoadedGenImage && (
          hasImageContent || /正在生成图片|图片生成中|正在绘制|绘制中|正在画/.test(lastRawText)
        )
      }

      const toastEls = [...document.querySelectorAll('[class*="toast"],[class*="Toast"],[class*="notice"],[role="alert"]')]
      const toastError = toastEls
        .map((e) => (e.innerText || '').replace(/\\s+/g, ' ').trim())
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
        for (const el of document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="modal" i]')) {
          if (!isVisBox(el, 180, 100)) continue
          const txt = (el.innerText || '').replace(/\\s+/g, ' ').trim()
          if (txt && txt.length < 600 && /安全验证|人机验证|请完成.*验证|拖动滑块|向右滑动|请按顺序点击|验证你是真人/.test(txt)) {
            hasVerification = true
            break
          }
        }
      }

      const href = location.href || ''
      const m = href.match(/\\/chat\\/(\\d+)/)
      const conversationId = m ? m[1] : null
      const conversationTitle = (document.title || '').replace(/\\s*[-–—]\\s*豆包\\s*$/, '').trim()

      return {
        receiveCount: receives.length,
        sendCount: sends.length,
        isGenerating,
        hasActionBar,
        latestReply,
        hasImageContent,
        hasLoadedGenImage,
        hasImageSkeleton,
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
        const tCls = classifyDoubaoReplyError(snap.toastError)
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
      const imgs = composer
        ? [...composer.querySelectorAll('img')]
        : [...document.querySelectorAll('img')].filter((i) => {
            const r = i.getBoundingClientRect()
            return r.left > 220 && r.top > window.innerHeight * 0.35 && r.width >= 24 && r.width <= 180
          })
      const valid = imgs.filter((i) => {
        const r = i.getBoundingClientRect()
        const s = i.currentSrc || i.src || ''
        return r.width >= 20 && r.width <= 220 && r.height >= 20 && (s.startsWith('blob:') || s.startsWith('data:') || s.includes('tos-') || s.includes('byteimg') || s.includes('http'))
      })
      const loaded = valid.filter((i) => i.complete && i.naturalWidth > 0).length
      const scope = composer || document.body
      const spinners = [...scope.querySelectorAll('[class*="loading"],[class*="Loading"],[class*="spinner"],[class*="Spinner"],[class*="progress"],[role="progressbar"],[aria-busy="true"]')]
        .filter((el) => {
          const r = el.getBoundingClientRect()
          return r.width > 4 && r.height > 4
        }).length
      const uploadingText = /上传中|解析中|加载中/.test(scope.innerText || '')
      return { total: valid.length, loaded, spinners, uploadingText }
    })()`

    const beforeState = await this.session.evaluate(countComposerThumbsJs).catch(() => ({ total: 0, loaded: 0, spinners: 0, uploadingText: false }))
    const expectedTotal = beforeState.total + resolved.length

    await this.session.send('DOM.setFileInputFiles', {
      nodeId: chosenNodeId,
      files: resolved,
    })

    // 等待全部 resolved.length 张参考图缩略图落地 + 加载完成 + 无上传中转圈，并实时拦截豆包拒收 Toast
    const deadline = Date.now() + 22000
    let stableReadySince = 0
    let lastSt = { total: beforeState.total, loaded: 0, spinners: 0, uploadingText: false, errToast: '' }
    while (Date.now() < deadline) {
      await sleep(380)
      const st = await this.session.evaluate(`(() => {
        const toastEls = [...document.querySelectorAll('[class*="toast"],[class*="Toast"],[class*="notice"],[class*="message"],[role="alert"]')]
        const errToast = toastEls
          .map(e => (e.innerText || '').trim())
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

      const allAttached = st.total >= expectedTotal && st.loaded >= expectedTotal
      const uploadIdle = st.spinners === 0 && !st.uploadingText
      if (allAttached && uploadIdle) {
        if (!stableReadySince) stableReadySince = Date.now()
        // 连续稳定超过 900ms（多图 1400ms）确认 TOS 后台绑定完成，彻底杜绝提前发送导致「图片检索没有拿到图」
        const settleMs = resolved.length > 1 ? 1400 : 900
        if (Date.now() - stableReadySince >= settleMs) {
          return { attached: st.total - beforeState.total, expected: resolved.length }
        }
      } else {
        stableReadySince = 0
      }
    }

    // 超时兜底：若完全一张都没挂上则直接报错，否则给额外缓冲
    if (lastSt.total <= beforeState.total) {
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
