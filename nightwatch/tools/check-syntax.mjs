#!/usr/bin/env node
/**
 * 语法与结构检查。
 *
 * 除了 node --check，还检查几类"能在真实浏览器里炸掉、但本地看着没事"的问题：
 *   1. content script / 注入脚本里出现 import / export（MV3 是经典脚本）
 *   2. manifest 引用了不存在的文件
 *   3. service worker 里出现动态 import()（ServiceWorkerGlobalScope 禁止）
 *
 * 这些坑都是在真实浏览器里踩到过的，所以固化成检查项。
 */

import fs from 'node:fs'
import path from 'node:path'
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '..')
const EXT = path.join(ROOT, 'extension')

let failures = 0
const pass = (msg) => console.log(`✔ ${msg}`)
const fail = (msg) => {
  failures += 1
  console.log(`✘ ${msg}`)
}

function walk(dir, out = []) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name)
    if (e.isDirectory()) walk(p, out)
    else out.push(p)
  }
  return out
}

const files = walk(EXT)

// ---- 1. 所有 .mjs 语法正确 ----
for (const f of files.filter((f) => f.endsWith('.mjs'))) {
  try {
    execFileSync(process.execPath, ['--check', f], { stdio: 'pipe' })
  } catch (e) {
    fail(`语法错误：${path.relative(ROOT, f)}\n${e.stderr?.toString().slice(0, 300)}`)
  }
}
pass('所有 .mjs 语法检查通过')

// ---- 2. content script / 注入脚本必须是经典脚本 ----
const classicScripts = ['content/bridge.mjs', 'injected/probe.mjs']
for (const rel of classicScripts) {
  const src = fs.readFileSync(path.join(EXT, rel), 'utf8')
  const stripped = src
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .split('\n')
    .filter((l) => !l.trim().startsWith('//'))
    .join('\n')
  if (/^\s*(import|export)\s/m.test(stripped)) {
    fail(`${rel} 含 import/export —— MV3 content script 是经典脚本，会整段 SyntaxError`)
  }
}
pass('content script / 注入脚本无 ESM 语句')

// ---- 3. service worker 不能用动态 import() ----
const swSrc = fs.readFileSync(path.join(EXT, 'background/service-worker.mjs'), 'utf8')
if (/await\s+import\s*\(/.test(swSrc) || /[^.\w]import\s*\(/.test(swSrc.replace(/^\s*import[\s\S]*?from\s+['"][^'"]+['"]/gm, ''))) {
  fail('service-worker.mjs 含动态 import() —— ServiceWorkerGlobalScope 禁止，会运行时抛错')
}
pass('service worker 无动态 import()')

// ---- 4. manifest 引用的文件都存在 ----
const mf = JSON.parse(fs.readFileSync(path.join(EXT, 'manifest.json'), 'utf8'))
const referenced = new Set()
referenced.add(mf.background?.service_worker)
referenced.add(mf.action?.default_popup)
referenced.add(mf.options_page)
for (const cs of mf.content_scripts || []) for (const j of cs.js || []) referenced.add(j)
for (const war of mf.web_accessible_resources || []) for (const r of war.resources || []) referenced.add(r)
for (const p of Object.values(mf.icons || {})) referenced.add(p)

for (const rel of referenced) {
  if (!rel) continue
  if (!fs.existsSync(path.join(EXT, rel))) fail(`manifest 引用了不存在的文件：${rel}`)
}
pass('manifest 引用的文件都存在')

// ---- 5. mock 页面齐全 ----
const requiredMock = ['index.html', 'pages/common.mjs', 'pages/slide.html', 'pages/click.html', 'pages/grid.html', 'pages/text.html', 'pages/task.html']
for (const rel of requiredMock) {
  if (!fs.existsSync(path.join(ROOT, 'mock', rel))) fail(`缺少 mock 文件：${rel}`)
}
pass('mock 页面齐全')

console.log(`\n${failures ? `检查未通过（${failures} 项）` : '全部检查通过'}`)
process.exit(failures ? 1 : 0)
