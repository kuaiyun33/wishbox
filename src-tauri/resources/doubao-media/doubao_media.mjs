#!/usr/bin/env node
/**
 * WonderBox Atelier — 本地豆包桌面端（Dola Max / Seedream 5.5 + 豆包原生音乐生成）统一媒体引擎
 *
 * 既可作为独立模块被 tools/media_api_server.mjs 导入调用，也可直接命令行运行：
 *   - node tools/doubao_media.mjs status
 *   - node tools/doubao_media.mjs image --prompt "..." --out assets/image/... [--ratio 1:1] [--transparent] [--size 1024x1024]
 *   - node tools/doubao_media.mjs music --prompt "..." --out assets/Audio/... [--instrumental] [--lufs -14]
 *   - node tools/doubao_media.mjs batch --spec batch.json
 */
import fs from 'node:fs'
import path from 'node:path'
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import {
  CdpSession,
  DoubaoBridge,
  DEFAULT_APP_EXE,
  DEFAULT_CDP_PORT,
  MAC_CHROME_UA,
  FileLock,
  isCdpAlive,
  isDoubaoChatUrl,
  isDoubaoProcessRunning,
  listTargets,
  openWebSocket,
  imageKey,
  downloadImage,
  videoKey,
  downloadVideo,
  parseMp4Metadata,
  sanitizeConversationTitle,
  classifyDoubaoReplyError,
  extractFollowUpSuggestions,
} from './lib/bridge.mjs'
import {
  getDataDir,
  postprocessAudioCrossPlatform,
  resolveBrowserExe,
  resolvePythonBin,
} from './env_loader.mjs'
import {
  DEFAULT_ACCOUNT_ID,
  loadAccountPool,
  getAccountById,
  getDefaultAccount,
  findAccountByPort,
  getAccountProfileDir,
  getAccountLockFile,
  getAccountSessionFile,
  getAccountPoolPublicState,
  selectCandidateAccounts,
  recordAccountSuccess,
  recordAccountFailure,
  syncAccountLiveProbe,
  markRoundRobinCursor,
  touchAccountPoolRefreshed,
  refreshExpiredAccountCooldowns,
  sanitizeAccountId,
} from './doubao_account_pool.mjs'
import { handleVerificationFailure } from './nightwatch/integrate.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
export const WORKSPACE_ROOT = getDataDir()
const SESSION_LEDGER_CAP = 200
const STATUS_PROBE_TIMEOUT_MS = 4000
const DOUBAO_AUTH_COOKIE_NAMES = new Set([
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

function isBlankTargetUrl(url = '') {
  const s = String(url || '').trim().toLowerCase()
  return !s || s === 'about:blank'
}

function isDoubaoAuthCookie(cookie) {
  if (!cookie || !cookie.value || !DOUBAO_AUTH_COOKIE_NAMES.has(cookie.name)) return false
  const domain = String(cookie.domain || '').trim().toLowerCase().replace(/^\./, '')
  return domain === 'doubao.com' || domain.endsWith('.doubao.com') || domain === 'bytedance.com' || domain.endsWith('.bytedance.com')
}

async function probeSleepingCookies(wsUrl) {
  const ws = await openWebSocket(wsUrl, STATUS_PROBE_TIMEOUT_MS)
  const sess = new CdpSession(ws, { webSocketDebuggerUrl: wsUrl })
  try {
    const res = await sess.send('Storage.getCookies', {}, STATUS_PROBE_TIMEOUT_MS)
    if (!Array.isArray(res?.cookies)) throw new Error('休眠工位 Cookie 读取失败：返回值结构异常')
    return res.cookies.some(isDoubaoAuthCookie)
  } finally {
    sess.close()
  }
}

function removeTempFileQuietly(filePath, keepPath = '') {
  if (!filePath) return
  try {
    if (keepPath && path.resolve(filePath) === path.resolve(keepPath)) return
    fs.rmSync(filePath, { force: true })
  } catch { /* ignore cleanup failure */ }
}

function getSessionLedgerFile() {
  return path.join(getDataDir(), 'doubao_sessions.json')
}

function formatAccountTag(account) {
  if (!account) return '隔离豆包工位'
  return `「${account.label || account.id}」(CDP ${account.cdpPort})`
}

function buildLoginRequiredMsg(account = null) {
  if (account) {
    return `豆包账号 ${formatAccountTag(account)} 尚未登录。请在「随心百宝 → 豆包媒体 → 账号池」对该账号点击「扫码登录」，登录成功后会自动切回纯后台静默运行。`
  }
  return '独立静默豆包工位尚未登录账号。请在「随心百宝 → 豆包媒体」点击「扫码登录豆包」完成一次登录，登录成功后会自动切回纯后台无头静默运行，绝不打扰日常浏览器与个人豆包。'
}

function buildVerificationRequiredMsg(account = null, convId = '') {
  const who = formatAccountTag(account)
  const convHint = convId ? `（会话 ${convId} 已锁定绑定该账号）` : ''
  return `豆包账号 ${who} 页面弹出人机/安全验证${convHint}。已暂停向该账号分配新任务，请在「随心百宝 → 豆包媒体 → 账号池」将其切到前台可见窗口手动完成验证，完成后切回后台并点击「恢复可用」再试。`
}

/**
 * 在连接 CDP 前校验账号持久化状态，防止已禁用 / `needs_verify` / `login_required` 账号重复撞 CDP 报错：
 *   - 模式 A/B（显式会话、显式 `account_id`、`same_chat`）：直接快速抛出结构化错误；
 *   - 模式 C（账号池自动调度排队后复查，`poolFailover: true`）：若账号在排队期间已被标为暂停/停用/待登录/耗尽，
 *     标记 `err.queuedSkipFailover = true`，让外层候选循环无缝切换到下一个健康账号（若当前任务在 CDP 中新触发验证则仍立即中止）。
 */
export function assertAccountReadyBeforeCdp(account, {
  conversationId = '',
  isBound = false,
  recheckFromDisk = false,
  poolFailover = false,
  skipPauseCheck = false,
} = {}) {
  if (skipPauseCheck || !account || account.isAdhoc) return account
  const latest = recheckFromDisk ? getAccountById(account.id) : account
  const refAcc = latest || account
  const accMeta = {
    accountId: refAcc.id,
    accountLabel: refAcc.label || refAcc.id,
    cdpPort: refAcc.cdpPort,
  }
  const makeErr = (message, errorCode, suggestedAction, retryable = false) => {
    const err = createDoubaoStructuredError(message, {
      errorCode,
      retryable,
      suggestedAction,
      conversationId: conversationId || null,
      ...accMeta,
    })
    err.skipAccountFailureRecord = true
    if (poolFailover) {
      err.queuedSkipFailover = true
    }
    return err
  }

  if (!latest) {
    throw makeErr(
      `豆包账号 ${formatAccountTag(account)} 已不存在（可能已被移除）。`,
      isBound ? 'BOUND_ACCOUNT_NOT_FOUND' : 'ACCOUNT_NOT_FOUND',
      'call_doubao_account_pool_list',
      poolFailover
    )
  }

  if (!latest.enabled) {
    const code = isBound ? 'BOUND_ACCOUNT_DISABLED' : 'ACCOUNT_DISABLED'
    const msg = isBound
      ? `会话 ${conversationId} 绑定的豆包账号 ${formatAccountTag(latest)} 当前已停用。请在「随心百宝 → 豆包媒体 → 账号池」重新启用该账号后再续接。`
      : `豆包账号 ${formatAccountTag(latest)} 当前已停用。请在「随心百宝 → 豆包媒体 → 账号池」重新启用该账号或改用其他可用账号。`
    throw makeErr(msg, code, isBound ? 'enable_bound_account_and_retry' : 'enable_or_switch_doubao_account', poolFailover)
  }

  const st = String(latest.status || '').trim().toLowerCase()
  if (st === 'needs_verify') {
    const convHint = conversationId ? `（会话 ${conversationId} 已锁定绑定该账号）` : ''
    const msg = poolFailover
      ? `豆包账号 ${formatAccountTag(latest)} 在排队期间已因人机/安全验证暂停（needs_verify），已跳过连接 CDP。`
      : `豆包账号 ${formatAccountTag(latest)} 当前处于人机/安全验证暂停状态（needs_verify）${convHint}。已拦截连接 CDP，请在「随心百宝 → 豆包媒体 → 账号池」将其切到前台完成验证后切回后台或点击「恢复可用」再试。`
    throw makeErr(msg, 'VERIFICATION_REQUIRED', 'open_visible_window_and_verify_manually', poolFailover)
  }

  if (st === 'login_required' || st === 'needs_login') {
    const msg = poolFailover
      ? `豆包账号 ${formatAccountTag(latest)} 在排队期间已标记为待登录（${st}），已跳过连接 CDP。`
      : buildLoginRequiredMsg(latest)
    throw makeErr(msg, 'LOGIN_REQUIRED', 'login_silent_worker_once', poolFailover)
  }

  if (poolFailover && st === 'exhausted' && (latest.autoPaused || Number(latest.cooldownUntil || 0) > Date.now())) {
    throw makeErr(
      `豆包账号 ${formatAccountTag(latest)} 在排队期间额度已耗尽并暂停（exhausted），已跳过连接 CDP。`,
      'QUOTA_EXHAUSTED',
      'checkin_or_switch_account',
      true
    )
  }

  return latest
}

/** 读取本地豆包会话账本（记录 conversationId <-> 绑定账号、产物文件、提示词、豆包回复、轮次与状态）。 */
export function readSessionLedger() {
  try {
    const file = getSessionLedgerFile()
    if (!fs.existsSync(file)) return []
    const parsed = JSON.parse(fs.readFileSync(file, 'utf8'))
    return Array.isArray(parsed) ? parsed : (Array.isArray(parsed?.sessions) ? parsed.sessions : [])
  } catch {
    return []
  }
}

export function findSessionLedgerEntry(conversationId) {
  if (!conversationId) return null
  const id = String(conversationId).trim()
  return readSessionLedger().find((s) => String(s.conversationId) === id) || null
}

/** 会话更新时间（Unix 毫秒），无有效更新时间的会话排在末尾。 */
function sessionUpdatedAtMs(session) {
  const ms = Date.parse(session.updatedAt)
  return Number.isFinite(ms) ? ms : -Infinity
}

/** 原子写入/更新本地豆包会话账本（最多保留最近 200 条会话，强记录 accountId / accountLabel / cdpPort 绑定关系）。 */
export function upsertSessionLedger(entry) {
  if (!entry?.conversationId) return null
  const id = String(entry.conversationId).trim()
  const list = readSessionLedger()
  const idx = list.findIndex((s) => String(s.conversationId) === id)
  const prev = idx >= 0 ? list[idx] : {}
  const nextAccountId = entry.accountId !== undefined && String(entry.accountId || '').trim()
    ? sanitizeAccountId(entry.accountId)
    : sanitizeAccountId(prev.accountId || '')
  const nextAccountLabel = entry.accountLabel !== undefined && String(entry.accountLabel || '').trim()
    ? String(entry.accountLabel).trim()
    : (prev.accountLabel || '')
  const nextCdpPort = Number(entry.cdpPort || prev.cdpPort || 0) || null
  const nextTitle = sanitizeConversationTitle(entry.title) || sanitizeConversationTitle(prev.title) || ''
  const merged = {
    conversationId: id,
    title: nextTitle,
    accountId: nextAccountId || '',
    accountLabel: nextAccountLabel || '',
    ...(nextCdpPort ? { cdpPort: nextCdpPort } : {}),
    lastOutFile: entry.lastOutFile !== undefined ? entry.lastOutFile : (prev.lastOutFile || ''),
    lastPrompt: entry.lastPrompt !== undefined ? String(entry.lastPrompt).slice(0, 400) : (prev.lastPrompt || ''),
    lastAssistantReply: entry.lastAssistantReply !== undefined ? String(entry.lastAssistantReply).slice(0, 1200) : (prev.lastAssistantReply || ''),
    followUp: entry.followUp !== undefined ? entry.followUp : (prev.followUp || null),
    ratio: entry.ratio || prev.ratio || '1:1',
    transparent: entry.transparent !== undefined ? Boolean(entry.transparent) : Boolean(prev.transparent),
    backgroundMode: entry.backgroundMode || prev.backgroundMode || 'keep',
    mediaType: entry.mediaType || prev.mediaType || 'image',
    ...(entry.videoModel !== undefined || prev.videoModel ? { videoModel: entry.videoModel !== undefined ? entry.videoModel : prev.videoModel } : {}),
    ...(entry.durationSec !== undefined || prev.durationSec ? { durationSec: entry.durationSec !== undefined ? entry.durationSec : prev.durationSec } : {}),
    turnCount: entry.incrementTurn ? (Number(prev.turnCount || 0) + 1) : Number(entry.turnCount || prev.turnCount || 1),
    status: entry.status || prev.status || 'ok',
    errorCode: entry.errorCode !== undefined ? entry.errorCode : null,
    suggestedAction: entry.suggestedAction !== undefined ? entry.suggestedAction : null,
    createdAt: prev.createdAt || new Date().toISOString(),
    updatedAt: entry.preserveUpdatedAt && prev.updatedAt ? prev.updatedAt : new Date().toISOString(),
  }
  if (idx >= 0) list.splice(idx, 1)
  list.unshift(merged)
  list.sort((a, b) => sessionUpdatedAtMs(b) - sessionUpdatedAtMs(a))
  const trimmed = list.slice(0, SESSION_LEDGER_CAP)
  try {
    const file = getSessionLedgerFile()
    fs.mkdirSync(path.dirname(file), { recursive: true })
    const tmpFile = `${file}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 6)}.tmp`
    fs.writeFileSync(tmpFile, JSON.stringify(trimmed, null, 2), 'utf8')
    fs.renameSync(tmpFile, file)
  } catch { /* ignore ledger write failure */ }
  return merged
}

/** 显式为某条会话回填/写入账号绑定关系（用于侧栏自动发现历史归属）。 */
export function bindSessionAccount(conversationId, account, extra = {}) {
  if (!conversationId || !account?.id) return null
  return upsertSessionLedger({
    conversationId,
    title: extra.title || undefined,
    accountId: account.id,
    accountLabel: account.label || account.id,
    cdpPort: account.cdpPort || undefined,
    preserveUpdatedAt: extra.preserveUpdatedAt !== false,
  })
}

/** 构造带结构化诊断上下文的异常对象，便于网关/CLI/MCP 完整透传给 Agent（含精确归属账号信息）。 */
export function createDoubaoStructuredError(message, details = {}) {
  const err = new Error(message)
  err.structured = {
    ok: false,
    error: message,
    errorCode: details.errorCode || 'DOUBAO_ERROR',
    retryable: Boolean(details.retryable),
    suggestedAction: details.suggestedAction || 'inspect_and_retry',
    assistantReply: details.assistantReply || '',
    followUp: details.followUp || null,
    conversationId: details.conversationId || null,
    conversationTitle: details.conversationTitle || '',
    accountId: details.accountId || null,
    accountLabel: details.accountLabel || '',
    cdpPort: details.cdpPort || null,
    canContinue: Boolean(details.conversationId),
    ...(details.retryAfterSec ? { retryAfterSec: Number(details.retryAfterSec) } : {}),
    autoRetryAttempted: Boolean(details.autoRetryAttempted),
    ...(Array.isArray(details.failoverHistory) && details.failoverHistory.length
      ? {
          failoverCount: Number(details.failoverCount || details.failoverHistory.length),
          failoverHistory: details.failoverHistory,
        }
      : {}),
    ...(Array.isArray(details.accountStatuses) && details.accountStatuses.length
      ? { accountStatuses: details.accountStatuses }
      : {}),
  }
  return err
}

/**
 * 统一解析「透明背景 / 保留背景」UI 属性意图：
 *  1) 显式传 background=("transparent"|"keep"|"opaque"|"保留背景"|"透明背景") 优先级最高；
 *  2) 其次看显式布尔值 transparent=(true|false)；
 *  3) 若调用方未显式传参（auto/undefined），但提示词明确要求透明背景/透明底/免抠/alpha通道，
 *     则自动联动开启豆包 UI 的「透明背景」开关，彻底杜绝「提示词写了透明底但 UI 停在保留背景导致出假透明」的问题。
 */
export function resolveTransparentIntent({ prompt = '', transparent = undefined, background = undefined } = {}) {
  const bg = String(background ?? '').trim().toLowerCase()
  if (bg === 'transparent' || bg === '透明' || bg === '透明背景' || bg === 'alpha') {
    return { transparent: true, backgroundMode: 'transparent', source: 'explicit-background' }
  }
  if (bg === 'keep' || bg === 'opaque' || bg === 'retain' || bg === '保留' || bg === '保留背景' || bg === 'solid') {
    return { transparent: false, backgroundMode: 'keep', source: 'explicit-background' }
  }
  if (transparent === true) {
    return { transparent: true, backgroundMode: 'transparent', source: 'explicit-transparent' }
  }
  if (transparent === false) {
    return { transparent: false, backgroundMode: 'keep', source: 'explicit-transparent' }
  }
  const p = String(prompt || '')
  if (/不要透明背景|非透明背景|保留背景|不透明背景|带完整背景/.test(p)) {
    return { transparent: false, backgroundMode: 'keep', source: 'prompt-keep' }
  }
  if (/纯透明背景|透明背景|透明底|纯透明底|无背景|免抠|alpha\s*通道|transparent\s*background|transparent\s*bg|png\s*透明底?/i.test(p)) {
    return { transparent: true, backgroundMode: 'transparent', source: 'auto-from-prompt' }
  }
  return { transparent: false, backgroundMode: 'keep', source: 'default-keep' }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

async function clickAt(session, x, y) {
  await session.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y, button: 'none' })
  await sleep(80)
  await session.send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1 })
  await sleep(40)
  await session.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1 })
}

/** 兼容后台隐藏 WKWebView 的 DOM Pointer+Mouse 派发点击（避免 hidden 下 elementFromPoint 返回 null，优先按文本匹配元素）。 */
async function dispatchPointerClickAt(session, x, y, matchText = '', isToolbar = false) {
  await session.evaluate(`(() => {
    const matchText = ${JSON.stringify(String(matchText || ''))}
    const isToolbar = ${JSON.stringify(Boolean(isToolbar))}
    let target = null
    if (matchText) {
      if (isToolbar) {
        target = [...document.querySelectorAll('button,[role="button"]')].find(el => {
          const r = el.getBoundingClientRect()
          return r.width > 0 && r.height > 0 && (el.innerText || el.textContent || '').replace(/\\s+/g, ' ').trim() === matchText
        }) || null
      } else {
        const cands = [...document.querySelectorAll('*')].filter(el => {
          const r = el.getBoundingClientRect()
          return el.children.length === 0 && r.width > 0 && r.height > 0 && (el.innerText || el.textContent || '').trim() === matchText
        })
        const leaf = cands[cands.length - 1] || null
        target = leaf?.closest?.('button,[role="button"],[role="option"],[role="menuitem"],label') || leaf
      }
    }
    if (!target) {
      const el = document.elementFromPoint(${Number(x)}, ${Number(y)})
      target = el?.closest?.('button,[role="button"],[role="option"],[role="menuitem"]') || el
    }
    if (!target) return false
    const r = target.getBoundingClientRect()
    const cx = r.width > 0 ? r.left + r.width / 2 : ${Number(x)}
    const cy = r.height > 0 ? r.top + r.height / 2 : ${Number(y)}
    const o = { bubbles: true, cancelable: true, clientX: cx, clientY: cy, button: 0, pointerId: 1, pointerType: 'mouse' }
    target.dispatchEvent(new PointerEvent('pointerdown', o))
    target.dispatchEvent(new MouseEvent('mousedown', o))
    target.dispatchEvent(new PointerEvent('pointerup', o))
    target.dispatchEvent(new MouseEvent('mouseup', o))
    target.click?.()
    return true
  })()`).catch(() => false)
}

async function pressEsc(session) {
  await session.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 }).catch(() => {})
  await session.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 }).catch(() => {})
}

/** 自动关闭豆包首次登录或版本更新弹出的全屏引导/通知遮罩（优先点关闭/跳过，绝不阻塞后台自动化）。 */
export async function dismissBlockingModals(session, maxRounds = 4) {
  let dismissed = 0
  for (let round = 0; round < maxRounds; round++) {
    const action = await session.evaluate(`(() => {
      const ed = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
      const er = ed ? ed.getBoundingClientRect() : null
      const hit = er && er.width > 0 ? document.elementFromPoint(er.left + Math.min(40, er.width / 2), er.top + Math.min(12, er.height / 2)) : null
      const composerBlocked = !!(ed && hit && !ed.contains(hit) && !hit.contains(ed))
      const dialogs = [...document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="modal"],[class*="Modal"]')].filter(d => {
        const r = d.getBoundingClientRect()
        return r.width > 200 && r.height > 120
      })
      // 严禁关闭或触碰人机/安全验证弹窗，交由上层只读检测并提示用户手动完成
      const isVerifyEl = (el) => {
        if (!el) return false
        const sig = ((el.id || '') + ' ' + String(el.className || '')).toLowerCase()
        if (/captcha|secsdk|verify-modal|tt-verify/.test(sig)) return true
        if (el.querySelector?.('iframe[src*="captcha"],iframe[src*="verify"],[class*="captcha" i],[class*="secsdk" i]')) return true
        const txt = (el.innerText || el.textContent || '').replace(/\\s+/g, ' ').trim()
        return Boolean(txt && txt.length < 600 && /安全验证|人机验证|请完成.*验证|拖动滑块|向右滑动|请按顺序点击|点击.*完成验证|验证你是真人|请选择所有符合.*描述的图片|并拖拽到下方|拖拽到这里/.test(txt))
      }
      if (dialogs.some(isVerifyEl)) return null
      if ([...document.querySelectorAll('[role="dialog"],[aria-modal="true"],[class*="dialog" i],[class*="popup" i],[class*="overlay" i]')].some((el) => {
        const r = el.getBoundingClientRect()
        return r.width >= 180 && r.height >= 100 && isVerifyEl(el)
      })) return null
      if ([...document.querySelectorAll('iframe[src*="captcha"],iframe[src*="verify"],[class*="captcha" i],[class*="secsdk" i]')].some(el => {
        const r = el.getBoundingClientRect()
        return r.width >= 120 && r.height >= 80
      })) return null
      if (!composerBlocked && !dialogs.length) return null
      // 优先点击弹窗内的「关闭 / Close / 跳过 / 知道了 / 暂不 / 稍后再说」，兜底「开始体验」
      for (const d of dialogs) {
        const btns = [...d.querySelectorAll('button,[role="button"]')].filter(b => {
          const r = b.getBoundingClientRect()
          return r.width > 0 && r.height > 0
        })
        const pick = (re) => btns.find(b => re.test((b.getAttribute('aria-label') || b.getAttribute('title') || b.innerText || b.textContent || '').trim()))
        const target = pick(/^(关闭|close|×|✕)$/i)
          || pick(/^(跳过|暂不|以后再说|稍后再说|知道了|我知道了|取消)$/i)
          || pick(/^(开始体验|立即体验|确定|好的)$/i)
        if (target) {
          const r = target.getBoundingClientRect()
          return { kind: 'click', x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2), label: (target.getAttribute('aria-label') || target.innerText || target.textContent || '').trim() }
        }
      }
      return composerBlocked ? { kind: 'esc' } : null
    })()`).catch(() => null)
    if (!action) break
    if (action.kind === 'click') {
      await clickAt(session, action.x, action.y)
      dismissed++
      await sleep(500)
    } else {
      await pressEsc(session)
      dismissed++
      await sleep(400)
    }
  }
  return dismissed
}

async function clearEditorWithHotkey(session) {
  const edPos = await session.evaluate(`(() => {
    const ed = document.querySelector('[contenteditable="true"]');
    if (!ed) return null;
    const r = ed.getBoundingClientRect();
    return { x: Math.round(r.left + Math.min(30, r.width / 2)), y: Math.round(r.top + Math.min(20, r.height / 2)) };
  })()`).catch(() => null)
  if (!edPos) return false
  await clickAt(session, edPos.x, edPos.y)
  await sleep(160)
  const selectAllMod = process.platform === 'darwin' ? 4 : 2
  await session.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'a', code: 'KeyA', modifiers: selectAllMod, windowsVirtualKeyCode: 65 })
  await session.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'a', code: 'KeyA', modifiers: selectAllMod, windowsVirtualKeyCode: 65 })
  await sleep(80)
  await session.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Backspace', code: 'Backspace', windowsVirtualKeyCode: 8 })
  await session.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Backspace', code: 'Backspace', windowsVirtualKeyCode: 8 })
  await sleep(250)
  return true
}

