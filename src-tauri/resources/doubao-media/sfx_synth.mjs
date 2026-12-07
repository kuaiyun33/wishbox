#!/usr/bin/env node
/**
 * 随心百宝 · 本地物理建模与合成器 SFX 引擎（纯零依赖 Node.js 实现）
 *
 * 特性：
 * - 1:1 复刻 WonderBox Atelier 15 套盲盒/UI 物理建模拟音配方，不依赖 Python/numpy/scipy
 * - 内置二阶 Biquad Butterworth 低通/高通/带通级联滤波器、Schroeder 立体声混响与峰值归一化
 * - 默认毫秒级输出 44.1kHz 16-bit 立体声 .wav；若本机安装 ffmpeg 且指定 .ogg/.mp3 则自动转码
 */
import fs from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { resolveFfmpegBin } from './env_loader.mjs'

export const SR = 44100

/** 确定性伪随机数生成器（Mulberry32 + Box-Muller 标准正态分布）。 */
function createRng(seed = 42) {
  let state = (Number(seed) >>> 0) || 42
  const next = () => {
    state = (state + 0x6d2b79f5) >>> 0
    let t = Math.imul(state ^ (state >>> 15), 1 | state)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
  let spare = null
  return {
    uniform(lo = 0, hi = 1) {
      return lo + (hi - lo) * next()
    },
    choice(arr) {
      return arr[Math.floor(next() * arr.length) % arr.length]
    },
    normal() {
      if (spare !== null) {
        const v = spare
        spare = null
        return v
      }
      let u = 0
      let v = 0
      while (u <= 1e-12) u = next()
      while (v <= 1e-12) v = next()
      const mag = Math.sqrt(-2.0 * Math.log(u))
      spare = mag * Math.sin(2.0 * Math.PI * v)
      return mag * Math.cos(2.0 * Math.PI * v)
    },
    standardNormal(n) {
      const out = new Float64Array(n)
      for (let i = 0; i < n; i++) out[i] = this.normal()
      return out
    },
  }
}

function makeStereo(n) {
  return { l: new Float64Array(n), r: new Float64Array(n), length: n }
}

function panStereo(mono, pan = 0) {
  const clamped = Math.max(-1, Math.min(1, pan))
  const angle = (clamped + 1) * (Math.PI / 4)
  const gl = Math.cos(angle)
  const gr = Math.sin(angle)
  const n = mono.length
  const out = makeStereo(n)
  for (let i = 0; i < n; i++) {
    out.l[i] = mono[i] * gl
    out.r[i] = mono[i] * gr
  }
  return out
}

function mixAt(canvas, clip, offsetSec) {
  const start = Math.max(0, Math.floor(offsetSec * SR))
  const end = Math.min(canvas.length, start + clip.length)
  for (let i = start; i < end; i++) {
    const j = i - start
    canvas.l[i] += clip.l[j]
    canvas.r[i] += clip.r[j]
  }
}

function addStereoInPlace(target, add) {
  const n = Math.min(target.length, add.length)
  for (let i = 0; i < n; i++) {
    target.l[i] += add.l[i]
    target.r[i] += add.r[i]
  }
  return target
}

/** 标准 RBJ 二阶 Biquad 滤波器。 */
function biquadCoeffs(kind, freqHz, q = Math.SQRT1_2) {
  const nyq = SR * 0.5
  const fc = Math.max(20, Math.min(nyq - 200, freqHz))
  const w0 = (2 * Math.PI * fc) / SR
  const cosW0 = Math.cos(w0)
  const sinW0 = Math.sin(w0)
  const alpha = sinW0 / (2 * Math.max(0.05, q))

  let b0, b1, b2, a0, a1, a2
  if (kind === 'lowpass') {
    b0 = (1 - cosW0) / 2
    b1 = 1 - cosW0
    b2 = (1 - cosW0) / 2
    a0 = 1 + alpha
    a1 = -2 * cosW0
    a2 = 1 - alpha
  } else if (kind === 'highpass') {
    b0 = (1 + cosW0) / 2
    b1 = -(1 + cosW0)
    b2 = (1 + cosW0) / 2
    a0 = 1 + alpha
    a1 = -2 * cosW0
    a2 = 1 - alpha
  } else {
    // bandpass (constant 0 dB peak gain)
    b0 = alpha
    b1 = 0
    b2 = -alpha
    a0 = 1 + alpha
    a1 = -2 * cosW0
    a2 = 1 - alpha
  }
  return {
    b0: b0 / a0,
    b1: b1 / a0,
    b2: b2 / a0,
    a1: a1 / a0,
    a2: a2 / a0,
  }
}

function applyBiquad(x, c) {
  const n = x.length
  const y = new Float64Array(n)
  let x1 = 0, x2 = 0, y1 = 0, y2 = 0
  const { b0, b1, b2, a1, a2 } = c
  for (let i = 0; i < n; i++) {
    const x0 = x[i]
    const y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
    y[i] = y0
    x2 = x1
    x1 = x0
    y2 = y1
    y1 = y0
  }
  return y
}

/** 模拟 scipy.signal.butter 级联滤波（lowpass / highpass / bandpass）。 */
function butterFilter(x, kind, cutoff, order = 4) {
  const passes = Math.max(1, Math.round(order / 2))
  let cur = x
  if (kind === 'bandpass' && Array.isArray(cutoff)) {
    const lo = Math.max(20, Math.min(SR * 0.45, cutoff[0]))
    const hi = Math.max(lo + 40, Math.min(SR * 0.48, cutoff[1]))
    const cHp = biquadCoeffs('highpass', lo, Math.SQRT1_2)
    const cLp = biquadCoeffs('lowpass', hi, Math.SQRT1_2)
    for (let p = 0; p < passes; p++) {
      cur = applyBiquad(cur, cHp)
      cur = applyBiquad(cur, cLp)
    }
    return cur
  }
  const c = biquadCoeffs(kind, Number(cutoff), Math.SQRT1_2)
  for (let p = 0; p < passes; p++) {
    cur = applyBiquad(cur, c)
  }
  return cur
}

/** Schroeder 立体声梳状混响（与原 Python 版一致）。 */
function schroederReverb(stereo, wet = 0.22, decay = 0.55) {
  if (wet <= 0) return stereo
  const n = stereo.length
  const pad = Math.floor(SR * 0.85)
  const total = n + pad
  const out = makeStereo(total)
  const combDelays = [
    [1116, 1188, 1277, 1356],
    [1139, 1211, 1300, 1379],
  ]

  for (let ch = 0; ch < 2; ch++) {
    const src = ch === 0 ? stereo.l : stereo.r
    const buf = new Float64Array(total)
    buf.set(src)
    const acc = new Float64Array(total)
    const delays = combDelays[ch]
    for (const d of delays) {
      const g = decay * Math.pow(0.94, d / 1200)
      const y = new Float64Array(total)
      for (let i = d; i < total; i++) {
        y[i] = buf[i - d] + g * y[i - d]
      }
      for (let i = 0; i < total; i++) acc[i] += y[i]
    }
    const inv = 1 / delays.length
    for (let i = 0; i < total; i++) acc[i] *= inv
    const damped = butterFilter(acc, 'lowpass', 6500, 2)
    const dst = ch === 0 ? out.l : out.r
    for (let i = 0; i < total; i++) {
      dst[i] = buf[i] * (1 - wet) + damped[i] * wet
    }
  }
  return out
}

function bellNote(freq, dur, { amp = 0.5, brightness = 1.0, attack = 0.004, decayRate = 4.2, pan = 0.0 } = {}) {
  const n = Math.max(1, Math.floor(SR * dur))
  const mono = new Float64Array(n)
  const partials = [
    [1.0, 1.0, 1.0],
    [2.0, 0.36 * brightness, 1.6],
    [3.0, 0.16 * brightness, 2.3],
    [4.02, 0.09 * brightness, 3.1],
    [5.43, 0.04 * brightness, 4.4],
  ]
  const invAtk = 1 / Math.max(attack, 1e-4)
  for (let i = 0; i < n; i++) {
    const t = i / SR
    let s = 0
    for (const [mult, w, dr] of partials) {
      if (freq * mult < SR * 0.45) {
        s += w * Math.sin(2 * Math.PI * freq * mult * t) * Math.exp(-decayRate * dr * t)
      }
    }
    const env = Math.min(1, t * invAtk) * Math.exp(-0.4 * t)
    mono[i] = s * env * amp
  }
  return panStereo(mono, pan)
}

function marimbaNote(freq, dur, { amp = 0.55, pan = 0.0 } = {}) {
  const n = Math.max(1, Math.floor(SR * dur))
  const mono = new Float64Array(n)
  for (let i = 0; i < n; i++) {
    const t = i / SR
    const s =
      Math.sin(2 * Math.PI * freq * t) * Math.exp(-6.5 * t) +
      0.28 * Math.sin(2 * Math.PI * freq * 3.98 * t) * Math.exp(-22.0 * t) +
      0.08 * Math.sin(2 * Math.PI * freq * 9.2 * t) * Math.exp(-48.0 * t)
    const env = Math.min(1, t / 0.0025)
    mono[i] = s * env * amp
  }
  return panStereo(mono, pan)
}

function midiToHz(m) {
  return 440 * Math.pow(2, (m - 69) / 12)
}

// ---------------- 15 套内置物理建模配方 ----------------

function synthUiClick(rng, pitchMul, durMul) {
  const n = Math.max(1, Math.floor(SR * 0.065 * durMul))
  const mono = new Float64Array(n)
  const click = butterFilter(rng.standardNormal(n), 'bandpass', [2200 * pitchMul, 6800 * pitchMul], 3)
  let phase = 0
  for (let i = 0; i < n; i++) {
    const t = i / SR
    const f = (980 * Math.exp(-38 * t) + 290) * pitchMul
    phase += (2 * Math.PI * f) / SR
    const body = Math.sin(phase) * Math.exp(-52 * t) * 0.72
    mono[i] = body + click[i] * Math.exp(-240 * t) * 0.35
  }
  return panStereo(mono, 0)
}

function synthUiHover(rng, pitchMul, durMul) {
  const n = Math.max(1, Math.floor(SR * 0.032 * durMul))
  const air = butterFilter(rng.standardNormal(n), 'highpass', 4500, 2)
  const mono = new Float64Array(n)
  for (let i = 0; i < n; i++) {
    const t = i / SR
    mono[i] = Math.sin(2 * Math.PI * 1450 * pitchMul * t) * Math.exp(-120 * t) * 0.25 + air[i] * Math.exp(-190 * t) * 0.12
  }
  return panStereo(mono, 0)
}

function synthBoxShake(rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 0.68 * durMul)))
  const hits = [
    [0.03, 0.85, -0.35, 1.0],
    [0.09, 0.45, -0.15, 1.18],
    [0.22, 0.95, 0.38, 0.94],
    [0.28, 0.5, 0.18, 1.12],
    [0.41, 0.88, -0.3, 1.02],
    [0.47, 0.42, -0.1, 1.24],
    [0.56, 0.32, 0.15, 1.15],
  ]
  for (const [off, amp, pan, p] of hits) {
    const jitter = rng.uniform(-0.008, 0.008)
    const hn = Math.floor(SR * 0.09)
    const clack = butterFilter(rng.standardNormal(hn), 'bandpass', [750 * p * pitchMul, 2400 * p * pitchMul], 3)
    const rustle = butterFilter(rng.standardNormal(hn), 'bandpass', [3500, 8500], 2)
    const mono = new Float64Array(hn)
    let phase = 0
    for (let i = 0; i < hn; i++) {
      const t = i / SR
      const fBox = 240 * p * pitchMul * Math.exp(-18 * t) + 125 * p * pitchMul
      phase += (2 * Math.PI * fBox) / SR
      const thud = Math.sin(phase) * Math.exp(-42 * t) * 0.55
      mono[i] = (thud + clack[i] * Math.exp(-95 * t) * 0.65 + rustle[i] * Math.exp(-55 * t) * 0.16) * amp
    }
    mixAt(canvas, panStereo(mono, pan), (off + jitter) * durMul)
  }
  return schroederReverb(canvas, 0.08, 0.25)
}

