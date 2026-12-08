/**
 * 编排器：检测命中之后的一切决策。
 *
 * 一次"挑战"的完整生命周期：
 *   截图 → 视觉识别 → 目标点反验 → 执行动作 → 复检通过 → 记录
 *                    ↘ 视觉失败 → 用 DOM 几何兜底
 *   ↖ 动作失败/未通过 → 有界重试（指数退避）
 *   ↖ 重试用尽 → 通知 + 停机（不再重试）
 *
 * 三条硬规则：
 *   1. 任何坐标在执行前都要"反验"——落在视口内、落在可见元素上。做不到就不点。
 *   2. 一次挑战内的重试次数与整个任务的连续失败次数分开计数。
 *   3. 每次动作前后都截一张图，失败必须留档。
 */

import { createRetryBudget, createCircuitBreaker } from './retry.mjs'
import { buildDragTrajectory, delayForStep, toViewportPoint, inViewport, createRandom } from './geometry.mjs'
import { guessTypeFromText } from './signals.mjs'

export const OUTCOME = Object.freeze({
  PASSED: 'passed',
  RETRY: 'retry',
  FAILED: 'failed',
  RESOLVED_BY_DOM: 'resolved_by_dom',
})

/**
 * 反验一个目标点：必须在视口内，且该位置确实有元素。
 * @param {(args:{x:number,y:number}) => Promise<any>} hitTest 回到页面执行 elementFromPoint
 */
export async function validateTarget(point, viewport, hitTest) {
  if (!point) return { ok: false, reason: '没有目标点' }
  if (!inViewport(point, viewport)) {
    return { ok: false, reason: `目标点 (${Math.round(point.x)},${Math.round(point.y)}) 不在视口内` }
  }
  if (!hitTest) return { ok: true, soft: true }
  try {
    const res = await hitTest({ x: point.x, y: point.y })
    if (!res || res.error) return { ok: false, reason: `反验失败：${res?.error || '未知'}` }
    const tag = String(res.element?.tag || '').toLowerCase()
    if (!tag || tag === 'body' || tag === 'html') {
      return { ok: false, reason: `目标点落在 ${tag || '空'} 上，不像验证控件` }
    }
    return { ok: true, element: res.element }
  } catch (e) {
    return { ok: false, reason: `反验异常：${String(e?.message || e)}` }
  }
}

/**
 * 编排器工厂。
 *
 * @param {object} deps
 * @param {() => object} deps.getConfig
 * @param {object} deps.logger
 * @param {object} deps.vision
 * @param {object} deps.daemon
 * @param {(args:object)=>Promise<any>} deps.captureViewport  → 返回 base64
 * @param {(tabId:number, args:object)=>Promise<any>} deps.trustedInput
 * @param {(args:object)=>Promise<any>} deps.syntheticAction
 * @param {(args:{x:number,y:number})=>Promise<any>} deps.hitTest
 * @param {()=>Promise<any>} deps.readProbe
 * @param {(args:object)=>Promise<any>} [deps.onNotify]
 * @param {number} [deps.seed]
 */
