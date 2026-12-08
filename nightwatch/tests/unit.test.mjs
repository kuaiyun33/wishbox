/**
 * 纯逻辑层单元测试。
 * 用 Node 内置 test runner，零依赖；通过 `node --test` 运行。
 */

import test from 'node:test'
import assert from 'node:assert/strict'

import {
  normalizeConfig,
  validateConfig,
  exportConfig,
  importConfig,
  buildChatUrl,
  normalizeBaseUrl,
  cloneDefaultConfig,
} from '../extension/background/lib/config.mjs'
import { maskSecret, sanitizeText, sanitizeDeep } from '../extension/background/lib/mask.mjs'
import { backoffDelayMs, createRetryBudget, createCircuitBreaker } from '../extension/background/lib/retry.mjs'
import {
  buildDragTrajectory,
  delayForStep,
  toViewportPoint,
  inViewport,
  createRandom,
  distance,
} from '../extension/background/lib/geometry.mjs'
import { parseJsonLoose, normalizeVisionResult, buildVisionPrompt, coercePoint } from '../extension/background/lib/vision.mjs'
import { fuseSignals, matchSignal, guessTypeFromText, SIGNAL_WEIGHTS, VERIFY_NETWORK_PATTERNS } from '../extension/background/lib/signals.mjs'
import {
  createJournal,
  createMemoryStore,
  TASK_STATE,
  STEP_STATE,
  fingerprint,
} from '../extension/background/lib/state.mjs'
import { createLogger } from '../extension/background/lib/log.mjs'

// ---------------- config ----------------

test('配置：默认值不含任何真实密钥', () => {
  const cfg = cloneDefaultConfig()
  assert.equal(cfg.ai.apiKey, '')
  assert.equal(cfg.ai.baseUrl, '')
  assert.equal(cfg.ai.model, '')
})

test('配置：base_url 自动补协议并去尾斜杠', () => {
  assert.equal(normalizeBaseUrl('127.0.0.1:1455/v1'), 'http://127.0.0.1:1455/v1')
  assert.equal(normalizeBaseUrl('https://api.example.com/v1//'), 'https://api.example.com/v1')
  assert.equal(normalizeBaseUrl(''), '')
})

test('配置：chat 地址拼接正确', () => {
  const cfg = normalizeConfig({ ai: { baseUrl: 'https://x.test/v1', chatPath: 'chat/completions' } })
  assert.equal(buildChatUrl(cfg), 'https://x.test/v1/chat/completions')
})

test('配置：数值被夹在安全区间', () => {
  const cfg = normalizeConfig({ retry: { maxAttemptsPerChallenge: 0, backoffFactor: 999 } })
  assert.equal(cfg.retry.maxAttemptsPerChallenge, 1)
  assert.equal(cfg.retry.backoffFactor, 10)
})

test('配置：缺少 key 时校验失败并给出字段', () => {
  const { ok, issues } = validateConfig({ ai: { baseUrl: 'https://x.test/v1', model: 'm' } })
  assert.equal(ok, false)
  assert.ok(issues.some((i) => i.field === 'ai.apiKey'))
})

test('配置：非 http 协议被拒绝', () => {
  const { ok, issues } = validateConfig({ ai: { baseUrl: 'ftp://x.test', apiKey: 'k', model: 'm' } })
  assert.equal(ok, false)
  assert.ok(issues.some((i) => i.field === 'ai.baseUrl'))
})

test('配置：导出默认打码，含密钥需显式开启', () => {
  const cfg = normalizeConfig({ ai: { baseUrl: 'https://x.test/v1', apiKey: 'sk-very-secret-value-123456', model: 'm' } })
  const masked = exportConfig(cfg)
  assert.ok(!JSON.stringify(masked).includes('sk-very-secret-value-123456'))
  const full = exportConfig(cfg, { includeSecret: true })
  assert.equal(full.ai.apiKey, 'sk-very-secret-value-123456')
})

test('配置：导入时占位符被当作未设置', () => {
  const r = importConfig({ ai: { baseUrl: 'https://x.test/v1', apiKey: '«在此填写你的 API Key»', model: 'm' } })
  assert.equal(r.ok, true)
  assert.equal(r.config.ai.apiKey, '')
  assert.equal(r.valid, false)
})