function synthBoxTear(rng, pitchMul, durMul) {
  const dur = 0.56 * durMul
  const n = Math.max(1, Math.floor(SR * dur))
  const canvas = makeStereo(n)
  const bedRaw = butterFilter(rng.standardNormal(n), 'bandpass', [900 * pitchMul, 5200 * pitchMul], 3)
  const bed = new Float64Array(n)
  for (let i = 0; i < n; i++) {
    const t = i / SR
    const frac = Math.min(1, Math.max(0, t / (dur * 0.92)))
    bed[i] = bedRaw[i] * Math.pow(Math.sin(Math.PI * frac), 0.7) * 0.34
  }
  addStereoInPlace(canvas, panStereo(bed, 0))

  const teeth = 26
  for (let idx = 0; idx < teeth; idx++) {
    const frac = idx / Math.max(1, teeth - 1)
    const off = (0.02 + 0.44 * Math.pow(frac, 0.92) + rng.uniform(-0.004, 0.004)) * durMul
    const tn = Math.floor(SR * 0.028)
    const snap = butterFilter(rng.standardNormal(tn), 'bandpass', [1400 * pitchMul, 6800 * pitchMul], 3)
    const mono = new Float64Array(tn)
    const gain = 0.42 + 0.38 * Math.sin(Math.PI * frac)
    for (let i = 0; i < tn; i++) {
      const tt = i / SR
      const s = snap[i] * Math.exp(-180 * tt) * gain
      const card = Math.sin(2 * Math.PI * (380 + 180 * frac) * pitchMul * tt) * Math.exp(-150 * tt) * 0.18
      mono[i] = s + card
    }
    mixAt(canvas, panStereo(mono, -0.35 + 0.7 * frac), off)
  }

  const en = Math.floor(SR * 0.075)
  const popNoise = butterFilter(rng.standardNormal(en), 'bandpass', [1800, 7500], 3)
  const popMono = new Float64Array(en)
  for (let i = 0; i < en; i++) {
    const et = i / SR
    popMono[i] =
      Math.sin(2 * Math.PI * (520 * pitchMul * Math.exp(-26 * et) + 180) * et) * Math.exp(-48 * et) * 0.45 +
      popNoise[i] * Math.exp(-90 * et) * 0.48
  }
  mixAt(canvas, panStereo(popMono, 0.35), 0.46 * durMul)
  return schroederReverb(canvas, 0.07, 0.22)
}

