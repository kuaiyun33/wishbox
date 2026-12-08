/** 只在隔离测试宿主中运行：真实 WKWebView、跨域 frame、32px 提交按钮。 */
import assert from 'node:assert/strict'
import http from 'node:http'
import { CdpSession } from '../../src-tauri/resources/doubao-media/lib/bridge.mjs'
import { executeGridPlan } from '../../src-tauri/resources/doubao-media/nightwatch/grid.mjs'
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
const port = Number(process.argv[2])
assert.ok(port > 0 && ![9226, 9227].includes(port), '禁止使用真实业务工位验收')
const frameHtml = `<!doctype html><meta charset="utf-8"><style>
body{margin:0;background:white}#grid{position:absolute;left:15px;top:80px;display:grid;grid-template-columns:repeat(3,110px);gap:10px}
.cell{width:110px;height:110px;padding:0;border:0;box-sizing:border-box}.cell img{width:100%;height:100%;pointer-events:none}.selected{outline:2px solid blue}
#submit{position:absolute;right:20px;bottom:20px;width:65px;height:32px}</style>
<h3>请选择所有符合描述的图片</h3><div id="grid"></div><button id="submit">提交</button>
<script>
window.received=[];
for(let i=1;i<=9;i++) {const c=document.createElement('button');c.className='cell';c.setAttribute('aria-selected','false');
const img=document.createElement('img');img.src='data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="110" height="110"><rect width="110" height="110" fill="lightblue"/><text x="45" y="65" font-size="40">'+i+'</text></svg>');c.append(img);grid.append(c);
c.onclick=()=>{const value=c.getAttribute('aria-selected')!=='true';c.setAttribute('aria-selected',String(value));c.classList.toggle('selected',value)};}
for(const type of ['mousedown','mouseup','click']) document.addEventListener(type,e=>received.push({type:e.type,x:e.clientX,y:e.clientY,trusted:e.isTrusted,target:e.target.id}),true);
submit.onclick=()=>{parent.postMessage({testSubmitted:true},'*')};
</script>`
// 复现真实页面证据：canvas 九宫格、拖拽选中、伪元素按钮和透明文字副本。
const canvasHtml = `<!doctype html><meta charset="utf-8"><style>
body{margin:0;background:white}.img-container{position:absolute;left:15px;top:80px;width:350px;display:grid;grid-template-columns:repeat(3,110px);gap:10px}
.canvas-container{position:relative;width:110px;height:110px}.canvas-container canvas{width:110px;height:110px;box-sizing:border-box}.selected canvas{padding:3px;border:2px solid blue}
.drag-area{position:absolute;left:15px;top:442px;width:350px;height:54px;border:1px dotted gray;box-sizing:border-box}
.vc-captcha-verify-pc-button{position:absolute;left:0;top:0;width:50px;height:30px;opacity:.01}
.vc-captcha-verify-pb{position:absolute;right:20px;bottom:20px;width:65px;height:32px;background:blue;color:white}.vc-captcha-verify-bt::before{content:'提交'}</style>
<h3>请选择所有符合描述的图片，并拖拽到下方</h3><div class="img-container"></div><div class="drag-area"><span>拖拽到这里</span></div>
<div class="vc-captcha-verify-pc-button">提交</div><div class="vc-captcha-verify-pb disable"><div class="vc-captcha-verify-bt"></div></div>
<script>
const grid=document.querySelector('.img-container'),button=document.querySelector('.vc-captcha-verify-pb');let dragged=null,moves=0;
for(let i=1;i<=9;i++){const el=document.createElement('div');el.className='canvas-container';const c=document.createElement('canvas');c.width=c.height=110;const ctx=c.getContext('2d');ctx.fillStyle='lightblue';ctx.fillRect(0,0,110,110);ctx.fillStyle='black';ctx.font='40px serif';ctx.fillText(i,45,65);el.append(c);grid.append(el);el.onmousedown=e=>{if(e.buttons===1){dragged=el;moves=0}}}
document.addEventListener('mousemove',e=>{if(dragged&&e.buttons===1)moves++});
document.addEventListener('mouseup',e=>{const zone=document.querySelector('.drag-area').getBoundingClientRect();if(dragged&&moves>=3&&e.clientX>=zone.left&&e.clientX<zone.right&&e.clientY>=zone.top&&e.clientY<zone.bottom){dragged.classList.add('selected');button.classList.remove('disable')}dragged=null});
window.submissions=0;button.onclick=()=>{if(!button.classList.contains('disable')){window.submissions++;parent.postMessage(JSON.stringify({type:'success',data:{}}),'*')}};
</script>`
let httpPort
const server = http.createServer((req, res) => {
  res.setHeader('Content-Type', 'text/html; charset=utf-8')
  if (req.url.startsWith('/verify-canvas')) return res.end(canvasHtml)
  if (req.url.startsWith('/verify-frame')) return res.end(frameHtml)
  res.end(`<!doctype html><meta charset="utf-8"><style>body{margin:0}iframe{position:absolute;left:calc(50% - 190px);top:calc(50% - 280px);width:380px;height:560px;border:0}#target{position:absolute;left:745px;top:606px;width:65px;height:32px}</style>
<button id="target">本地提交</button><script>window.events=[];for(const type of ['mousedown','mouseup','click'])document.addEventListener(type,e=>events.push({type:e.type,x:e.clientX,y:e.clientY,target:e.target.id,trusted:e.isTrusted}),true);window.openGrid=()=>{target.remove();let f=document.createElement('iframe');f.src='http://localhost:${httpPort}/verify-frame';document.body.append(f)};</script>`)
})
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve))
httpPort = server.address().port
let session
try {
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()
  const target = targets.find((t) => t.id === 'wb_native_input_e2e')
  assert.ok(target, '只连接独立验收窗口')
  const ws = new WebSocket(target.webSocketDebuggerUrl)
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject })
  session = new CdpSession(ws, target)
  await session.send('Page.navigate', { url: `http://127.0.0.1:${httpPort}/` })
  await pause(700)
  await session.send('Nightwatch.prepareNativeInput')
  const viewport = await session.evaluate('({width:innerWidth,height:innerHeight})')
  const mouse = (type, x, y, buttons) => session.send('Nightwatch.dispatchNativeMouse', { type, x, y, buttons, viewportHeight: viewport.height })
  for (const [type, buttons] of [['mouseMoved', 0], ['mousePressed', 1], ['mouseReleased', 0]]) await mouse(type, 777, 622, buttons)
  await pause(200)
  const events = await session.evaluate('events')
  assert.equal(events.filter((e) => e.type === 'click' && e.target === 'target' && e.trusted && Math.abs(e.x - 777) <= 1 && Math.abs(e.y - 622) <= 1).length, 1, JSON.stringify(events))
  console.log('PASS 原生点击 (777,622) 精确到达 32px 高按钮，isTrusted=true')

  const otherWs = new WebSocket(target.webSocketDebuggerUrl)
  await new Promise((resolve, reject) => { otherWs.onopen = resolve; otherWs.onerror = reject })
  const other = new CdpSession(otherWs, target)
  try {
    await assert.rejects(other.send('Nightwatch.prepareNativeInput'), /另一验证任务/)
    await mouse('mousePressed', 777, 622, 1)
    await pause(80)
    assert.equal((await session.send('Nightwatch.debugGeometry')).mouseButtonDown, true)
    await session.send('Nightwatch.dispatchNativeMouse', {type:'mouseReleased',x:777,y:622,buttons:0,viewportHeight:9999})
    await pause(80)
    assert.equal((await session.send('Nightwatch.debugGeometry')).mouseButtonDown, false)
    console.log('PASS 独立连接无法抢占原生鼠标，视口变化仍能释放系统按键')
    await mouse('mousePressed', 777, 622, 1)
    await assert.rejects(session.send('Nightwatch.dispatchNativeMouse', {type:'mouseMoved',x:777,y:622,buttons:1,viewportHeight:9999}), /视口已变化/)
    await pause(100)
    const cleaned = await session.send('Nightwatch.debugGeometry')
    assert.equal(cleaned.mouseButtonDown, false)
    assert.equal(cleaned.windowVisible, false)
    await session.send('Nightwatch.prepareNativeInput')
    console.log('PASS 拖拽中发生几何错误后释放按键、隐藏窗口并允许新一轮准备')
  } finally { other.close() }

  await session.evaluate('openGrid()')
  await pause(700)
  assert.equal(await session.evaluate('document.querySelector("iframe").contentDocument === null'), true)
  const read = () => session.evaluate('window.__WISHBOX_GRID__.request()')
  const initial = await read()
  assert.equal(initial.ok, true, JSON.stringify(initial))
  assert.equal(initial.cells.length, 9)
  const log = []
  const result = await executeGridPlan({ initial, selectedCells: [1, 5, 9], read, mouse, prepare: () => session.send('Nightwatch.prepareNativeInput'),
    domSubmit: (expected) => session.evaluate(`window.__WISHBOX_GRID__.request('submit',${JSON.stringify(expected)})`),
    isClear: async () => false, emit: async (event) => log.push(event) })
    .catch(async (error) => { const d = await session.evaluate("window.__WISHBOX_GRID__.request('diagnostics')"); console.error(JSON.stringify({ error: error.message, log, events: d.events, snapshot: d.snapshot, frameRect: d.frameRect })); throw error })
  assert.equal(result.acknowledged, true)
  const after = await read()
  assert.deepEqual(after.cells.filter((c) => c.selected).map((c) => c.index), [1, 5, 9])
  assert.equal(after.submit.clicks, 1)
  assert.equal(after.submit.trustedClicks, 1)
  console.log('PASS 跨域 iframe 读取九宫格，选择 1/5/9 并收到一次原生提交回执')

  const beforeClicks = after.submit.clicks
  const bad = await session.evaluate(`window.__WISHBOX_GRID__.request('submit',{challengeId:'stale',selected:[1,5,9],clicks:${beforeClicks}})`)
  assert.equal(bad.ok, false)
  assert.equal((await read()).submit.clicks, beforeClicks)
  console.log('PASS DOM 提交拒绝过期题目与不匹配选中状态')

  await session.send('Nightwatch.restoreHidden')
  await session.send('Nightwatch.prepareNativeInput')
  const reopened = await read()
  assert.equal(reopened.challengeId, initial.challengeId)
  assert.equal(reopened.submit.hit, true)
  console.log('PASS 隐藏后重新准备仍能读取相同题目与按钮')

  await session.evaluate(`document.querySelector('iframe').src='http://localhost:${httpPort}/verify-canvas'`)
  await pause(700)
  const canvasInitial = await read()
  assert.equal(canvasInitial.ok, true, JSON.stringify(canvasInitial))
  assert.equal(canvasInitial.mode, 'drag')
  assert.equal(canvasInitial.submit.enabled, false)
  assert.ok(canvasInitial.submit.rect.y > 500, '必须命中右下方可见按钮，不能命中透明副本')
  const tiles = await session.evaluate(`window.__WISHBOX_GRID__.request('image',${JSON.stringify({ challengeId: canvasInitial.challengeId })})`)
  assert.equal(tiles.ok, true)
  const png = Buffer.from(tiles.data, 'base64')
  assert.equal(png.readUInt32BE(16), 720)
  assert.equal(png.readUInt32BE(20), 810)
  assert.equal((await session.evaluate("window.__WISHBOX_GRID__.request('image',{challengeId:'stale'})")).ok, false)
  const canvasResult = await executeGridPlan({ initial: canvasInitial, selectedCells: [1, 5, 9], read, mouse,
    prepare: () => session.send('Nightwatch.prepareNativeInput'),
    armSubmission: (challengeId) => session.evaluate(`window.__WISHBOX_GRID__.request('arm',${JSON.stringify({challengeId})})`),
    readResult: (challengeId) => session.evaluate(`window.__WISHBOX_GRID__.request('result',${JSON.stringify({challengeId})})`),
    domSubmit: (expected) => session.evaluate(`window.__WISHBOX_GRID__.request('submit',${JSON.stringify(expected)})`), isClear: async () => false })
    .catch(async (error) => { const d = await session.evaluate("window.__WISHBOX_GRID__.request('diagnostics')"); console.error(JSON.stringify({ error: error.message, events: d.events, snapshot: d.snapshot })); throw error })
  assert.equal(canvasResult.acknowledged, true)
  const canvasAfter = await read()
  assert.equal(canvasAfter.challengeId, canvasInitial.challengeId, '选中边框不能使题目指纹改变')
  assert.deepEqual(canvasAfter.cells.filter((c) => c.selected).map((c) => c.index), [1, 5, 9])
  assert.equal(canvasAfter.submit.trustedClicks, 1)
  console.log('PASS canvas 九宫格真实拖拽 1/5/9、选中状态复核、避开透明按钮并收到原生提交')
  console.log('PASS 仅采集当前题目的带编号九格图片，拒绝过期题目')
  const receipt = await session.evaluate(`window.__WISHBOX_GRID__.request('result',${JSON.stringify({challengeId:canvasInitial.challengeId})})`)
  assert.equal(receipt.status, 'success')
  assert.equal(receipt.source, 'provider_message')
  await session.evaluate('document.querySelector("iframe").remove()')
  assert.equal((await session.evaluate(`window.__WISHBOX_GRID__.request('result',${JSON.stringify({challengeId:canvasInitial.challengeId})})`)).status, 'success')
  assert.equal((await session.evaluate("window.__WISHBOX_GRID__.request('result',{challengeId:'old'})")).ok, false)
  console.log('PASS 成功回执绑定本题且保留到 frame 移除后，旧题不能借用')

  await mouse('mousePressed', 100, 100, 1)
  session.close()
  await pause(200)
  const reconnectWs = new WebSocket(target.webSocketDebuggerUrl)
  await new Promise((resolve, reject) => { reconnectWs.onopen = resolve; reconnectWs.onerror = reject })
  session = new CdpSession(reconnectWs, target)
  assert.equal((await session.send('Nightwatch.debugGeometry')).mouseButtonDown, false)
  await session.send('Nightwatch.prepareNativeInput')
  console.log('PASS 连接在按住时断开自动释放鼠标，新连接可重新准备')
} finally {
  session?.close()
  await new Promise((resolve) => server.close(resolve))
}
