#!/usr/bin/env node
/**
 * 本地 mock 验证页服务器。
 *
 * 单独一个脚本，不依赖任何包，便于"改完就自测"。
 * 用法：node tools/serve-mock.mjs [--port=14550]
 */

import http from 'node:http'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const MOCK_DIR = path.resolve(__dirname, '..', 'mock')

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
}

const port = Number(process.argv.find((a) => a.startsWith('--port='))?.split('=')[1] || process.env.MOCK_PORT || 14550)

const server = http.createServer((req, res) => {
  const urlPath = decodeURIComponent((req.url || '/').split('?')[0])
  const rel = urlPath === '/' ? '/index.html' : urlPath
  const file = path.join(MOCK_DIR, rel)

  // 防目录穿越
  if (!file.startsWith(MOCK_DIR + path.sep) && file !== MOCK_DIR) {
    res.writeHead(403, { 'Content-Type': 'text/plain; charset=utf-8' }).end('forbidden')
    return
  }

  fs.readFile(file, (err, data) => {
    if (err) {
      res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' }).end('404 未找到')
      return
    }
    res.writeHead(200, {
      'Content-Type': MIME[path.extname(file)] || 'application/octet-stream',
      'Cache-Control': 'no-store',
    })
    res.end(data)
  })
})

server.listen(port, '127.0.0.1', () => {
  console.log('----------------------------------------------')
  console.log('Nightwatch 自测台已启动')
  console.log(`  自测台:  http://127.0.0.1:${port}/`)
  console.log(`  滑块:    http://127.0.0.1:${port}/pages/slide.html`)
  console.log(`  点选:    http://127.0.0.1:${port}/pages/click.html`)
  console.log(`  网格:    http://127.0.0.1:${port}/pages/grid.html`)
  console.log(`  文字:    http://127.0.0.1:${port}/pages/text.html`)
  console.log(`  任务:    http://127.0.0.1:${port}/pages/task.html`)
  console.log('----------------------------------------------')
  console.log('失败模式：?mode=fail-always | ?mode=fail-first&attempts=2')
})

const shutdown = () => server.close(() => process.exit(0))
process.on('SIGINT', shutdown)
process.on('SIGTERM', shutdown)