test('配置：坏 JSON 导入返回错误而不是抛异常', () => {
  const r = importConfig('{not json')
  assert.equal(r.ok, false)
  assert.match(r.error, /JSON/)
})

// ---------------- mask ----------------

test('打码：长密钥保留首尾且隐藏中段', () => {
  const s = maskSecret('sk-abcdef1234567890XYZ', 4)
  assert.ok(s.startsWith('sk-a'))
  assert.ok(s.endsWith('YZ'))
  assert.ok(s.includes('*'))
  assert.ok(!s.includes('1234567890'))
})

test('打码：短密钥整串遮住', () => {
  const s = maskSecret('short', 4)
  assert.ok(/^\*+$/.test(s))
})

test('打码：日志文本里的 Bearer / token 被擦除', () => {
  // 用明显的假密钥，避免把真实凭据写进仓库
  const fake = 'sk-test-FAKE0000FAKE1111FAKE2222FAKE33'
  const out = sanitizeText(`Authorization: Bearer ${fake}`)
  assert.ok(!out.includes('FAKE0000FAKE1111FAKE2222FAKE33'))
  assert.ok(out.includes('Bearer'))
})

test('打码：深度清洗命中敏感字段名', () => {
  const out = sanitizeDeep({ ai: { apiKey: 'abcdefghijklmnop', model: 'm' }, token: 'zzzzzzzzzzzz' })
  assert.ok(!JSON.stringify(out).includes('abcdefghijklmnop'))
  assert.ok(!JSON.stringify(out).includes('zzzzzzzzzzzz'))
  assert.equal(out.ai.model, 'm')
})

// ---------------- retry ----------------

test('退避：指数增长并封顶', () => {
  const opts = { baseMs: 1000, factor: 2, maxMs: 30000, jitter: 0 }
  assert.equal(backoffDelayMs(1, opts), 1000)
  assert.equal(backoffDelayMs(2, opts), 2000)
  assert.equal(backoffDelayMs(3, opts), 4000)
  assert.equal(backoffDelayMs(10, opts), 30000)
})

test('退避：抖动不越界', () => {
  for (let i = 1; i <= 6; i += 1) {
    for (let k = 0; k < 50; k += 1) {
      const d = backoffDelayMs(i, { baseMs: 1000, factor: 2, maxMs: 20000 })
      assert.ok(d >= 0 && d <= 20000, `越界：${d}`)
    }
  }
})

test('重试预算：次数用尽后不再允许', () => {
  const b = createRetryBudget({ maxAttempts: 3, baseMs: 10, factor: 2, jitter: 0 })
  assert.equal(b.canRetry, true)
  assert.equal(b.recordFailure().exhausted, false)
  assert.equal(b.recordFailure().exhausted, false)
  const last = b.recordFailure()
  assert.equal(last.exhausted, true)
  assert.equal(b.canRetry, false)
  assert.equal(b.attempts, 3)
})

test('重试预算：绝不无限重试', () => {
  const b = createRetryBudget({ maxAttempts: 2, baseMs: 1, factor: 1, jitter: 0 })
  let guard = 0
  while (b.canRetry && guard < 100) {
    b.recordFailure()
    guard += 1
  }
  assert.ok(guard <= 2, `循环了 ${guard} 次`)
})

test('熔断：连续失败达上限即打开，成功即复位', () => {
  const cb = createCircuitBreaker({ maxConsecutive: 2 })
  assert.equal(cb.recordFailure('a').open, false)
  assert.equal(cb.recordFailure('b').open, true)
  assert.equal(cb.isOpen, true)
  cb.recordSuccess()
  assert.equal(cb.isOpen, false)
  assert.equal(cb.consecutive, 0)
})

// ---------------- geometry ----------------

