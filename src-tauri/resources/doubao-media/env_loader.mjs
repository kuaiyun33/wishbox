import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))

/** 引擎脚本所在目录。 */
export const ENGINE_ROOT = __dirname
/** 兼容旧字段：默认作为相对路径兜底的工作目录。 */
export const WORKSPACE_ROOT = __dirname

/**
 * 解析 Wishbox 独立的豆包媒体网关数据目录：
 * - 优先使用环境变量 `DOUBAO_MEDIA_DATA_DIR`
 * - macOS 默认：`~/Library/Application Support/app.wishbox.desktop/doubao-media`
 * - 其他系统回退：`~/.wishbox/doubao-media`
 */
export function getDataDir() {
  const override = String(process.env.DOUBAO_MEDIA_DATA_DIR || '').trim()
  if (override) return path.resolve(override)
  const home = os.homedir() || process.env.HOME || process.cwd()
  if (process.platform === 'darwin') {
    return path.join(home, 'Library', 'Application Support', 'app.wishbox.desktop', 'doubao-media')
  }
  return path.join(home, '.wishbox', 'doubao-media')
}

/** 独立隔离浏览器 Profile 目录（绝不触碰用户日常浏览器或个人豆包数据）。 */
export function getProfileDir() {
  const override = String(process.env.DOUBAO_PROFILE_DIR || '').trim()
  if (override) return path.resolve(override)
  return path.join(getDataDir(), 'chrome-profile')
}

export function getEnvFilePath() {
  return path.join(getDataDir(), '.env.local')
}

let cachedFileEnv = null
let cachedFileMtimeMs = -1

/**
 * 读取数据目录下的 `.env.local`（按 mtime 自动热重载）。
 */
export function loadLocalEnv(forceReload = false) {
  const envPath = getEnvFilePath()
  if (!fs.existsSync(envPath)) {
    cachedFileEnv = {}
    cachedFileMtimeMs = -1
    return cachedFileEnv
  }
  let mtimeMs = -1
  try {
    mtimeMs = fs.statSync(envPath).mtimeMs
  } catch {
    mtimeMs = -1
  }
  if (!forceReload && cachedFileEnv && mtimeMs === cachedFileMtimeMs) {
    return cachedFileEnv
  }
  const out = {}
  const raw = fs.readFileSync(envPath, 'utf8')
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim()
    if (!trimmed || trimmed.startsWith('#')) continue
    const eq = trimmed.indexOf('=')
    if (eq <= 0) continue
    const k = trimmed.slice(0, eq).trim()
    let v = trimmed.slice(eq + 1).trim()
    if ((v.startsWith('"') && v.endsWith('"')) || (v.startsWith("'") && v.endsWith("'"))) {
      v = v.slice(1, -1)
    }
    out[k] = v
  }
  cachedFileEnv = out
  cachedFileMtimeMs = mtimeMs
  return out
}

export function getEnv(key, fallback = '') {
  const fileEnv = loadLocalEnv()
  if (fileEnv[key] !== undefined && String(fileEnv[key]).trim() !== '') {
    return String(fileEnv[key]).trim()
  }
  if (process.env[key] !== undefined && String(process.env[key]).trim() !== '') {
    return String(process.env[key]).trim()
  }
  return fallback
}

export function maskSecret(val) {
  if (!val) return ''
  const s = String(val)
  if (s.length <= 10) return '****'
  return `${s.slice(0, 6)}****${s.slice(-5)}`
}

/**
 * 解析本机「随心百宝.app」路径（用于 macOS 下唤醒内置 WKWebView 工位，不碰系统 Chrome）。
 */
