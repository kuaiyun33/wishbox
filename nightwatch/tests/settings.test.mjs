/**
 * 配置读写测试。
 *
 * 关键约束：写配置会碰用户的 .env.local，所以测试必须**绝不**写到真实数据目录。
 * env_loader.getDataDir() 支持 DOUBAO_MEDIA_DATA_DIR 覆盖，测试用它指向临时目录。
 */

import test from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const RES = path.resolve(__dirname, '../../src-tauri/resources/doubao-media')

// 必须在 import settings.mjs 之前设置，确保它读到的是临时目录
const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nw-settings-'))
process.env.DOUBAO_MEDIA_DATA_DIR = tmpDir

const { readSettings, writeSettings, KEYS } = await import(path.join(RES, 'nightwatch/settings.mjs'))

const envFile = () => path.join(tmpDir, '.env.local')

test('配置：空目录时返回未配置状态，不抛错', () => {
  const r = readSettings()
  assert.equal(r.ok, true)
  assert.equal(r.exists, false)
  assert.equal(r.hasKey, false)
  assert.equal(r.autopass, true, '默认开启')
  assert.equal(r.chatPath, '/chat/completions')
})

test('配置：写入后能读回，且密钥只给脱敏提示', () => {
  writeSettings({
    baseUrl: 'http://127.0.0.1:1455/v1',
    apiKey: 'sk-abcdefghijklmnopqrstuvwxyz',
    model: 'gpt-test',
    timeoutMs: 30000,
    autopass: false,
  })
  const r = readSettings()
  assert.equal(r.baseUrl, 'http://127.0.0.1:1455/v1')
  assert.equal(r.model, 'gpt-test')
  assert.equal(r.timeoutMs, '30000')
  assert.equal(r.autopass, false)
  assert.equal(r.hasKey, true)
  // 绝不返回明文
  assert.ok(!r.keyHint.includes('abcdefghijklmnop'), '脱敏提示里不能含密钥中段')
  assert.ok(!JSON.stringify(r).includes('sk-abcdefghijklmnopqrstuvwxyz'), '整个返回值不能含明文')
})

test('配置：不传 apiKey 时不会冲掉已保存的密钥', () => {
  const before = readSettings()
  assert.equal(before.hasKey, true)
  writeSettings({ model: 'gpt-test-2' })
  const after = readSettings()
  assert.equal(after.hasKey, true, '密钥必须保留')
  assert.equal(after.model, 'gpt-test-2')
})

test('配置：写入不会破坏文件里的其他键和注释', () => {
  // 造一个带其他配置和注释的文件
  fs.writeFileSync(
    envFile(),
    '# 顶部注释\nARK_BASE_URL=https://ark.example.com\nMEDIA_API_PORT=23078\n\n# 尾注\n',
    'utf8',
  )
  writeSettings({ baseUrl: 'http://x/v1', model: 'm' })
  const raw = fs.readFileSync(envFile(), 'utf8')
  assert.ok(raw.includes('ARK_BASE_URL=https://ark.example.com'), '其他键必须原样保留')
  assert.ok(raw.includes('MEDIA_API_PORT=23078'))
  assert.ok(raw.includes('# 顶部注释'), '注释必须保留')
  assert.ok(raw.includes(`${KEYS.baseUrl}=http://x/v1`), '新键必须写入')
})

test('配置：clearApiKey 能显式清空密钥', () => {
  writeSettings({ apiKey: 'sk-should-be-cleared' })
  assert.equal(readSettings().hasKey, true)
  writeSettings({ clearApiKey: true })
  assert.equal(readSettings().hasKey, false)
})

test('配置：chatPath 自动补前导斜杠，超时被夹到安全区间', () => {
  writeSettings({ chatPath: 'chat/completions', timeoutMs: 999999 })
  const r = readSettings()
  assert.equal(r.chatPath, '/chat/completions')
  assert.equal(r.timeoutMs, '300000', '超时上限 5 分钟')
  writeSettings({ timeoutMs: 1 })
  assert.equal(readSettings().timeoutMs, '3000', '超时下限 3 秒')
})

test('配置：文件权限为 0600（只有本人可读）', () => {
  writeSettings({ model: 'perm-check' })
  const mode = fs.statSync(envFile()).mode & 0o777
  assert.equal(mode, 0o600, `期望 0600，实际 ${mode.toString(8)}`)
})

test.after(() => {
  try {
    fs.rmSync(tmpDir, { recursive: true, force: true })
  } catch {}
})
