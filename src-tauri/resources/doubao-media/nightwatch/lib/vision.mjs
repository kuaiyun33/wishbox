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

import { buildEndpointUrl, normalizeProtocol, resolveModelChain } from './config.mjs'
import {
  ANTHROPIC_VERSION,
  isAzureHost,
  isLocalOrOllamaHost,
  validateHeaderApiKey,
} from './model_discovery.mjs'

/** 支持的验证类型 */
export const CHALLENGE_TYPES = Object.freeze(['slide', 'click', 'grid', 'text', 'unknown'])

/**
 * 提示词。刻意写得像一份"说明书"，要求模型输出极简 JSON，
 * 并要求它用归一化坐标，避免不同截图尺寸导致坐标漂移。
 */
export function buildVisionPrompt({ typeHint = '', viewport = null, extra = '' } = {}) {
  const sizeLine = viewport
    ? `页面 CSS 视口为 ${viewport.width}×${viewport.height}，截图可能因设备像素比而更大。坐标请用 0~1 的归一化值（左上角为 0,0，右下角为 1,1），不要混用 CSS 像素与截图像素。`
    : '坐标请用 0~1 的归一化值（左上角为 0,0，右下角为 1,1）。'

  return [
    '你是浏览器人机验证（CAPTCHA）界面的解析器。只描述你看到的内容，不要执行任何网络请求。',
    sizeLine,
    '',
    '需要完成两件事：',
    '1) 判断验证类型，只能是下列之一：',
    '   slide  = 有滑块，需要按住拖到缺口（拼图/滑动条）',
    '   click  = 需要点击一个或多个指定文字/图标',
    '   grid   = 从规则九宫格中选出全部符合题意的图片，操作可能是点击，也可能是拖拽',
    '   text   = 需要输入字符/算术结果/短信码',
    '   unknown= 不是验证界面，或无法判断',
    '2) 给出操作目标：',
    '   slide 类型：',
    '     - target: 滑块手柄（要按住的圆形/方形拖拽块）的中心点',
    '     - releaseTarget: 拖动结束时应到达的位置（缺口中心，或语义上的终点）',
    '     - 如果看不到缺口，releaseTarget 给 null，并把 confidence 调低',
    '   click 类型：target 给第一个要点的目标；其余目标按点击顺序放进 points 数组',
    '   grid 类型：固定九宫格按从左到右、从上到下编号 1~9，只在 selectedCells 数组返回答案编号，不输出格子、投放区或提交按钮坐标。',
    '     - 如果界面要求"拖拽到下方/拖拽到这里"这类动作，mode 给 "drag"，',
    '       mode 仅作描述，坐标和按钮由浏览器元素探针读取。',
    '     - 先准确读取题目，特别检查“不/非/没有/所有”等限定；类别、颜色、数量和动作条件必须同时满足。',
    '     - 固定编号：第一行 1,2,3；第二行 4,5,6；第三行 7,8,9。只编号原始九格，不把下方投放区缩略图或蓝框当作额外图片。',
    '     - 逐格独立检查九张图，先识别主体及关键特征，再判断是否满足完整题意；相似图片也要逐一核对，不能从一格推断其它格。',
    '     - 注意相似外形与局部裁切、物品本身与背景、用途与摆放场景的区别。背景里出现相关物体不等于主体符合条件；不要把模糊形状补成想象中的物品。',
    '     - label 必须写你实际看清的主体，不能根据题面反推。室内健身器材、家具、车辆等不要误写成鸟/动物/植物；主体不确定时 match 用 null，绝不为了凑答案猜成题目类别。',
    '     - 蓝框、叉号、已拖入或当前选中只表示操作状态，不是正确答案提示。不要照抄上一次答案，换题必须重新查看。',
    '     - 输出 cells 数组恰好九项，依次包含 index、label（简短可见物体名称）、match（true/false/null）；看不清或语义有歧义时用 null 并降低 confidence。',
    '     - 最后复核 selectedCells 恰好等于 cells 中 match=true 的编号，不能遗漏或额外选择；无需输出长篇推理，只保留可核对的观察。',
    '   click 类型有"提交/确认/确定"按钮时，把按钮中心填进 submitTarget；没有则为 null',
    '   text  类型：target 给输入框中心，answer 给应填写的字符',
    '',
    '只输出一个 JSON 对象，不要 markdown 代码块，不要解释文字：',
    '{"type":"slide|click|grid|text|unknown","target":{"x":0.0,"y":0.0},"releaseTarget":{"x":0.0,"y":0.0}|null,' +
      '"points":[{"x":0.0,"y":0.0}],"selectedCells":[1,3],"cells":[{"index":1,"label":"可见主体","match":true}],"mode":"click|drag","dropZone":{"x":0.0,"y":0.0}|null,' +
      '"submitTarget":{"x":0.0,"y":0.0}|null,"answer":"","confidence":0.0,"reason":"一句话说明你看到了什么"}',
    '',
    '注意：',
    '- 如果画面里既有滑块又有其他元素，以真正的验证控件为准。',
    '- 坐标必须落在对应控件的中心，不要给边缘。',
    '- confidence 是完整答案的可信度，不是仅识别出题型的可信度；任何一格不确定都不能给高置信度。',
    '- 九宫格只输出 type、mode、cells、selectedCells、confidence、reason，省略所有坐标字段。',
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
  const selectedCells = Array.isArray(parsed.selectedCells) ? parsed.selectedCells : []

  // "拖拽到下方"类题型需要两个额外坐标：接收区 与 提交按钮。
  // 注意不能和 releaseTarget 混用：滑块的 releaseTarget 是单个终点，
  // 而这里是一组点共用的投放区。
  const dropZone = coercePoint(parsed.dropZone ?? parsed.dropArea ?? parsed.dropzone)
  const submitTarget = coercePoint(parsed.submitTarget ?? parsed.submit ?? parsed.submitButton)
  const rawMode = String(parsed.mode ?? parsed.action ?? '').trim().toLowerCase()
  const mode = rawMode === 'drag' ? 'drag' : rawMode === 'click' ? 'click' : dropZone ? 'drag' : 'click'

  const confidenceRaw = num(parsed.confidence ?? parsed.score)
  const confidence = confidenceRaw === null ? null : Math.min(1, Math.max(0, confidenceRaw))

  const answer = typeof parsed.answer === 'string' ? parsed.answer.trim().slice(0, 200) : ''
  const reason = typeof parsed.reason === 'string' ? parsed.reason.trim().slice(0, 300) : ''

  // 结构性校验：不同类型必须有对应目标，否则就是"模型答非所问"
  const problems = []
  if (type === 'slide') {
    if (!target) problems.push('缺少滑块手柄位置')
    if (!releaseTarget) problems.push('缺少拖动终点')
  } else if (type === 'grid') {
    if (!selectedCells.length || selectedCells.some((n) => !Number.isInteger(n) || n < 1 || n > 9) || new Set(selectedCells).size !== selectedCells.length) problems.push('九宫格必须返回唯一的 1~9 答案编号')
  } else if (type === 'click') {
    if (!target && !points.length) problems.push('缺少点击目标')
    if (mode === 'drag' && !dropZone) problems.push('要求拖拽但缺少投放区位置')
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
    dropZone,
    submitTarget,
    mode,
    selectedCells,
    cells: Array.isArray(parsed.cells) ? parsed.cells.map((cell) => ({ index: cell?.index, label: String(cell?.label || '').slice(0, 100), match: cell?.match })) : [],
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

function parseImageDataUrl(imageDataUrl) {
  const s = String(imageDataUrl || '')
  const m = s.match(/^data:([^;]+);base64,([\s\S]+)$/i)
  if (!m) return { mimeType: 'image/png', base64: s }
  return { mimeType: m[1].trim() || 'image/png', base64: m[2].trim() }
}

/** 请求体构造，按协议适配 OpenAI Completions / Responses / Anthropic / Gemini。 */
export function buildRequestBody({
  model,
  prompt,
  imageDataUrl,
  temperature = 0,
  maxTokens = 900,
  protocol = 'openai-completions',
}) {
  const proto = normalizeProtocol(protocol)
  if (proto === 'openai-responses') {
    return {
      model,
      input: [
        {
          role: 'user',
          content: [
            { type: 'input_text', text: prompt },
            { type: 'input_image', image_url: imageDataUrl },
          ],
        },
      ],
      temperature,
      max_output_tokens: maxTokens,
      stream: false,
    }
  }
  if (proto === 'anthropic-messages') {
    const { mimeType, base64 } = parseImageDataUrl(imageDataUrl)
    return {
      model,
      max_tokens: maxTokens,
      temperature,
      messages: [
        {
          role: 'user',
          content: [
            {
              type: 'image',
              source: { type: 'base64', media_type: mimeType, data: base64 },
            },
            { type: 'text', text: prompt },
          ],
        },
      ],
    }
  }
  if (proto === 'google-generative-ai') {
    const { mimeType, base64 } = parseImageDataUrl(imageDataUrl)
    return {
      contents: [
        {
          role: 'user',
          parts: [
            { text: prompt },
            { inline_data: { mime_type: mimeType, data: base64 } },
          ],
        },
      ],
      generationConfig: {
        temperature,
        maxOutputTokens: maxTokens,
      },
    }
  }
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

function buildProtocolHeaders(protocol, url, apiKey, extraHeaders = {}, authMode = 'default') {
  const headers = {
    'Content-Type': 'application/json',
  }
  const proto = normalizeProtocol(protocol)
  if (apiKey) {
    if (authMode === 'bearer') {
      headers.Authorization = `Bearer ${apiKey}`
    } else if (proto === 'anthropic-messages') {
      headers['x-api-key'] = apiKey
      headers['anthropic-version'] = ANTHROPIC_VERSION
    } else if (proto === 'google-generative-ai') {
      headers['x-goog-api-key'] = apiKey
    } else {
      headers.Authorization = `Bearer ${apiKey}`
    }
    if (isAzureHost(url)) {
      headers['api-key'] = apiKey
    }
  } else if (proto === 'anthropic-messages') {
    headers['anthropic-version'] = ANTHROPIC_VERSION
  }
  if (extraHeaders && typeof extraHeaders === 'object') {
    Object.assign(headers, extraHeaders)
  }
  return headers
}

/**
 * 视觉客户端工厂。
 * 传入 config 与 logger，返回 { recognize, testConnection, call, extractContent }。
 */
export function createVisionClient({ getConfig, logger = null, fetchImpl = null, now = () => Date.now() } = {}) {
  const doFetch = fetchImpl || ((...args) => fetch(...args))

  const sendOnce = async (config, body, { model = '', signal = null, timeoutMs = null, authMode = 'default' } = {}) => {
    const protocol = normalizeProtocol(config.ai.protocol)
    const url = buildEndpointUrl(config, model || config.ai.model)
    const keyCheck = validateHeaderApiKey(config.ai.apiKey || '')
    if (!keyCheck.ok) {
      return { ok: false, status: 0, elapsedMs: 0, url, protocol, error: keyCheck.error }
    }
    const headers = buildProtocolHeaders(protocol, url, keyCheck.value, config.ai.extraHeaders, authMode)
    const controller = new AbortController()
    const budget = timeoutMs || config.ai.timeoutMs || 60_000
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
        return { ok: false, status: res.status, elapsedMs, url, protocol, error: `HTTP ${res.status}：${text.slice(0, 400)}` }
      }
      let json = null
      try {
        json = JSON.parse(text)
      } catch {
        return { ok: false, status: res.status, elapsedMs, url, protocol, error: `响应不是 JSON：${text.slice(0, 400)}` }
      }
      return { ok: true, status: res.status, elapsedMs, url, protocol, json, text }
    } catch (e) {
      const elapsedMs = now() - startedAt
      const aborted = e?.name === 'AbortError'
      return {
        ok: false,
        status: 0,
        elapsedMs,
        url,
        protocol,
        error: aborted ? `请求超时（${budget}ms）` : `网络错误：${e?.message || e}`,
        timeout: aborted,
      }
    } finally {
      clearTimeout(timer)
      if (signal) signal.removeEventListener('abort', onAbort)
    }
  }

  const call = async (body, { model = '', signal = null, timeoutMs = null } = {}) => {
    const config = getConfig()
    const protocol = normalizeProtocol(config.ai.protocol)
    const first = await sendOnce(config, body, { model, signal, timeoutMs, authMode: 'default' })
    // Anthropic / 非官方 Gemini 中转站常见兜底：原生头返回 401/403 时重试 Bearer
    const isCustomGemini =
      protocol === 'google-generative-ai' && !String(config.ai.baseUrl || '').includes('generativelanguage.googleapis.com')
    if (
      !first.ok &&
      config.ai.apiKey &&
      (first.status === 401 || first.status === 403) &&
      (protocol === 'anthropic-messages' || isCustomGemini)
    ) {
      return await sendOnce(config, body, { model, signal, timeoutMs, authMode: 'bearer' })
    }
    return first
  }

  const extractContent = (json, protocol = '') => {
    const proto = protocol ? normalizeProtocol(protocol) : ''

    if (proto === 'openai-responses' || typeof json?.output_text === 'string' || Array.isArray(json?.output)) {
      if (typeof json?.output_text === 'string' && json.output_text) return json.output_text
      if (Array.isArray(json?.output)) {
        const parts = []
        for (const item of json.output) {
          if (typeof item?.text === 'string') parts.push(item.text)
          if (Array.isArray(item?.content)) {
            for (const c of item.content) {
              if (typeof c === 'string') parts.push(c)
              else if (typeof c?.text === 'string') parts.push(c.text)
            }
          }
        }
        if (parts.length) return parts.join('')
      }
    }

    if (proto === 'anthropic-messages' || (Array.isArray(json?.content) && !json?.choices)) {
      if (Array.isArray(json?.content)) {
        return json.content
          .filter((part) => !part?.type || part.type === 'text')
          .map((part) => (typeof part === 'string' ? part : part?.text || ''))
          .join('')
      }
    }

    if (proto === 'google-generative-ai' || Array.isArray(json?.candidates)) {
      const parts = json?.candidates?.[0]?.content?.parts
      if (Array.isArray(parts)) {
        return parts.map((part) => (typeof part?.text === 'string' ? part.text : '')).join('')
      }
    }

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

  /** 按主模型 → 备选兜底模型链顺序请求；401/403 整站鉴权失败不徒劳切换。 */
  const callModelChain = async ({ models, prompt, imageDataUrl, temperature, maxTokens, signal, timeoutMs }) => {
    const config = getConfig()
    const protocol = normalizeProtocol(config.ai.protocol)
    const attempted = []
    let lastRes = null
    for (let i = 0; i < models.length; i += 1) {
      const modelId = models[i]
      attempted.push(modelId)
      const body = buildRequestBody({
        model: modelId,
        prompt,
        imageDataUrl,
        temperature,
        maxTokens,
        protocol,
      })
      logger?.debug?.('vision.model_request', `请求视觉模型 ${modelId}`, {
        model: modelId, protocol, promptChars: prompt.length,
        imageBytesApprox: Math.round(String(imageDataUrl || '').length * 0.75),
        maxTokens, timeoutMs,
      })
      const res = await call(body, { model: modelId, signal, timeoutMs })
      logger?.debug?.('vision.model_response', `视觉模型 ${modelId} 返回`, {
        model: modelId, status: res.status, elapsedMs: res.elapsedMs,
        usage: res.json?.usage || null, error: res.error || null,
      })
      if (res.ok) {
        const content = extractContent(res.json, protocol)
        if (content.trim()) {
          return {
            ...res,
            content,
            model: modelId,
            fallbackUsed: i > 0,
            attemptedModels: attempted,
          }
        }
        // HTTP 200 + 空内容不是成功：上游过载/空流时网关仍会回 200。
        // 继续尝试备用模型；全部为空时返回 ok:false，绝不能把空串交给上层当答案。
        logger?.warn(
          'vision.empty_completion',
          `模型 ${modelId} 返回 HTTP ${res.status} 但内容为空，尝试下一个模型`,
          {
            status: res.status, elapsedMs: res.elapsedMs,
            usage: res.json?.usage || null, attemptedModels: attempted,
            contentLength: content.length, responseHead: String(res.text || '').slice(0, 200),
          },
        )
        lastRes = {
          ...res,
          ok: false,
          content: '',
          emptyCompletion: true,
          error: `上游返回空响应（模型 ${modelId}，HTTP ${res.status}，无文本内容）`,
          model: modelId,
          fallbackUsed: i > 0,
          attemptedModels: attempted,
        }
        if (signal?.aborted) break
        continue
      }
      lastRes = {
        ...res,
        model: modelId,
        fallbackUsed: i > 0,
        attemptedModels: attempted,
      }
      if (signal?.aborted || res.status === 401 || res.status === 403) {
        break
      }
    }
    return lastRes || { ok: false, status: 0, elapsedMs: 0, protocol, error: '未配置可用模型', attemptedModels: attempted }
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
      const models = resolveModelChain(config.ai)
      const protocol = normalizeProtocol(config.ai.protocol)
      if (!imageDataUrl) return { ok: false, type: 'unknown', error: '缺少截图' }
      if (!config.ai.baseUrl || !models.length) {
        return { ok: false, type: 'unknown', error: '请先在设置里填写接口地址和模型名' }
      }

      const prompt = buildVisionPrompt({ typeHint, viewport, extra })
      logger?.info(
        'vision.request',
        `向视觉模型请求识别（${models[0]}${models.length > 1 ? `，兜底 ${models.length - 1} 个` : ''}）`,
        { model: models[0], fallbackCount: models.length - 1, protocol, promptChars: prompt.length, viewport, imageBytesApprox: Math.round(imageDataUrl.length * 0.75) },
        ctx,
      )

      const res = await callModelChain({
        models,
        prompt,
        imageDataUrl,
        temperature: config.ai.temperature,
        maxTokens: config.ai.maxTokens || 900,
        signal,
      })
      if (!res.ok) {
        logger?.warn('vision.response', '视觉模型调用失败', {
          status: res.status, elapsedMs: res.elapsedMs, error: res.error,
          attemptedModels: res.attemptedModels, fallbackUsed: res.fallbackUsed,
          emptyCompletion: Boolean(res.emptyCompletion), usage: res.json?.usage || null,
        }, ctx)
        return {
          ok: false, type: 'unknown', error: res.error, status: res.status,
          elapsedMs: res.elapsedMs, attemptedModels: res.attemptedModels,
          fallbackUsed: res.fallbackUsed, emptyCompletion: Boolean(res.emptyCompletion),
        }
      }

      const content = res.content ?? extractContent(res.json, protocol)
      const parsed = parseJsonLoose(content)
      if (!parsed) {
        logger?.warn('vision.parse_fail', '模型返回无法解析为 JSON', { model: res.model, elapsedMs: res.elapsedMs, head: content.slice(0, 300) }, ctx)
        return {
          ok: false,
          type: 'unknown',
          error: '模型返回的不是 JSON',
          rawText: content.slice(0, 1_000),
          elapsedMs: res.elapsedMs,
          model: res.model,
        }
      }

      const result = normalizeVisionResult(parsed, { viewport })
      result.elapsedMs = res.elapsedMs
      result.model = res.model
      result.fallbackUsed = res.fallbackUsed
      result.attemptedModels = res.attemptedModels || []
      result.status = res.status
      result.usage = res.json?.usage || null
      result.rawText = content.slice(0, 4000)
      logger?.[result.ok ? 'info' : 'warn'](
        'vision.response',
        result.ok ? `识别完成：${result.type}（${res.model}）` : `识别结果不可用：${result.error}`,
        {
          type: result.type,
          model: res.model,
          fallbackUsed: res.fallbackUsed,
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
     * 二次复核九宫格：用另一个模型只看放大后的九格图，专门核对已选/漏选。
     * 这是独立于首次识别的冗余层；复核失败不阻断主流程。
     */
    async verifyGrid({ imageDataUrl, question = '', selectedCells = [], models = [], signal = null, ctx = {}, timeoutMs = 20_000 } = {}) {
      const config = getConfig()
      const protocol = normalizeProtocol(config.ai.protocol)
      if (!imageDataUrl) return { ok: false, error: '缺少复核图' }
      const chain = Array.isArray(models) && models.length ? models : resolveModelChain(config.ai)
      if (!chain.length) return { ok: false, error: '没有可用的复核模型' }
      const selected = (Array.isArray(selectedCells) ? selectedCells : []).filter((n) => Number.isInteger(n) && n >= 1 && n <= 9)
      const prompt = [
        '你是验证码复核员。只根据附图做独立核对，不要相信任何既有答案。',
        `题目：${question || '（题面未提供）'}`,
        `首次识别选择的编号：${selected.length ? selected.join(',') : '无'}。`,
        '请逐格重新观察附图（每格上方有 1~9 编号）：',
        '1) 对首次选择中的每一格，写出你实际看到的主体 label，并判断是否真的符合题目 match；',
        '2) 再扫一遍未选格，凡明显符合题目但被漏掉的，写入 missed；',
        '3) 不要因为题面类别去猜图；看不清就 match=null，不能把室内器材/家具/车辆猜成动物或植物。',
        '只输出 JSON，不要 markdown：',
        '{"cells":[{"index":3,"label":"花","match":true}],"missed":[6],"confidence":0.0}',
      ].join('\n')
      const res = await callModelChain({
        models: chain,
        prompt,
        imageDataUrl,
        temperature: 0,
        maxTokens: 500,
        signal,
        timeoutMs,
      })
      if (!res.ok) {
        logger?.warn('vision.verify_failed', '九宫格复核调用失败', {
          status: res.status, elapsedMs: res.elapsedMs, error: res.error,
          emptyCompletion: Boolean(res.emptyCompletion), attemptedModels: res.attemptedModels,
        }, ctx)
        return { ok: false, error: res.error, status: res.status, emptyCompletion: Boolean(res.emptyCompletion), attemptedModels: res.attemptedModels }
      }
      const content = res.content ?? extractContent(res.json, protocol)
      const parsed = parseJsonLoose(content)
      if (!parsed || !Array.isArray(parsed.cells)) {
        logger?.warn('vision.verify_parse_fail', '九宫格复核返回无法解析', { model: res.model, head: content.slice(0, 300) }, ctx)
        return { ok: false, error: '复核返回不是 JSON', rawText: content.slice(0, 1000), model: res.model }
      }
      const cells = parsed.cells
        .map((item) => ({
          index: Number(item?.index),
          label: typeof item?.label === 'string' ? item.label.slice(0, 40) : null,
          match: typeof item?.match === 'boolean' ? item.match : null,
        }))
        .filter((item) => Number.isInteger(item.index) && item.index >= 1 && item.index <= 9)
      const missed = (Array.isArray(parsed.missed) ? parsed.missed : [])
        .map(Number)
        .filter((n) => Number.isInteger(n) && n >= 1 && n <= 9 && !selected.includes(n))
      const confidence = Number.isFinite(Number(parsed.confidence)) ? Math.max(0, Math.min(1, Number(parsed.confidence))) : null
      const result = {
        ok: cells.length > 0, cells, missed, confidence,
        model: res.model, status: res.status, elapsedMs: res.elapsedMs,
        usage: res.json?.usage || null, rawText: content.slice(0, 2000),
      }
      logger?.info('vision.verify_result', '九宫格二次复核完成', result, ctx)
      return result
    },

    /**
     * 测试连接：发一个极小的多模态请求，确认 base_url / 协议 / key / model 可用。
     * 用 1x1 透明 PNG，成本几乎为零；本地/Ollama 地址允许空 API Key。
     */
    async testConnection({ signal = null, model = '', singleModelOnly = false } = {}) {
      const config = getConfig()
      const protocol = normalizeProtocol(config.ai.protocol)
      if (!config.ai.baseUrl) return { ok: false, protocol, error: '接口地址为空' }
      if (!config.ai.apiKey && !isLocalOrOllamaHost(config.ai.baseUrl)) {
        return { ok: false, protocol, error: 'API Key 为空（非本机地址请先填写密钥）' }
      }
      const targetModels = model
        ? [String(model).trim()].filter(Boolean)
        : singleModelOnly
          ? [String(config.ai.model || '').trim()].filter(Boolean)
          : resolveModelChain(config.ai)
      if (!targetModels.length) return { ok: false, protocol, error: '请先选择或输入至少一个模型' }

      // 1x1 透明 PNG
      const pixel =
        'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='
      const started = now()
      const res = await callModelChain({
        models: targetModels,
        prompt: 'Reply with exactly: OK',
        imageDataUrl: pixel,
        temperature: 0,
        maxTokens: 32,
        signal,
        timeoutMs: Math.min(config.ai.timeoutMs || 60_000, 30_000),
      })
      const content = res.ok ? (res.content ?? extractContent(res.json, protocol)).trim() : ''
      const verdict = {
        ok: Boolean(res.ok && content),
        status: res.status,
        elapsedMs: now() - started,
        model: res.model || targetModels[0],
        protocol,
        endpointUrl: res.url || '',
        fallbackUsed: Boolean(res.fallbackUsed),
        attemptedModels: res.attemptedModels || targetModels,
        reply: content.slice(0, 120),
        error: res.ok ? (content ? null : '上游返回空响应') : res.error,
      }
      logger?.[res.ok ? 'info' : 'warn'](
        'connection.test',
        res.ok ? `连接成功（${verdict.model} · ${verdict.elapsedMs}ms）` : `连接失败：${verdict.error}`,
        verdict,
      )
      return verdict
    },

    /** 暴露底层调用，供守护脚本或调试页复用 */
    call,
    extractContent,
  }
}
