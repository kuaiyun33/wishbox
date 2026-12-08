/** 九宫格闭环回归：验证真实状态变化而非只断言发送了鼠标事件。 */
import test from 'node:test'
import assert from 'node:assert/strict'
import { executeGridPlan, gridDragPath, validateGridAnswer } from '../../src-tauri/resources/doubao-media/nightwatch/grid.mjs'
import { normalizeVisionResult } from '../../src-tauri/resources/doubao-media/nightwatch/lib/vision.mjs'

function harness({ selected = [], missed = 0, mutate = null, disabled = false } = {}) {
  let attempts = 0, domCalls = 0
  const events = [], logs = []
  const state = {
    ok: true, challengeId: 'question-1', mode: 'click', viewport: { width: 1280, height: 754 },
    cells: Array.from({ length: 9 }, (_, i) => ({ index: i + 1, selected: selected.includes(i + 1), hit: true,
      rect: { x: 465 + i % 3 * 120, y: 150 + Math.floor(i / 3) * 120, width: 110, height: 110 } })),
    dropZone: { rect: { x: 465, y: 510, width: 350, height: 48 }, hit: true },
    submit: { rect: { x: 745, y: 606, width: 65, height: 32 }, enabled: !disabled, hit: true, clicks: 0, trustedClicks: 0 },
  }
  return { state, events, logs, calls: () => ({ attempts, domCalls }), options: {
    initial: structuredClone(state), selectedCells: [1, 5], read: async () => structuredClone(state),
    mouse: async (kind, x, y) => {
      events.push({ kind, x, y })
      if (kind !== 'mouseReleased') return
      if (y >= 606) { attempts++; if (attempts > missed) { state.submit.clicks++; state.submit.trustedClicks++ } }
      else {
        const cell = state.cells.find((c) => x >= c.rect.x && x < c.rect.x + c.rect.width && y >= c.rect.y && y < c.rect.y + c.rect.height)
        if (cell) cell.selected = !cell.selected
        mutate?.(state)
      }
    },
    domSubmit: async () => { domCalls++; state.submit.clicks++; return { ok: true } },
    isClear: async () => false, pause: async () => {}, emit: async (item) => logs.push(item),
  } }
}

test('模型只返回编号，非法或重复编号与低置信度不能操作', () => {
  const answer = normalizeVisionResult({ type: 'grid', selectedCells: [5, 1], confidence: 0.99,
    cells: Array.from({ length: 9 }, (_, i) => ({ index: i + 1, label: `物品${i + 1}`, match: [1, 5].includes(i + 1) })) })
  assert.deepEqual(validateGridAnswer(answer), [1, 5])
  for (const selectedCells of [[], [0], [10], [1, 1], ['1'], [1.1]]) {
    assert.throws(() => validateGridAnswer({ ...answer, selectedCells }))
  }
  assert.throws(() => validateGridAnswer({ ...answer, confidence: 0.6 }))
  assert.throws(() => validateGridAnswer({ ...answer, cells: [] }))
  assert.throws(() => validateGridAnswer({ ...answer, selectedCells: [1] }))
  assert.throws(() => validateGridAnswer({ ...answer, cells: answer.cells.map((cell) => cell.index === 2 ? { ...cell, match: null } : cell) }))
})

test('已有正确选中项不重放，最终集合正确后只提交一次', async () => {
  const h = harness({ selected: [1] })
  const result = await executeGridPlan(h.options)
  assert.equal(result.acknowledged, true)
  assert.deepEqual(h.state.cells.filter((c) => c.selected).map((c) => c.index), [1, 5])
  assert.equal(h.events.filter((e) => e.kind === 'mouseReleased').length, 2)
  assert.deepEqual(h.calls(), { attempts: 1, domCalls: 0 })
  assert.ok(h.logs.some((e) => e.stage === 'submit_received'))
})

test('点击落空先重新定位，再使用受约束的 DOM 提交', async () => {
  const h = harness({ missed: 2 })
  const result = await executeGridPlan(h.options)
  assert.equal(result.method, 'dom')
  assert.deepEqual(h.calls(), { attempts: 2, domCalls: 1 })
  assert.equal(h.logs.filter((e) => e.stage === 'submit_not_received').length, 2)
})

test('提交回执存在但服务端未返回时不重复点击', async () => {
  const h = harness({ selected: [1, 5] })
  h.state.submit.clicks = 1
  await assert.rejects(executeGridPlan(h.options), { code: 'submission_pending' })
  assert.equal(h.events.length, 0)
})

test('提交后成功动画改变题面，等待本题回执而不重放', async () => {
  const h = harness({ selected: [1, 5] })
  let reads = 0
  h.options.read = async () => ({ ...structuredClone(h.state), challengeId: h.calls().attempts ? 'animation' : 'question-1' })
  h.options.readResult = async () => ++reads < 2 ? null : { ok: true, challengeId: 'question-1', status: 'success', source: 'provider_message' }
  const result = await executeGridPlan(h.options)
  assert.equal(result.receipt.status, 'success')
  assert.equal(h.calls().attempts, 1)
})

test('误选、禁用按钮和挑战刷新都必须停下', async () => {
  const wrong = harness({ selected: [3] })
  await assert.rejects(executeGridPlan(wrong.options), { code: 'selection_mismatch' })
  assert.equal(wrong.events.length, 0)
  const disabled = harness({ selected: [1, 5], disabled: true })
  await assert.rejects(executeGridPlan(disabled.options), { code: 'submit_blocked' })
  const changed = harness({ mutate: (s) => { s.challengeId = 'question-2' } })
  await assert.rejects(executeGridPlan(changed.options), { code: 'challenge_changed' })
  assert.equal(changed.calls().attempts, 0)
})

test('单步选择变成多个选中项时立即停止，不继续点其它格子', async () => {
  const h = harness({ mutate: (s) => { s.cells[2].selected = true } })
  await assert.rejects(executeGridPlan(h.options), { code: 'selection_mismatch' })
  assert.equal(h.events.filter((e) => e.kind === 'mousePressed').length, 1)
})

test('拖拽通过真实行间空隙，不穿过其它图片矩形', () => {
  const h = harness()
  for (const cell of h.state.cells) {
    const path = gridDragPath(h.state, cell.index)
    for (let i = 1; i < path.length; i++) {
      for (let step = 1; step <= 100; step++) {
        const t = step / 100
        const x = path[i - 1].x + (path[i].x - path[i - 1].x) * t
        const y = path[i - 1].y + (path[i].y - path[i - 1].y) * t
        assert.equal(h.state.cells.some((c) => c.index !== cell.index && x > c.rect.x && x < c.rect.x + c.rect.width && y > c.rect.y && y < c.rect.y + c.rect.height), false)
      }
    }
  }
})