/** 切回豆包普通「对话」模式（同时兼容新版左上角「豆包工作」工作台退出入口、切换弹层与旧版顶部「工作/对话」Tab）。 */
export async function ensureDialogMode(session, { allowResetToHome = true } = {}) {
  const readModeState = async () => await session.evaluate(`(() => {
    const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
    const compact = (s) => clean(s).replace(/\\s+/g, '')
    const isVis = (el) => {
      if (!el) return false
      const r = el.getBoundingClientRect()
      return r.width > 0 && r.height > 0
    }
    const chip = document.querySelector('[data-testid="workspace-switch-chip"]')
    const chipVis = isVis(chip)
    const chipText = chipVis ? compact(chip.innerText || chip.textContent) : ''
    const inChipWorkspace = Boolean(chipText && chipText !== '豆包' && /工作|agent|团队|空间/i.test(chipText))
    const exitWb = [...document.querySelectorAll('button,[role="button"]')].find((el) => {
      if (!isVis(el)) return false
      const aria = clean(el.getAttribute('aria-label'))
      const title = clean(el.getAttribute('title'))
      const txt = clean(el.innerText || el.textContent)
      return /退出(?:当前)?工作台/.test(aria) || /退出(?:当前)?工作台/.test(title) || /^退出(?:当前)?工作台$/.test(txt)
    }) || null
    const hasGenAgent = [...document.querySelectorAll('[data-testid="general-agent-skill-button"],[data-testid="general-agent-plugin-button"],[data-testid="chat_input_action_mode"]')]
      .some(isVis)
    const maxTabTop = Math.max(320, Math.round(window.innerHeight * 0.48))
    const btns = [...document.querySelectorAll('button,[role="button"]')].filter(isVis)
    const hasNormalSkillEntry = btns.some((b) => {
      if (b.getBoundingClientRect().top < maxTabTop * 0.6) return false
      const t = clean(b.innerText || b.textContent)
      const tid = b.getAttribute('data-testid') || ''
      return tid === 'skill_bar_button_17' || /^(?:图片生成|图像生成|视频生成|更多技能)$/.test(t) || /Seedream|Seedance|保留背景|透明背景/.test(t)
    })
    const hasWork = btns.some((b) => clean(b.innerText || b.textContent) === '工作' && b.getBoundingClientRect().top < maxTabTop)
    const dialog = hasWork
      ? (btns.find((b) => clean(b.innerText || b.textContent) === '对话' && b.getBoundingClientRect().top < maxTabTop) || null)
      : null
    const coord = (el) => {
      if (!el) return null
      const r = el.getBoundingClientRect()
      return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) }
    }
    return {
      url: String(location.href || ''),
      chipVis,
      chipText,
      inChipWorkspace,
      exitWbCoord: coord(exitWb),
      chipCoord: chipVis ? coord(chip) : null,
      hasGenAgent,
      hasNormalSkillEntry,
      dialogCoord: coord(dialog),
    }
  })()`).catch(() => null)

  const isInWorkMode = (st) => {
    if (!st) return false
    if (st.inChipWorkspace || st.exitWbCoord) return true
    if (st.hasNormalSkillEntry) return false
    if (st.dialogCoord) return true
    const isOnThread = Boolean(st.url && /\/chat\/(?:local_)?\d+/.test(st.url))
    return Boolean(st.hasGenAgent && (!st.chipVis || (allowResetToHome && isOnThread)))
  }

  const fireElClick = async (finderBody) => await session.evaluate(`(() => {
    const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
    const compact = (s) => clean(s).replace(/\\s+/g, '')
    const isVis = (el) => {
      if (!el) return false
      const r = el.getBoundingClientRect()
      return r.width > 0 && r.height > 0
    }
    const fire = (target) => {
      if (!target) return null
      const r = target.getBoundingClientRect()
      const cx = r.left + r.width / 2, cy = r.top + r.height / 2
      const o = { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true }
      try { target.dispatchEvent(new PointerEvent('pointerdown', o)) } catch {}
      try { target.dispatchEvent(new MouseEvent('mousedown', o)) } catch {}
      try { target.dispatchEvent(new PointerEvent('pointerup', o)) } catch {}
      try { target.dispatchEvent(new MouseEvent('mouseup', o)) } catch {}
      try { target.dispatchEvent(new MouseEvent('click', { ...o, detail: 1 })) } catch {}
      try { target.click?.() } catch {}
      return { x: Math.round(cx), y: Math.round(cy), text: clean(target.innerText || target.textContent || target.getAttribute('aria-label')) }
    }
    ${finderBody}
  })()`).catch(() => null)

  const waitUntil = async (pred, timeoutMs = 2800) => {
    const end = Date.now() + timeoutMs
    let cur = await readModeState()
    while (Date.now() < end && !pred(cur)) {
      await sleep(300)
      cur = await readModeState()
    }
    return cur
  }

  let st = await readModeState()
  if (!isInWorkMode(st)) return true
  let legacyDialogClicked = false

  for (let round = 0; round < 3 && isInWorkMode(st); round++) {
    // 1) 旧版顶部并排「工作 / 对话」Tab（无其他工作台特征时最多点一次，避免静态常驻 Tab 空转 3 轮）
    if (st.dialogCoord && (!legacyDialogClicked || st.inChipWorkspace || st.exitWbCoord || st.hasGenAgent)) {
      legacyDialogClicked = true
      await clickAt(session, st.dialogCoord.x, st.dialogCoord.y)
      st = await waitUntil((s) => !isInWorkMode(s), 1200)
      if (!isInWorkMode(st)) return true
      if (st.inChipWorkspace || st.exitWbCoord || st.hasGenAgent || !st.hasNormalSkillEntry) {
        await fireElClick(`
          const maxTabTop = Math.max(320, Math.round(window.innerHeight * 0.48))
          const el = [...document.querySelectorAll('button,[role="button"]')].find((b) => isVis(b) && clean(b.innerText || b.textContent) === '对话' && b.getBoundingClientRect().top < maxTabTop)
          return fire(el)
        `)
        st = await waitUntil((s) => !isInWorkMode(s), 1200)
        if (!isInWorkMode(st)) return true
      }
      if (!st.inChipWorkspace && !st.exitWbCoord && !st.hasGenAgent) return true
    }

    // 2) 新版左侧栏折叠时先展开，以露出「退出当前工作台」与「workspace-switch-chip」
    if ((st.hasGenAgent || st.inChipWorkspace) && !st.exitWbCoord && !st.chipVis) {
      const opened = await fireElClick(`
        const el = [...document.querySelectorAll('[data-testid="siderbar_open_btn"],[data-testid="sidebar_open_btn"],button,[role="button"]')].find((b) => {
          if (!isVis(b)) return false
          const tid = b.getAttribute('data-testid') || ''
          const aria = clean(b.getAttribute('aria-label'))
          return tid === 'siderbar_open_btn' || tid === 'sidebar_open_btn' || /展开侧栏|打开侧栏|显示侧栏/.test(aria)
        })
        return fire(el)
      `)
      if (opened) {
        await sleep(450)
        st = await readModeState()
      }
    }

    // 3) 新版一键「退出当前工作台」按钮
    if (st.exitWbCoord) {
      await fireElClick(`
        const el = [...document.querySelectorAll('button,[role="button"]')].find((b) => {
          if (!isVis(b)) return false
          const aria = clean(b.getAttribute('aria-label'))
          const title = clean(b.getAttribute('title'))
          const txt = clean(b.innerText || b.textContent)
          return /退出(?:当前)?工作台/.test(aria) || /退出(?:当前)?工作台/.test(title) || /^退出(?:当前)?工作台$/.test(txt)
        })
        return fire(el)
      `)
      st = await waitUntil((s) => s && !s.inChipWorkspace && !s.exitWbCoord, 2000)
      if (st?.exitWbCoord) {
        await clickAt(session, st.exitWbCoord.x, st.exitWbCoord.y)
        st = await waitUntil((s) => s && !s.inChipWorkspace && !s.exitWbCoord, 2000)
      }
    }

    // 4) 兜底：通过左上角 [data-testid="workspace-switch-chip"] 切换菜单切回「豆包 / 日常对话」
    if (st && (st.inChipWorkspace || (st.hasGenAgent && !st.exitWbCoord)) && st.chipCoord) {
      await fireElClick(`return fire(document.querySelector('[data-testid="workspace-switch-chip"]'))`)
      await sleep(450)
      let picked = await fireElClick(`
        const chip = document.querySelector('[data-testid="workspace-switch-chip"]')
        const cands = [...document.querySelectorAll('[role="menuitem"],[role="option"],button,[role="button"],div,span')].filter((el) => {
          if (!isVis(el) || (chip && (chip === el || chip.contains(el)))) return false
          const t = compact(el.innerText || el.textContent)
          return /^(?:退出(?:当前)?工作台|日常对话|普通对话|对话模式|返回豆包|豆包)$/.test(t)
        })
        cands.sort((a, b) => a.querySelectorAll('*').length - b.querySelectorAll('*').length)
        const raw = cands[0]
        return fire(raw?.closest?.('[role="menuitem"],[role="option"],button,[role="button"]') || raw)
      `)
      if (!picked) {
        await clickAt(session, st.chipCoord.x, st.chipCoord.y)
        await sleep(450)
        picked = await fireElClick(`
          const chip = document.querySelector('[data-testid="workspace-switch-chip"]')
          const cands = [...document.querySelectorAll('[role="menuitem"],[role="option"],button,[role="button"],div,span')].filter((el) => {
            if (!isVis(el) || (chip && (chip === el || chip.contains(el)))) return false
            const t = compact(el.innerText || el.textContent)
            return /^(?:退出(?:当前)?工作台|日常对话|普通对话|对话模式|返回豆包|豆包)$/.test(t)
          })
          cands.sort((a, b) => a.querySelectorAll('*').length - b.querySelectorAll('*').length)
          const raw = cands[0]
          return fire(raw?.closest?.('[role="menuitem"],[role="option"],button,[role="button"]') || raw)
        `)
      }
      if (picked) {
        st = await waitUntil((s) => s && !s.inChipWorkspace && !s.exitWbCoord, 2800)
      } else {
        await pressEsc(session)
        await sleep(250)
      }
    }

    // 5) 若工作台本身已退出，但当前 URL 仍停留在 Agent 历史会话导致工具栏还是云电脑/插件，回到 /chat/ 新对话页
    const isOnThread = Boolean(st?.url && /\/chat\/(?:local_)?\d+/.test(st.url))
    if (allowResetToHome && isOnThread && st && !st.inChipWorkspace && !st.exitWbCoord && st.hasGenAgent && !st.hasNormalSkillEntry) {
      await session.send('Page.navigate', { url: 'https://www.doubao.com/chat/' }).catch(async () => {
        await session.evaluate(`location.href = 'https://www.doubao.com/chat/'`).catch(() => {})
      })
      await sleep(1000)
      st = await waitUntil((s) => !isInWorkMode(s) || s?.hasNormalSkillEntry, 3500)
    }
  }
  return !isInWorkMode(st)
}

/** 退出当前已激活的底部技能胶囊（如「图片生成」「视频生成」或「音乐生成」）。 */
async function clearSkillPill(session, names = ['图片生成', '视频生成', '音乐生成']) {
  const clicked = await session.evaluate(`(() => {
    const targets = ${JSON.stringify(names)};
    const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim();
    const fire = (target) => {
      const r = target.getBoundingClientRect();
      const cx = r.right - Math.min(12, r.width / 4);
      const cy = r.top + r.height / 2;
      const o = { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true };
      try { target.dispatchEvent(new PointerEvent('pointerdown', o)); } catch {}
      try { target.dispatchEvent(new MouseEvent('mousedown', o)); } catch {}
      try { target.dispatchEvent(new PointerEvent('pointerup', o)); } catch {}
      try { target.dispatchEvent(new MouseEvent('mouseup', o)); } catch {}
      try { target.dispatchEvent(new MouseEvent('click', { ...o, detail: 1 })); } catch {}
      try { target.click?.(); } catch {}
      return { x: Math.round(cx), y: Math.round(cy), via: 'dom' };
    };
    const exitBtns = [...document.querySelectorAll('[data-testid="skill_input_exit_button"]')].filter((el) => {
      const r = el.getBoundingClientRect();
      if (!(r.width > 0 && r.height > 0)) return false;
      const t = clean(el.innerText || el.textContent);
      return !targets.length || targets.some((name) => t.includes(name));
    });
    if (exitBtns.length) {
      return fire(exitBtns[0]);
    }
    const pill = [...document.querySelectorAll('div,span,button')].find((el) => {
      const r = el.getBoundingClientRect();
      const t = clean(el.innerText || el.textContent);
      return r.top > 360 && r.left > 80 && r.width > 50 && r.width < 180 && targets.includes(t);
    });
    if (!pill) return null;
    const r = pill.getBoundingClientRect();
    return { x: Math.round(r.right - 12), y: Math.round(r.top + r.height / 2), via: 'coord' };
  })()`).catch(() => null)
  if (clicked) {
    if (clicked.via === 'coord') {
      await clickAt(session, clicked.x, clicked.y)
    }
    await sleep(450)
    const stillThere = await session.evaluate(`(() => {
      const targets = ${JSON.stringify(names)};
      const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim();
      return [...document.querySelectorAll('[data-testid="skill_input_exit_button"]')].some((el) => {
        const r = el.getBoundingClientRect();
        const t = clean(el.innerText || el.textContent);
        return r.width > 0 && r.height > 0 && targets.some((name) => t.includes(name));
      });
    })()`).catch(() => false)
    if (stillThere) {
      await clickAt(session, clicked.x, clicked.y)
      await sleep(450)
    }
  }
}

/** 豆包原生「视频生成」支持的 Seedance 模型清单（免费号默认可用 Mini / Fast，其余需账号升级会员）。 */
export const VIDEO_MODELS = [
  { id: 'seedance-2.0-mini', label: 'Seedance 2.0 Mini', tier: 'free', description: '日常生成使用（免费默认）' },
  { id: 'seedance-2.0-fast', label: 'Seedance 2.0 Fast', tier: 'free', description: '快速出片选择（免费可用）' },
  { id: 'seedance-2.0', label: 'Seedance 2.0', tier: 'upgrade', description: '进阶画面表现 · 2 倍消耗（需会员升级）' },
  { id: 'seedance-2.5-flash', label: 'Seedance 2.5 Flash', tier: 'upgrade', description: '旗舰高性价比视频 · 2 倍消耗（需会员升级）' },
  { id: 'seedance-2.5', label: 'Seedance 2.5', tier: 'upgrade', description: '旗舰视频标杆 · 5 倍消耗（需会员升级）' },
]
export const VIDEO_RATIOS = ['auto', '3:4', '4:3', '9:16', '16:9', '1:1', '21:9']
export const VIDEO_DURATION_MIN = 4
export const VIDEO_DURATION_MAX = 15
export const VIDEO_DURATION_DEFAULT = 10

const VIDEO_MODEL_ALIAS_MAP = new Map([
  ['auto', { id: 'auto', label: '' }],
  ['default', { id: 'auto', label: '' }],
  ['自动', { id: 'auto', label: '' }],
  ['seedance-2.0-mini', VIDEO_MODELS[0]],
  ['seedance-2-0-mini', VIDEO_MODELS[0]],
  ['doubao-seedance-2-0-mini', VIDEO_MODELS[0]],
  ['doubao-seedance-2.0-mini', VIDEO_MODELS[0]],
  ['seedance 2.0 mini', VIDEO_MODELS[0]],
  ['seedance2.0mini', VIDEO_MODELS[0]],
  ['2.0-mini', VIDEO_MODELS[0]],
  ['2.0 mini', VIDEO_MODELS[0]],
  ['mini', VIDEO_MODELS[0]],
  ['seedance-2.0-fast', VIDEO_MODELS[1]],
  ['seedance-2-0-fast', VIDEO_MODELS[1]],
  ['doubao-seedance-2-0-fast', VIDEO_MODELS[1]],
  ['doubao-seedance-2.0-fast', VIDEO_MODELS[1]],
  ['seedance 2.0 fast', VIDEO_MODELS[1]],
  ['seedance2.0fast', VIDEO_MODELS[1]],
  ['2.0-fast', VIDEO_MODELS[1]],
  ['2.0 fast', VIDEO_MODELS[1]],
  ['fast', VIDEO_MODELS[1]],
  ['seedance-2.0', VIDEO_MODELS[2]],
  ['seedance-2-0', VIDEO_MODELS[2]],
  ['doubao-seedance-2-0', VIDEO_MODELS[2]],
  ['doubao-seedance-2.0', VIDEO_MODELS[2]],
  ['seedance 2.0', VIDEO_MODELS[2]],
  ['seedance2.0', VIDEO_MODELS[2]],
  ['2.0', VIDEO_MODELS[2]],
  ['seedance-2.5-flash', VIDEO_MODELS[3]],
  ['seedance-2-5-flash', VIDEO_MODELS[3]],
  ['doubao-seedance-2-5-flash', VIDEO_MODELS[3]],
  ['doubao-seedance-2.5-flash', VIDEO_MODELS[3]],
  ['seedance 2.5 flash', VIDEO_MODELS[3]],
  ['seedance2.5flash', VIDEO_MODELS[3]],
  ['2.5-flash', VIDEO_MODELS[3]],
  ['2.5 flash', VIDEO_MODELS[3]],
  ['flash', VIDEO_MODELS[3]],
  ['seedance-2.5', VIDEO_MODELS[4]],
  ['seedance-2-5', VIDEO_MODELS[4]],
  ['doubao-seedance-2-5', VIDEO_MODELS[4]],
  ['doubao-seedance-2.5', VIDEO_MODELS[4]],
  ['seedance 2.5', VIDEO_MODELS[4]],
  ['seedance2.5', VIDEO_MODELS[4]],
  ['2.5', VIDEO_MODELS[4]],
])

/** 规范化返回给调用方的 file 路径：位于数据目录内返回相对路径，跨工程外部路径直接返回绝对路径避免 `../../../../`。 */
function formatResultFilePath(absFile) {
  const full = String(absFile || '')
  if (!full) return ''
  const rel = path.relative(WORKSPACE_ROOT, full).replace(/\\/g, '/')
  if (!rel || rel.startsWith('../') || rel === '..' || path.isAbsolute(rel)) {
    return full
  }
  return rel
}

/** 将规范模型 ID（如 seedance-2.0-fast）映射为友好展示名（如 Seedance 2.0 Fast）。 */
export function resolveVideoModelLabel(modelId = '') {
  const s = String(modelId || '').trim()
  if (!s || s === 'auto') return 'Seedance 2.0 Mini'
  const found = VIDEO_MODELS.find((m) => m.id === s.toLowerCase())
  if (found) return found.label
  try {
    const norm = normalizeVideoModel(s)
    if (norm?.label) return norm.label
  } catch {}
  return s
}

/** 规范化视频模型参数（兼容 auto / mini / fast / seedance-2.0-mini / Seedance 2.5 Flash 等写法）。 */
export function normalizeVideoModel(raw) {
  const s = String(raw ?? '').trim()
  if (!s) return { id: 'auto', label: '' }
  const key = s.toLowerCase().replace(/\s+/g, ' ').replace(/_/g, '-')
  const hit = VIDEO_MODEL_ALIAS_MAP.get(key) || VIDEO_MODEL_ALIAS_MAP.get(key.replace(/\s+/g, ''))
  if (hit) return hit
  throw createDoubaoStructuredError(
    `不支持的视频模型「${s}」。可选值：auto、${VIDEO_MODELS.map((m) => m.id).join('、')}`,
    {
      errorCode: 'INVALID_ARGUMENT',
      retryable: false,
      suggestedAction: 'choose_supported_seedance_model',
    }
  )
}

/** 根据豆包工具栏按钮文本反向识别当前生效的 Seedance 模型（按标签长度降序，避免 2.0 误中 2.0 Mini）。 */
export function matchVideoModelFromText(text = '') {
  const clean = String(text || '').replace(/\s+/g, ' ').trim()
  if (!clean) return null
  const ordered = [...VIDEO_MODELS].sort((a, b) => b.label.length - a.label.length)
  for (const m of ordered) {
    const escaped = m.label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    const re = new RegExp(`(?:^|\\s|模型\\s*)${escaped}(?:$|\\s|升级|旗舰|进阶|快速|日常|[>›])`, 'i')
    if (re.test(clean)) return m
  }
  return null
}

/** 规范化视频画幅比例（支持 auto/自动、3:4、4:3、9:16、16:9、1:1、21:9）。 */
export function normalizeVideoRatio(raw) {
  const s = String(raw ?? '').trim()
  if (!s) return ''
  const low = s.toLowerCase()
  if (low === 'auto' || s === '自动') return 'auto'
  const norm = low.replace(/[：/xX]/g, ':')
  if (VIDEO_RATIOS.includes(norm)) return norm
  throw createDoubaoStructuredError(
    `不支持的视频画幅比例「${s}」。可选值：${VIDEO_RATIOS.join('、')}`,
    {
      errorCode: 'INVALID_ARGUMENT',
      retryable: false,
      suggestedAction: 'choose_supported_video_ratio',
    }
  )
}

/** 规范化视频时长（4~15 秒整数，兼容 "4s" / "10" / 8）。 */
export function normalizeVideoDuration(raw) {
  if (raw === undefined || raw === null || raw === '') return null
  const str = String(raw).trim().toLowerCase().replace(/秒$|sec(?:ond)?s?$|s$/i, '').trim()
  if (!str) return null
  const num = Number(str)
  if (!Number.isFinite(num)) {
    throw createDoubaoStructuredError(
      `无效的视频时长「${raw}」。豆包 Seedance 支持 ${VIDEO_DURATION_MIN}~${VIDEO_DURATION_MAX} 秒整数。`,
      {
        errorCode: 'INVALID_ARGUMENT',
        retryable: false,
        suggestedAction: 'set_duration_between_4_and_15',
      }
    )
  }
  const rounded = Math.round(num)
  if (rounded < VIDEO_DURATION_MIN || rounded > VIDEO_DURATION_MAX) {
    throw createDoubaoStructuredError(
      `视频时长 ${rounded}s 超出豆包 Seedance 支持范围（${VIDEO_DURATION_MIN}~${VIDEO_DURATION_MAX} 秒）。`,
      {
        errorCode: 'INVALID_ARGUMENT',
        retryable: false,
        suggestedAction: 'set_duration_between_4_and_15',
      }
    )
  }
  return rounded
}

/** 预处理参考图：转规范绝对路径、校验可读性与最小尺寸（<64px 自动等比放大至 ≥128px，从根源杜绝豆包「图片不能小于 40x40」拒收）。 */
export function prepareRefImagesForDoubao(refs = []) {
  if (!Array.isArray(refs) || !refs.length) return []
  const cleaned = refs.map((p) => String(p || '').trim()).filter(Boolean)
  if (!cleaned.length) return []

  const absPaths = cleaned.map((p) => path.resolve(WORKSPACE_ROOT, p))
  for (const abs of absPaths) {
    if (!fs.existsSync(abs)) {
      throw new Error(`参考图不存在: ${abs}`)
    }
  }

  const refCacheDir = path.join(getDataDir(), 'doubao_refs')
  fs.mkdirSync(refCacheDir, { recursive: true })

  const py = `
import sys, json, hashlib, pathlib
from PIL import Image

cache_dir = pathlib.Path(sys.argv[1])
paths = json.loads(sys.argv[2])
out = []
for p_str in paths:
    p = pathlib.Path(p_str)
    if not p.is_file() or p.stat().st_size <= 0:
        raise RuntimeError(f"参考图为空或无效文件: {p}")
    with Image.open(p) as im:
        im.load()
        w, h = im.size
        fmt = (im.format or "").upper()
        need_convert = (w < 64 or h < 64 or fmt not in ("PNG", "JPEG", "WEBP"))
        if not need_convert:
            out.append({"path": str(p.resolve()), "width": w, "height": h, "normalized": False})
            continue
        scale = 1.0
        if min(w, h) < 128:
            scale = 128.0 / max(1, min(w, h))
        nw = max(128, int(round(w * scale)))
        nh = max(128, int(round(h * scale)))
        conv = im.convert("RGBA") if "A" in im.getbands() else im.convert("RGB")
        if nw != w or nh != h:
            conv = conv.resize((nw, nh), Image.Resampling.LANCZOS)
        sig = hashlib.md5(f"{p.resolve()}:{p.stat().st_mtime_ns}:{nw}x{nh}".encode("utf-8")).hexdigest()[:12]
        dst = cache_dir / f"ref_{sig}.png"
        conv.save(dst, format="PNG")
        out.append({"path": str(dst.resolve()), "width": nw, "height": nh, "origWidth": w, "origHeight": h, "normalized": True})
print(json.dumps(out, ensure_ascii=True))
`
  try {
    const raw = execFileSync(resolvePythonBin(), ['-c', py, refCacheDir, JSON.stringify(absPaths)], {
      encoding: 'utf8',
      timeout: 30000,
      env: { ...process.env, PYTHONUTF8: '1', PYTHONIOENCODING: 'utf-8' },
    }).trim()
    const items = JSON.parse(raw)
    return items.map((x) => x.path)
  } catch {
    return absPaths
  }
}

/** 确保开启「图片生成」技能（默认 Seedream 5.5），等待 SPA 渲染、动态适配侧栏折叠与窗口高度，并闭环校验比例与透明背景状态。 */
export async function ensureSeedreamSettings(session, { ratio = '1:1', transparent = false, waitToolbarMs = 8000, allowResetToHome = true } = {}) {
  await dismissBlockingModals(session)
  await ensureDialogMode(session, { allowResetToHome })

  const readToolbar = async () => await session.evaluate(`(() => {
    const composer = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')?.getBoundingClientRect()
    const minY = composer ? Math.max(160, composer.top - 56) : Math.max(160, window.innerHeight * 0.42)
    // 动态左边界：兼容左侧栏展开（~260px）与折叠/窄窗（~60px），避免误滤掉工具栏按钮
    const minX = composer ? Math.max(0, composer.left - 48) : 120
    return [...document.querySelectorAll('button,[role="button"]')]
      .filter(b => {
        const r = b.getBoundingClientRect()
        return r.width > 0 && r.height > 0 && r.left >= minX && r.top >= minY
      })
      .map(b => {
        const r = b.getBoundingClientRect()
        return {
          // 兼容 macOS 后台隐藏 WKWebView：新挂载节点的 innerText 可能为空，回退读取 textContent
          text: (b.innerText || b.textContent || '').replace(/\\s+/g, ' ').trim(),
          x: Math.round(r.left + r.width / 2),
          y: Math.round(r.top + r.height / 2),
        }
      })
      .filter(x => x.text)
  })()`).catch(() => [])

  const isSeedreamBar = (list) => list.some((b) => /Seedream|比例|保留背景|透明背景/.test(b.text))

  // 等待新会话/切会话后 SPA 输入框与底部工具栏真正挂载出来（杜绝刚导航 600ms 读到 []）
  let tb = await readToolbar()
  const waitDeadline = Date.now() + Math.max(1000, waitToolbarMs)
  while (!tb.length && Date.now() < waitDeadline) {
    await sleep(350)
    tb = await readToolbar()
  }

  const findPopOption = async (target) => await session.evaluate(`(() => {
    const target = ${JSON.stringify(target)}
    const composer = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')?.getBoundingClientRect()
    const maxY = composer ? composer.bottom + 40 : window.innerHeight
    const minX = composer ? Math.max(0, composer.left - 80) : 100
    const cands = [...document.querySelectorAll('*')].filter(el => {
      const r = el.getBoundingClientRect()
      return el.children.length === 0 && r.width > 0 && r.height > 0 && r.left >= minX && r.top > 40 && r.bottom <= maxY && (el.innerText || el.textContent || '').trim() === target
    })
    if (!cands.length) return null
    const el = cands[cands.length - 1]
    const r = el.getBoundingClientRect()
    return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) }
  })()`).catch(() => null)

  // 最多尝试 3 次点亮「图片生成」技能胶囊（兼容直接按钮与「更多技能」子菜单）
  for (let skillTry = 0; skillTry < 3 && !isSeedreamBar(tb); skillTry++) {
    const inOtherSkill = tb.some((b) => b.text === '模板' || /Seedance/.test(b.text) || /·\s*\d+s\b/.test(b.text))
    if (inOtherSkill) {
      await clearSkillPill(session, ['视频生成', '音乐生成'])
      await sleep(350)
      tb = await readToolbar()
      if (isSeedreamBar(tb)) break
    }

    const imgBtn = tb.find((b) => b.text === '图片生成' || b.text === '图像生成')
    if (imgBtn) {
      await clickAt(session, imgBtn.x, imgBtn.y)
      await sleep(250)
      if (!isSeedreamBar(await readToolbar())) {
        await dispatchPointerClickAt(session, imgBtn.x, imgBtn.y, imgBtn.text, true)
      }
    } else {
      const moreBtn = tb.find((b) => b.text === '更多技能' || b.text === '技能' || b.text === '更多')
      if (moreBtn) {
        await clickAt(session, moreBtn.x, moreBtn.y)
        await sleep(450)
        let optLabel = '图片生成'
        let opt = await findPopOption('图片生成')
        if (!opt) {
          opt = await findPopOption('图像生成')
          if (opt) optLabel = '图像生成'
        }
        if (!opt) {
          await dispatchPointerClickAt(session, moreBtn.x, moreBtn.y, moreBtn.text, true)
          await sleep(500)
          opt = await findPopOption('图片生成')
          if (opt) {
            optLabel = '图片生成'
          } else {
            opt = await findPopOption('图像生成')
            if (opt) optLabel = '图像生成'
          }
        }
        if (opt) {
          await clickAt(session, opt.x, opt.y)
          await sleep(250)
          if (!isSeedreamBar(await readToolbar())) {
            await dispatchPointerClickAt(session, opt.x, opt.y, optLabel, false)
          }
        }
      }
    }

    const mountEnd = Date.now() + 3000
    while (Date.now() < mountEnd) {
      await sleep(350)
      tb = await readToolbar()
      if (isSeedreamBar(tb)) break
    }
  }

  const findRatioBtn = async () => {
    const list = await readToolbar()
    return list.find((b) => /(比例|保留背景|透明背景|1:1|3:4|4:3|9:16|16:9|2:3|3:2)/.test(b.text)) || null
  }

  const wantBg = transparent ? '透明背景' : '保留背景'

  for (let attempt = 0; attempt < 2; attempt++) {
    const ratioBtn = await findRatioBtn()
    if (!ratioBtn) break
    const ratioOk = !ratio || ratioBtn.text.includes(ratio)
    const bgOk = ratioBtn.text.includes(wantBg)
    if (ratioOk && bgOk) break

    const openRatioPopover = async (btn) => {
      if ((await findPopOption(wantBg)) || (ratio && (await findPopOption(ratio)))) return true
      await clickAt(session, btn.x, btn.y)
      await sleep(400)
      if ((await findPopOption(wantBg)) || (ratio && (await findPopOption(ratio)))) return true
      // 后台隐藏 WKWebView 下 Input.dispatchMouseEvent 不触发 Radix/SemiUI pointerdown，兜底按元素派发 PointerEvent
      await dispatchPointerClickAt(session, btn.x, btn.y, btn.text, true)
      await sleep(450)
      return Boolean((await findPopOption(wantBg)) || (ratio && (await findPopOption(ratio))))
    }

    const clickOption = async (opt, expectText) => {
      await clickAt(session, opt.x, opt.y)
      await sleep(260)
      const cur = await findRatioBtn()
      if (cur && expectText && cur.text.includes(expectText)) return
      await dispatchPointerClickAt(session, opt.x, opt.y, expectText, false)
      await sleep(320)
    }

    await openRatioPopover(ratioBtn)

    if (ratio && !ratioOk) {
      const opt = await findPopOption(ratio)
      if (opt) {
        await clickOption(opt, ratio)
      }
    }

    if (!bgOk) {
      let bgOpt = await findPopOption(wantBg)
      if (!bgOpt) {
        // 某些版本点完比例会自动收起浮层，重新点开一次再选透明/保留背景
        const rb2 = await findRatioBtn()
        if (rb2) {
          await openRatioPopover(rb2)
          bgOpt = await findPopOption(wantBg)
        }
      }
      if (bgOpt) {
        await clickOption(bgOpt, wantBg)
      }
    }

    await pressEsc(session)
    await sleep(260)
    // 后台隐藏 WKWebView 下 pressEsc 可能未关闭浮层，兜底收起以免浮层选项混入工具栏校验
    if ((await findPopOption('透明背景')) || (await findPopOption('保留背景'))) {
      await session.evaluate(`(() => {
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', keyCode: 27, bubbles: true }))
        const comp = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
        if (comp) {
          comp.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 1, pointerType: 'mouse' }))
          comp.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
          comp.click?.()
        }
      })()`).catch(() => {})
      await sleep(260)
    }
  }

  const finalTb = await readToolbar()
  // 排除可能残留的孤立浮层选项，只保留主工具栏按钮文本
  return finalTb.map((b) => b.text).filter((t) => t !== '保留背景' && t !== '透明背景' || finalTb.length <= 2)
}

