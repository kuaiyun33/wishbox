/**
 * 配置模型：默认值、归一化、校验、导入导出。
 *
 * 设计约束（来自用户需求）：
 *   - AI 接入完全自定义：base_url / api_key / model 都由设置页填写，源码里不留任何真实值。
 *   - 导入导出必须能带着配置走，但导出的文件里 api_key 默认打码，只有用户显式勾选"含密钥"才写真实值。
 *   - 所有数值都夹在安全区间内，避免用户填 0 或 1e9 把重试逻辑弄成空转或无限重试。
 */

/** 源码内置的空值占位。示例配置另存为不含真实密钥的模板。 */
export const EMPTY_AI = Object.freeze({
  baseUrl: '',
  apiKey: '',
  model: '',
  /** OpenAI 兼容的多模态接口路径，默认 /chat/completions。 */
  chatPath: '/chat/completions',
  /** 单次请求超时（毫秒）。 */
  timeoutMs: 60_000,
  /** 温度：视觉定位要稳定，所以默认很低。 */
  temperature: 0,
  /** 附加请求头，便于接非 OpenAI 形状的网关。 */
  extraHeaders: {},
})

export const DEFAULT_CONFIG = Object.freeze({
  version: 1,
  ai: { ...EMPTY_AI },
  /** 检测阈值与轮询节奏 */
  detection: {
    /** 内容脚本轮询 DOM 的间隔（毫秒）。 */
    pollIntervalMs: 800,
    /** 判定为"验证出现"所需的信号权重之和，见 content/detector.mjs。 */
    triggerScore: 3,
    /** 相邻两次自动处理之间的最短冷却（毫秒），避免抖动导致反复识别。 */
    cooldownMs: 4_000,
    /** 出现后等待界面稳定的时间（毫秒）再截图。 */
    settleMs: 600,
    /** 网络信号的时间窗（毫秒）：window 内出现的可疑请求会被计入。 */
    networkWindowMs: 15_000,
  },
  /** 有界重试 */
  retry: {
    maxAttemptsPerChallenge: 4,
    /** 指数退避基数（毫秒） */
    backoffBaseMs: 2_000,
    backoffFactor: 2.2,
    /** 单次退避上限（毫秒） */
    backoffMaxMs: 45_000,
    /** 同一任务连续失败多少次就整体停机 */
    maxConsecutiveTaskFailures: 3,
  },
  /** 操作层 */
  action: {
    /** 优先用 chrome.debugger 可信输入；失败再退回合成事件。 */
    preferTrustedInput: true,
    /** 拟人化轨迹的最大步数。 */
    maxTrajectorySteps: 48,
    /** 每次移动之间的最小/最大延时（毫秒）。 */
    stepDelayMinMs: 6,
    stepDelayMaxMs: 18,
    /** 点击前停顿（毫秒）。 */
    preClickDelayMs: 120,
    /** 按住后多久开始移动（毫秒）。 */
    grabDelayMs: 80,
    /** 从松手到判定结果的最长等待（毫秒）。 */
    settleAfterReleaseMs: 2_500,
  },
  /** 通过判定 */
  verify: {
    /** 松手后等待验证消失的轮询窗口（毫秒）。 */
    passWindowMs: 12_000,
    /** 连续多少次轮询都看不到验证元素才算通过。 */
    passStableTicks: 3,
    /** 出现这些文案视为明确失败，立刻进入重试而不是空等。 */
    failurePatterns: ['验证失败', '验证未通过', '请重试', '拖动滑块完成拼图', '再试一次'],
  },
  /** 断点续跑 */
  resume: {
    /** true 时，扩展启动会把上次 inflight 的步骤标为"待确认"，不直接重放。 */
    reconcileInflight: true,
  },
  /** 日志 */
  logging: {
    level: 'info',
    /** 失败截图是否留档（交给守护脚本落盘） */
    captureFailures: true,
    /** 日志里密钥的打码保留位数 */
    maskKeep: 4,
  },
  /** 与守护脚本的本地通道 */
  daemon: {
    enabled: true,
    endpoint: 'http://127.0.0.1:1456',
    /** 低位端口随机 token，守护脚本启动时写入，扩展首次连接时取一次并缓存。 */
    token: '',
  },
  /** 作用域：只在这些域上启用（避免扩展影响别的站点） */
  scope: {
    /** 空数组 = 不限制；建议只填目标站点，减少误报。 */
    hosts: [],
  },
})

const clamp = (value, min, max, fallback) => {
  const n = Number(value)
  if (!Number.isFinite(n)) return fallback
  return Math.min(max, Math.max(min, n))
}

/** 去掉首尾空白；非字符串返回空串。 */
export const str = (value) => (typeof value === 'string' ? value.trim() : '')

