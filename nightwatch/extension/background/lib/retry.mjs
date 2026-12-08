/**
 * 有界重试与指数退避。
 *
 * 用户要求：失败要有界重试，次数可配、指数退避，超过上限就停下并通知，绝不无限重试。
 * 这里只放纯计算，不碰定时器，方便单测。
 */

/**
 * 第 attempt 次（从 1 开始）失败后应等待多久。
 * 公式：base * factor^(attempt-1)，带 ±20% 抖动，封顶 maxMs。
 * 抖动是为了避免多个工位在同一时刻齐步重试。
 */
export function backoffDelayMs(attempt, { baseMs = 2_000, factor = 2.2, maxMs = 45_000, jitter = 0.2, random = Math.random } = {}) {
  const n = Math.max(1, Math.floor(Number(attempt) || 1))
  const raw = baseMs * Math.pow(factor, n - 1)
  const jittered = raw * (1 + (random() * 2 - 1) * jitter)
  return Math.round(Math.min(maxMs, Math.max(0, jittered)))
}

/**
 * 重试累加器：一次"挑战"对应一个实例。
 * canRetry 为 false 时调用方必须停机，而不是继续空转。
 */
export function createRetryBudget(options = {}) {
  const maxAttempts = Math.max(1, Math.floor(Number(options.maxAttempts) || 3))
  const jitter = options.jitter ?? 0.2
  const random = options.random || Math.random
  let attempts = 0

  return {
    get attempts() {
      return attempts
    },
    get maxAttempts() {
      return maxAttempts
    },
    get exhausted() {
      return attempts >= maxAttempts
    },
    /** 还能不能再来一次 */
    get canRetry() {
      return attempts < maxAttempts
    },
    /** 记录一次失败，返回下一次该等多久；已用完则返回 { delayMs: 0, exhausted: true } */
    recordFailure() {
      attempts += 1
      if (attempts >= maxAttempts) return { delayMs: 0, exhausted: true, attempt: attempts }
      return {
        delayMs: backoffDelayMs(attempts, { ...options, jitter, random }),
        exhausted: false,
        attempt: attempts,
      }
    },
    reset() {
      attempts = 0
    },
  }
}

/**
 * 连续任务失败熔断：同一任务连续失败 maxConsecutive 次之后整体停机。
 * 与"单次挑战重试次数"是两个维度：前者防单点抖动，后者防系统性坏掉。
 */
export function createCircuitBreaker({ maxConsecutive = 3, now = () => Date.now() } = {}) {
  let consecutive = 0
  let openedAt = null
  let lastError = null
  const limit = Math.max(1, Math.floor(Number(maxConsecutive) || 3))

  return {
    get consecutive() {
      return consecutive
    },
    get isOpen() {
      return openedAt !== null
    },
    get openedAt() {
      return openedAt
    },
    get lastError() {
      return lastError
    },
    recordSuccess() {
      consecutive = 0
      openedAt = null
      lastError = null
      return { open: false }
    },
    recordFailure(error) {
      consecutive += 1
      lastError = error ? String(error).slice(0, 500) : 'unknown'
      if (consecutive >= limit) {
        openedAt = now()
        return { open: true, consecutive, limit }
      }
      return { open: false, consecutive, limit }
    },
    /** 人工确认后重新合闸 */
    reset() {
      consecutive = 0
      openedAt = null
      lastError = null
    },
  }
}