export function resolveWishboxAppPath() {
  const override = getEnv('WISHBOX_APP_BUNDLE', '')
  if (override && fs.existsSync(override)) return override

  if (process.platform === 'darwin') {
    // 若当前脚本就在随心百宝.app 包内，向上定位 .app 根目录
    let cur = __dirname
    for (let i = 0; i < 8; i++) {
      if (cur.endsWith('.app') && !cur.includes('/target/') && fs.existsSync(cur)) {
        return cur
      }
      const parent = path.dirname(cur)
      if (parent === cur) break
      cur = parent
    }
    const candidates = [
      '/Applications/随心百宝.app',
      path.join(os.homedir(), 'Applications/随心百宝.app'),
    ]
    for (const p of candidates) {
      if (fs.existsSync(p)) return p
    }
  }
  return ''
}

/**
 * 查找外部 Chromium 系浏览器路径。
 *
 * macOS 默认使用随心百宝内置原生 WKWebView（0 MB、零 Dock 占用），因此除非用户显式配置了
 * `DOUBAO_BROWSER_BIN` / `DOUBAO_APP_EXE`（且不为 `embedded`）或传入 `allowSystemFallback: true`，
 * 否则返回空字符串，严禁后台静默拉起 `/Applications/Google Chrome.app` 抢占程序坞图标。
 */
export function resolveBrowserExe({ allowSystemFallback = false } = {}) {
  const rawEnvExe = (getEnv('DOUBAO_BROWSER_BIN', '') || getEnv('DOUBAO_APP_EXE', '')).trim()
  if (rawEnvExe && rawEnvExe.toLowerCase() !== 'embedded' && fs.existsSync(rawEnvExe)) {
    return rawEnvExe
  }

  if (process.platform === 'darwin') {
    if (!allowSystemFallback) return ''
    const candidates = [
      '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
      '/Applications/Brave Browser.app/Contents/MacOS/Brave Browser',
      '/Applications/Chromium.app/Contents/MacOS/Chromium',
      '/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary',
      path.join(os.homedir(), 'Applications/Google Chrome.app/Contents/MacOS/Google Chrome'),
      path.join(os.homedir(), 'Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge'),
    ]
    for (const p of candidates) {
      if (fs.existsSync(p)) return p
    }
    return ''
  }

  const localApp = process.env.LOCALAPPDATA || ''
  const winCandidates = [
    localApp ? path.join(localApp, 'Doubao', 'Application', 'app', 'Doubao.exe') : '',
    'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
    'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
  ].filter(Boolean)
  for (const p of winCandidates) {
    if (fs.existsSync(p)) return p
  }
  return winCandidates[0] || ''
}

/** 解析本机 Python 3 可执行路径。 */
export function resolvePythonBin() {
  const override = getEnv('DOUBAO_PYTHON_BIN', '')
  if (override && fs.existsSync(override)) return override

  const candidates = [
    '/opt/homebrew/bin/python3',
    '/usr/local/bin/python3',
    '/usr/bin/python3',
  ]
  for (const p of candidates) {
    if (fs.existsSync(p)) return p
  }
  return process.platform === 'win32' ? 'python' : 'python3'
}

let cachedFfmpegBin = undefined

/**
 * 自动探测本机 FFmpeg 可执行文件（系统 PATH / Homebrew / Python imageio_ffmpeg）。
 * 找不到时返回空字符串，由上层走 macOS 原生 afconvert 或直出降级逻辑。
 */
export function resolveFfmpegBin(forceRefresh = false) {
  if (!forceRefresh && cachedFfmpegBin !== undefined) return cachedFfmpegBin

  const override = getEnv('FFMPEG_BIN', '')
  if (override && fs.existsSync(override)) {
    cachedFfmpegBin = override
    return cachedFfmpegBin
  }

  const staticPaths = [
    '/opt/homebrew/bin/ffmpeg',
    '/usr/local/bin/ffmpeg',
    '/usr/bin/ffmpeg',
  ]
  for (const p of staticPaths) {
    if (fs.existsSync(p)) {
      cachedFfmpegBin = p
      return cachedFfmpegBin
    }
  }

  try {
    const found = execFileSync('which', ['ffmpeg'], { encoding: 'utf8', timeout: 2500 }).trim()
    if (found && fs.existsSync(found)) {
      cachedFfmpegBin = found
      return cachedFfmpegBin
    }
  } catch {
    // 忽略未安装
  }

  try {
    const py = resolvePythonBin()
    const found = execFileSync(py, ['-c', 'import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())'], {
      encoding: 'utf8',
      timeout: 4000,
    }).trim()
    if (found && fs.existsSync(found)) {
      cachedFfmpegBin = found
      return cachedFfmpegBin
    }
  } catch {
    // 忽略未安装 imageio_ffmpeg
  }

  cachedFfmpegBin = ''
  return ''
}