test('轨迹：落点精确等于目标', () => {
  const rnd = createRandom(42)
  for (const [dx, dy] of [[120, 0], [0, 80], [-60, 30], [300, -120]]) {
    const pts = buildDragTrajectory({ fromX: 10, fromY: 20, toX: 10 + dx, toY: 20 + dy, steps: 30, random: rnd })
    const last = pts[pts.length - 1]
    assert.ok(Math.abs(last.x - (10 + dx)) < 1e-6)
    assert.ok(Math.abs(last.y - (20 + dy)) < 1e-6)
  }
})

test('轨迹：点数受控且包含起点', () => {
  const pts = buildDragTrajectory({ fromX: 0, fromY: 0, toX: 100, toY: 0, steps: 20, random: createRandom(1) })
  assert.equal(pts.length, 21)
  assert.equal(pts[0].t, 0)
  assert.equal(pts.at(-1).t, 1)
})

test('轨迹：不是线性匀速（中段速度更快）', () => {
  const pts = buildDragTrajectory({ fromX: 0, fromY: 0, toX: 200, toY: 0, steps: 40, jitterPx: 0, overshootPx: 0, random: () => 0.5 })
  const d = (a, b) => Math.hypot(pts[a].x - pts[b].x, pts[a].y - pts[b].y)
  const midStep = d(20, 21)
  const firstStep = d(0, 1)
  const lastStep = d(39, 40)
  assert.ok(midStep > firstStep, `中段 ${midStep} 应大于起步 ${firstStep}`)
  assert.ok(midStep > lastStep, `中段 ${midStep} 应大于收尾 ${lastStep}`)
})

test('轨迹：零距离时退化为两点且不炸', () => {
  const pts = buildDragTrajectory({ fromX: 5, fromY: 5, toX: 5, toY: 5, random: createRandom(3) })
  assert.equal(pts.length, 2)
  assert.deepEqual(pts[0], { x: 5, y: 5, t: 0 })
})

test('轨迹：可复现（同种子同结果）', () => {
  const a = buildDragTrajectory({ fromX: 0, fromY: 0, toX: 99, toY: 7, steps: 25, random: createRandom(7) })
  const b = buildDragTrajectory({ fromX: 0, fromY: 0, toX: 99, toY: 7, steps: 25, random: createRandom(7) })
  assert.deepEqual(a, b)
})

test('延时：始终在给定区间内', () => {
  for (let i = 0; i < 40; i += 1) {
    const d = delayForStep(i, 40, { minMs: 6, maxMs: 18 })
    assert.ok(d >= 1 && d <= 22, `越界 ${d}`)
  }
})

test('坐标：归一化与像素两种输入都能正确换算', () => {
  const size = { width: 1000, height: 500 }
  assert.deepEqual(toViewportPoint({ x: 0.5, y: 0.5 }, size), { x: 500, y: 250 })
  assert.deepEqual(toViewportPoint({ x: 300, y: 120 }, size), { x: 300, y: 120 })
})

test('坐标：视口边界判定', () => {
  const size = { width: 800, height: 600 }
  assert.equal(inViewport({ x: 400, y: 300 }, size), true)
  assert.equal(inViewport({ x: -5, y: 300 }, size), false)
  assert.equal(inViewport({ x: 900, y: 300 }, size), false)
})

test('距离：空值不抛异常', () => {
  assert.equal(distance(null, { x: 1, y: 1 }), 0)
})

// ---------------- vision ----------------

test('解析：能抠出被文字包裹的 JSON', () => {
  const r = parseJsonLoose('好的，结果如下：{"type":"slide","target":{"x":0.1,"y":0.2}} 希望有帮助')
  assert.equal(r.type, 'slide')
  assert.equal(r.target.x, 0.1)
})

test('解析：能处理 markdown 代码块', () => {
  const r = parseJsonLoose('```json\n{"type":"click","target":{"x":1,"y":2}}\n```')
  assert.equal(r.type, 'click')
})

test('解析：字符串里带花括号不会截断', () => {
  const r = parseJsonLoose('{"type":"text","reason":"包含了 { 和 } 的说明","answer":"42"}')
  assert.equal(r.answer, '42')
})

test('解析：垃圾输入返回 null 而不是抛错', () => {
  assert.equal(parseJsonLoose('完全不是 JSON'), null)
  assert.equal(parseJsonLoose(''), null)
  assert.equal(parseJsonLoose(null), null)
})