/**
 * 确保开启豆包原生「视频生成」技能（Seedance），并按需切换模型、画幅比例与时长（4~15s Radix Slider），
 * 全程兼容 macOS 后台隐藏 WKWebView，并对带「升级」标记的付费模型做只读拦截（避免盲点弹出充值窗）。
 */
export async function ensureVideoSkillSettings(session, {
  model = 'auto',
  ratio = '',
  durationSec = null,
  waitToolbarMs = 8000,
} = {}) {
  const modelSpec = normalizeVideoModel(model)
  const normRatio = normalizeVideoRatio(ratio)
  const normDuration = normalizeVideoDuration(durationSec)

  await dismissBlockingModals(session)
  await ensureDialogMode(session)

  const readToolbarState = async () => await session.evaluate(`(() => {
    const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
    const ed = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')
    const composer = document.querySelector('[data-testid="chat_input"]') || ed
    const cr = composer ? composer.getBoundingClientRect() : null
    const minY = cr ? Math.max(120, cr.top - 64) : Math.max(120, window.innerHeight * 0.42)
    const minX = cr ? Math.max(0, cr.left - 48) : 120
    const exitEl = [...document.querySelectorAll('[data-testid="skill_input_exit_button"]')].find((el) => {
      const r = el.getBoundingClientRect()
      return r.width > 0 && r.height > 0
    })
    const exitText = exitEl ? clean(exitEl.innerText || exitEl.textContent) : ''
    const buttons = [...document.querySelectorAll('button,[role="button"]')]
      .filter((b) => {
        const r = b.getBoundingClientRect()
        return r.width > 0 && r.height > 0 && r.left >= minX && r.top >= minY
      })
      .map((b) => {
        const r = b.getBoundingClientRect()
        return {
          text: clean(b.innerText || b.textContent),
          testId: b.getAttribute('data-testid') || '',
          x: Math.round(r.left + r.width / 2),
          y: Math.round(r.top + r.height / 2),
        }
      })
      .filter((x) => x.text)
    const placeholder = ed ? (ed.getAttribute('data-placeholder') || ed.querySelector('[data-placeholder]')?.getAttribute('data-placeholder') || '') : ''
    return { exitText, placeholder, buttons }
  })()`).catch(() => ({ exitText: '', placeholder: '', buttons: [] }))

  const isVideoBar = (st) => Boolean(
    st && (
      st.exitText.includes('视频生成') ||
      st.placeholder.includes('描述你想要的视频') ||
      st.buttons.some((b) => /Seedance/.test(b.text) || /·\s*\d+s\b/.test(b.text))
    )
  )

  const closeFloatingMenus = async () => {
    await pressEsc(session)
    await session.evaluate(`(() => {
      try {
        const kev = new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', keyCode: 27, which: 27, bubbles: true, cancelable: true })
        ;(document.activeElement || document).dispatchEvent(kev)
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', keyCode: 27, which: 27, bubbles: true, cancelable: true }))
      } catch {}
      const target = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]') || document.body
      if (target) {
        const r = target.getBoundingClientRect()
        const cx = r.width > 0 ? r.left + 12 : 300
        const cy = r.height > 0 ? r.top + 12 : 120
        const o = { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true }
        try { target.dispatchEvent(new PointerEvent('pointerdown', o)) } catch {}
        try { target.dispatchEvent(new MouseEvent('mousedown', o)) } catch {}
        try { target.dispatchEvent(new PointerEvent('pointerup', o)) } catch {}
        try { target.dispatchEvent(new MouseEvent('mouseup', o)) } catch {}
        try { target.dispatchEvent(new MouseEvent('click', { ...o, detail: 1 })) } catch {}
        try { target.focus?.() } catch {}
      }
    })()`).catch(() => {})
    await sleep(340)
  }

  const domClickButton = async (selectorOrPredicateJs) => await session.evaluate(`(() => {
    const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
    const fire = (target) => {
      if (!target) return null
      const r = target.getBoundingClientRect()
      const cx = r.left + r.width / 2, cy = r.top + r.height / 2
      const o = { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true }
      try { target.dispatchEvent(new PointerEvent('pointerdown', o)) } catch {}
      try { target.dispatchEvent(new MouseEvent('mousedown', o)) } catch {}
      try { target.dispatchEvent(new PointerEvent('pointerup', o)) } catch {}
      try { target.dispatchEvent(new MouseEvent('mouseup', o)) } catch {}
      try { target.dispatchEvent(new MouseEvent('click', { ...o, detail: 1 })) } catch {}
      try { target.click?.() } catch {}
      return { text: clean(target.innerText || target.textContent), x: Math.round(cx), y: Math.round(cy) }
    }
    ${selectorOrPredicateJs}
  })()`).catch(() => null)

  let st = await readToolbarState()
  const waitDeadline = Date.now() + Math.max(1000, waitToolbarMs)
  while (!st.buttons.length && !st.exitText && Date.now() < waitDeadline) {
    await sleep(350)
    st = await readToolbarState()
  }

  // 1) 点亮「视频生成」技能胶囊（兼容 skill_bar_button_17 直接按钮与「更多技能 / 技能」弹层）
  for (let skillTry = 0; skillTry < 3 && !isVideoBar(st); skillTry++) {
    if (st.exitText && !st.exitText.includes('视频生成')) {
      await clearSkillPill(session, ['图片生成', '音乐生成', st.exitText])
      await sleep(350)
      st = await readToolbarState()
      if (isVideoBar(st)) break
    }
    const direct = st.buttons.find((b) => b.testId === 'skill_bar_button_17' || b.text === '视频生成')
    if (direct) {
      await domClickButton(`
        const el = document.querySelector('[data-testid="skill_bar_button_17"]') ||
          [...document.querySelectorAll('button,[role="button"]')].find((b) => b.getBoundingClientRect().width > 0 && clean(b.innerText || b.textContent) === '视频生成')
        return fire(el)
      `)
      await sleep(300)
      if (!isVideoBar(await readToolbarState())) {
        await clickAt(session, direct.x, direct.y)
      }
    } else {
      const more = st.buttons.find((b) => b.testId === 'skill_bar_button_more' || b.text === '更多技能' || b.text === '技能')
      if (more) {
        await domClickButton(`
          const el = [...document.querySelectorAll('[data-testid="skill_bar_button_more"],button,[role="button"]')].find((b) => {
            const r = b.getBoundingClientRect()
            const t = clean(b.innerText || b.textContent)
            return r.width > 0 && r.height > 0 && (b.getAttribute('data-testid') === 'skill_bar_button_more' || t === '更多技能' || t === '技能')
          })
          return fire(el)
        `)
        await sleep(450)
        const picked = await domClickButton(`
          const cands = [...document.querySelectorAll('[role="menuitem"],button,[role="button"],div,span')].filter((el) => {
            const r = el.getBoundingClientRect()
            return r.width > 0 && r.height > 0 && clean(el.innerText || el.textContent) === '视频生成'
          })
          cands.sort((a, b) => a.querySelectorAll('*').length - b.querySelectorAll('*').length)
          const raw = cands[0]
          return fire(raw?.closest?.('[role="menuitem"],button,[role="button"]') || raw)
        `)
        if (!picked) {
          await clickAt(session, more.x, more.y)
          await sleep(450)
          await domClickButton(`
            const cands = [...document.querySelectorAll('*')].filter((el) => el.children.length === 0 && el.getBoundingClientRect().width > 0 && clean(el.innerText || el.textContent) === '视频生成')
            const raw = cands[cands.length - 1]
            return fire(raw?.closest?.('[role="menuitem"],button,[role="button"]') || raw)
          `)
        }
      }
    }

    const mountEnd = Date.now() + 3200
    while (Date.now() < mountEnd) {
      await sleep(350)
      st = await readToolbarState()
      if (isVideoBar(st)) break
    }
  }

  if (!isVideoBar(st)) {
    throw createDoubaoStructuredError(
      `未能成功激活豆包「视频生成」技能，当前工具栏: ${JSON.stringify(st.buttons.map((b) => b.text))}（非账号故障，未触发冷却）`,
      {
        errorCode: 'TOOLBAR_SWITCH_FAILED',
        retryable: true,
        suggestedAction: 'retry_video_generation',
      }
    )
  }

  // 2) 按需切换 Seedance 模型（自动检测「升级」付费徽标，绝不盲点弹充值窗）
  let availableFreeModels = []
  const findModelBtn = async () => {
    const cur = await readToolbarState()
    return cur.buttons.find((b) => /Seedance/.test(b.text) || /^模型\b/.test(b.text)) || null
  }
  if (modelSpec.id !== 'auto') {
    for (let attempt = 0; attempt < 2; attempt++) {
      const mBtn = await findModelBtn()
      if (!mBtn) break
      const curModel = matchVideoModelFromText(mBtn.text)
      if (curModel?.id === modelSpec.id) break

      // 打开模型下拉菜单
      const readMenuItems = async () => await session.evaluate(`(() => {
        const clean = (s) => (s || '').replace(/\\s+/g, ' ').trim()
        return [...document.querySelectorAll('[role="menuitem"],[role="option"]')]
          .filter((el) => {
            const r = el.getBoundingClientRect()
            return r.width > 60 && r.height > 20 && /Seedance/i.test(clean(el.innerText || el.textContent))
          })
          .map((el) => {
            const r = el.getBoundingClientRect()
            const text = clean(el.innerText || el.textContent)
            return {
              text,
              hasUpgrade: text.includes('升级'),
              disabled: el.getAttribute('aria-disabled') === 'true' || el.getAttribute('data-disabled') !== null,
              x: Math.round(r.left + r.width / 2),
              y: Math.round(r.top + r.height / 2),
            }
          })
      })()`).catch(() => [])

      let items = await readMenuItems()
      if (!items.length) {
        await domClickButton(`
          const el = [...document.querySelectorAll('button,[role="button"]')].find((b) => {
            const r = b.getBoundingClientRect()
            const t = clean(b.innerText || b.textContent)
            return r.width > 0 && r.height > 0 && (/Seedance/.test(t) || /^模型\\b/.test(t))
          })
          return fire(el)
        `)
        await sleep(380)
        items = await readMenuItems()
      }
      if (!items.length) {
        await clickAt(session, mBtn.x, mBtn.y)
        await sleep(420)
        items = await readMenuItems()
      }
      if (!items.length) continue

      availableFreeModels = items
        .filter((it) => !it.hasUpgrade && !it.disabled)
        .map((it) => matchVideoModelFromText(it.text)?.label || it.text)
      const targetItem = items.find((it) => matchVideoModelFromText(it.text)?.id === modelSpec.id)
      if (!targetItem) {
        await closeFloatingMenus()
        throw createDoubaoStructuredError(
          `当前豆包视频模型菜单中未找到「${modelSpec.label}」（当前菜单：${items.map((x) => x.text).join(' | ')}）`,
          {
            errorCode: 'TOOLBAR_SWITCH_FAILED',
            retryable: true,
            suggestedAction: 'choose_supported_seedance_model',
          }
        )
      }
      if (targetItem.hasUpgrade) {
        await closeFloatingMenus()
        const freeHint = availableFreeModels.length
          ? availableFreeModels.join(' / ')
          : 'Seedance 2.0 Mini / Seedance 2.0 Fast'
        throw createDoubaoStructuredError(
          `当前豆包账号的「${modelSpec.label}」模型需要升级会员才能使用（免费可用模型：${freeHint}）。请改传 model="seedance-2.0-mini" 或 "seedance-2.0-fast"，或切换已开通会员的豆包账号。`,
          {
            errorCode: 'MODEL_UPGRADE_REQUIRED',
            retryable: false,
            suggestedAction: 'use_seedance_2_0_mini_or_fast',
          }
        )
      }

      // 精准点击目标模型项
      await domClickButton(`
        const want = ${JSON.stringify(targetItem.text)}
        const el = [...document.querySelectorAll('[role="menuitem"],[role="option"]')].find((x) => x.getBoundingClientRect().width > 0 && clean(x.innerText || x.textContent) === want)
        return fire(el)
      `)
      await sleep(420)
      const afterBtn = await findModelBtn()
      if (matchVideoModelFromText(afterBtn?.text || '')?.id === modelSpec.id) break
      await clickAt(session, targetItem.x, targetItem.y)
      await sleep(420)
    }

    const verifyBtn = await findModelBtn()
    const verifiedModel = matchVideoModelFromText(verifyBtn?.text || '')
    if (verifiedModel?.id !== modelSpec.id) {
      await closeFloatingMenus()
      throw createDoubaoStructuredError(
        `未能成功切换到视频模型「${modelSpec.label}」，当前按钮: ${JSON.stringify(verifyBtn?.text || '')}（非账号故障，未触发冷却）`,
        {
          errorCode: 'TOOLBAR_SWITCH_FAILED',
          retryable: true,
          suggestedAction: 'retry_video_generation',
        }
      )
    }
  }

  // 3) 按需切换画幅比例与时长（4~15s Radix Slider）
  const findParamBtn = async () => {
    const cur = await readToolbarState()
    return cur.buttons.find((b) => /·\s*\d+s\b/.test(b.text) && !/Seedance/.test(b.text))
      || cur.buttons.find((b) => /(?:自动|3:4|4:3|9:16|16:9|1:1|21:9|\b\d{1,2}s\b)/.test(b.text) && !/Seedance|模型/.test(b.text))
      || null
  }
  const parseParamText = (txt = '') => {
    const s = String(txt || '').replace(/\s+/g, ' ').trim()
    const durM = s.match(/\b(\d{1,2})s\b/i)
    const ratioM = s.match(/(自动|3:4|4:3|9:16|16:9|1:1|21:9)/)
    return {
      ratio: ratioM ? (ratioM[1] === '自动' ? 'auto' : ratioM[1]) : '',
      ratioLabel: ratioM ? ratioM[1] : '',
      durationSec: durM ? Number(durM[1]) : null,
    }
  }

  const wantRatioLabel = normRatio ? (normRatio === 'auto' ? '自动' : normRatio) : ''
  const isParamPopoverOpen = async () => Boolean(await session.evaluate(`(() => {
    const isVis = (el) => {
      if (!el) return false
      if (el.getAttribute('data-state') === 'closed' || el.closest?.('[data-state="closed"]')) return false
      const st = getComputedStyle(el)
      if (st.display === 'none' || st.visibility === 'hidden' || Number(st.opacity) === 0 || st.pointerEvents === 'none') return false
      const r = el.getBoundingClientRect()
      return r.width > 120 && r.height > 100
    }
    return [...document.querySelectorAll('[data-radix-popper-content-wrapper],[class*="popover" i],[class*="popup" i],[role="dialog"]')]
      .some((el) => {
        if (!isVis(el)) return false
        const t = (el.innerText || el.textContent || '')
        return t.includes('比例') && t.includes('时长')
      })
  })()`).catch(() => false))

  if (normRatio || normDuration !== null) {
    for (let attempt = 0; attempt < 2; attempt++) {
      const pBtn = await findParamBtn()
      if (!pBtn) break
      const parsed = parseParamText(pBtn.text)
      const ratioOk = !normRatio || parsed.ratio === normRatio
      const durOk = normDuration === null || parsed.durationSec === normDuration
      if (ratioOk && durOk) break

      if (!(await isParamPopoverOpen())) {
        await domClickButton(`
          const el = [...document.querySelectorAll('button,[role="button"]')].find((b) => {
            const r = b.getBoundingClientRect()
            const t = clean(b.innerText || b.textContent)
            return r.width > 0 && r.height > 0 && (/·\\s*\\d+s\\b/.test(t) || t === ${JSON.stringify(pBtn.text)}) && !/Seedance/.test(t)
          })
          return fire(el)
        `)
        await sleep(360)
        if (!(await isParamPopoverOpen())) {
          await clickAt(session, pBtn.x, pBtn.y)
          await sleep(400)
        }
      }

      if (normRatio && !ratioOk) {
        await domClickButton(`
          const want = ${JSON.stringify(wantRatioLabel)}
          const pop = [...document.querySelectorAll('[data-radix-popper-content-wrapper],[class*="popover" i],[class*="popup" i],[role="dialog"]')].find((el) => {
            const r = el.getBoundingClientRect()
            const t = el.innerText || el.textContent || ''
            return r.width > 120 && r.height > 100 && t.includes('比例') && t.includes('时长')
          })
          const scope = pop || document
          const btn = [...scope.querySelectorAll('button,[role="button"]')].find((b) => b.getBoundingClientRect().width > 0 && clean(b.innerText || b.textContent) === want)
          return fire(btn)
        `)
        await sleep(260)
      }

      if (normDuration !== null && !durOk) {
        // 策略 1：逐步派发 ArrowLeft / ArrowRight（每步间隔 55ms 避免 React 批量更新合并丢步）
        const sliderMeta = await session.evaluate(`(() => {
          const s = [...document.querySelectorAll('[role="slider"]')].find((el) => el.getBoundingClientRect().width > 0)
          if (!s) return null
          return {
            min: Number(s.getAttribute('aria-valuemin') ?? 0),
            max: Number(s.getAttribute('aria-valuemax') ?? 11),
            now: Number(s.getAttribute('aria-valuenow') ?? 6),
          }
        })()`).catch(() => null)

        if (sliderMeta) {
          // 豆包 Seedance 时长刻度：min=0 -> 4s, max=11 -> 15s；若未来改为直接存秒数(min=4, max=15)则自动适配
          const isDirectSeconds = sliderMeta.min >= 4 && sliderMeta.max >= 15
          const targetIdx = isDirectSeconds
            ? Math.max(sliderMeta.min, Math.min(sliderMeta.max, normDuration))
            : Math.max(sliderMeta.min, Math.min(sliderMeta.max, sliderMeta.min + (normDuration - VIDEO_DURATION_MIN)))

          for (let step = 0; step < 16; step++) {
            const curVal = await session.evaluate(`(() => {
              const s = [...document.querySelectorAll('[role="slider"]')].find((el) => el.getBoundingClientRect().width > 0)
              if (!s) return null
              const now = Number(s.getAttribute('aria-valuenow'))
              const target = ${Number(targetIdx)}
              if (now === target) return now
              const key = now > target ? 'ArrowLeft' : 'ArrowRight'
              try { s.focus() } catch {}
              s.dispatchEvent(new KeyboardEvent('keydown', { key, code: key, keyCode: key === 'ArrowLeft' ? 37 : 39, bubbles: true, cancelable: true }))
              return now
            })()`).catch(() => null)
            if (curVal === null || curVal === targetIdx) break
            await sleep(60)
          }
          await sleep(180)

          // 策略 2 兜底：若键盘步进未命中目标秒数，按轨道 rect 比例派发 PointerEvent
          const afterCheck = parseParamText((await findParamBtn())?.text || '')
          if (afterCheck.durationSec !== normDuration) {
            const trackGeo = await session.evaluate(`(() => {
              const s = [...document.querySelectorAll('[role="slider"]')].find((el) => el.getBoundingClientRect().width > 0)
              const root = s?.closest?.('[data-orientation="horizontal"],[dir]') || s?.parentElement?.parentElement
              const track = root?.querySelector?.('[data-slot="slider-track"],span[class*="grow"][class*="rounded-full"]') || root
              if (!track) return null
              const r = track.getBoundingClientRect()
              if (r.width < 40) return null
              const ratio = (${Number(targetIdx)} - ${Number(sliderMeta.min)}) / Math.max(1, (${Number(sliderMeta.max)} - ${Number(sliderMeta.min)}))
              const cx = r.left + r.width * ratio
              const cy = r.top + r.height / 2
              const o = { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, button: 0, buttons: 1, pointerId: 1, pointerType: 'mouse', isPrimary: true }
              try { track.dispatchEvent(new PointerEvent('pointerdown', o)) } catch {}
              try { track.dispatchEvent(new PointerEvent('pointermove', o)) } catch {}
              try { track.dispatchEvent(new PointerEvent('pointerup', { ...o, buttons: 0 })) } catch {}
              return { x: Math.round(cx), y: Math.round(cy) }
            })()`).catch(() => null)
            await sleep(220)
            const afterPtr = parseParamText((await findParamBtn())?.text || '')
            if (afterPtr.durationSec !== normDuration && trackGeo) {
              await clickAt(session, trackGeo.x, trackGeo.y)
              await sleep(220)
            }
          }
        }
      }

      // 关闭参数浮层（优先 Escape + 编辑器外部点击；若仍可见，用 DOM toggle 点击参数按钮一次，避免双重点击关了又开）
      await closeFloatingMenus()
      if (await isParamPopoverOpen()) {
        await domClickButton(`
          const el = [...document.querySelectorAll('button,[role="button"]')].find((b) => /·\\s*\\d+s\\b/.test(clean(b.innerText || b.textContent)) && !/Seedance/.test(clean(b.innerText || b.textContent)))
          return fire(el)
        `)
        await sleep(360)
      }
      if (await isParamPopoverOpen()) {
        await clickAt(session, 340, 140)
        await sleep(320)
      }
    }
  }

  const finalState = await readToolbarState()
  const finalModelBtn = finalState.buttons.find((b) => /Seedance/.test(b.text) || /^模型\b/.test(b.text))
  const finalParamBtn = finalState.buttons.find((b) => /·\s*\d+s\b/.test(b.text) && !/Seedance/.test(b.text))
  const activeModelObj = matchVideoModelFromText(finalModelBtn?.text || '')
  const activeParams = parseParamText(finalParamBtn?.text || '')
  return {
    toolbar: finalState.buttons.map((b) => b.text).filter((t) => !['自动', '3:4', '4:3', '9:16', '16:9', '1:1', '21:9'].includes(t)),
    activeModel: activeModelObj?.label || (finalModelBtn?.text || '').replace(/^模型\s*/, '').trim() || 'Seedance 2.0 Mini',
    activeModelId: activeModelObj?.id || (modelSpec.id !== 'auto' ? modelSpec.id : 'seedance-2.0-mini'),
    activeRatio: activeParams.ratio || normRatio || 'auto',
    activeDurationSec: activeParams.durationSec ?? normDuration ?? VIDEO_DURATION_DEFAULT,
    availableFreeModels,
  }
}

/** 确保开启「音乐生成」原生技能（直接点工具栏「音乐生成」或「更多技能 -> 音乐生成」），并清空默认歌词模板。 */
export async function ensureMusicSkill(session) {
  await ensureDialogMode(session)

  const isMusicActive = async () => await session.evaluate(`(() => {
    return [...document.querySelectorAll('button')].some(b => b.getBoundingClientRect().top > 480 && (b.innerText || b.textContent || '').trim() === '模板')
      || [...document.querySelectorAll('div,span')].some(el => el.children.length === 0 && el.getBoundingClientRect().top > 560 && el.getBoundingClientRect().left > 320 && el.getBoundingClientRect().left < 480 && (el.innerText || el.textContent || '').trim() === '音乐生成');
  })()`).catch(() => false)

  if (!(await isMusicActive())) {
    // 若工具栏直接有「音乐生成」按钮则直接点击，否则点「更多技能」再点「音乐生成」
    const directBtn = await session.evaluate(`(() => {
      const el = [...document.querySelectorAll('button,[role="button"]')].find(b => {
        const r = b.getBoundingClientRect();
        return r.width > 40 && r.left > 260 && r.top > 450 && (b.innerText || '').trim() === '音乐生成';
      });
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
    })()`).catch(() => null)

    if (directBtn) {
      await clickAt(session, directBtn.x, directBtn.y)
      await sleep(1000)
    } else {
      const moreBtn = await session.evaluate(`(() => {
        const el = [...document.querySelectorAll('button,[role="button"]')].find(b => {
          const r = b.getBoundingClientRect();
          const t = (b.innerText || '').trim();
          return r.width > 30 && r.left > 260 && r.top > 450 && (t === '更多技能' || t.includes('更多技能'));
        });
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
      })()`).catch(() => null)
      if (!moreBtn) throw new Error('未在豆包对话栏找到「音乐生成」或「更多技能」按钮')
      await clickAt(session, moreBtn.x, moreBtn.y)
      await sleep(800)

      const menuMusic = await session.evaluate(`(() => {
        const el = [...document.querySelectorAll('*')].find(x => {
          const r = x.getBoundingClientRect();
          return x.children.length === 0 && r.width > 20 && r.left > 220 && r.top > 80 && r.top < 620 && (x.innerText || '').trim() === '音乐生成';
        });
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
      })()`).catch(() => null)
      if (!menuMusic) throw new Error('展开「更多技能」后未找到「音乐生成」入口')
      await clickAt(session, menuMusic.x, menuMusic.y)
      await sleep(1000)
    }
  }

  // 清空默认「我想创作一首歌曲...」歌词模板，以便输入纯音乐/自定义提示词
  await clearEditorWithHotkey(session)
  return await isMusicActive()
}

/** 用 Pillow 等比规范化 PNG 尺寸（透明图等比居中留透明边，不透明图等比裁切填满，杜绝拉伸变形），并检测真实透明通道。 */
export function finalizeImageForUrhoX(rawFile, targetPng, targetSize = null, writeXml = true) {
  const py = `
import sys, json, pathlib, xml.etree.ElementTree as ET
from PIL import Image

raw = pathlib.Path(sys.argv[1])
dst = pathlib.Path(sys.argv[2])
size_arg = sys.argv[3] if len(sys.argv) > 3 and sys.argv[3] else ""
write_xml = (sys.argv[4] == "1") if len(sys.argv) > 4 else True

im = Image.open(raw)
if im.mode not in ("RGBA", "RGB"):
    im = im.convert("RGBA")
has_alpha = False
if "A" in im.getbands():
    amin, amax = im.getchannel("A").getextrema()
    has_alpha = (amin < 250)

if size_arg and "x" in size_arg.lower():
    tw, th = [int(x) for x in size_arg.lower().split("x", 1)]
    sw, sh = im.size
    if sw != tw or sh != th:
        src_ratio = sw / max(1, sh)
        dst_ratio = tw / max(1, th)
        if abs(src_ratio - dst_ratio) < 0.03:
            im = im.resize((tw, th), Image.Resampling.LANCZOS)
        elif has_alpha or im.mode == "RGBA":
            # 透明立绘/图标：等比缩放到目标框内并透明居中，严禁压扁拉伸
            scale = min(tw / max(1, sw), th / max(1, sh))
            nw = max(1, int(round(sw * scale)))
            nh = max(1, int(round(sh * scale)))
            resized = im.convert("RGBA").resize((nw, nh), Image.Resampling.LANCZOS)
            canvas = Image.new("RGBA", (tw, th), (0, 0, 0, 0))
            canvas.paste(resized, ((tw - nw) // 2, (th - nh) // 2), resized)
            im = canvas
        else:
            # 不透明背景图：等比放大覆盖并居中裁剪，杜绝拉伸变形
            scale = max(tw / max(1, sw), th / max(1, sh))
            nw = max(tw, int(round(sw * scale)))
            nh = max(th, int(round(sh * scale)))
            resized = im.resize((nw, nh), Image.Resampling.LANCZOS)
            left = (nw - tw) // 2
            top = (nh - th) // 2
            im = resized.crop((left, top, left + tw, top + th))

dst.parent.mkdir(parents=True, exist_ok=True)
im.save(dst, format="PNG")

if write_xml:
    root = ET.Element("texture")
    ET.SubElement(root, "srgb", {"enable": "true"})
    ET.indent(root, space="\\t")
    ET.ElementTree(root).write(dst.with_suffix(".xml"), encoding="utf-8", xml_declaration=True)
print(json.dumps({"width": im.width, "height": im.height, "mode": im.mode, "hasAlpha": has_alpha}))
`
  try {
    const out = execFileSync(resolvePythonBin(), ['-c', py, rawFile, targetPng, targetSize || '', writeXml ? '1' : '0'], {
      encoding: 'utf8',
      timeout: 30000,
      env: { ...process.env, PYTHONUTF8: '1', PYTHONIOENCODING: 'utf-8' },
    }).trim()
    const info = JSON.parse(out)
    return { file: targetPng, width: info.width, height: info.height, mode: info.mode, hasAlpha: info.hasAlpha }
  } catch {
    // macOS 原生 sips 兜底（无 Python Pillow 时也可完成 PNG 转换与尺寸缩放）
    fs.mkdirSync(path.dirname(targetPng), { recursive: true })
    if (process.platform === 'darwin' && fs.existsSync('/usr/bin/sips')) {
      execFileSync('/usr/bin/sips', ['-s', 'format', 'png', rawFile, '--out', targetPng], { stdio: 'ignore', timeout: 20000 })
      if (targetSize && /^\d+x\d+$/i.test(targetSize)) {
        const [tw, th] = targetSize.toLowerCase().split('x')
        execFileSync('/usr/bin/sips', ['-z', th, tw, targetPng], { stdio: 'ignore', timeout: 20000 })
      }
      const props = execFileSync('/usr/bin/sips', ['-g', 'pixelWidth', '-g', 'pixelHeight', '-g', 'hasAlpha', targetPng], {
        encoding: 'utf8',
        timeout: 10000,
      })
      const w = Number((props.match(/pixelWidth:\s*(\d+)/) || [])[1] || 0)
      const h = Number((props.match(/pixelHeight:\s*(\d+)/) || [])[1] || 0)
      const hasAlpha = /hasAlpha:\s*yes/i.test(props)
      if (writeXml) {
        fs.writeFileSync(targetPng.replace(/\.\w+$/, '.xml'), '<?xml version=\'1.0\' encoding=\'utf-8\'?>\n<texture>\n\t<srgb enable="true" />\n</texture>\n', 'utf8')
      }
      return { file: targetPng, width: w, height: h, mode: hasAlpha ? 'RGBA' : 'RGB', hasAlpha }
    }
    fs.copyFileSync(rawFile, targetPng)
    return { file: targetPng, width: 0, height: 0, mode: 'RGBA', hasAlpha: false }
  }
}

