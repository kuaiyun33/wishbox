/**
 * 回归测试：绝不能"验证没通过却把账号标成正常"。
 *
 * 事故经过（2026-12-08 17:16 本地）：账号 default 弹了人机验证，
 * 系统报 passed=true 并把账号恢复成"正常可用"，但弹窗其实还在。
 *
 * 根因：复检用的是探针的 candidates.length === 0。
 * 而豆包验证在**跨域 iframe** 里，探针读不到内容，candidates 永远是 0，
 * 于是每次都判"已清除"。
 *
 * 这组测试锁死：只要 iframe 还在，就必须判未通过。
 */

import test from 'node:test'
import assert from 'node:assert/strict'
import path from 'node:path'
import os from 'node:os'
import fs from 'node:fs'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const RES = path.resolve(__dirname, '../../src-tauri/resources/doubao-media')
process.env.DOUBAO_MEDIA_DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'nw-fp-'))

const { createGuard } = await import(path.join(RES, 'nightwatch/guard.mjs'))

const CFG = { verify: { passWindowMs: 1200, passStableTicks: 2 } }
const LOG = { info() {}, warn() {}, error() {}, debug() {} }

function makeSession({ iframePresent, probeCandidates = 0, throws = false, receipt = null }) {
  return {
    send: async () => ({}),
    evaluate: async (expr) => {
      if (throws) throw new Error('evaluate 失败')
      if (expr.includes("request('result'")) return receipt
      // 跨域 iframe 探测：源码里含 verifycenter 就是这段探测脚本
      if (expr.includes('verifycenter')) {
        return JSON.stringify(iframePresent ? { present: true, via: 'iframe' } : { present: false })
      }
      // 探针
      if (expr.includes('__NIGHTWATCH_PROBE__')) {
        return JSON.stringify({ candidates: Array(probeCandidates).fill({}), texts: [], viewport: { width: 1280, height: 800 } })
      }
      return 'null'
    },
  }
}

test('回归：跨域 iframe 还在，但探针 candidates=0 → 必须判未通过', async () => {
  // 这就是事故的原始条件：探针啥也看不到，iframe 其实还在
  const g = createGuard({
    session: makeSession({ iframePresent: true, probeCandidates: 0 }),
    getConfig: () => CFG,
    probeSource: '',
    logger: LOG,
  })
  const r = await g._internal.waitForClear({ windowMs: 3000, stableTicks: 2 })
  assert.equal(r.passed, false, '弹窗还在时绝不能判通过')
})

test('回归：iframe 消失但没有成功回执 → 仍不算通过', async () => {
  const g = createGuard({
    session: makeSession({ iframePresent: false }),
    getConfig: () => CFG,
    probeSource: '',
    logger: LOG,
  })
  const r = await g._internal.waitForClear({ windowMs: 3000, stableTicks: 2 })
  assert.equal(r.passed, false, '关闭弹窗不能代替成功回执')
})

test('回归：读取失败（无法确认）→ 必须判未通过，不能乐观', async () => {
  const g = createGuard({
    session: makeSession({ iframePresent: false, throws: true }),
    getConfig: () => CFG,
    probeSource: '',
    logger: LOG,
  })
  const r = await g._internal.waitForClear({ windowMs: 1500, stableTicks: 2 })
  assert.equal(r.passed, false, '读不到状态时宁可判失败交人工')
})

test('回归：探针候选数变化不影响判定（判据只看 iframe）', async () => {
  const g = createGuard({
    session: makeSession({ iframePresent: true, probeCandidates: 5 }),
    getConfig: () => CFG,
    probeSource: '',
    logger: LOG,
  })
  const r = await g._internal.waitForClear({ windowMs: 3000, stableTicks: 2 })
  assert.equal(r.passed, false, '有候选但 iframe 还在，仍不算通过')
})

for (const [name, receipt, passed] of [
  ['本题成功回执', {ok:true,challengeId:'q1',status:'success',source:'provider_message'}, true],
  ['旧题回执', {ok:true,challengeId:'q0',status:'success',source:'provider_message'}, false],
  ['关闭回执', {ok:true,challengeId:'q1',status:'close',source:'provider_message'}, false],
]) {
  test(`复检：${name}与弹窗消失共同判定`, async () => {
    const g=createGuard({session:makeSession({iframePresent:false,receipt}),getConfig:()=>CFG,probeSource:'',logger:LOG})
    const result=await g._internal.waitForClear({windowMs:1000,stableTicks:1,challengeId:'q1'})
    assert.equal(result.passed,passed)
  })
}