test('坐标：兼容 {x,y} / [x,y] / "x,y" 三种写法', () => {
  assert.deepEqual(coercePoint({ x: 1, y: 2 }), { x: 1, y: 2 })
  assert.deepEqual(coercePoint([3, 4]), { x: 3, y: 4 })
  assert.deepEqual(coercePoint('5, 6'), { x: 5, y: 6 })
  assert.equal(coercePoint('abc'), null)
})

test('结果：slide 缺终点时被判为不可用（不猜）', () => {
  const r = normalizeVisionResult({ type: 'slide', target: { x: 0.2, y: 0.5 } })
  assert.equal(r.ok, false)
  assert.match(r.error, /终点/)
})

test('结果：slide 完整时可用', () => {
  const r = normalizeVisionResult({
    type: 'slide',
    target: { x: 0.2, y: 0.5 },
    releaseTarget: { x: 0.7, y: 0.5 },
    confidence: 0.9,
  })
  assert.equal(r.ok, true)
  assert.equal(r.type, 'slide')
})

test('结果：text 缺答案时不可用', () => {
  const r = normalizeVisionResult({ type: 'text', target: { x: 0.5, y: 0.5 } })
  assert.equal(r.ok, false)
  assert.match(r.error, /文字/)
})

test('结果：类型别名被归一化', () => {
  assert.equal(normalizeVisionResult({ type: 'slider', target: { x: 0, y: 0 }, releaseTarget: { x: 1, y: 0 } }).type, 'slide')
  assert.equal(normalizeVisionResult({ type: 'none' }).type, 'unknown')
})

test('结果：unknown 视为不可用', () => {
  const r = normalizeVisionResult({ type: 'unknown' })
  assert.equal(r.ok, false)
})

test('提示词：包含类型枚举与坐标约定', () => {
  const p = buildVisionPrompt({ viewport: { width: 1280, height: 720 } })
  assert.match(p, /slide/)
  assert.match(p, /归一化/)
  assert.match(p, /1280×720/)
})

// ---------------- signals ----------------

test('信号：URL 命中给分', () => {
  const r = matchSignal('url', { url: 'https://a.test/x?verify=1' })
  assert.equal(r.hit, true)
})

test('信号：网络命中 geetest', () => {
  const r = matchSignal('network', { urls: ['https://static.geetest.com/x.js', 'https://a.test/api'] })
  assert.equal(r.hit, true)
})

test('信号：普通页面不触发', () => {
  const fused = fuseSignals({ url: 'https://a.test/home', texts: ['欢迎回来', '购物车'] })
  assert.equal(fused.triggered, false)
  assert.equal(fused.score, 0)
})

test('信号：DOM 文案单路即可触发', () => {
  const fused = fuseSignals({ url: 'https://a.test/', texts: ['请拖动滑块完成拼图'] })
  assert.equal(fused.triggered, true)
  assert.ok(fused.score >= SIGNAL_WEIGHTS.dom)
})

test('信号：弱信号（仅遮罩）不足以触发', () => {
  const fused = fuseSignals({ url: 'https://a.test/', fullscreenOverlay: true })
  assert.equal(fused.triggered, false)
})

test('信号：多路叠加超过阈值', () => {
  const fused = fuseSignals({
    url: 'https://a.test/x?captcha=1',
    texts: ['安全验证'],
    networkUrls: ['https://x/geetest.js'],
  })
  assert.equal(fused.triggered, true)
  assert.ok(fused.score >= 8)
  assert.ok(fused.reasons.length >= 2)
})

test('类型提示：从文案猜类型', () => {
  assert.equal(guessTypeFromText(['请拖动滑块完成拼图']), 'slide')
  assert.equal(guessTypeFromText(['请按顺序点击下图文字']), 'grid')
  assert.equal(guessTypeFromText(['请输入验证码']), 'text')
  assert.equal(guessTypeFromText(['普通页面']), '')
})