/** 跨平台音频转码与响度归一化（复用 env_loader.mjs）。 */
export function finalizeAudioWithFfmpeg(srcMedia, dstAudio, { lufs = -14, trimSec = 0 } = {}) {
  return postprocessAudioCrossPlatform(srcMedia, dstAudio, { lufs, trimSec })
}

/** 只读探测工位 CDP 连接及当前页面状态，保留页面状态未知的情况。 */
export async function getDoubaoStatus(portOrAccount = DEFAULT_CDP_PORT) {
  const isObj = portOrAccount && typeof portOrAccount === 'object'
  const account = isObj ? portOrAccount : (findAccountByPort(portOrAccount) || null)
  const port = Number(isObj ? (portOrAccount.cdpPort ?? portOrAccount.port) : portOrAccount) || DEFAULT_CDP_PORT
  const accountId = account?.id || (isObj ? (portOrAccount.id || '') : '')
  const accountLabel = account?.label || (isObj ? (portOrAccount.label || '') : '')
  const cdpAlive = await isCdpAlive(port)
  const status = {
    ok: false,
    cdpAlive,
    loggedIn: null,
    hasVerification: null,
    ready: false,
    isolatedSilent: true,
    port,
    accountId: accountId || DEFAULT_ACCOUNT_ID,
    accountLabel: accountLabel || '主账号 #1',
    appExe: resolveBrowserExe() || DEFAULT_APP_EXE,
  }
  if (!cdpAlive) {
    const profileDir = account ? getAccountProfileDir(account) : undefined
    const running = await isDoubaoProcessRunning(port, profileDir)
    return { ...status, doubaoRunning: running }
  }
  try {
    const targets = await listTargets(port, { signal: AbortSignal.timeout(STATUS_PROBE_TIMEOUT_MS) })
    if (!Array.isArray(targets)) throw new Error('CDP 页面列表读取失败：返回值结构异常')
    const chatTargets = targets.filter((t) => t?.webSocketDebuggerUrl && isDoubaoChatUrl(t.url))
    const chatTarget = chatTargets.find((t) => t.type === 'page') || chatTargets[0]
    if (chatTarget) {
      const { loggedIn, hasVerification, accountHint, href } =
        await DoubaoBridge.probePageSnapshot(chatTarget, STATUS_PROBE_TIMEOUT_MS)
      return {
        ...status,
        ok: true,
        loggedIn,
        hasVerification,
        accountHint,
        href,
        ready: loggedIn === true && !hasVerification,
      }
    }
    const blankTarget = targets.find((t) => t?.type === 'page' && t.webSocketDebuggerUrl && isBlankTargetUrl(t.url))
    if (blankTarget) {
      // 休眠待命页只读取 Cookie Store，保持 WebContent 休眠。
      const loggedIn = await probeSleepingCookies(blankTarget.webSocketDebuggerUrl)
      return {
        ...status,
        ok: true,
        loggedIn,
        accountHint: account?.accountHint || '',
        ready: loggedIn,
        sleeping: true,
        href: 'about:blank',
      }
    }
    return { ...status, error: 'CDP 在线，等待豆包聊天页可读' }
  } catch (error) {
    return { ...status, error: String(error?.message || error) }
  }
}

/** 并发探测账号池内全部豆包隔离工位的实时健康状态，并返回聚合后的 `poolState` 与兼容单工位摘要。 */
export async function getAllDoubaoStatuses({ pendingById = null } = {}) {
  const pool = loadAccountPool()
  const rawStatuses = await Promise.all(
    pool.accounts.map(async (acc) => {
      const st = await getDoubaoStatus(acc).catch((e) => ({
        ok: false,
        cdpAlive: false,
        loggedIn: null,
        hasVerification: null,
        ready: false,
        port: acc.cdpPort,
        accountId: acc.id,
        accountLabel: acc.label,
        error: String(e?.message || e),
      }))
      const pending = pendingById instanceof Map
        ? (pendingById.get(acc.id) || 0)
        : (Number(pendingById?.[acc.id]) || 0)
      return { ...st, pending }
    })
  )
  const liveById = new Map()
  for (const st of rawStatuses) {
    liveById.set(st.accountId, st)
    // 非忙碌账号根据只读探活自动自愈 offline/login_required；若检测到人机验证弹窗，即使当前账号忙碌也立即落盘暂停标记，避免继续派发新任务
    if (st.cdpAlive && typeof st.hasVerification === 'boolean' && (!st.pending || st.hasVerification)) {
      syncAccountLiveProbe(st.accountId, {
        cdpAlive: st.cdpAlive,
        loggedIn: st.pending ? null : st.loggedIn,
        hasVerification: st.hasVerification,
        accountHint: st.pending ? '' : (st.accountHint || ''),
      })
    }
  }
  const poolState = getAccountPoolPublicState(liveById)
  const enabledLive = poolState.accounts.filter((a) => a.enabled)
  const readyAccounts = enabledLive.filter((a) => a.cdpAlive && a.loggedIn === true && !a.hasVerification && a.status !== 'needs_verify')
  const verifyAccounts = enabledLive.filter((a) => a.hasVerification || a.status === 'needs_verify')
  const needLoginAccounts = enabledLive.filter((a) => a.cdpAlive && a.loggedIn === false)
  const onlineAccounts = enabledLive.filter((a) => a.cdpAlive)
  const imageReady = readyAccounts.length > 0

  let imageRecoveryHint = null
  if (enabledLive.length === 0) {
    imageRecoveryHint = '当前没有已启用的豆包账号。请在「随心百宝 → 豆包媒体 → 账号池」启用或新增至少 1 个账号。'
  } else if (!imageReady) {
    if (verifyAccounts.length > 0) {
      const names = verifyAccounts.map((a) => `「${a.label}」(CDP ${a.cdpPort})`).join('、')
      imageRecoveryHint = `豆包账号 ${names} 需手动完成人机/安全验证。请在「随心百宝 → 豆包媒体 → 账号池」打开对应前台窗口完成验证后切回后台。`
    } else if (onlineAccounts.length === 0) {
      const ports = enabledLive.map((a) => a.cdpPort).join(', ')
      imageRecoveryHint = `独立静默豆包工位 (CDP ${ports}) 未启动。请在「随心百宝 → 豆包媒体」点击「一键启动」（纯后台静默运行，不打扰日常浏览器与个人豆包）。`
    } else if (needLoginAccounts.length > 0) {
      const names = needLoginAccounts.map((a) => `「${a.label}」(CDP ${a.cdpPort})`).join('、')
      imageRecoveryHint = `豆包账号 ${names} 尚未登录。请在「随心百宝 → 豆包媒体 → 账号池」点击对应账号的「扫码登录」。`
    }
  } else if (verifyAccounts.length > 0) {
    const names = verifyAccounts.map((a) => `「${a.label}」(CDP ${a.cdpPort})`).join('、')
    imageRecoveryHint = `当前有 ${readyAccounts.length}/${enabledLive.length} 个账号就绪；另有 ${names} 待手动完成人机验证（已自动暂停分配新任务）。`
  }

  const primaryRaw =
    rawStatuses.find((s) => s.ready && pool.accounts.find((a) => a.id === s.accountId)?.enabled) ||
    rawStatuses.find((s) => s.accountId === DEFAULT_ACCOUNT_ID) ||
    rawStatuses[0] ||
    { ok: false, cdpAlive: false, loggedIn: null, hasVerification: null, ready: false, port: DEFAULT_CDP_PORT }

  return {
    accounts: rawStatuses,
    liveById,
    poolState,
    imageReady,
    readyCount: readyAccounts.length,
    primaryStatus: primaryRaw,
    imageRecoveryHint,
  }
}

/**
 * 主动刷新豆包账号池状态与每日额度（支持定时调度与手动触发）：
 *   - 严格跳过手动停用 (`enabled === false`) 的账号（除非显式传 `id` 仅做只读查看，也绝不改 `enabled`）；
 *   - 跳过正在排队执行 (`pending > 0`) 的账号避免干扰生图；
 *   - 冷却到期/跨天自动恢复 `exhausted` 账号；`needs_verify` 绝不自动解除。
 */
export async function refreshDoubaoAccountPool({ id = '', pendingById = null, onlyEnabled = true } = {}) {
  const beforePool = loadAccountPool()
  const wasPausedById = new Map(beforePool.accounts.map((a) => [a.id, Boolean(a.autoPaused || a.status === 'exhausted')]))
  refreshExpiredAccountCooldowns(beforePool)

  const targetId = sanitizeAccountId(id)
  const targets = beforePool.accounts.filter((acc) => {
    if (targetId) return acc.id === targetId
    return onlyEnabled ? acc.enabled : true
  })

  const checkedIds = []
  const liveById = new Map()
  await Promise.all(targets.map(async (acc) => {
    const pending = pendingById instanceof Map
      ? (pendingById.get(acc.id) || 0)
      : (Number(pendingById?.[acc.id]) || 0)
    if (pending > 0) {
      return
    }
    checkedIds.push(acc.id)
    const st = await getDoubaoStatus(acc).catch((e) => ({
      ok: false,
      cdpAlive: false,
      loggedIn: null,
      hasVerification: null,
      ready: false,
      port: acc.cdpPort,
      accountId: acc.id,
      accountLabel: acc.label,
      error: String(e?.message || e),
    }))
    liveById.set(acc.id, { ...st, pending: 0 })
    if (acc.enabled && st.cdpAlive && typeof st.hasVerification === 'boolean') {
      syncAccountLiveProbe(acc.id, {
        cdpAlive: st.cdpAlive,
        loggedIn: st.loggedIn,
        hasVerification: st.hasVerification,
        accountHint: st.accountHint || '',
      })
    }
  }))

  const checkedAt = touchAccountPoolRefreshed(checkedIds)
  const poolState = getAccountPoolPublicState(liveById)
  let recoveredCount = 0
  let autoPausedCount = 0
  for (const item of poolState.accounts) {
    if (!item.enabled) continue
    const beforePaused = wasPausedById.get(item.id) || false
    if (beforePaused && !item.autoPaused && item.status === 'healthy') recoveredCount++
    if (!beforePaused && item.autoPaused) autoPausedCount++
  }

  return {
    ok: true,
    checkedAt,
    checkedCount: checkedIds.length,
    recoveredCount,
    autoPausedCount,
    state: poolState,
  }
}

/** 构造临时自定义端口账号对象（兼容 CLI 显式传 --cdp <非池内端口>）。 */
function buildAdhocAccount(port) {
  const p = Number(port) || DEFAULT_CDP_PORT
  const matched = findAccountByPort(p)
  if (matched) return matched
  return {
    id: `port_${p}`,
    label: `CDP ${p}`,
    cdpPort: p,
    sessionId: `doubao-media-port-${p}`,
    profileDirName: DEFAULT_PROFILE_DIR_NAME_FALLBACK,
    enabled: true,
    status: 'healthy',
    isAdhoc: true,
  }
}
const DEFAULT_PROFILE_DIR_NAME_FALLBACK = 'chrome-profile'

/**
 * 严格解析已有会话（conversationId）所属的绑定豆包账号：
 *   1. 优先命中 `doubao_sessions.json` 中记录的 `accountId`（强绑定，绝不跨号串话）；
 *   2. 若调用方同时显式传入了不同的 `accountId`，直接报 `ACCOUNT_MISMATCH`；
 *   3. 若账本尚无绑定（如升级前的旧会话或直接在豆包侧栏新建的会话），则按主账号优先顺序
 *      并发/轻量扫描在线账号的实时侧边栏自动识别归属，并立即回填绑定到账本！
 */
export async function resolveConversationAccount(
  conversationId,
  { accountId = '', cdp = null, allowLiveProbe = true, busyAccountIds = null } = {}
) {
  const convId = String(conversationId || '').trim()
  const reqAccId = sanitizeAccountId(accountId)
  const pool = loadAccountPool()
  const ledger = convId ? findSessionLedgerEntry(convId) : null

  // 1) 显式指定了非空 cdp 端口（如 CLI --cdp）且未指定 accountId
  if (cdp !== null && cdp !== undefined && Number(cdp) > 0 && !reqAccId) {
    const byPort = findAccountByPort(Number(cdp))
    if (!byPort) {
      return { account: buildAdhocAccount(Number(cdp)), source: 'explicit-cdp', ledger }
    }
    if (ledger?.accountId && ledger.accountId !== byPort.id) {
      const bound = pool.accounts.find((a) => a.id === ledger.accountId)
      throw createDoubaoStructuredError(
        `会话 ${convId} 已绑定账号 ${formatAccountTag(bound || { id: ledger.accountId, label: ledger.accountLabel, cdpPort: ledger.cdpPort })}，与指定端口 CDP ${cdp} 不一致`,
        {
          errorCode: 'ACCOUNT_MISMATCH',
          retryable: false,
          suggestedAction: 'omit_cdp_to_auto_route_bound_account',
          conversationId: convId,
          accountId: ledger.accountId,
          accountLabel: bound?.label || ledger.accountLabel || ledger.accountId,
          cdpPort: bound?.cdpPort || ledger.cdpPort || null,
        }
      )
    }
  }

  // 2) 账本已有强绑定 accountId
  if (ledger?.accountId) {
    const boundId = sanitizeAccountId(ledger.accountId)
    if (reqAccId && reqAccId !== boundId) {
      const boundAcc = pool.accounts.find((a) => a.id === boundId)
      throw createDoubaoStructuredError(
        `会话 ${convId} 已绑定到账号「${boundAcc?.label || ledger.accountLabel || boundId}」，不能使用「${reqAccId}」续接（豆包会话不支持跨账号访问）`,
        {
          errorCode: 'ACCOUNT_MISMATCH',
          retryable: false,
          suggestedAction: 'continue_with_bound_account_or_omit_account_id',
          conversationId: convId,
          accountId: boundId,
          accountLabel: boundAcc?.label || ledger.accountLabel || boundId,
          cdpPort: boundAcc?.cdpPort || ledger.cdpPort || null,
        }
      )
    }
    const boundAcc = pool.accounts.find((a) => a.id === boundId)
    if (!boundAcc) {
      throw createDoubaoStructuredError(
        `会话 ${convId} 原绑定账号「${ledger.accountLabel || boundId}」(ID: ${boundId}) 已被移除，无法续接该会话`,
        {
          errorCode: 'BOUND_ACCOUNT_NOT_FOUND',
          retryable: false,
          suggestedAction: 'start_new_conversation',
          conversationId: convId,
          accountId: boundId,
          accountLabel: ledger.accountLabel || boundId,
          cdpPort: ledger.cdpPort || null,
        }
      )
    }
    return { account: boundAcc, source: 'ledger', ledger }
  }

  // 3) 账本暂无 accountId，但调用方显式指定了 accountId
  if (reqAccId) {
    const chosen = pool.accounts.find((a) => a.id === reqAccId)
    if (!chosen) {
      throw createDoubaoStructuredError(`未找到指定的豆包账号 ID: ${accountId}`, {
        errorCode: 'ACCOUNT_NOT_FOUND',
        retryable: false,
        suggestedAction: 'call_doubao_account_pool_list',
        conversationId: convId || null,
      })
    }
    return { account: chosen, source: 'explicit', ledger }
  }

  // 4) 账本含旧版 cdpPort 字段
  if (ledger?.cdpPort) {
    const byPort = pool.accounts.find((a) => a.cdpPort === Number(ledger.cdpPort))
    if (byPort) {
      return { account: byPort, source: 'ledger-port', ledger }
    }
  }

  // 5) 只有一个账号时直接命中
  if (pool.accounts.length === 1) {
    return { account: pool.accounts[0], source: 'single-account', ledger }
  }

  // 6) 多账号且未记录归属：轻量扫描在线账号实时侧栏自动定位并回填绑定
  if (allowLiveProbe && convId) {
    const probeOrder = [
      ...pool.accounts.filter((a) => a.id === DEFAULT_ACCOUNT_ID),
      ...pool.accounts.filter((a) => a.id !== DEFAULT_ACCOUNT_ID && a.enabled),
      ...pool.accounts.filter((a) => a.id !== DEFAULT_ACCOUNT_ID && !a.enabled),
    ]
    const browserExe = resolveBrowserExe() || DEFAULT_APP_EXE
    for (const acc of probeOrder) {
      if (busyAccountIds && busyAccountIds.has(acc.id)) continue
      if (!(await isCdpAlive(acc.cdpPort, 1000))) continue
      const lock = new FileLock(getAccountLockFile(acc.id))
      let locked = false
      try {
        await lock.acquire({ timeoutMs: 2200, pollMs: 200 })
        locked = true
        const bridge = new DoubaoBridge({
          port: acc.cdpPort,
          appExe: browserExe,
          autoLaunch: false,
          sessionFile: getAccountSessionFile(acc.id),
          profileDir: getAccountProfileDir(acc),
        })
        try {
          await bridge.connect()
          const curId = await bridge.currentConversationId().catch(() => null)
          if (curId === convId) {
            const title = await bridge.getCurrentConversationTitle().catch(() => '')
            bindSessionAccount(convId, acc, { title })
            return { account: acc, source: 'active-discovered', ledger }
          }
          const rows = await bridge.listConversations(50).catch(() => [])
          const hit = rows.find((r) => String(r.conversationId) === convId)
          if (hit) {
            bindSessionAccount(convId, acc, { title: hit.title })
            return { account: acc, source: 'sidebar-discovered', ledger }
          }
        } finally {
          bridge.close()
        }
      } catch {
        // 单个账号探测失败不阻断继续查其他账号
      } finally {
        if (locked) lock.release()
      }
    }
  }

  // 7) 升级前旧账本记录（无 accountId）平滑回退主账号 default
  if (ledger) {
    const def = getDefaultAccount()
    return { account: def, source: 'legacy-ledger-default', ledger }
  }

  const candidatesText = pool.accounts.map((a) => `${a.label}(id=${a.id}, port=${a.cdpPort})`).join('、')
  throw createDoubaoStructuredError(
    `未找到会话 ${convId} 的绑定账号，且在当前在线账号侧边栏中均未发现该会话。请先同步侧栏，或显式传入 account_id（当前账号：${candidatesText}）。`,
    {
      errorCode: 'CONVERSATION_OWNER_UNKNOWN',
      retryable: false,
      suggestedAction: 'call_doubao_list_conversations_or_pass_account_id',
      conversationId: convId,
    }
  )
}

async function generateOneImage(bridge, {
  prompt,
  outPath,
  ratio = '1:1',
  transparent = undefined,
  background = undefined,
  size = '',
  refImages = [],
  timeoutMs = 180000,
  newChat = true,
  conversationId = '',
  autoRetryOnRefDrop = true,
  writeXml = true,
  account = null,
}) {
  const t0 = Date.now()
  const targetConvId = String(conversationId || '').trim()
  const isContinuing = Boolean(targetConvId)
  const prevLedger = isContinuing ? findSessionLedgerEntry(targetConvId) : null
  const accMeta = account ? {
    accountId: account.id,
    accountLabel: account.label || account.id,
    cdpPort: account.cdpPort || bridge.port,
  } : {
    accountId: DEFAULT_ACCOUNT_ID,
    accountLabel: '主账号 #1',
    cdpPort: bridge.port,
  }

  // 续接会话且调用方未显式传比例/背景模式时，智能继承上一轮设置
  const effectiveRatio = ratio || prevLedger?.ratio || '1:1'
  const effectiveBackground = background !== undefined
    ? background
    : (transparent === undefined && isContinuing && prevLedger?.backgroundMode ? prevLedger.backgroundMode : undefined)
  const bgIntent = resolveTransparentIntent({ prompt, transparent, background: effectiveBackground })
  const wantTransparent = bgIntent.transparent

  // 先校验并预处理所有参考图（转绝对路径，避免 40x40 校验失败）
  const preparedRefs = prepareRefImagesForDoubao(refImages)

  // 只读检测是否已处于人机/安全验证状态（绝不点击/关闭/绕过，直接快速失败提示手动处理）
  if (await bridge.detectVerificationChallenge()) {
    throw createDoubaoStructuredError(buildVerificationRequiredMsg(account, targetConvId), {
      errorCode: 'VERIFICATION_REQUIRED',
      retryable: false,
      suggestedAction: 'open_visible_window_and_verify_manually',
      conversationId: targetConvId || null,
      ...accMeta,
    })
  }

  // 关闭可能遗留的首次引导弹窗或图片预览浮层（已显式跳过验证弹窗）
  await dismissBlockingModals(bridge.session)
  await pressEsc(bridge.session)
  await sleep(200)

  if (isContinuing) {
    const opened = await bridge.openSessionById(targetConvId)
    if (!opened) {
      throw createDoubaoStructuredError(
        `未能在绑定账号 ${formatAccountTag(account)} 中打开指定豆包会话 conversation_id=${targetConvId}`,
        {
          errorCode: 'CONVERSATION_NOT_FOUND',
          retryable: false,
          suggestedAction: 'call_doubao_list_conversations_or_start_new_chat',
          conversationId: targetConvId,
          ...accMeta,
        }
      )
    }
    await sleep(600)
  } else if (newChat) {
    await bridge.exitProjectContext().catch(() => {})
    await bridge.newChat()
    await sleep(600)
  }

  let toolbar = await ensureSeedreamSettings(bridge.session, { ratio: effectiveRatio, transparent: wantTransparent, allowResetToHome: !isContinuing })
  const bgMismatch = () =>
    (wantTransparent && !toolbar.some((t) => t.includes('透明背景'))) ||
    (!wantTransparent && toolbar.some((t) => t.includes('透明背景')))
  // 若首次工具栏为空或背景开关未命中，先自动同工位刷新/重进一次兜底（不直接失败）
  if (bgMismatch() || (!toolbar.length && newChat && !isContinuing)) {
    console.error(`[doubao-media] ${formatAccountTag(account)} 工具栏首次未就绪 (${JSON.stringify(toolbar)})，正在自动等待并重试切换...`)
    if (newChat && !isContinuing) {
      await bridge.newChat().catch(() => {})
    }
    await sleep(1200)
    await dismissBlockingModals(bridge.session)
    toolbar = await ensureSeedreamSettings(bridge.session, { ratio: effectiveRatio, transparent: wantTransparent, waitToolbarMs: 10000, allowResetToHome: !isContinuing })
  }
  if (wantTransparent && !toolbar.some((t) => t.includes('透明背景'))) {
    throw createDoubaoStructuredError(`未能成功开启豆包「透明背景」开关，当前工具栏: ${JSON.stringify(toolbar)}（非账号故障，未触发冷却）`, {
      errorCode: 'TOOLBAR_SWITCH_FAILED',
      retryable: true,
      suggestedAction: 'retry_image_generation',
      conversationId: await bridge.currentConversationId().catch(() => null),
      ...accMeta,
    })
  }
  if (!wantTransparent && toolbar.some((t) => t.includes('透明背景'))) {
    throw createDoubaoStructuredError(`未能成功切回豆包「保留背景」开关，当前工具栏: ${JSON.stringify(toolbar)}（非账号故障，未触发冷却）`, {
      errorCode: 'TOOLBAR_SWITCH_FAILED',
      retryable: true,
      suggestedAction: 'retry_image_generation',
      conversationId: await bridge.currentConversationId().catch(() => null),
      ...accMeta,
    })
  }
  if (preparedRefs.length) {
    await bridge.attachImages(preparedRefs)
  }

  await bridge.waitForImagesStable({ quietMs: 800, maxMs: 5000 })
  const beforeSnap = await bridge.getTurnSnapshot()
  const beforeKeys = (await bridge.collectImageUrls().catch(() => [])).map(imageKey)
  await bridge.type(prompt)
  await bridge.waitForSendReady(25000)
  try {
    await bridge.submit()
  } catch (sendErr) {
    const sendCode = String(sendErr?.errorCode || 'SEND_FAILED').toUpperCase()
    if (sendCode === 'VERIFICATION_REQUIRED') {
      throw createDoubaoStructuredError(buildVerificationRequiredMsg(account, targetConvId), {
        errorCode: 'VERIFICATION_REQUIRED',
        retryable: false,
        suggestedAction: 'open_visible_window_and_verify_manually',
        conversationId: targetConvId || null,
        ...accMeta,
      })
    }
    // 发送失败时清理未发出的草稿与附件，防止残留叠字叠图污染下一次请求
    await bridge.clearComposer({ clearAttachments: !isContinuing || preparedRefs.length > 0 }).catch(() => {})
    throw createDoubaoStructuredError(String(sendErr?.message || sendErr), {
      errorCode: sendCode,
      retryable: sendErr?.retryable !== false,
      suggestedAction: sendCode === 'RATE_LIMITED' ? 'wait_or_switch_account' : 'retry_image_generation',
      conversationId: (await bridge.currentConversationId().catch(() => null)) || targetConvId || null,
      ...accMeta,
    })
  }

  const activeConvId = (await bridge.waitForConversationId(8000)) || targetConvId || null
  await bridge.rememberSession()

  const baseline = new Set(beforeKeys)
  await sleep(1200)
  // 仅当续接或同会话复用时补充基线；全新对话不应有历史图
  if (!newChat || isContinuing) {
    for (const u of await bridge.collectImageUrls().catch(() => [])) baseline.add(imageKey(u))
  }

  let result = await bridge.waitForTurnResult([...baseline], beforeSnap.receiveCount, {
    expectImage: true,
    beforeReply: beforeSnap.latestReply || '',
    timeoutMs,
  })

  let autoRecovered = false
  let autoRecoveryReason = ''
  let autoRetryAttempted = false

  // 智能自愈 1：若上传了参考图但豆包回复「没有拿到你上传的图片 / 请重新上传」，自动在同一会话补传参考图并重试一次！
  if (!result.ok && result.errorCode === 'REF_IMAGE_NOT_RECEIVED' && preparedRefs.length > 0 && autoRetryOnRefDrop !== false) {
    autoRetryAttempted = true
    console.error(`[doubao-media] 检测到豆包未拿到参考图 (${result.conversationId || activeConvId})，正在自动同会话重传 ${preparedRefs.length} 张参考图并自愈重试...`)
    await dismissBlockingModals(bridge.session)
    await ensureSeedreamSettings(bridge.session, { ratio: effectiveRatio, transparent: wantTransparent }).catch(() => {})
    await bridge.attachImages(preparedRefs)
    await sleep(600)
    const snap2 = await bridge.getTurnSnapshot()
    const keys2 = (await bridge.collectImageUrls().catch(() => [])).map(imageKey)
    const retryPrompt = `已重新上传全部 ${preparedRefs.length} 张参考图，请严格按照上一条提示词要求直接生成最终图片（不要仅文字回复）。`
    await bridge.type(retryPrompt)
    await bridge.waitForSendReady(20000)
    await bridge.submit()
    await sleep(1000)
    const retryRes = await bridge.waitForTurnResult(keys2, snap2.receiveCount, {
      expectImage: true,
      beforeReply: snap2.latestReply || '',
      timeoutMs,
    })
    result = retryRes
    if (retryRes.ok) {
      autoRecovered = true
      autoRecoveryReason = 'ref_image_reattach'
    }
  }

  // 智能自愈 2：若豆包因未进入「图片生成」技能而纯文字回复「当前不能调用画图功能 / 已生成代码」，
  // 自动重新点亮「图片生成」胶囊并在同会话追问重试 1 次（绝不重试版权/安全拒答 POLICY_REFUSED 与反问 NEEDS_CLARIFICATION）！
  const replyHead = String(result.assistantReply || '').replace(/\s+/g, ' ').slice(0, 160)
  const missedImageSkill =
    !result.ok &&
    !autoRetryAttempted &&
    result.errorCode === 'TEXT_ONLY_REPLY' &&
    /(?:不能|无法|没办法)直接调用(?:画图|图像生成|绘图)|没有直接生成图像的?(?:绘图)?(?:调用)?能力|无法直接执行图片迭代|已生成代码/.test(replyHead)
  if (missedImageSkill) {
    autoRetryAttempted = true
    console.error(`[doubao-media] 检测到豆包未切入「图片生成」模式 (${result.conversationId || activeConvId})，正在自动重开「图片生成」技能并同会话兜底重试 1 次...`)
    await dismissBlockingModals(bridge.session)
    const tbRetry = await ensureSeedreamSettings(bridge.session, {
      ratio: effectiveRatio,
      transparent: wantTransparent,
      waitToolbarMs: 6000,
    }).catch(() => [])
    const hasSkillNow = tbRetry.some((t) => /Seedream|比例|保留背景|透明背景/.test(t))
    if (hasSkillNow) {
      await sleep(500)
      const snap2 = await bridge.getTurnSnapshot()
      const keys2 = (await bridge.collectImageUrls().catch(() => [])).map(imageKey)
      await bridge.type('请直接使用「图片生成」工具按上一条要求输出最终成品图，不要仅回复文字、提示词或代码。')
      await bridge.waitForSendReady(20000)
      await bridge.submit()
      await sleep(1000)
      const retryRes = await bridge.waitForTurnResult(keys2, snap2.receiveCount, {
        expectImage: true,
        beforeReply: snap2.latestReply || '',
        timeoutMs,
      })
      result = retryRes
      if (retryRes.ok) {
        autoRecovered = true
        autoRecoveryReason = 'skill_mode_retry'
      }
    }
  }

  const finalConvId = result.conversationId || activeConvId || (await bridge.currentConversationId().catch(() => null))
  const finalTitle = sanitizeConversationTitle(result.conversationTitle)
    || sanitizeConversationTitle(await bridge.getCurrentConversationTitle().catch(() => ''))
    || sanitizeConversationTitle(prevLedger?.title)
    || ''

  if (!result.ok || !result.urls?.length) {
    const errCode = result.errorCode || (result.timeout ? 'TIMEOUT' : 'NO_IMAGE_RETURNED')
    // 若全新对话超时且未产生 conversationId，清理可能残留的草稿与参考图，防止下次请求叠加
    if (errCode === 'TIMEOUT' && !finalConvId && !isContinuing) {
      await bridge.clearComposer({ clearAttachments: true }).catch(() => {})
    }
    if (finalConvId) {
      upsertSessionLedger({
        conversationId: finalConvId,
        title: finalTitle,
        ...accMeta,
        lastPrompt: prompt,
        lastAssistantReply: result.assistantReply || '',
        followUp: result.followUp || null,
        ratio: effectiveRatio,
        transparent: wantTransparent,
        backgroundMode: bgIntent.backgroundMode,
        incrementTurn: true,
        status: 'error',
        errorCode: errCode,
        suggestedAction: result.suggestedAction || 'continue_conversation_or_retry',
      })
    }
    const errMsg = errCode === 'VERIFICATION_REQUIRED'
      ? buildVerificationRequiredMsg(account, finalConvId || targetConvId)
      : (result.error || ('豆包未返回图片: ' + (result.timeout ? '等待超时' : String(result.assistantReply || result.pageText || '').slice(-220))))
    throw createDoubaoStructuredError(
      errMsg,
      {
        errorCode: errCode,
        retryable: Boolean(result.retryable),
        suggestedAction: result.suggestedAction || 'continue_conversation_or_retry',
        assistantReply: result.assistantReply || '',
        followUp: result.followUp || null,
        conversationId: finalConvId,
        conversationTitle: finalTitle,
        autoRetryAttempted,
        ...accMeta,
      }
    )
  }

  // 取最新（最后一个）生成的图片，避免旧消息残影
  const targetKeys = result.keys.length ? [result.keys[result.keys.length - 1]] : result.keys
  let urls = result.urls.filter((u) => targetKeys.includes(imageKey(u)))
  if (!urls.length) urls = [result.urls[result.urls.length - 1]]

  let resolution = 'thumb'
  try {
    const originals = await bridge.ensureOriginalUrls(targetKeys)
    const keySet = new Set(targetKeys)
    const matched = originals.filter((u) => keySet.has(imageKey(u)))
    if (matched.length) {
      urls = matched
      resolution = 'original'
    }
  } catch { /* fallback */ }

  const tmpDir = path.join(getDataDir(), 'doubao_raw')
  fs.mkdirSync(tmpDir, { recursive: true })
  const rawFile = path.join(tmpDir, `raw_${Date.now()}.png`)
  const absOut = path.resolve(WORKSPACE_ROOT, outPath)
  let downloadedFile = ''
  let fin
  try {
    const dl = await downloadImage(urls[urls.length - 1], rawFile)
    downloadedFile = dl?.file || ''
    fin = finalizeImageForUrhoX(dl.file, absOut, size, writeXml)
  } finally {
    removeTempFileQuietly(downloadedFile, absOut)
    removeTempFileQuietly(rawFile, absOut)
  }

  const ledger = finalConvId ? upsertSessionLedger({
    conversationId: finalConvId,
    title: finalTitle,
    ...accMeta,
    lastOutFile: fin.file,
    lastPrompt: prompt,
    lastAssistantReply: result.assistantReply || '',
    followUp: result.followUp || null,
    ratio: effectiveRatio,
    transparent: wantTransparent,
    backgroundMode: bgIntent.backgroundMode,
    incrementTurn: true,
    status: 'ok',
    errorCode: null,
    suggestedAction: null,
  }) : null

  return {
    ok: true,
    provider: 'doubao-cdp',
    model: 'doubao-seedream-5-5',
    ...accMeta,
    file: path.relative(WORKSPACE_ROOT, fin.file).replace(/\\/g, '/'),
    absFile: fin.file,
    width: fin.width,
    height: fin.height,
    mode: fin.mode,
    hasAlpha: fin.hasAlpha,
    backgroundMode: bgIntent.backgroundMode,
    transparentSource: bgIntent.source,
    ratio: effectiveRatio,
    resolution,
    toolbar,
    conversationId: finalConvId,
    conversationTitle: finalTitle,
    assistantReply: result.assistantReply || '',
    followUp: result.followUp || { hasFollowUpOptions: false, options: [] },
    turnCount: ledger?.turnCount || 1,
    autoRecovered,
    ...(autoRecoveryReason ? { autoRecoveryReason } : {}),
    canContinue: Boolean(finalConvId),
    seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
  }
}

