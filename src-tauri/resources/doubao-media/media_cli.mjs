#!/usr/bin/env node
/**
 * 统一免常驻媒体生产 CLI（豆包 Seedream 5.5 + 火山方舟 Seed-Audio-1.5 + 豆包 TTS 3.0/2.0 + 本地 SFX）
 *
 * 特点：
 *   - 优先检测本地 127.0.0.1:8787 媒体网关；若网关已启动则通过网关串行排队调用
 *   - 若网关未启动，直接进程内调用 doubao_media.mjs / ark_media.mjs / sfx_synth.py，永不因“未开服务”报错
 *   - 全命令输出标准 JSON，便于任意 Agent / 脚本解析结果与产物路径
 *
 * 用法示例：
 *   node tools/media_cli.mjs health
 *   node tools/media_cli.mjs voices
 *   node tools/media_cli.mjs image --prompt "..." --out assets/image/toys/toy_x.png --transparent --size 256x320 --ratio 3:4
 *   node tools/media_cli.mjs bgm   --prompt "..." --out assets/audio/bgm_twilight_waltz.ogg --duration 65 --loop 2.5 --lufs -16
 *   node tools/media_cli.mjs sfx   --prompt "..." --out assets/audio/sfx_box_shake.ogg --duration 2 --lufs -14
 *   node tools/media_cli.mjs sfx   --preset ui_click --out assets/audio/sfx_ui_click.ogg --provider local-sfx
 *   node tools/media_cli.mjs voice --text "主播开播啦！" --voice fan_caomei --out assets/audio/vo_caomei_welcome.ogg
 */
import fs from 'node:fs'
import path from 'node:path'
import { getDataDir, getEnv } from './env_loader.mjs'
import {
  getAllDoubaoStatuses,
  runDoubaoImage,
  runDoubaoVideo,
  continueDoubaoConversation,
  listDoubaoConversations,
  readDoubaoConversation,
  runDoubaoMusic,
  resolveTransparentIntent,
} from './doubao_media.mjs'
import {
  addDoubaoAccount,
  deleteDoubaoAccount,
  setAccountPoolStrategy,
  resetAccountCooldown,
} from './doubao_account_pool.mjs'
import { getArkStatus, generateArkAudio, generateArkSpeech, generateOpenSpeechTTS, generateArkImage } from './ark_media.mjs'
import { getArkPoolPublicState, addArkKeys, deleteArkKey, setArkStrategy, resetArkKeyCooldown, testArkKeys } from './ark_key_pool.mjs'
import { VOICE_PRESETS } from './voice_presets.mjs'
import { synthesizeLocalSfx } from './sfx_synth.mjs'

const DATA_DIR = getDataDir()
const API_PORT = Number(getEnv('MEDIA_API_PORT', '27613'))
const API_BASE = `http://127.0.0.1:${API_PORT}`
const DOUBAO_CDP_PORT = Number(getEnv('DOUBAO_CDP_PORT', '9226'))

/** 位于当前工作目录内返回相对路径，跨目录外部路径直接返回绝对路径避免 `../../../../`。 */
function formatCliFilePath(baseDir, savedPath) {
  const full = String(savedPath || '')
  if (!full) return ''
  const rel = path.relative(baseDir, full).replace(/\\/g, '/')
  if (!rel || rel.startsWith('../') || rel === '..' || path.isAbsolute(rel)) {
    return full
  }
  return rel
}

function parseArgs(argv) {
  const args = { _: [], refs: [] }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    if (!a.startsWith('--')) {
      args._.push(a)
      continue
    }
    const key = a.slice(2)
    if (key === 'transparent' || key === 'no-transparent' || key === 'keep-background' || key === 'no-xml' || key === 'no-gateway' || key === 'new-chat' || key === 'same-chat' || key === 'text-only' || key === 'video' || key === 'download-existing' || key === 'no-wait-rendering' || key === 'no-auto-confirm' || key === 'auto-confirm' || key === 'with-watermark' || key === 'no-auto-retry' || key === 'vocal' || key === 'watermark' || key === 'help') {
      args[key] = true
      continue
    }
    const val = argv[i + 1]
    if (val === undefined || val.startsWith('--')) {
      args[key] = true
      continue
    }
    i++
    if (key === 'ref') {
      args.refs.push(val)
    } else {
      args[key] = val
    }
  }
  return args
}

async function probeGateway(timeoutMs = 700) {
  const ctrl = new AbortController()
  const timer = setTimeout(() => ctrl.abort(), timeoutMs)
  try {
    const res = await fetch(`${API_BASE}/v1/health`, { signal: ctrl.signal })
    if (!res.ok) return null
    return await res.json()
  } catch {
    return null
  } finally {
    clearTimeout(timer)
  }
}

