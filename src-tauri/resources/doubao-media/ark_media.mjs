#!/usr/bin/env node
/**
 * WonderBox Atelier — 火山方舟 + 豆包语音官方 REST API 客户端
 *
 * 支持 4 条官方通道：
 *   1. 火山方舟 Doubao-Seed-Audio-1.5 (`doubao-seed-audio-1-5-261128`):
 *      - 文生纯音乐 BGM / 拟真 Foley 音效 / 环境音
 *      - 角色游戏语音（绑定 `speaker://<SPEAKER_ID>` 精品音色 + 表演指令，无背景底噪）
 *   2. 豆包语音合成 3.0 (`doubao-seed-tts-3.0`):
 *      - POST https://voice.cn-beijing.volces.com/api/v3/text-to-speech/{voice_id}/streaming
 *      - 优先消耗豆包语音控制台 2 万字免费/已购额度，支持 instructions 情感控制
 *   3. 豆包语音合成 2.0 (`seed-tts-2.0`):
 *      - POST https://openspeech.bytedance.com/api/v3/tts/unidirectional
 *      - 优先消耗豆包语音控制台 2 万字 + 99 标准音色额度
 *   4. 火山方舟 Doubao-Seedream-5.5 (`doubao-seedream-5-5-261028`):
 *      - POST https://ark.cn-beijing.volces.com/api/v3/images/generations（可选云端生图热切）
 */
import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { getDataDir, getEnv, maskSecret, postprocessAudioCrossPlatform } from './env_loader.mjs'
import { executeWithArkKeyPool, getArkPoolPublicState } from './ark_key_pool.mjs'
import { finalizeImageForUrhoX } from './doubao_media.mjs'
import { resolveVoicePreset } from './voice_presets.mjs'

export const DEFAULT_ARK_BASE_URL = 'https://ark.cn-beijing.volces.com/api/v3'
export const DEFAULT_ARK_AUDIO_MODEL = 'doubao-seed-audio-1-5-261128'
export const DEFAULT_ARK_IMAGE_MODEL = 'doubao-seedream-5-5-261028'

function getArkConfig() {
  const apiKey = getEnv('ARK_API_KEY', '')
  const baseUrl = getEnv('ARK_BASE_URL', DEFAULT_ARK_BASE_URL).replace(/\/+$/, '')
  const audioModel = getEnv('ARK_AUDIO_MODEL', DEFAULT_ARK_AUDIO_MODEL)
  const imageModel = getEnv('ARK_IMAGE_MODEL', DEFAULT_ARK_IMAGE_MODEL)
  const imageEnabled = getEnv('ARK_IMAGE_ENABLED', '') === '1'
  const voiceApiKey = getEnv('DOUBAO_VOICE_API_KEY', '') || getEnv('OPENSPEECH_API_KEY', '')
  const voiceAppId = getEnv('OPENSPEECH_APP_ID', '')
  const voiceAccessKey = getEnv('OPENSPEECH_ACCESS_KEY', '')
  return { apiKey, baseUrl, audioModel, imageModel, imageEnabled, voiceApiKey, voiceAppId, voiceAccessKey }
}

export function getArkStatus() {
  const cfg = getArkConfig()
  const pool = getArkPoolPublicState()
  const primaryMasked = pool.keys.find((k) => k.enabled)?.maskedKey || maskSecret(cfg.apiKey)
  return {
    configured: Boolean(pool.summary.enabled > 0 || cfg.apiKey),
    maskedKey: primaryMasked,
    baseUrl: cfg.baseUrl,
    audioModel: cfg.audioModel,
    imageEnabled: cfg.imageEnabled,
    imageModel: cfg.imageEnabled ? cfg.imageModel : null,
    scope: cfg.imageEnabled ? 'audio+speech+image' : 'audio+speech only (image generation uses isolated silent doubao-cdp port 9226)',
    voiceTtsConfigured: Boolean(cfg.voiceApiKey || (cfg.voiceAppId && cfg.voiceAccessKey)),
    maskedVoiceKey: maskSecret(cfg.voiceApiKey || cfg.voiceAccessKey),
    keyPool: {
      strategy: pool.strategy,
      ...pool.summary,
    },
  }
}