/**
 * 归一化 base_url：补协议、去尾部斜杠；允许用户只填 127.0.0.1:1455/v1。
 * 空值原样返回空串，交给校验层报错。
 */
export function normalizeBaseUrl(raw) {
  let s = str(raw)
  if (!s) return ''
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(s)) s = `http://${s}`
  s = s.replace(/\/+$/, '')
  return s
}

/** 归一化接口路径：确保以 / 开头。 */
export function normalizeChatPath(raw) {
  const s = str(raw) || EMPTY_AI.chatPath
  return s.startsWith('/') ? s : `/${s}`
}

/** 默认模板被 Object.freeze 了，深拷贝一份可写的。 */
export function cloneDefaultConfig() {
  return JSON.parse(JSON.stringify(DEFAULT_CONFIG))
}

/**
 * 把任意输入归一化成一个合法配置。
 * 不抛错：非法字段回落到默认值，由 validateConfig 单独报告问题，UI 可以同时显示"已保存"和"有问题"。
 */
export function normalizeConfig(input = {}) {
  const base = cloneDefaultConfig()
  const src = input && typeof input === 'object' ? input : {}

  const ai = src.ai && typeof src.ai === 'object' ? src.ai : {}
  base.ai.baseUrl = normalizeBaseUrl(ai.baseUrl)
  base.ai.apiKey = str(ai.apiKey)
  base.ai.model = str(ai.model)
  base.ai.chatPath = normalizeChatPath(ai.chatPath)
  base.ai.timeoutMs = clamp(ai.timeoutMs, 3_000, 300_000, EMPTY_AI.timeoutMs)
  base.ai.temperature = clamp(ai.temperature, 0, 2, 0)
  base.ai.extraHeaders =
    ai.extraHeaders && typeof ai.extraHeaders === 'object' && !Array.isArray(ai.extraHeaders)
      ? Object.fromEntries(
          Object.entries(ai.extraHeaders)
            .filter(([k, v]) => str(k) && typeof v === 'string')
            .map(([k, v]) => [str(k), v]),
        )
      : {}

  const det = src.detection && typeof src.detection === 'object' ? src.detection : {}
  base.detection.pollIntervalMs = clamp(det.pollIntervalMs, 200, 10_000, DEFAULT_CONFIG.detection.pollIntervalMs)
  base.detection.triggerScore = clamp(det.triggerScore, 1, 20, DEFAULT_CONFIG.detection.triggerScore)
  base.detection.cooldownMs = clamp(det.cooldownMs, 0, 120_000, DEFAULT_CONFIG.detection.cooldownMs)
  base.detection.settleMs = clamp(det.settleMs, 0, 10_000, DEFAULT_CONFIG.detection.settleMs)
  base.detection.networkWindowMs = clamp(det.networkWindowMs, 1_000, 300_000, DEFAULT_CONFIG.detection.networkWindowMs)

  const retry = src.retry && typeof src.retry === 'object' ? src.retry : {}
  base.retry.maxAttemptsPerChallenge = clamp(retry.maxAttemptsPerChallenge, 1, 20, DEFAULT_CONFIG.retry.maxAttemptsPerChallenge)
  base.retry.backoffBaseMs = clamp(retry.backoffBaseMs, 100, 120_000, DEFAULT_CONFIG.retry.backoffBaseMs)
  base.retry.backoffFactor = clamp(retry.backoffFactor, 1, 10, DEFAULT_CONFIG.retry.backoffFactor)
  base.retry.backoffMaxMs = clamp(retry.backoffMaxMs, 1_000, 900_000, DEFAULT_CONFIG.retry.backoffMaxMs)
  base.retry.maxConsecutiveTaskFailures = clamp(
    retry.maxConsecutiveTaskFailures,
    1,
    20,
    DEFAULT_CONFIG.retry.maxConsecutiveTaskFailures,
  )

  const action = src.action && typeof src.action === 'object' ? src.action : {}
  base.action.preferTrustedInput = action.preferTrustedInput !== false
  base.action.maxTrajectorySteps = clamp(action.maxTrajectorySteps, 4, 400, DEFAULT_CONFIG.action.maxTrajectorySteps)
  base.action.stepDelayMinMs = clamp(action.stepDelayMinMs, 0, 500, DEFAULT_CONFIG.action.stepDelayMinMs)
  base.action.stepDelayMaxMs = clamp(action.stepDelayMaxMs, 0, 1_000, DEFAULT_CONFIG.action.stepDelayMaxMs)
  if (base.action.stepDelayMaxMs < base.action.stepDelayMinMs) {
    base.action.stepDelayMaxMs = base.action.stepDelayMinMs
  }
  base.action.preClickDelayMs = clamp(action.preClickDelayMs, 0, 5_000, DEFAULT_CONFIG.action.preClickDelayMs)
  base.action.grabDelayMs = clamp(action.grabDelayMs, 0, 5_000, DEFAULT_CONFIG.action.grabDelayMs)
  base.action.settleAfterReleaseMs = clamp(
    action.settleAfterReleaseMs,
    200,
    60_000,
    DEFAULT_CONFIG.action.settleAfterReleaseMs,
  )

  const verify = src.verify && typeof src.verify === 'object' ? src.verify : {}
  base.verify.passWindowMs = clamp(verify.passWindowMs, 500, 120_000, DEFAULT_CONFIG.verify.passWindowMs)
  base.verify.passStableTicks = clamp(verify.passStableTicks, 1, 20, DEFAULT_CONFIG.verify.passStableTicks)
  if (Array.isArray(verify.failurePatterns)) {
    const list = verify.failurePatterns.map(str).filter(Boolean)
    if (list.length) base.verify.failurePatterns = list
  }

  const resume = src.resume && typeof src.resume === 'object' ? src.resume : {}
  base.resume.reconcileInflight = resume.reconcileInflight !== false

  const logging = src.logging && typeof src.logging === 'object' ? src.logging : {}
  base.logging.level = ['debug', 'info', 'warn', 'error'].includes(logging.level) ? logging.level : 'info'
  base.logging.captureFailures = logging.captureFailures !== false
  base.logging.maskKeep = clamp(logging.maskKeep, 0, 16, 4)

  const daemon = src.daemon && typeof src.daemon === 'object' ? src.daemon : {}
  base.daemon.enabled = daemon.enabled !== false
  base.daemon.endpoint = normalizeBaseUrl(daemon.endpoint) || DEFAULT_CONFIG.daemon.endpoint
  base.daemon.token = str(daemon.token)

  const scope = src.scope && typeof src.scope === 'object' ? src.scope : {}
  base.scope.hosts = Array.isArray(scope.hosts)
    ? scope.hosts
        .map((h) => str(h).toLowerCase())
        .filter(Boolean)
    : []

  return base
}