/** 使用 ffmpeg -i 探测音频时长，失败时退回简单 WAV/文件估算。 */
export function probeAudioDurationSec(filePath) {
  const ffmpeg = resolveFfmpegBin()
  if (ffmpeg) {
    try {
      const proc = execFileSync(ffmpeg, ['-i', filePath], {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'pipe'],
        timeout: 10000,
      })
      void proc
    } catch (e) {
      const stderr = String(e?.stderr || '')
      const m = stderr.match(/Duration:\s*(\d+):(\d+):([\d.]+)/)
      if (m) {
        return Number((Number(m[1]) * 3600 + Number(m[2]) * 60 + Number(m[3])).toFixed(3))
      }
    }
  }
  // 纯 WAV 头解析（零外部依赖）
  try {
    const buf = fs.readFileSync(filePath)
    if (buf.length >= 44 && buf.toString('ascii', 0, 4) === 'RIFF' && buf.toString('ascii', 8, 12) === 'WAVE') {
      const byteRate = buf.readUInt32LE(28)
      if (byteRate > 0) {
        // 寻找 data chunk
        let offset = 12
        while (offset + 8 <= buf.length) {
          const id = buf.toString('ascii', offset, offset + 4)
          const size = buf.readUInt32LE(offset + 4)
          if (id === 'data') {
            return Number((size / byteRate).toFixed(3))
          }
          offset += 8 + size + (size % 2)
        }
      }
    }
  } catch {
    // 忽略
  }
  // macOS afinfo 兜底（支持 mp3/m4a/wav/aac）
  if (process.platform === 'darwin' && fs.existsSync('/usr/bin/afinfo')) {
    try {
      const out = execFileSync('/usr/bin/afinfo', [filePath], { encoding: 'utf8', timeout: 5000 })
      const m = out.match(/estimated duration:\s*([\d.]+)\s*sec/i)
      if (m) return Number(Number(m[1]).toFixed(3))
    } catch {
      // 忽略
    }
  }
  return 0
}

/**
 * 跨平台音频后处理（优先 ffmpeg；无 ffmpeg 时在 macOS 自动降级到 afconvert 或原格式直出，确保零崩溃）。
 */
