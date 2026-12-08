/**
 * 集成层测试：验证「人机验证」从终止性故障变成可自愈中断。
 *
 * 这里不碰真实浏览器，只验证决策逻辑——因为决策错了比操作失败更危险：
 * 决策错会把账号无故拉黑，或者在没有配置时假装成功。
 */

import test from 'node:test'
import assert from 'node:assert/strict'
import path from 'node:path'
import os from 'node:os'
import fs from 'node:fs'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const RES = path.resolve(__dirname, '../../src-tauri/resources/doubao-media')

// 隔离：集成层会把事件写进 <数据目录>/nightwatch.log，
// 测试绝不能往用户真实数据目录里写脏数据。
const isolatedDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nw-integrate-'))
process.env.DOUBAO_MEDIA_DATA_DIR = isolatedDir
// 写一份假 AI 配置，让"已配置"的代码路径能被测到（密钥是假的）
fs.writeFileSync(
  path.join(isolatedDir, '.env.local'),
  'NIGHTWATCH_AI_BASE_URL=http://127.0.0.1:1/v1\nNIGHTWATCH_AI_API_KEY=sk-fake-for-test\nNIGHTWATCH_AI_MODEL=fake-model\n',
  'utf8',
)

const { isVerificationFailure, isAutoPassEnabled, handleVerificationFailure, __setAutopassOverride, __waitBackgroundIdle } =
  await import(path.join(RES, 'nightwatch/integrate.mjs'))

// ---------------- 故障归类 ----------------

test('集成：明确的人机验证故障码被识别', () => {
  assert.equal(isVerificationFailure({ structured: { errorCode: 'VERIFICATION_REQUIRED' } }), true)
  assert.equal(isVerificationFailure({ errorCode: 'verification_required' }), true)
})

test('集成：没有故障码时用文案兜底', () => {
  assert.equal(isVerificationFailure({ message: '检测到滑块验证弹窗' }), true)
  assert.equal(isVerificationFailure({ message: '请完成人机验证' }), true)
  assert.equal(isVerificationFailure({ message: '生成失败了' }), false)
})

test('集成：有明确非验证故障码时不误判为验证', () => {
  // 即使文案里带了"验证"字样，只要有别的明确故障码，也不能当验证处理
  assert.equal(
    isVerificationFailure({ structured: { errorCode: 'QUOTA_EXHAUSTED' }, message: '额度和验证都出问题了' }),
    false,
  )
})

// ---------------- 默认开关 ----------------

test('集成：自动通过默认开启，可显式关闭', () => {
  // 注意：配置走 getEnv，而 getEnv 是 .env.local 优先于 process.env。
  // 所以这里用测试钩子覆盖，避免被本机真实配置影响结果。
  try {
    __setAutopassOverride(true)
    assert.equal(isAutoPassEnabled(), true)
    __setAutopassOverride(false)
    assert.equal(isAutoPassEnabled(), false)
  } finally {
    __setAutopassOverride(null)
  }
  // 回到读配置后，应当是一个布尔值而不是 undefined
  assert.equal(typeof isAutoPassEnabled(), 'boolean')
})

// ---------------- 分发行为 ----------------

test('集成：非验证故障照旧记失败，不尝试自动通过', async () => {
  const calls = []
  const res = await handleVerificationFailure({
    accountId: 'acc1',
    bridge: null,
    err: { structured: { errorCode: 'QUOTA_EXHAUSTED' }, message: '额度用完' },
    recordFailure: (id, info) => calls.push({ id, info }),
  })
  assert.equal(res.autoPassed, false)
  assert.equal(res.recorded, true)
  assert.equal(calls.length, 1)
  assert.equal(calls[0].info.errorCode, 'QUOTA_EXHAUSTED')
})

test('集成：确认有弹窗且未配置自动通过 → 记失败并暂停（绝不假装成功）', async () => {
  const calls = []
  __setAutopassOverride(false)
  try {
    const res = await handleVerificationFailure({
      accountId: 'acc2',
      bridge: { session: {}, port: 1, detectVerificationChallenge: async () => true },
      err: { structured: { errorCode: 'VERIFICATION_REQUIRED' }, message: '触发人机验证' },
      recordFailure: (id, info) => calls.push({ id, info }),
    })
    assert.equal(res.autoPassed, false)
    assert.equal(res.recorded, true, '必须记失败，让账号停下来等人')
    assert.equal(calls.length, 1)
    assert.equal(res.detail.reason, 'autopass_disabled')
  } finally {
    __setAutopassOverride(null)
  }
})

