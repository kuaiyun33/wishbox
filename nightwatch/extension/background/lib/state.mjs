/**
 * 任务 journal 与断点续跑。
 *
 * 语义（对应需求第 6 条）：
 *   - 每个步骤执行【前】先落盘一条 inflight（带 attempt、开始时间、前一状态的 hash 链）。
 *   - 步骤成功后再落盘 done。
 *   - 重启时读取 journal：done 的步骤一律跳过，绝不重放。
 *   - 存在 inflight 但没有 done 的步骤 = 上次在"执行中"被打断，状态未知。
 *     这时【绝不自动重跑】，因为外部副作用可能已经发生（比如已经点了提交）。
 *     默认把任务置为 needs_review 并通知用户，由 reconcile() 用探针函数确认后再决定。
 *   - 单实例租约：同一 taskId 同一时刻只允许一个执行者，避免两个标签页/两次唤醒同时跑。
 *
 * 存储无依赖：调用方注入 read/write（扩展里用 chrome.storage，测试里用内存 Map）。
 */

/** journal 记录里步骤的状态 */
export const STEP_STATE = Object.freeze({
  PENDING: 'pending',
  INFLIGHT: 'inflight',
  DONE: 'done',
  FAILED: 'failed',
  SKIPPED: 'skipped',
  UNCERTAIN: 'uncertain',
})

export const TASK_STATE = Object.freeze({
  IDLE: 'idle',
  RUNNING: 'running',
  PAUSED: 'paused',
  NEEDS_REVIEW: 'needs_review',
  HALTED: 'halted',
  DONE: 'done',
})

/** 简单的内容指纹：不依赖 crypto，够用于比较"这一步的目标是否变了"。 */
export function fingerprint(value) {
  const s = typeof value === 'string' ? value : JSON.stringify(value ?? null)
  let h1 = 0x811c9dc5
  let h2 = 0x01000193
  for (let i = 0; i < s.length; i += 1) {
    const c = s.charCodeAt(i)
    h1 = (h1 ^ c) * 0x01000193 >>> 0
    h2 = (h2 + c * 31) >>> 0
  }
  return `${h1.toString(16).padStart(8, '0')}${h2.toString(16).padStart(8, '0')}`
}

/**
 * 构造一个 journal 管理器。
 * @param {object} opts
 * @param {(key:string)=>Promise<any>} opts.read
 * @param {(key:string,value:any)=>Promise<void>} opts.write
 * @param {string} opts.taskId
 * @param {() => number} [opts.now]
 * @param {number} [opts.leaseTtlMs]
 */
