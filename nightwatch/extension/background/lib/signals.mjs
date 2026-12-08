/**
 * 多路信号融合判定（字节变量都在这里，保持纯函数）。
 *
 * 四路信号，互为兜底：
 *   1. url       —— 地址栏出现验证相关路径 / 查询参数（最便宜，最不可伪造）
 *   2. dom       —— 页面里出现验证控件（iframe / 容器 / 文案），主路径
 *   3. network   —— 页面发出了验证服务的请求（阿里云、极验、Turnstile 等）
 *   4. presence  —— 页面"不再响应"或出现全屏遮罩：视觉信号弱但覆盖面广
 *
 * 任何一路命中都只给分，不到阈值不动作，避免误触。
 * 超过阈值后仍然要求：画面里能看到验证（由注入脚本二次确认），否则只记录不操作。
 */

/** 单路信号的权重。可调，但默认值经过"宁可漏报少一点、误报更少"的取舍。 */
export const SIGNAL_WEIGHTS = Object.freeze({
  url: 4,
  dom: 5,
  network: 3,
  presence: 1,
})

/** 已知验证服务的请求特征。命中即认为页面正在做人机校验。 */
export const VERIFY_NETWORK_PATTERNS = Object.freeze([
  /captcha/i,
  /verify/i,
  /secsdk/i,
  /ttcaptcha/i,
  /geetest/i,
  /aliyuncaptcha/i,
  /baxia/i,
  /cf-challenge/i,
  /challenges\.cloudflare\.com/i,
  /hcaptcha/i,
  /recaptcha/i,
  /turnstile/i,
  /shumei/i,
  /fengkong/i,
  /riskcontrol/i,
  /smcaptcha/i,
])