/**
 * 校验配置，返回问题清单。
 * 每条 { field, message }，UI 直接按 field 标红。
 */
export function validateConfig(config) {
  const issues = []
  const c = normalizeConfig(config)

  if (!c.ai.baseUrl) {
    issues.push({ field: 'ai.baseUrl', message: '请填写接口地址（base_url）' })
  } else {
    try {
      const u = new URL(c.ai.baseUrl)
      if (!/^https?:$/.test(u.protocol)) {
        issues.push({ field: 'ai.baseUrl', message: '只支持 http 或 https 地址' })
      }
    } catch {
      issues.push({ field: 'ai.baseUrl', message: '地址格式不正确' })
    }
  }

  if (!c.ai.apiKey) issues.push({ field: 'ai.apiKey', message: '请填写 API Key' })
  if (!c.ai.model) issues.push({ field: 'ai.model', message: '请填写模型名' })

  if (c.retry.backoffMaxMs < c.retry.backoffBaseMs) {
    issues.push({ field: 'retry.backoffMaxMs', message: '退避上限不能小于基数' })
  }

  return { ok: issues.length === 0, issues, config: c }
}

/** 拼出完整的 chat/completions 地址。 */
export function buildChatUrl(config) {
  const c = config.ai
  return `${c.baseUrl}${normalizeChatPath(c.chatPath)}`
}

/**
 * 导出配置。
 * includeSecret=false 时把 api_key 打码，避免把真实密钥写进可分享的文件。
 */
export function exportConfig(config, { includeSecret = false } = {}) {
  const c = normalizeConfig(config)
  const out = JSON.parse(JSON.stringify(c))
  out.exportedAt = new Date().toISOString()
  out.exportedBy = 'nightwatch'
  if (!includeSecret) {
    out.ai.apiKey = c.ai.apiKey ? '«在此填写你的 API Key»' : ''
    out.daemon.token = ''
  }
  return out
}

/**
 * 导入配置：接受导出的 JSON 文本或对象。
 * 打码占位符会被视为"未设置"，避免把占位符当成真 Key 发出去。
 */
export function importConfig(raw) {
  let obj = raw
  if (typeof raw === 'string') {
    try {
      obj = JSON.parse(raw)
    } catch (e) {
      return { ok: false, error: `JSON 解析失败：${e.message}`, config: null }
    }
  }
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
    return { ok: false, error: '配置必须是一个 JSON 对象', config: null }
  }
  const placeholder = /^«.*»$/
  const normalized = normalizeConfig(obj)
  if (placeholder.test(normalized.ai.apiKey)) normalized.ai.apiKey = ''
  const { ok, issues } = validateConfig(normalized)
  return { ok: true, config: normalized, issues, valid: ok }
}
