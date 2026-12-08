#!/usr/bin/env node
/**
 * Doubao Silent Media Gateway — Standard Stdio MCP Server (Zero External Dependencies)
 *
 * Installed at: F:\DoubaoMediaGateway\tools\mcp_server.mjs
 * Works with: Antigravity (Desktop/IDE & agy CLI), Codex (Desktop & CLI), Claude Code, VS Code, Cursor, etc.
 *
 * Architecture:
 *   - Image generation: Isolated Win32 Hidden-Desktop Doubao Seedream 5.5 (CDP 9226, zero popup, native RGBA transparency)
 *   - BGM / Foley SFX / Character Voice: Volcengine Ark Doubao-Seed-Audio-1.5 via Multi-Key Smart Scheduler Pool (auto-failover)
 *   - Ultra-short UI SFX: Zero-latency local physical-modeling synthesizer (sfx_synth.py)
 *   - Prefers local serialized gateway http://127.0.0.1:8787; seamlessly falls back to in-process execution if gateway is stopped.
 */
import fs from 'node:fs'
import path from 'node:path'
import readline from 'node:readline'
import { fileURLToPath } from 'node:url'

// 保护 stdio JSON-RPC 通道：所有普通日志统一重定向到 stderr，绝不污染 stdout
const rawStdoutWrite = process.stdout.write.bind(process.stdout)
const logErr = (...args) => {
  try {
    process.stderr.write(`[doubao-media-mcp] ${args.map((x) => (typeof x === 'string' ? x : JSON.stringify(x))).join(' ')}\n`)
  } catch {}
}
console.log = logErr
console.info = logErr
console.warn = logErr

import { getDataDir, getEnv } from './env_loader.mjs'
import {
  getAllDoubaoStatuses,
  refreshDoubaoAccountPool,
  runDoubaoImage,
  runDoubaoVideo,
  continueDoubaoConversation,
  listDoubaoConversations,
  readDoubaoConversation,
  resolveTransparentIntent,
} from './doubao_media.mjs'
import {
  setAccountPoolStrategy,
  resetAccountCooldown,
} from './doubao_account_pool.mjs'
import { getArkStatus, generateArkAudio, generateArkSpeech, generateOpenSpeechTTS } from './ark_media.mjs'
import { getArkPoolPublicState, setArkStrategy, resetArkKeyCooldown, testArkKeys, refreshArkKeysQuota } from './ark_key_pool.mjs'
import { VOICE_PRESETS } from './voice_presets.mjs'
import { listSfxPresets, synthesizeLocalSfx } from './sfx_synth.mjs'
import { runServiceAction } from './service_manager.mjs'

const DATA_DIR = getDataDir()
const API_PORT = Number(getEnv('MEDIA_API_PORT', '27613'))
const API_BASE = `http://127.0.0.1:${API_PORT}`
const DOUBAO_CDP_PORT = Number(getEnv('DOUBAO_CDP_PORT', '9226'))

const SERVER_INFO = {
  name: 'doubao-media-gateway',
  version: '2.4.0',
}

const SERVER_INSTRUCTIONS = [
  'Wishbox Doubao Media Gateway MCP Server (multi-account isolated silent workers + Volcengine Ark + zero-dependency SFX synth).',
  '- Image generation (`doubao_generate_image`) supports multiple isolated Doubao accounts scheduled via round-robin (default) / least-used / random, zero popup, native transparent RGBA PNG and watermark-free originals.',
  '- Video generation (`doubao_generate_video`) activates Doubao\'s native Seedance video skill (`seedance-2.0-mini` and `seedance-2.0-fast` free by default; `seedance-2.0` / `seedance-2.5-flash` / `seedance-2.5` auto-checked for account upgrade badges without clicking paywalls). Supports aspect ratio (`auto`, `3:4`, `4:3`, `9:16`, `16:9`, `1:1`, `21:9`), duration `4-15` seconds, optional reference images (`refs`), automatic parameter confirmation (`auto_confirm: true` by default), watermark-free MP4 direct download (`prefer_unwatermarked: true`), multi-account failover, and zero-cost re-fetch (`download_existing: true` + `conversation_id`, never sends a new message or deducts quota; if still rendering in the cloud, waits quietly and downloads when ready).',
  '- Strict Conversation Affinity: every image/video generation binds `conversationId` to the exact `accountId` (`accountLabel`, `cdpPort`) that created it. Subsequent `doubao_continue_conversation` or `doubao_list_conversations(conversation_id)` calls automatically route back to that bound account so multi-turn iteration never fails across accounts.',
  '- Manual Verification Handling: if an account triggers human/security verification (`VERIFICATION_REQUIRED`), the gateway fast-fails without bypassing it, pauses that account (`needs_verify`) from receiving new round-robin tasks, and returns exact `accountId` / `accountLabel` / `cdpPort` so the user can open that foreground window in Wishbox to complete verification manually.',
  '- Smart Error Awareness & Self-Healing: if Doubao drops uploaded reference images ("没有拿到图片"), the gateway auto-reattaches and retries once in the same conversation (`autoRecovered: true`). On quota/rate-limit/offline/unlogged-in during a brand-new conversation, the pool automatically switches to the next healthy account.',
  '- Multi-Turn Continuation (`doubao_continue_conversation`): pass `conversation_id` to reply inside an existing Doubao conversation (refine an image, continue/confirm a video with `expect_video: true`, answer Doubao\'s 1/2 follow-up suggestions, re-upload refs, or chat text-only with `expect_image: false`).',
  '- Session Discovery (`doubao_list_conversations`): list recent conversations across all accounts (each tagged with `accountId`, `accountLabel`, `cdpPort`), or pass `conversation_id` to inspect recent user/assistant turns before continuing.',
  '- Account Pool Control (`doubao_account_pool`): inspect multi-account health, switch round-robin/least-used/random strategy, or clear cooldown/needs_verify status after manual verification.',
  '- Always pass `transparent: true` or `background: "transparent"` for transparent sprites/icons/logos (prompts asking for transparent background also auto-flip the UI toggle).',
  '- Always pass absolute `output_path` (or `workspace_root` + relative `output_path`) so files land inside the caller\'s project workspace.',
  '- Audio BGM/SFX/Voice (`doubao_generate_bgm`, `doubao_generate_sfx`, `doubao_generate_voice`) use the Volcengine Ark multi-key smart scheduler pool with automatic quota/rate-limit failover, plus 15 zero-dependency local physical-modeling SFX presets.',
  '- Call `doubao_media_health` first if unsure whether the silent workers or gateway are online; use `doubao_service_control` with `action: "start-all"` to silently start enabled accounts if offline.',
].join('\n')

