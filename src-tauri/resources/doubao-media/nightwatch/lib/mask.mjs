/**
 * 密钥打码。
 *
 * 规则（宁可多打，不可漏打）：
 *   - 短密钥（<= 2 * keep）整串打星，避免"留 4 位"等于把短密码全暴露。
 *   - 长密钥保留前 keep 位和后 2 位，中间用 * 填充，长度不变，便于肉眼比对是不是同一把 key。
 *   - 额外提供 sanitize()：把任意字符串/对象里疑似密钥的片段擦掉，用于日志和错误上报。
 */

const STAR = '*'

/** 只给单个密钥打码。 */
export function maskSecret(secret, keep = 4) {
  const s = typeof secret === 'string' ? secret : ''
  if (!s) return ''
  const k = Math.max(0, Math.min(16, Number(keep) || 0))
  if (k === 0) return STAR.repeat(Math.min(s.length, 8))
  // 太短就整串遮掉，避免等于公布
  if (s.length <= k * 2) return STAR.repeat(Math.max(4, Math.min(s.length, 12)))
  const head = s.slice(0, k)
  const tail = s.slice(-2)
  const middle = STAR.repeat(Math.max(3, s.length - k - 2))
  return `${head}${middle}${tail}`
}

/** 常见密钥前缀：sk-、wb-、ak-、Bearer 后的串，以及 URL 里的 token=。 */
const KEY_PATTERNS = [
  /\b(sk|wb|ak|pk|api|key)[-_][A-Za-z0-9_-]{8,}/gi,
  /\bBearer\s+[A-Za-z0-9._~+/=-]{8,}/gi,
  /\b(token|apikey|api_key|access_token|secret)=([^&\s]{8,})/gi,
]

/**
 * 把文本里疑似密钥的片段替换成打码形式。
 * 该函数是日志层的最后一道闸，所有落盘/上屏的消息都要过一遍。
 */
export function sanitizeText(text, keep = 4) {
  let out = typeof text === 'string' ? text : String(text ?? '')
  for (const re of KEY_PATTERNS) {
    out = out.replace(re, (match, ...groups) => {
      if (/^Bearer/i.test(match)) {
        const token = match.replace(/^Bearer\s+/i, '')
        return `Bearer ${maskSecret(token, keep)}`
      }
      if (groups[1] !== undefined && /^(token|apikey|api_key|access_token|secret)$/i.test(groups[0] || '')) {
        return `${groups[0]}=${maskSecret(groups[1], keep)}`
      }
      return maskSecret(match, keep)
    })
  }
  return out
}

/**
 * 深度清洗：对象里任何叫 apiKey / token / authorization 的字段都打码，
 * 其余字符串值过 sanitizeText。用于把配置或请求快照安全地写进日志。
 */
export function sanitizeDeep(value, keep = 4, depth = 0) {
  if (depth > 6) return '«嵌套过深»'
  if (value === null || value === undefined) return value
  if (typeof value === 'string') return sanitizeText(value, keep)
  if (typeof value === 'number' || typeof value === 'boolean') return value
  if (Array.isArray(value)) return value.map((v) => sanitizeDeep(v, keep, depth + 1))
  if (typeof value === 'object') {
    const out = {}
    for (const [k, v] of Object.entries(value)) {
      if (/^(apikey|api_key|authorization|token|secret|password)$/i.test(k)) {
        out[k] = typeof v === 'string' ? maskSecret(v, keep) : '«已打码»'
      } else {
        out[k] = sanitizeDeep(v, keep, depth + 1)
      }
    }
    return out
  }
  return String(value)
}
