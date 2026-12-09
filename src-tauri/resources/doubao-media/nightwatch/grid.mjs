/**
 * 九宫格闭环执行：模型只决定编号，元素探针决定位置和状态。
 * 每步复核题目与选中集合，提交依次采用原生点击、重新定位点击、DOM 点击兜底。
 * 已收到提交点击却没有结果时停止，不重放选择或重复提交。
 */
import { buildDragTrajectory } from './lib/geometry.mjs'

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
const same = (a, b) => JSON.stringify([...a].sort((x, y) => x - y)) === JSON.stringify([...b].sort((x, y) => x - y))
const center = (rect) => ({ x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 })

/** 题目改变可重新识别；状态或点击不确定必须停止，避免复放产生副作用。 */
export class GridActionError extends Error {
  constructor(code, message) { super(message); this.code = code }
}

/** 校验编号及识别置信度，禁止把不完整结果当成可执行答案。 */
export function validateGridAnswer(answer) {
  const cells = answer?.selectedCells
  if (!answer?.ok || answer.type !== 'grid' || !Array.isArray(cells) || cells.length < 1 || cells.length > 9
    || cells.some((n) => !Number.isInteger(n) || n < 1 || n > 9) || new Set(cells).size !== cells.length
    || !Number.isFinite(answer.confidence) || answer.confidence < 0.80) {
    throw new GridActionError('answer_uncertain', '九宫格答案编号不完整或置信度不足，刷新换题后重试')
  }
  const observations = answer.cells
  if (!Array.isArray(observations) || observations.length !== 9
    || observations.some((cell, i) => cell.index !== i + 1 || !cell.label?.trim() || typeof cell.match !== 'boolean')
    || !same(cells, observations.filter((cell) => cell.match).map((cell) => cell.index))) {
    throw new GridActionError('answer_uncertain', '九格观察不完整、存在不确定项或与答案编号矛盾，刷新换题后重试')
  }
  return [...cells].sort((a, b) => a - b)
}

/** 使用行间空隙和网格外侧通道，拖拽不穿过其它格子。 */
export function gridDragPath(state, index) {
  const cell = state.cells[index - 1]
  const from = center(cell.rect)
  const zone = state.dropZone
  if (!zone?.hit) throw new GridActionError('drop_zone_blocked', '投放区不可点击')
  const to = center(zone.rect)
  const row = Math.floor((index - 1) / 3)
  const rowBottom = Math.max(...state.cells.slice(row * 3, row * 3 + 3).map((c) => c.rect.y + c.rect.height))
  const nextTop = row < 2 ? Math.min(...state.cells.slice((row + 1) * 3, (row + 2) * 3).map((c) => c.rect.y)) : zone.rect.y
  if (nextTop - rowBottom < 4) throw new GridActionError('layout_unsafe', '网格间隙不足，无法确认拖拽路径')
  const right = Math.max(...state.cells.map((c) => c.rect.x + c.rect.width)) + 6
  if (right >= state.viewport.width || to.y <= rowBottom) throw new GridActionError('layout_unsafe', '投放区或网格边界不符合九宫格布局')
  const gapY = (rowBottom + nextTop) / 2
  return [from, { x: from.x, y: gapY }, { x: right, y: gapY }, { x: right, y: to.y }, to]
}