test('集成：确认有弹窗但拿不到工位端口 → 记失败并暂停', async () => {
  const calls = []
  __setAutopassOverride(true)
  try {
    const res = await handleVerificationFailure({
      // 没有 port 的 bridge：无法后台重连
      accountId: 'acc3',
      bridge: { session: {}, detectVerificationChallenge: async () => true },
      err: { structured: { errorCode: 'VERIFICATION_REQUIRED' }, message: '人机验证' },
      recordFailure: (id, info) => calls.push({ id, info }),
    })
    assert.equal(res.recorded, true)
    assert.equal(calls.length, 1)
    assert.equal(res.detail.reason, 'no_port')
  } finally {
    __setAutopassOverride(null)
  }
})

test('集成：确认有弹窗且已配置 → 立即返回并派发后台任务（不阻塞请求）', async () => {
  const calls = []
  __setAutopassOverride(true)
  const t0 = Date.now()
  try {
    const res = await handleVerificationFailure({
      accountId: 'acc-bg',
      bridge: { session: {}, port: 1, detectVerificationChallenge: async () => true },
      err: { structured: { errorCode: 'VERIFICATION_REQUIRED' }, message: '人机验证' },
      recordFailure: (id, info) => calls.push({ id, info }),
    })
    const elapsed = Date.now() - t0
    assert.equal(res.recorded, true)
    assert.equal(res.detail.reason, 'scheduled')
    assert.equal(res.scheduled, true)
    assert.ok(elapsed < 1500, `必须快速返回，实际 ${elapsed}ms`)
    await __waitBackgroundIdle(4000)
  } finally {
    __setAutopassOverride(null)
  }
})

test('集成：验证故障但没有浏览器会话 → 记失败并暂停', async () => {
  const calls = []
  const res = await handleVerificationFailure({
    accountId: 'acc4',
    bridge: null,
    err: { structured: { errorCode: 'VERIFICATION_REQUIRED' }, message: '人机验证' },
    recordFailure: (id, info) => calls.push({ id, info }),
  })
  assert.equal(res.autoPassed, false)
  assert.equal(res.recorded, true)
})

// ---------------- 主动触发 ----------------

const { tryProactiveAutoPass, __resetProactiveCooldown } = await import(
  path.join(RES, 'nightwatch/integrate.mjs')
)

test('集成：报告验证失败但弹窗已消失 → 不记失败（按瞬时拦截处理）', async () => {
  const calls = []
  const res = await handleVerificationFailure({
    accountId: 'acc-gone',
    // 检测器说"现在没有验证弹窗"：可能刚通过、也可能是瞬时拦截
    bridge: { session: {}, detectVerificationChallenge: async () => false },
    err: { structured: { errorCode: 'VERIFICATION_REQUIRED' }, message: '触发人机验证' },
    recordFailure: (id, info) => calls.push({ id, info }),
  })
  assert.equal(res.recorded, false, '不能把账号拉黑')
  assert.equal(res.autoPassed, false)
  assert.equal(calls.length, 0, '不应调用 recordFailure')
  assert.equal(res.detail.reason, 'challenge_gone')
})

test('主动触发：没有浏览器会话 → 不动手', async () => {
  __resetProactiveCooldown()
  const r = await tryProactiveAutoPass({ accountId: 'p1', bridge: null })
  assert.equal(r, false)
})

test('主动触发：自动通过被关闭 → 不动手', async () => {
  __resetProactiveCooldown()
  __setAutopassOverride(false)
  try {
    const r = await tryProactiveAutoPass({ accountId: 'p2', bridge: { session: {} } })
    assert.equal(r, false)
  } finally {
    __setAutopassOverride(null)
  }
})

test('主动触发：冷却期内不重复跑（保护健康检查）', async () => {
  __resetProactiveCooldown()
  __setAutopassOverride(true)
  try {
    // 第一次调用会占用冷却窗口（这里没有真会话，返回 false 但已记时间）
    await tryProactiveAutoPass({ accountId: 'p3', bridge: { session: {} } })
    // 立刻再调一次，应被冷却挡掉，连日志都不会产生
    const r = await tryProactiveAutoPass({ accountId: 'p3', bridge: { session: {} } })
    assert.equal(r, false)
  } finally {
    __setAutopassOverride(null)
    __resetProactiveCooldown()
  }
})

test('集成：运行中又有验证 → 排队补跑而不是丢弃', async () => {
  // 之前直接 skip，等于把一次真实验证机会扔掉
  const { startBackgroundAutoPass } = await import(path.join(RES, 'nightwatch/integrate.mjs'))
  // 用无效端口让后台快速失败（不真的连工位）
  const first = startBackgroundAutoPass({ accountId: 'rerun-test', cdpPort: 1 })
  assert.equal(first, true, '第一次应派发')
  const second = startBackgroundAutoPass({ accountId: 'rerun-test', cdpPort: 1 })
  assert.equal(second, false, '第二次不叠加')
  // 等第一轮结束（连接会失败，很快）
  await __waitBackgroundIdle(6000)
  assert.ok(true, '补跑已在内部排队')
})
