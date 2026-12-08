/**
 * 通用模型发现、多协议地址/负载适配、备选模型回退与扩展配置读写测试。
 */
import test from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const RES = path.resolve(__dirname, '../../src-tauri/resources/doubao-media')

const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nw-discovery-'))
process.env.DOUBAO_MEDIA_DATA_DIR = tmpDir

const {
  MODEL_DISCOVERY_CANDIDATE_LIMIT,
  discoverModels,
  modelDiscoveryCandidates,
  parseModelListing,
  stripActionSuffixes,
  validateHeaderApiKey,
} = await import(path.join(RES, 'nightwatch/lib/model_discovery.mjs'))

const { buildEndpointUrl, resolveModelChain } = await import(path.join(RES, 'nightwatch/lib/config.mjs'))
const { buildRequestBody, createVisionClient } = await import(path.join(RES, 'nightwatch/lib/vision.mjs'))
const { readLiveAiConfig, readSettings, writeSettings } = await import(path.join(RES, 'nightwatch/settings.mjs'))

function jsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

test('候选路径：剥离误粘动作后缀并折叠重复版本且受上限约束', () => {
  assert.equal(stripActionSuffixes('https://api.example.com/v1/chat/completions'), 'https://api.example.com/v1')
  assert.equal(
    stripActionSuffixes('https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent'),
    'https://generativelanguage.googleapis.com/v1beta',
  )

  const openai = modelDiscoveryCandidates('https://api.example.com/v1/chat/completions', 'openai-completions')
  assert.equal(openai[0], 'https://api.example.com/v1/models')
  assert.ok(openai.includes('https://api.example.com/models'))
  assert.ok(openai.length <= MODEL_DISCOVERY_CANDIDATE_LIMIT)

  const anthropic = modelDiscoveryCandidates('https://relay.example.com/api/anthropic', 'anthropic-messages')
  assert.equal(anthropic[0], 'https://relay.example.com/api/anthropic/v1/models?limit=1000')
  assert.ok(anthropic.includes('https://relay.example.com/v1/models'))

  const gemini = modelDiscoveryCandidates('https://generativelanguage.googleapis.com/v1beta', 'google-generative-ai')
  assert.equal(gemini[0], 'https://generativelanguage.googleapis.com/v1beta/models')

  const ollama = modelDiscoveryCandidates('http://127.0.0.1:11434/v1', 'openai-completions')
  assert.ok(ollama.includes('http://127.0.0.1:11434/api/tags'))

  const azure = modelDiscoveryCandidates('https://demo.openai.azure.com/openai/v1', 'openai-completions')
  assert.ok(azure.some((u) => u.includes('/openai/models?api-version=')))
})

test('模型列表解析：兼容 data[]、Gemini/Ollama models[]、models{} Map 与裸数组', () => {
  const fromData = parseModelListing({
    data: [
      { id: 'gpt-4o', context_window: 128000, input_modalities: ['text', 'image'] },
      { id: 'gpt-4o' },
    ],
  })
  assert.equal(fromData.length, 1)
  assert.equal(fromData[0].contextWindow, 128000)
  assert.equal(fromData[0].supportsVision, true)

  const fromGemini = parseModelListing({
    models: [
      { name: 'models/gemini-2.5-flash', displayName: 'Gemini 2.5 Flash', inputTokenLimit: 1048576, supportedGenerationMethods: ['generateContent'] },
      { name: 'models/text-embedding-004', supportedGenerationMethods: ['embedContent'] },
    ],
  })
  assert.deepEqual(fromGemini.map((m) => m.id), ['gemini-2.5-flash'])
  assert.equal(fromGemini[0].name, 'Gemini 2.5 Flash')

  const fromOllama = parseModelListing({
    models: [{ name: 'llava:latest', model: 'llava:latest', details: { family: 'llama' } }],
  })
  assert.equal(fromOllama[0].id, 'llava:latest')
  assert.equal(fromOllama[0].supportsVision, true)

  const fromMap = parseModelListing({
    models: {
      metaVersion: 2,
      'custom-alias': { id: 'canonical-id', name: 'My Alias', limit: { context: 256000, output: 16384 } },
    },
  })
  assert.equal(fromMap.length, 1)
  assert.equal(fromMap[0].id, 'custom-alias')
  assert.equal(fromMap[0].contextWindow, 256000)

  const fromArray = parseModelListing(['m-a', { id: 'm-b' }])
  assert.deepEqual(fromArray.map((m) => m.id), ['m-a', 'm-b'])
})

test('模型发现：前路 404 时自动兜底，Anthropic 401 自动切 Bearer 重试', async () => {
  const seen = []
  const r1 = await discoverModels({
    baseUrl: 'https://relay.test/api/anthropic',
    apiKey: 'sk-relay-123',
    protocol: 'anthropic-messages',
    fetchImpl: async (url, init) => {
      seen.push({ url, headers: init.headers })
      if (url.includes('?limit=1000') && init.headers['x-api-key']) {
        return jsonResponse({ error: 'unauthorized' }, 401)
      }
      if (url.includes('?limit=1000') && init.headers.Authorization === 'Bearer sk-relay-123') {
        return jsonResponse({ data: [{ id: 'claude-sonnet-4-5', display_name: 'Claude Sonnet 4.5' }] })
      }
      return jsonResponse({}, 404)
    },
  })
  assert.equal(r1.ok, true)
  assert.equal(r1.authMode, 'bearer')
  assert.equal(r1.models[0].id, 'claude-sonnet-4-5')
  assert.equal(seen.length, 2)

  // 非 ASCII 密钥应在发起 fetch 前被拦截
  assert.equal(validateHeaderApiKey('sk-中文密钥').ok, false)
  const rBadKey = await discoverModels({
    baseUrl: 'https://relay.test/v1',
    apiKey: 'sk-中文密钥',
    fetchImpl: async () => {
      throw new Error('不应发起网络请求')
    },
  })
  assert.equal(rBadKey.ok, false)
  assert.equal(rBadKey.triedCount, 0)
})

