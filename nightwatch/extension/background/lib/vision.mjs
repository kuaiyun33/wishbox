/**
 * 视觉识别客户端：完全自定义的 OpenAI 兼容多模态调用。
 *
 * 硬约束：
 *   - base_url / api_key / model 全部来自配置，源码与示例里没有任何真实值。
 *   - 只发两类东西：截图（data URL）+ 提示词。不发送页面 HTML、Cookie 或用户数据。
 *   - 解析必须严格：模型返回的必须是 JSON；解析失败要能降级到"从自由文本里抠 JSON"，
 *     再失败就明确报错并交给重试逻辑，绝不猜一个坐标去乱点。
 *
 * 返回统一形状：
 *   { ok, type, target, releaseTarget, alternativeTargets, confidence, reason, raw }
 *   type: slide | click | grid | text | unknown
 */

import { buildChatUrl } from './config.mjs'

/** 支持的验证类型 */
export const CHALLENGE_TYPES = Object.freeze(['slide', 'click', 'grid', 'text', 'unknown'])

/**
 * 提示词。刻意写得像一份"说明书"，要求模型输出极简 JSON，
 * 并要求它用归一化坐标，避免不同截图尺寸导致坐标漂移。
 */
export function buildVisionPrompt({ typeHint = '', viewport = null, extra = '' } = {}) {
  const sizeLine = viewport
    ? `截图尺寸为 ${viewport.width}×${viewport.height} 像素，坐标请用 0~1 的归一化值（左上角为 0,0，右下角为 1,1）。`
    : '坐标请用 0~1 的归一化值（左上角为 0,0，右下角为 1,1）。'

  return [
    '你是浏览器人机验证（CAPTCHA）界面的解析器。只描述你看到的内容，不要执行任何网络请求。',
    sizeLine,
    '',
    '需要完成两件事：',
    '1) 判断验证类型，只能是下列之一：',
    '   slide  = 有滑块，需要按住拖到缺口（拼图/滑动条）',
    '   click  = 需要点击一个或多个指定文字/图标',
    '   grid   = 需要按顺序点击网格里的图片格子',
    '   text   = 需要输入字符/算术结果/短信码',
    '   unknown= 不是验证界面，或无法判断',
    '2) 给出操作目标：',
    '   slide 类型：',
    '     - target: 滑块手柄（要按住的圆形/方形拖拽块）的中心点',
    '     - releaseTarget: 拖动结束时应到达的位置（缺口中心，或语义上的终点）',
    '     - 如果看不到缺口，releaseTarget 给 null，并把 confidence 调低',
    '   click 类型：target 给第一个要点的目标；其余目标按点击顺序放进 points 数组',
    '   grid  类型：points 按要求的点击顺序给出每个格子的中心，target 给第一个',
    '   text  类型：target 给输入框中心，answer 给应填写的字符',
    '',
    '只输出一个 JSON 对象，不要 markdown 代码块，不要解释文字：',
    '{"type":"slide|click|grid|text|unknown","target":{"x":0.0,"y":0.0},"releaseTarget":{"x":0.0,"y":0.0}|null,' +
      '"points":[{"x":0.0,"y":0.0}],"answer":"","confidence":0.0,"reason":"一句话说明你看到了什么"}',
    '',
    '注意：',
    '- 如果画面里既有滑块又有其他元素，以真正的验证控件为准。',
    '- 坐标必须落在对应控件的中心，不要给边缘。',
    '- confidence 是 0~1 的实数，低于 0.5 表示你自己也不确定。',
    typeHint ? `- 提示：检测层初步判断为 ${typeHint}，请以画面为准，可以推翻它。` : '',
    extra ? `- 补充说明：${extra}` : '',
  ]
    .filter((line) => line !== '')
    .join('\n')
}

/**
 * 从严到松地解析 JSON：直接 parse → 去代码块 → 抠第一个平衡花括号块。
 */