async function executeImageOnAccount(account, {
  prompt,
  out,
  ratio,
  transparent,
  background,
  size,
  refs,
  timeout,
  useNewChat,
  hasExplicitConv,
  conversationId,
  autoRetryOnRefDrop,
  writeXml,
  allowAutoLaunch = true,
  runInAccountQueue = null,
  poolFailover = false,
  skipPauseCheck = false,
}) {
  const execCore = async () => {
    // 拿到队列执行权后先重读磁盘复查账号状态，避免排队期间已被前序任务标为 needs_verify / disabled / login_required 仍继续抢锁连 CDP
    assertAccountReadyBeforeCdp(account, {
      conversationId,
      isBound: hasExplicitConv,
      recheckFromDisk: true,
      poolFailover,
      skipPauseCheck,
    })
    const lock = new FileLock(getAccountLockFile(account.id))
    await lock.acquire()
    const profileDir = getAccountProfileDir(account)
    const sessionFile = getAccountSessionFile(account.id)
    const bridge = new DoubaoBridge({
      port: account.cdpPort,
      appExe: resolveBrowserExe() || DEFAULT_APP_EXE,
      autoLaunch: allowAutoLaunch,
      reuseSession: !useNewChat && !hasExplicitConv,
      sessionFile,
      profileDir,
    })
    try {
      // 跨进程等待文件锁后再次轻量复查磁盘状态
      assertAccountReadyBeforeCdp(account, {
        conversationId,
        isBound: hasExplicitConv,
        recheckFromDisk: true,
        poolFailover,
        skipPauseCheck,
      })
      let lastConnErr = null
      for (let attempt = 0; attempt < 2; attempt++) {
        try {
          await bridge.connect()
          lastConnErr = null
          break
        } catch (connErr) {
          lastConnErr = connErr
          bridge.close()
          // 仅在尚未发送任何消息前、且端口仍在线时自动重连 1 次以抵御 CDP 瞬时闪断
          if (attempt === 0 && (await isCdpAlive(account.cdpPort, 1000))) {
            await sleep(800)
            continue
          }
          break
        }
      }
      if (lastConnErr) {
        throw createDoubaoStructuredError(
          `豆包账号 ${formatAccountTag(account)} 连接失败：${String(lastConnErr?.message || lastConnErr)}`,
          {
            errorCode: hasExplicitConv ? 'BOUND_ACCOUNT_OFFLINE' : 'CDP_UNREACHABLE',
            retryable: !hasExplicitConv,
            suggestedAction: 'start_account_worker',
            conversationId: conversationId || null,
            accountId: account.id,
            accountLabel: account.label,
            cdpPort: account.cdpPort,
          }
        )
      }
      if ((await bridge.isLoggedIn()) === false) {
        throw createDoubaoStructuredError(buildLoginRequiredMsg(account), {
          errorCode: 'LOGIN_REQUIRED',
          retryable: false,
          suggestedAction: 'login_silent_worker_once',
          conversationId: conversationId || null,
          accountId: account.id,
          accountLabel: account.label,
          cdpPort: account.cdpPort,
        })
      }
      if (!useNewChat && !hasExplicitConv) {
        await bridge.ensureSession()
      }
      const res = await generateOneImage(bridge, {
        prompt,
        outPath: out,
        ratio: hasExplicitConv ? (ratio || '') : (ratio || '1:1'),
        transparent,
        background,
        size,
        refImages: refs,
        timeoutMs: timeout,
        newChat: useNewChat,
        conversationId,
        autoRetryOnRefDrop,
        writeXml,
        account,
      })
      const accountHint = await bridge.getAccountHint().catch(() => '')
      if (!account.isAdhoc) {
        recordAccountSuccess(account.id, { accountHint })
      }
      return res
    } catch (err) {
      if (!account.isAdhoc && !err?.skipAccountFailureRecord) {
        // 人机验证是可自愈的中断，不是终止性故障：
        // 先在同一个 WKWebView 里尝试自动通过（有界），通过了就不把账号拉黑。
        await handleVerificationFailure({
          accountId: account.id,
          bridge,
          err,
          recordFailure: recordAccountFailure,
          log: (level, msg, extra) =>
            console.log(`[nightwatch:${level}] ${msg}`, extra ? JSON.stringify(extra).slice(0, 400) : ''),
        })
      }
      if (err?.structured && !err.structured.accountId) {
        err.structured.accountId = account.id
        err.structured.accountLabel = account.label
        err.structured.cdpPort = account.cdpPort
      }
      throw err
    } finally {
      bridge.close()
      lock.release()
    }
  }
  return typeof runInAccountQueue === 'function'
    ? await runInAccountQueue(account.id, execCore)
    : await execCore()
}

export async function runDoubaoImage({
  prompt,
  out,
  ratio = '1:1',
  transparent = undefined,
  background = undefined,
  size = '',
  refs = [],
  timeout = 180000,
  newChat = true,
  sameChat = false,
  conversationId = '',
  accountId = '',
  autoRetryOnRefDrop = true,
  cdp = null,
  writeXml = true,
  runInAccountQueue = null,
  pendingById = null,
  busyAccountIds = null,
  skipPauseCheck = false,
}) {
  const convId = String(conversationId || '').trim()
  const hasExplicitConv = Boolean(convId)
  const reqAccId = sanitizeAccountId(accountId)
  const hasExplicitCdp = cdp !== null && cdp !== undefined && Number(cdp) > 0
  const useNewChat = hasExplicitConv ? false : (sameChat ? false : (newChat !== false))

  // 模式 A：续接已有会话 —— 严格路由到该会话绑定的账号，绝不跨号轮询
  if (hasExplicitConv) {
    const resolved = await resolveConversationAccount(convId, {
      accountId: reqAccId,
      cdp: hasExplicitCdp ? Number(cdp) : null,
      allowLiveProbe: true,
      busyAccountIds,
    })
    const targetAcc = assertAccountReadyBeforeCdp(resolved.account, {
      conversationId: convId,
      isBound: true,
      recheckFromDisk: true,
      skipPauseCheck,
    })
    return await executeImageOnAccount(targetAcc, {
      prompt,
      out,
      ratio,
      transparent,
      background,
      size,
      refs,
      timeout,
      useNewChat: false,
      hasExplicitConv: true,
      conversationId: convId,
      autoRetryOnRefDrop,
      writeXml,
      allowAutoLaunch: loadAccountPool().accounts.length === 1,
      runInAccountQueue,
      skipPauseCheck,
    })
  }

  // 模式 B：显式指定了 accountId 或 custom cdp 端口，或 sameChat=true 复用上一会话
  if (reqAccId || hasExplicitCdp || sameChat) {
    let targetAcc = null
    if (reqAccId) {
      targetAcc = getAccountById(reqAccId)
      if (!targetAcc) {
        throw createDoubaoStructuredError(`未找到指定的豆包账号 ID: ${accountId}`, {
          errorCode: 'ACCOUNT_NOT_FOUND',
          retryable: false,
          suggestedAction: 'call_doubao_account_pool_list',
        })
      }
    } else if (hasExplicitCdp) {
      targetAcc = buildAdhocAccount(Number(cdp))
    } else {
      const pool = loadAccountPool()
      targetAcc = pool.accounts.find((a) => a.id === pool.lastAccountId && a.enabled)
        || pool.accounts.find((a) => a.enabled)
        || getDefaultAccount()
    }
    targetAcc = assertAccountReadyBeforeCdp(targetAcc, {
      isBound: false,
      recheckFromDisk: true,
      skipPauseCheck,
    })
    return await executeImageOnAccount(targetAcc, {
      prompt,
      out,
      ratio,
      transparent,
      background,
      size,
      refs,
      timeout,
      useNewChat,
      hasExplicitConv: false,
      conversationId: '',
      autoRetryOnRefDrop,
      writeXml,
      allowAutoLaunch: loadAccountPool().accounts.length === 1,
      runInAccountQueue,
      skipPauseCheck,
    })
  }

  // 模式 C：全新对话 —— 按多账号池策略（默认 round-robin 顺序轮询）调度；
  // 遇离线/未登录/额度耗尽/频率限流自动切下一健康账号；遇人机验证（VERIFICATION_REQUIRED）立即暂停该号并向用户报错，绝不绕过！
  const selection = selectCandidateAccounts({ advanceCursor: true, pendingById })
  if (selection.enabledCount === 0) {
    throw createDoubaoStructuredError(
      '当前没有已启用的豆包账号。请在「随心百宝 → 豆包媒体 → 账号池」启用或新增至少 1 个豆包账号。',
      {
        errorCode: 'NO_ENABLED_ACCOUNTS',
        retryable: false,
        suggestedAction: 'enable_or_add_doubao_account',
      }
    )
  }
  if (selection.candidates.length === 0) {
    const allNeedVerify = selection.blocked.length > 0 && selection.blocked.every((b) => b.status === 'needs_verify')
    const allNeedLogin = selection.blocked.length > 0 && selection.blocked.every((b) => b.status === 'login_required')
    const allExhausted = selection.blocked.length > 0 && selection.blocked.every((b) => b.status === 'exhausted')
    const detail = selection.blocked.map((b) => `「${b.label}」(CDP ${b.cdpPort}): ${b.reason}`).join('；')
    throw createDoubaoStructuredError(
      `豆包账号池暂无可用账号（共启用 ${selection.enabledCount} 个）：${detail}`,
      {
        errorCode: allNeedVerify
          ? 'VERIFICATION_REQUIRED'
          : allNeedLogin
            ? 'LOGIN_REQUIRED'
            : allExhausted
              ? 'QUOTA_EXHAUSTED'
              : 'ALL_ACCOUNTS_UNAVAILABLE',
        retryable: false,
        suggestedAction: allNeedVerify
          ? 'open_visible_window_and_verify_manually'
          : allNeedLogin
            ? 'login_silent_worker_once'
            : 'inspect_account_pool_in_wishbox',
        accountStatuses: selection.blocked,
      }
    )
  }

  const singlePool = selection.allAccounts.length === 1
  const failoverHistory = []

  // 多账号场景优先尝试当前 CDP 在线的账号，并按空闲状态做稳定分区（保持原策略相对顺序，并发请求自动避开忙碌账号）
  const getPendingCount = (accId) => {
    const p = pendingById instanceof Map ? (pendingById.get(accId) || 0) : (Number(pendingById?.[accId]) || 0)
    if (p > 0) return p
    return busyAccountIds && busyAccountIds.has(accId) ? 1 : 0
  }
  let orderedCandidates = selection.candidates
  if (orderedCandidates.length > 1) {
    const aliveFlags = await Promise.all(orderedCandidates.map((a) => isCdpAlive(a.cdpPort, 1000)))
    const online = []
    const offline = []
    orderedCandidates.forEach((a, idx) => (aliveFlags[idx] ? online : offline).push(a))
    if (online.length > 0) {
      // 稳定分区：空闲账号排在排队中的忙碌账号前面；忙碌账号内部按排队数升序
      const idleOnline = online.filter((a) => getPendingCount(a.id) === 0)
      const busyOnline = online
        .filter((a) => getPendingCount(a.id) > 0)
        .sort((a, b) => getPendingCount(a.id) - getPendingCount(b.id))
      orderedCandidates = [...idleOnline, ...busyOnline]
      for (const off of offline) {
        failoverHistory.push({
          accountId: off.id,
          accountLabel: off.label,
          cdpPort: off.cdpPort,
          errorCode: 'OFFLINE',
          error: '工位未启动（已自动跳过）',
        })
      }
    }
  }

  // 允许全新对话自动换号接管的非验证类异常（严禁包含 VERIFICATION_REQUIRED / POLICY_REFUSED / NEEDS_CLARIFICATION）
  const FAILOVER_CODES = new Set([
    'QUOTA_EXHAUSTED',
    'LOGIN_REQUIRED',
    'RATE_LIMITED',
    'CDP_UNREACHABLE',
    'OFFLINE',
    'NETWORK_ERROR',
    'GENERATION_FAILED',
    'TOAST_ERROR',
    'TOOLBAR_SWITCH_FAILED',
    'SEND_FAILED',
    'UPLOAD_TIMEOUT',
    'TIMEOUT',
  ])
  let timeoutFailovers = 0

  for (const candidate of orderedCandidates) {
    try {
      const res = await executeImageOnAccount(candidate, {
        prompt,
        out,
        ratio,
        transparent,
        background,
        size,
        refs,
        timeout,
        useNewChat: true,
        hasExplicitConv: false,
        conversationId: '',
        autoRetryOnRefDrop,
        writeXml,
        allowAutoLaunch: singlePool,
        runInAccountQueue,
        poolFailover: true,
      })
      if (selection.strategy === 'round-robin') {
        markRoundRobinCursor(candidate.id)
      }
      return {
        ...res,
        strategy: selection.strategy,
        failoverCount: failoverHistory.length,
        ...(failoverHistory.length ? { failoverHistory } : {}),
      }
    } catch (err) {
      const rawCode = String(err?.structured?.errorCode || err?.errorCode || '').toUpperCase()
      const msg = String(err?.message || err)
      const code = rawCode || (/CDP socket closed|ECONNRESET|ECONNREFUSED|socket hang up|WebSocket/i.test(msg) ? 'CDP_UNREACHABLE' : '')
      // 排队期间该账号已被前序任务或探活标为暂停（needs_verify/disabled/login_required/exhausted）：直接跳过连 CDP 并切到下一个健康账号
      if (err?.queuedSkipFailover) {
        failoverHistory.push({
          accountId: candidate.id,
          accountLabel: candidate.label,
          cdpPort: candidate.cdpPort,
          errorCode: code || 'ACCOUNT_PAUSED',
          error: msg.slice(0, 180),
        })
        continue
      }
      // 当前任务在 CDP 中新触发人机验证：立即中止并向用户报告具体账号，绝不自动切换绕过验证
      if (code === 'VERIFICATION_REQUIRED') {
        throw err
      }
      if (!FAILOVER_CODES.has(code)) {
        throw err
      }
      // 单次请求最多跨号接管 1 次 TIMEOUT，防止多号连环长时间卡死
      if (code === 'TIMEOUT') {
        timeoutFailovers++
        if (timeoutFailovers > 1) {
          throw err
        }
      }
      failoverHistory.push({
        accountId: candidate.id,
        accountLabel: candidate.label,
        cdpPort: candidate.cdpPort,
        errorCode: code,
        error: msg.slice(0, 180),
      })
    }
  }

  const summaryText = failoverHistory
    .map((f) => `「${f.accountLabel}」(CDP ${f.cdpPort}): ${f.errorCode} - ${f.error}`)
    .join(' ; ')
  const lastCode = failoverHistory[failoverHistory.length - 1]?.errorCode || 'ALL_ACCOUNTS_UNAVAILABLE'
  const allVerify = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'VERIFICATION_REQUIRED')
  const allLogin = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'LOGIN_REQUIRED')
  const allExhausted = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'QUOTA_EXHAUSTED')
  const allOffline = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'OFFLINE' || f.errorCode === 'CDP_UNREACHABLE')
  const allToolbar = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'TOOLBAR_SWITCH_FAILED')
  const allSendFailed = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'SEND_FAILED' || f.errorCode === 'UPLOAD_TIMEOUT')
  const allGenFailed = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'GENERATION_FAILED' || f.errorCode === 'TOAST_ERROR')
  const hasTransient = failoverHistory.some((f) =>
    ['RATE_LIMITED', 'GENERATION_FAILED', 'TOAST_ERROR', 'TOOLBAR_SWITCH_FAILED', 'SEND_FAILED', 'UPLOAD_TIMEOUT', 'TIMEOUT', 'NETWORK_ERROR'].includes(f.errorCode)
  )
  const finalErrCode = allVerify
    ? 'VERIFICATION_REQUIRED'
    : allToolbar
      ? 'TOOLBAR_SWITCH_FAILED'
      : allSendFailed
        ? lastCode
        : allGenFailed
          ? lastCode
          : allLogin
            ? 'LOGIN_REQUIRED'
            : allExhausted
              ? 'QUOTA_EXHAUSTED'
              : allOffline
                ? 'CDP_UNREACHABLE'
                : lastCode === 'RATE_LIMITED'
                  ? 'RATE_LIMITED'
                  : 'ALL_ACCOUNTS_UNAVAILABLE'
  const finalMsg = allToolbar || allSendFailed || allGenFailed
    ? `已兜底尝试全部 ${failoverHistory.length} 个账号仍未成功（账号本身正常可用，未触发冷却）：${summaryText}`
    : `豆包账号池中全部 ${failoverHistory.length} 个候选账号均不可用：${summaryText}`
  throw createDoubaoStructuredError(
    finalMsg,
    {
      errorCode: finalErrCode,
      retryable: !allVerify && hasTransient,
      failoverCount: failoverHistory.length,
      failoverHistory,
      suggestedAction: allVerify
        ? 'open_visible_window_and_verify_manually'
        : allToolbar || allSendFailed || allGenFailed
          ? 'retry_image_generation'
          : allLogin
            ? 'login_silent_worker_once'
            : allOffline
              ? 'start_account_worker'
              : 'inspect_account_pool_in_wishbox',
      accountStatuses: selection.blocked,
      ...(selection.earliestRetryAfterSec > 0 ? { retryAfterSec: selection.earliestRetryAfterSec } : {}),
    }
  )
}