/** 经多密钥池按模型智能调度发送火山方舟 JSON POST 请求（遇额度耗尽/限流/失效自动秒切下一把可用 Key） */
async function postArkJsonWithPool(
  url,
  payload,
  { timeoutMs = 180000, apiLabel = '火山方舟 API', modelKey = '', modelId = '', extractUsage = null } = {}
) {
  return await executeWithArkKeyPool(async (apiKey) => {
    const controller = new AbortController()
    const timer = setTimeout(() => controller.abort(), timeoutMs)
    try {
      const resp = await fetch(url, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${apiKey}` },
        body: JSON.stringify(payload),
        signal: controller.signal,
      })
      const raw = await resp.text()
      let data
      try { data = JSON.parse(raw) } catch { data = { raw } }
      if (!resp.ok || data?.error) {
        const errCode = String(data?.error?.code || `HTTP_${resp.status}`)
        const errMsg = String(data?.error?.message || raw.slice(0, 300))
        const err = new Error(`${apiLabel} 失败 [${errCode}]: ${errMsg}`)
        err.httpStatus = resp.status
        err.errorCode = errCode
        throw err
      }
      return data
    } catch (e) {
      if (e?.name === 'AbortError') {
        const err = new Error(`${apiLabel} 请求超时 (${Math.round(timeoutMs / 1000)}s)`)
        err.httpStatus = 0
        err.errorCode = 'TIMEOUT'
        throw err
      }
      throw e
    } finally {
      clearTimeout(timer)
    }
  }, { modelKey, modelId: modelId || payload?.model || '', extractUsage })
}

/** 跨平台音频后处理（优先 ffmpeg；无 ffmpeg 时在 macOS 自动降级到 afconvert 或直出原文件）。 */
function postprocessAudioForUrhoX(srcAudio, dstAudio, { lufs = -14, loopCrossfadeSec = 0, trimSec = 0, trimSilence = false } = {}) {
  return postprocessAudioCrossPlatform(srcAudio, dstAudio, {
    lufs,
    loopCrossfadeSec,
    trimSec,
    trimSilence,
  })
}

function buildAudioPrompt(prompt, { kind = 'auto', durationSec = 0, instrumental = true } = {}) {
  const clean = String(prompt || '').trim()
  const hasTimestamp = /\[\s*\d+(?:\.\d+)?s\s*:\s*\d+(?:\.\d+)?s\s*\]/i.test(clean)
  const prefix = durationSec > 0 && !hasTimestamp ? `[0.0s:${Number(durationSec).toFixed(1)}s]` : ''

  if (kind === 'music') {
    const noVocalHint = instrumental && !/无人声|纯音乐|纯器乐|无旁白|instrumental/i.test(clean)
      ? '纯器乐背景音乐，全程无人声、无旁白、无对话。'
      : ''
    return `${prefix}${noVocalHint}${clean}`
  }
  if (kind === 'sfx') {
    const sfxHint = !/无音乐|无背景乐|无人声|纯音效/i.test(clean)
      ? '纯净干声游戏音效，无背景音乐、无人声、无杂音底噪，起音干脆利落：'
      : ''
    return `${prefix}${sfxHint}${clean}`
  }
  return `${prefix}${clean}`
}

/** 1. 调用火山方舟官方 Doubao-Seed-Audio-1.5 文生音频 API（BGM / 拟真 SFX / 环境音） */
export async function generateArkAudio({
  prompt,
  out,
  kind = 'auto',
  durationSec = 0,
  instrumental = true,
  model = '',
  sampleRate = 44100,
  loudnessRate = 0,
  pitchRate = 0,
  speechRate = 0,
  watermark = false,
  lufs = null,
  loopCrossfadeSec = 0,
  trimSec = 0,
  timeoutMs = 180000,
}) {
  const t0 = Date.now()
  const cfg = getArkConfig()

  const resolvedModel = model || cfg.audioModel
  const resolvedLufs = lufs !== null && lufs !== undefined ? Number(lufs) : (kind === 'sfx' ? -10 : -14)
  const finalPrompt = buildAudioPrompt(prompt, { kind, durationSec, instrumental })

  const payload = {
    model: resolvedModel,
    content: [{ type: 'text', text: finalPrompt }],
    output_format: 'wav',
    audio_config: {
      sample_rate: Number(sampleRate) || 44100,
      speech_rate: Number(speechRate) || 0,
      loudness_rate: Number(loudnessRate) || 0,
      pitch_rate: Number(pitchRate) || 0,
    },
    watermark: Boolean(watermark),
  }

  const { result: data, keyMeta, failoverHistory } = await postArkJsonWithPool(
    `${cfg.baseUrl}/contents/generations`,
    payload,
    {
      timeoutMs,
      apiLabel: '火山方舟音频 API',
      modelKey: 'audio',
      modelId: resolvedModel,
      extractUsage: (d) => {
        const ms = Number(d?.usage?.duration_ms || 0)
        return ms > 0 ? ms / 1000 : (Number(durationSec) > 0 ? Number(durationSec) : 0)
      },
    }
  )

  const audioUrl = data?.content?.audios?.[0]?.url
  if (!audioUrl) throw new Error('火山方舟响应缺少 content.audios[0].url')

  const dlResp = await fetch(audioUrl)
  if (!dlResp.ok) throw new Error(`下载方舟生成音频失败 HTTP ${dlResp.status}`)
  const wavBuf = Buffer.from(await dlResp.arrayBuffer())

  const dataDir = getDataDir()
  const tmpDir = path.join(dataDir, 'ark_raw')
  fs.mkdirSync(tmpDir, { recursive: true })
  const tmpWav = path.join(tmpDir, `ark_audio_${Date.now()}.wav`)
  fs.writeFileSync(tmpWav, wavBuf)

  const absOut = path.resolve(dataDir, out)
  const meta = postprocessAudioForUrhoX(tmpWav, absOut, {
    lufs: resolvedLufs,
    loopCrossfadeSec: Number(loopCrossfadeSec) || 0,
    trimSec: Number(trimSec) || 0,
  })
  const finalFile = meta.file || absOut
  fs.rmSync(tmpWav, { force: true })

  const usageMs = Number(data?.usage?.duration_ms || 0)
  return {
    ok: true,
    provider: 'ark',
    model: data?.model || resolvedModel,
    requestId: data?.id || '',
    usedKeyLabel: keyMeta.label,
    usedKeyMasked: keyMeta.maskedKey,
    failoverCount: failoverHistory.length,
    failoverHistory: failoverHistory.length ? failoverHistory : undefined,
    kind,
    file: finalFile,
    absFile: finalFile,
    durationSec: meta.durationSec,
    rawDurationSec: meta.rawDurationSec,
    usageDurationMs: usageMs,
    estimatedCostCny: usageMs > 0 ? Number(((usageMs / 60000) * 1.0).toFixed(4)) : 0,
    sampleRate: meta.sampleRate,
    channels: meta.channels,
    bytes: meta.bytes,
    lufsTarget: resolvedLufs,
    ...(meta.warning ? { warning: meta.warning } : {}),
    seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
  }
}

/** 2. 调用火山方舟官方 Doubao-Seed-Audio-1.5 生成带精品音色(speaker://)与情感演绎的游戏角色语音 */
export async function generateArkSpeech({
  text,
  out,
  voice = 'atelier_host',
  emotion = '',
  speechRate = 0,
  pitchRate = 0,
  loudnessRate = 0,
  lufs = -12,
  watermark = false,
  model = '',
  timeoutMs = 120000,
}) {
  const t0 = Date.now()
  const cfg = getArkConfig()

  const preset = resolveVoicePreset(voice)
  const resolvedModel = model || cfg.audioModel
  const mood = emotion || preset.defaultEmotion
  const cleanLine = String(text || '').trim().replace(/^["“]|["”]$/g, '')
  const promptText = `录音棚纯净干声游戏角色配音，全程无任何背景音乐、无环境底噪、无多余音效。角色必须严格绑定 @音频1 的音色。角色（@音频1，${preset.persona}，情绪：${mood}）清晰自然地说道：“${cleanLine}”`

  const payload = {
    model: resolvedModel,
    content: [
      { type: 'text', text: promptText },
      {
        type: 'audio_url',
        audio_url: { url: `speaker://${preset.speakerId}` },
        role: 'reference_audio',
      },
    ],
    output_format: 'wav',
    audio_config: {
      sample_rate: 44100,
      speech_rate: Number(speechRate) || 0,
      loudness_rate: Number(loudnessRate) || 0,
      pitch_rate: Number(pitchRate) || 0,
    },
    watermark: Boolean(watermark),
  }

  const { result: data, keyMeta, failoverHistory } = await postArkJsonWithPool(
    `${cfg.baseUrl}/contents/generations`,
    payload,
    {
      timeoutMs,
      apiLabel: '火山方舟角色配音 API',
      modelKey: 'audio',
      modelId: resolvedModel,
      extractUsage: (d) => {
        const ms = Number(d?.usage?.duration_ms || 0)
        return ms > 0 ? ms / 1000 : 0
      },
    }
  )

  const audioUrl = data?.content?.audios?.[0]?.url
  if (!audioUrl) throw new Error('火山方舟角色配音响应缺少 content.audios[0].url')

  const dlResp = await fetch(audioUrl)
  if (!dlResp.ok) throw new Error(`下载角色配音音频失败 HTTP ${dlResp.status}`)
  const wavBuf = Buffer.from(await dlResp.arrayBuffer())

  const dataDir = getDataDir()
  const tmpDir = path.join(dataDir, 'ark_raw')
  fs.mkdirSync(tmpDir, { recursive: true })
  const tmpWav = path.join(tmpDir, `ark_voice_${Date.now()}.wav`)
  fs.writeFileSync(tmpWav, wavBuf)

  const absOut = path.resolve(dataDir, out)
  const meta = postprocessAudioForUrhoX(tmpWav, absOut, { lufs: Number(lufs), trimSilence: true })
  const finalFile = meta.file || absOut
  fs.rmSync(tmpWav, { force: true })

  const usageMs = Number(data?.usage?.duration_ms || 0)
  return {
    ok: true,
    provider: 'ark',
    model: data?.model || resolvedModel,
    requestId: data?.id || '',
    usedKeyLabel: keyMeta.label,
    usedKeyMasked: keyMeta.maskedKey,
    failoverCount: failoverHistory.length,
    failoverHistory: failoverHistory.length ? failoverHistory : undefined,
    voicePreset: preset.presetId,
    voiceName: preset.name,
    speakerId: preset.speakerId,
    text: cleanLine,
    file: finalFile,
    absFile: finalFile,
    durationSec: meta.durationSec,
    usageDurationMs: usageMs,
    estimatedCostCny: usageMs > 0 ? Number(((usageMs / 60000) * 1.0).toFixed(4)) : 0,
    sampleRate: meta.sampleRate,
    channels: meta.channels,
    bytes: meta.bytes,
    lufsTarget: Number(lufs),
    ...(meta.warning ? { warning: meta.warning } : {}),
    seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
  }
}

/** 3. 调用豆包语音控制台官方 TTS 3.0 (`doubao-seed-tts-3.0`) 或 TTS 2.0 (`seed-tts-2.0`)，优先消耗 4 万字免费/已购额度 */
export async function generateOpenSpeechTTS({
  text,
  out,
  voice = 'atelier_host',
  version = 'tts2', // 'tts3' | 'tts2'
  emotion = '',
  speed = 1.0,
  pitch = 0,
  lufs = -12,
  timeoutMs = 60000,
}) {
  const t0 = Date.now()
  const cfg = getArkConfig()
  if (!cfg.voiceApiKey && !(cfg.voiceAppId && cfg.voiceAccessKey)) {
    throw new Error('未配置豆包语音控制台凭据 (DOUBAO_VOICE_API_KEY 或 OPENSPEECH_APP_ID + OPENSPEECH_ACCESS_KEY)')
  }

  const preset = resolveVoicePreset(voice)
  const cleanLine = String(text || '').trim()
  const reqId = crypto.randomUUID()
  const dataDir = getDataDir()
  const tmpDir = path.join(dataDir, 'ark_raw')
  fs.mkdirSync(tmpDir, { recursive: true })
  const tmpMp3 = path.join(tmpDir, `openspeech_${Date.now()}.mp3`)

  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), timeoutMs)
  let rawBytes = 0
  let usedModel = ''
  try {
    if (version === 'tts3') {
      if (!cfg.voiceApiKey) throw new Error('语音合成 3.0 需要 DOUBAO_VOICE_API_KEY (X-Api-Key)')
      usedModel = 'doubao-seed-tts-3.0'
      const voiceId = encodeURIComponent(preset.v3VoiceId)
      const resp = await fetch(`https://voice.cn-beijing.volces.com/api/v3/text-to-speech/${voiceId}/streaming`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Api-Key': cfg.voiceApiKey,
          'X-Request-Id': reqId,
        },
        body: JSON.stringify({
          text: cleanLine,
          model_id: 'doubao-seed-tts-3.0',
          language_code: 'zh-CN',
          output_format: { format: 'mp3', sample_rate: 44100, bit_rate: 160000 },
          voice_settings: {
            speed: Number(speed) || 1.0,
            volume: 1.0,
            pitch: Number(pitch) || 0,
            instructions: emotion ? [emotion] : [preset.defaultEmotion],
          },
          enable_subtitle: false,
        }),
        signal: controller.signal,
      })
      const bodyText = await resp.text()
      if (!resp.ok) throw new Error(`豆包 TTS 3.0 失败 HTTP ${resp.status}: ${bodyText.slice(0, 300)}`)
      const chunks = []
      for (const line of bodyText.split(/\r?\n/)) {
        const s = line.trim()
        if (!s) continue
        const ev = JSON.parse(s)
        if (ev.event === 'error') throw new Error(`豆包 TTS 3.0 错误: ${ev.error?.message || s}`)
        if (ev.event === 'audio' && ev.audio) chunks.push(Buffer.from(ev.audio, 'base64'))
      }
      const audioBuf = Buffer.concat(chunks)
      if (!audioBuf.length) throw new Error('豆包 TTS 3.0 未返回音频数据')
      rawBytes = audioBuf.length
      fs.writeFileSync(tmpMp3, audioBuf)
    } else {
      usedModel = 'seed-tts-2.0'
      const headers = {
        'Content-Type': 'application/json',
        'X-Api-Resource-Id': 'seed-tts-2.0',
        'X-Api-Request-Id': reqId,
        'X-Control-Require-Usage-Tokens-Return': '*',
      }
      if (cfg.voiceApiKey) {
        headers['X-Api-Key'] = cfg.voiceApiKey
      } else {
        headers['X-Api-App-Id'] = cfg.voiceAppId
        headers['X-Api-Access-Key'] = cfg.voiceAccessKey
      }
      const speechRatePct = Math.max(-50, Math.min(100, Math.round(((Number(speed) || 1.0) - 1.0) * 100)))
      const resp = await fetch('https://openspeech.bytedance.com/api/v3/tts/unidirectional', {
        method: 'POST',
        headers,
        body: JSON.stringify({
          user: { uid: 'wonderbox-atelier' },
          req_params: {
            text: cleanLine,
            speaker: preset.speakerId,
            audio_params: {
              format: 'mp3',
              sample_rate: 44100,
              speech_rate: speechRatePct,
            },
          },
        }),
        signal: controller.signal,
      })
      const bodyText = await resp.text()
      if (!resp.ok) throw new Error(`豆包 TTS 2.0 失败 HTTP ${resp.status}: ${bodyText.slice(0, 300)}`)
      const chunks = []
      for (const line of bodyText.split(/\r?\n/)) {
        const s = line.trim()
        if (!s) continue
        const ev = JSON.parse(s)
        if (ev.code && ev.code !== 0 && ev.code !== 20000000) {
          throw new Error(`豆包 TTS 2.0 错误 [${ev.code}]: ${ev.message || s}`)
        }
        if (ev.data) chunks.push(Buffer.from(ev.data, 'base64'))
      }
      const audioBuf = Buffer.concat(chunks)
      if (!audioBuf.length) throw new Error('豆包 TTS 2.0 未返回音频数据')
      rawBytes = audioBuf.length
      fs.writeFileSync(tmpMp3, audioBuf)
    }
  } finally {
    clearTimeout(timer)
  }

  const absOut = path.resolve(dataDir, out)
  const meta = postprocessAudioForUrhoX(tmpMp3, absOut, { lufs: Number(lufs), trimSilence: true })
  const finalFile = meta.file || absOut
  fs.rmSync(tmpMp3, { force: true })

  return {
    ok: true,
    provider: version,
    model: usedModel,
    requestId: reqId,
    voicePreset: preset.presetId,
    voiceName: preset.name,
    speakerId: version === 'tts3' ? preset.v3VoiceId : preset.speakerId,
    text: cleanLine,
    file: finalFile,
    absFile: finalFile,
    durationSec: meta.durationSec,
    sampleRate: meta.sampleRate,
    channels: meta.channels,
    bytes: meta.bytes,
    rawBytes,
    lufsTarget: Number(lufs),
    ...(meta.warning ? { warning: meta.warning } : {}),
    seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
  }
}

