import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { runInNewContext } from 'node:vm'

import { getAllDoubaoStatuses } from '../src-tauri/resources/doubao-media/doubao_media.mjs'

test('健康检查保持工位在线状态，且只读取已经存在的页面', async (t) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wishbox-health-'))
  const previousDataDir = process.env.DOUBAO_MEDIA_DATA_DIR
  const originalWebSocket = globalThis.WebSocket
  process.env.DOUBAO_MEDIA_DATA_DIR = dataDir
  t.after(() => {
    globalThis.WebSocket = originalWebSocket
    if (previousDataDir === undefined) delete process.env.DOUBAO_MEDIA_DATA_DIR
    else process.env.DOUBAO_MEDIA_DATA_DIR = previousDataDir
    fs.rmSync(dataDir, { recursive: true, force: true })
  })

  const chatUrl = 'https://www.doubao.com/chat/'
  const page = { type: 'page', url: chatUrl, webSocketDebuggerUrl: 'ws://127.0.0.1/devtools/page/1' }
  const snapshot = { loggedIn: true, hasVerification: false, accountHint: '测试账号', href: chatUrl }

  for (const scenario of [
    { name: '列表请求失败', status: 503, expected: [false, null, null, false], methods: [] },
    { name: '目标过渡期间列表为空', targets: [], expected: [false, null, null, false], methods: [] },
    { name: '其他站点页面保持原样', targets: [{ ...page, url: 'https://example.org/' }], expected: [false, null, null, false], methods: [] },
    {
      name: '休眠页只读取 Cookie',
      targets: [{ ...page, url: 'about:blank' }],
      result: { cookies: [{ domain: '.doubao.com', name: 'sessionid', value: 'fake' }] },
      expected: [true, true, null, true],
      methods: ['Storage.getCookies'],
    },
    {
      name: '执行上下文切换保留在线状态',
      error: { message: 'Execution context was destroyed' },
      expected: [false, null, null, false],
      methods: ['Runtime.evaluate'],
    },
    {
      name: '聊天页加载期间保持登录和验证状态未知',
      evaluateContext: { document: { readyState: 'loading' }, location: new URL(chatUrl) },
      expected: [false, null, null, false],
      methods: ['Runtime.evaluate'],
      expectedError: '豆包聊天页仍在加载',
    },
    {
      name: '读到的页面已经离开聊天地址',
      result: { result: { value: { ...snapshot, href: 'about:blank' } } },
      expected: [false, null, null, false],
      methods: ['Runtime.evaluate'],
    },
    {
      name: '聊天页只读取一次完整状态',
      result: { result: { value: snapshot } },
      expected: [true, true, false, true],
      methods: ['Runtime.evaluate'],
    },
  ]) {
    await t.test(scenario.name, async (st) => {
      const requests = []
      const commands = []
      const sockets = []

      st.mock.method(globalThis, 'fetch', async (resource) => {
        const pathname = new URL(resource).pathname
        requests.push(pathname)
        if (pathname === '/json/version') return Response.json({ Browser: 'Mock' })
        assert.equal(pathname, '/json/list')
        return Response.json(scenario.targets ?? [page], { status: scenario.status ?? 200 })
      })

      globalThis.WebSocket = class extends EventTarget {
        constructor(url) {
          super()
          this.url = url
          this.closed = false
          sockets.push(this)
          queueMicrotask(() => this.dispatchEvent(new Event('open')))
        }

        send(data) {
          const command = JSON.parse(data)
          commands.push(command)
          const reply = { id: command.id, result: scenario.result, error: scenario.error }
          if (scenario.evaluateContext) {
            try {
              const value = runInNewContext(command.params.expression, scenario.evaluateContext)
              reply.result = { result: { value } }
            } catch (error) {
              reply.result = { exceptionDetails: { text: error.message } }
            }
          }
          queueMicrotask(() => this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(reply) })))
        }

        close() {
          this.closed = true
          this.dispatchEvent(new Event('close'))
        }
      }

      const { primaryStatus, poolState, imageReady } = await getAllDoubaoStatuses()
      const [ok, loggedIn, hasVerification, ready] = scenario.expected
      assert.deepEqual(requests, ['/json/version', '/json/list'])
      assert.deepEqual(commands.map(({ method }) => method), scenario.methods)
      assert.equal(sockets.length, scenario.methods.length)
      for (const socket of sockets) {
        assert.equal(socket.url, page.webSocketDebuggerUrl)
        assert.equal(socket.closed, true)
      }
      for (const command of commands) {
        if (command.method === 'Runtime.evaluate') {
          assert.equal(command.params.userGesture, false)
        }
      }
      assert.equal(primaryStatus.cdpAlive, true)
      if (scenario.expectedError) assert.equal(primaryStatus.error, `页面脚本异常: ${scenario.expectedError}`)
      assert.deepEqual(
        [primaryStatus.ok, primaryStatus.loggedIn, primaryStatus.hasVerification, primaryStatus.ready],
        [ok, loggedIn, hasVerification, ready],
      )
      assert.equal(poolState.accounts[0].cdpAlive, true)
      assert.equal(poolState.accounts[0].hasVerification, hasVerification)
      assert.equal(imageReady, ready)
    })
  }
})