export function createJournal({ read, write, taskId, now = () => Date.now(), leaseTtlMs = 90_000 }) {
  const key = `journal:${taskId}`
  const leaseKey = `lease:${taskId}`
  let cache = null

  const blank = () => ({
    taskId,
    state: TASK_STATE.IDLE,
    createdAt: now(),
    updatedAt: now(),
    stepOrder: [],
    steps: {},
    cursor: 0,
    attempts: {},
    lastError: null,
    haltReason: null,
    meta: {},
  })

  async function load() {
    if (cache) return cache
    const raw = await read(key)
    cache = raw && typeof raw === 'object' ? raw : blank()
    // 老记录补字段，避免升级后 undefined 崩
    cache.stepOrder = Array.isArray(cache.stepOrder) ? cache.stepOrder : []
    cache.steps = cache.steps && typeof cache.steps === 'object' ? cache.steps : {}
    cache.attempts = cache.attempts && typeof cache.attempts === 'object' ? cache.attempts : {}
    return cache
  }

  async function persist() {
    cache.updatedAt = now()
    await write(key, cache)
    return cache
  }

  return {
    get taskId() {
      return taskId
    },
    load,
    /** 一次性声明任务的全部步骤 id（幂等，可重复调用） */
    async declareSteps(stepIds, meta = {}) {
      const j = await load()
      for (const id of stepIds) {
        if (!j.steps[id]) {
          j.steps[id] = {
            id,
            state: STEP_STATE.PENDING,
            attempt: 0,
            startedAt: null,
            finishedAt: null,
            fingerprint: null,
            error: null,
          }
          j.stepOrder.push(id)
        }
        j.attempts[id] = j.attempts[id] || 0
      }
      if (meta && typeof meta === 'object') j.meta = { ...j.meta, ...meta }
      await persist()
      return j
    },

    /** 该步骤是否已经成功完成过（重启后据此跳过） */
    async isDone(stepId) {
      const j = await load()
      return j.steps[stepId]?.state === STEP_STATE.DONE
    },

    /** 找出第一个还没 done 的步骤索引，作为断点 */
    async nextStepIndex() {
      const j = await load()
      for (let i = 0; i < j.stepOrder.length; i += 1) {
        const s = j.steps[j.stepOrder[i]]
        if (!s || s.state !== STEP_STATE.DONE) return i
      }
      return j.stepOrder.length
    },

    /**
     * 标记步骤开始（必须早于真正执行副作用）。
     * 返回一个 token，后续 completeStep/failStep 用它校验，防止串台。
     */
    async beginStep(stepId, { fingerprint: fp = null } = {}) {
      const j = await load()
      const s = j.steps[stepId]
      if (!s) throw new Error(`未声明的步骤：${stepId}`)
      if (s.state === STEP_STATE.DONE) {
        return { token: null, alreadyDone: true, step: s }
      }
      j.attempts[stepId] = (j.attempts[stepId] || 0) + 1
      s.state = STEP_STATE.INFLIGHT
      s.attempt = j.attempts[stepId]
      s.startedAt = now()
      s.finishedAt = null
      s.fingerprint = fp ?? s.fingerprint
      s.error = null
      j.state = TASK_STATE.RUNNING
      await persist()
      return { token: `${stepId}:${s.attempt}`, alreadyDone: false, step: s }
    },

    async completeStep(stepId, { token = null, result = null } = {}) {
      const j = await load()
      const s = j.steps[stepId]
      if (!s) throw new Error(`未声明的步骤：${stepId}`)
      if (token && String(token) !== `${stepId}:${s.attempt}`) {
        throw new Error(`步骤 token 不匹配：${token} != ${stepId}:${s.attempt}`)
      }
      s.state = STEP_STATE.DONE
      s.finishedAt = now()
      s.error = null
      if (result !== null) s.result = result
      // 更新游标到第一个未完成步骤
      j.cursor = j.stepOrder.findIndex((id) => j.steps[id]?.state !== STEP_STATE.DONE)
      if (j.cursor < 0) j.cursor = j.stepOrder.length
      await persist()
      return s
    },

    async failStep(stepId, { error = 'unknown', terminal = false } = {}) {
      const j = await load()
      const s = j.steps[stepId]
      if (!s) throw new Error(`未声明的步骤：${stepId}`)
      s.state = STEP_STATE.FAILED
      s.finishedAt = now()
      s.error = String(error).slice(0, 800)
      j.lastError = s.error
      if (terminal) j.state = TASK_STATE.HALTED
      await persist()
      return s
    },

    /** 与验证相关的失败：步骤本身不推进，但要记录次数 */
    async recordChallengeFailure(stepId, { error = 'unknown' } = {}) {
      const j = await load()
      const s = j.steps[stepId]
      if (!s) throw new Error(`未声明的步骤：${stepId}`)
      s.lastChallengeError = String(error).slice(0, 400)
      j.lastError = s.lastChallengeError
      await persist()
      return s
    },

    async setState(state, { reason = null } = {}) {
      const j = await load()
      j.state = state
      if (reason) j.haltReason = String(reason).slice(0, 800)
      else if (state === TASK_STATE.RUNNING) j.haltReason = null
      await persist()
      return j
    },

    async setMeta(patch) {
      const j = await load()
      j.meta = { ...j.meta, ...(patch || {}) }
      await persist()
      return j
    },

    /**
     * 启动时对账：把"执行中"的步骤标为 uncertain，并返回需要人确认的清单。
     * 这是"重启不重放已完成步骤、不重复执行任务"的落地实现。
     */
    async reconcile() {
      const j = await load()
      const uncertain = []
      for (const id of j.stepOrder) {
        const s = j.steps[id]
        if (s && s.state === STEP_STATE.INFLIGHT) {
          s.state = STEP_STATE.UNCERTAIN
          s.reconciledAt = now()
          uncertain.push({ id, attempt: s.attempt, startedAt: s.startedAt, fingerprint: s.fingerprint })
        }
      }
      if (uncertain.length) {
        j.state = TASK_STATE.NEEDS_REVIEW
        j.haltReason = `上次中断时有 ${uncertain.length} 个步骤执行中，状态未知，已暂停以免重复执行`
      }
      j.lastResumeAt = now()
      await persist()
      return { uncertain, journal: j }
    },

    /**
     * 用探针确认 uncertain 步骤的真实状态。
     * probe(stepId) 返回 true = 确实已完成；false = 确实没发生，可以安全重跑。
     * 返回 null/抛错 = 无法判断，保持 needs_review，绝不猜。
     */
    async resolveUncertain(probe) {
      const j = await load()
      const resolved = { done: [], safeToRetry: [], unresolved: [] }
      for (const id of j.stepOrder) {
        const s = j.steps[id]
        if (s && s.state === STEP_STATE.UNCERTAIN) {
          let verdict = null
          try {
            verdict = await probe(id, s)
          } catch {
            verdict = null
          }
          if (verdict === true) {
            s.state = STEP_STATE.DONE
            s.finishedAt = now()
            s.resolvedBy = 'probe'
            resolved.done.push(id)
          } else if (verdict === false) {
            s.state = STEP_STATE.PENDING
            s.resolvedBy = 'probe'
            resolved.safeToRetry.push(id)
          } else {
            resolved.unresolved.push(id)
          }
        }
      }
      if (!resolved.unresolved.length) {
        j.state = TASK_STATE.PAUSED
        j.haltReason = null
      }
      j.cursor = j.stepOrder.findIndex((x) => j.steps[x]?.state !== STEP_STATE.DONE)
      if (j.cursor < 0) j.cursor = j.stepOrder.length
      await persist()
      return resolved
    },

    async snapshot() {
      const j = await load()
      return JSON.parse(JSON.stringify(j))
    },

    /** 单实例租约：抢到才允许跑 */
    async acquireLease(owner) {
      const prev = await read(leaseKey)
      const t = now()
      if (prev && prev.expiresAt > t && prev.owner !== owner) {
        return { ok: false, holder: prev.owner, expiresAt: prev.expiresAt }
      }
      await write(leaseKey, { owner, expiresAt: t + leaseTtlMs, at: t })
      return { ok: true }
    },

    async renewLease(owner) {
      const prev = await read(leaseKey)
      if (prev && prev.owner !== owner) return { ok: false, holder: prev.owner }
      await write(leaseKey, { owner, expiresAt: now() + leaseTtlMs, at: now() })
      return { ok: true }
    },

    async releaseLease(owner) {
      const prev = await read(leaseKey)
      if (prev && prev.owner === owner) await write(leaseKey, null)
      return { ok: true }
    },

    /** 清空（调试/重跑用） */
    async reset() {
      cache = blank()
      await persist()
      return cache
    },
  }
}

/** 内存版 read/write，测试与守护脚本共用。 */
export function createMemoryStore(initial = {}) {
  const map = new Map(Object.entries(initial))
  return {
    map,
    read: async (k) => (map.has(k) ? map.get(k) : null),
    write: async (k, v) => {
      map.set(k, v)
    },
    dump: () => Object.fromEntries(map.entries()),
  }
}

/**
 * chrome.storage 版 read/write。
 * 用 chrome.storage.local，容量足够且不随标签页销毁。
 */
export function createChromeStore(areaName = 'local') {
  const area = () => chrome.storage[areaName]
  return {
    read: async (k) => {
      const res = await area().get(k)
      return res[k] ?? null
    },
    write: async (k, v) => {
      if (v === null || v === undefined) await area().remove(k)
      else await area().set({ [k]: v })
    },
  }
}