export function createOrchestrator({
  getConfig,
  logger,
  vision,
  daemon,
  captureViewport,
  trustedInput,
  syntheticAction,
  hitTest,
  readProbe,
  onNotify = null,
  seed = undefined,
  now = () => Date.now(),
  sleep = (ms) => new Promise((r) => setTimeout(r, ms)),
} = {}) {
  const breaker = createCircuitBreaker({ maxConsecutive: getConfig().retry.maxConsecutiveTaskFailures })
  let lastHandledAt = 0
  const random = createRandom(seed ?? Math.floor(Math.random() * 0xffffffff))

  /**
   * 决定用什么输入路径。
   * 返回 { path, result }，path ∈ trusted | synthetic | none
   */
  async function executePlan(plan, tabId, config, ctx) {
    const preferTrusted = config.action.preferTrustedInput

    if (preferTrusted && plan.trusted) {
      try {
        const r = await plan.trusted()
        if (r?.ok !== false) return { path: 'trusted', result: r }
        logger.warn('action.fail', `可信输入失败，降级到合成事件：${r?.error || '未知'}`, { plan: plan.kind }, ctx)
      } catch (e) {
        logger.warn('action.trusted_unavailable', `可信输入不可用，降级到合成事件：${String(e?.message || e)}`, {}, ctx)
      }
    }
    if (plan.synthetic) {
      const r = await plan.synthetic()
      return { path: 'synthetic', result: r }
    }
    return { path: 'none', result: { ok: false, error: '没有可用的输入路径' } }
  }

  /** 等待验证消失：连续 N 拍都看不到才算通过。 */
  async function waitForClear({ config, ctx }) {
    const deadline = now() + config.verify.passWindowMs
    let stable = 0
    let lastProbe = null
    while (now() < deadline) {
      await sleep(Math.min(600, Math.max(200, config.detection.pollIntervalMs * 0.5)))
      const probe = await readProbe()
      lastProbe = probe
      if (!probe) continue // 页面在导航，继续等
      const stillThere = Array.isArray(probe.candidates) && probe.candidates.length > 0
      if (!stillThere) {
        stable += 1
        if (stable >= config.verify.passStableTicks) {
          logger.info('verify.passed', '验证已消失，判定通过', { stable, ticks: config.verify.passStableTicks }, ctx)
          return { passed: true, probe }
        }
      } else {
        stable = 0
        // 明确的失败文案：立刻返回失败，不空等
        const text = (probe.texts || []).join(' ')
        const hit = config.verify.failurePatterns.find((p) => text.includes(p))
        if (hit) {
          logger.warn('verify.failed', `页面提示失败：${hit}`, { pattern: hit }, ctx)
          return { passed: false, probe, reason: hit, explicit: true }
        }
      }
    }
    logger.warn('verify.timeout', `等待 ${config.verify.passWindowMs}ms 仍未通过`, {}, ctx)
    return { passed: false, probe: lastProbe, reason: 'timeout' }
  }

  /**
   * 处理一次挑战。
   * @param {object} p
   * @param {number} p.tabId
   * @param {object} p.probe 检测时的探针快照
   * @param {object} [p.journal] 可选，传入则按步骤记账
   * @param {string} [p.taskId]
   * @param {string} [p.stepId]
   */
  async function handleChallenge({ tabId, probe, journal = null, taskId = null, stepId = null } = {}) {
    const config = getConfig()
    const ctx = { taskId, step: stepId }

    const cooldownOk = now() - lastHandledAt >= config.detection.cooldownMs
    if (!cooldownOk) {
      logger.debug('detect.signal', '冷却期内，暂不处理', { remainingMs: config.detection.cooldownMs - (now() - lastHandledAt) }, ctx)
      return { status: 'cooldown' }
    }
    lastHandledAt = now()

    if (breaker.isOpen) {
      logger.warn('circuit.open', '熔断器已打开，拒绝继续处理', { lastError: breaker.lastError }, ctx)
      return { status: 'circuit_open', lastError: breaker.lastError }
    }

    const budget = createRetryBudget({
      maxAttempts: config.retry.maxAttemptsPerChallenge,
      baseMs: config.retry.backoffBaseMs,
      factor: config.retry.backoffFactor,
      maxMs: config.retry.backoffMaxMs,
      random,
    })

    const history = []
    let lastOutcome = null

    while (budget.canRetry) {
      const attempt = budget.attempts + 1
      logger.info('detect.trigger', `开始处理验证（第 ${attempt}/${budget.maxAttempts} 次）`, {
        score: probe?.fused?.score,
        reasons: probe?.fused?.reasons,
        vendor: probe?.vendor,
      }, ctx)

      // ---- 1. 截图 ----
      let shot = null
      try {
        shot = await captureViewport({ tabId })
      } catch (e) {
        logger.warn('action.fail', `截图失败：${String(e?.message || e)}`, {}, ctx)
      }
      if (!shot) {
        const step = budget.recordFailure()
        history.push({ attempt, error: 'capture_failed' })
        if (step.exhausted) break
        logger.warn('retry.scheduled', `截图失败，${step.delayMs}ms 后重试`, { delayMs: step.delayMs }, ctx)
        await sleep(step.delayMs)
        continue
      }

      // ---- 2. 视觉识别 ----
      const freshProbe = (await readProbe()) || probe
      const typeHint = guessTypeFromText(freshProbe?.texts || [])
      const viewport = freshProbe?.viewport || probe?.viewport || null

      let ident = await vision.recognize({
        imageDataUrl: `data:image/png;base64,${shot}`,
        typeHint,
        viewport,
        ctx,
      })

      let plan = null
      let planSource = 'vision'

      // ---- 3. 视觉失败 → DOM 几何兜底 ----
      if (!ident?.ok) {
        logger.warn('vision.parse_fail', `视觉识别不可用（${ident?.error || '未知'}），尝试 DOM 几何兜底`, {}, ctx)
        const geo = await syntheticAction({ op: 'sliderGeometry' })
        if (geo?.found) {
          ident = {
            ok: true,
            type: 'slide',
            target: { x: geo.handle.x, y: geo.handle.y },
            releaseTarget: {
              x: geo.handle.x + geo.maxDx,
              y: geo.handle.y,
            },
            confidence: 0.5,
            reason: `DOM 几何兜底：手柄 ${geo.handle.selector}，轨道宽 ${geo.track.width}`,
          }
          planSource = 'dom'
          logger.info('action.plan', '已用 DOM 几何生成拖拽方案', { maxDx: geo.maxDx }, ctx)
        }
      }

      // ---- 4. 构造方案 ----
      plan = await buildPlan({ ident, tabId, viewport, config, ctx })
      if (!plan) {
        const step = budget.recordFailure()
        history.push({ attempt, error: ident?.error || 'no_plan' })
        if (step.exhausted) break
        logger.warn('retry.scheduled', `无法生成动作方案，${step.delayMs}ms 后重试`, { delayMs: step.delayMs, reason: ident?.error }, ctx)
        await sleep(step.delayMs)
        continue
      }

      // ---- 5. 执行 ----
      const exec = await executePlan(plan, tabId, config, ctx)
      if (!exec.result || exec.result.ok === false) {
        logger.warn('action.fail', `动作执行失败（${exec.path}）：${exec.result?.error || '未知'}`, { plan: plan.kind }, ctx)
        await captureAndArchive({ tabId, label: `fail-action-${attempt}`, config, ctx })
        const step = budget.recordFailure()
        history.push({ attempt, error: exec.result?.error || 'action_failed', path: exec.path })
        if (step.exhausted) break
        await sleep(step.delayMs)
        continue
      }

      // ---- 6. 复检 ----
      await sleep(config.action.settleAfterReleaseMs)
      const verdict = await waitForClear({ config, ctx })

      if (verdict.passed) {
        breaker.recordSuccess()
        const outcome = planSource === 'dom' ? OUTCOME.RESOLVED_BY_DOM : OUTCOME.PASSED
        logger.info('verify.passed', '验证处理完成', { attempt, path: exec.path, source: planSource }, ctx)
        return { status: outcome, attempt, path: exec.path, planSource, history, plan: plan.describe }
      }

      // ---- 7. 未通过：留档 + 退避 ----
      await captureAndArchive({ tabId, label: `fail-verify-${attempt}`, config, ctx })
      const step = budget.recordFailure()
      history.push({ attempt, error: verdict.reason || 'verify_failed', path: exec.path })
      if (verdict.explicit) {
        logger.warn('verify.failed', '页面明确提示验证失败', { pattern: verdict.reason }, ctx)
      }
      if (step.exhausted) {
        lastOutcome = { status: OUTCOME.FAILED, attempt, history }
        break
      }
      logger.warn('retry.scheduled', `第 ${attempt} 次未通过，${step.delayMs}ms 后重试`, {
        delayMs: step.delayMs,
        nextAttempt: step.attempt + 1,
      }, ctx)
      await sleep(step.delayMs)
    }

    // ---- 重试用尽 ----
    const final = lastOutcome || { status: OUTCOME.FAILED, attempt: budget.attempts, history }
    logger.error('retry.exhausted', `已重试 ${budget.attempts} 次仍未通过，停止并通知`, {
      attempts: budget.attempts,
      lastError: final.history?.[final.history.length - 1]?.error,
    }, ctx)

    await captureAndArchive({ tabId, label: 'failure-final', config, ctx })

    const opened = breaker.recordFailure(`验证重试 ${budget.attempts} 次未通过`)
    await notifyUser({
      title: 'Nightwatch：验证未能通过',
      message: `已尝试 ${budget.attempts} 次仍未通过，任务已停止。${opened.open ? '连续失败过多，已熔断。' : ''}`,
      level: 'error',
      config,
      ctx,
    })
    if (opened.open) {
      logger.error('circuit.open', '连续失败次数达到上限，熔断停机', { consecutive: opened.consecutive }, ctx)
    }
    return { ...final, circuitOpen: opened.open, attempts: budget.attempts }
  }

  /** 根据识别结果构造可执行的方案，含反验。 */
  async function buildPlan({ ident, tabId, viewport, config, ctx }) {
    if (!ident?.ok) return null
    const vp = viewport?.width ? viewport : await readProbe().then((p) => p?.viewport).catch(() => null)

    if (ident.type === 'slide') {
      const from = toViewportPoint(ident.target, vp)
      const to = toViewportPoint(ident.releaseTarget, vp)
      if (!from || !to) return null

      // 反验起点
      const v = await validateTarget(from, vp, hitTest)
      if (!v.ok) {
        logger.warn('action.plan', `滑块起点反验失败：${v.reason}`, { from }, ctx)
        return null
      }

      const points = buildDragTrajectory({
        fromX: from.x,
        fromY: from.y,
        toX: to.x,
        toY: to.y,
        steps: config.action.maxTrajectorySteps,
        random,
      })
      const delays = points.map((_, i) =>
        delayForStep(i, points.length, {
          minMs: config.action.stepDelayMinMs,
          maxMs: config.action.stepDelayMaxMs,
          random,
        }),
      )

      logger.info('action.plan', `拖拽方案：(${Math.round(from.x)},${Math.round(from.y)}) → (${Math.round(to.x)},${Math.round(to.y)})，${points.length} 步`, {
        dx: Math.round(to.x - from.x),
        dy: Math.round(to.y - from.y),
        steps: points.length,
        confidence: ident.confidence,
      }, ctx)

      return {
        kind: 'drag',
        describe: { type: 'slide', from, to, steps: points.length },
        trusted: () => trustedInput({ op: 'drag', tabId, from, points, delays, grabDelayMs: config.action.grabDelayMs }),
        synthetic: () =>
          syntheticAction({
            op: 'drag',
            fromX: from.x,
            fromY: from.y,
            points,
            stepDelayMinMs: config.action.stepDelayMinMs,
            stepDelayMaxMs: config.action.stepDelayMaxMs,
          }),
      }
    }

    if (ident.type === 'click' || ident.type === 'grid') {
      const targets = (ident.points?.length ? ident.points : [ident.target])
        .map((p) => toViewportPoint(p, vp))
        .filter(Boolean)
      if (!targets.length) return null
      for (const t of targets) {
        const v = await validateTarget(t, vp, hitTest)
        if (!v.ok) {
          logger.warn('action.plan', `点击目标反验失败：${v.reason}`, { t }, ctx)
          return null
        }
      }
      logger.info('action.plan', `点击方案：${targets.length} 个目标`, { count: targets.length }, ctx)
      return {
        kind: 'click',
        describe: { type: ident.type, targets },
        trusted: async () => {
          for (const t of targets) {
            await trustedInput({ op: 'click', tabId, x: t.x, y: t.y })
            await sleep(180 + random() * 220)
          }
          return { ok: true }
        },
        synthetic: async () => {
          for (const t of targets) {
            const r = await syntheticAction({ op: 'click', x: t.x, y: t.y })
            if (r?.ok === false) return r
            await sleep(180 + random() * 220)
          }
          return { ok: true }
        },
      }
    }

    if (ident.type === 'text') {
      const point = toViewportPoint(ident.target, vp)
      const text = String(ident.answer || '')
      if (!point || !text) return null
      const v = await validateTarget(point, vp, hitTest)
      if (!v.ok) {
        logger.warn('action.plan', `输入框反验失败：${v.reason}`, { point }, ctx)
        return null
      }
      logger.info('action.plan', '输入方案', { chars: text.length }, ctx)
      return {
        kind: 'type',
        describe: { type: 'text', point, chars: text.length },
        trusted: () => trustedInput({ op: 'type', tabId, x: point.x, y: point.y, text }),
        synthetic: () => syntheticAction({ op: 'type', x: point.x, y: point.y, text }),
      }
    }

    logger.warn('action.plan', `不支持的验证类型：${ident.type}`, {}, ctx)
    return null
  }

  async function captureAndArchive({ tabId, label, config, ctx }) {
    if (!config.logging.captureFailures) return
    try {
      const data = await captureViewport({ tabId })
      if (!data) return
      await daemon.saveScreenshot({
        dataBase64: data,
        taskId: ctx.taskId,
        step: ctx.step,
        label,
      })
    } catch (e) {
      logger.debug('daemon.fail', `截图留档失败：${String(e?.message || e)}`, {}, ctx)
    }
  }

  async function notifyUser({ title, message, level = 'info', config, ctx }) {
    try {
      await daemon.notify({ title, message, level })
    } catch {}
    if (onNotify) {
      try {
        await onNotify({ title, message, level, ctx })
      } catch {}
    }
  }

  return {
    handleChallenge,
    buildPlan,
    waitForClear,
    get breaker() {
      return breaker
    },
    resetCooldown() {
      lastHandledAt = 0
    },
  }
}