export function parseJsonLoose(text) {
  const s = String(text ?? '').trim()
  if (!s) return null

  const tryParse = (candidate) => {
    try {
      const v = JSON.parse(candidate)
      return v && typeof v === 'object' ? v : null
    } catch {
      return null
    }
  }

  const direct = tryParse(s)
  if (direct) return direct

  // 去掉 ```json ... ``` 包装
  const fence = s.match(/```(?:json)?\s*([\s\S]*?)```/i)
  if (fence) {
    const inner = tryParse(fence[1].trim())
    if (inner) return inner
  }

  // 从第一个 { 开始做括号配平（要跳过字符串内的括号）
  const start = s.indexOf('{')
  if (start < 0) return null
  let depth = 0
  let inStr = false
  let esc = false
  for (let i = start; i < s.length; i += 1) {
    const ch = s[i]
    if (inStr) {
      if (esc) esc = false
      else if (ch === '\\') esc = true
      else if (ch === '"') inStr = false
      continue
    }
    if (ch === '"') inStr = true
    else if (ch === '{') depth += 1
    else if (ch === '}') {
      depth -= 1
      if (depth === 0) return tryParse(s.slice(start, i + 1))
    }
  }
  return null
}

const num = (v) => {
  const n = typeof v === 'string' ? Number(v.trim()) : Number(v)
  return Number.isFinite(n) ? n : null
}

/**
 * 把任意点转成 {x,y}，非法返回 null。
 * 兼容 {x,y} / [x,y] / "x,y" 三种写法，因为不同模型各有偏好。
 */
export function coercePoint(raw) {
  if (!raw) return null
  if (Array.isArray(raw)) {
    const x = num(raw[0])
    const y = num(raw[1])
    return x === null || y === null ? null : { x, y }
  }
  if (typeof raw === 'string') {
    const m = raw.match(/(-?\d+(?:\.\d+)?)\s*[,，]\s*(-?\d+(?:\.\d+)?)/)
    if (!m) return null
    return { x: Number(m[1]), y: Number(m[2]) }
  }
  if (typeof raw === 'object') {
    const x = num(raw.x ?? raw.left ?? raw.cx)
    const y = num(raw.y ?? raw.top ?? raw.cy)
    return x === null || y === null ? null : { x, y }
  }
  return null
}

/**
 * 归一化模型输出。任何可疑字段都会被丢弃而不是硬塞默认值。
 */
export function normalizeVisionResult(parsed, { viewport = null } = {}) {
  if (!parsed || typeof parsed !== 'object') {
    return { ok: false, error: '模型没有返回可解析的 JSON 对象', type: 'unknown' }
  }

  const rawType = String(parsed.type ?? parsed.kind ?? parsed.challengeType ?? '').trim().toLowerCase()
  const alias = {
    slider: 'slide',
    drag: 'slide',
    puzzle: 'slide',
    click_captcha: 'click',
    point: 'click',
    image: 'grid',
    select: 'grid',
    input: 'text',
    sms: 'text',
    arithmetic: 'text',
    none: 'unknown',
    not_captcha: 'unknown',
  }
  const type = CHALLENGE_TYPES.includes(rawType) ? rawType : alias[rawType] || 'unknown'

  const target = coercePoint(parsed.target ?? parsed.handle ?? parsed.start ?? parsed.from)
  const releaseTarget = coercePoint(parsed.releaseTarget ?? parsed.end ?? parsed.to ?? parsed.dropTarget ?? parsed.gap)

  const rawPoints = Array.isArray(parsed.points) ? parsed.points : Array.isArray(parsed.targets) ? parsed.targets : []
  const points = rawPoints.map(coercePoint).filter(Boolean)

  const confidenceRaw = num(parsed.confidence ?? parsed.score)
  const confidence = confidenceRaw === null ? null : Math.min(1, Math.max(0, confidenceRaw))

  const answer = typeof parsed.answer === 'string' ? parsed.answer.trim().slice(0, 200) : ''
  const reason = typeof parsed.reason === 'string' ? parsed.reason.trim().slice(0, 300) : ''

  // 结构性校验：不同类型必须有对应目标，否则就是"模型答非所问"
  const problems = []
  if (type === 'slide') {
    if (!target) problems.push('缺少滑块手柄位置')
    if (!releaseTarget) problems.push('缺少拖动终点')
  } else if (type === 'click' || type === 'grid') {
    if (!target && !points.length) problems.push('缺少点击目标')
  } else if (type === 'text') {
    if (!target) problems.push('缺少输入框位置')
    if (!answer) problems.push('缺少要填写的文字')
  } else if (type === 'unknown') {
    problems.push('模型认为画面里没有验证控件')
  }

  const result = {
    ok: problems.length === 0,
    type,
    target,
    releaseTarget,
    points: points.length ? points : target ? [target] : [],
    answer,
    confi: undefined,
    confidence,
    reason,
    viewport,
    raw: parsed,
    error: problems.length ? problems.join('；') : null,
  }
  delete result.confi
  return result
}

