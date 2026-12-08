/**
 * 配置与地址拼装（WKWebView 版）。
 *
 * 支持 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 与
 * Google Gemini 四种协议的地址规范化与重复版本去重，同时完全兼容旧版 `buildChatUrl`。
 *
 * 硬约束不变：base_url / api_key / model 全部来自配置，源码里不留任何真实值。
 */

import {
  collapseDoubledVersion,
  defaultPathForProtocol,
  normalizeBaseAddress,
  normalizeProtocol,
  stripActionSuffixes,
} from './model_discovery.mjs'

export { defaultPathForProtocol, normalizeProtocol }

/** 去掉首尾空白；非字符串返回空串。 */
export const str = (value) => (typeof value === 'string' ? value.trim() : '')

/**
 * 归一化 base_url：补协议、去尾部斜杠。
 * 允许用户只填 `127.0.0.1:1455/v1`，自动补成 `http://...`。
 */
export function normalizeBaseUrl(raw) {
  return normalizeBaseAddress(raw)
}

/** 归一化接口路径：确保以 / 开头，缺省时跟随协议默认路径。 */
export function normalizeChatPath(raw, protocol = 'openai-completions') {
  const s = str(raw) || defaultPathForProtocol(protocol)
  return s.startsWith('/') ? s : `/${s}`
}

/**
 * 拼出完整的协议调用地址：
 * - 剥离误粘在 baseUrl 末尾的动作后缀
 * - 折叠 `/v1/v1`、`/v1beta/v1beta` 等重复版本段
 * - 对 Gemini 替换 `{model}` 占位符
 */
export function buildEndpointUrl(config, modelOverride = '') {
  const ai = config?.ai || {}
  const protocol = normalizeProtocol(ai.protocol)
  const rawBase = normalizeBaseUrl(ai.baseUrl)
  if (!rawBase) throw new Error('未配置 ai.baseUrl')
  const base = stripActionSuffixes(rawBase)
  let endpointPath = normalizeChatPath(ai.chatPath, protocol)
  const targetModel = str(modelOverride || ai.model)
  if (endpointPath.includes('{model}')) {
    const safeModel = encodeURIComponent(targetModel || 'gemini-2.5-flash')
    endpointPath = endpointPath.replace(/\{model\}/g, safeModel)
  }
  return collapseDoubledVersion(`${base}${endpointPath}`)
}

/** 兼容旧调用：拼出完整的模型调用地址。 */
export function buildChatUrl(config) {
  return buildEndpointUrl(config)
}

/** 解析主模型 + 备选兜底模型链（去空、去重、保留顺序）。 */
export function resolveModelChain(ai = {}) {
  const primary = str(ai?.model)
  const rawFallbacks = Array.isArray(ai?.fallbackModels)
    ? ai.fallbackModels
    : typeof ai?.fallbackModels === 'string'
      ? ai.fallbackModels.split(/[\n,]+/)
      : []
  const seen = new Set()
  const out = []
  for (const candidate of [primary, ...rawFallbacks]) {
    const id = str(candidate)
    if (!id || seen.has(id)) continue
    seen.add(id)
    out.push(id)
  }
  return out
}

/** 配置是否足够发起一次识别请求。 */
export function isAiConfigured(config) {
  const ai = config?.ai || {}
  return Boolean(normalizeBaseUrl(ai.baseUrl) && resolveModelChain(ai).length > 0)
}

/** 给日志用的安全摘要：永远不打印完整密钥。 */
export function describeAi(config) {
  const ai = config?.ai || {}
  const key = str(ai.apiKey)
  return {
    protocol: normalizeProtocol(ai.protocol),
    baseUrl: normalizeBaseUrl(ai.baseUrl),
    model: str(ai.model),
    fallbackModels: resolveModelChain(ai).slice(1),
    hasKey: Boolean(key),
    keyHint: key ? `${key.slice(0, 4)}***${key.slice(-2)}` : '',
  }
}