async function generateOneVideo(bridge, {
  prompt,
  outPath,
  model = 'auto',
  ratio = '',
  durationSec = null,
  refImages = [],
  autoConfirm = true,
  preferUnwatermarked = true,
  timeoutMs = 360000,
  newChat = true,
  conversationId = '',
  autoRetryOnRefDrop = true,
  account = null,
}) {
  const t0 = Date.now()
  const targetConvId = String(conversationId || '').trim()
  const isContinuing = Boolean(targetConvId)
  const prevLedger = isContinuing ? findSessionLedgerEntry(targetConvId) : null
  const accMeta = account ? {
    accountId: account.id,
    accountLabel: account.label || account.id,
    cdpPort: account.cdpPort || bridge.port,
  } : {
    accountId: DEFAULT_ACCOUNT_ID,
    accountLabel: '主账号 #1',
    cdpPort: bridge.port,
  }

  const reqModelSpec = normalizeVideoModel(model)
  const reqRatio = normalizeVideoRatio(ratio)
  const reqDuration = normalizeVideoDuration(durationSec)

  const effectiveModel = reqModelSpec.id !== 'auto'
    ? reqModelSpec.id
    : (isContinuing && prevLedger?.videoModel ? prevLedger.videoModel : 'auto')
  const effectiveRatio = reqRatio || (isContinuing && prevLedger?.mediaType === 'video' ? prevLedger.ratio || '' : 'auto')
  const effectiveDuration = reqDuration !== null
    ? reqDuration
    : (isContinuing && prevLedger?.durationSec ? Number(prevLedger.durationSec) : null)

  // 校验并预处理参考图 / 首尾帧图片（自动转绝对路径并放大 <64px 小图）
  const preparedRefs = prepareRefImagesForDoubao(refImages)

  // 只读检测人机/安全验证状态（绝不点击或绕过）
  if (await bridge.detectVerificationChallenge()) {
    throw createDoubaoStructuredError(buildVerificationRequiredMsg(account, targetConvId), {
      errorCode: 'VERIFICATION_REQUIRED',
      retryable: false,
      suggestedAction: 'open_visible_window_and_verify_manually',
      conversationId: targetConvId || null,
      ...accMeta,
    })
  }

  await dismissBlockingModals(bridge.session)
  await pressEsc(bridge.session)
  await sleep(200)

  if (isContinuing) {
    const opened = await bridge.openSessionById(targetConvId)
    if (!opened) {
      throw createDoubaoStructuredError(
        `未能在绑定账号 ${formatAccountTag(account)} 中打开指定豆包会话 conversation_id=${targetConvId}`,
        {
          errorCode: 'CONVERSATION_NOT_FOUND',
          retryable: false,
          suggestedAction: 'call_doubao_list_conversations_or_start_new_chat',
          conversationId: targetConvId,
          ...accMeta,
        }
      )
    }
    await sleep(600)
  } else if (newChat) {
    await bridge.exitProjectContext().catch(() => {})
    await bridge.newChat()
    await sleep(600)
  }

  const isConfirmReply = isContinuing &&
    prevLedger?.errorCode === 'NEEDS_CONFIRMATION' &&
    reqModelSpec.id === 'auto' &&
    !reqRatio &&
    reqDuration === null &&
    /^(?:确认|好的|开始|生成|可以|ok|yes)/i.test(String(prompt || '').trim())

  let skillState = {
    toolbar: [],
    activeModel: resolveVideoModelLabel(effectiveModel !== 'auto' ? effectiveModel : (prevLedger?.videoModel || '')),
    activeModelId: effectiveModel !== 'auto' ? effectiveModel : (prevLedger?.videoModel || 'seedance-2.0-mini'),
    activeRatio: effectiveRatio || 'auto',
    activeDurationSec: effectiveDuration ?? VIDEO_DURATION_DEFAULT,
  }
  if (!isConfirmReply) {
    try {
      skillState = await ensureVideoSkillSettings(bridge.session, {
        model: effectiveModel,
        ratio: effectiveRatio,
        durationSec: effectiveDuration,
      })
    } catch (skillErr) {
      const code = String(skillErr?.structured?.errorCode || '')
      if (code === 'MODEL_UPGRADE_REQUIRED' || code === 'INVALID_ARGUMENT') {
        if (skillErr?.structured) Object.assign(skillErr.structured, accMeta)
        throw skillErr
      }
      // 首次工具栏未就绪时自动重进一次兜底
      console.error(`[doubao-media] ${formatAccountTag(account)} 视频工具栏首次未就绪，正在重试切换: ${String(skillErr?.message || skillErr)}`)
      if (newChat && !isContinuing) {
        await bridge.newChat().catch(() => {})
      }
      await sleep(1200)
      await dismissBlockingModals(bridge.session)
      try {
        skillState = await ensureVideoSkillSettings(bridge.session, {
          model: effectiveModel,
          ratio: effectiveRatio,
          durationSec: effectiveDuration,
          waitToolbarMs: 10000,
        })
      } catch (retryErr) {
        if (retryErr?.structured) Object.assign(retryErr.structured, accMeta)
        throw retryErr
      }
    }
  }

  if (preparedRefs.length) {
    await bridge.attachImages(preparedRefs)
  }

  await bridge.waitForVideosStable({ quietMs: 700, maxMs: 4000 })
  const beforeSnap = await bridge.getTurnSnapshot()
  const beforeKeys = (await bridge.collectVideos({ preferUnwatermarked }).catch(() => [])).map((v) => v.key)

  const submitPrompt = async (textToSend) => {
    await bridge.type(textToSend)
    await bridge.waitForSendReady(25000)
    try {
      await bridge.submit()
    } catch (sendErr) {
      const sendCode = String(sendErr?.errorCode || 'SEND_FAILED').toUpperCase()
      if (sendCode === 'VERIFICATION_REQUIRED') {
        throw createDoubaoStructuredError(buildVerificationRequiredMsg(account, targetConvId), {
          errorCode: 'VERIFICATION_REQUIRED',
          retryable: false,
          suggestedAction: 'open_visible_window_and_verify_manually',
          conversationId: targetConvId || null,
          ...accMeta,
        })
      }
      await bridge.clearComposer({ clearAttachments: !isContinuing || preparedRefs.length > 0 }).catch(() => {})
      throw createDoubaoStructuredError(String(sendErr?.message || sendErr), {
        errorCode: sendCode,
        retryable: sendErr?.retryable !== false,
        suggestedAction: sendCode === 'RATE_LIMITED' ? 'wait_or_switch_account' : 'retry_video_generation',
        conversationId: (await bridge.currentConversationId().catch(() => null)) || targetConvId || null,
        ...accMeta,
      })
    }
  }

  await submitPrompt(prompt)
  const activeConvId = (await bridge.waitForConversationId(10000)) || targetConvId || null
  await bridge.rememberSession()

  const baseline = new Set(beforeKeys)
  await sleep(1200)
  if (!newChat || isContinuing) {
    for (const v of await bridge.collectVideos({ preferUnwatermarked }).catch(() => [])) {
      baseline.add(v.key)
    }
  }

  const remainingTimeout = () => Math.max(30000, timeoutMs - (Date.now() - t0))

  let result = await bridge.waitForVideoTurnResult([...baseline], beforeSnap.receiveCount, {
    beforeReply: beforeSnap.latestReply || '',
    preferUnwatermarked,
    timeoutMs: remainingTimeout(),
  })

  let autoConfirmed = false
  let confirmationReply = ''
  let autoRecovered = false
  let autoRecoveryReason = ''
  let autoRetryAttempted = false

  // 阶段 1 智能参数确认：豆包 Seedance 默认先回复「视频生成参数确认，确认后我再开始生成视频」
  if (!result.ok && result.kind === 'confirmation_required') {
    confirmationReply = result.assistantReply || ''
    const confirmConvId = result.conversationId || activeConvId || (await bridge.currentConversationId().catch(() => null))
    const confirmTitle = sanitizeConversationTitle(result.conversationTitle)
      || sanitizeConversationTitle(await bridge.getCurrentConversationTitle().catch(() => ''))
      || sanitizeConversationTitle(prevLedger?.title)
      || ''
    if (!autoConfirm) {
      const ledger = confirmConvId ? upsertSessionLedger({
        conversationId: confirmConvId,
        title: confirmTitle,
        ...accMeta,
        lastPrompt: prompt,
        lastAssistantReply: confirmationReply,
        followUp: result.followUp || null,
        ratio: skillState.activeRatio || 'auto',
        transparent: false,
        backgroundMode: 'keep',
        mediaType: 'video',
        videoModel: skillState.activeModelId,
        durationSec: skillState.activeDurationSec,
        incrementTurn: true,
        status: 'awaiting_confirmation',
        errorCode: 'NEEDS_CONFIRMATION',
        suggestedAction: 'continue_conversation_to_confirm_video',
      }) : null
      return {
        ok: true,
        status: 'awaiting_confirmation',
        kind: 'confirmation_required',
        provider: 'doubao-cdp',
        model: skillState.activeModelId,
        modelLabel: skillState.activeModel,
        ...accMeta,
        ratio: skillState.activeRatio,
        durationSec: skillState.activeDurationSec,
        toolbar: skillState.toolbar,
        conversationId: confirmConvId,
        conversationTitle: confirmTitle,
        assistantReply: confirmationReply,
        followUp: result.followUp || { hasFollowUpOptions: false, options: [] },
        turnCount: ledger?.turnCount || 1,
        autoConfirmed: false,
        canContinue: Boolean(confirmConvId),
        seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
      }
    }

    autoConfirmed = true
    console.error(`[doubao-media] ${formatAccountTag(account)} 收到视频参数确认 (${confirmConvId || '-'})，正在自动确认并启动渲染...`)
    const snapBeforeConfirm = await bridge.getTurnSnapshot()
    const keysBeforeConfirm = new Set([...baseline, ...(await bridge.collectVideos({ preferUnwatermarked }).catch(() => [])).map((v) => v.key)])
    const overrides = []
    if (reqDuration !== null) overrides.push(`时长 ${reqDuration} 秒`)
    if (reqRatio && reqRatio !== 'auto') overrides.push(`比例 ${reqRatio}`)
    if (reqModelSpec.id !== 'auto') overrides.push(`模型 ${reqModelSpec.label}`)
    const confirmText = overrides.length
      ? `确认，按 ${overrides.join('、')} 立即开始生成视频，无需再次确认。`
      : '确认以上参数，请立即开始生成视频，无需再次确认。'
    await submitPrompt(confirmText)
    await sleep(1000)
    result = await bridge.waitForVideoTurnResult([...keysBeforeConfirm], snapBeforeConfirm.receiveCount, {
      beforeReply: snapBeforeConfirm.latestReply || '',
      preferUnwatermarked,
      timeoutMs: remainingTimeout(),
    })
  }

  // 智能自愈 1：参考图丢失时同会话重传并重试一次
  if (!result.ok && result.errorCode === 'REF_IMAGE_NOT_RECEIVED' && preparedRefs.length > 0 && autoRetryOnRefDrop !== false) {
    autoRetryAttempted = true
    console.error(`[doubao-media] 检测到视频生成未拿到参考图 (${result.conversationId || activeConvId})，正在自动重传 ${preparedRefs.length} 张参考图重试...`)
    await dismissBlockingModals(bridge.session)
    await ensureVideoSkillSettings(bridge.session, {
      model: effectiveModel,
      ratio: effectiveRatio,
      durationSec: effectiveDuration,
    }).catch(() => {})
    await bridge.attachImages(preparedRefs)
    await sleep(600)
    const snap2 = await bridge.getTurnSnapshot()
    const keys2 = (await bridge.collectVideos({ preferUnwatermarked }).catch(() => [])).map((v) => v.key)
    await submitPrompt(`已重新上传全部 ${preparedRefs.length} 张参考图，请严格按照上一条提示词直接开始生成视频，无需文字确认。`)
    await sleep(1000)
    const retryRes = await bridge.waitForVideoTurnResult(keys2, snap2.receiveCount, {
      beforeReply: snap2.latestReply || '',
      preferUnwatermarked,
      timeoutMs: remainingTimeout(),
    })
    result = retryRes
    if (retryRes.ok) {
      autoRecovered = true
      autoRecoveryReason = 'ref_image_reattach'
    }
  }

  // 智能自愈 2：若豆包未切入「视频生成」技能而纯文字说明没有视频生成能力，重开胶囊追问 1 次
  const replyHead = String(result.assistantReply || '').replace(/\s+/g, ' ').slice(0, 160)
  const missedVideoSkill =
    !result.ok &&
    !autoRetryAttempted &&
    result.errorCode === 'TEXT_ONLY_REPLY' &&
    /(?:不能|无法|没办法)直接(?:调用|生成)(?:视频|视频生成)|没有直接生成视频的?(?:调用)?能力|^已生成代码/.test(replyHead)
  if (missedVideoSkill) {
    autoRetryAttempted = true
    console.error(`[doubao-media] 检测到豆包未切入「视频生成」模式 (${result.conversationId || activeConvId})，正在重开技能重试 1 次...`)
    await dismissBlockingModals(bridge.session)
    const retrySkill = await ensureVideoSkillSettings(bridge.session, {
      model: effectiveModel,
      ratio: effectiveRatio,
      durationSec: effectiveDuration,
      waitToolbarMs: 6000,
    }).catch(() => null)
    if (retrySkill) {
      skillState = retrySkill
      await sleep(400)
      const snap2 = await bridge.getTurnSnapshot()
      const keys2 = (await bridge.collectVideos({ preferUnwatermarked }).catch(() => [])).map((v) => v.key)
      await submitPrompt('请直接使用「视频生成」工具按上一条要求立即开始生成视频，不要仅回复文字或提示词。')
      await sleep(1000)
      let retryRes = await bridge.waitForVideoTurnResult(keys2, snap2.receiveCount, {
        beforeReply: snap2.latestReply || '',
        preferUnwatermarked,
        timeoutMs: remainingTimeout(),
      })
      if (!retryRes.ok && retryRes.kind === 'confirmation_required' && autoConfirm) {
        autoConfirmed = true
        confirmationReply = retryRes.assistantReply || ''
        const snap3 = await bridge.getTurnSnapshot()
        const keys3 = (await bridge.collectVideos({ preferUnwatermarked }).catch(() => [])).map((v) => v.key)
        await submitPrompt('确认以上参数，请立即开始生成视频，无需再次确认。')
        await sleep(1000)
        retryRes = await bridge.waitForVideoTurnResult(keys3, snap3.receiveCount, {
          beforeReply: snap3.latestReply || '',
          preferUnwatermarked,
          timeoutMs: remainingTimeout(),
        })
      }
      result = retryRes
      if (retryRes.ok) {
        autoRecovered = true
        autoRecoveryReason = 'skill_mode_retry'
      }
    }
  }

  const finalConvId = result.conversationId || activeConvId || (await bridge.currentConversationId().catch(() => null))
  const finalTitle = sanitizeConversationTitle(result.conversationTitle)
    || sanitizeConversationTitle(await bridge.getCurrentConversationTitle().catch(() => ''))
    || sanitizeConversationTitle(result.video?.downloadName)
    || sanitizeConversationTitle(prevLedger?.title)
    || ''

  if (!result.ok || !result.video?.url) {
    const errCode = result.errorCode || (result.timeout ? 'TIMEOUT' : 'NO_VIDEO_RETURNED')
    if (errCode === 'TIMEOUT' && !finalConvId && !isContinuing) {
      await bridge.clearComposer({ clearAttachments: true }).catch(() => {})
    }
    if (finalConvId) {
      upsertSessionLedger({
        conversationId: finalConvId,
        title: finalTitle,
        ...accMeta,
        lastPrompt: prompt,
        lastAssistantReply: result.assistantReply || result.pendingReply || '',
        followUp: result.followUp || null,
        ratio: skillState.activeRatio || 'auto',
        transparent: false,
        backgroundMode: 'keep',
        mediaType: 'video',
        videoModel: skillState.activeModelId,
        durationSec: skillState.activeDurationSec,
        incrementTurn: true,
        status: result.stillRendering ? 'rendering' : 'error',
        errorCode: errCode,
        suggestedAction: result.suggestedAction || 'continue_conversation_or_retry',
      })
    }
    const errMsg = errCode === 'VERIFICATION_REQUIRED'
      ? buildVerificationRequiredMsg(account, finalConvId || targetConvId)
      : (result.error || ('豆包未返回视频: ' + (result.timeout ? '等待超时' : String(result.assistantReply || result.pageText || '').slice(-220))))
    const structuredErr = createDoubaoStructuredError(errMsg, {
      errorCode: errCode,
      retryable: Boolean(result.retryable),
      suggestedAction: result.suggestedAction || 'continue_conversation_or_retry',
      assistantReply: result.assistantReply || '',
      followUp: result.followUp || null,
      conversationId: finalConvId,
      conversationTitle: finalTitle,
      autoRetryAttempted,
      ...accMeta,
    })
    if (result.stillRendering) structuredErr.structured.stillRendering = true
    throw structuredErr
  }

  // 下载视频：优先无水印原片 URL，失败时按候选列表自动降级
  const video = result.video
  const absOut = path.resolve(WORKSPACE_ROOT, outPath)
  const { dl, downloadedUnwatermarked } = await downloadVideoCandidateWithFallback(video, absOut, preferUnwatermarked, {
    conversationId: finalConvId,
    conversationTitle: finalTitle,
    assistantReply: result.assistantReply || '',
    accMeta,
  })

  // 零依赖解析 MP4 容器真实宽高与时长
  const mp4Meta = parseMp4Metadata(dl.file)
  const finalWidth = mp4Meta.width || video.width || 0
  const finalHeight = mp4Meta.height || video.height || 0
  const finalDurationSec = mp4Meta.durationSec || video.durationSec || skillState.activeDurationSec || null

  const ledger = finalConvId ? upsertSessionLedger({
    conversationId: finalConvId,
    title: finalTitle,
    ...accMeta,
    lastOutFile: dl.file,
    lastPrompt: prompt,
    lastAssistantReply: result.assistantReply || '',
    followUp: result.followUp || null,
    ratio: skillState.activeRatio || 'auto',
    transparent: false,
    backgroundMode: 'keep',
    mediaType: 'video',
    videoModel: skillState.activeModelId,
    durationSec: finalDurationSec ? Math.round(finalDurationSec) : skillState.activeDurationSec,
    incrementTurn: true,
    status: 'ok',
    errorCode: null,
    suggestedAction: null,
  }) : null

  return {
    ok: true,
    kind: 'video',
    provider: 'doubao-cdp',
    model: skillState.activeModelId,
    modelLabel: resolveVideoModelLabel(skillState.activeModel || skillState.activeModelId),
    ...accMeta,
    file: formatResultFilePath(dl.file),
    absFile: dl.file,
    bytes: dl.bytes,
    contentType: dl.contentType,
    width: finalWidth,
    height: finalHeight,
    durationSec: finalDurationSec,
    requestedDurationSec: skillState.activeDurationSec,
    ratio: skillState.activeRatio,
    unwatermarked: downloadedUnwatermarked,
    videoId: video.videoId || '',
    coverUrl: video.coverUrl || '',
    downloadName: video.downloadName || '',
    toolbar: skillState.toolbar,
    conversationId: finalConvId,
    conversationTitle: finalTitle,
    assistantReply: result.assistantReply || '',
    ...(result.pendingReply ? { pendingReply: result.pendingReply } : {}),
    ...(confirmationReply ? { confirmationReply } : {}),
    followUp: result.followUp || { hasFollowUpOptions: false, options: [] },
    turnCount: ledger?.turnCount || 1,
    autoConfirmed,
    autoRecovered,
    ...(autoRecoveryReason ? { autoRecoveryReason } : {}),
    canContinue: Boolean(finalConvId),
    seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
  }
}

async function executeVideoOnAccount(account, {
  prompt,
  out,
  model,
  ratio,
  durationSec,
  refs,
  autoConfirm,
  preferUnwatermarked,
  timeout,
  useNewChat,
  hasExplicitConv,
  conversationId,
  autoRetryOnRefDrop,
  allowAutoLaunch = true,
  runInAccountQueue = null,
  poolFailover = false,
  skipPauseCheck = false,
}) {
  const execCore = async () => {
    // 拿到队列执行权后先重读磁盘复查账号状态，避免排队期间已被前序任务标为 needs_verify / disabled / login_required 仍继续抢锁连 CDP
    assertAccountReadyBeforeCdp(account, {
      conversationId,
      isBound: hasExplicitConv,
      recheckFromDisk: true,
      poolFailover,
      skipPauseCheck,
    })
    const lock = new FileLock(getAccountLockFile(account.id))
    await lock.acquire()
    const profileDir = getAccountProfileDir(account)
    const sessionFile = getAccountSessionFile(account.id)
    const bridge = new DoubaoBridge({
      port: account.cdpPort,
      appExe: resolveBrowserExe() || DEFAULT_APP_EXE,
      autoLaunch: allowAutoLaunch,
      reuseSession: !useNewChat && !hasExplicitConv,
      sessionFile,
      profileDir,
    })
    try {
      // 跨进程等待文件锁后再次轻量复查磁盘状态
      assertAccountReadyBeforeCdp(account, {
        conversationId,
        isBound: hasExplicitConv,
        recheckFromDisk: true,
        poolFailover,
        skipPauseCheck,
      })
      let lastConnErr = null
      for (let attempt = 0; attempt < 2; attempt++) {
        try {
          await bridge.connect()
          lastConnErr = null
          break
        } catch (connErr) {
          lastConnErr = connErr
          bridge.close()
          if (attempt === 0 && (await isCdpAlive(account.cdpPort, 1000))) {
            await sleep(800)
            continue
          }
          break
        }
      }
      if (lastConnErr) {
        throw createDoubaoStructuredError(
          `豆包账号 ${formatAccountTag(account)} 连接失败：${String(lastConnErr?.message || lastConnErr)}`,
          {
            errorCode: hasExplicitConv ? 'BOUND_ACCOUNT_OFFLINE' : 'CDP_UNREACHABLE',
            retryable: !hasExplicitConv,
            suggestedAction: 'start_account_worker',
            conversationId: conversationId || null,
            accountId: account.id,
            accountLabel: account.label,
            cdpPort: account.cdpPort,
          }
        )
      }
      if ((await bridge.isLoggedIn()) === false) {
        throw createDoubaoStructuredError(buildLoginRequiredMsg(account), {
          errorCode: 'LOGIN_REQUIRED',
          retryable: false,
          suggestedAction: 'login_silent_worker_once',
          conversationId: conversationId || null,
          accountId: account.id,
          accountLabel: account.label,
          cdpPort: account.cdpPort,
        })
      }
      if (!useNewChat && !hasExplicitConv) {
        await bridge.ensureSession()
      }
      const res = await generateOneVideo(bridge, {
        prompt,
        outPath: out,
        model,
        ratio,
        durationSec,
        refImages: refs,
        autoConfirm,
        preferUnwatermarked,
        timeoutMs: timeout,
        newChat: useNewChat,
        conversationId,
        autoRetryOnRefDrop,
        account,
      })
      const accountHint = await bridge.getAccountHint().catch(() => '')
      if (!account.isAdhoc) {
        recordAccountSuccess(account.id, { accountHint, countAsImage: res.status !== 'awaiting_confirmation' })
      }
      return res
    } catch (err) {
      if (!account.isAdhoc && !err?.skipAccountFailureRecord) {
        // 人机验证是可自愈的中断，不是终止性故障：
        // 先在同一个 WKWebView 里尝试自动通过（有界），通过了就不把账号拉黑。
        await handleVerificationFailure({
          accountId: account.id,
          bridge,
          err,
          recordFailure: recordAccountFailure,
          log: (level, msg, extra) =>
            console.log(`[nightwatch:${level}] ${msg}`, extra ? JSON.stringify(extra).slice(0, 400) : ''),
        })
      }
      if (err?.structured && !err.structured.accountId) {
        err.structured.accountId = account.id
        err.structured.accountLabel = account.label
        err.structured.cdpPort = account.cdpPort
      }
      throw err
    } finally {
      bridge.close()
      lock.release()
    }
  }
  return typeof runInAccountQueue === 'function'
    ? await runInAccountQueue(account.id, execCore)
    : await execCore()
}

/** 按无水印优先顺序尝试下载候选视频直链，全部失败时抛出结构化 VIDEO_DOWNLOAD_FAILED。 */
async function downloadVideoCandidateWithFallback(video, absOut, preferUnwatermarked = true, {
  conversationId = null,
  conversationTitle = '',
  assistantReply = '',
  accMeta = {},
} = {}) {
  const orderedUrls = []
  const seenUrl = new Set()
  const pushUrl = (u, unwm) => {
    if (!u || seenUrl.has(u)) return
    seenUrl.add(u)
    orderedUrls.push({ url: u, unwatermarked: Boolean(unwm) })
  }
  if (preferUnwatermarked) {
    pushUrl(video.unwatermarkedUrl, true)
    pushUrl(video.url, video.unwatermarked)
    pushUrl(video.watermarkedUrl, false)
  } else {
    pushUrl(video.url, video.unwatermarked)
    pushUrl(video.watermarkedUrl, false)
    pushUrl(video.unwatermarkedUrl, true)
  }
  for (const c of Array.isArray(video.candidates) ? video.candidates : []) {
    pushUrl(c.url, c.unwatermarked)
  }
  let dl = null
  let downloadedUnwatermarked = false
  let lastDlErr = null
  for (const cand of orderedUrls) {
    try {
      dl = await downloadVideo(cand.url, absOut)
      downloadedUnwatermarked = cand.unwatermarked
      break
    } catch (e) {
      lastDlErr = e
    }
  }
  if (!dl) {
    throw createDoubaoStructuredError(
      `视频已生成但下载失败（已尝试 ${orderedUrls.length} 个链接）：${String(lastDlErr?.message || lastDlErr)}`,
      {
        errorCode: 'VIDEO_DOWNLOAD_FAILED',
        retryable: true,
        suggestedAction: 'fetch_existing_video_later',
        conversationId,
        conversationTitle,
        assistantReply,
        ...accMeta,
      }
    )
  }
  return { dl, downloadedUnwatermarked }
}

/**
 * 零扣费回捞指定豆包会话中已渲染完成（或仍在后台渲染中）的最新视频成品：
 *  - 绝不发送任何新消息，不消耗每日免费生成额度，也不重复计入账号当日出图/视频次数；
 *  - 若页面显示视频仍在云端渲染且 waitIfRendering=true，则安静等待推送完成后直接下载无水印 MP4。
 */
export async function fetchDoubaoVideo({
  conversationId,
  out = '',
  accountId = '',
  cdp = null,
  preferUnwatermarked = true,
  waitIfRendering = true,
  timeout = 360000,
  runInAccountQueue = null,
  busyAccountIds = null,
  skipPauseCheck = false,
} = {}) {
  const t0 = Date.now()
  const convId = String(conversationId || '').trim()
  if (!convId) {
    throw createDoubaoStructuredError('download_existing / fetchDoubaoVideo 必须提供 conversation_id', {
      errorCode: 'MISSING_CONVERSATION_ID',
      retryable: false,
      suggestedAction: 'provide_conversation_id',
    })
  }
  const reqAccId = sanitizeAccountId(accountId)
  const hasExplicitCdp = cdp !== null && cdp !== undefined && Number(cdp) > 0
  const preferUnwm = preferUnwatermarked !== false
  const timeoutMs = Math.max(30000, Number(timeout || 360000))
  const outPath = out || path.join(getDataDir(), 'api_out', `vid_fetch_${convId.slice(-6)}_${Date.now()}.mp4`)

  const resolved = await resolveConversationAccount(convId, {
    accountId: reqAccId,
    cdp: hasExplicitCdp ? Number(cdp) : null,
    allowLiveProbe: true,
    busyAccountIds,
  })
  const account = assertAccountReadyBeforeCdp(resolved.account, {
    conversationId: convId,
    isBound: true,
    recheckFromDisk: true,
    skipPauseCheck,
  })
  const accMeta = {
    accountId: account.id,
    accountLabel: account.label || account.id,
    cdpPort: account.cdpPort,
  }

  const execFetch = async () => {
    assertAccountReadyBeforeCdp(account, {
      conversationId: convId,
      isBound: true,
      recheckFromDisk: true,
      skipPauseCheck,
    })
    const lock = new FileLock(getAccountLockFile(account.id))
    await lock.acquire()
    const bridge = new DoubaoBridge({
      port: account.cdpPort,
      appExe: resolveBrowserExe() || DEFAULT_APP_EXE,
      autoLaunch: loadAccountPool().accounts.length === 1,
      reuseSession: false,
      sessionFile: getAccountSessionFile(account.id),
      profileDir: getAccountProfileDir(account),
    })
    try {
      assertAccountReadyBeforeCdp(account, {
        conversationId: convId,
        isBound: true,
        recheckFromDisk: true,
        skipPauseCheck,
      })
      let lastConnErr = null
      for (let attempt = 0; attempt < 2; attempt++) {
        try {
          await bridge.connect()
          lastConnErr = null
          break
        } catch (connErr) {
          lastConnErr = connErr
          bridge.close()
          if (attempt === 0 && (await isCdpAlive(account.cdpPort, 1000))) {
            await sleep(800)
            continue
          }
          break
        }
      }
      if (lastConnErr) {
        throw createDoubaoStructuredError(
          `豆包账号 ${formatAccountTag(account)} 连接失败：${String(lastConnErr?.message || lastConnErr)}`,
          {
            errorCode: 'BOUND_ACCOUNT_OFFLINE',
            retryable: false,
            suggestedAction: 'start_account_worker',
            conversationId: convId,
            ...accMeta,
          }
        )
      }
      if ((await bridge.isLoggedIn()) === false) {
        throw createDoubaoStructuredError(buildLoginRequiredMsg(account), {
          errorCode: 'LOGIN_REQUIRED',
          retryable: false,
          suggestedAction: 'login_silent_worker_once',
          conversationId: convId,
          ...accMeta,
        })
      }
      if (await bridge.detectVerificationChallenge()) {
        throw createDoubaoStructuredError(buildVerificationRequiredMsg(account, convId), {
          errorCode: 'VERIFICATION_REQUIRED',
          retryable: false,
          suggestedAction: 'open_visible_window_and_verify_manually',
          conversationId: convId,
          ...accMeta,
        })
      }
      await dismissBlockingModals(bridge.session)
      const opened = await bridge.openSessionById(convId)
      if (!opened) {
        throw createDoubaoStructuredError(
          `未能在绑定账号 ${formatAccountTag(account)} 中打开指定豆包会话 conversation_id=${convId}`,
          {
            errorCode: 'CONVERSATION_NOT_FOUND',
            retryable: false,
            suggestedAction: 'call_doubao_list_conversations',
            conversationId: convId,
            ...accMeta,
          }
        )
      }
      await sleep(600)
      await bridge.waitForVideosStable({ quietMs: 800, maxMs: 6000 })

      const prevLedger = findSessionLedgerEntry(convId)
      const snap = await bridge.getTurnSnapshot()
      const existingVideos = await bridge.collectVideos({ preferUnwatermarked: preferUnwm }).catch(() => [])
      const isCurrentlyRendering = Boolean(snap.hasVideoPending || snap.isGenerating)

      let video = null
      let waitedForRender = false
      let finalReply = snap.latestReply || prevLedger?.lastAssistantReply || ''
      let finalFollowUp = snap.followUp || prevLedger?.followUp || { hasFollowUpOptions: false, options: [] }

      if (isCurrentlyRendering && waitIfRendering !== false) {
        waitedForRender = true
        console.error(`[doubao-media] ${formatAccountTag(account)} 会话 ${convId} 视频仍在后台渲染，零扣费继续等待成品...`)
        const waited = await bridge.waitForVideoTurnResult(
          existingVideos.map((v) => v.key),
          snap.receiveCount,
          {
            beforeReply: snap.latestReply || '',
            preferUnwatermarked: preferUnwm,
            timeoutMs: Math.max(30000, timeoutMs - (Date.now() - t0)),
          }
        )
        finalReply = waited.assistantReply || waited.pendingReply || finalReply
        finalFollowUp = waited.followUp || finalFollowUp
        if (waited.ok && waited.video?.url) {
          video = waited.video
        } else {
          const errCode = waited.errorCode || (waited.timeout ? 'TIMEOUT' : 'NO_VIDEO_RETURNED')
          const curTitle = sanitizeConversationTitle(waited.conversationTitle)
            || sanitizeConversationTitle(await bridge.getCurrentConversationTitle().catch(() => ''))
            || sanitizeConversationTitle(prevLedger?.title)
            || ''
          upsertSessionLedger({
            conversationId: convId,
            title: curTitle,
            ...accMeta,
            mediaType: 'video',
            lastAssistantReply: finalReply,
            followUp: finalFollowUp,
            incrementTurn: false,
            status: waited.stillRendering ? 'rendering' : 'error',
            errorCode: errCode,
            suggestedAction: waited.stillRendering ? 'fetch_existing_video_later' : 'inspect_conversation_history',
          })
          const err = createDoubaoStructuredError(
            waited.error || `等待会话 ${convId} 后台渲染的视频超时（未发送新消息，可稍后再次 download_existing=true 回捞）`,
            {
              errorCode: errCode,
              retryable: Boolean(waited.retryable || waited.stillRendering),
              suggestedAction: waited.stillRendering ? 'fetch_existing_video_later' : 'inspect_conversation_history',
              conversationId: convId,
              conversationTitle: curTitle,
              assistantReply: finalReply,
              followUp: finalFollowUp,
              ...accMeta,
            }
          )
          if (waited.stillRendering) err.structured.stillRendering = true
          throw err
        }
      } else if (existingVideos.length > 0) {
        video = existingVideos[existingVideos.length - 1]
      }

      if (!video?.url) {
        const curTitle = sanitizeConversationTitle(await bridge.getCurrentConversationTitle().catch(() => ''))
          || sanitizeConversationTitle(prevLedger?.title)
          || ''
        if (snap.hasVideoConfirmPrompt) {
          throw createDoubaoStructuredError(
            `会话 ${convId} 当前停留在豆包「视频生成参数确认」阶段，尚未开始渲染。请调用 continue（expect_video=true）回复确认词后再生成。`,
            {
              errorCode: 'NEEDS_CONFIRMATION',
              retryable: false,
              suggestedAction: 'continue_conversation_to_confirm_video',
              conversationId: convId,
              conversationTitle: curTitle,
              assistantReply: finalReply,
              followUp: finalFollowUp,
              ...accMeta,
            }
          )
        }
        if (isCurrentlyRendering && waitIfRendering === false) {
          const err = createDoubaoStructuredError(
            `会话 ${convId} 的视频仍在云端渲染中，请稍后重试（或开启 wait_if_rendering 等待完成）。`,
            {
              errorCode: 'TIMEOUT',
              retryable: true,
              suggestedAction: 'fetch_existing_video_later',
              conversationId: convId,
              conversationTitle: curTitle,
              assistantReply: finalReply,
              ...accMeta,
            }
          )
          err.structured.stillRendering = true
          throw err
        }
        throw createDoubaoStructuredError(
          `会话 ${convId} 中暂未检测到可下载的视频成品（未发送新消息、零扣费）。`,
          {
            errorCode: 'NO_VIDEO_RETURNED',
            retryable: false,
            suggestedAction: 'inspect_conversation_history',
            conversationId: convId,
            conversationTitle: curTitle,
            assistantReply: finalReply,
            followUp: finalFollowUp,
            ...accMeta,
          }
        )
      }

      const finalConvId = (await bridge.currentConversationId().catch(() => null)) || convId
      const finalTitle = sanitizeConversationTitle(await bridge.getCurrentConversationTitle().catch(() => ''))
        || sanitizeConversationTitle(video.downloadName)
        || sanitizeConversationTitle(prevLedger?.title)
        || ''
      const absOut = path.resolve(WORKSPACE_ROOT, outPath)
      const { dl, downloadedUnwatermarked } = await downloadVideoCandidateWithFallback(video, absOut, preferUnwm, {
        conversationId: finalConvId,
        conversationTitle: finalTitle,
        assistantReply: finalReply,
        accMeta,
      })

      const mp4Meta = parseMp4Metadata(dl.file)
      const finalWidth = mp4Meta.width || video.width || 0
      const finalHeight = mp4Meta.height || video.height || 0
      const finalDurationSec = mp4Meta.durationSec || video.durationSec || (prevLedger?.durationSec ? Number(prevLedger.durationSec) : null)
      const modelId = prevLedger?.videoModel || 'seedance-2.0-mini'
      const modelLabel = resolveVideoModelLabel(modelId)

      const ledger = upsertSessionLedger({
        conversationId: finalConvId,
        title: finalTitle,
        ...accMeta,
        lastOutFile: dl.file,
        lastAssistantReply: finalReply,
        followUp: finalFollowUp,
        ratio: prevLedger?.ratio || 'auto',
        mediaType: 'video',
        videoModel: modelId,
        ...(finalDurationSec ? { durationSec: Math.round(finalDurationSec) } : {}),
        incrementTurn: false,
        status: 'ok',
        errorCode: null,
        suggestedAction: null,
      })

      const accountHint = await bridge.getAccountHint().catch(() => '')
      if (!account.isAdhoc) {
        recordAccountSuccess(account.id, { accountHint, countAsImage: false })
      }

      return {
        ok: true,
        kind: 'video',
        fetchedExisting: true,
        waitedForRender,
        provider: 'doubao-cdp',
        model: modelId,
        modelLabel,
        ...accMeta,
        file: formatResultFilePath(dl.file),
        absFile: dl.file,
        bytes: dl.bytes,
        contentType: dl.contentType,
        width: finalWidth,
        height: finalHeight,
        durationSec: finalDurationSec,
        ratio: prevLedger?.ratio || 'auto',
        unwatermarked: downloadedUnwatermarked,
        videoId: video.videoId || '',
        coverUrl: video.coverUrl || '',
        downloadName: video.downloadName || '',
        conversationId: finalConvId,
        conversationTitle: finalTitle,
        assistantReply: finalReply,
        followUp: finalFollowUp,
        turnCount: ledger?.turnCount || prevLedger?.turnCount || 1,
        autoConfirmed: false,
        autoRecovered: false,
        canContinue: Boolean(finalConvId),
        seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
      }
    } catch (err) {
      if (!account.isAdhoc && !err?.skipAccountFailureRecord) {
        // 人机验证是可自愈的中断，不是终止性故障：
        // 先在同一个 WKWebView 里尝试自动通过（有界），通过了就不把账号拉黑。
        await handleVerificationFailure({
          accountId: account.id,
          bridge,
          err,
          recordFailure: recordAccountFailure,
          log: (level, msg, extra) =>
            console.log(`[nightwatch:${level}] ${msg}`, extra ? JSON.stringify(extra).slice(0, 400) : ''),
        })
      }
      if (err?.structured && !err.structured.accountId) {
        err.structured.accountId = account.id
        err.structured.accountLabel = account.label
        err.structured.cdpPort = account.cdpPort
      }
      throw err
    } finally {
      bridge.close()
      lock.release()
    }
  }
  return typeof runInAccountQueue === 'function'
    ? await runInAccountQueue(account.id, execFetch)
    : await execFetch()
}