/** 请求体构造，单独抽出便于测试与打印。 */
export function buildRequestBody({ model, prompt, imageDataUrl, temperature = 0, maxTokens = 900 }) {
  return {
    model,
    messages: [
      {
        role: 'user',
        content: [
          { type: 'text', text: prompt },
          { type: 'image_url', image_url: { url: imageDataUrl } },
        ],
      },
    ],
    temperature,
    max_tokens: maxTokens,
    stream: false,
  }
}

/**
 * 视觉客户端工厂。
 * 传入 config 与 logger，返回 { recognize, testConnection }。
 */
export function createVisionClient({ getConfig, logger = null, fetchImpl = null, now = () => Date.now() } = {}) {
  const doFetch = fetchImpl || ((...args) => fetch(...args))

  const call = async (body, { signal = null, timeoutMs = null } = {}) => {
    const config = getConfig()
    const url = buildChatUrl(config)
    const headers = {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${config.ai.apiKey}`,
      ...(config.ai.extraHeaders || {}),
    }
    const controller = new AbortController()
    const budget = timeoutMs || config.ai.timeoutMs
    const timer = setTimeout(() => controller.abort(), budget)
    const onAbort = () => controller.abort()
    if (signal) signal.addEventListener('abort', onAbort, { once: true })
    const startedAt = now()
    try {
      const res = await doFetch(url, {
        method: 'POST',
        headers,
        body: JSON.stringify(body),
        signal: controller.signal,
      })
      const text = await res.text()
      const elapsedMs = now() - startedAt
      if (!res.ok) {
        return { ok: false, status: res.status, elapsedMs, error: `HTTP ${res.status}：${text.slice(0, 400)}` }
      }
      let json = null
      try {
        json = JSON.parse(text)
      } catch {
        return { ok: false, status: res.status, elapsedMs, error: `响应不是 JSON：${text.slice(0, 400)}` }
      }
      return { ok: true, status: res.status, elapsedMs, json, text }
    } catch (e) {
      const elapsedMs = now() - startedAt
      const aborted = e?.name === 'AbortError'
      return {
        ok: false,
        status: 0,
        elapsedMs,
        error: aborted ? `请求超时（${budget}ms）` : `网络错误：${e?.message || e}`,
        timeout: aborted,
      }
    } finally {
      clearTimeout(timer)
      if (signal) signal.removeEventListener('abort', onAbort)
    }
  }

  const extractContent = (json) => {
    const choice = json?.choices?.[0]
    const content = choice?.message?.content
    if (typeof content === 'string') return content
    // 某些网关会返回分段 content
    if (Array.isArray(content)) {
      return content
        .map((part) => (typeof part === 'string' ? part : part?.text || part?.content || ''))
        .join('')
    }
    return ''
  }

  return {
    /**
     * 识别一张验证截图。
     * @param {object} p
     * @param {string} p.imageDataUrl  data:image/png;base64,...
     * @param {string} [p.typeHint]
     * @param {{width:number,height:number}} [p.viewport]
     */
    async recognize({ imageDataUrl, typeHint = '', viewport = null, extra = '', signal = null, ctx = {} } = {}) {
      const config = getConfig()
      if (!imageDataUrl) return { ok: false, type: 'unknown', error: '缺少截图' }
      if (!config.ai.baseUrl || !config.ai.model) {
        return { ok: false, type: 'unknown', error: '请先在设置里填写接口地址和模型名' }
      }

      const prompt = buildVisionPrompt({ typeHint, viewport, extra })
      const body = buildRequestBody({
        model: config.ai.model,
        prompt,
        imageDataUrl,
        temperature: config.ai.temperature,
      })

      logger?.info(
        'vision.request',
        `向视觉模型请求识别（${config.ai.model}）`,
        { model: config.ai.model, promptChars: prompt.length, viewport, imageBytesApprox: Math.round(imageDataUrl.length * 0.75) },
        ctx,
      )

      const res = await call(body, { signal })
      if (!res.ok) {
        logger?.warn('vision.response', '视觉模型调用失败', { status: res.status, elapsedMs: res.elapsedMs, error: res.error }, ctx)
        return { ok: false, type: 'unknown', error: res.error, status: res.status, elapsedMs: res.elapsedMs }
      }

      const content = extractContent(res.json)
      const parsed = parseJsonLoose(content)
      if (!parsed) {
        logger?.warn('vision.parse_fail', '模型返回无法解析为 JSON', { elapsedMs: res.elapsedMs, head: content.slice(0, 300) }, ctx)
        return {
          ok: false,
          type: 'unknown',
          error: '模型返回的不是 JSON',
          rawText: content.slice(0, 1_000),
          elapsedMs: res.elapsedMs,
        }
      }

      const result = normalizeVisionResult(parsed, { viewport })
      result.elapsedMs = res.elapsedMs
      result.usage = res.json?.usage || null
      logger[result.ok ? 'info' : 'warn'](
        'vision.response',
        result.ok ? `识别完成：${result.type}` : `识别结果不可用：${result.error}`,
        {
          type: result.type,
          confidence: result.confidence,
          target: result.target,
          releaseTarget: result.releaseTarget,
          reason: result.reason,
          elapsedMs: res.elapsedMs,
        },
        ctx,
      )
      return result
    },

    /**
     * 测试连接：发一个极小的多模态请求，确认 base_url / key / model 三者都对。
     * 用 1x1 透明 PNG，成本几乎为零。
     */
    async testConnection({ signal = null } = {}) {
      const config = getConfig()
      if (!config.ai.baseUrl) return { ok: false, error: '接口地址为空' }
      if (!config.ai.apiKey) return { ok: false, error: 'API Key 为空' }
      if (!config.ai.model) return { ok: false, error: '模型名为空' }

      // 1x1 透明 PNG
      const pixel =
        'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='
      const body = buildRequestBody({
        model: config.ai.model,
        prompt: 'Reply with exactly: OK',
        imageDataUrl: pixel,
        maxTokens: 16,
      })
      const started = now()
      const res = await call(body, { signal, timeoutMs: Math.min(config.ai.timeoutMs, 30_000) })
      const content = res.ok ? extractContent(res.json) : ''
      const verdict = {
        ok: res.ok,
        status: res.status,
        elapsedMs: now() - started,
        model: config.ai.model,
        reply: content.slice(0, 120),
        error: res.ok ? null : res.error,
      }
      logger?.[res.ok ? 'info' : 'warn'](
        'connection.test',
        res.ok ? `连接成功（${verdict.elapsedMs}ms）` : `连接失败：${verdict.error}`,
        verdict,
      )
      return verdict
    },

    /** 暴露底层调用，供守护脚本或调试页复用 */
    call,
    extractContent,
  }
}