test('bridge 是经典脚本：不得出现 import/export 语句', async () => {
  // MV3 content script 不是 module，一旦出现 import 整段脚本会 SyntaxError 而完全不执行。
  // 这个测试就是防止有人"顺手"把 signals.mjs 再 import 回来。
  const { readFileSync } = await import('node:fs')
  const { fileURLToPath } = await import('node:url')
  const { dirname, join } = await import('node:path')
  const here = dirname(fileURLToPath(import.meta.url))

  for (const rel of ['../extension/content/bridge.mjs', '../extension/injected/probe.mjs']) {
    const src = readFileSync(join(here, rel), 'utf8')
    // 去掉注释与字符串里的干扰，只看真正的语句起始
    const codeOnly = src
      .replace(/\/\*[\s\S]*?\*\//g, '')
      .split('\n')
      .filter((l) => !l.trim().startsWith('//'))
      .join('\n')
    assert.ok(!/^\s*import\s/m.test(codeOnly), `${rel} 不允许 import`)
    assert.ok(!/^\s*export\s/m.test(codeOnly), `${rel} 不允许 export`)
  }
})

test('bridge 内联的网络模式与 signals.mjs 完全一致', async () => {
  // content script 不能 import，只能复制一份常量；这个测试保证两份不会漂移。
  const { readFileSync } = await import('node:fs')
  const { fileURLToPath } = await import('node:url')
  const { dirname, join } = await import('node:path')
  const here = dirname(fileURLToPath(import.meta.url))

  const bridge = readFileSync(join(here, '../extension/content/bridge.mjs'), 'utf8')
  const block = bridge.slice(bridge.indexOf('const VERIFY_NETWORK_PATTERNS'), bridge.indexOf('])', bridge.indexOf('const VERIFY_NETWORK_PATTERNS')))
  const bridgePatterns = [...block.matchAll(/\/(?:[^/\\]|\\.)+\/[a-z]*/g)].map((m) => m[0])
  const libPatterns = VERIFY_NETWORK_PATTERNS.map((r) => r.toString())

  assert.deepEqual(bridgePatterns.sort(), libPatterns.sort(), '两处模式列表必须一致')
})

// ---------------- journal / state ----------------

test('journal：done 步骤重启后不再重放', async () => {
  const store = createMemoryStore()
  const j1 = createJournal({ read: store.read, write: store.write, taskId: 't1' })
  await j1.declareSteps(['s1', 's2', 's3'])
  const token = await j1.beginStep('s1')
  await j1.completeStep('s1', { token: token.token })

  // 新实例模拟重启
  const j2 = createJournal({ read: store.read, write: store.write, taskId: 't1' })
  assert.equal(await j2.isDone('s1'), true)
  assert.equal(await j2.nextStepIndex(), 1)
})

test('journal：已完成步骤再次 begin 不会重复执行', async () => {
  const store = createMemoryStore()
  const j = createJournal({ read: store.read, write: store.write, taskId: 't2' })
  await j.declareSteps(['a'])
  const t = await j.beginStep('a')
  await j.completeStep('a', { token: t.token })
  const again = await j.beginStep('a')
  assert.equal(again.alreadyDone, true)
  assert.equal(again.token, null)
})

test('journal：inflight 在重启后变 uncertain，不会自动重跑', async () => {
  const store = createMemoryStore()
  const j1 = createJournal({ read: store.read, write: store.write, taskId: 't3' })
  await j1.declareSteps(['x', 'y'])
  await j1.beginStep('x')
  // 模拟崩溃：没有 completeStep

  const j2 = createJournal({ read: store.read, write: store.write, taskId: 't3' })
  const { uncertain } = await j2.reconcile()
  assert.equal(uncertain.length, 1)
  assert.equal(uncertain[0].id, 'x')
  const snap = await j2.snapshot()
  assert.equal(snap.steps.x.state, STEP_STATE.UNCERTAIN)
  assert.equal(snap.state, TASK_STATE.NEEDS_REVIEW)
})

test('journal：探针确认可重跑后才回到 pending', async () => {
  const store = createMemoryStore()
  const j1 = createJournal({ read: store.read, write: store.write, taskId: 't4' })
  await j1.declareSteps(['x'])
  await j1.beginStep('x')
  const j2 = createJournal({ read: store.read, write: store.write, taskId: 't4' })
  await j2.reconcile()
  const res = await j2.resolveUncertain(async () => false)
  assert.deepEqual(res.safeToRetry, ['x'])
  const snap = await j2.snapshot()
  assert.equal(snap.steps.x.state, STEP_STATE.PENDING)
})

test('journal：探针返回 null 时保持待确认（绝不猜）', async () => {
  const store = createMemoryStore()
  const j1 = createJournal({ read: store.read, write: store.write, taskId: 't5' })
  await j1.declareSteps(['x'])
  await j1.beginStep('x')
  const j2 = createJournal({ read: store.read, write: store.write, taskId: 't5' })
  await j2.reconcile()
  const res = await j2.resolveUncertain(async () => null)
  assert.deepEqual(res.unresolved, ['x'])
  const snap = await j2.snapshot()
  assert.equal(snap.steps.x.state, STEP_STATE.UNCERTAIN)
})

test('journal：token 不匹配时拒绝完成', async () => {
  const store = createMemoryStore()
  const j = createJournal({ read: store.read, write: store.write, taskId: 't6' })
  await j.declareSteps(['a'])
  await j.beginStep('a')
  await assert.rejects(() => j.completeStep('a', { token: 'a:99' }))
})

test('journal：游标推进到第一个未完成步骤', async () => {
  const store = createMemoryStore()
  const j = createJournal({ read: store.read, write: store.write, taskId: 't7' })
  await j.declareSteps(['a', 'b', 'c'])
  const t1 = await j.beginStep('a')
  await j.completeStep('a', { token: t1.token })
  const snap = await j.snapshot()
  assert.equal(snap.cursor, 1)
})

test('journal：单实例租约互斥', async () => {
  const store = createMemoryStore()
  const j = createJournal({ read: store.read, write: store.write, taskId: 't8' })
  const first = await j.acquireLease('owner-A')
  assert.equal(first.ok, true)
  const second = await j.acquireLease('owner-B')
  assert.equal(second.ok, false)
  assert.equal(second.holder, 'owner-A')
  await j.releaseLease('owner-A')
  const third = await j.acquireLease('owner-B')
  assert.equal(third.ok, true)
})

test('指纹：相同输入稳定，不同输入不同', () => {
  assert.equal(fingerprint('abc'), fingerprint('abc'))
  assert.notEqual(fingerprint('abc'), fingerprint('abd'))
  assert.equal(fingerprint({ a: 1 }), fingerprint({ a: 1 }))
})

// ---------------- log ----------------

test('日志：字段齐全且密钥被打码', () => {
  const entries = []
  const logger = createLogger({ level: 'debug', sink: (e) => entries.push(e) })
  logger.info('vision.request', '调用 sk-wb-ABCDEFGH12345678', { apiKey: 'sk-wb-ABCDEFGH12345678' })
  assert.equal(entries.length, 1)
  const e = entries[0]
  assert.ok(e.ts && e.level === 'info' && e.event === 'vision.request')
  assert.ok(!JSON.stringify(e).includes('sk-wb-ABCDEFGH12345678'))
})

test('日志：级别过滤生效', () => {
  const entries = []
  const logger = createLogger({ level: 'warn', sink: (e) => entries.push(e) })
  logger.debug('d', '看不见')
  logger.info('i', '看不见')
  logger.warn('w', '看得见')
  assert.equal(entries.length, 1)
  assert.equal(entries[0].level, 'warn')
})

test('日志：环形缓冲不无限增长', () => {
  const logger = createLogger({ level: 'debug', capacity: 10 })
  for (let i = 0; i < 50; i += 1) logger.info('e', `msg ${i}`)
  assert.equal(logger.size(), 10)
  assert.match(logger.recent(1)[0].msg, /49/)
})

test('日志：NDJSON 每行是合法 JSON', () => {
  const logger = createLogger({ level: 'debug' })
  logger.info('a', 'x', { n: 1 })
  logger.info('b', 'y', { n: 2 })
  const lines = logger.toNdjson().split('\n')
  assert.equal(lines.length, 2)
  for (const line of lines) assert.doesNotThrow(() => JSON.parse(line))
})
