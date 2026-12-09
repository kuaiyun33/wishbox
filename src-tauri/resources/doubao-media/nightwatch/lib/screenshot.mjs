/**
 * 验证码截图裁剪。
 *
 * 全页截图在 1280×828@2x 下是 2560×1586，真正有信息的只有中间
 * 600×700 左右的验证弹窗；整页送给视觉模型既浪费 token，也会把
 * 九宫格图块缩得过小。这里只裁 iframe/弹窗区域，保留 8px 边距。
 *
 * 裁剪使用 macOS 自带的 sips（优先）或 ImageMagick；两者都不可用时
 * 原样返回全页，绝不因为裁剪失败而中断验证流程。
 */

import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { execFileSync } from 'node:child_process'

const VERIFY_IFRAME_RE = /verifycenter|captcha|verify\.zijieapi|rmc\.bytedance|verify\.bytedance/i

function pngSize(buffer) {
  if (!Buffer.isBuffer(buffer) || buffer.length < 24) return null
  if (buffer.readUInt32BE(0) !== 0x89504e47) return null
  return { width: buffer.readUInt32BE(16), height: buffer.readUInt32BE(20) }
}

function clamp(n, min, max) {
  return Math.max(min, Math.min(max, n))
}

/** 在页面里找可见的验证 iframe；找不到返回 null。 */
async function findChallengeRect(session) {
  try {
    const value = await session.evaluate(`(() => {
      const list = [...document.querySelectorAll('iframe')].map((frame) => {
        let rect
        try { rect = frame.getBoundingClientRect() } catch { return null }
        const src = String(frame.src || '')
        return {
          src,
          x: rect.x, y: rect.y, width: rect.width, height: rect.height,
          visible: Boolean(rect.width > 120 && rect.height > 120 && rect.bottom > 0 && rect.right > 0),
        }
      }).filter((item) => item && item.visible)
      const verify = list.filter((item) => ${VERIFY_IFRAME_RE.toString()}.test(item.src))
      const pick = (verify.length ? verify : list).sort((a, b) => b.width * b.height - a.width * a.height)[0]
      if (!pick) return null
      return { ...pick, viewport: { width: innerWidth, height: innerHeight }, dpr: devicePixelRatio }
    })()`)
    if (!value || typeof value !== 'object') return null
    return value
  } catch {
    return null
  }
}

function cropWithSips(input, output, rect) {
  execFileSync('/usr/bin/sips', [
    '-c', String(rect.height), String(rect.width),
    '--cropOffset', String(rect.y), String(rect.x),
    input, '--out', output,
  ], { stdio: 'ignore', timeout: 10_000 })
}

function cropWithMagick(input, output, rect) {
  execFileSync('/opt/homebrew/bin/magick', [
    input, '-crop', `${rect.width}x${rect.height}+${rect.x}+${rect.y}`, '+repage', output,
  ], { stdio: 'ignore', timeout: 10_000 })
}

/**
 * 截取当前验证弹窗。
 * @returns {Promise<{data:string, crop:object|null, error?:string}>}
 */
export async function captureChallengeShot(session, { padding = 8 } = {}) {
  const shot = await session.send('Page.captureScreenshot', { format: 'png' })
  if (!shot?.data) throw new Error('截图返回为空')
  const full = Buffer.from(shot.data, 'base64')
  const size = pngSize(full)
  const frame = await findChallengeRect(session)
  if (!size || !frame || !frame.width || !frame.height) {
    return { data: shot.data, crop: null, error: '未找到可见验证弹窗，保留全页截图' }
  }

  // 页面坐标是 CSS px；截图是设备像素（通常 @2x），按实际尺寸换算。
  const sx = size.width / Math.max(1, frame.viewport?.width || size.width)
  const sy = size.height / Math.max(1, frame.viewport?.height || size.height)
  const pad = Math.max(0, Number(padding) || 0)
  const left = clamp(Math.round((frame.x - pad) * sx), 0, size.width - 1)
  const top = clamp(Math.round((frame.y - pad) * sy), 0, size.height - 1)
  const right = clamp(Math.round((frame.x + frame.width + pad) * sx), left + 1, size.width)
  const bottom = clamp(Math.round((frame.y + frame.height + pad) * sy), top + 1, size.height)
  const rect = { x: left, y: top, width: right - left, height: bottom - top }
  const cropRatio = (rect.width * rect.height) / (size.width * size.height)
  if (cropRatio > 0.92) {
    return { data: shot.data, crop: { ...rect, ratio: Number(cropRatio.toFixed(3)), skipped: true }, error: '弹窗接近全页，跳过裁剪' }
  }

  const stamp = `${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`
  const input = path.join(os.tmpdir(), `wishbox-shot-${stamp}.png`)
  const output = path.join(os.tmpdir(), `wishbox-shot-${stamp}-crop.png`)
  try {
    fs.writeFileSync(input, full)
    let cropped = false
    try {
      cropWithSips(input, output, rect)
      cropped = fs.existsSync(output) && fs.statSync(output).size > 0
    } catch {}
    if (!cropped) {
      try {
        cropWithMagick(input, output, rect)
        cropped = fs.existsSync(output) && fs.statSync(output).size > 0
      } catch {}
    }
    if (!cropped) {
      return { data: shot.data, crop: { ...rect, ratio: Number(cropRatio.toFixed(3)) }, error: '裁剪工具不可用，保留全页截图' }
    }
    const data = fs.readFileSync(output).toString('base64')
    return {
      data,
      crop: {
        ...rect,
        source: { width: size.width, height: size.height },
        viewport: frame.viewport || null,
        ratio: Number(cropRatio.toFixed(3)),
      },
    }
  } finally {
    try { fs.unlinkSync(input) } catch {}
    try { fs.unlinkSync(output) } catch {}
  }
}
