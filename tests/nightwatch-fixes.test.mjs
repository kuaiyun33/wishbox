import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'

import { executeGridPlan, validateGridAnswer } from '../src-tauri/resources/doubao-media/nightwatch/grid.mjs'
import { createVisionClient } from '../src-tauri/resources/doubao-media/nightwatch/lib/vision.mjs'
import { installPageHud, pushPageHud, setPageHudState, setPageHudHidden, finishPageHud } from '../src-tauri/resources/doubao-media/nightwatch/page_hud.mjs'
import { listTraces } from '../src-tauri/resources/doubao-media/nightwatch/settings.mjs'

test('验证日志按实际开始时间截取，截图按序号排列', (t) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wishbox-traces-'))
  const previousDataDir = process.env.DOUBAO_MEDIA_DATA_DIR
  process.env.DOUBAO_MEDIA_DATA_DIR = dataDir
  t.after(() => {
    if (previousDataDir === undefined) delete process.env.DOUBAO_MEDIA_DATA_DIR
    else process.env.DOUBAO_MEDIA_DATA_DIR = previousDataDir
    fs.rmSync(dataDir, { recursive: true, force: true })
  })

  const newest = '2026-12-09T144500Z_default'
  for (const [name, startedAt] of [
    [newest, Date.parse('2026-12-09T22:45:00+08:00')],
    ['2026-12-09T150300_default', '2026-12-09T15:03:00+08:00'],
    ['2026-12-10_invalid', 'invalid'],
  ]) {
    const dir = path.join(dataDir, 'nightwatch', name)
    fs.mkdirSync(dir, { recursive: true })
    fs.writeFileSync(path.join(dir, 'trace.json'), JSON.stringify({ startedAt, timeline: [] }))
  }
  for (const name of ['100-final.png', '99-submit.png']) {
    fs.writeFileSync(path.join(dataDir, 'nightwatch', newest, name), '')
  }

  const { items } = listTraces({ limit: 1 })
  assert.equal(items.length, 1)
  assert.equal(items[0].id, newest)
  assert.equal(items[0].trace.startedAt, '2026-12-09T14:45:00.000Z')
  assert.deepEqual(items[0].shots, ['99-submit.png', '100-final.png'])
  assert.equal(listTraces().items.at(-1).trace.startedAt, null)
})

function makeCells() {
  return Array.from({ length: 9 }, (_, i) => ({
    index: i + 1,
    rect: { x: 465 + (i % 3) * 120, y: 210 + Math.floor(i / 3) * 120, width: 110, height: 110 },
    selected: false,
    hit: true,
  }))
}

function makeState(overrides = {}) {
  return {
    ok: true,
    challengeId: 'challenge-1',
    prompt: '常见于森林的生态元素 请选择所有符合上文描述的图片，并拖拽到下方',
    mode: 'click',
    viewport: { width: 1280, height: 828 },
    cells: makeCells(),
    dropZone: { hit: true, rect: { x: 465, y: 572, width: 350, height: 54 } },
    submit: { rect: { x: 900, y: 600, width: 80, height: 36 }, enabled: true, hit: true, clicks: 0 },
    ...overrides,
  }
}

function makeAnswer(confidence) {
  return {
    ok: true,
    type: 'grid',
    selectedCells: [1],
    confidence,
    cells: Array.from({ length: 9 }, (_, i) => ({
      index: i + 1,
      label: `物品${i + 1}`,
      match: i === 0,
    })),
  }
}

test('九宫格：0.82 置信度仍允许提交，避免低置信度直接终止', () => {
  assert.deepEqual(validateGridAnswer(makeAnswer(0.82)), [1])
})

test('九宫格：低于 0.80 或答案不自洽时拒绝并交给刷新兜底', () => {
  assert.throws(() => validateGridAnswer(makeAnswer(0.79)), (error) => error.code === 'answer_uncertain')
  const contradictory = makeAnswer(0.9)
  contradictory.cells[1].match = true
  assert.throws(() => validateGridAnswer(contradictory), (error) => error.code === 'answer_uncertain')
})

test('九宫格：仅选中计数变化时重新绑定 challengeId，不误判换题', async () => {
  const initial = makeState()
  const after = makeState({
    challengeId: 'challenge-2',
    prompt: '常见于森林的生态元素 请选择所有符合上文描述的图片，并拖拽到下方 1',
    cells: makeCells().map((cell) => ({ ...cell, selected: cell.index === 1 })),
  })
  let reads = 0
  const read = async () => (reads++ === 0 ? initial : after)
  const events = []

  const result = await executeGridPlan({
    initial,
    selectedCells: [1],
    read,
    mouse: async () => {},
    domSubmit: async () => ({ ok: true }),
    isClear: async () => false,
    readResult: async (challengeId) =>
      challengeId === 'challenge-2'
        ? { ok: true, challengeId, status: 'success', source: 'provider_message' }
        : null,
    armSubmission: async () => ({ ok: true }),
    prepare: async () => {},
    emit: async (event) => events.push(event),
    pause: async () => {},
  })

  assert.equal(result.receipt?.status, 'success')
  assert.equal(initial.challengeId, 'challenge-2')
  assert.ok(events.some((event) => event.stage === 'challenge_id_rebased'))
})