function synthBagCrinkle(rng, pitchMul, durMul) {
  const dur = 0.62 * durMul
  const n = Math.max(1, Math.floor(SR * dur))
  const canvas = makeStereo(n)
  const foilRaw = butterFilter(rng.standardNormal(n), 'bandpass', [3200 * pitchMul, 11800], 3)
  const foil = new Float64Array(n)
  for (let i = 0; i < n; i++) {
    const t = i / SR
    const env = Math.min(1, t / 0.04) * Math.exp(-3.8 * Math.max(0, t - 0.14))
    foil[i] = foilRaw[i] * env * 0.45
  }
  addStereoInPlace(canvas, panStereo(foil, 0))

  for (let k = 0; k < 34; k++) {
    const off = rng.uniform(0.01, 0.52) * durMul
    const cn = Math.max(1, Math.floor(SR * rng.uniform(0.012, 0.032)))
    const lo = rng.uniform(2800, 5600)
    const hi = Math.min(14500, lo + rng.uniform(2500, 5500))
    const crRaw = butterFilter(rng.standardNormal(cn), 'bandpass', [lo, hi], 2)
    const amp = rng.uniform(0.25, 0.65)
    const cr = new Float64Array(cn)
    for (let i = 0; i < cn; i++) {
      cr[i] = crRaw[i] * Math.exp(-210 * (i / SR)) * amp
    }
    mixAt(canvas, panStereo(cr, rng.uniform(-0.5, 0.5)), off)
  }
  return canvas
}

