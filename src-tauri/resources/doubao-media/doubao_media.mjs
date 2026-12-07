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
  DoubaoBridge,
  DEFAULT_APP_EXE,
  DEFAULT_CDP_PORT,
  MAC_CHROME_UA,
  FileLock,
  isCdpAlive,
  isDoubaoProcessRunning,
  imageKey,
  downloadImage,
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
  sanitizeAccountId,
} from './doubao_account_pool.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
export const WORKSPACE_ROOT = getDataDir()
const SESSION_LEDGER_CAP = 200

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
  return `豆包账号 ${who} 页面弹出人机/安全验证${convHint}。已暂停向该账号分配新任务，请在「随心百宝 → 豆包媒体 → 账号池」将其切到前台可见窗口手动完成验证，完成后切回后台并点击「恢复可用」或直接续接。`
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
  const merged = {
    conversationId: id,
    title: entry.title || prev.title || '',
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
    turnCount: entry.incrementTurn ? (Number(prev.turnCount || 0) + 1) : Number(entry.turnCount || prev.turnCount || 1),
    status: entry.status || prev.status || 'ok',
    errorCode: entry.errorCode !== undefined ? entry.errorCode : null,
    suggestedAction: entry.suggestedAction !== undefined ? entry.suggestedAction : null,
    createdAt: prev.createdAt || new Date().toISOString(),
    updatedAt: entry.preserveUpdatedAt && prev.updatedAt ? prev.updatedAt : new Date().toISOString(),
  }
  if (idx >= 0) list.splice(idx, 1)
  list.unshift(merged)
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
      ? { failoverHistory: details.failoverHistory }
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
        const txt = (el.innerText || '').replace(/\\s+/g, ' ').trim()
        return Boolean(txt && txt.length < 600 && /安全验证|人机验证|请完成.*验证|拖动滑块|向右滑动|请按顺序点击|验证你是真人/.test(txt))
      }
      if (dialogs.some(isVerifyEl)) return null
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
        const pick = (re) => btns.find(b => re.test((b.getAttribute('aria-label') || b.getAttribute('title') || b.innerText || '').trim()))
        const target = pick(/^(关闭|close|×|✕)$/i)
          || pick(/^(跳过|暂不|以后再说|稍后再说|知道了|我知道了|取消)$/i)
          || pick(/^(开始体验|立即体验|确定|好的)$/i)
        if (target) {
          const r = target.getBoundingClientRect()
          return { kind: 'click', x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2), label: (target.getAttribute('aria-label') || target.innerText || '').trim() }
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

/** 切到新版豆包的「对话」模式（避免停留在「工作/本地电脑」模式）。 */
export async function ensureDialogMode(session) {
  const tabCoord = await session.evaluate(`(() => {
    const maxTabTop = Math.max(320, Math.round(window.innerHeight * 0.48));
    const btns = [...document.querySelectorAll('button,[role="button"]')].filter(b => b.getBoundingClientRect().width > 0);
    const hasWork = btns.some(b => (b.innerText || '').trim() === '工作' && b.getBoundingClientRect().top < maxTabTop);
    const dialog = btns.find(b => (b.innerText || '').trim() === '对话' && b.getBoundingClientRect().top < maxTabTop);
    if (!hasWork || !dialog) return null;
    const r = dialog.getBoundingClientRect();
    return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
  })()`).catch(() => null)
  if (tabCoord) {
    await clickAt(session, tabCoord.x, tabCoord.y)
    await sleep(900)
  }
}