test('九宫格：题面真正变化时仍然立即中止', async () => {
  const initial = makeState()
  const after = makeState({
    challengeId: 'challenge-9',
    prompt: '请选择所有包含汽车的图片',
    cells: makeCells().map((cell) => ({ ...cell, selected: cell.index === 1 })),
  })
  let reads = 0

  await assert.rejects(
    () =>
      executeGridPlan({
        initial,
        selectedCells: [1],
        read: async () => (reads++ === 0 ? initial : after),
        mouse: async () => {},
        domSubmit: async () => ({ ok: true }),
        isClear: async () => false,
        readResult: async () => null,
        armSubmission: async () => ({ ok: true }),
        prepare: async () => {},
        emit: async () => {},
        pause: async () => {},
      }),
    (error) => error?.code === 'challenge_changed',
  )
})

test('视觉：HTTP 200 空内容视为失败并切换备用模型', async () => {
  const calls = []
  const fetchImpl = async (_url, init) => {
    const body = JSON.parse(init.body)
    calls.push(body.model)
    const content = body.model === 'primary'
      ? ''
      : JSON.stringify({ type: 'slide', target: { x: 0.5, y: 0.5 }, releaseTarget: { x: 0.8, y: 0.5 }, confidence: 0.9, reason: '测试' })
    return new Response(JSON.stringify({
      choices: [{ message: { content } }],
      usage: { total_tokens: content ? 12 : 0 },
    }), { status: 200, headers: { 'content-type': 'application/json' } })
  }
  const client = createVisionClient({
    getConfig: () => ({
      ai: {
        baseUrl: 'http://127.0.0.1:1455/v1',
        apiKey: 'test-key',
        model: 'primary',
        fallbackModels: ['backup'],
        protocol: 'openai-completions',
        temperature: 0,
        maxTokens: 900,
        timeoutMs: 30_000,
      },
    }),
    fetchImpl,
  })

  const result = await client.recognize({ imageDataUrl: 'data:image/png;base64,AAAA' })
  assert.equal(result.ok, true)
  assert.equal(result.model, 'backup')
  assert.deepEqual(calls, ['primary', 'backup'])
})

test('视觉：连接测试不接受空回复', async () => {
  const fetchImpl = async () => new Response(JSON.stringify({
    choices: [{ message: { content: '' } }],
    usage: { total_tokens: 0 },
  }), { status: 200, headers: { 'content-type': 'application/json' } })
  const client = createVisionClient({
    getConfig: () => ({
      ai: {
        baseUrl: 'http://127.0.0.1:1455/v1',
        apiKey: 'test-key',
        model: 'primary',
        protocol: 'openai-completions',
        temperature: 0,
        maxTokens: 32,
        timeoutMs: 30_000,
      },
    }),
    fetchImpl,
  })

  const verdict = await client.testConnection({ singleModelOnly: true })
  assert.equal(verdict.ok, false)
  assert.match(String(verdict.error), /空响应|空内容|HTTP 200/)
})

test('视觉：二次复核能把室内器材判为非目标，供 guard 修正误选', async () => {
  const fetchImpl = async () => new Response(JSON.stringify({
    choices: [{
      message: {
        content: JSON.stringify({
          cells: [
            { index: 7, label: '室内健身器材', match: false },
            { index: 8, label: '室内健身器材', match: false },
          ],
          missed: [],
          confidence: 0.92,
        }),
      },
    }],
  }), { status: 200, headers: { 'content-type': 'application/json' } })
  const client = createVisionClient({
    getConfig: () => ({
      ai: {
        baseUrl: 'http://127.0.0.1:1455/v1',
        apiKey: 'test-key',
        model: 'primary',
        fallbackModels: ['verifier'],
        protocol: 'openai-completions',
        temperature: 0,
        maxTokens: 500,
        timeoutMs: 30_000,
      },
    }),
    fetchImpl,
  })

  const result = await client.verifyGrid({
    imageDataUrl: 'data:image/png;base64,AAAA',
    question: '在公园能看到的事物或动物',
    selectedCells: [3, 6, 7, 8],
    models: ['verifier'],
  })
  assert.equal(result.ok, true)
  assert.deepEqual(result.cells.map((c) => [c.index, c.match]), [[7, false], [8, false]])
  assert.equal(result.model, 'verifier')
})

test('页面 HUD：模块可用且安装脚本自包含（不依赖外部资源）', async () => {
  assert.equal(typeof installPageHud, 'function')
  assert.equal(typeof pushPageHud, 'function')
  assert.equal(typeof setPageHudState, 'function')
  assert.equal(typeof setPageHudHidden, 'function')
  assert.equal(typeof finishPageHud, 'function')
  // 假会话：HUD 注入失败必须静默，绝不影响过验证主链路
  const badSession = { evaluate: async () => { throw new Error('bridge down') } }
  await assert.doesNotReject(() => installPageHud(badSession))
  await assert.doesNotReject(() => pushPageHud(badSession, 'x'))
  await assert.doesNotReject(() => finishPageHud(badSession, true))
})