function synthBoxOpenPop(rng, pitchMul, durMul) {
  const dur = 0.28 * durMul
  const n = Math.max(1, Math.floor(SR * dur))
  const air = butterFilter(rng.standardNormal(n), 'bandpass', [1600, 6200], 2)
  const mono = new Float64Array(n)
  let phase = 0
  for (let i = 0; i < n; i++) {
    const t = i / SR
    const f = (210 + 620 * (1 - Math.exp(-24 * t))) * pitchMul
    phase += (2 * Math.PI * f) / SR
    const pop = Math.sin(phase) * Math.min(1, t / 0.005) * Math.exp(-24 * t) * 0.78
    mono[i] = pop + air[i] * Math.exp(-65 * t) * 0.25
  }
  const spark = bellNote(1567.98 * pitchMul, dur, { amp: 0.22, decayRate: 10.0, pan: 0.1 })
  return schroederReverb(addStereoInPlace(panStereo(mono, 0), spark), 0.15, 0.35)
}

function synthToyLand(rng, pitchMul, durMul) {
  const dur = 0.22 * durMul
  const n = Math.max(1, Math.floor(SR * dur))
  const wood = butterFilter(rng.standardNormal(n), 'bandpass', [420, 1450], 3)
  const mono = new Float64Array(n)
  let phase = 0
  for (let i = 0; i < n; i++) {
    const t = i / SR
    const f = (165 * Math.exp(-32 * t) + 64) * pitchMul
    phase += (2 * Math.PI * f) / SR
    const thud = Math.sin(phase) * Math.exp(-28 * t) * 0.75
    const tap = Math.sin(2 * Math.PI * 1180 * pitchMul * t) * Math.exp(-110 * t) * 0.22
    mono[i] = thud + tap + wood[i] * Math.exp(-85 * t) * 0.35
  }
  return schroederReverb(panStereo(mono, 0), 0.1, 0.28)
}

function synthCoinGet(_rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 0.48 * durMul)))
  mixAt(canvas, bellNote(987.77 * pitchMul, 0.24 * durMul, { amp: 0.52, brightness: 1.25, decayRate: 9.0, pan: -0.12 }), 0)
  mixAt(canvas, bellNote(1318.51 * pitchMul, 0.38 * durMul, { amp: 0.62, brightness: 1.35, decayRate: 6.5, pan: 0.12 }), 0.075 * durMul)
  return schroederReverb(canvas, 0.22, 0.45)
}