async function getGateway(route, timeoutMs = 120000) {
  const ctrl = new AbortController()
  const timer = setTimeout(() => ctrl.abort(), timeoutMs)
  try {
    const res = await fetch(`${API_BASE}${route}`, { signal: ctrl.signal })
    const data = await res.json()
    if (!res.ok || data.ok === false) {
      const err = new Error(data.error || `Gateway HTTP ${res.status}`)
      if (data && typeof data === 'object') err.structured = data
      throw err
    }
    return data
  } finally {
    clearTimeout(timer)
  }
}

async function postGateway(route, payload, timeoutMs = 240000) {
  const ctrl = new AbortController()
  const timer = setTimeout(() => ctrl.abort(), timeoutMs)
  try {
    const res = await fetch(`${API_BASE}${route}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
      signal: ctrl.signal,
    })
    const data = await res.json()
    if (!res.ok || data.ok === false) {
      const err = new Error(data.error || `Gateway HTTP ${res.status}`)
      if (data && typeof data === 'object') err.structured = data
      throw err
    }
    return data
  } finally {
    clearTimeout(timer)
  }
}

function inferRatioFromSize(size = '', ratio = '') {
  if (ratio) return ratio
  const m = String(size || '').match(/^(\d+)x(\d+)$/i)
  if (!m) return '1:1'
  const r = Number(m[1]) / Number(m[2])
  if (Math.abs(r - 1) < 0.08) return '1:1'
  if (Math.abs(r - 16 / 9) < 0.12) return '16:9'
  if (Math.abs(r - 9 / 16) < 0.08) return '9:16'
  if (Math.abs(r - 4 / 3) < 0.1) return '4:3'
  if (Math.abs(r - 3 / 4) < 0.1) return '3:4'
  return '1:1'
}

async function runLocalSfx({ prompt = '', preset = '', out, seed = 42, pitch = 1.0, durationScale = 1.0 }) {
  const absOut = path.resolve(DATA_DIR, out)
  const meta = synthesizeLocalSfx({ prompt, preset, out: absOut, seed, pitch, durationScale })
  return {
    ok: true,
    via: 'direct',
    provider: 'local-sfx',
    model: 'wonderbox-sfx-synth-v1',
    file: meta.file,
    absFile: meta.file,
    meta,
  }
}

async function cmdHealth(args) {
  const gateway = args['no-gateway'] ? null : await probeGateway()
  const [doubaoAll, ark] = await Promise.all([
    getAllDoubaoStatuses().catch((e) => ({
      primaryStatus: { ok: false, error: String(e?.message || e) },
      poolState: null,
      imageReady: false,
      imageRecoveryHint: String(e?.message || e),
    })),
    Promise.resolve(getArkStatus()),
  ])
  const doubao = doubaoAll.primaryStatus
  const localSfxOk = true
  const imageReady = Boolean(doubaoAll.imageReady)
  const imageRecoveryHint = doubaoAll.imageRecoveryHint || null
  return {
    ok: true,
    gatewayRunning: Boolean(gateway?.ok),
    gatewayUrl: API_BASE,
    mode: gateway?.ok ? 'gateway' : 'direct (daemon-free)',
    imageReady,
    videoReady: imageReady,
    imageRecoveryHint,
    defaults: {
      image: 'doubao-cdp',
      video: 'doubao-cdp',
      bgm: ark.configured ? 'ark' : (imageReady ? 'doubao-cdp' : 'unavailable'),
      sfx: ark.configured ? 'ark' : (localSfxOk ? 'local-sfx' : 'unavailable'),
      voice: ark.voiceTtsConfigured ? 'tts2' : (ark.configured ? 'ark' : 'unavailable'),
    },
    providers: {
      doubaoCdp: doubao,
      doubaoAccounts: doubaoAll.poolState,
      volcengineArk: ark,
      localSfx: { ok: localSfxOk },
      voicePresetCount: Object.keys(VOICE_PRESETS).length,
    },
  }
}

async function cmdVoices() {
  const list = Object.entries(VOICE_PRESETS).map(([id, v]) => ({
    id,
    name: v.name,
    speakerId: v.speakerId,
    defaultEmotion: v.defaultEmotion,
  }))
  return { ok: true, count: list.length, voices: list }
}

async function cmdImage(args) {
  const prompt = String(args.prompt || '').trim()
  if (!prompt) throw new Error('image requires --prompt "..."')
  const out = String(args.out || `.tmp/api_out/img_${Date.now()}.png`)
  const explicitTransparent = args['no-transparent'] || args['keep-background']
    ? false
    : (args.transparent === true ? true : undefined)
  const backgroundArg = args['keep-background'] ? 'keep' : (args.background !== undefined ? String(args.background) : undefined)
  const bgIntent = resolveTransparentIntent({ prompt, transparent: explicitTransparent, background: backgroundArg })
  const transparent = bgIntent.transparent
  const size = String(args.size || '')
  const ratio = inferRatioFromSize(size, String(args.ratio || ''))
  const writeXml = !args['no-xml']
  const providerReq = String(args.provider || 'auto').toLowerCase()
  const refs = args.refs || []

  let provider = providerReq
  if (provider === 'auto') {
    // 本项目生图固定走 Win32 隐藏桌面独立静默豆包工位 CDP (9226) / 本地 API 网关，绝不自动回退火山方舟云端生图
    provider = 'doubao-cdp'
  }

  if (provider === 'ark') {
    const ark = getArkStatus()
    if (!ark.imageEnabled) {
      throw new Error(`本项目生图仅走独立静默豆包工位 (隐藏桌面 · CDP ${DOUBAO_CDP_PORT}) / 本地媒体网关，未开通也无需开通火山方舟云端生图 API。请使用默认 --provider doubao-cdp。`)
    }
  }

  const callerBase = process.cwd()
  const absOut = path.isAbsolute(out) ? out : path.resolve(callerBase, out)
  const absRefs = refs.map((r) => (path.isAbsolute(r) || /^(https?:\/\/|data:)/i.test(r) ? r : path.resolve(callerBase, r)))

  const conversationId = String(args['conversation-id'] || args.conv || '').trim()
  const accountId = String(args.account || args['account-id'] || '').trim()
  const hasExplicitBg = explicitTransparent !== undefined || backgroundArg !== undefined
  const autoRetryOnRefDrop = !args['no-auto-retry']

  const gateway = args['no-gateway'] ? null : await probeGateway()
  if (gateway?.ok) {
    const resp = await postGateway('/v1/images/generations', {
      prompt,
      workspace_root: callerBase,
      output_path: absOut,
      provider,
      transparent: conversationId && !hasExplicitBg ? undefined : transparent,
      background: conversationId && !hasExplicitBg ? undefined : (backgroundArg || bgIntent.backgroundMode),
      size: size || undefined,
      ratio: conversationId && !size && !args.ratio ? undefined : ratio,
      refs: absRefs,
      urhox_srgb: writeXml,
      new_chat: conversationId ? false : (args['same-chat'] ? false : true),
      same_chat: Boolean(args['same-chat']),
      conversation_id: conversationId || undefined,
      account_id: accountId || undefined,
      auto_retry_ref_drop: autoRetryOnRefDrop,
      model: args.model || undefined,
    })
    const first = resp.data?.[0] || {}
    return {
      ok: true,
      via: 'gateway',
      provider: resp.provider,
      model: resp.model,
      accountId: resp.accountId || resp.meta?.accountId || null,
      accountLabel: resp.accountLabel || resp.meta?.accountLabel || '',
      cdpPort: resp.cdpPort || resp.meta?.cdpPort || null,
      file: formatCliFilePath(callerBase, resp.meta?.absFile || absOut),
      absFile: resp.meta?.absFile || absOut,
      width: first.width,
      height: first.height,
      mode: first.mode,
      hasAlpha: first.hasAlpha,
      backgroundMode: first.backgroundMode || bgIntent.backgroundMode,
      transparentSource: first.transparentSource || bgIntent.source,
      conversationId: resp.conversationId || resp.meta?.conversationId || null,
      conversationTitle: resp.conversationTitle || resp.meta?.conversationTitle || '',
      assistantReply: resp.assistantReply || resp.meta?.assistantReply || '',
      followUp: resp.followUp || resp.meta?.followUp || null,
      turnCount: resp.turnCount || resp.meta?.turnCount || 1,
      autoRecovered: Boolean(resp.autoRecovered || resp.meta?.autoRecovered),
      canContinue: Boolean(resp.conversationId || resp.meta?.conversationId),
      meta: resp.meta,
    }
  }

  let result
  if (provider === 'ark') {
    result = await generateArkImage({ prompt, out, size: size || '1024x1024', transparent, refs, model: args.model || '', writeXml })
  } else if (provider === 'doubao-cdp' || provider === 'doubao') {
    result = await runDoubaoImage({
      prompt,
      out: absOut,
      ratio: conversationId && !size && !args.ratio ? '' : ratio,
      transparent: conversationId && !hasExplicitBg ? undefined : transparent,
      background: conversationId && !hasExplicitBg ? undefined : (backgroundArg || bgIntent.backgroundMode),
      size,
      refs: absRefs,
      timeout: Number(args.timeout || 180000),
      newChat: conversationId ? false : (args['same-chat'] ? false : true),
      sameChat: Boolean(args['same-chat']),
      conversationId,
      accountId,
      autoRetryOnRefDrop,
      writeXml,
    })
  } else {
    throw new Error(`Unknown image provider: ${provider} (expected auto|doubao-cdp|ark)`)
  }
  return {
    ok: true,
    via: 'direct',
    provider: result.provider,
    model: result.model,
    accountId: result.accountId || null,
    accountLabel: result.accountLabel || '',
    cdpPort: result.cdpPort || null,
    file: result.file,
    absFile: result.absFile,
    width: result.width,
    height: result.height,
    mode: result.mode,
    hasAlpha: result.hasAlpha,
    backgroundMode: result.backgroundMode,
    transparentSource: result.transparentSource,
    conversationId: result.conversationId || null,
    conversationTitle: result.conversationTitle || '',
    assistantReply: result.assistantReply || '',
    followUp: result.followUp || null,
    turnCount: result.turnCount || 1,
    autoRecovered: Boolean(result.autoRecovered),
    canContinue: Boolean(result.conversationId),
    meta: result,
  }
}

async function cmdVideo(args, { forceDownloadExisting = false } = {}) {
  const downloadExisting = forceDownloadExisting || Boolean(args['download-existing'])
  const waitIfRendering = !args['no-wait-rendering']
  const prompt = String(args.prompt || '').trim()
  const conversationId = String(args['conversation-id'] || args.conv || args.id || '').trim()
  if (downloadExisting) {
    if (!conversationId) throw new Error('video --download-existing / fetch-video requires --conversation-id <id>')
  } else if (!prompt) {
    throw new Error('video requires --prompt "..." (or pass --download-existing --conversation-id <id>)')
  }
  const out = String(args.out || `.tmp/api_out/${downloadExisting ? 'vid_fetch' : 'vid'}_${Date.now()}.mp4`)
  const model = String(args.model || 'auto').trim() || 'auto'
  const ratio = String(args.ratio || '').trim()
  const rawDuration = args.duration !== undefined ? args.duration : args['duration-seconds']
  const durationSec = rawDuration !== undefined && rawDuration !== true && String(rawDuration).trim() !== ''
    ? rawDuration
    : null
  const refs = downloadExisting ? [] : (args.refs || [])
  const callerBase = process.cwd()
  const absOut = path.isAbsolute(out) ? out : path.resolve(callerBase, out)
  const absRefs = refs.map((r) => (path.isAbsolute(r) || /^(https?:\/\/|data:)/i.test(r) ? r : path.resolve(callerBase, r)))
  const accountId = String(args.account || args['account-id'] || '').trim()
  const autoConfirm = !args['no-auto-confirm']
  const preferUnwatermarked = !args['with-watermark']
  const autoRetryOnRefDrop = !args['no-auto-retry']
  const timeoutMs = Number(args.timeout || 360000)

  const gateway = args['no-gateway'] ? null : await probeGateway()
  if (gateway?.ok) {
    const route = downloadExisting ? '/v1/videos/fetch' : '/v1/videos/generations'
    const resp = await postGateway(route, {
      ...(downloadExisting ? { download_existing: true, wait_if_rendering: waitIfRendering } : { prompt }),
      workspace_root: callerBase,
      output_path: absOut,
      provider: 'doubao-cdp',
      model,
      ratio: ratio || undefined,
      duration_seconds: durationSec !== null ? Number(String(durationSec).replace(/s$/i, '')) : undefined,
      refs: absRefs,
      auto_confirm: autoConfirm,
      prefer_unwatermarked: preferUnwatermarked,
      new_chat: conversationId ? false : (args['same-chat'] ? false : true),
      same_chat: Boolean(args['same-chat']),
      conversation_id: conversationId || undefined,
      account_id: accountId || undefined,
      auto_retry_ref_drop: autoRetryOnRefDrop,
      timeout_ms: timeoutMs,
    }, timeoutMs + 45000)
    const first = resp.data?.[0] || {}
    const savedPath = resp.meta?.absFile || (resp.status === 'awaiting_confirmation' ? '' : absOut)
    return {
      ok: true,
      via: 'gateway',
      ...(resp.status ? { status: resp.status } : {}),
      ...(resp.fetchedExisting || resp.meta?.fetchedExisting ? {
        fetchedExisting: true,
        waitedForRender: Boolean(resp.waitedForRender || resp.meta?.waitedForRender),
      } : {}),
      kind: resp.kind || 'video',
      provider: resp.provider,
      model: resp.model,
      modelLabel: resp.modelLabel || resp.meta?.modelLabel || '',
      accountId: resp.accountId || resp.meta?.accountId || null,
      accountLabel: resp.accountLabel || resp.meta?.accountLabel || '',
      cdpPort: resp.cdpPort || resp.meta?.cdpPort || null,
      ...(savedPath ? {
        file: formatCliFilePath(callerBase, savedPath),
        absFile: savedPath,
      } : {}),
      width: first.width ?? resp.meta?.width,
      height: first.height ?? resp.meta?.height,
      durationSec: first.duration_seconds ?? resp.meta?.durationSec,
      bytes: first.bytes ?? resp.meta?.bytes,
      unwatermarked: first.unwatermarked ?? resp.meta?.unwatermarked,
      ratio: first.ratio ?? resp.meta?.ratio,
      coverUrl: first.cover_url ?? resp.meta?.coverUrl ?? '',
      conversationId: resp.conversationId || resp.meta?.conversationId || null,
      conversationTitle: resp.conversationTitle || resp.meta?.conversationTitle || '',
      assistantReply: resp.assistantReply || resp.meta?.assistantReply || '',
      followUp: resp.followUp || resp.meta?.followUp || null,
      turnCount: resp.turnCount || resp.meta?.turnCount || 1,
      autoConfirmed: Boolean(resp.autoConfirmed || resp.meta?.autoConfirmed),
      autoRecovered: Boolean(resp.autoRecovered || resp.meta?.autoRecovered),
      canContinue: Boolean(resp.conversationId || resp.meta?.conversationId),
      seconds: resp.seconds,
      meta: resp.meta,
    }
  }

  const result = await runDoubaoVideo({
    prompt,
    out: absOut,
    model,
    ratio,
    durationSec,
    refs: absRefs,
    autoConfirm,
    preferUnwatermarked,
    downloadExisting,
    waitIfRendering,
    timeout: timeoutMs,
    newChat: conversationId ? false : (args['same-chat'] ? false : true),
    sameChat: Boolean(args['same-chat']),
    conversationId,
    accountId,
    autoRetryOnRefDrop,
  })
  return {
    ok: true,
    via: 'direct',
    ...result,
    ...(result.absFile ? { file: formatCliFilePath(callerBase, result.absFile) } : {}),
    meta: result,
  }
}

async function cmdContinue(args) {
  const conversationId = String(args['conversation-id'] || args.conv || args.id || '').trim()
  const accountId = String(args.account || args['account-id'] || '').trim()
  const prompt = String(args.prompt || args.message || '').trim()
  if (!conversationId) throw new Error('continue requires --conversation-id <id>')
  if (!prompt) throw new Error('continue requires --prompt "..."')

  const expectVideo = Boolean(args.video)
  const expectImage = expectVideo ? false : !args['text-only']
  const callerBase = process.cwd()
  const out = args.out
    ? String(args.out)
    : (expectVideo
      ? `.tmp/api_out/cont_vid_${conversationId.slice(-6)}_${Date.now()}.mp4`
      : (expectImage ? `.tmp/api_out/cont_${conversationId.slice(-6)}_${Date.now()}.png` : ''))
  const absOut = out ? (path.isAbsolute(out) ? out : path.resolve(callerBase, out)) : ''
  const absRefs = (args.refs || []).map((r) => (path.isAbsolute(r) || /^(https?:\/\/|data:)/i.test(r) ? r : path.resolve(callerBase, r)))
  const explicitTransparent = args['no-transparent'] || args['keep-background']
    ? false
    : (args.transparent === true ? true : undefined)
  const backgroundArg = args['keep-background'] ? 'keep' : (args.background !== undefined ? String(args.background) : undefined)
  const size = String(args.size || '')
  const ratio = expectVideo
    ? String(args.ratio || '').trim()
    : (size || args.ratio ? inferRatioFromSize(size, String(args.ratio || '')) : '')
  const rawDuration = args.duration !== undefined ? args.duration : args['duration-seconds']
  const durationSec = rawDuration !== undefined && rawDuration !== true && String(rawDuration).trim() !== ''
    ? rawDuration
    : null
  const model = String(args.model || 'auto').trim() || 'auto'
  const autoConfirm = !args['no-auto-confirm']
  const preferUnwatermarked = !args['with-watermark']
  const writeXml = !args['no-xml'] && expectImage
  const timeoutMs = Number(args.timeout || (expectVideo ? 360000 : 180000))

  const gateway = args['no-gateway'] ? null : await probeGateway()
  if (gateway?.ok) {
    const resp = await postGateway('/v1/doubao/continue', {
      conversation_id: conversationId,
      account_id: accountId || undefined,
      prompt,
      expect_image: expectImage,
      expect_video: expectVideo || undefined,
      model: expectVideo ? model : undefined,
      duration_seconds: expectVideo && durationSec !== null ? Number(String(durationSec).replace(/s$/i, '')) : undefined,
      auto_confirm: expectVideo ? autoConfirm : undefined,
      prefer_unwatermarked: expectVideo ? preferUnwatermarked : undefined,
      workspace_root: callerBase,
      output_path: absOut || undefined,
      ratio: ratio || undefined,
      size: size || undefined,
      transparent: explicitTransparent,
      background: backgroundArg,
      refs: absRefs,
      urhox_srgb: writeXml,
      auto_retry_ref_drop: !args['no-auto-retry'],
      timeout_ms: timeoutMs,
    }, timeoutMs + 45000)
    const savedPath = resp.absFile || resp.meta?.absFile || ''
    return { ...resp, ...(savedPath ? { file: formatCliFilePath(callerBase, savedPath) } : {}), via: 'gateway' }
  }
  const res = await continueDoubaoConversation({
    conversationId,
    accountId,
    prompt,
    out: absOut,
    expectImage,
    expectVideo,
    model,
    ratio,
    durationSec,
    autoConfirm,
    preferUnwatermarked,
    transparent: explicitTransparent,
    background: backgroundArg,
    size,
    refs: absRefs,
    timeout: timeoutMs,
    autoRetryOnRefDrop: !args['no-auto-retry'],
    writeXml,
  })
  return { ...res, ...(res.absFile ? { file: formatCliFilePath(callerBase, res.absFile) } : {}), via: 'direct' }
}

async function cmdConversations(args) {
  const id = String(args.id || args['conversation-id'] || args.conv || '').trim()
  const accountId = String(args.account || args['account-id'] || '').trim()
  const limit = Number(args.limit || 20)
  const turns = Number(args.turns || 6)
  const accQs = accountId ? `&account_id=${encodeURIComponent(accountId)}` : ''
  const gateway = args['no-gateway'] ? null : await probeGateway()
  if (id) {
    if (gateway?.ok) return await getGateway(`/v1/doubao/conversation?id=${encodeURIComponent(id)}&turns=${turns}${accQs}`)
    return await readDoubaoConversation({ conversationId: id, accountId, lastTurns: turns })
  }
  if (gateway?.ok) return await getGateway(`/v1/doubao/conversations?limit=${limit}${accQs}`)
  return await listDoubaoConversations({ limit, accountId })
}

async function cmdAudio(kind, args) {
  const prompt = String(args.prompt || '').trim()
  const preset = String(args.preset || '').trim()
  if (!prompt && !preset) throw new Error(`${kind} requires --prompt "..." (or --preset for local-sfx)`)

  const out = String(args.out || `.tmp/api_out/${kind}_${Date.now()}.ogg`)
  const defaultLufs = kind === 'bgm' ? -16 : -14
  const lufs = args.lufs !== undefined ? Number(args.lufs) : defaultLufs
  const loopCrossfadeSec = args.loop !== undefined ? Number(args.loop) : (kind === 'bgm' ? 2.0 : 0)
  const durationSec = args.duration !== undefined ? Number(args.duration) : (kind === 'bgm' ? 60 : 0)
  const trimSec = args.trim !== undefined ? Number(args.trim) : 0
  const instrumental = !args.vocal

  const ark = getArkStatus()
  let provider = String(args.provider || 'auto').toLowerCase()
  if (provider === 'auto') {
    if (preset && !prompt) provider = 'local-sfx'
    else if (ark.configured) provider = 'ark'
    else if (kind === 'bgm') provider = 'doubao-cdp'
    else provider = 'local-sfx'
  }

  const callerBase = process.cwd()
  const absOut = path.isAbsolute(out) ? out : path.resolve(callerBase, out)
  const gateway = args['no-gateway'] ? null : await probeGateway()
  if (gateway?.ok && (provider === 'ark' || provider === 'local-sfx')) {
    const resp = await postGateway('/v1/audio/generations', {
      prompt,
      preset: preset || undefined,
      kind,
      provider,
      workspace_root: callerBase,
      output_path: absOut,
      duration_seconds: durationSec || undefined,
      instrumental,
      lufs,
      loop_crossfade: loopCrossfadeSec,
      trim_seconds: trimSec,
      seed: args.seed !== undefined ? Number(args.seed) : undefined,
      pitch: args.pitch !== undefined ? Number(args.pitch) : undefined,
      duration_scale: args['duration-scale'] !== undefined ? Number(args['duration-scale']) : undefined,
    })
    return { ok: true, via: 'gateway', provider: resp.provider, model: resp.model, file: path.relative(callerBase, resp.meta?.absFile || absOut).replace(/\\/g, '/'), absFile: resp.meta?.absFile || absOut, durationSec: resp.data?.[0]?.duration_seconds, meta: resp.meta }
  }

  if (provider === 'local-sfx' || provider === 'local') {
    return await runLocalSfx({
      prompt,
      preset,
      out,
      seed: Number(args.seed || 42),
      pitch: Number(args.pitch || 1.0),
      durationScale: Number(args['duration-scale'] || 1.0),
    })
  }
  if (provider === 'doubao-cdp' || provider === 'doubao') {
    const accountId = String(args.account || args['account-id'] || '').trim()
    const result = await runDoubaoMusic({ prompt, out, instrumental, lufs, accountId })
    return { ok: true, via: 'direct', provider: result.provider, model: result.model, file: result.file, meta: result }
  }
  if (provider === 'ark') {
    const result = await generateArkAudio({
      prompt,
      out,
      kind,
      durationSec,
      instrumental,
      model: args.model || '',
      lufs,
      loopCrossfadeSec,
      trimSec,
      watermark: Boolean(args.watermark),
      timeoutMs: Number(args.timeout || 180000),
    })
    return { ok: true, via: 'direct', provider: result.provider, model: result.model, file: result.file, durationSec: result.durationSec, bytes: result.bytes, meta: result }
  }
  throw new Error(`Unknown audio provider: ${provider} (expected auto|ark|local-sfx|doubao-cdp)`)
}

async function cmdVoice(args) {
  const text = String(args.text || args.input || args.prompt || '').trim()
  if (!text) throw new Error('voice requires --text "要朗读的台词"')
  const voice = String(args.voice || 'fan_caomei')
  const emotion = String(args.emotion || '')
  const out = String(args.out || `.tmp/api_out/vo_${voice}_${Date.now()}.ogg`)
  const lufs = args.lufs !== undefined ? Number(args.lufs) : -14

  const ark = getArkStatus()
  let provider = String(args.provider || 'auto').toLowerCase()
  if (provider === 'auto') {
    provider = ark.voiceTtsConfigured ? 'tts2' : 'ark'
  }

  const callerBase = process.cwd()
  const absOut = path.isAbsolute(out) ? out : path.resolve(callerBase, out)
  const gateway = args['no-gateway'] ? null : await probeGateway()
  if (gateway?.ok) {
    const resp = await postGateway('/v1/audio/speech', {
      text,
      voice,
      emotion: emotion || undefined,
      provider,
      workspace_root: callerBase,
      output_path: absOut,
      lufs,
      speed: args.speed !== undefined ? Number(args.speed) : undefined,
      pitch: args.pitch !== undefined ? Number(args.pitch) : undefined,
    })
    return { ok: true, via: 'gateway', provider: resp.provider, model: resp.model, file: path.relative(callerBase, resp.meta?.absFile || absOut).replace(/\\/g, '/'), absFile: resp.meta?.absFile || absOut, speakerId: resp.data?.[0]?.speaker_id, durationSec: resp.data?.[0]?.duration_seconds, meta: resp.meta }
  }

  let result
  if (provider === 'tts3' || provider === 'tts2') {
    result = await generateOpenSpeechTTS({
      text,
      out,
      voice,
      version: provider,
      emotion,
      speed: Number(args.speed || 1.0),
      pitch: Number(args.pitch || 0),
      lufs,
      timeoutMs: Number(args.timeout || 60000),
    })
  } else if (provider === 'ark') {
    result = await generateArkSpeech({
      text,
      out,
      voice,
      emotion,
      speechRate: Number(args['speech-rate'] || 0),
      pitchRate: Number(args['pitch-rate'] || args.pitch || 0),
      lufs,
      watermark: Boolean(args.watermark),
      model: args.model || '',
      timeoutMs: Number(args.timeout || 120000),
    })
  } else {
    throw new Error(`Unknown voice provider: ${provider} (expected auto|tts3|tts2|ark)`)
  }
  return { ok: true, via: 'direct', provider: result.provider, model: result.model, file: result.file, voicePreset: result.voicePreset, speakerId: result.speakerId, durationSec: result.durationSec, bytes: result.bytes, meta: result }
}

async function cmdAccounts(args) {
  const sub = String(args._[1] || 'list').toLowerCase()
  if (sub === 'list' || sub === 'status') return (await getAllDoubaoStatuses()).poolState
  if (sub === 'add') return addDoubaoAccount({ label: args.label || '', cdpPort: args.port !== undefined ? Number(args.port) : undefined })
  if (sub === 'delete' || sub === 'remove') return deleteDoubaoAccount(args.id)
  if (sub === 'strategy') return setAccountPoolStrategy(args.value || args.strategy || args._[2])
  if (sub === 'reset') return resetAccountCooldown({ id: args.id || '', all: Boolean(args.all || !args.id) })
  throw new Error(`Unknown accounts subcommand: ${sub} (expected list|add|delete|strategy|reset)`)
}

async function cmdKeys(args) {
  const sub = String(args._[1] || 'list').toLowerCase()
  if (sub === 'list' || sub === 'status') return getArkPoolPublicState()
  if (sub === 'add') return addArkKeys([{ label: args.label || '', apiKey: args.key || '' }])
  if (sub === 'delete' || sub === 'remove') return deleteArkKey(args.id)
  if (sub === 'strategy') return setArkStrategy(args.value || args.strategy || args._[2])
  if (sub === 'reset') return resetArkKeyCooldown({ id: args.id || '', all: Boolean(args.all || !args.id) })
  if (sub === 'test') return await testArkKeys({ id: args.id || '', all: Boolean(args.all || !args.id) })
  throw new Error(`Unknown keys subcommand: ${sub} (expected list|add|delete|strategy|reset|test)`)
}

function printHelp() {
  console.log(JSON.stringify({
    usage: 'node tools/media_cli.mjs <health|voices|image|video|continue|conversations|bgm|sfx|voice> [options]',
    examples: {
      health: 'node tools/media_cli.mjs health',
      voices: 'node tools/media_cli.mjs voices',
      image:  'node tools/media_cli.mjs image --prompt "..." --out assets/image/toys/toy_x.png --transparent --size 256x320 --ratio 3:4',
      video:  'node tools/media_cli.mjs video --prompt "秋叶缓缓飘落平静水面，电影质感" --model seedance-2.0-mini --ratio 16:9 --duration 5 --out assets/video/leaf.mp4',
      fetchVideo: 'node tools/media_cli.mjs video --download-existing --conversation-id <id> --out assets/video/leaf.mp4',
      bgm:    'node tools/media_cli.mjs bgm --prompt "..." --out assets/audio/bgm_twilight_waltz.ogg --duration 65 --loop 2.5 --lufs -16',
      sfx:    'node tools/media_cli.mjs sfx --prompt "..." --out assets/audio/sfx_box_shake.ogg --duration 2 --lufs -14',
      sfxLocal: 'node tools/media_cli.mjs sfx --preset ui_click --out assets/audio/sfx_ui_click.ogg --provider local-sfx',
      voice:  'node tools/media_cli.mjs voice --text "主播开播啦！" --voice fan_caomei --out assets/audio/vo_caomei_welcome.ogg',
    },
  }, null, 2))
}

async function main() {
  const args = parseArgs(process.argv.slice(2))
  const cmd = String(args._[0] || '').toLowerCase()
  if (!cmd || args.help) {
    printHelp()
    return
  }
  let res
  if (cmd === 'health') res = await cmdHealth(args)
  else if (cmd === 'voices') res = await cmdVoices()
  else if (cmd === 'accounts') res = await cmdAccounts(args)
  else if (cmd === 'keys') res = await cmdKeys(args)
  else if (cmd === 'image') res = await cmdImage(args)
  else if (cmd === 'video') res = await cmdVideo(args)
  else if (cmd === 'fetch-video') res = await cmdVideo(args, { forceDownloadExisting: true })
  else if (cmd === 'continue') res = await cmdContinue(args)
  else if (cmd === 'conversations' || cmd === 'history') res = await cmdConversations(args)
  else if (cmd === 'bgm' || cmd === 'music') res = await cmdAudio('bgm', args)
  else if (cmd === 'sfx') res = await cmdAudio('sfx', args)
  else if (cmd === 'voice' || cmd === 'speech' || cmd === 'tts') res = await cmdVoice(args)
  else throw new Error(`Unknown command: ${cmd}. Expected health|voices|accounts|keys|image|video|continue|conversations|bgm|sfx|voice`)

  console.log(JSON.stringify(res, null, 2))
}

main().catch((err) => {
  console.error(JSON.stringify(err?.structured || { ok: false, error: String(err?.message || err) }, null, 2))
  process.exit(1)
})