/**
 * 调用豆包原生「视频生成」技能（Seedance 2.0 Mini / Fast / 2.0 / 2.5 Flash / 2.5），
 * 完整复用多账号池轮询、会话强绑定、参考图图生视频、参数自动确认、无水印 MP4 直下与零扣费回捞（downloadExisting=true）。
 */
export async function runDoubaoVideo({
  prompt = '',
  out,
  model = 'auto',
  ratio = '',
  durationSec = null,
  refs = [],
  autoConfirm = true,
  preferUnwatermarked = true,
  downloadExisting = false,
  waitIfRendering = true,
  timeout = 360000,
  newChat = true,
  sameChat = false,
  conversationId = '',
  accountId = '',
  autoRetryOnRefDrop = true,
  cdp = null,
  runInAccountQueue = null,
  pendingById = null,
  busyAccountIds = null,
  skipPauseCheck = false,
}) {
  if (downloadExisting === true) {
    return await fetchDoubaoVideo({
      conversationId,
      out,
      accountId,
      cdp,
      preferUnwatermarked,
      waitIfRendering,
      timeout,
      runInAccountQueue,
      busyAccountIds,
      skipPauseCheck,
    })
  }
  if (!prompt || !String(prompt).trim()) {
    throw createDoubaoStructuredError('prompt 不能为空', {
      errorCode: 'MISSING_PROMPT',
      retryable: false,
      suggestedAction: 'provide_prompt',
    })
  }
  // 提前校验参数，避免无效参数进入账号排队或切换工位
  const normModel = normalizeVideoModel(model)
  const normRatio = normalizeVideoRatio(ratio)
  const normDuration = normalizeVideoDuration(durationSec)

  const convId = String(conversationId || '').trim()
  const hasExplicitConv = Boolean(convId)
  const reqAccId = sanitizeAccountId(accountId)
  const hasExplicitCdp = cdp !== null && cdp !== undefined && Number(cdp) > 0
  const useNewChat = hasExplicitConv ? false : (sameChat ? false : (newChat !== false))
  const outPath = out || path.join(getDataDir(), 'api_out', `vid_${Date.now()}.mp4`)

  const common = {
    prompt: String(prompt).trim(),
    out: outPath,
    model: normModel.id,
    ratio: normRatio,
    durationSec: normDuration,
    refs,
    autoConfirm: autoConfirm !== false,
    preferUnwatermarked: preferUnwatermarked !== false,
    timeout: Math.max(30000, Number(timeout || 360000)),
    autoRetryOnRefDrop: autoRetryOnRefDrop !== false,
    runInAccountQueue,
  }

  // 模式 A：续接已有会话 —— 严格路由到原绑定账号
  if (hasExplicitConv) {
    const resolved = await resolveConversationAccount(convId, {
      accountId: reqAccId,
      cdp: hasExplicitCdp ? Number(cdp) : null,
      allowLiveProbe: true,
      busyAccountIds,
    })
    const targetAcc = assertAccountReadyBeforeCdp(resolved.account, {
      conversationId: convId,
      isBound: true,
      recheckFromDisk: true,
      skipPauseCheck,
    })
    return await executeVideoOnAccount(targetAcc, {
      ...common,
      useNewChat: false,
      hasExplicitConv: true,
      conversationId: convId,
      allowAutoLaunch: loadAccountPool().accounts.length === 1,
      skipPauseCheck,
    })
  }

  // 模式 B：显式指定 accountId / cdp / sameChat
  if (reqAccId || hasExplicitCdp || sameChat) {
    let targetAcc = null
    if (reqAccId) {
      targetAcc = getAccountById(reqAccId)
      if (!targetAcc) {
        throw createDoubaoStructuredError(`未找到指定的豆包账号 ID: ${accountId}`, {
          errorCode: 'ACCOUNT_NOT_FOUND',
          retryable: false,
          suggestedAction: 'call_doubao_account_pool_list',
        })
      }
    } else if (hasExplicitCdp) {
      targetAcc = buildAdhocAccount(Number(cdp))
    } else {
      const pool = loadAccountPool()
      targetAcc = pool.accounts.find((a) => a.id === pool.lastAccountId && a.enabled)
        || pool.accounts.find((a) => a.enabled)
        || getDefaultAccount()
    }
    targetAcc = assertAccountReadyBeforeCdp(targetAcc, {
      isBound: false,
      recheckFromDisk: true,
      skipPauseCheck,
    })
    return await executeVideoOnAccount(targetAcc, {
      ...common,
      useNewChat,
      hasExplicitConv: false,
      conversationId: '',
      allowAutoLaunch: loadAccountPool().accounts.length === 1,
      skipPauseCheck,
    })
  }

  // 模式 C：全新对话 —— 多账号池轮询 + 自动故障转移（遇付费模型升级提示可顺延检查其他会员账号）
  const selection = selectCandidateAccounts({ advanceCursor: true, pendingById })
  if (selection.enabledCount === 0) {
    throw createDoubaoStructuredError(
      '当前没有已启用的豆包账号。请在「随心百宝 → 豆包媒体 → 账号池」启用或新增至少 1 个豆包账号。',
      {
        errorCode: 'NO_ENABLED_ACCOUNTS',
        retryable: false,
        suggestedAction: 'enable_or_add_doubao_account',
      }
    )
  }
  if (selection.candidates.length === 0) {
    const allNeedVerify = selection.blocked.length > 0 && selection.blocked.every((b) => b.status === 'needs_verify')
    const allNeedLogin = selection.blocked.length > 0 && selection.blocked.every((b) => b.status === 'login_required')
    const allExhausted = selection.blocked.length > 0 && selection.blocked.every((b) => b.status === 'exhausted')
    const detail = selection.blocked.map((b) => `「${b.label}」(CDP ${b.cdpPort}): ${b.reason}`).join('；')
    throw createDoubaoStructuredError(
      `豆包账号池暂无可用账号（共启用 ${selection.enabledCount} 个）：${detail}`,
      {
        errorCode: allNeedVerify
          ? 'VERIFICATION_REQUIRED'
          : allNeedLogin
            ? 'LOGIN_REQUIRED'
            : allExhausted
              ? 'QUOTA_EXHAUSTED'
              : 'ALL_ACCOUNTS_UNAVAILABLE',
        retryable: false,
        suggestedAction: allNeedVerify
          ? 'open_visible_window_and_verify_manually'
          : allNeedLogin
            ? 'login_silent_worker_once'
            : 'inspect_account_pool_in_wishbox',
        accountStatuses: selection.blocked,
      }
    )
  }

  const singlePool = selection.allAccounts.length === 1
  const failoverHistory = []
  const getPendingCount = (accId) => {
    const p = pendingById instanceof Map ? (pendingById.get(accId) || 0) : (Number(pendingById?.[accId]) || 0)
    if (p > 0) return p
    return busyAccountIds && busyAccountIds.has(accId) ? 1 : 0
  }
  let orderedCandidates = selection.candidates
  if (orderedCandidates.length > 1) {
    const aliveFlags = await Promise.all(orderedCandidates.map((a) => isCdpAlive(a.cdpPort, 1000)))
    const online = []
    const offline = []
    orderedCandidates.forEach((a, idx) => (aliveFlags[idx] ? online : offline).push(a))
    if (online.length > 0) {
      const idleOnline = online.filter((a) => getPendingCount(a.id) === 0)
      const busyOnline = online
        .filter((a) => getPendingCount(a.id) > 0)
        .sort((a, b) => getPendingCount(a.id) - getPendingCount(b.id))
      orderedCandidates = [...idleOnline, ...busyOnline]
      for (const off of offline) {
        failoverHistory.push({
          accountId: off.id,
          accountLabel: off.label,
          cdpPort: off.cdpPort,
          errorCode: 'OFFLINE',
          error: '工位未启动（已自动跳过）',
        })
      }
    }
  }

  const VIDEO_FAILOVER_CODES = new Set([
    'MODEL_UPGRADE_REQUIRED',
    'QUOTA_EXHAUSTED',
    'LOGIN_REQUIRED',
    'RATE_LIMITED',
    'CDP_UNREACHABLE',
    'OFFLINE',
    'NETWORK_ERROR',
    'GENERATION_FAILED',
    'TOAST_ERROR',
    'TOOLBAR_SWITCH_FAILED',
    'SEND_FAILED',
    'UPLOAD_TIMEOUT',
    'TIMEOUT',
  ])
  let timeoutFailovers = 0

  for (const candidate of orderedCandidates) {
    try {
      const res = await executeVideoOnAccount(candidate, {
        ...common,
        useNewChat: true,
        hasExplicitConv: false,
        conversationId: '',
        allowAutoLaunch: singlePool,
        poolFailover: true,
      })
      if (selection.strategy === 'round-robin') {
        markRoundRobinCursor(candidate.id)
      }
      return {
        ...res,
        strategy: selection.strategy,
        failoverCount: failoverHistory.length,
        ...(failoverHistory.length ? { failoverHistory } : {}),
      }
    } catch (err) {
      const rawCode = String(err?.structured?.errorCode || err?.errorCode || '').toUpperCase()
      const msg = String(err?.message || err)
      const code = rawCode || (/CDP socket closed|ECONNRESET|ECONNREFUSED|socket hang up|WebSocket/i.test(msg) ? 'CDP_UNREACHABLE' : '')
      if (err?.queuedSkipFailover) {
        failoverHistory.push({
          accountId: candidate.id,
          accountLabel: candidate.label,
          cdpPort: candidate.cdpPort,
          errorCode: code || 'ACCOUNT_PAUSED',
          error: msg.slice(0, 180),
        })
        continue
      }
      if (code === 'VERIFICATION_REQUIRED') throw err
      // 若视频已经提交并扣减每日免费额度仍在后台渲染，绝不重复切号二次消耗额度
      if (code === 'TIMEOUT' && err?.structured?.stillRendering) throw err
      if (!VIDEO_FAILOVER_CODES.has(code)) throw err
      if (code === 'TIMEOUT') {
        timeoutFailovers++
        if (timeoutFailovers > 1) throw err
      }
      failoverHistory.push({
        accountId: candidate.id,
        accountLabel: candidate.label,
        cdpPort: candidate.cdpPort,
        errorCode: code,
        error: msg.slice(0, 180),
      })
    }
  }

  const summaryText = failoverHistory
    .map((f) => `「${f.accountLabel}」(CDP ${f.cdpPort}): ${f.errorCode} - ${f.error}`)
    .join(' ; ')
  const lastCode = failoverHistory[failoverHistory.length - 1]?.errorCode || 'ALL_ACCOUNTS_UNAVAILABLE'
  const allVerify = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'VERIFICATION_REQUIRED')
  const allUpgrade = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'MODEL_UPGRADE_REQUIRED')
  const allLogin = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'LOGIN_REQUIRED')
  const allExhausted = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'QUOTA_EXHAUSTED')
  const allOffline = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'OFFLINE' || f.errorCode === 'CDP_UNREACHABLE')
  const allSoft = failoverHistory.length > 0 && failoverHistory.every((f) =>
    ['TOOLBAR_SWITCH_FAILED', 'SEND_FAILED', 'UPLOAD_TIMEOUT', 'GENERATION_FAILED', 'TOAST_ERROR'].includes(f.errorCode)
  )
  const finalErrCode = allVerify
    ? 'VERIFICATION_REQUIRED'
    : allUpgrade
      ? 'MODEL_UPGRADE_REQUIRED'
      : allSoft
        ? lastCode
        : allLogin
          ? 'LOGIN_REQUIRED'
          : allExhausted
            ? 'QUOTA_EXHAUSTED'
            : allOffline
              ? 'CDP_UNREACHABLE'
              : lastCode === 'RATE_LIMITED'
                ? 'RATE_LIMITED'
                : 'ALL_ACCOUNTS_UNAVAILABLE'
  const finalMsg = allUpgrade
    ? `全部 ${failoverHistory.length} 个在线豆包账号均未开通「${normModel.label}」会员权限（免费可用模型：Seedance 2.0 Mini / Seedance 2.0 Fast，未触发账号冷却）：${summaryText}`
    : allSoft
      ? `已兜底尝试全部 ${failoverHistory.length} 个账号仍未生成视频（账号本身正常可用，未触发冷却）：${summaryText}`
      : `豆包账号池中全部 ${failoverHistory.length} 个候选账号均无法生成视频：${summaryText}`
  throw createDoubaoStructuredError(finalMsg, {
    errorCode: finalErrCode,
    retryable: !allVerify && !allUpgrade && !allLogin && !allExhausted && allSoft,
    failoverCount: failoverHistory.length,
    failoverHistory,
    suggestedAction: allVerify
      ? 'open_visible_window_and_verify_manually'
      : allUpgrade
        ? 'use_seedance_2_0_mini_or_fast'
        : allSoft
          ? 'retry_video_generation'
          : allLogin
            ? 'login_silent_worker_once'
            : allOffline
              ? 'start_account_worker'
              : 'inspect_account_pool_in_wishbox',
    accountStatuses: selection.blocked,
    ...(selection.earliestRetryAfterSec > 0 ? { retryAfterSec: selection.earliestRetryAfterSec } : {}),
  })
}

/**
 * 续接已有豆包会话（支持三类智能续接）：
 *  1) expectVideo=true ：在同一会话继续生成/修改视频或确认参数（继承模型/比例/时长，强绑定原账号）；
 *  2) expectImage=true ：在同一会话继续迭代修图、回答豆包的 1/2 建议出图、或补传参考图重试（天然保持角色画风一致 + 继承比例/透明底）；
 *  3) expectImage=false：纯文字追问/确认方案，返回完整 assistantReply 与后续建议（若豆包顺带出了图也会自动捕获并下载）。
 */
export async function continueDoubaoConversation({
  conversationId,
  prompt,
  out = '',
  expectImage = true,
  expectVideo = false,
  model = 'auto',
  ratio = '',
  durationSec = null,
  autoConfirm = true,
  preferUnwatermarked = true,
  transparent = undefined,
  background = undefined,
  size = '',
  refs = [],
  timeout = 180000,
  autoRetryOnRefDrop = true,
  accountId = '',
  cdp = null,
  writeXml = false,
  runInAccountQueue = null,
  busyAccountIds = null,
  skipPauseCheck = false,
}) {
  const convId = String(conversationId || '').trim()
  if (!convId) {
    throw createDoubaoStructuredError('continueDoubaoConversation 必须提供 conversationId', {
      errorCode: 'MISSING_CONVERSATION_ID',
      retryable: false,
      suggestedAction: 'call_doubao_list_conversations_first',
    })
  }
  if (!prompt || !String(prompt).trim()) {
    throw createDoubaoStructuredError('prompt 不能为空', {
      errorCode: 'MISSING_PROMPT',
      retryable: false,
      suggestedAction: 'provide_prompt',
      conversationId: convId,
    })
  }

  if (expectVideo) {
    const outPath = out || path.join(getDataDir(), 'api_out', `cont_vid_${convId.slice(-6)}_${Date.now()}.mp4`)
    return await runDoubaoVideo({
      prompt,
      out: outPath,
      model,
      ratio,
      durationSec,
      refs,
      autoConfirm,
      preferUnwatermarked,
      timeout: Math.max(Number(timeout || 0), 360000),
      newChat: false,
      sameChat: false,
      conversationId: convId,
      accountId,
      autoRetryOnRefDrop,
      cdp,
      runInAccountQueue,
      busyAccountIds,
      skipPauseCheck,
    })
  }

  if (expectImage) {
    const outPath = out || path.join(getDataDir(), 'api_out', `cont_${convId.slice(-6)}_${Date.now()}.png`)
    return await runDoubaoImage({
      prompt,
      out: outPath,
      ratio,
      transparent,
      background,
      size,
      refs,
      timeout,
      newChat: false,
      sameChat: false,
      conversationId: convId,
      accountId,
      autoRetryOnRefDrop,
      cdp,
      writeXml,
      runInAccountQueue,
      busyAccountIds,
      skipPauseCheck,
    })
  }

  // 纯文字续接模式 —— 同样严格路由到会话绑定账号
  const resolved = await resolveConversationAccount(convId, {
    accountId,
    cdp,
    allowLiveProbe: true,
    busyAccountIds,
  })
  const account = assertAccountReadyBeforeCdp(resolved.account, {
    conversationId: convId,
    isBound: true,
    recheckFromDisk: true,
    skipPauseCheck,
  })
  const accMeta = {
    accountId: account.id,
    accountLabel: account.label || account.id,
    cdpPort: account.cdpPort,
  }

  const t0 = Date.now()
  const preparedRefs = prepareRefImagesForDoubao(refs)
  const execText = async () => {
    assertAccountReadyBeforeCdp(account, {
      conversationId: convId,
      isBound: true,
      recheckFromDisk: true,
      skipPauseCheck,
    })
    const lock = new FileLock(getAccountLockFile(account.id))
    await lock.acquire()
    const bridge = new DoubaoBridge({
      port: account.cdpPort,
      appExe: resolveBrowserExe() || DEFAULT_APP_EXE,
      autoLaunch: loadAccountPool().accounts.length === 1,
      reuseSession: false,
      sessionFile: getAccountSessionFile(account.id),
      profileDir: getAccountProfileDir(account),
    })
    try {
      assertAccountReadyBeforeCdp(account, {
        conversationId: convId,
        isBound: true,
        recheckFromDisk: true,
        skipPauseCheck,
      })
      let lastConnErr = null
      for (let attempt = 0; attempt < 2; attempt++) {
        try {
          await bridge.connect()
          lastConnErr = null
          break
        } catch (connErr) {
          lastConnErr = connErr
          bridge.close()
          if (attempt === 0 && (await isCdpAlive(account.cdpPort, 1000))) {
            await sleep(800)
            continue
          }
          break
        }
      }
      if (lastConnErr) {
        throw createDoubaoStructuredError(
          `豆包账号 ${formatAccountTag(account)} 连接失败：${String(lastConnErr?.message || lastConnErr)}`,
          {
            errorCode: 'BOUND_ACCOUNT_OFFLINE',
            retryable: false,
            suggestedAction: 'start_account_worker',
            conversationId: convId,
            ...accMeta,
          }
        )
      }
      if ((await bridge.isLoggedIn()) === false) {
        throw createDoubaoStructuredError(buildLoginRequiredMsg(account), {
          errorCode: 'LOGIN_REQUIRED',
          retryable: false,
          suggestedAction: 'login_silent_worker_once',
          conversationId: convId,
          ...accMeta,
        })
      }
      if (await bridge.detectVerificationChallenge()) {
        throw createDoubaoStructuredError(buildVerificationRequiredMsg(account, convId), {
          errorCode: 'VERIFICATION_REQUIRED',
          retryable: false,
          suggestedAction: 'open_visible_window_and_verify_manually',
          conversationId: convId,
          ...accMeta,
        })
      }
      await dismissBlockingModals(bridge.session)
      await pressEsc(bridge.session)
      const opened = await bridge.openSessionById(convId)
      if (!opened) {
        throw createDoubaoStructuredError(
          `未能在绑定账号 ${formatAccountTag(account)} 中打开指定豆包会话 conversation_id=${convId}`,
          {
            errorCode: 'CONVERSATION_NOT_FOUND',
            retryable: false,
            suggestedAction: 'call_doubao_list_conversations_or_start_new_chat',
            conversationId: convId,
            ...accMeta,
          }
        )
      }
      await clearSkillPill(bridge.session, ['图片生成', '视频生成', '音乐生成']).catch(() => {})
      if (preparedRefs.length) {
        await bridge.attachImages(preparedRefs)
      }
      await bridge.waitForImagesStable({ quietMs: 600, maxMs: 3500 })
      const beforeSnap = await bridge.getTurnSnapshot()
      const beforeKeys = (await bridge.collectImageUrls().catch(() => [])).map(imageKey)
      await bridge.type(prompt)
      await bridge.waitForSendReady(25000)
      try {
        await bridge.submit()
      } catch (sendErr) {
        const sendCode = String(sendErr?.errorCode || 'SEND_FAILED').toUpperCase()
        if (sendCode === 'VERIFICATION_REQUIRED') {
          throw createDoubaoStructuredError(buildVerificationRequiredMsg(account, convId), {
            errorCode: 'VERIFICATION_REQUIRED',
            retryable: false,
            suggestedAction: 'open_visible_window_and_verify_manually',
            conversationId: convId,
            ...accMeta,
          })
        }
        await bridge.clearComposer({ clearAttachments: preparedRefs.length > 0 }).catch(() => {})
        throw createDoubaoStructuredError(String(sendErr?.message || sendErr), {
          errorCode: sendCode,
          retryable: sendErr?.retryable !== false,
          suggestedAction: sendCode === 'RATE_LIMITED' ? 'wait_or_switch_account' : 'retry_continue',
          conversationId: convId,
          ...accMeta,
        })
      }
      await sleep(1000)

      const result = await bridge.waitForTurnResult(beforeKeys, beforeSnap.receiveCount, {
        expectImage: false,
        beforeReply: beforeSnap.latestReply || '',
        timeoutMs: timeout,
      })
      const finalConvId = result.conversationId || convId
      const finalTitle = result.conversationTitle || (await bridge.getCurrentConversationTitle().catch(() => ''))

      if (!result.ok) {
        const errCode = result.errorCode || 'CONTINUE_FAILED'
        throw createDoubaoStructuredError(
          errCode === 'VERIFICATION_REQUIRED'
            ? buildVerificationRequiredMsg(account, finalConvId)
            : (result.error || '文字续接失败'),
          {
            errorCode: errCode,
            retryable: Boolean(result.retryable),
            suggestedAction: result.suggestedAction || 'retry_continue',
            assistantReply: result.assistantReply || '',
            followUp: result.followUp || null,
            conversationId: finalConvId,
            conversationTitle: finalTitle,
            ...accMeta,
          }
        )
      }

      // 如果文字对话里豆包意外也出了一张图且调用方给了 out，顺手下载保存
      let savedImage = null
      if (result.urls?.length && out) {
        try {
          const targetKeys = result.keys.length ? [result.keys[result.keys.length - 1]] : result.keys
          let urls = result.urls
          const originals = await bridge.ensureOriginalUrls(targetKeys).catch(() => [])
          if (originals.length) urls = originals
          const tmpDir = path.join(getDataDir(), 'doubao_raw')
          fs.mkdirSync(tmpDir, { recursive: true })
          const rawFile = path.join(tmpDir, `raw_cont_${Date.now()}.png`)
          const absOut = path.resolve(WORKSPACE_ROOT, out)
          let downloadedFile = ''
          try {
            const dl = await downloadImage(urls[urls.length - 1], rawFile)
            downloadedFile = dl?.file || ''
            savedImage = finalizeImageForUrhoX(dl.file, absOut, size, writeXml)
          } finally {
            removeTempFileQuietly(downloadedFile, absOut)
            removeTempFileQuietly(rawFile, absOut)
          }
        } catch { /* optional */ }
      }

      const ledger = upsertSessionLedger({
        conversationId: finalConvId,
        title: finalTitle,
        ...accMeta,
        lastOutFile: savedImage?.file,
        lastPrompt: prompt,
        lastAssistantReply: result.assistantReply || '',
        followUp: result.followUp || null,
        incrementTurn: true,
        status: 'ok',
        errorCode: null,
        suggestedAction: null,
      })
      if (!account.isAdhoc) {
        const accountHint = await bridge.getAccountHint().catch(() => '')
        recordAccountSuccess(account.id, { accountHint, countAsImage: Boolean(savedImage?.file) })
      }

      return {
        ok: true,
        kind: result.kind,
        provider: 'doubao-cdp',
        ...accMeta,
        conversationId: finalConvId,
        conversationTitle: finalTitle,
        assistantReply: result.assistantReply || '',
        followUp: result.followUp || { hasFollowUpOptions: false, options: [] },
        turnCount: ledger?.turnCount || 1,
        canContinue: true,
        ...(savedImage ? {
          file: path.relative(WORKSPACE_ROOT, savedImage.file).replace(/\\/g, '/'),
          absFile: savedImage.file,
          width: savedImage.width,
          height: savedImage.height,
          mode: savedImage.mode,
          hasAlpha: savedImage.hasAlpha,
        } : {}),
        seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
      }
    } catch (err) {
      if (!account.isAdhoc && !err?.skipAccountFailureRecord) {
        // 人机验证是可自愈的中断，不是终止性故障：
        // 先在同一个 WKWebView 里尝试自动通过（有界），通过了就不把账号拉黑。
        await handleVerificationFailure({
          accountId: account.id,
          bridge,
          err,
          recordFailure: recordAccountFailure,
          log: (level, msg, extra) =>
            console.log(`[nightwatch:${level}] ${msg}`, extra ? JSON.stringify(extra).slice(0, 400) : ''),
        })
      }
      throw err
    } finally {
      bridge.close()
      lock.release()
    }
  }
  return typeof runInAccountQueue === 'function'
    ? await runInAccountQueue(account.id, execText)
    : await execText()
}