function synthRarityCommon(_rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 0.72 * durMul)))
  const notes = [72, 76, 79]
  notes.forEach((m, idx) => {
    mixAt(canvas, marimbaNote(midiToHz(m) * pitchMul, 0.45 * durMul, { amp: 0.52, pan: (idx - 1) * 0.22 }), idx * 0.075 * durMul)
  })
  return schroederReverb(canvas, 0.2, 0.4)
}

function synthRarityRare(_rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 1.15 * durMul)))
  const notes = [72, 76, 79, 83, 84]
  notes.forEach((m, idx) => {
    mixAt(
      canvas,
      bellNote(midiToHz(m) * pitchMul, 0.75 * durMul, { amp: 0.42, brightness: 1.15, decayRate: 4.5, pan: -0.35 + 0.175 * idx }),
      idx * 0.075 * durMul
    )
  })
  return schroederReverb(canvas, 0.28, 0.55)
}

function synthRaritySr(rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 1.65 * durMul)))
  const sn = Math.max(2, Math.floor(SR * 0.45 * durMul))
  const swRaw = butterFilter(rng.standardNormal(sn), 'bandpass', [1800, 7200], 2)
  const sw = new Float64Array(sn)
  const tEnd = Math.max((sn - 1) / SR, 1e-4)
  for (let i = 0; i < sn; i++) {
    const t = i / SR
    sw[i] = swRaw[i] * Math.pow(t / tEnd, 1.6) * Math.exp(-3.0 * t) * 0.22
  }
  mixAt(canvas, panStereo(sw, 0), 0)
  const notes = [69, 72, 76, 79, 83, 86, 88]
  notes.forEach((m, idx) => {
    mixAt(
      canvas,
      bellNote(midiToHz(m) * pitchMul, 1.1 * durMul, { amp: 0.38, brightness: 1.3, decayRate: 3.4, pan: -0.45 + idx * 0.15 }),
      (0.06 + idx * 0.07) * durMul
    )
  })
  return schroederReverb(canvas, 0.34, 0.62)
}

function synthRaritySecret(rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 2.6 * durMul)))
  const wn = Math.max(2, Math.floor(SR * 0.55 * durMul))
  const wRaw = butterFilter(rng.standardNormal(wn), 'bandpass', [1200, 8200], 2)
  const whoosh = new Float64Array(wn)
  const wtEnd = Math.max((wn - 1) / SR, 1e-4)
  for (let i = 0; i < wn; i++) {
    const wt = i / SR
    whoosh[i] = wRaw[i] * Math.pow(wt / wtEnd, 2.0) * Math.exp(-2.8 * wt) * 0.28
  }
  mixAt(canvas, panStereo(whoosh, 0), 0)

  const rise = [72, 74, 76, 79, 81, 84, 86, 88, 91, 96]
  rise.forEach((m, idx) => {
    const pan = -0.55 + 1.1 * (idx / (rise.length - 1))
    mixAt(
      canvas,
      bellNote(midiToHz(m) * pitchMul, 1.25 * durMul, { amp: 0.3, brightness: 1.45, decayRate: 3.2, pan }),
      (0.08 + idx * 0.048) * durMul
    )
  })

  const chordOff = 0.56 * durMul
  const chordNotes = [60, 67, 71, 74, 76, 79, 84]
  const pn = Math.max(1, Math.floor(SR * 1.85 * durMul))
  chordNotes.forEach((m, i) => {
    const freq = midiToHz(m) * pitchMul
    const pad = new Float64Array(pn)
    for (let k = 0; k < pn; k++) {
      const pt = k / SR
      const v =
        Math.sin(2 * Math.PI * freq * pt) * 0.65 +
        Math.sin(2 * Math.PI * freq * 1.003 * pt) * 0.35 +
        Math.sin(2 * Math.PI * freq * 2.0 * pt) * 0.14
      pad[k] = v * Math.min(1, pt / 0.06) * Math.exp(-1.55 * pt) * 0.14
    }
    const frac = i / (chordNotes.length - 1)
    mixAt(canvas, panStereo(pad, -0.4 + 0.8 * frac), chordOff)
    mixAt(
      canvas,
      bellNote(freq, 1.55 * durMul, { amp: 0.22, brightness: 1.35, decayRate: 2.4, pan: 0.4 - 0.8 * frac }),
      chordOff + 0.015 * i
    )
  })

  const twinkles = [84, 86, 88, 91, 95, 96, 98]
  for (let k = 0; k < 8; k++) {
    const m = rng.choice(twinkles)
    mixAt(
      canvas,
      bellNote(midiToHz(m) * pitchMul, 0.55 * durMul, { amp: 0.14, brightness: 1.6, decayRate: 6.2, pan: rng.uniform(-0.7, 0.7) }),
      (0.92 + k * 0.14 + rng.uniform(-0.02, 0.02)) * durMul
    )
  }
  return schroederReverb(canvas, 0.38, 0.68)
}