const TOOLS = [
  {
    name: 'doubao_media_health',
    description: 'Check live health of the isolated Win32 hidden-desktop Doubao Seedream 5.5 worker (CDP 9226), local HTTP media gateway (8787), Volcengine Ark multi-key pool, local SFX synth, and voice presets. Zero cost, read-only.',
    inputSchema: {
      type: 'object',
      properties: {},
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_generate_image',
    description: 'Generate an image using isolated silent-desktop Doubao Seedream 5.5 (zero popup, watermark-free original, supports native RGBA transparent background and reference images). Pass absolute output_path or workspace_root + relative output_path.',
    inputSchema: {
      type: 'object',
      properties: {
        prompt: {
          type: 'string',
          description: 'Detailed image prompt (Chinese or English). Specify subject, style, composition, lighting, and exact text if any.',
        },
        output_path: {
          type: 'string',
          description: 'Target PNG file path (strongly prefer absolute path, or relative path combined with workspace_root).',
        },
        workspace_root: {
          type: 'string',
          description: 'Optional absolute caller workspace directory used to resolve relative output_path and refs.',
        },
        ratio: {
          type: 'string',
          enum: ['1:1', '3:4', '4:3', '9:16', '16:9', '2:3', '3:2'],
          description: 'Target aspect ratio. Auto-inferred from size if omitted.',
        },
        size: {
          type: 'string',
          description: 'Optional target pixel size formatted as WxH (e.g., "256x320", "512x512", "1024x1024"). Transparent images are aspect-fit padded; opaque images are center-cropped without distortion.',
        },
        transparent: {
          type: 'boolean',
          description: 'Explicitly toggle Doubao native transparent RGBA background switch (true=transparent RGBA PNG, false=keep background). If omitted, auto-enabled when prompt explicitly requests transparent background.',
        },
        background: {
          type: 'string',
          enum: ['transparent', 'keep', 'auto'],
          description: 'Background mode attribute mapped directly to Doubao UI switch: transparent | keep | auto.',
        },
        refs: {
          type: 'array',
          items: { type: 'string' },
          description: 'Optional local reference image paths for style transfer / image-to-image (tiny <64px icons are auto-upscaled to >=128px to prevent Doubao 40x40 rejection).',
        },
        urhox_srgb: {
          type: 'boolean',
          description: 'Whether to write a companion UrhoX sRGB .xml texture sidecar next to the PNG (default false for general projects; set true for UrhoX 3D textures).',
        },
        same_chat: {
          type: 'boolean',
          description: 'Reuse the previous Doubao conversation instead of opening a clean new chat (default false to prevent history image mixups).',
        },
        conversation_id: {
          type: 'string',
          description: 'Optional existing Doubao conversationId to continue directly inside that exact conversation (auto-routed to its bound account; inherits prior ratio/transparent setting if omitted).',
        },
        account_id: {
          type: 'string',
          description: 'Optional Doubao account ID to pin a new conversation to a specific isolated account (omit for automatic round-robin pool scheduling).',
        },
        auto_retry_ref_drop: {
          type: 'boolean',
          description: 'When refs are provided and Doubao replies that it did not receive the uploaded image(s), automatically re-upload and retry once in the same conversation (default true).',
        },
        timeout_ms: {
          type: 'number',
          description: 'Timeout in milliseconds (default 180000).',
        },
      },
      required: ['prompt'],
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_generate_video',
    description: 'Generate an AI video using Doubao\'s native Seedance video skill via isolated silent worker(s) (downloads watermark-free MP4 by default, supports text-to-video and image-to-video refs, 4-15s duration, multi-account round-robin & automatic parameter confirmation). Free accounts support seedance-2.0-mini and seedance-2.0-fast; upgraded accounts also support seedance-2.0, seedance-2.5-flash, and seedance-2.5.',
    inputSchema: {
      type: 'object',
      properties: {
        prompt: {
          type: 'string',
          description: 'Detailed video prompt (Chinese or English): subject, motion/action, camera movement, lighting, style, and optional sound/atmosphere. Required unless download_existing=true.',
        },
        output_path: {
          type: 'string',
          description: 'Target MP4 file path (strongly prefer absolute path, or relative path combined with workspace_root).',
        },
        workspace_root: {
          type: 'string',
          description: 'Optional absolute caller workspace directory used to resolve relative output_path and refs.',
        },
        model: {
          type: 'string',
          enum: ['auto', 'seedance-2.0-mini', 'seedance-2.0-fast', 'seedance-2.0', 'seedance-2.5-flash', 'seedance-2.5'],
          description: 'Seedance video model (default "auto" keeps the account default free model, usually Seedance 2.0 Mini). Free accounts can use seedance-2.0-mini and seedance-2.0-fast; requesting an upgrade-locked model fails cleanly with MODEL_UPGRADE_REQUIRED.',
        },
        ratio: {
          type: 'string',
          enum: ['auto', '3:4', '4:3', '9:16', '16:9', '1:1', '21:9'],
          description: 'Target video aspect ratio (default "auto").',
        },
        duration_seconds: {
          type: 'number',
          description: 'Target video duration in seconds (integer 4 to 15; default keeps Doubao UI setting, typically 10s).',
        },
        refs: {
          type: 'array',
          items: { type: 'string' },
          description: 'Optional local reference image paths for image-to-video / keyframe guidance (tiny <64px icons are auto-upscaled to >=128px).',
        },
        auto_confirm: {
          type: 'boolean',
          description: 'Automatically reply to confirm when Doubao displays its "视频生成参数确认" preview step (default true). Set false to inspect parameters and confirm later via doubao_continue_conversation.',
        },
        prefer_unwatermarked: {
          type: 'boolean',
          description: 'Prefer downloading Doubao\'s watermark-free MP4 stream (`removeAiWatermarkVideoUrl`, default true; falls back automatically if unavailable).',
        },
        download_existing: {
          type: 'boolean',
          description: 'Zero-cost re-fetch mode (default false): when true, requires conversation_id and does NOT require prompt or send any new message; directly downloads the latest rendered video (or waits quietly if still rendering in the cloud).',
        },
        same_chat: {
          type: 'boolean',
          description: 'Reuse the previous Doubao conversation instead of opening a clean new chat (default false).',
        },
        conversation_id: {
          type: 'string',
          description: 'Optional existing Doubao conversationId to continue directly inside that bound conversation (auto-routed to its owner account; inherits prior video model/ratio/duration if omitted).',
        },
        account_id: {
          type: 'string',
          description: 'Optional Doubao account ID to pin a new video conversation to a specific isolated account (omit for automatic pool scheduling).',
        },
        auto_retry_ref_drop: {
          type: 'boolean',
          description: 'When refs are provided and Doubao replies that it did not receive the uploaded image(s), automatically re-upload and retry once in the same conversation (default true).',
        },
        timeout_ms: {
          type: 'number',
          description: 'Total timeout in milliseconds including async cloud rendering (default 360000 = 6 minutes).',
        },
      },
      required: [],
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_continue_conversation',
    description: 'Continue an existing Doubao conversation by conversation_id! Supports multi-round image iteration, video confirmation/re-generation (expect_video=true), answering Doubao\'s numbered follow-up suggestions (e.g. "做 1"), re-uploading reference images after a ref-drop error, or pure text Q&A (expect_image=false).',
    inputSchema: {
      type: 'object',
      properties: {
        conversation_id: {
          type: 'string',
          description: 'Target Doubao conversationId (auto-routed to its bound account).',
        },
        account_id: {
          type: 'string',
          description: 'Optional Doubao account ID hint (only needed for unrecorded legacy conversations not found in live sidebars; validated against bound account if recorded).',
        },
        prompt: {
          type: 'string',
          description: 'Follow-up instruction, edit request, video parameter confirmation (e.g., "确认开始生成"), numbered reply (e.g., "1"), or text message.',
        },
        expect_image: {
          type: 'boolean',
          description: 'True (default when expect_video is false) to generate/edit an image inside this conversation; false for a text-only follow-up reply.',
        },
        expect_video: {
          type: 'boolean',
          description: 'True to confirm/continue Seedance video generation inside this conversation and wait for the MP4 output (overrides expect_image; default false).',
        },
        output_path: {
          type: 'string',
          description: 'Target PNG (image) or MP4 (video) file path (prefer absolute path or pair with workspace_root).',
        },
        workspace_root: {
          type: 'string',
          description: 'Optional absolute caller workspace directory used to resolve relative output_path and refs.',
        },
        model: {
          type: 'string',
          enum: ['auto', 'seedance-2.0-mini', 'seedance-2.0-fast', 'seedance-2.0', 'seedance-2.5-flash', 'seedance-2.5'],
          description: 'Optional Seedance model override when expect_video=true (inherits prior video session model if omitted).',
        },
        ratio: {
          type: 'string',
          enum: ['auto', '1:1', '3:4', '4:3', '9:16', '16:9', '2:3', '3:2', '21:9'],
          description: 'Optional aspect ratio override (inherits prior session ratio if omitted).',
        },
        duration_seconds: {
          type: 'number',
          description: 'Optional video duration override (4-15 seconds) when expect_video=true.',
        },
        auto_confirm: {
          type: 'boolean',
          description: 'When expect_video=true, automatically confirm if Doubao replies with a parameter confirmation prompt (default true).',
        },
        size: {
          type: 'string',
          description: 'Optional target pixel size formatted as WxH for image continuation (e.g. "256x320").',
        },
        transparent: {
          type: 'boolean',
          description: 'Optional transparent background override (inherits prior session background setting if omitted).',
        },
        background: {
          type: 'string',
          enum: ['transparent', 'keep', 'auto'],
          description: 'Optional background mode override (transparent | keep | auto).',
        },
        refs: {
          type: 'array',
          items: { type: 'string' },
          description: 'Optional reference image paths to attach in this follow-up turn.',
        },
        urhox_srgb: {
          type: 'boolean',
          description: 'Whether to write a companion UrhoX sRGB .xml sidecar next to the PNG (default false).',
        },
        auto_retry_ref_drop: {
          type: 'boolean',
          description: 'Auto-reupload and retry once if Doubao reports missing uploaded ref image (default true).',
        },
        timeout_ms: {
          type: 'number',
          description: 'Timeout in milliseconds (default 180000 for image/text, 360000 when expect_video=true).',
        },
      },
      required: ['conversation_id', 'prompt'],
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_list_conversations',
    description: 'List recent Doubao conversations (merging local ledger output-file/prompt/reply metadata with live hidden-desktop sidebar), OR pass conversation_id to read the recent user/assistant message turns of a specific conversation for debugging or continuation.',
    inputSchema: {
      type: 'object',
      properties: {
        conversation_id: {
          type: 'string',
          description: 'Optional: pass a specific conversationId to inspect its recent user/assistant turns instead of listing all conversations.',
        },
        account_id: {
          type: 'string',
          description: 'Optional: filter conversation list by a specific Doubao account ID, or hint owner account when reading an unrecorded conversation.',
        },
        limit: {
          type: 'number',
          description: 'Maximum number of conversations to list (default 20, max 60).',
        },
        last_turns: {
          type: 'number',
          description: 'When conversation_id is provided, how many recent turns to read (default 6).',
        },
        include_live_sidebar: {
          type: 'boolean',
          description: 'Whether to merge live hidden-desktop Doubao sidebar conversations (default true).',
        },
      },
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_generate_bgm',
    description: 'Generate instrumental/vocal background music (BGM) using Volcengine Ark Doubao-Seed-Audio-1.5 via the multi-key smart failover pool, automatically normalized to 44.1kHz stereo .ogg/.wav/.mp3 with optional seamless loop crossfade.',
    inputSchema: {
      type: 'object',
      properties: {
        prompt: {
          type: 'string',
          description: 'Musical style, instruments, tempo, mood, and atmosphere description.',
        },
        output_path: {
          type: 'string',
          description: 'Target audio file path (.ogg, .wav, or .mp3). Prefer absolute path or pair with workspace_root.',
        },
        workspace_root: {
          type: 'string',
          description: 'Optional absolute workspace root for resolving relative output_path.',
        },
        duration_seconds: {
          type: 'number',
          description: 'Target duration in seconds (default 60).',
        },
        loop_crossfade: {
          type: 'number',
          description: 'Tail-to-head triangular crossfade duration in seconds for seamless looping (default 2.0; 0 to disable).',
        },
        lufs: {
          type: 'number',
          description: 'Target integrated loudness in LUFS (default -16 for BGM).',
        },
        instrumental: {
          type: 'boolean',
          description: 'Pure instrumental without vocals (default true).',
        },
        output_format: {
          type: 'string',
          enum: ['ogg', 'wav', 'mp3'],
          description: 'Output audio container format (default inferred from output_path or ogg).',
        },
      },
      required: ['prompt'],
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_generate_sfx',
    description: 'Generate realistic Foley/ASMR sound effects via Volcengine Ark Doubao-Seed-Audio-1.5 (multi-key auto-failover), or zero-latency crisp UI sound effects via local physical-modeling synth (provider="local-sfx").',
    inputSchema: {
      type: 'object',
      properties: {
        prompt: {
          type: 'string',
          description: 'Sound effect description (for Ark realistic Foley/ASMR SFX).',
        },
        preset: {
          type: 'string',
          description: 'Optional local-sfx preset name (e.g., ui_click, ui_hover, coin_get, wheel_tick, rarity_rare, match_chime).',
        },
        provider: {
          type: 'string',
          enum: ['auto', 'ark', 'local-sfx'],
          description: 'Provider selection (default auto: uses local-sfx if only preset given, otherwise ark).',
        },
        output_path: {
          type: 'string',
          description: 'Target audio file path (.ogg, .wav, or .mp3).',
        },
        workspace_root: {
          type: 'string',
          description: 'Optional absolute workspace root for resolving relative output_path.',
        },
        duration_seconds: {
          type: 'number',
          description: 'Target duration in seconds (for Ark SFX, e.g., 1.5 - 4).',
        },
        lufs: {
          type: 'number',
          description: 'Target integrated loudness in LUFS (default -14).',
        },
        pitch: {
          type: 'number',
          description: 'Pitch multiplier for local-sfx (default 1.0).',
        },
        seed: {
          type: 'number',
          description: 'Random seed for local-sfx reproducibility (default 42).',
        },
        output_format: {
          type: 'string',
          enum: ['ogg', 'wav', 'mp3'],
          description: 'Output audio container format (default ogg).',
        },
      },
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_generate_voice',
    description: 'Generate studio-clean Chinese character voice / dialogue audio via Volcengine Ark Doubao-Seed-Audio-1.5 (speaker://) or Doubao TTS using the multi-key smart failover pool.',
    inputSchema: {
      type: 'object',
      properties: {
        text: {
          type: 'string',
          description: 'Spoken dialogue line to synthesize.',
        },
        voice: {
          type: 'string',
          description: 'Voice preset ID (call doubao_list_voices to see all 14 built-in presets, e.g., fan_caomei, fan_lanmei, star_narrator) or raw speaker ID.',
        },
        emotion: {
          type: 'string',
          description: 'Optional vocal acting/emotion direction (e.g., "甜美温柔、带着笑意欢喜").',
        },
        output_path: {
          type: 'string',
          description: 'Target audio file path (.ogg, .wav, or .mp3).',
        },
        workspace_root: {
          type: 'string',
          description: 'Optional absolute workspace root for resolving relative output_path.',
        },
        lufs: {
          type: 'number',
          description: 'Target loudness in LUFS (default -14).',
        },
        speed: {
          type: 'number',
          description: 'Speaking speed multiplier (default 1.0).',
        },
        pitch: {
          type: 'number',
          description: 'Pitch adjustment (default 0).',
        },
        provider: {
          type: 'string',
          enum: ['auto', 'ark', 'tts2', 'tts3'],
          description: 'Voice synthesis provider (default auto).',
        },
        output_format: {
          type: 'string',
          enum: ['ogg', 'wav', 'mp3'],
          description: 'Output audio container format (default ogg).',
        },
      },
      required: ['text'],
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_list_voices',
    description: 'List all built-in Doubao Chinese voice presets (preset ID, character name, speaker ID, and default emotion).',
    inputSchema: {
      type: 'object',
      properties: {},
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_ark_key_pool',
    description: 'Inspect or operate the Volcengine Ark multi-key smart scheduler pool (list status, switch random/round-robin/least-used strategy, reset circuit-breaker cooldowns, or run zero-cost health probes). Always returns masked keys only.',
    inputSchema: {
      type: 'object',
      properties: {
        action: {
          type: 'string',
          enum: ['list', 'strategy', 'reset', 'test', 'quota'],
          description: 'Pool operation: list (default), strategy, reset, test (zero-cost GET /models probe), or quota (refresh balance, per-model resource packages & auto-pause recovery; never enables manually disabled keys).',
        },
        strategy: {
          type: 'string',
          enum: ['random', 'round-robin', 'least-used'],
          description: 'Target scheduling strategy when action="strategy".',
        },
        id: {
          type: 'string',
          description: 'Optional single key ID for reset/test (omit to apply to all enabled keys).',
        },
      },
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_account_pool',
    description: 'Inspect or operate the multi-account isolated Doubao worker pool (list live status across all accounts, switch round-robin/least-used/random strategy, or reset cooldown / needs_verify state after manual verification).',
    inputSchema: {
      type: 'object',
      properties: {
        action: {
          type: 'string',
          enum: ['list', 'strategy', 'reset', 'refresh'],
          description: 'Pool operation: list (default), strategy, reset, or refresh (probe live status & recover expired cooldowns / daily quota; never enables manually disabled accounts or bypasses verification).',
        },
        strategy: {
          type: 'string',
          enum: ['round-robin', 'least-used', 'random'],
          description: 'Target scheduling strategy when action="strategy" (default round-robin).',
        },
        id: {
          type: 'string',
          description: 'Optional single account ID for reset (omit to reset all accounts).',
        },
      },
      additionalProperties: false,
    },
  },
  {
    name: 'doubao_service_control',
    description: 'Check status or silently start/restart isolated Doubao Seedream worker(s) and local media gateway without ever opening a visible window or touching the user\'s personal Doubao app.',
    inputSchema: {
      type: 'object',
      properties: {
        action: {
          type: 'string',
          enum: ['status', 'start-all', 'start-doubao', 'restart-doubao', 'restart-gateway'],
          description: 'Service action to execute.',
        },
        account_id: {
          type: 'string',
          description: 'Optional account ID to control a single isolated Doubao account worker (omit to apply to all enabled accounts).',
        },
      },
      required: ['action'],
      additionalProperties: false,
    },
  },
]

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

function resolveOutPath(rawOut, workspaceRoot, prefix, ext) {
  const base = workspaceRoot && path.isAbsolute(workspaceRoot) ? workspaceRoot : DATA_DIR
  if (rawOut && String(rawOut).trim()) {
    const s = String(rawOut).trim()
    return path.isAbsolute(s) ? path.normalize(s) : path.resolve(base, s)
  }
  const stamp = new Date().toISOString().replace(/[-:.TZ]/g, '').slice(0, 14)
  const rand = Math.random().toString(36).slice(2, 6)
  return path.join(DATA_DIR, 'mcp_out', `${prefix}_${stamp}_${rand}.${ext}`)
}

function resolveRefPaths(refs = [], workspaceRoot = '') {
  const base = workspaceRoot && path.isAbsolute(workspaceRoot) ? workspaceRoot : DATA_DIR
  return (Array.isArray(refs) ? refs : [])
    .map((r) => String(r || '').trim())
    .filter(Boolean)
    .map((r) => (/^(https?:\/\/|data:)/i.test(r) || path.isAbsolute(r) ? r : path.resolve(base, r)))
}

async function probeGateway(timeoutMs = 2000) {
  const ctrl = new AbortController()
  const timer = setTimeout(() => ctrl.abort(), timeoutMs)
  try {
    const res = await fetch(`${API_BASE}/v1/health?fast=1`, { signal: ctrl.signal })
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

async function runLocalSfxDirect({ prompt = '', preset = '', out, seed = 42, pitch = 1.0 }) {
  const meta = synthesizeLocalSfx({ prompt, preset, out, seed, pitch })
  return {
    ok: true,
    via: 'direct',
    provider: 'local-sfx',
    model: 'wonderbox-sfx-synth-v1',
    absFile: meta.file,
    meta,
  }
}

async function handleToolCall(name, args = {}) {
  switch (name) {
    case 'doubao_media_health': {
      const gw = await probeGateway()
      if (gw?.ok) {
        // 先用轻量 ?fast=1 确认网关存活，再拉取完整健康状态（命中网关 3s 缓存），避免误判离线降级 direct
        const full = await getGateway('/v1/health', 10000).catch(() => null)
        return { ...(full?.ok ? full : gw), via: 'gateway', dataDir: DATA_DIR }
      }
      const [doubaoAll, ark] = await Promise.all([
        getAllDoubaoStatuses().catch((e) => ({
          primaryStatus: { ok: false, error: String(e?.message || e) },
          poolState: null,
          imageReady: false,
          imageRecoveryHint: String(e?.message || e),
        })),
        Promise.resolve(getArkStatus()),
      ])
      return {
        ok: true,
        via: 'direct',
        dataDir: DATA_DIR,
        gatewayRunning: false,
        gatewayUrl: API_BASE,
        imageReady: Boolean(doubaoAll.imageReady),
        videoReady: Boolean(doubaoAll.imageReady),
        imageRecoveryHint: doubaoAll.imageRecoveryHint || null,
        providers: {
          doubaoCdp: doubaoAll.primaryStatus,
          doubaoAccounts: doubaoAll.poolState,
          volcengineArk: ark,
          localSfx: { ok: true, presets: listSfxPresets().length, engine: 'native-js' },
          voicePresetCount: Object.keys(VOICE_PRESETS).length,
        },
      }
    }

    case 'doubao_list_voices': {
      const voices = Object.entries(VOICE_PRESETS).map(([id, v]) => ({
        id,
        name: v.name,
        speakerId: v.speakerId,
        defaultEmotion: v.defaultEmotion,
      }))
      return { ok: true, count: voices.length, voices }
    }

    case 'doubao_generate_image': {
      const prompt = String(args.prompt || '').trim()
      if (!prompt) throw new Error('prompt is required')
      const workspaceRoot = String(args.workspace_root || '').trim()
      const absOut = resolveOutPath(args.output_path, workspaceRoot, 'img', 'png')
      const refs = resolveRefPaths(args.refs, workspaceRoot)
      const size = String(args.size || '')
      const conversationId = String(args.conversation_id || '').trim()
      const accountId = String(args.account_id || '').trim()
      const ratio = conversationId && !size && !args.ratio ? '' : inferRatioFromSize(size, String(args.ratio || ''))
      const hasExplicitBg = typeof args.transparent === 'boolean' || (args.background !== undefined && String(args.background).trim() !== '')
      const bgIntent = resolveTransparentIntent({
        prompt,
        transparent: typeof args.transparent === 'boolean' ? args.transparent : undefined,
        background: args.background,
      })
      const writeXml = args.urhox_srgb === true
      const sameChat = args.same_chat === true
      const autoRetryOnRefDrop = args.auto_retry_ref_drop !== false
      const timeoutMs = Number(args.timeout_ms || 180000)

      const gw = await probeGateway()
      if (gw?.ok) {
        const resp = await postGateway('/v1/images/generations', {
          prompt,
          workspace_root: workspaceRoot || undefined,
          output_path: absOut,
          provider: 'doubao-cdp',
          transparent: conversationId && !hasExplicitBg ? undefined : bgIntent.transparent,
          background: conversationId && !hasExplicitBg ? undefined : (args.background || bgIntent.backgroundMode),
          size: size || undefined,
          ratio: ratio || undefined,
          refs,
          urhox_srgb: writeXml,
          new_chat: conversationId ? false : !sameChat,
          same_chat: sameChat,
          conversation_id: conversationId || undefined,
          account_id: accountId || undefined,
          auto_retry_ref_drop: autoRetryOnRefDrop,
          timeout_ms: timeoutMs,
        }, timeoutMs + 30000)
        return {
          ok: true,
          via: 'gateway',
          provider: resp.provider,
          model: resp.model,
          accountId: resp.accountId || resp.meta?.accountId || null,
          accountLabel: resp.accountLabel || resp.meta?.accountLabel || '',
          cdpPort: resp.cdpPort || resp.meta?.cdpPort || null,
          failoverCount: resp.failoverCount || resp.meta?.failoverCount || 0,
          absFile: resp.meta?.absFile || absOut,
          width: resp.data?.[0]?.width,
          height: resp.data?.[0]?.height,
          mode: resp.data?.[0]?.mode,
          hasAlpha: resp.data?.[0]?.hasAlpha,
          backgroundMode: resp.data?.[0]?.backgroundMode || bgIntent.backgroundMode,
          transparentSource: resp.data?.[0]?.transparentSource || bgIntent.source,
          conversationId: resp.conversationId || resp.meta?.conversationId || null,
          conversationTitle: resp.conversationTitle || resp.meta?.conversationTitle || '',
          assistantReply: resp.assistantReply || resp.meta?.assistantReply || '',
          followUp: resp.followUp || resp.meta?.followUp || { hasFollowUpOptions: false, options: [] },
          turnCount: resp.turnCount || resp.meta?.turnCount || 1,
          autoRecovered: Boolean(resp.autoRecovered || resp.meta?.autoRecovered),
          canContinue: Boolean(resp.conversationId || resp.meta?.conversationId),
          seconds: resp.seconds,
        }
      }

      const res = await runDoubaoImage({
        prompt,
        out: absOut,
        ratio,
        transparent: conversationId && !hasExplicitBg ? undefined : bgIntent.transparent,
        background: conversationId && !hasExplicitBg ? undefined : (args.background || bgIntent.backgroundMode),
        size,
        refs,
        timeout: timeoutMs,
        newChat: conversationId ? false : !sameChat,
        sameChat,
        conversationId,
        accountId,
        autoRetryOnRefDrop,
        writeXml,
      })
      return {
        ok: true,
        via: 'direct',
        provider: res.provider,
        model: res.model,
        accountId: res.accountId || null,
        accountLabel: res.accountLabel || '',
        cdpPort: res.cdpPort || null,
        failoverCount: res.failoverCount || 0,
        absFile: res.absFile,
        width: res.width,
        height: res.height,
        mode: res.mode,
        hasAlpha: res.hasAlpha,
        backgroundMode: res.backgroundMode,
        transparentSource: res.transparentSource,
        conversationId: res.conversationId || null,
        conversationTitle: res.conversationTitle || '',
        assistantReply: res.assistantReply || '',
        followUp: res.followUp || { hasFollowUpOptions: false, options: [] },
        turnCount: res.turnCount || 1,
        autoRecovered: Boolean(res.autoRecovered),
        canContinue: Boolean(res.conversationId),
        seconds: res.seconds,
      }
    }

    case 'doubao_generate_video': {
      const downloadExisting = args.download_existing === true
      const prompt = String(args.prompt || '').trim()
      const conversationId = String(args.conversation_id || '').trim()
      if (downloadExisting) {
        if (!conversationId) throw new Error('conversation_id is required when download_existing=true')
      } else if (!prompt) {
        throw new Error('prompt is required')
      }
      const workspaceRoot = String(args.workspace_root || '').trim()
      const absOut = resolveOutPath(args.output_path, workspaceRoot, downloadExisting ? 'vid_fetch' : 'vid', 'mp4')
      const refs = downloadExisting ? [] : resolveRefPaths(args.refs, workspaceRoot)
      const model = String(args.model || 'auto').trim() || 'auto'
      const ratio = String(args.ratio || '').trim()
      const durationSec = args.duration_seconds !== undefined && args.duration_seconds !== null && String(args.duration_seconds).trim() !== ''
        ? Number(args.duration_seconds)
        : null
      const accountId = String(args.account_id || '').trim()
      const autoConfirm = args.auto_confirm !== false
      const preferUnwatermarked = args.prefer_unwatermarked !== false
      const sameChat = args.same_chat === true
      const autoRetryOnRefDrop = args.auto_retry_ref_drop !== false
      const timeoutMs = Number(args.timeout_ms || 360000)

      const gw = await probeGateway()
      if (gw?.ok) {
        const resp = await postGateway(downloadExisting ? '/v1/videos/fetch' : '/v1/videos/generations', {
          ...(downloadExisting ? { download_existing: true } : { prompt }),
          workspace_root: workspaceRoot || undefined,
          output_path: absOut,
          provider: 'doubao-cdp',
          model,
          ratio: ratio || undefined,
          duration_seconds: durationSec !== null ? durationSec : undefined,
          refs,
          auto_confirm: autoConfirm,
          prefer_unwatermarked: preferUnwatermarked,
          new_chat: conversationId ? false : !sameChat,
          same_chat: sameChat,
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
          failoverCount: resp.failoverCount || resp.meta?.failoverCount || 0,
          ...(savedPath ? { absFile: savedPath } : {}),
          width: first.width ?? resp.meta?.width,
          height: first.height ?? resp.meta?.height,
          durationSec: first.duration_seconds ?? resp.meta?.durationSec,
          bytes: first.bytes ?? resp.meta?.bytes,
          unwatermarked: first.unwatermarked ?? resp.meta?.unwatermarked,
          ratio: first.ratio ?? resp.meta?.ratio,
          coverUrl: first.cover_url ?? resp.meta?.coverUrl ?? '',
          videoId: resp.meta?.videoId || '',
          conversationId: resp.conversationId || resp.meta?.conversationId || null,
          conversationTitle: resp.conversationTitle || resp.meta?.conversationTitle || '',
          assistantReply: resp.assistantReply || resp.meta?.assistantReply || '',
          followUp: resp.followUp || resp.meta?.followUp || { hasFollowUpOptions: false, options: [] },
          turnCount: resp.turnCount || resp.meta?.turnCount || 1,
          autoConfirmed: Boolean(resp.autoConfirmed || resp.meta?.autoConfirmed),
          autoRecovered: Boolean(resp.autoRecovered || resp.meta?.autoRecovered),
          canContinue: Boolean(resp.conversationId || resp.meta?.conversationId),
          seconds: resp.seconds,
        }
      }

      const res = await runDoubaoVideo({
        prompt,
        out: absOut,
        model,
        ratio,
        durationSec,
        refs,
        autoConfirm,
        preferUnwatermarked,
        downloadExisting,
        timeout: timeoutMs,
        newChat: conversationId ? false : !sameChat,
        sameChat,
        conversationId,
        accountId,
        autoRetryOnRefDrop,
      })
      return {
        ok: true,
        via: 'direct',
        ...(res.status ? { status: res.status } : {}),
        ...(res.fetchedExisting ? { fetchedExisting: true, waitedForRender: Boolean(res.waitedForRender) } : {}),
        kind: res.kind || 'video',
        provider: res.provider,
        model: res.model,
        modelLabel: res.modelLabel || '',
        accountId: res.accountId || null,
        accountLabel: res.accountLabel || '',
        cdpPort: res.cdpPort || null,
        failoverCount: res.failoverCount || 0,
        ...(res.absFile ? { absFile: res.absFile } : {}),
        width: res.width,
        height: res.height,
        durationSec: res.durationSec,
        bytes: res.bytes,
        unwatermarked: res.unwatermarked,
        ratio: res.ratio,
        coverUrl: res.coverUrl || '',
        videoId: res.videoId || '',
        conversationId: res.conversationId || null,
        conversationTitle: res.conversationTitle || '',
        assistantReply: res.assistantReply || '',
        followUp: res.followUp || { hasFollowUpOptions: false, options: [] },
        turnCount: res.turnCount || 1,
        autoConfirmed: Boolean(res.autoConfirmed),
        autoRecovered: Boolean(res.autoRecovered),
        canContinue: Boolean(res.conversationId),
        seconds: res.seconds,
      }
    }

    case 'doubao_continue_conversation': {
      const conversationId = String(args.conversation_id || '').trim()
      const accountId = String(args.account_id || '').trim()
      const prompt = String(args.prompt || '').trim()
      if (!conversationId) throw new Error('conversation_id is required')
      if (!prompt) throw new Error('prompt is required')
      const expectVideo = args.expect_video === true
      const expectImage = expectVideo ? false : (args.expect_image !== false)
      const workspaceRoot = String(args.workspace_root || '').trim()
      const absOut = expectVideo
        ? resolveOutPath(args.output_path, workspaceRoot, 'cont_vid', 'mp4')
        : (expectImage || args.output_path ? resolveOutPath(args.output_path, workspaceRoot, 'cont', 'png') : '')
      const refs = resolveRefPaths(args.refs, workspaceRoot)
      const size = String(args.size || '')
      const ratio = expectVideo
        ? String(args.ratio || '').trim()
        : (size || args.ratio ? inferRatioFromSize(size, String(args.ratio || '')) : '')
      const model = String(args.model || 'auto').trim() || 'auto'
      const durationSec = args.duration_seconds !== undefined && args.duration_seconds !== null && String(args.duration_seconds).trim() !== ''
        ? Number(args.duration_seconds)
        : null
      const autoConfirm = args.auto_confirm !== false
      const writeXml = args.urhox_srgb === true
      const autoRetryOnRefDrop = args.auto_retry_ref_drop !== false
      const timeoutMs = Number(args.timeout_ms || (expectVideo ? 360000 : 180000))

      const gw = await probeGateway()
      if (gw?.ok) {
        const resp = await postGateway('/v1/doubao/continue', {
          conversation_id: conversationId,
          account_id: accountId || undefined,
          prompt,
          expect_image: expectImage,
          expect_video: expectVideo || undefined,
          model: expectVideo ? model : undefined,
          duration_seconds: expectVideo && durationSec !== null ? durationSec : undefined,
          auto_confirm: expectVideo ? autoConfirm : undefined,
          workspace_root: workspaceRoot || undefined,
          output_path: absOut || undefined,
          ratio: ratio || undefined,
          size: size || undefined,
          transparent: typeof args.transparent === 'boolean' ? args.transparent : undefined,
          background: args.background,
          refs,
          urhox_srgb: writeXml,
          auto_retry_ref_drop: autoRetryOnRefDrop,
          timeout_ms: timeoutMs,
        }, timeoutMs + (expectVideo ? 45000 : 30000))
        const first = resp.data?.[0] || {}
        const isVidRes = expectVideo || resp.kind === 'video'
        return {
          ok: true,
          via: 'gateway',
          ...(resp.status ? { status: resp.status } : {}),
          kind: resp.kind || (resp.absFile ? (isVidRes ? 'video' : 'image') : 'text'),
          ...(isVidRes ? {
            model: resp.model || resp.meta?.model,
            modelLabel: resp.modelLabel || resp.meta?.modelLabel || '',
            autoConfirmed: Boolean(resp.autoConfirmed || resp.meta?.autoConfirmed),
          } : {}),
          accountId: resp.accountId || resp.meta?.accountId || null,
          accountLabel: resp.accountLabel || resp.meta?.accountLabel || '',
          cdpPort: resp.cdpPort || resp.meta?.cdpPort || null,
          conversationId: resp.conversationId || conversationId,
          conversationTitle: resp.conversationTitle || '',
          assistantReply: resp.assistantReply || '',
          followUp: resp.followUp || { hasFollowUpOptions: false, options: [] },
          turnCount: resp.turnCount || 1,
          autoRecovered: Boolean(resp.autoRecovered),
          canContinue: true,
          ...(resp.absFile || resp.meta?.absFile ? (isVidRes ? {
            absFile: resp.absFile || resp.meta?.absFile,
            width: resp.width ?? first.width,
            height: resp.height ?? first.height,
            durationSec: resp.durationSec ?? first.duration_seconds,
            bytes: resp.bytes ?? first.bytes,
            unwatermarked: resp.unwatermarked ?? first.unwatermarked,
            ratio: resp.ratio ?? first.ratio,
            coverUrl: resp.coverUrl ?? first.cover_url ?? '',
          } : {
            absFile: resp.absFile || resp.meta?.absFile,
            width: resp.width || first.width,
            height: resp.height || first.height,
            mode: resp.mode || first.mode,
            hasAlpha: resp.hasAlpha ?? first.hasAlpha,
            backgroundMode: resp.backgroundMode || first.backgroundMode,
          }) : {}),
          seconds: resp.seconds,
        }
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
        transparent: typeof args.transparent === 'boolean' ? args.transparent : undefined,
        background: args.background,
        size,
        refs,
        timeout: timeoutMs,
        autoRetryOnRefDrop,
        writeXml,
      })
      return { ...res, via: 'direct' }
    }

    case 'doubao_list_conversations': {
      const conversationId = String(args.conversation_id || '').trim()
      const accountId = String(args.account_id || '').trim()
      const limit = Number(args.limit || 20)
      const lastTurns = Number(args.last_turns || 6)
      const includeLiveSidebar = args.include_live_sidebar !== false
      const accQs = accountId ? `&account_id=${encodeURIComponent(accountId)}` : ''
      const gw = await probeGateway()
      if (conversationId) {
        if (gw?.ok) return await getGateway(`/v1/doubao/conversation?id=${encodeURIComponent(conversationId)}&turns=${lastTurns}${accQs}`)
        return await readDoubaoConversation({ conversationId, accountId, lastTurns })
      }
      if (gw?.ok) return await getGateway(`/v1/doubao/conversations?limit=${limit}&live=${includeLiveSidebar ? '1' : '0'}${accQs}`)
      return await listDoubaoConversations({ limit, accountId, includeLiveSidebar })
    }

    case 'doubao_generate_bgm': {
      const prompt = String(args.prompt || '').trim()
      if (!prompt) throw new Error('prompt is required')
      const workspaceRoot = String(args.workspace_root || '').trim()
      const extFromPath = args.output_path ? path.extname(String(args.output_path)).replace(/^\./, '').toLowerCase() : ''
      const fmt = String(args.output_format || extFromPath || 'ogg').toLowerCase()
      const absOut = resolveOutPath(args.output_path, workspaceRoot, 'bgm', fmt)
      const durationSec = args.duration_seconds !== undefined ? Number(args.duration_seconds) : 60
      const loopCrossfade = args.loop_crossfade !== undefined ? Number(args.loop_crossfade) : 2.0
      const lufs = args.lufs !== undefined ? Number(args.lufs) : -16
      const instrumental = args.instrumental !== false

      const gw = await probeGateway()
      if (gw?.ok) {
        const resp = await postGateway('/v1/audio/generations', {
          prompt,
          kind: 'bgm',
          provider: 'ark',
          workspace_root: workspaceRoot || undefined,
          output_path: absOut,
          output_format: fmt,
          duration_seconds: durationSec,
          loop_crossfade: loopCrossfade,
          lufs,
          instrumental,
        })
        return {
          ok: true,
          via: 'gateway',
          provider: resp.provider,
          model: resp.model,
          absFile: resp.meta?.absFile || absOut,
          durationSec: resp.data?.[0]?.duration_seconds,
          usedKeyLabel: resp.meta?.usedKeyLabel,
          failoverCount: resp.meta?.failoverCount || 0,
          seconds: resp.seconds,
        }
      }
      const res = await generateArkAudio({
        prompt,
        out: absOut,
        kind: 'music',
        durationSec,
        instrumental,
        lufs,
        loopCrossfadeSec: loopCrossfade,
      })
      return { ok: true, via: 'direct', ...res }
    }

    case 'doubao_generate_sfx': {
      const prompt = String(args.prompt || '').trim()
      const preset = String(args.preset || '').trim()
      if (!prompt && !preset) throw new Error('Either prompt or preset is required')
      const workspaceRoot = String(args.workspace_root || '').trim()
      const extFromPath = args.output_path ? path.extname(String(args.output_path)).replace(/^\./, '').toLowerCase() : ''
      const fmt = String(args.output_format || extFromPath || 'ogg').toLowerCase()
      const absOut = resolveOutPath(args.output_path, workspaceRoot, 'sfx', fmt)
      let provider = String(args.provider || 'auto').toLowerCase()
      if (provider === 'auto') provider = preset && !prompt ? 'local-sfx' : 'ark'

      const gw = await probeGateway()
      if (gw?.ok) {
        const resp = await postGateway('/v1/audio/generations', {
          prompt,
          preset: preset || undefined,
          kind: 'sfx',
          provider,
          workspace_root: workspaceRoot || undefined,
          output_path: absOut,
          output_format: fmt,
          duration_seconds: args.duration_seconds !== undefined ? Number(args.duration_seconds) : undefined,
          lufs: args.lufs !== undefined ? Number(args.lufs) : -14,
          pitch: args.pitch !== undefined ? Number(args.pitch) : undefined,
          seed: args.seed !== undefined ? Number(args.seed) : undefined,
        })
        return {
          ok: true,
          via: 'gateway',
          provider: resp.provider,
          model: resp.model,
          absFile: resp.meta?.absFile || absOut,
          durationSec: resp.data?.[0]?.duration_seconds,
          usedKeyLabel: resp.meta?.usedKeyLabel,
          failoverCount: resp.meta?.failoverCount || 0,
        }
      }
      if (provider === 'local-sfx') {
        return await runLocalSfxDirect({
          prompt,
          preset,
          out: absOut,
          seed: Number(args.seed || 42),
          pitch: Number(args.pitch || 1.0),
        })
      }
      const res = await generateArkAudio({
        prompt,
        out: absOut,
        kind: 'sfx',
        durationSec: Number(args.duration_seconds || 0),
        lufs: args.lufs !== undefined ? Number(args.lufs) : -14,
      })
      return { ok: true, via: 'direct', ...res }
    }

    case 'doubao_generate_voice': {
      const text = String(args.text || '').trim()
      if (!text) throw new Error('text is required')
      const voice = String(args.voice || 'fan_caomei')
      const emotion = String(args.emotion || '')
      const workspaceRoot = String(args.workspace_root || '').trim()
      const extFromPath = args.output_path ? path.extname(String(args.output_path)).replace(/^\./, '').toLowerCase() : ''
      const fmt = String(args.output_format || extFromPath || 'ogg').toLowerCase()
      const absOut = resolveOutPath(args.output_path, workspaceRoot, `vo_${voice}`, fmt)
      const lufs = args.lufs !== undefined ? Number(args.lufs) : -14
      const provider = String(args.provider || 'auto').toLowerCase()

      const gw = await probeGateway()
      if (gw?.ok) {
        const resp = await postGateway('/v1/audio/speech', {
          text,
          voice,
          emotion: emotion || undefined,
          provider,
          workspace_root: workspaceRoot || undefined,
          output_path: absOut,
          output_format: fmt,
          lufs,
          speed: args.speed !== undefined ? Number(args.speed) : undefined,
          pitch: args.pitch !== undefined ? Number(args.pitch) : undefined,
        })
        return {
          ok: true,
          via: 'gateway',
          provider: resp.provider,
          model: resp.model,
          absFile: resp.meta?.absFile || absOut,
          voice: resp.data?.[0]?.voice,
          speakerId: resp.data?.[0]?.speaker_id,
          durationSec: resp.data?.[0]?.duration_seconds,
          usedKeyLabel: resp.meta?.usedKeyLabel,
          failoverCount: resp.meta?.failoverCount || 0,
        }
      }
      const ark = getArkStatus()
      const resolvedProv = provider === 'auto' ? (ark.voiceTtsConfigured ? 'tts2' : 'ark') : provider
      if (resolvedProv === 'tts2' || resolvedProv === 'tts3') {
        return await generateOpenSpeechTTS({
          text,
          out: absOut,
          voice,
          version: resolvedProv,
          emotion,
          speed: Number(args.speed || 1.0),
          pitch: Number(args.pitch || 0),
          lufs,
        })
      }
      return await generateArkSpeech({
        text,
        out: absOut,
        voice,
        emotion,
        pitchRate: Number(args.pitch || 0),
        lufs,
      })
    }

    case 'doubao_ark_key_pool': {
      const action = String(args.action || 'list').toLowerCase()
      const gw = await probeGateway()
      if (action === 'list') return getArkPoolPublicState()
      if (action === 'strategy') return setArkStrategy(args.strategy)
      if (action === 'reset') return resetArkKeyCooldown({ id: args.id || '', all: !args.id })
      if (action === 'test') return await testArkKeys({ id: args.id || '', all: !args.id })
      if (action === 'quota') {
        if (gw?.ok) return await postGateway('/v1/ark/keys/quota', { id: args.id || '', all: !args.id }, 25000)
        return await refreshArkKeysQuota({ id: args.id || '', all: !args.id, onlyEnabled: !args.id })
      }
      throw new Error(`Unknown key pool action: ${action}`)
    }

    case 'doubao_account_pool': {
      const action = String(args.action || 'list').toLowerCase()
      const gw = await probeGateway()
      if (action === 'list') {
        if (gw?.ok) return await getGateway('/v1/doubao/accounts', 15000)
        const all = await getAllDoubaoStatuses()
        return all.poolState
      }
      if (action === 'strategy') {
        if (gw?.ok) return await postGateway('/v1/doubao/accounts/strategy', { strategy: args.strategy }, 15000)
        return setAccountPoolStrategy(args.strategy)
      }
      if (action === 'reset') {
        if (gw?.ok) return await postGateway('/v1/doubao/accounts/reset', { id: args.id || '', all: !args.id }, 15000)
        return resetAccountCooldown({ id: args.id || '', all: !args.id })
      }
      if (action === 'refresh') {
        if (gw?.ok) return await postGateway('/v1/doubao/accounts/refresh', { id: args.id || '' }, 25000)
        return await refreshDoubaoAccountPool({ id: args.id || '', onlyEnabled: !args.id })
      }
      throw new Error(`Unknown account pool action: ${action}`)
    }

    case 'doubao_service_control': {
      const action = String(args.action || 'status').toLowerCase()
      const allowed = ['status', 'start-all', 'stop-all', 'start-doubao', 'stop-doubao', 'restart-doubao', 'restart-gateway', 'isolation-check']
      if (!allowed.includes(action)) throw new Error(`Unsupported action: ${action}`)
      return await runServiceAction(action, { accountId: String(args.account_id || '').trim() })
    }

    default:
      throw new Error(`Unknown tool: ${name}`)
  }
}

function sendJsonRpc(msg) {
  rawStdoutWrite(JSON.stringify(msg) + '\n')
}

function sendResult(id, result) {
  sendJsonRpc({ jsonrpc: '2.0', id, result })
}

function sendError(id, code, message, data = undefined) {
  const err = { code, message }
  if (data !== undefined) err.data = data
  sendJsonRpc({ jsonrpc: '2.0', id, error: err })
}

async function handleRequest(msg) {
  if (!msg || typeof msg !== 'object') return
  const { id, method, params } = msg
  const isNotification = id === undefined || id === null

  try {
    if (method === 'initialize') {
      const clientVer = String(params?.protocolVersion || '2025-03-26')
      sendResult(id, {
        protocolVersion: clientVer,
        capabilities: {
          tools: { listChanged: false },
        },
        serverInfo: SERVER_INFO,
        instructions: SERVER_INSTRUCTIONS,
      })
      return
    }

    if (method === 'notifications/initialized' || method === 'notifications/cancelled') {
      return
    }

    if (method === 'ping') {
      if (!isNotification) sendResult(id, {})
      return
    }

    if (method === 'tools/list') {
      sendResult(id, { tools: TOOLS })
      return
    }

    if (method === 'tools/call') {
      const toolName = String(params?.name || '')
      const toolArgs = params?.arguments && typeof params.arguments === 'object' ? params.arguments : {}
      try {
        const result = await handleToolCall(toolName, toolArgs)
        sendResult(id, {
          content: [{ type: 'text', text: JSON.stringify(result, null, 2) }],
          isError: false,
        })
      } catch (e) {
        const errPayload = e?.structured && typeof e.structured === 'object'
          ? { ok: false, ...e.structured }
          : { ok: false, error: String(e?.message || e) }
        sendResult(id, {
          content: [{ type: 'text', text: JSON.stringify(errPayload, null, 2) }],
          isError: true,
        })
      }
      return
    }

    if (method === 'resources/list') {
      if (!isNotification) sendResult(id, { resources: [] })
      return
    }

    if (method === 'prompts/list') {
      if (!isNotification) sendResult(id, { prompts: [] })
      return
    }

    if (!isNotification) {
      sendError(id, -32601, `Method not found: ${method}`)
    }
  } catch (e) {
    if (!isNotification) {
      sendError(id, -32603, String(e?.message || e))
    }
  }
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity })
rl.on('line', (line) => {
  const trimmed = line.trim()
  if (!trimmed) return
  let parsed
  try {
    parsed = JSON.parse(trimmed)
  } catch (e) {
    sendError(null, -32700, 'Parse error', String(e?.message || e))
    return
  }
  handleRequest(parsed).catch((e) => logErr('Unhandled error:', e?.message || e))
})

process.on('uncaughtException', (e) => logErr('uncaughtException:', e?.stack || e))
process.on('unhandledRejection', (e) => logErr('unhandledRejection:', e?.stack || e))