/** 4. 调用火山方舟官方 Doubao-Seedream-5.5 文生图/图生图 API（可选云端热切） */
export async function generateArkImage({
  prompt,
  out,
  size = '1024x1024',
  transparent = false,
  refs = [],
  model = '',
  writeXml = true,
  timeoutMs = 120000,
}) {
  const t0 = Date.now()
  const cfg = getArkConfig()
  if (!cfg.imageEnabled) {
    throw new Error('火山方舟云端生图未启用（默认使用独立静默豆包工位免费生图，如需启用云端生图请在「方舟密钥池」页面开启开关）。')
  }

  const dataDir = getDataDir()
  const resolvedModel = model || cfg.imageModel
  const payload = {
    model: resolvedModel,
    prompt,
    size: size || '1024x1024',
    output_format: 'png',
    response_format: 'url',
    watermark: false,
  }
  if (transparent) payload.background = 'transparent'
  if (refs && refs.length) {
    payload.image = refs.map((p) => {
      if (/^https?:\/\//i.test(p) || p.startsWith('data:')) return p
      const abs = path.resolve(dataDir, p)
      const ext = path.extname(abs).toLowerCase().replace('.', '') || 'png'
      const b64 = fs.readFileSync(abs).toString('base64')
      return `data:image/${ext === 'jpg' ? 'jpeg' : ext};base64,${b64}`
    })
  }

  const { result: data, keyMeta, failoverHistory } = await postArkJsonWithPool(
    `${cfg.baseUrl}/images/generations`,
    payload,
    {
      timeoutMs,
      apiLabel: '火山方舟生图 API',
      modelKey: 'image',
      modelId: resolvedModel,
      extractUsage: (d) => (Array.isArray(d?.data) ? Math.max(1, d.data.length) : 1),
    }
  )

  const item = data?.data?.[0]
  if (!item?.url && !item?.b64_json) throw new Error('火山方舟生图响应缺少图片数据')

  const tmpDir = path.join(dataDir, 'ark_raw')
  fs.mkdirSync(tmpDir, { recursive: true })
  const tmpPng = path.join(tmpDir, `ark_img_${Date.now()}.png`)
  if (item.b64_json) {
    fs.writeFileSync(tmpPng, Buffer.from(item.b64_json, 'base64'))
  } else {
    const dl = await fetch(item.url)
    if (!dl.ok) throw new Error(`下载方舟生成图片失败 HTTP ${dl.status}`)
    fs.writeFileSync(tmpPng, Buffer.from(await dl.arrayBuffer()))
  }

  const absOut = path.resolve(dataDir, out)
  const fin = finalizeImageForUrhoX(tmpPng, absOut, /^\d+x\d+$/i.test(size) ? size : '', writeXml)
  fs.rmSync(tmpPng, { force: true })

  return {
    ok: true,
    provider: 'ark',
    model: data?.model || resolvedModel,
    usedKeyLabel: keyMeta.label,
    usedKeyMasked: keyMeta.maskedKey,
    failoverCount: failoverHistory.length,
    file: fin.file,
    absFile: fin.file,
    width: fin.width,
    height: fin.height,
    mode: fin.mode,
    seconds: Number(((Date.now() - t0) / 1000).toFixed(1)),
  }
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
if (isMain) {
  const cmd = process.argv[2] || 'status'
  const opts = { prompt: '', text: '', out: '', kind: 'auto', voice: 'atelier_host', emotion: '', duration: 0, lufs: null, loopCrossfade: 0, trim: 0, size: '1024x1024', transparent: false, vocals: false, model: '', provider: 'ark' }
  for (let i = 3; i < process.argv.length; i++) {
    const a = process.argv[i]
    switch (a) {
      case '--prompt': opts.prompt = process.argv[++i]; break
      case '--text': opts.text = process.argv[++i]; break
      case '--out': opts.out = process.argv[++i]; break
      case '--kind': opts.kind = process.argv[++i]; break
      case '--voice': opts.voice = process.argv[++i]; break
      case '--emotion': opts.emotion = process.argv[++i]; break
      case '--duration': opts.duration = Number(process.argv[++i]); break
      case '--lufs': opts.lufs = Number(process.argv[++i]); break
      case '--loop-crossfade': opts.loopCrossfade = Number(process.argv[++i]); break
      case '--trim': opts.trim = Number(process.argv[++i]); break
      case '--size': opts.size = process.argv[++i]; break
      case '--transparent': opts.transparent = true; break
      case '--vocals': opts.vocals = true; break
      case '--model': opts.model = process.argv[++i]; break
      case '--provider': opts.provider = process.argv[++i]; break
      default: break
    }
  }
  try {
    if (cmd === 'status') {
      console.log(JSON.stringify(getArkStatus(), null, 2))
    } else if (cmd === 'audio') {
      const r = await generateArkAudio({
        prompt: opts.prompt,
        out: opts.out,
        kind: opts.kind,
        durationSec: opts.duration,
        instrumental: !opts.vocals,
        lufs: opts.lufs,
        loopCrossfadeSec: opts.loopCrossfade,
        trimSec: opts.trim,
        model: opts.model,
      })
      console.log(JSON.stringify(r, null, 2))
    } else if (cmd === 'speech') {
      const line = opts.text || opts.prompt
      const r = opts.provider === 'tts2' || opts.provider === 'tts3'
        ? await generateOpenSpeechTTS({ text: line, out: opts.out, voice: opts.voice, version: opts.provider, emotion: opts.emotion, lufs: opts.lufs ?? -12 })
        : await generateArkSpeech({ text: line, out: opts.out, voice: opts.voice, emotion: opts.emotion, lufs: opts.lufs ?? -12, model: opts.model })
      console.log(JSON.stringify(r, null, 2))
    } else if (cmd === 'image') {
      const r = await generateArkImage({ prompt: opts.prompt, out: opts.out, size: opts.size, transparent: opts.transparent, model: opts.model })
      console.log(JSON.stringify(r, null, 2))
    } else {
      console.error('用法: node tools/ark_media.mjs <status|audio|speech|image> ...')
      process.exit(2)
    }
  } catch (e) {
    console.log(JSON.stringify({ ok: false, error: String(e?.message || e) }, null, 2))
    process.exit(1)
  }
}