function synthCameraShutter(rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 0.24 * durMul)))
  const clicks = [
    [0.0, 0.85, 1800, 9500],
    [0.055, 0.65, 900, 5200],
  ]
  for (const [off, amp, lo, hi] of clicks) {
    const cn = Math.floor(SR * 0.045)
    const raw = butterFilter(rng.standardNormal(cn), 'bandpass', [lo * pitchMul, Math.min(16000, hi * pitchMul)], 3)
    const mono = new Float64Array(cn)
    for (let i = 0; i < cn; i++) mono[i] = raw[i] * Math.exp(-165 * (i / SR)) * amp
    mixAt(canvas, panStereo(mono, 0), off * durMul)
  }
  return canvas
}

function synthCraftUpgrade(_rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 1.25 * durMul)))
  const notes = [67, 72, 74, 79, 84]
  notes.forEach((m, i) => {
    mixAt(canvas, marimbaNote(midiToHz(m) * pitchMul, 0.55 * durMul, { amp: 0.4, pan: -0.3 + i * 0.15 }), i * 0.08 * durMul)
    mixAt(
      canvas,
      bellNote(midiToHz(m + 12) * pitchMul, 0.75 * durMul, { amp: 0.22, brightness: 1.25, decayRate: 4.8, pan: 0.3 - i * 0.15 }),
      (i * 0.08 + 0.03) * durMul
    )
  })
  return schroederReverb(canvas, 0.28, 0.52)
}

function synthErrorSoft(_rng, pitchMul, durMul) {
  const canvas = makeStereo(Math.max(1, Math.floor(SR * 0.28 * durMul)))
  mixAt(canvas, marimbaNote(260 * pitchMul, 0.14 * durMul, { amp: 0.55, pan: -0.1 }), 0)
  mixAt(canvas, marimbaNote(215 * pitchMul, 0.18 * durMul, { amp: 0.5, pan: 0.1 }), 0.095 * durMul)
  return canvas
}

export const SFX_PRESETS = {
  ui_click: { description: 'UI 轻脆按钮点击声', fn: synthUiClick },
  ui_hover: { description: 'UI 悬停轻触音', fn: synthUiHover },
  box_shake: { description: '摇晃盲盒：纸盒空腔与内部搪胶公仔碰撞摇晃声', fn: synthBoxShake },
  box_tear: { description: '撕开纸盒易拉封条的锯齿清脆撕裂声', fn: synthBoxTear },
  bag_crinkle: { description: '拆开铝箔盲袋的脆响与揉捏声', fn: synthBagCrinkle },
  box_open_pop: { description: '开盒弹跳噗滋开启声', fn: synthBoxOpenPop },
  toy_land: { description: '微缩搪胶公仔轻落木质展示架声', fn: synthToyLand },
  coin_get: { description: '工坊金币入账清脆铃响', fn: synthCoinGet },
  rarity_common: { description: '普通款出货：轻快木琴三和弦', fn: synthRarityCommon },
  rarity_rare: { description: '稀有款 R 出货：清亮钢片琴琶音', fn: synthRarityRare },
  rarity_sr: { description: '超稀有 SR 出货：梦幻八音盒闪耀升调', fn: synthRaritySr },
  rarity_secret: { description: '隐藏款 SSR 出货：盛大星光华彩大和弦', fn: synthRaritySecret },
  camera_shutter: { description: '微缩摄影棚机械快门声', fn: synthCameraShutter },
  craft_upgrade: { description: '工坊升级 / 家具解锁清脆庆贺音', fn: synthCraftUpgrade },
  error_soft: { description: '温和木质轻敲提示（余额不足/不可操作）', fn: synthErrorSoft },
}

export function listSfxPresets() {
  return Object.entries(SFX_PRESETS).map(([id, meta]) => ({ id, description: meta.description }))
}