/** 地址栏特征 */
export const VERIFY_URL_PATTERNS = Object.freeze([
  /[?&#](verify|captcha|challenge|seccheck)=/i,
  /\/verify(?:\/|$|\?)/i,
  /\/captcha(?:\/|$|\?)/i,
  /\/(?:sec|security)\/challenge/i,
])

/** DOM 里常见的验证容器选择器（大小写不敏感用 [class*="x" i] 写法） */
export const VERIFY_DOM_SELECTORS = Object.freeze([
  'iframe[src*="captcha" i]',
  'iframe[src*="verify" i]',
  'iframe[src*="geetest" i]',
  'iframe[src*="challenges.cloudflare.com" i]',
  '[id*="captcha" i]',
  '[class*="captcha" i]',
  '[id*="geetest" i]',
  '[class*="geetest" i]',
  '[id*="aliyunCaptcha" i]',
  '[class*="aliyun-captcha" i]',
  '[class*="secsdk" i]',
  '[class*="tt-verify" i]',
  '[class*="verify-modal" i]',
  '[class*="slide-verify" i]',
  '[class*="captcha_verify" i]',
  '[data-testid*="captcha" i]',
])

/** 判定文案：这些字样出现在可见弹层里，基本可以认定是验证 */
export const VERIFY_TEXT_PATTERNS = Object.freeze([
  /安全验证/,
  /人机验证/,
  /身份验证/,
  /请完成(?:下方|以下)?验证/,
  /拖动(?:滑块|下方滑块)/,
  /向右(?:滑动|拖动)/,
  /请按住滑块/,
  /请按顺序点击/,
  /点击(?:图中|下图)?(?:的)?(?:依次|顺序)/,
  /验证你是真人/,
  /请选择所有符合/,
  /并拖拽到下方/,
  /拖拽到这里/,
  /完成拼图/,
  /滑动(?:以)?验证/,
  /verify you are human/i,
  /complete the (?:security )?check/i,
  /drag the slider/i,
])

/**
 * 判定一路信号是否命中。
 * @param {'url'|'dom'|'network'|'presence'} kind
 * @param {object} payload
 */
export function matchSignal(kind, payload = {}) {
  if (kind === 'url') {
    const url = String(payload.url || '')
    const hit = VERIFY_URL_PATTERNS.find((re) => re.test(url))
    return hit ? { hit: true, detail: `URL 命中 ${hit}` } : { hit: false }
  }
  if (kind === 'network') {
    const urls = Array.isArray(payload.urls) ? payload.urls : []
    for (const u of urls) {
      const s = String(u || '')
      const hit = VERIFY_NETWORK_PATTERNS.find((re) => re.test(s))
      if (hit) return { hit: true, detail: `网络请求命中 ${hit}：${s.slice(0, 120)}` }
    }
    return { hit: false }
  }
  if (kind === 'dom') {
    const texts = Array.isArray(payload.texts) ? payload.texts : []
    const matchedSelectors = Array.isArray(payload.selectors) ? payload.selectors : []
    if (matchedSelectors.length) {
      return { hit: true, detail: `DOM 命中 ${matchedSelectors.slice(0, 3).join(', ')}` }
    }
    for (const t of texts) {
      const s = String(t || '').replace(/\s+/g, ' ').trim()
      if (!s || s.length > 600) continue
      const hit = VERIFY_TEXT_PATTERNS.find((re) => re.test(s))
      if (hit) return { hit: true, detail: `文案命中 ${hit}` }
    }
    return { hit: false }
  }
  if (kind === 'presence') {
    // 全屏遮罩 + 页面停摆：弱信号，单独不足以触发
    if (payload.fullscreenOverlay && payload.pageStalled) {
      return { hit: true, detail: '出现全屏遮罩且页面停止响应' }
    }
    if (payload.fullscreenOverlay) return { hit: true, detail: '出现全屏遮罩' }
    return { hit: false }
  }
  return { hit: false }
}

/**
 * 融合多路信号，得到是否触发以及可解释的明细。
 *
 * @param {object} signals
 * @param {string} [signals.url]
 * @param {string[]} [signals.networkUrls]
 * @param {string[]} [signals.domSelectors]
 * @param {string[]} [signals.texts]
 * @param {boolean} [signals.fullscreenOverlay]
 * @param {boolean} [signals.pageStalled]
 * @param {number} [triggerScore=3]
 */
export function fuseSignals(signals = {}, { triggerScore = 3 } = {}) {
  const results = []
  let score = 0

  const urlHit = matchSignal('url', { url: signals.url })
  if (urlHit.hit) {
    score += SIGNAL_WEIGHTS.url
  }
  results.push({ kind: 'url', weight: SIGNAL_WEIGHTS.url, ...urlHit })

  const domHit = matchSignal('dom', { selectors: signals.domSelectors, texts: signals.texts })
  if (domHit.hit) score += SIGNAL_WEIGHTS.dom
  results.push({ kind: 'dom', weight: SIGNAL_WEIGHTS.dom, ...domHit })

  const netHit = matchSignal('network', { urls: signals.networkUrls })
  if (netHit.hit) score += SIGNAL_WEIGHTS.network
  results.push({ kind: 'network', weight: SIGNAL_WEIGHTS.network, ...netHit })

  const presenceHit = matchSignal('presence', {
    fullscreenOverlay: signals.fullscreenOverlay,
    pageStalled: signals.pageStalled,
  })
  if (presenceHit.hit) score += SIGNAL_WEIGHTS.presence
  results.push({ kind: 'presence', weight: SIGNAL_WEIGHTS.presence, ...presenceHit })

  const hits = results.filter((r) => r.hit)
  return {
    triggered: score >= triggerScore,
    score,
    threshold: triggerScore,
    hits: hits.map((h) => ({ kind: h.kind, weight: h.weight, detail: h.detail })),
    reasons: hits.map((h) => h.detail),
    results,
  }
}

/**
 * 从页面可见文案里粗略判断验证类型，作为视觉模型的提示词 hint。
 * 只是提示，最终类型以视觉模型输出为准。
 */
export function guessTypeFromText(texts = []) {
  const text = texts.filter(Boolean).join(' ').replace(/\s+/g, ' ')
  if (!text) return ''
  if (/拖动|滑块|向右滑|按住滑块|拼图/.test(text)) return 'slide'
  if (/请按顺序点击|依次点击|点击图中|点击下图/.test(text)) return 'grid'
  if (/请选择所有符合|选择所有|选出所有/.test(text)) return 'grid'
  if (/输入|填写|短信|验证码|字符|计算/.test(text)) return 'text'
  return ''
}
