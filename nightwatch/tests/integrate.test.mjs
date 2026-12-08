/**
 * 集成层测试：验证检测、超时和人工接管的状态边界。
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

// ---------------- 结果不明确时保持暂停 ----------------

test('集成：上游报告验证失败但弹窗消失 → 保持暂停，不把关闭当通过', async () => {
  const calls = []
  const res = await handleVerificationFailure({
    accountId: 'acc-gone',
    bridge: { session: {}, detectVerificationChallenge: async () => false },
    err: { errorCode: 'VERIFICATION_REQUIRED', message: '触发人机验证' },
    recordFailure: (id, info) => calls.push({ id, info }),
  })
  assert.equal(res.recorded, true)
  assert.equal(res.autoPassed, false)
  assert.equal(res.scheduled, undefined)
  assert.equal(calls.length, 1)
  assert.equal(res.detail.reason, 'challenge_not_visible')
})

for (const [name, detect, reason] of [
  ['异步读取失败', async () => { throw new Error('CDP disconnected') }, 'probe_failed'],
  ['同步抛错', () => { throw new Error('session unavailable') }, 'probe_failed'],
  ['返回空值', async () => null, 'probe_invalid_result'],
  ['返回非布尔值', async () => 'false', 'probe_invalid_result'],
]) {
  test(`集成：${name} → 记录未知状态并转人工`, async () => {
    const calls = []
    const res = await handleVerificationFailure({
      accountId: `unknown-${reason}`,
      bridge: { session: {}, detectVerificationChallenge: detect },
      err: { message: '请完成人机验证' },
      recordFailure: (id, info) => calls.push({ id, info }),
    })
    assert.equal(res.recorded, true)
    assert.equal(res.autoPassed, false)
    assert.equal(res.scheduled, undefined)
    assert.deepEqual(res.detail, { reason, state: 'unknown' })
    assert.equal(calls.length, 1)
    assert.equal(calls[0].info.errorCode, 'VERIFICATION_REQUIRED')
  })
}

test('集成：检测超时按时返回并留痕，迟到的结果不恢复账号或启动操作', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1_000_000 })
  const calls = []
  let finishProbe
  const pending = handleVerificationFailure({
    accountId: 'probe-timeout',
    bridge: { session: {}, detectVerificationChallenge: () => new Promise((resolve) => { finishProbe = resolve }) },
    err: { errorCode: 'VERIFICATION_REQUIRED' },
    recordFailure: (id, info) => calls.push({ id, info }),
  })
  assert.equal(calls.length, 1, '等待之前就必须暂停账号')
  await Promise.resolve()
  t.mock.timers.tick(6_000)
  const res = await pending
  assert.equal(res.recorded, true)
  assert.deepEqual(res.detail, { reason: 'probe_timeout', state: 'unknown' })
  finishProbe(false)
  await Promise.resolve()
  assert.equal(calls.length, 1)
  const events = fs.readFileSync(path.join(isolatedDir, 'nightwatch.log'), 'utf8')
    .trim().split('\n').map((line) => JSON.parse(line)).filter((e) => e.accountId === 'probe-timeout')
  const probe = events.find((e) => e.event === 'verification_probe_result')
  assert.equal(probe.elapsedMs, 6_000)
  assert.equal(probe.reason, 'probe_timeout')
  assert.equal(events.find((e) => e.event === 'manual_verification_required').retryScheduled, false)
  assert.equal(events.filter((e) => e.event === 'background_start').length, 0)
})

test('集成：运行中再次触发不会排队补跑，失败后明确转人工', async () => {
  const { startBackgroundAutoPass } = await import(path.join(RES, 'nightwatch/integrate.mjs'))
  const first = startBackgroundAutoPass({ accountId: 'rerun-test', cdpPort: 1 })
  assert.equal(first, true)
  const second = startBackgroundAutoPass({ accountId: 'rerun-test', cdpPort: 1 })
  assert.equal(second, false)
  assert.equal(await __waitBackgroundIdle(6000), true)
  const events = fs.readFileSync(path.join(isolatedDir, 'nightwatch.log'), 'utf8')
    .trim().split('\n').map((line) => JSON.parse(line)).filter((e) => e.accountId === 'rerun-test')
  assert.equal(events.filter((e) => e.event === 'background_start').length, 1)
  assert.equal(events.find((e) => e.event === 'background_skip').rerunQueued, false)
  assert.equal(events.find((e) => e.event === 'manual_verification_required').retryScheduled, false)
})

// ---------------- 只读健康检查 ----------------

const { DoubaoBridge } = await import(path.join(RES, 'lib/bridge.mjs'))
const { getAllDoubaoStatuses } = await import(path.join(RES, 'doubao_media.mjs'))
const { loadAccountPool, saveAccountPool, getAccountById, resetAccountCooldown } =
  await import(path.join(RES, 'doubao_account_pool.mjs'))

test('检测器：连接或页面异常必须抛出，非布尔值不能伪装成没有验证', async () => {
  const detect = DoubaoBridge.prototype.detectVerificationChallenge
  for (const value of [null, undefined, 'false', 0, {}]) {
    await assert.rejects(detect.call({ session: { evaluate: async () => value } }), /验证状态读取失败/)
  }
  await assert.rejects(detect.call({ session: { evaluate: async () => { throw new Error('CDP disconnected') } } }), /CDP disconnected/)
  assert.equal(await detect.call({ session: { evaluate: async () => true } }), true)
  assert.equal(await detect.call({ session: { evaluate: async () => false } }), false)
})

test('普通消息发送：验证状态读取失败立即停止，不点击或重发', async () => {
  let operations = 0
  const bridge = {
    getComposerSendState: async () => ({ textLen: 1, cardCount: 0, href: 'https://www.doubao.com/chat/' }),
    waitForSendReady: async () => true,
    detectVerificationChallenge: async () => { throw new Error('probe unavailable') },
    session: {
      evaluate: async () => { operations += 1; throw new Error('禁止操作页面') },
      send: async () => { operations += 1; throw new Error('禁止发送输入事件') },
    },
  }
  await assert.rejects(DoubaoBridge.prototype.submit.call(bridge), /probe unavailable/)
  assert.equal(operations, 0)
})

test('健康检查：反复探测不会启动验证操作，弹窗关闭后仍保留暂停', async (t) => {
  saveAccountPool(loadAccountPool())
  resetAccountCooldown({ all: true })
  let hasVerification = true
  let writes = 0
  t.mock.method(globalThis, 'fetch', async (url) => {
    assert.match(String(url), /^http:\/\/127\.0\.0\.1:\d+\/json\/version$/)
    return { ok: true }
  })
  t.mock.method(DoubaoBridge.prototype, 'connect', async function () {
    this.session = {
      evaluate: async () => 'https://www.doubao.com/chat/',
      send: async () => { writes += 1; throw new Error('健康检查禁止发送操作命令') },
    }
    return true
  })
  t.mock.method(DoubaoBridge.prototype, 'close', () => {})
  t.mock.method(DoubaoBridge.prototype, 'isLoggedIn', async () => true)
  t.mock.method(DoubaoBridge.prototype, 'getAccountHint', async () => '')
  t.mock.method(DoubaoBridge.prototype, 'detectVerificationChallenge', async () => hasVerification)
  __setAutopassOverride(true)
  try {
    for (let i = 0; i < 3; i += 1) {
      const state = await getAllDoubaoStatuses()
      assert.equal(state.imageReady, false)
      assert.equal(state.poolState.accounts[0].hasVerification, true)
      assert.equal(state.poolState.accounts[0].status, 'needs_verify')
    }
    hasVerification = false
    const state = await getAllDoubaoStatuses()
    assert.equal(state.imageReady, false)
    assert.equal(state.poolState.accounts[0].hasVerification, false)
    assert.equal(getAccountById('default').status, 'needs_verify')
    assert.equal(getAccountById('default').autoPaused, true)
    assert.equal(writes, 0)
    assert.equal(await __waitBackgroundIdle(0), true)
  } finally {
    __setAutopassOverride(null)
  }
})

test('健康检查：读取失败不能汇总成可用账号', async (t) => {
  resetAccountCooldown({ all: true })
  t.mock.method(globalThis, 'fetch', async () => ({ ok: true }))
  t.mock.method(DoubaoBridge.prototype, 'connect', async function () { this.session = {}; return true })
  t.mock.method(DoubaoBridge.prototype, 'close', () => {})
  t.mock.method(DoubaoBridge.prototype, 'isLoggedIn', async () => true)
  t.mock.method(DoubaoBridge.prototype, 'detectVerificationChallenge', async () => { throw new Error('probe unavailable') })
  const state = await getAllDoubaoStatuses()
  assert.equal(state.imageReady, false)
  assert.equal(state.poolState.accounts[0].healthyNow, false)
  assert.match(state.poolState.accounts[0].liveError, /probe unavailable/)
})

test.after(() => fs.rmSync(isolatedDir, { recursive: true, force: true }))
