/**
 * 验证证据包（trace）测试。
 *
 * 用户要求：每次验证都要留下**完整详细**的日志，包括截图。
 * 这个测试就是保证：一次验证处理结束后，目录里必须有
 * 时间线、截图、最终结论——少一样都能被发现。
 */

import test from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const RES = path.resolve(__dirname, '../../src-tauri/resources/doubao-media')

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'nw-trace-'))
process.env.DOUBAO_MEDIA_DATA_DIR = tmp

const { createTrace } = await import(path.join(RES, 'nightwatch/integrate.mjs'))

test('证据包：生成独立目录，含 trace.json / result.json / 截图', () => {
  const t = createTrace({ accountId: 'acc_demo', cdpPort: 9227, trigger: 'test' })
  t.add('background_start', { cdpPort: 9227 })
  const shot = t.saveShot('attempt-1-before', Buffer.from('png-bytes').toString('base64'))
  assert.ok(shot, '截图应保存成功')
  t.add('vision_result', { type: 'grid', mode: 'drag', confidence: 0.99, pointsCount: 6 })
  t.add('action_executed', { kind: 'grid_drag', native: true })
  const dir = t.finish({ status: 'passed', passed: true })

  const files = fs.readdirSync(dir)
  assert.ok(files.includes('trace.json'), '必须有 trace.json')
  assert.ok(files.includes('result.json'), '必须有 result.json')
  assert.ok(files.some((f) => f.endsWith('.png')), '必须有截图文件')

  const trace = JSON.parse(fs.readFileSync(path.join(dir, 'trace.json'), 'utf8'))
  assert.equal(trace.accountId, 'acc_demo')
  assert.equal(trace.cdpPort, 9227)
  assert.ok(trace.timeline.length >= 3, '时间线要记录每一步')

  // 关键字段必须留痕，否则事后查不出"AI 选了什么、动作落在哪"
  const vision = trace.timeline.find((e) => e.event === 'vision_result')
  assert.equal(vision.type, 'grid')
  assert.equal(vision.mode, 'drag')
  assert.equal(vision.confidence, 0.99)

  const result = JSON.parse(fs.readFileSync(path.join(dir, 'result.json'), 'utf8'))
  assert.equal(result.status, 'passed')
})

test('证据包：截图是真实 PNG 字节，不是空文件', () => {
  const t = createTrace({ accountId: 'acc_png', cdpPort: 9227, trigger: 'test' })
  // 1x1 真 PNG
  const png1x1 = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='
  const f = t.saveShot('final', png1x1)
  const dir = t.finish({ status: 'passed', passed: true })
  const buf = fs.readFileSync(path.join(dir, f))
  assert.ok(buf.length > 50, '截图不能是空文件')
  assert.equal(buf.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', '必须是 PNG 魔数')
})

test('证据包：没给截图时不写空文件', () => {
  const t = createTrace({ accountId: 'acc_noshot', cdpPort: 9227, trigger: 'test' })
  assert.equal(t.saveShot('x', null), null)
  assert.equal(t.saveShot('y', ''), null)
  const dir = t.finish({ status: 'error', passed: false })
  assert.equal(fs.readdirSync(dir).filter((f) => f.endsWith('.png')).length, 0)
})

test('证据包：账号名里的路径分隔符不会造成目录穿越', () => {
  const t = createTrace({ accountId: '../../evil/acc', cdpPort: 9227, trigger: 'test' })
  const dir = t.finish({ status: 'passed', passed: true })
  const root = path.join(tmp, 'nightwatch')
  // 真正要保证的是：目录严格落在 <数据目录>/nightwatch 之下，不能被 / 或 .. 带出去
  assert.ok(dir.startsWith(root + path.sep), `目录必须落在 ${root} 下，实际 ${dir}`)
  assert.ok(!path.relative(root, dir).startsWith('..'), '不能穿越出根目录')
  // 分隔符必须已被清洗成下划线（否则层级会被改写）
  const base = path.basename(dir)
  assert.ok(!base.includes('/'), '`/` 必须被清洗')
  assert.equal(base.includes('..'), false, '`..` 必须被清洗')
})

test.after(() => {
  try {
    fs.rmSync(tmp, { recursive: true, force: true })
  } catch {}
})