/** 退出当前已激活的底部技能胶囊（如「图片生成」或「音乐生成」）。 */
async function clearSkillPill(session, names = ['图片生成', '音乐生成']) {
  const pillClose = await session.evaluate(`(() => {
    const targets = ${JSON.stringify(names)};
    const pill = [...document.querySelectorAll('div,span,button')].find(el => {
      const r = el.getBoundingClientRect();
      const t = (el.innerText || '').trim();
      return r.top > 520 && r.left > 260 && r.width > 50 && r.width < 160 && targets.includes(t);
    });
    if (!pill) return null;
    const r = pill.getBoundingClientRect();
    return { x: Math.round(r.right - 12), y: Math.round(r.top + r.height / 2) };
  })()`).catch(() => null)
  if (pillClose) {
    await clickAt(session, pillClose.x, pillClose.y)
    await sleep(600)
  }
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

/** 确保开启「图片生成」技能（默认 Seedream 5.5），动态适配任意窗口高度并闭环校验比例与透明背景状态。 */
export async function ensureSeedreamSettings(session, { ratio = '1:1', transparent = false } = {}) {
  await dismissBlockingModals(session)
  await ensureDialogMode(session)

  const readToolbar = async () => await session.evaluate(`(() => {
    const composer = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')?.getBoundingClientRect()
    const minY = composer ? Math.max(200, composer.top - 48) : Math.max(200, window.innerHeight * 0.45)
    return [...document.querySelectorAll('button,[role="button"]')]
      .filter(b => {
        const r = b.getBoundingClientRect()
        return r.width > 0 && r.height > 0 && r.left > 240 && r.top >= minY
      })
      .map(b => {
        const r = b.getBoundingClientRect()
        return {
          text: (b.innerText || '').replace(/\\s+/g, ' ').trim(),
          x: Math.round(r.left + r.width / 2),
          y: Math.round(r.top + r.height / 2),
        }
      })
      .filter(x => x.text)
  })()`).catch(() => [])

  let tb = await readToolbar()
  const hasSeedream = tb.some((b) => /Seedream|比例|保留背景|透明背景/.test(b.text))

  if (!hasSeedream) {
    // 若在音乐生成胶囊下，先点掉胶囊
    const inMusic = tb.some((b) => b.text === '模板')
    if (inMusic) await clearSkillPill(session, ['音乐生成'])

    tb = await readToolbar()
    const imgBtn = tb.find((b) => b.text === '图片生成')
    if (imgBtn) {
      await clickAt(session, imgBtn.x, imgBtn.y)
      await sleep(900)
    }
  }

  const findRatioBtn = async () => {
    const list = await readToolbar()
    return list.find((b) => /(比例|保留背景|透明背景|1:1|3:4|4:3|9:16|16:9|2:3|3:2)/.test(b.text)) || null
  }

  const findPopOption = async (target) => await session.evaluate(`(() => {
    const target = ${JSON.stringify(target)}
    const composer = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]')?.getBoundingClientRect()
    const maxY = composer ? composer.bottom + 24 : window.innerHeight
    const cands = [...document.querySelectorAll('*')].filter(el => {
      const r = el.getBoundingClientRect()
      return el.children.length === 0 && r.width > 0 && r.height > 0 && r.left > 240 && r.top > 60 && r.bottom <= maxY && (el.innerText || '').trim() === target
    })
    if (!cands.length) return null
    const el = cands[cands.length - 1]
    const r = el.getBoundingClientRect()
    return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) }
  })()`).catch(() => null)

  const wantBg = transparent ? '透明背景' : '保留背景'

  for (let attempt = 0; attempt < 2; attempt++) {
    const ratioBtn = await findRatioBtn()
    if (!ratioBtn) break
    const ratioOk = !ratio || ratioBtn.text.includes(ratio)
    const bgOk = ratioBtn.text.includes(wantBg)
    if (ratioOk && bgOk) break

    await clickAt(session, ratioBtn.x, ratioBtn.y)
    await sleep(550)

    if (ratio && !ratioOk) {
      const opt = await findPopOption(ratio)
      if (opt) {
        await clickAt(session, opt.x, opt.y)
        await sleep(350)
      }
    }

    if (!bgOk) {
      let bgOpt = await findPopOption(wantBg)
      if (!bgOpt) {
        // 某些版本点完比例会自动收起浮层，重新点开一次再选透明/保留背景
        const rb2 = await findRatioBtn()
        if (rb2) {
          await clickAt(session, rb2.x, rb2.y)
          await sleep(500)
          bgOpt = await findPopOption(wantBg)
        }
      }
      if (bgOpt) {
        await clickAt(session, bgOpt.x, bgOpt.y)
        await sleep(350)
      }
    }

    await pressEsc(session)
    await sleep(350)
  }

  const finalTb = await readToolbar()
  return finalTb.map((b) => b.text)
}

/** 确保开启「音乐生成」原生技能（直接点工具栏「音乐生成」或「更多技能 -> 音乐生成」），并清空默认歌词模板。 */
export async function ensureMusicSkill(session) {
  await ensureDialogMode(session)

  const isMusicActive = async () => await session.evaluate(`(() => {
    return [...document.querySelectorAll('button')].some(b => b.getBoundingClientRect().top > 480 && (b.innerText || '').trim() === '模板')
      || [...document.querySelectorAll('div,span')].some(el => el.children.length === 0 && el.getBoundingClientRect().top > 560 && el.getBoundingClientRect().left > 320 && el.getBoundingClientRect().left < 480 && (el.innerText || '').trim() === '音乐生成');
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

export async function getDoubaoStatus(portOrAccount = DEFAULT_CDP_PORT) {
  const isObj = portOrAccount && typeof portOrAccount === 'object'
  const account = isObj ? portOrAccount : (findAccountByPort(portOrAccount) || null)
  const port = Number(isObj ? (portOrAccount.cdpPort ?? portOrAccount.port) : portOrAccount) || DEFAULT_CDP_PORT
  const accountId = account?.id || (isObj ? (portOrAccount.id || '') : '')
  const accountLabel = account?.label || (isObj ? (portOrAccount.label || '') : '')
  const profileDir = account ? getAccountProfileDir(account) : undefined
  const sessionFile = getAccountSessionFile(accountId || DEFAULT_ACCOUNT_ID)
  const browserExe = resolveBrowserExe() || DEFAULT_APP_EXE
  const alive = await isCdpAlive(port)
  const running = isDoubaoProcessRunning(port, profileDir)
  if (!alive) {
    return {
      ok: false,
      cdpAlive: false,
      doubaoRunning: running,
      hasVerification: false,
      ready: false,
      isolatedSilent: true,
      port,
      accountId: accountId || DEFAULT_ACCOUNT_ID,
      accountLabel: accountLabel || '主账号 #1',
      appExe: browserExe,
    }
  }
  const bridge = new DoubaoBridge({ port, appExe: browserExe, autoLaunch: false, sessionFile, profileDir })
  try {
    await bridge.connect()
    const loggedIn = await bridge.isLoggedIn()
    const hasVerification = await bridge.detectVerificationChallenge().catch(() => false)
    const accountHint = loggedIn === true ? await bridge.getAccountHint().catch(() => '') : ''
    const href = await bridge.session.evaluate('location.href').catch(() => '')
    return {
      ok: true,
      cdpAlive: true,
      loggedIn,
      hasVerification,
      accountHint,
      ready: Boolean(loggedIn === true && !hasVerification),
      isolatedSilent: true,
      href,
      port,
      accountId: accountId || DEFAULT_ACCOUNT_ID,
      accountLabel: accountLabel || '主账号 #1',
      appExe: browserExe,
    }
  } finally {
    bridge.close()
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
        hasVerification: false,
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
    // 非忙碌账号根据只读探活自动自愈 offline/login_required，并在出现人机验证弹窗时提前止损标记 needs_verify
    if (!st.pending && st.cdpAlive) {
      syncAccountLiveProbe(st.accountId, {
        cdpAlive: st.cdpAlive,
        loggedIn: st.loggedIn,
        hasVerification: st.hasVerification,
        accountHint: st.accountHint || '',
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
    { ok: false, cdpAlive: false, loggedIn: null, hasVerification: false, ready: false, port: DEFAULT_CDP_PORT }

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

  const toolbar = await ensureSeedreamSettings(bridge.session, { ratio: effectiveRatio, transparent: wantTransparent })
  if (wantTransparent && !toolbar.some((t) => t.includes('透明背景'))) {
    throw createDoubaoStructuredError(`未能成功开启豆包「透明背景」开关，当前工具栏: ${JSON.stringify(toolbar)}`, {
      errorCode: 'TOOLBAR_SWITCH_FAILED',
      retryable: true,
      suggestedAction: 'retry_image_generation',
      conversationId: await bridge.currentConversationId().catch(() => null),
      ...accMeta,
    })
  }
  if (!wantTransparent && toolbar.some((t) => t.includes('透明背景'))) {
    throw createDoubaoStructuredError(`未能成功切回豆包「保留背景」开关，当前工具栏: ${JSON.stringify(toolbar)}`, {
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
  await bridge.waitForSendReady(10000)
  await bridge.submit()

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
  let autoRetryAttempted = false

  // 智能自愈：若上传了参考图但豆包回复「没有拿到你上传的图片 / 请重新上传」，自动在同一会话补传参考图并重试一次！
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
    await bridge.waitForSendReady(10000)
    await bridge.submit()
    await sleep(1000)
    const retryRes = await bridge.waitForTurnResult(keys2, snap2.receiveCount, {
      expectImage: true,
      beforeReply: snap2.latestReply || '',
      timeoutMs,
    })
    result = retryRes
    if (retryRes.ok) autoRecovered = true
  }

  const finalConvId = result.conversationId || activeConvId || (await bridge.currentConversationId().catch(() => null))
  const finalTitle = result.conversationTitle || (await bridge.getCurrentConversationTitle().catch(() => ''))

  if (!result.ok || !result.urls?.length) {
    const errCode = result.errorCode || (result.timeout ? 'TIMEOUT' : 'NO_IMAGE_RETURNED')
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
  const dl = await downloadImage(urls[urls.length - 1], rawFile)

  const absOut = path.resolve(WORKSPACE_ROOT, outPath)
  const fin = finalizeImageForUrhoX(dl.file, absOut, size, writeXml)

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
}) {
  const execCore = async () => {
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
      if (!account.isAdhoc) {
        const errCode = err?.structured?.errorCode || err?.errorCode || ''
        recordAccountFailure(account.id, {
          errorCode: errCode,
          errorMessage: String(err?.message || err),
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
    const targetAcc = resolved.account
    if (!targetAcc.enabled && !targetAcc.isAdhoc) {
      throw createDoubaoStructuredError(
        `会话 ${convId} 绑定的豆包账号 ${formatAccountTag(targetAcc)} 当前已停用。请在「随心百宝 → 豆包媒体 → 账号池」重新启用该账号后再续接。`,
        {
          errorCode: 'BOUND_ACCOUNT_DISABLED',
          retryable: false,
          suggestedAction: 'enable_bound_account_and_retry',
          conversationId: convId,
          accountId: targetAcc.id,
          accountLabel: targetAcc.label,
          cdpPort: targetAcc.cdpPort,
        }
      )
    }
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
      // 人机验证：立即中止并向用户报告具体账号，绝不自动切换绕过验证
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
  const allLogin = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'LOGIN_REQUIRED')
  const allExhausted = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'QUOTA_EXHAUSTED')
  const allOffline = failoverHistory.length > 0 && failoverHistory.every((f) => f.errorCode === 'OFFLINE' || f.errorCode === 'CDP_UNREACHABLE')
  const hasTransient = failoverHistory.some((f) =>
    ['RATE_LIMITED', 'GENERATION_FAILED', 'TOAST_ERROR', 'TOOLBAR_SWITCH_FAILED', 'TIMEOUT', 'NETWORK_ERROR'].includes(f.errorCode)
  )
  throw createDoubaoStructuredError(
    `豆包账号池中全部 ${failoverHistory.length} 个候选账号均不可用：${summaryText}`,
    {
      errorCode: allLogin
        ? 'LOGIN_REQUIRED'
        : allExhausted
          ? 'QUOTA_EXHAUSTED'
          : allOffline
            ? 'CDP_UNREACHABLE'
            : lastCode === 'RATE_LIMITED'
              ? 'RATE_LIMITED'
              : 'ALL_ACCOUNTS_UNAVAILABLE',
      retryable: hasTransient,
      suggestedAction: allLogin
        ? 'login_silent_worker_once'
        : allOffline
          ? 'start_account_worker'
          : 'inspect_account_pool_in_wishbox',
      failoverHistory,
      accountStatuses: selection.blocked,
      ...(selection.earliestRetryAfterSec > 0 ? { retryAfterSec: selection.earliestRetryAfterSec } : {}),
    }
  )
}

/**
 * 续接已有豆包会话（支持两类智能续接）：
 *  1) expectImage=true ：在同一会话继续迭代修图、回答豆包的 1/2 建议出图、或补传参考图重试（天然保持角色画风一致 + 继承比例/透明底）；
 *  2) expectImage=false：纯文字追问/确认方案，返回完整 assistantReply 与后续建议（若豆包顺带出了图也会自动捕获并下载）。
 */
export async function continueDoubaoConversation({
  conversationId,
  prompt,
  out = '',
  expectImage = true,
  ratio = '',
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
    })
  }

  // 纯文字续接模式 —— 同样严格路由到会话绑定账号
  const resolved = await resolveConversationAccount(convId, {
    accountId,
    cdp,
    allowLiveProbe: true,
    busyAccountIds,
  })
  const account = resolved.account
  const accMeta = {
    accountId: account.id,
    accountLabel: account.label || account.id,
    cdpPort: account.cdpPort,
  }
  if (!account.enabled && !account.isAdhoc) {
    throw createDoubaoStructuredError(
      `会话 ${convId} 绑定的豆包账号 ${formatAccountTag(account)} 当前已停用。请在「随心百宝 → 豆包媒体 → 账号池」重新启用该账号后再续接。`,
      {
        errorCode: 'BOUND_ACCOUNT_DISABLED',
        retryable: false,
        suggestedAction: 'enable_bound_account_and_retry',
        conversationId: convId,
        ...accMeta,
      }
    )
  }

  const t0 = Date.now()
  const preparedRefs = prepareRefImagesForDoubao(refs)
  const execText = async () => {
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
      await clearSkillPill(bridge.session, ['图片生成', '音乐生成']).catch(() => {})
      if (preparedRefs.length) {
        await bridge.attachImages(preparedRefs)
      }
      await bridge.waitForImagesStable({ quietMs: 600, maxMs: 3500 })
      const beforeSnap = await bridge.getTurnSnapshot()
      const beforeKeys = (await bridge.collectImageUrls().catch(() => [])).map(imageKey)
      await bridge.type(prompt)
      await bridge.waitForSendReady(10000)
      await bridge.submit()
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
          const dl = await downloadImage(urls[urls.length - 1], rawFile)
          const absOut = path.resolve(WORKSPACE_ROOT, out)
          savedImage = finalizeImageForUrhoX(dl.file, absOut, size, writeXml)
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
        recordAccountSuccess(account.id, { accountHint })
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
      if (!account.isAdhoc) {
        recordAccountFailure(account.id, {
          errorCode: err?.structured?.errorCode || err?.errorCode || '',
          errorMessage: String(err?.message || err),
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
      turnCount: meta.turnCount || 1,
      status: meta.status || 'ok',
      errorCode: meta.errorCode || null,
      updatedAt: meta.updatedAt || null,
    })
  }

  // 多账号合并时按 updatedAt 倒序排列（保持无时间戳的实时侧栏条目在合理位置）
  if (targetAccounts.length > 1) {
    merged.sort((a, b) => {
      if (a.updatedAt && b.updatedAt) return String(b.updatedAt).localeCompare(String(a.updatedAt))
      if (a.updatedAt && !b.updatedAt) return -1
      if (!a.updatedAt && b.updatedAt) return 1
      return Number(Boolean(b.active)) - Number(Boolean(a.active))
    })
  }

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

    const onMsg = (ev) => {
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
    fs.mkdirSync(path.dirname(tmpRaw), { recursive: true })
    fs.writeFileSync(tmpRaw, buf)

    const absOut = path.resolve(getDataDir(), out)
    const meta = finalizeAudioWithFfmpeg(tmpRaw, absOut, { lufs, trimSec })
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
    transparent: undefined,
    background: undefined,
    size: '',
    refs: [],
    out: '',
    prompt: '',
    spec: '',
    timeout: 180000,
    newChat: true,
    sameChat: false,
    conversationId: '',
    expectImage: true,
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
      case '--ratio': opts.ratio = argv[++i]; break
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
      case '--text-only': opts.expectImage = false; break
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
        console.log(JSON.stringify({ ok: all.imageReady, imageReady: all.imageReady, ...all.primaryStatus, pool: all.poolState }, null, 2))
        code = all.imageReady || all.primaryStatus.ok ? 0 : 1
      }
    } else if (opts.cmd === 'image') {
      const r = await runDoubaoImage({ ...opts, ratio: opts.ratio || (opts.conversationId ? '' : '1:1') })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'continue') {
      const r = await continueDoubaoConversation(opts)
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'conversations') {
      const r = await listDoubaoConversations({ limit: opts.limit, accountId: opts.accountId, cdp: opts.cdp })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'read') {
      const r = await readDoubaoConversation({ conversationId: opts.conversationId, lastTurns: opts.lastTurns, accountId: opts.accountId, cdp: opts.cdp })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'music') {
      const r = await runDoubaoMusic({ ...opts, timeout: Math.max(opts.timeout, 240000) })
      console.log(JSON.stringify(r, null, 2))
    } else if (opts.cmd === 'batch') {
      code = await cmdBatch(opts)
    } else {
      console.error('用法: node tools/doubao_media.mjs <status|image|continue|conversations|read|music|batch> ...')
      code = 2
    }
  } catch (e) {
    console.log(JSON.stringify(e?.structured || { ok: false, error: String(e?.message || e) }, null, 2))
    code = 1
  }
  process.exit(code)
}