export function resolvePresetFromPrompt(prompt = '') {
  const p = String(prompt || '').toLowerCase()
  let pitchMul = 1.0
  let durMul = 1.0
  if (['清脆', '高音', '明亮', '亮', 'bright', 'crisp', 'high', 'tiny', 'cute'].some((k) => p.includes(k))) {
    pitchMul *= 1.12
  }
  if (['低沉', '厚重', '沉', '闷', 'deep', 'heavy', 'low', 'thud'].some((k) => p.includes(k))) {
    pitchMul *= 0.86
  }
  if (['短', '快', '急', 'short', 'snappy', 'quick'].some((k) => p.includes(k))) {
    durMul *= 0.8
  }
  if (['长', '悠长', '盛大', 'long', 'grand', 'lush'].some((k) => p.includes(k))) {
    durMul *= 1.25
  }

  const rules = [
    ['rarity_secret', ['隐藏', 'ssr', 'secret', 'jackpot', '传说', '大奖', '彩蛋', '华彩']],
    ['rarity_sr', ['sr', '超稀', '史诗', 'epic', '梦幻']],
    ['rarity_rare', ['稀有', 'rare', '亮闪', 'sparkle']],
    ['rarity_common', ['普通', 'common', '出货', 'reveal']],
    ['box_tear', ['撕', '封条', '拉条', '易拉', 'tear', 'rip', 'perforat', '纸盒拆']],
    ['bag_crinkle', ['袋', '铝箔', '塑料', '内袋', 'foil', 'bag', 'crinkle', '包装袋']],
    ['box_shake', ['摇', '晃', 'shake', 'rattle', '碰撞', '听声']],
    ['box_open_pop', ['开盒', '弹出', 'pop', 'open', '胶囊', '扭蛋']],
    ['toy_land', ['落地', '落位', '摆放', '展示架', 'place', 'land', 'shelf', '放上']],
    ['coin_get', ['金币', '硬币', '收银', '币', 'coin', 'gold', 'cash', 'reward']],
    ['camera_shutter', ['快门', '拍照', '相机', 'shutter', 'camera', 'photo']],
    ['craft_upgrade', ['升级', '解锁', '完成', '成功', 'upgrade', 'unlock', 'level', 'craft']],
    ['error_soft', ['错误', '失败', '不足', '禁止', 'error', 'deny', 'invalid']],
    ['ui_hover', ['悬停', '划过', 'hover', 'tick']],
    ['ui_click', ['按钮', '点击', '确认', 'ui', 'click', 'tap', 'button']],
  ]
  for (const [name, kws] of rules) {
    if (kws.some((k) => p.includes(k))) return { presetId: name, pitchMul, durMul }
  }
  return { presetId: 'box_open_pop', pitchMul, durMul }
}

function normalizePeakAndFade(stereo, targetPeakDb = -1.2) {
  let end = stereo.length
  let lastNz = -1
  for (let i = stereo.length - 1; i >= 0; i--) {
    if (Math.abs(stereo.l[i]) > 1e-4 || Math.abs(stereo.r[i]) > 1e-4) {
      lastNz = i
      break
    }
  }
  if (lastNz >= 0) {
    end = Math.min(stereo.length, lastNz + Math.floor(SR * 0.04))
  }

  const out = makeStereo(end)
  for (let i = 0; i < end; i++) {
    out.l[i] = stereo.l[i]
    out.r[i] = stereo.r[i]
  }

  const fi = Math.min(Math.floor(SR * 0.002), Math.floor(end / 4))
  const fo = Math.min(Math.floor(SR * 0.015), Math.floor(end / 3))
  if (fi > 1) {
    for (let i = 0; i < fi; i++) {
      const g = i / (fi - 1)
      out.l[i] *= g
      out.r[i] *= g
    }
  }
  if (fo > 1) {
    for (let i = 0; i < fo; i++) {
      const g = 1 - i / (fo - 1)
      const idx = end - fo + i
      out.l[idx] *= g
      out.r[idx] *= g
    }
  }

  let peak = 0
  for (let i = 0; i < end; i++) {
    const a = Math.max(Math.abs(out.l[i]), Math.abs(out.r[i]))
    if (a > peak) peak = a
  }
  if (peak > 1e-9) {
    const scale = Math.pow(10, targetPeakDb / 20) / peak
    for (let i = 0; i < end; i++) {
      out.l[i] = Math.max(-0.99, Math.min(0.99, out.l[i] * scale))
      out.r[i] = Math.max(-0.99, Math.min(0.99, out.r[i] * scale))
    }
  }
  return out
}

function writeWav(filePath, stereo) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true })
  const numFrames = stereo.length
  const dataBytes = numFrames * 4 // 2 ch * 16 bit
  const buf = Buffer.alloc(44 + dataBytes)
  buf.write('RIFF', 0, 4, 'ascii')
  buf.writeUInt32LE(36 + dataBytes, 4)
  buf.write('WAVE', 8, 4, 'ascii')
  buf.write('fmt ', 12, 4, 'ascii')
  buf.writeUInt32LE(16, 16) // PCM chunk size
  buf.writeUInt16LE(1, 20) // PCM
  buf.writeUInt16LE(2, 22) // Stereo
  buf.writeUInt32LE(SR, 24)
  buf.writeUInt32LE(SR * 4, 28) // ByteRate
  buf.writeUInt16LE(4, 32) // BlockAlign
  buf.writeUInt16LE(16, 34) // BitsPerSample
  buf.write('data', 36, 4, 'ascii')
  buf.writeUInt32LE(dataBytes, 40)

  let offset = 44
  for (let i = 0; i < numFrames; i++) {
    const lv = Math.round(Math.max(-1, Math.min(1, stereo.l[i])) * 32767)
    const rv = Math.round(Math.max(-1, Math.min(1, stereo.r[i])) * 32767)
    buf.writeInt16LE(lv, offset)
    buf.writeInt16LE(rv, offset + 2)
    offset += 4
  }
  fs.writeFileSync(filePath, buf)
}