test('多协议地址拼装与请求体/响应解析', () => {
  assert.equal(
    buildEndpointUrl({ ai: { protocol: 'anthropic-messages', baseUrl: 'https://api.anthropic.com/v1', chatPath: '/v1/messages' } }),
    'https://api.anthropic.com/v1/messages',
  )
  assert.equal(
    buildEndpointUrl({ ai: { protocol: 'google-generative-ai', baseUrl: 'https://generativelanguage.googleapis.com/v1beta', chatPath: '/models/{model}:generateContent', model: 'gemini-2.5-flash' } }),
    'https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent',
  )

  const px = 'data:image/png;base64,AAAA'
  const respBody = buildRequestBody({ protocol: 'openai-responses', model: 'gpt-5', prompt: 'hi', imageDataUrl: px })
  assert.equal(respBody.input[0].content[1].type, 'input_image')

  const claudeBody = buildRequestBody({ protocol: 'anthropic-messages', model: 'claude-sonnet-4', prompt: 'hi', imageDataUrl: px })
  assert.equal(claudeBody.messages[0].content[0].source.data, 'AAAA')

  const gemBody = buildRequestBody({ protocol: 'google-generative-ai', model: 'gemini-2.5-flash', prompt: 'hi', imageDataUrl: px })
  assert.equal(gemBody.contents[0].parts[1].inline_data.data, 'AAAA')

  const client = createVisionClient({ getConfig: () => ({ ai: {} }) })
  assert.equal(client.extractContent({ output_text: 'OK-R' }, 'openai-responses'), 'OK-R')
  assert.equal(client.extractContent({ content: [{ type: 'text', text: 'OK-A' }] }, 'anthropic-messages'), 'OK-A')
  assert.equal(client.extractContent({ candidates: [{ content: { parts: [{ text: 'OK-G' }] } }] }, 'google-generative-ai'), 'OK-G')
})

test('备选模型链：主模型 503 自动降级到备选，401 鉴权失败立即停止', async () => {
  assert.deepEqual(resolveModelChain({ model: 'm1', fallbackModels: ['m1', 'm2', 'm3', 'm2'] }), ['m1', 'm2', 'm3'])

  const called = []
  const client = createVisionClient({
    getConfig: () => ({
      ai: {
        protocol: 'openai-completions',
        baseUrl: 'https://api.test/v1',
        apiKey: 'sk-ok',
        model: 'm1',
        fallbackModels: ['m2', 'm3'],
        chatPath: '/chat/completions',
        timeoutMs: 10000,
      },
    }),
    fetchImpl: async (_url, init) => {
      const payload = JSON.parse(init.body)
      called.push(payload.model)
      if (payload.model === 'm1') return jsonResponse({ error: 'busy' }, 503)
      return jsonResponse({ choices: [{ message: { content: 'OK' } }] })
    },
  })
  const okRes = await client.testConnection()
  assert.equal(okRes.ok, true)
  assert.equal(okRes.model, 'm2')
  assert.equal(okRes.fallbackUsed, true)
  assert.deepEqual(called, ['m1', 'm2'])

  const authCalled = []
  const authClient = createVisionClient({
    getConfig: () => ({
      ai: {
        protocol: 'openai-completions',
        baseUrl: 'https://api.test/v1',
        apiKey: 'sk-bad',
        model: 'm1',
        fallbackModels: ['m2'],
        chatPath: '/chat/completions',
        timeoutMs: 10000,
      },
    }),
    fetchImpl: async (_url, init) => {
      authCalled.push(JSON.parse(init.body).model)
      return jsonResponse({ error: 'invalid key' }, 401)
    },
  })
  const badRes = await authClient.testConnection()
  assert.equal(badRes.ok, false)
  assert.deepEqual(authCalled, ['m1'])
})

test('扩展配置读写：protocol / provider / fallbackModels / models 与草稿密钥复用', () => {
  writeSettings({
    provider: 'anthropic',
    protocol: 'anthropic-messages',
    baseUrl: 'https://api.anthropic.com/v1/messages',
    apiKey: 'sk-ant-secret-99999',
    model: 'claude-sonnet-4-5',
    fallbackModels: ['claude-sonnet-4-5', 'claude-haiku-4-5', 'claude-opus-4-1'],
    models: ['claude-sonnet-4-5', 'claude-haiku-4-5', 'claude-opus-4-1'],
  })
  const view = readSettings()
  assert.equal(view.provider, 'anthropic')
  assert.equal(view.protocol, 'anthropic-messages')
  assert.equal(view.baseUrl, 'https://api.anthropic.com/v1')
  assert.equal(view.chatPath, '/v1/messages')
  assert.deepEqual(view.fallbackModels, ['claude-haiku-4-5', 'claude-opus-4-1'])
  assert.ok(!JSON.stringify(view).includes('sk-ant-secret-99999'))

  // 草稿覆盖未传 apiKey 时自动复用 .env.local 已保存密钥
  const live = readLiveAiConfig({ baseUrl: 'https://mirror.example.com/v1', model: 'claude-opus-4-1' })
  assert.equal(live.baseUrl, 'https://mirror.example.com/v1')
  assert.equal(live.apiKey, 'sk-ant-secret-99999')
  assert.equal(live.model, 'claude-opus-4-1')
})