/** 执行一次题目；所有回执均取自浏览器，不能以发送成功代替。 */
export async function executeGridPlan({ initial, selectedCells, read, mouse, domSubmit, isClear, readResult = async () => null, armSubmission = async () => ({ ok: true }), prepare = async () => {}, emit = async () => {}, pause = sleep }) {
  let challengeId = initial.challengeId
  const stablePrompt = (value) => String(value || '')
    .replace(/\b[0-9a-f]{16,}\b/gi, ' ')
    .replace(/(下方|拖拽到这里)\s*\d{1,2}\s*$/, '$1')
    .replace(/已选(?:择)?\s*\d+\s*(?:个|张)?/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
  const sameRect = (a, b) => Boolean(a && b)
    && Math.abs(a.x - b.x) <= 1 && Math.abs(a.y - b.y) <= 1
    && Math.abs(a.width - b.width) <= 1 && Math.abs(a.height - b.height) <= 1
  const checked = async () => {
    const state = await read()
    if (!state?.ok) throw new GridActionError('probe_unavailable', state?.reason || '无法读取九宫格状态')
    if (state.challengeId !== challengeId) {
      // 兼容旧版元素探针：它把“已选数量”算进题目指纹，第一次选中就会让
      // challengeId 变一次。只要题面（去掉计数）和九格布局完全没变，就把
      // challengeId 重新绑定到当前题，继续本轮；真正换题仍然立即中止。
      const sameChallenge = state.cells?.length === 9
        && initial.cells?.length === 9
        && stablePrompt(state.prompt) === stablePrompt(initial.prompt)
        && state.cells.every((cell, i) => sameRect(cell.rect, initial.cells[i]?.rect))
      if (!sameChallenge) throw new GridActionError('challenge_changed', '题目已刷新，旧答案作废')
      const from = challengeId
      challengeId = state.challengeId
      initial.challengeId = state.challengeId
      await emit({
        stage: 'challenge_id_rebased', from, to: challengeId,
        prompt: state.prompt, reason: '仅选中计数变化，题面与九格布局未变',
      })
    }
    if (state.cells?.length !== 9 || !state.viewport?.width) throw new GridActionError('layout_unsafe', '九宫格结构已变化')
    return state
  }
  const chosen = (state) => state.cells.filter((c) => c.selected).map((c) => c.index)
  const click = async (point) => {
    await mouse('mouseMoved', point.x, point.y, 0)
    try {
      await mouse('mousePressed', point.x, point.y, 1)
      await pause(80)
    } finally { await mouse('mouseReleased', point.x, point.y, 0) }
  }
  await prepare()
  let state = await checked()
  await emit({
    stage: 'grid_start', challengeId, selectedCells, mode: state.mode,
    prompt: state.prompt, viewport: state.viewport, cells: state.cells,
    dropZone: state.dropZone, submit: state.submit,
  })
  if (state.submit.clicks > 0) throw new GridActionError('submission_pending', '此题已收到提交点击，禁止重复提交，等待结果或人工检查')
  if (chosen(state).some((n) => !selectedCells.includes(n))) {
    throw new GridActionError('selection_mismatch', '页面已有不属于本次答案的选中项，停止自动操作')
  }

  for (const index of selectedCells) {
    await prepare()
    state = await checked()
    if (state.cells[index - 1].selected) {
      await emit({ stage: 'selection_skipped', index, selected: chosen(state), challengeId })
      continue
    }
    const before = chosen(state)
    if (!state.cells[index - 1].hit) throw new GridActionError('cell_blocked', `第 ${index} 格被遮挡，停止操作`)
    if (state.mode === 'drag') {
      const path = gridDragPath(state, index)
      await mouse('mouseMoved', path[0].x, path[0].y, 0)
      try {
        await mouse('mousePressed', path[0].x, path[0].y, 1)
        for (let i = 1; i < path.length; i++) {
          const from = path[i - 1], to = path[i]
          for (const point of buildDragTrajectory({ fromX: from.x, fromY: from.y, toX: to.x, toY: to.y, steps: 6, jitterPx: 0, overshootPx: 0 }).slice(1)) {
            await mouse('mouseMoved', point.x, point.y, 1)
            await pause(12)
          }
        }
      } finally { const to = path.at(-1); await mouse('mouseReleased', to.x, to.y, 0) }
    } else {
      await click(center(state.cells[index - 1].rect))
    }
    // 只允许本步指定的编号变成选中，路过误选或点击失效立即中止。
    let accepted = false
    for (let tick = 0; tick < 6; tick++) {
      await pause(100)
      state = await checked()
      const actual = chosen(state)
      if (same(actual, [...before, index])) { accepted = true; break }
      if (!same(actual, before)) throw new GridActionError('selection_mismatch', `第 ${index} 格操作后选中集合异常`)
    }
    if (!accepted) throw new GridActionError('selection_not_received', `第 ${index} 格未变为选中，停止重放`)
    await emit({ stage: 'selection_confirmed', index, selected: chosen(state), challengeId })
  }

  // 只有确定没收到点击时才兜底；收到一次点击后禁止继续点击。
  for (const method of ['native', 'native_relocated', 'dom']) {
    await prepare()
    state = await checked()
    if (!same(chosen(state), selectedCells)) throw new GridActionError('selection_mismatch', '提交前选中集合与答案不一致')
    if (state.submit.clicks > 0) return { acknowledged: true, method: 'observed' }
    if (!state.submit.enabled || !state.submit.hit) throw new GridActionError('submit_blocked', '提交按钮禁用或被遮挡')
    if (!(await armSubmission(challengeId))?.ok) throw new GridActionError('challenge_changed', '提交回执监听未能绑定本题')
    const point = center(state.submit.rect)
    await emit({ stage: 'submit_attempt', method, point, challengeId })
    if (method === 'dom') {
      const result = await domSubmit({ challengeId, selected: selectedCells, clicks: state.submit.clicks })
      if (!result?.ok) throw new GridActionError('submit_precondition_changed', result?.reason || 'DOM 提交条件改变')
    } else {
      await click(point)
    }
    let changed = false
    let sawUnreadable = false
    for (let tick = 0; tick < 20; tick++) {
      await pause(150)
      const receipt = await readResult(challengeId)
      if (receipt?.ok && receipt.challengeId === challengeId && receipt.status === 'success' && receipt.source === 'provider_message') {
        await emit({ stage: 'verification_received', method, challengeId, receipt })
        return { acknowledged: true, method, receipt }
      }
      if (await isClear()) return { acknowledged: true, cleared: true, method }
      const after = await read()
      // 点击后站点会先显示 loading 再换题，此时九宫格探测必然短暂失败。
      // 这不是“状态未知”的停机条件，继续等下一拍，让新题加载出来。
      if (!after?.ok) { sawUnreadable = true; continue }
      // 成功动画可能先改变题面再移除弹窗，等候回执后再判换题，期间不重复提交。
      if (after.challengeId !== challengeId) { changed = true; continue }
      if (after.submit.clicks > state.submit.clicks) {
        await emit({ stage: 'submit_received', method, clicks: after.submit.clicks, trustedClicks: after.submit.trustedClicks, challengeId })
        return { acknowledged: true, method }
      }
    }
    if (sawUnreadable && !changed) {
      // loading 结束后再看一眼：能读到新 challengeId 就按换题处理，
      // 仍然读不到才报“状态未知”，由 guard 作为可重试错误继续下一轮。
      try {
        const latestState = await read()
        if (latestState?.ok && latestState.challengeId !== challengeId) changed = true
      } catch {}
    }
    if (changed) {
      // 提交后题目可能因成功动画先换题；在判失败前再读一次“最新回执”，
      // 只要站点明确返回 success 就认，避免把已成功误判成刷新。
      try {
        const latest = await readResult(null)
        if (latest?.ok && latest.status === 'success' && latest.source === 'provider_message') {
          await emit({ stage: 'verification_received_latest', challengeId: latest.challengeId || null, receipt: latest })
          return { acknowledged: true, method: 'latest_receipt', receipt: latest }
        }
      } catch {}
      throw new GridActionError('challenge_changed', '提交后题目已刷新且无成功回执，需重新识别')
    }
    await emit({ stage: 'submit_not_received', method, challengeId })
  }
  try {
    const latest = await readResult(null)
    if (latest?.ok && latest.status === 'success' && latest.source === 'provider_message') {
      await emit({ stage: 'verification_received_latest', challengeId: latest.challengeId || null, receipt: latest })
      return { acknowledged: true, method: 'latest_receipt', receipt: latest }
    }
  } catch {}
  throw new GridActionError('submit_not_received', '三种提交方式均无点击回执，停止操作并保留现场')
}