/** 合成并导出本地物理建模音效（供服务器、MCP、CLI 直接调用）。 */
export function synthesizeLocalSfx({
  preset = '',
  prompt = '',
  out,
  seed = 42,
  pitch = 1.0,
  durationScale = 1.0,
} = {}) {
  if (!out) throw new Error('合成音效需要提供输出路径 out')
  let presetId = ''
  let pitchMul = Number(pitch) || 1.0
  let durMul = Number(durationScale) || 1.0

  if (preset && SFX_PRESETS[preset]) {
    presetId = preset
  } else {
    const matched = resolvePresetFromPrompt(prompt || preset)
    presetId = matched.presetId
    pitchMul *= matched.pitchMul
    durMul *= matched.durMul
  }

  const rng = createRng(Number(seed) || 42)
  const raw = SFX_PRESETS[presetId].fn(rng, pitchMul, durMul)
  const stereo = normalizePeakAndFade(raw, -1.2)
  const durSec = Number((stereo.length / SR).toFixed(3))

  const ext = path.extname(out).toLowerCase()
  let finalFile = out
  let warning = ''

  if (ext === '.wav' || !ext) {
    if (!ext) finalFile = `${out}.wav`
    writeWav(finalFile, stereo)
  } else {
    const ffmpeg = resolveFfmpegBin()
    if (ffmpeg) {
      const tmpWav = path.join(os.tmpdir(), `wishbox_sfx_${process.pid}_${Date.now()}.wav`)
      try {
        writeWav(tmpWav, stereo)
        fs.mkdirSync(path.dirname(finalFile), { recursive: true })
        const args =
          ext === '.ogg'
            ? ['-y', '-i', tmpWav, '-c:a', 'libvorbis', '-q:a', '6', finalFile]
            : ['-y', '-i', tmpWav, '-c:a', 'libmp3lame', '-b:a', '192k', finalFile]
        execFileSync(ffmpeg, args, { stdio: 'ignore', timeout: 60000 })
      } finally {
        try { fs.rmSync(tmpWav, { force: true }) } catch {}
      }
    } else {
      finalFile = out.replace(/\.\w+$/, '.wav')
      writeWav(finalFile, stereo)
      warning = `本机未检测到 ffmpeg，已零依赖直接导出 44.1kHz 立体声 WAV：${path.basename(finalFile)}。`
    }
  }

  return {
    ok: true,
    file: finalFile,
    durationSec: durSec,
    sampleRate: SR,
    channels: 2,
    bytes: fs.statSync(finalFile).size,
    peakDb: -1.2,
    preset: presetId,
    description: SFX_PRESETS[presetId].description,
    seed: Number(seed) || 42,
    ...(warning ? { warning } : {}),
  }
}

// ---------------- CLI 入口（兼容原 sfx_synth.py 参数） ----------------

function parseCliArgs(argv) {
  const out = {}
  for (let i = 0; i < argv.length; i++) {
    const tok = argv[i]
    if (!tok.startsWith('--')) continue
    const key = tok.slice(2)
    const next = argv[i + 1]
    if (!next || next.startsWith('--')) out[key] = true
    else {
      out[key] = next
      i++
    }
  }
  return out
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))
if (isMain) {
  const args = parseCliArgs(process.argv.slice(2))
  if (args['list-presets']) {
    const map = {}
    for (const [k, v] of Object.entries(SFX_PRESETS)) map[k] = v.description
    console.log(JSON.stringify({ ok: true, presets: map }, null, 2))
    process.exit(0)
  }
  if (!args.out) {
    console.log(JSON.stringify({ ok: false, error: '--out is required' }))
    process.exit(2)
  }
  const meta = synthesizeLocalSfx({
    preset: args.preset || '',
    prompt: args.prompt || '',
    out: String(args.out),
    seed: args.seed ? Number(args.seed) : 42,
    pitch: args.pitch ? Number(args.pitch) : 1.0,
    durationScale: args['duration-scale'] ? Number(args['duration-scale']) : 1.0,
  })
  console.log(JSON.stringify(meta, null, 2))
}
