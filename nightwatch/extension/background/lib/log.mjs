/**
 * 结构化日志。
 *
 * 一条日志 = 一个 JSON 对象，字段固定：
 *   ts       ISO 时间
 *   level    debug | info | warn | error
 *   event    机器可读的事件名（见 EVENTS），便于 grep 和统计
 *   taskId   所属任务（可为空）
 *   step     所属步骤（可为空）
 *   msg      人类可读的一句话
 *   data     附加字段（已深度打码）
 *
 * 环形缓冲保留最近 N 条，供设置页/侧panel实时展示；同时通过 sink 回调交给
 * service worker 落盘（chrome.storage 分片）与转发守护脚本。
 */

import { sanitizeDeep, sanitizeText } from './mask.mjs'

export const LEVEL_WEIGHT = { debug: 10, info: 20, warn: 30, error: 40 }

export const EVENTS = Object.freeze({
  // 检测
  DETECT_SIGNAL: 'detect.signal',
  DETECT_TRIGGER: 'detect.trigger',
  DETECT_CLEARED: 'detect.cleared',
  // 识别
  VISION_REQUEST: 'vision.request',
  VISION_RESPONSE: 'vision.response',
  VISION_PARSE_FAIL: 'vision.parse_fail',
  // 操作
  ACTION_PLAN: 'action.plan',
  ACTION_TRUSTED_UNAVAILABLE: 'action.trusted_unavailable',
  ACTION_DRAG_START: 'action.drag_start',
  ACTION_DRAG_END: 'action.drag_end',
  ACTION_CLICK: 'action.click',
  ACTION_FAIL: 'action.fail',
  // 判定
  VERIFY_PASSED: 'verify.passed',
  VERIFY_FAILED: 'verify.failed',
  VERIFY_TIMEOUT: 'verify.timeout',
  // 重试
  RETRY_SCHEDULED: 'retry.scheduled',
  RETRY_EXHAUSTED: 'retry.exhausted',
  CIRCUIT_OPEN: 'circuit.open',
  // 任务
  TASK_START: 'task.start',
  TASK_STEP_INFLIGHT: 'task.step_inflight',
  TASK_STEP_DONE: 'task.step_done',
  TASK_STEP_SKIPPED: 'task.step_skipped',
  TASK_STEP_FAILED: 'task.step_failed',
  TASK_RESUME: 'task.resume',
  TASK_COMPLETE: 'task.complete',
  TASK_HALTED: 'task.halted',
  // 配置与连接
  CONFIG_SAVED: 'config.saved',
  CONFIG_IMPORTED: 'config.imported',
  CONFIG_EXPORTED: 'config.exported',
  CONNECTION_TEST: 'connection.test',
  // 守护脚本
  DAEMON_CALL: 'daemon.call',
  DAEMON_FAIL: 'daemon.fail',
  SCREENSHOT_SAVED: 'screenshot.saved',
  NOTIFY_SENT: 'notify.sent',
})

const MAX_ENTRIES = 500

export function createLogger({ level = 'info', maskKeep = 4, sink = null, now = () => new Date(), capacity = MAX_ENTRIES } = {}) {
  const buffer = []
  let minWeight = LEVEL_WEIGHT[level] ?? LEVEL_WEIGHT.info
  const listeners = new Set()

  const emit = (entry) => {
    buffer.push(entry)
    if (buffer.length > capacity) buffer.splice(0, buffer.length - capacity)
    if (sink) {
      try {
        sink(entry)
      } catch {
        // sink 失败不能影响主流程
      }
    }
    for (const fn of listeners) {
      try {
        fn(entry)
      } catch {}
    }
  }

  const log = (levelName, event, msg, data = {}, ctx = {}) => {
    const weight = LEVEL_WEIGHT[levelName] ?? LEVEL_WEIGHT.info
    if (weight < minWeight) return null
    const entry = {
      ts: now().toISOString(),
      level: levelName,
      event: String(event || 'app.event'),
      taskId: ctx.taskId || null,
      step: ctx.step || null,
      msg: sanitizeText(String(msg ?? ''), maskKeep),
      data: data && typeof data === 'object' ? sanitizeDeep(data, maskKeep) : sanitizeText(String(data ?? ''), maskKeep),
    }
    emit(entry)
    return entry
  }

  return {
    debug: (event, msg, data, ctx) => log('debug', event, msg, data, ctx),
    info: (event, msg, data, ctx) => log('info', event, msg, data, ctx),
    warn: (event, msg, data, ctx) => log('warn', event, msg, data, ctx),
    error: (event, msg, data, ctx) => log('error', event, msg, data, ctx),
    /** 直接写入一条已成型条目（用于从存储恢复历史） */
    push(entry) {
      if (entry && typeof entry === 'object') emit(entry)
    },
    /** 最近 n 条，按时间正序 */
    recent(n = 100) {
      return buffer.slice(-n)
    },
    clear() {
      buffer.length = 0
    },
    setLevel(next) {
      minWeight = LEVEL_WEIGHT[next] ?? minWeight
    },
    get level() {
      return Object.keys(LEVEL_WEIGHT).find((k) => LEVEL_WEIGHT[k] === minWeight) || 'info'
    },
    subscribe(fn) {
      listeners.add(fn)
      return () => listeners.delete(fn)
    },
    /** 导出为可 grep 的 NDJSON */
    toNdjson() {
      return buffer.map((e) => JSON.stringify(e)).join('\n')
    },
    size: () => buffer.length,
  }
}
