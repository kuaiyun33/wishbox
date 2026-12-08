/** frame 探针边界：拒绝未知父来源，非验证文档不提供页面内容。 */
import test from 'node:test'
import assert from 'node:assert/strict'
import vm from 'node:vm'
import fs from 'node:fs'
import { randomUUID } from 'node:crypto'

const source = fs.readFileSync(new URL('../../src-tauri/resources/doubao-media/nightwatch/injected/grid-probe.js', import.meta.url), 'utf8')

function frame() {
  const parent = {}, listeners = {}, replies = []
  const window = { parent, top: parent, addEventListener: (type, fn) => { listeners[type] = fn } }
  const document = { addEventListener() {}, querySelectorAll: () => [], documentElement: { outerHTML: 'PRIVATE_SENTINEL' } }
  const context = { window, document, crypto: { randomUUID }, URL, location: { origin: 'https://rmc.bytedance.com', pathname: '/verifycenter/captcha/v2' } }
  vm.runInNewContext(source, context)
  const send = (origin) => listeners.message({ source: parent, origin, data: { channel: 'wishbox-grid-v1', op: 'diagnostics' }, ports: [{ postMessage: (value) => replies.push(value), close() {} }] })
  return { send, replies }
}

test('任意父页面不能通过消息读取跨域诊断', () => {
  const f = frame()
  f.send('https://untrusted.example')
  assert.equal(f.replies.length, 0)
})

test('受信父页面也不能读取非验证文档 HTML', () => {
  const f = frame()
  f.send('https://www.doubao.com')
  assert.equal(f.replies[0].ok, false)
  assert.equal(JSON.stringify(f.replies).includes('PRIVATE_SENTINEL'), false)
  assert.equal('html' in f.replies[0], false)
})