export function postprocessAudioCrossPlatform(
  srcAudio,
  dstAudio,
  { lufs = -14, loopCrossfadeSec = 0, trimSec = 0, trimSilence = false } = {}
) {
  fs.mkdirSync(path.dirname(dstAudio), { recursive: true })
  const ext = path.extname(dstAudio).toLowerCase()
  const ffmpeg = resolveFfmpegBin()
  const rawDur = probeAudioDurationSec(srcAudio)

  if (ffmpeg) {
    let workIn = srcAudio
    let tmpLoop = null
    try {
      if (loopCrossfadeSec > 0.2 && rawDur > loopCrossfadeSec * 3.0) {
        tmpLoop = `${srcAudio}.loop.wav`
        const keep = Number((rawDur - loopCrossfadeSec).toFixed(3))
        const fc =
          `[0:a]atrim=0:${keep},asetpts=PTS-STARTPTS[main];` +
          `[0:a]atrim=${keep}:${rawDur},asetpts=PTS-STARTPTS[tail];` +
          `[tail][main]acrossfade=d=${loopCrossfadeSec}:c1=tri:c2=tri[out]`
        execFileSync(
          ffmpeg,
          ['-y', '-i', srcAudio, '-filter_complex', fc, '-map', '[out]', '-ac', '2', '-ar', '44100', '-c:a', 'pcm_s16le', tmpLoop],
          { stdio: 'ignore', timeout: 120000 }
        )
        workIn = tmpLoop
      }

      const afChain = []
      if (trimSilence) {
        afChain.push('silenceremove=start_periods=1:start_silence=0.04:start_threshold=-48dB')
      }
      if (lufs < 0) {
        afChain.push(`loudnorm=I=${lufs}:TP=-1.0:LRA=9`)
      }

      const args = ['-y', '-i', workIn, '-vn', '-ac', '2', '-ar', '44100']
      if (trimSec > 0) args.push('-t', String(trimSec))
      if (afChain.length) args.push('-af', afChain.join(','))

      if (ext === '.wav') {
        args.push('-c:a', 'pcm_s16le', dstAudio)
      } else if (ext === '.ogg') {
        args.push('-c:a', 'libvorbis', '-q:a', '6', dstAudio)
      } else {
        args.push('-c:a', 'libmp3lame', '-b:a', '192k', dstAudio)
      }
      execFileSync(ffmpeg, args, { stdio: 'ignore', timeout: 120000 })
    } finally {
      if (tmpLoop && fs.existsSync(tmpLoop)) {
        try { fs.rmSync(tmpLoop, { force: true }) } catch {}
      }
    }
    const finalDur = probeAudioDurationSec(dstAudio)
    return {
      file: dstAudio,
      bytes: fs.statSync(dstAudio).size,
      durationSec: finalDur,
      rawDurationSec: rawDur,
      sampleRate: 44100,
      channels: 2,
      engine: 'ffmpeg',
    }
  }

  // 无 ffmpeg 时的 macOS 原生优雅降级（afconvert 转 WAV 或直出原文件）
  const srcExt = path.extname(srcAudio).toLowerCase()
  let actualDst = dstAudio
  let warning = ''

  if (ext === '.wav' && process.platform === 'darwin' && fs.existsSync('/usr/bin/afconvert')) {
    execFileSync('/usr/bin/afconvert', ['-f', 'WAVE', '-d', 'LEI16@44100', '-c', '2', srcAudio, actualDst], {
      stdio: 'ignore',
      timeout: 60000,
    })
    warning = '本机未检测到 ffmpeg，已使用 macOS 原生 afconvert 转码为 44.1kHz 立体声 WAV（跳过 LUFS 归一化与无缝循环）。'
  } else if (ext === srcExt || (ext === '.mp3' && srcExt === '.mp3') || (ext === '.wav' && srcExt === '.wav')) {
    fs.copyFileSync(srcAudio, actualDst)
    warning = '本机未检测到 ffmpeg，已直接保存原始高清音频（安装 ffmpeg 后自动开启响度归一化与无缝循环）。'
  } else if (process.platform === 'darwin' && fs.existsSync('/usr/bin/afconvert')) {
    actualDst = dstAudio.replace(/\.\w+$/, '.wav')
    execFileSync('/usr/bin/afconvert', ['-f', 'WAVE', '-d', 'LEI16@44100', '-c', '2', srcAudio, actualDst], {
      stdio: 'ignore',
      timeout: 60000,
    })
    warning = `本机未检测到 ffmpeg，无法编码 ${ext}，已自动使用 macOS 原生 afconvert 导出为 WAV：${path.basename(actualDst)}。`
  } else {
    actualDst = srcExt ? dstAudio.replace(/\.\w+$/, srcExt) : dstAudio
    fs.copyFileSync(srcAudio, actualDst)
    warning = `本机未检测到 ffmpeg，已保存原始音频格式（${srcExt || 'raw'}）。`
  }

  const finalDur = probeAudioDurationSec(actualDst)
  return {
    file: actualDst,
    bytes: fs.statSync(actualDst).size,
    durationSec: finalDur || rawDur,
    rawDurationSec: rawDur,
    sampleRate: 44100,
    channels: 2,
    engine: 'native-fallback',
    warning,
  }
}