/** 列出近期豆包会话（融合本地会话账本与所有在线账号的实时左侧栏，自动回填缺失的账号绑定关系）。 */
export async function listDoubaoConversations({
  limit = 20,
  includeLiveSidebar = true,
  accountId = '',
  cdp = null,
  busyAccountIds = null,
} = {}) {
  const maxN = Math.max(1, Math.min(120, Number(limit) || 20))
  const filterAccId = sanitizeAccountId(accountId)
  const pool = loadAccountPool()
  const accountMap = new Map(pool.accounts.map((a) => [a.id, a]))
  const ledger = readSessionLedger()
  const ledgerMap = new Map(ledger.map((s) => [String(s.conversationId), s]))

  let targetAccounts = pool.accounts
  if (filterAccId) {
    targetAccounts = pool.accounts.filter((a) => a.id === filterAccId)
  } else if (cdp !== null && cdp !== undefined && Number(cdp) > 0) {
    const byPort = findAccountByPort(Number(cdp))
    targetAccounts = byPort ? [byPort] : [buildAdhocAccount(Number(cdp))]
  }

  const liveItems = []
  const syncedAccounts = []
  const skippedBusyAccounts = []
  let liveIncluded = false
  const notes = []

  if (includeLiveSidebar) {
    const browserExe = resolveBrowserExe() || DEFAULT_APP_EXE
    const perAccountLimit = Math.min(60, Math.max(20, maxN))
    await Promise.all(
      targetAccounts.map(async (acc) => {
        if (busyAccountIds && busyAccountIds.has(acc.id)) {
          skippedBusyAccounts.push(acc.label)
          return
        }
        if (!(await isCdpAlive(acc.cdpPort, 1000))) return
        const lock = new FileLock(getAccountLockFile(acc.id))
        let locked = false
        try {
          await lock.acquire({ timeoutMs: 2500, pollMs: 200 })
          locked = true
          const bridge = new DoubaoBridge({
            port: acc.cdpPort,
            appExe: browserExe,
            autoLaunch: false,
            sessionFile: getAccountSessionFile(acc.id),
            profileDir: getAccountProfileDir(acc),
          })
          try {
            await bridge.connect()
            const rows = await bridge.listConversations(perAccountLimit)
            liveIncluded = true
            syncedAccounts.push(acc.id)
            for (const row of rows) {
              liveItems.push({ ...row, accountId: acc.id, accountLabel: acc.label, cdpPort: acc.cdpPort })
              const existing = ledgerMap.get(String(row.conversationId))
              if (existing && !existing.accountId && !acc.isAdhoc) {
                const updated = bindSessionAccount(row.conversationId, acc, { title: row.title, preserveUpdatedAt: true })
                if (updated) ledgerMap.set(String(row.conversationId), updated)
              }
            }
          } finally {
            bridge.close()
          }
        } catch {
          skippedBusyAccounts.push(acc.label)
        } finally {
          if (locked) lock.release()
        }
      })
    )
    if (skippedBusyAccounts.length > 0) {
      notes.push(`账号 ${skippedBusyAccounts.join('、')} 正在生图，已跳过其实时侧栏读取（返回本地账本快照，零阻塞）`)
    }
  }

  const merged = []
  const seen = new Set()
  const defAcc = getDefaultAccount()

  const resolveLabel = (accId, fallbackLabel = '', fallbackPort = null) => {
    const a = accId ? accountMap.get(accId) : null
    return {
      accountId: accId || '',
      accountLabel: a?.label || fallbackLabel || (accId ? accId : (pool.accounts.length === 1 ? defAcc.label : '')),
      cdpPort: a?.cdpPort || fallbackPort || (pool.accounts.length === 1 ? defAcc.cdpPort : null),
    }
  }

  for (const live of liveItems) {
    const id = String(live.conversationId)
    if (seen.has(id)) continue
    seen.add(id)
    const meta = ledgerMap.get(id) || {}
    merged.push({
      conversationId: id,
      title: live.title || meta.title || '',
      accountId: live.accountId,
      accountLabel: live.accountLabel,
      cdpPort: live.cdpPort,
      active: Boolean(live.active),
      inLiveSidebar: true,
      inLedger: Boolean(ledgerMap.has(id)),
      lastOutFile: meta.lastOutFile || '',
      lastPrompt: meta.lastPrompt || '',
      lastAssistantReply: meta.lastAssistantReply || '',
      followUp: meta.followUp || null,
      ratio: meta.ratio || null,
      transparent: meta.transparent ?? null,
      mediaType: meta.mediaType || 'image',
      ...(meta.videoModel ? { videoModel: meta.videoModel } : {}),
      ...(meta.durationSec ? { durationSec: meta.durationSec } : {}),
      turnCount: meta.turnCount || null,
      status: meta.status || 'unknown',
      errorCode: meta.errorCode || null,
      updatedAt: meta.updatedAt || null,
    })
  }

  for (const meta of ledger) {
    const id = String(meta.conversationId)
    if (seen.has(id)) continue
    const effectiveAccId = sanitizeAccountId(meta.accountId || '') || (pool.accounts.length === 1 ? defAcc.id : '')
    if (filterAccId && effectiveAccId !== filterAccId) continue
    seen.add(id)
    const accInfo = resolveLabel(effectiveAccId, meta.accountLabel, meta.cdpPort)
    merged.push({
      conversationId: id,
      title: meta.title || '',
      accountId: accInfo.accountId,
      accountLabel: accInfo.accountLabel,
      cdpPort: accInfo.cdpPort,
      active: false,
      inLiveSidebar: false,
      inLedger: true,
      lastOutFile: meta.lastOutFile || '',
      lastPrompt: meta.lastPrompt || '',
      lastAssistantReply: meta.lastAssistantReply || '',
      followUp: meta.followUp || null,
      ratio: meta.ratio || null,
      transparent: meta.transparent ?? null,
      mediaType: meta.mediaType || 'image',
      ...(meta.videoModel ? { videoModel: meta.videoModel } : {}),
      ...(meta.durationSec ? { durationSec: meta.durationSec } : {}),
      turnCount: meta.turnCount || 1,
      status: meta.status || 'ok',
      errorCode: meta.errorCode || null,
      updatedAt: meta.updatedAt || null,
    })
  }

  // 先排定更新时间再截取最近会话。无时间记录的会话优先展示当前打开的会话。
  merged.sort((a, b) => {
    const aTime = sessionUpdatedAtMs(a)
    const bTime = sessionUpdatedAtMs(b)
    if (aTime !== bTime) return bTime - aTime
    if (!Number.isFinite(aTime)) {
      if (a.active !== b.active) return Number(b.active) - Number(a.active)
      if (a.inLiveSidebar !== b.inLiveSidebar) return Number(b.inLiveSidebar) - Number(a.inLiveSidebar)
      if (a.inLiveSidebar) return a.accountId.localeCompare(b.accountId)
    }
    return a.conversationId.localeCompare(b.conversationId)
  })

  const liveNote = notes.join('；') || null
  return {
    ok: true,
    count: Math.min(merged.length, maxN),
    liveSidebarIncluded: liveIncluded,
    syncedAccounts,
    ...(skippedBusyAccounts.length ? { skippedBusyAccounts } : {}),
    ...(liveNote ? { liveNote } : {}),
    conversations: merged.slice(0, maxN),
  }
}

/** 读取指定豆包会话（或当前打开会话）的最近多轮消息历史，严格路由到其绑定账号。 */
export async function readDoubaoConversation({
  conversationId = '',
  lastTurns = 6,
  accountId = '',
  cdp = null,
  runInAccountQueue = null,
  busyAccountIds = null,
} = {}) {
  const targetId = String(conversationId || '').trim()
  let account
  if (targetId) {
    const resolved = await resolveConversationAccount(targetId, {
      accountId,
      cdp,
      allowLiveProbe: true,
      busyAccountIds,
    })
    account = resolved.account
  } else if (accountId) {
    account = getAccountById(accountId)
    if (!account) {
      throw createDoubaoStructuredError(`未找到指定的豆包账号 ID: ${accountId}`, {
        errorCode: 'ACCOUNT_NOT_FOUND',
        retryable: false,
      })
    }
  } else if (cdp !== null && cdp !== undefined && Number(cdp) > 0) {
    account = buildAdhocAccount(Number(cdp))
  } else {
    account = getDefaultAccount()
  }

  const accMeta = {
    accountId: account.id,
    accountLabel: account.label || account.id,
    cdpPort: account.cdpPort,
  }

  const execRead = async () => {
    const lock = new FileLock(getAccountLockFile(account.id))
    await lock.acquire({ timeoutMs: 15000 })
    const bridge = new DoubaoBridge({
      port: account.cdpPort,
      appExe: resolveBrowserExe() || DEFAULT_APP_EXE,
      autoLaunch: false,
      sessionFile: getAccountSessionFile(account.id),
      profileDir: getAccountProfileDir(account),
    })
    try {
      await bridge.connect()
      if (targetId) {
        const opened = await bridge.openSessionById(targetId)
        if (!opened) {
          throw createDoubaoStructuredError(
            `未能在绑定账号 ${formatAccountTag(account)} 中打开指定豆包会话 conversation_id=${targetId}`,
            {
              errorCode: 'CONVERSATION_NOT_FOUND',
              retryable: false,
              suggestedAction: 'call_doubao_list_conversations',
              conversationId: targetId,
              ...accMeta,
            }
          )
        }
        await sleep(500)
      }
      const history = await bridge.readConversationHistory(lastTurns)
      const convKey = history.conversationId || targetId
      let ledger = findSessionLedgerEntry(convKey)
      if (convKey && (!ledger || !ledger.accountId) && !account.isAdhoc) {
        ledger = bindSessionAccount(convKey, account, { title: history.conversationTitle, preserveUpdatedAt: true }) || ledger
      }
      return {
        ok: true,
        ...accMeta,
        ...history,
        ledger: ledger || null,
        canContinue: Boolean(history.conversationId),
      }
    } finally {
      bridge.close()
      lock.release()
    }
  }
  return typeof runInAccountQueue === 'function'
    ? await runInAccountQueue(account.id, execRead)
    : await execRead()
}

/** 调用豆包原生「音乐生成」技能生成 BGM / 歌曲，监听音频流/页面播放器并下载转码。 */
export async function runDoubaoMusic({
  prompt,
  out,
  instrumental = true,
  lufs = -14,
  trimSec = 0,
  timeout = 240000,
  accountId = '',
  cdp = null,
}) {
  const t0 = Date.now()
  const account = accountId
    ? (getAccountById(accountId) || getDefaultAccount())
    : (cdp ? buildAdhocAccount(cdp) : (selectCandidateAccounts({ advanceCursor: true }).candidates[0] || getDefaultAccount()))
  const lock = new FileLock(getAccountLockFile(account.id))
  await lock.acquire()
  const bridge = new DoubaoBridge({
    port: account.cdpPort,
    appExe: resolveBrowserExe() || DEFAULT_APP_EXE,
    autoLaunch: loadAccountPool().accounts.length === 1,
    reuseSession: false,
    sessionFile: getAccountSessionFile(account.id),
    profileDir: getAccountProfileDir(account),
  })
  let onMsg = null
  let networkEnabled = false
  try {
    await bridge.connect()
    if ((await bridge.isLoggedIn()) === false) {
      throw new Error(buildLoginRequiredMsg(account))
    }
    await dismissBlockingModals(bridge.session)
    await bridge.newChat()
    await sleep(900)

    const activated = await ensureMusicSkill(bridge.session)
    if (!activated) {
      throw new Error('未能激活豆包「音乐生成」技能模式')
    }

    await bridge.session.send('Network.enable').catch(() => {})
    networkEnabled = true
    const candidateUrls = new Map() // url -> { kind, mime, size }
    const reqMeta = new Map()

    const isLikelyAudioUrl = (u, mime = '') => {
      const m = String(mime || '').toLowerCase()
      if (m.startsWith('audio/')) return true
      if (/\.(mp3|m4a|wav|ogg|aac|flac)(\?|$)/i.test(u)) return true
      if (/(music|audio|song|sami|aigc_music|tos-cn-v-)/i.test(u) && /(byte|doubao|volc|snssdk|tiktok|pstatp)/i.test(u) && !/\.(png|jpg|jpeg|webp|svg|js|css|woff2?)(\?|$)/i.test(u) && !m.startsWith('image/') && !m.startsWith('text/')) {
        return true
      }
      return false
    }

    onMsg = (ev) => {
      try {
        const msg = JSON.parse(typeof ev.data === 'string' ? ev.data : '')
        if (msg.method === 'Network.responseReceived') {
          const r = msg.params?.response
          const u = String(r?.url || '')
          const mime = String(r?.mimeType || '').toLowerCase()
          const status = Number(r?.status || 0)
          if (!u.startsWith('http') || status >= 400) return
          reqMeta.set(msg.params.requestId, { url: u, mime, status })
          if (isLikelyAudioUrl(u, mime)) {
            candidateUrls.set(u, { mime, source: 'network', seenAt: Date.now() })
          }
        } else if (msg.method === 'Network.loadingFinished') {
          const meta = reqMeta.get(msg.params?.requestId)
          if (meta && candidateUrls.has(meta.url)) {
            const cur = candidateUrls.get(meta.url)
            cur.encodedDataLength = msg.params?.encodedDataLength || 0
          }
        }
      } catch {}
    }
    bridge.session.ws.addEventListener('message', onMsg)

    const collectDomAudio = async () => await bridge.session.evaluate(`(() => {
      const urls = new Set();
      for (const el of document.querySelectorAll('audio, audio source')) {
        const s = el.currentSrc || el.src || '';
        if (s.startsWith('http')) urls.add(s);
      }
      // Check data-url / download links / performance entries for audio files
      for (const entry of performance.getEntriesByType('resource')) {
        const n = String(entry.name || '');
        if (n.startsWith('http') && (/\\.(mp3|m4a|wav|ogg|aac)(\\?|$)/i.test(n) || /(music|song|audio_gen|aigc_music)/i.test(n))) {
          if (!/\\.(png|jpg|jpeg|webp|svg|js|css)(\\?|$)/i.test(n)) urls.add(n);
        }
      }
      return [...urls];
    })()`).catch(() => [])

    const beforeUrls = new Set(await collectDomAudio())

    // 构造清晰的音乐生成提示词（纯音乐模式显式声明无人声无歌词）
    const finalPrompt = instrumental && !/纯音乐|无人声|器乐|instrumental/i.test(prompt)
      ? `创作一首纯音乐（器乐演奏、无人声、无歌词）：${prompt}`
      : prompt

    await bridge.type(finalPrompt)
    await sleep(300)
    await bridge.submit()

    const deadline = Date.now() + timeout
    let foundUrl = null
    let clickedPlay = false
    let lastText = ''

    while (Date.now() < deadline) {
      await sleep(2500)

      // 1. Check DOM <audio> and performance entries
      const domUrls = await collectDomAudio()
      for (const u of domUrls) {
        if (!beforeUrls.has(u)) {
          foundUrl = u
          break
        }
      }
      if (foundUrl) break

      // 2. Check captured Network audio responses (prefer explicit audio/* MIME or >50KB)
      for (const [u, info] of candidateUrls.entries()) {
        if (beforeUrls.has(u)) continue
        if (info.mime.startsWith('audio/') || /\.(mp3|m4a|wav|ogg|aac)(\?|$)/i.test(u) || (info.encodedDataLength || 0) > 60000) {
          foundUrl = u
          break
        }
      }
      if (foundUrl) break

      // 3. 一旦页面上出现生成好的音乐卡片播放器但尚未自动加载 audio URL，点一下卡片的播放按钮触发浏览器拉取真实音频流
      if (!clickedPlay) {
        const playBtn = await bridge.session.evaluate(`(() => {
          const cards = [...document.querySelectorAll('[class*="music"],[class*="Music"],[class*="audio"],[class*="Audio"],[data-testid*="music"],[data-testid*="audio"]')];
          for (const c of cards) {
            const r = c.getBoundingClientRect();
            if (r.top < 80 || r.top > 520 || r.width < 120) continue;
            const btn = c.querySelector('button,[role="button"],svg');
            if (btn) {
              const br = btn.getBoundingClientRect();
              if (br.width >= 16 && br.height >= 16 && br.top > 80 && br.top < 520) {
                return { x: Math.round(br.left + br.width / 2), y: Math.round(br.top + br.height / 2), cls: String(c.className || '').slice(0, 60) };
              }
            }
          }
          // Fallback: check aria-label="播放" / "Play" inside message stream
          const playEl = [...document.querySelectorAll('button,[role="button"]')].find(b => {
            const r = b.getBoundingClientRect();
            const label = (b.getAttribute('aria-label') || b.getAttribute('title') || b.innerText || '').trim();
            return r.top > 80 && r.top < 520 && r.left > 260 && /^(播放|Play|试听)$/i.test(label);
          });
          if (playEl) {
            const br = playEl.getBoundingClientRect();
            return { x: Math.round(br.left + br.width / 2), y: Math.round(br.top + br.height / 2), cls: 'aria-play' };
          }
          return null;
        })()`).catch(() => null)
        if (playBtn) {
          await clickAt(bridge.session, playBtn.x, playBtn.y)
          clickedPlay = true
          await sleep(1800)
        }
      }

      lastText = await bridge.session.evaluate(`(document.body?.innerText || '').slice(-420)`).catch(() => '')
      if (/无法生成|额度不足|次数已用完|今日.*上限/.test(lastText)) break
    }
    bridge.session.ws.removeEventListener('message', onMsg)

    if (!foundUrl) {
      // Debug dump of candidate URLs to aid diagnosis if music UI changed
      const debugCandidates = [...candidateUrls.entries()].slice(0, 8).map(([u, i]) => ({ url: u.slice(0, 120), mime: i.mime, bytes: i.encodedDataLength || 0 }))
      throw new Error(`未捕获到豆包音乐音频流 (clickedPlay=${clickedPlay}, candidates=${JSON.stringify(debugCandidates)}, tail=${lastText.slice(-180)})`)
    }

    // Pause audio playback inside Doubao so it doesn't keep playing aloud on user's speakers
    await bridge.session.evaluate(`(() => { for (const a of document.querySelectorAll('audio')) { try { a.pause(); a.muted = true; } catch {} } })()`).catch(() => {})

    const res = await fetch(foundUrl, {
      headers: {
        'User-Agent': MAC_CHROME_UA,
        Referer: 'https://www.doubao.com/',
      },
    })
    if (!res.ok) throw new Error(`下载豆包音乐音频失败 HTTP ${res.status}`)
    const buf = Buffer.from(await res.arrayBuffer())
    if (buf.length < 4096) throw new Error(`下载的音频体积过小 (${buf.length} bytes)，疑似非有效音频流`)

    const tmpRaw = path.join(getDataDir(), 'doubao_raw', `music_${Date.now()}.bin`)
    const absOut = path.resolve(getDataDir(), out)
    let meta
    try {
      fs.mkdirSync(path.dirname(tmpRaw), { recursive: true })
      fs.writeFileSync(tmpRaw, buf)
      meta = finalizeAudioWithFfmpeg(tmpRaw, absOut, { lufs, trimSec })
    } finally {
      removeTempFileQuietly(tmpRaw, absOut)
    }
    const finalFile = meta.file || absOut
    return {
      ok: true,
      provider: 'doubao-cdp',
      model: 'doubao-music',
      file: finalFile,
      absFile: finalFile,
      durationSec: meta.durationSec,
      sampleRate: meta.sampleRate,
      channels: meta.channels,
      bytes: meta.bytes,
      rawBytes: buf.length,
      lufsTarget: lufs,
      ...(meta.warning ? { warning: meta.warning } : {}),
      seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
    }
  } finally {
    if (onMsg && bridge.session?.ws) {
      try { bridge.session.ws.removeEventListener('message', onMsg) } catch {}
    }
    if (networkEnabled && bridge.session) {
      await bridge.session.send('Network.disable').catch(() => {})
    }
    bridge.close()
    lock.release()
  }
}

async function cmdBatch(opts) {
  const spec = JSON.parse(fs.readFileSync(path.resolve(WORKSPACE_ROOT, opts.spec), 'utf8'))
  const tasks = Array.isArray(spec) ? spec : spec.tasks
  if (!Array.isArray(tasks) || !tasks.length) throw new Error('batch spec 中缺少 tasks 数组')

  const account = opts.accountId
    ? (getAccountById(opts.accountId) || getDefaultAccount())
    : (opts.cdp ? buildAdhocAccount(opts.cdp) : getDefaultAccount())
  const lock = new FileLock(getAccountLockFile(account.id))
  await lock.acquire()
  const bridge = new DoubaoBridge({
    port: account.cdpPort,
    appExe: resolveBrowserExe() || DEFAULT_APP_EXE,
    autoLaunch: true,
    reuseSession: true,
    sessionFile: getAccountSessionFile(account.id),
    profileDir: getAccountProfileDir(account),
  })
  const results = []
  try {
    await bridge.connect()
    if ((await bridge.isLoggedIn()) === false) {
      throw new Error(buildLoginRequiredMsg(account))
    }
    await bridge.ensureSession()
    for (let i = 0; i < tasks.length; i++) {
      const t = tasks[i]
      try {
        const r = await generateOneImage(bridge, {
          prompt: t.prompt,
          outPath: t.out,
          ratio: t.ratio || '1:1',
          transparent: t.transparent,
          background: t.background,
          size: t.size || '',
          refImages: t.refImages || [],
          timeoutMs: t.timeoutMs || opts.timeout,
          newChat: false,
          account,
        })
        results.push({ index: i, name: t.name || t.out, ...r })
      } catch (e) {
        results.push({ index: i, name: t.name || t.out, ok: false, error: String(e?.message || e) })
      }
      await sleep(1200)
    }
    console.log(JSON.stringify({ ok: results.every((r) => r.ok), count: results.length, results }, null, 2))
    return results.every((r) => r.ok) ? 0 : 1
  } finally {
    bridge.close()
    lock.release()
  }
}

function parseCli(argv) {
  const cmd = argv[0] || 'status'
  const opts = {
    cmd,
    cdp: null,
    accountId: '',
    ratio: '',
    model: 'auto',
    durationSec: null,
    autoConfirm: true,
    preferUnwatermarked: true,
    downloadExisting: false,
    waitIfRendering: true,
    transparent: undefined,
    background: undefined,
    size: '',
    refs: [],
    out: '',
    prompt: '',
    spec: '',
    timeout: 0,
    newChat: true,
    sameChat: false,
    conversationId: '',
    expectImage: true,
    expectVideo: false,
    limit: 20,
    lastTurns: 6,
    instrumental: true,
    lufs: -14,
    trimSec: 0,
  }
  for (let i = 1; i < argv.length; i++) {
    const a = argv[i]
    switch (a) {
      case '--cdp': opts.cdp = Number(argv[++i]); break
      case '--account':
      case '--account-id': opts.accountId = argv[++i]; break
      case '--prompt': opts.prompt = argv[++i]; break
      case '--out': opts.out = argv[++i]; break
      case '--model': opts.model = argv[++i]; break
      case '--ratio': opts.ratio = argv[++i]; break
      case '--duration':
      case '--duration-seconds': opts.durationSec = argv[++i]; break
      case '--no-auto-confirm': opts.autoConfirm = false; break
      case '--auto-confirm': opts.autoConfirm = true; break
      case '--with-watermark': opts.preferUnwatermarked = false; break
      case '--download-existing': opts.downloadExisting = true; break
      case '--no-wait-rendering': opts.waitIfRendering = false; break
      case '--video': opts.expectVideo = true; break
      case '--transparent': opts.transparent = true; break
      case '--no-transparent':
      case '--keep-background': opts.transparent = false; opts.background = 'keep'; break
      case '--background': opts.background = argv[++i]; break
      case '--size': opts.size = argv[++i]; break
      case '--ref': opts.refs.push(argv[++i]); break
      case '--spec': opts.spec = argv[++i]; break
      case '--timeout': opts.timeout = Number(argv[++i]); break
      case '--new-chat': opts.newChat = true; break
      case '--same-chat': opts.sameChat = true; break
      case '--conversation-id':
      case '--conv': opts.conversationId = argv[++i]; break
      case '--text-only': opts.expectImage = false; opts.expectVideo = false; break
      case '--limit': opts.limit = Number(argv[++i]); break
      case '--turns': opts.lastTurns = Number(argv[++i]); break
      case '--vocals': opts.instrumental = false; break
      case '--instrumental': opts.instrumental = true; break
      case '--lufs': opts.lufs = Number(argv[++i]); break
      case '--trim': opts.trimSec = Number(argv[++i]); break
      default: break
    }
  }
  return opts
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
if (isMain) {
  const opts = parseCli(process.argv.slice(2))
  let code = 0
  try {
    if (opts.cmd === 'status') {
      if (opts.cdp || opts.accountId) {
        const target = opts.accountId ? (getAccountById(opts.accountId) || getDefaultAccount()) : opts.cdp
        const s = await getDoubaoStatus(target)
        console.log(JSON.stringify(s, null, 2))
        code = s.ok ? 0 : 1
      } else {
        const all = await getAllDoubaoStatuses()
        console.log(JSON.stringify({ ok: all.imageReady, imageReady: all.imageReady, videoReady: all.imageReady, ...all.primaryStatus, pool: all.poolState }, null, 2))
        code = all.imageReady || all.primaryStatus.ok ? 0 : 1
      }
    } else if (opts.cmd === 'image') {
      const r = await runDoubaoImage({ ...opts, timeout: opts.timeout || 180000, ratio: opts.ratio || (opts.conversationId ? '' : '1:1') })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'video') {
      const r = await runDoubaoVideo({ ...opts, timeout: opts.timeout || 360000 })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'fetch-video') {
      const r = await fetchDoubaoVideo({ ...opts, timeout: opts.timeout || 360000 })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'continue') {
      const r = await continueDoubaoConversation({ ...opts, timeout: opts.timeout || (opts.expectVideo ? 360000 : 180000) })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'conversations') {
      const r = await listDoubaoConversations({ limit: opts.limit, accountId: opts.accountId, cdp: opts.cdp })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'read') {
      const r = await readDoubaoConversation({ conversationId: opts.conversationId, lastTurns: opts.lastTurns, accountId: opts.accountId, cdp: opts.cdp })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'music') {
      const r = await runDoubaoMusic({ ...opts, timeout: Math.max(opts.timeout || 0, 240000) })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'batch') {
      code = await cmdBatch({ ...opts, timeout: opts.timeout || 180000 })
    } else {
      console.error('用法: node tools/doubao_media.mjs <status|image|video|fetch-video|continue|conversations|read|music|batch> ...')
      code = 2
    }
  } catch (e) {
    console.log(JSON.stringify(e?.structured || { ok: false, error: String(e?.message || e) }, null, 2))
    code = 1
  }
  process.exit(code)
}
