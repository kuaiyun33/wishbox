# Nightwatch · 验证弹窗守卫

夜间无人值守跑任务时，最怕的是任务卡在人机验证弹窗上，白白浪费一整晚。
这个项目做的就是：**发现弹窗 → 看懂它 → 操作它 → 确认通过 → 回去接着跑**，全程不需要人盯着。

由两部分组成：

| 组件 | 位置 | 作用 |
| --- | --- | --- |
| 浏览器扩展（MV3） | `extension/` | 负责发现、识别、操作、复检、重试、任务断点 |
| 守护脚本（Node） | `daemon/` | 负责落盘截图、写日志文件、发系统通知、看门狗 |

扩展本身不写磁盘、也不该长期持有网络连接，所以把"留证据"和"叫醒人"这两件事交给守护脚本。

---

## 1. 它怎么判断"这是验证弹窗"

单靠一个信号太容易出错：有的网站有 `captcha` 字段但并没有弹窗，
有的弹窗是 canvas 画的、DOM 里根本查不到。所以这里用**四路信号互相兜底**，各自计分：

| 信号 | 探测方式 | 权重 | 补的是什么漏洞 |
| --- | --- | --- | --- |
| URL | 地址栏的路径 / 查询参数 | 4 | 页面结构全改也能认出来 |
| DOM | MAIN world 深挖（含 Shadow DOM、同源 iframe） | 5 | 主路径；能读文案、找滑块 |
| 网络 | 挂钩 `fetch` / XHR / `PerformanceObserver` | 3 | UI 还没画出来就能先发现 |
| 遮罩 | 全屏遮挡 + 焦点异常 | 1 | 弱信号，只做加权，单独不够 |

分数达到 `detection.triggerScore`（默认 3）才动作。
**单独一个"全屏遮罩"永远不会触发**（1 分 < 3 分），这样就不会因为正常弹窗误操作。

判定逻辑在 `extension/background/lib/signals.mjs`，是纯函数，可以单独测。

## 2. 它怎么"看懂"验证界面

把当前视口截图发给**你自己配置的**多模态模型，让它回答两件事：这是什么类型、要操作哪里。

支持的四种类型：

- `slide` 滑块拼图 —— 需要给出起点和终点（拖动距离）
- `click` 文字点选 —— 需要给出依次点击的坐标
- `grid` 网格点选 —— 同上，按顺序
- `text` 文字问答 —— 需要给出要输入的答案

模型返回的坐标既可以是归一化的 `0..1`，也可以是像素，两种都接受。
解析器很宽容（能处理"文字包裹的 JSON"、markdown 代码块、字符串里带花括号），
但**不允许猜**：滑块缺终点、文字题缺答案，一律判为"不可用"并进入重试，而不是瞎拖一下。

## 3. <!-- 本节由我本人填写 -->

<!-- 保持空白：这一节留给我自己写，不要替他补内容。 -->

## 3b. 两种部署形态（重要）

这套东西有**两条腿**，取决于验证弹窗长在哪个浏览器里。别用错。

| | A. 随心百宝内置工位 | B. 普通 Chrome |
|---|---|---|
| 宿主 | Tauri v2 + **WKWebView** | Chrome / Edge |
| 能不能装扩展 | **不能**（WKWebView 不支持 Chrome 扩展） | 能 |
| 用哪个实现 | `doubao-media/nightwatch/`（Node 版） | `extension/`（MV3 扩展） |
| 驱动方式 | 软件自带的 CDP 兼容桥（`127.0.0.1:9226/9227`） | `chrome.debugger` |
| 截图 | 需要 Rust 补 `Page.captureScreenshot`（已完成） | 原生支持 |
| 输入可信度 | 原生鼠标为 `isTrusted=true`；普通 Input 桥仍为页内合成事件 | `isTrusted=true` |

**豆包工位属于 A。** 原来的 `extension/` 装不进去，所以真正生效的是
`src-tauri/resources/doubao-media/nightwatch/`。

### 3b.1 为 WKWebView 补上的两件事

`9226` 那个"CDP"不是真 CDP，是自研 Rust 桥，只实现了一部分方法。原状态：

```
Page.captureScreenshot   →  内置浏览器 CDP 桥接暂未实现方法
Input.dispatchMouseEvent →  el.dispatchEvent(new MouseEvent(...))  // isTrusted=false
```

没有截图，视觉识别整条链路就无从谈起。补法是复用仓库里已有的原生快照能力：

- `src-tauri/src/accounts/auto_login/diagnostics.rs`
  → `capture_webview_png_with_fallback` 改为 `pub(crate)`，供内置浏览器复用
- `src-tauri/src/embedded_browser/mod.rs`
  → 新增 `capture_session_png(app, session_id)`，按会话找窗口并快照
- `src-tauri/src/embedded_browser/cdp_bridge.rs`
  → 实现 `Page.captureScreenshot`，返回 CDP 标准 `{ data: <base64 png> }`

`takeSnapshotWithConfiguration` 的好处：**窗口隐藏着也能截，而且不需要屏幕录制权限**。
实测在 `visible=false` 的工位上截到 2560×1720 的完整页面。

原生拖拽使用 `Nightwatch.prepareNativeInput` 与 `Nightwatch.dispatchNativeMouse`：
先确认辅助功能授权和窗口焦点，再将页面坐标换算到屏幕，投递系统 `CGEvent`。
直接发送 `NSEvent` 虽然可能得到 `isTrusted=true`，但实测 `buttons=0`，无法持续拖拽。
每格操作后读取选中集合，提交后读取点击回执；窗口失焦、换题或状态不明时停止。
AI 只接收题目和带编号的九格图片，返回逐格观察与答案编号，位置由元素探针确定。
系统鼠标由 Rust 桥按 CDP 连接独占，覆盖网关、MCP 和独立 Node 进程。
断连或超时释放所有权；松开鼠标使用最后一次屏幕位置，窗口关闭或视口变化也可清理。

### 3b.2 集成进账号池：把验证从"终止"改成"自愈"

这是本项目的关键改动。原来的行为写死在 `doubao_account_pool.mjs`：

```
撞上人机验证 → status=needs_verify + autoPaused=true → 再也不派任务 → 等人
```

夜里没人，这一晚就废了。现在在 `doubao_media.mjs` 的 4 个任务失败点接入
`nightwatch/integrate.mjs`：

```
撞上人机验证
  ├─ 自动通过成功 → 不记账号失败，账号保持 healthy，上层重试/换号立刻继续
  └─ 自动通过失败 → 照旧 needs_verify + 暂停（原因里附上"已尝试自动通过"）
```

三条硬规矩：

1. **有界**：最多 `retry.maxAttemptsPerChallenge` 次（默认 3），退避递增，用尽就停。
   无限重试在风控眼里等于自曝。
2. **不假装成功**：没配 AI、没会话、被 `NIGHTWATCH_AUTOPASS=0` 关掉，
   一律走"记失败 + 暂停"，绝不谎报通过。
3. **不误伤**：只有明确的验证故障（`VERIFICATION_REQUIRED` 或文案命中）才尝试；
   额度耗尽、限流、登录失效等仍按原逻辑处理。

### 3b.3 配置位置

**推荐：直接在软件界面里改**

```
随心百宝 → 豆包媒体网关 → 「验证助手」标签页
```

里面有接口地址、模型、API Key、超时、自动通过开关，还有「测试连接」。
改完点保存立即生效，不用重启软件。

**底层落盘位置**（界面改的就是它，也可以手改）：

**权威位置**：数据目录下的 `.env.local`

```
~/Library/Application Support/app.wishbox.desktop/doubao-media/.env.local
```

这是软件**既有**的配置机制（`env_loader.mjs` 按 mtime 热重载），本来就在存
`ARK_BASE_URL` / `MEDIA_API_PORT` 这些键。Nightwatch 只是往里加了 6 个：

```ini
NIGHTWATCH_AI_BASE_URL=http://127.0.0.1:1455/v1
NIGHTWATCH_AI_API_KEY=你的key
NIGHTWATCH_AI_MODEL=gpt-6.2-sol
NIGHTWATCH_AI_CHAT_PATH=/chat/completions
NIGHTWATCH_AI_TIMEOUT_MS=60000
NIGHTWATCH_AUTOPASS=1          # 改成 0 即关闭自动通过
```

三条要知道的：

1. **`.env.local` 优先于环境变量。** `getEnv()` 的实现是文件优先，所以同一个键
   两边都有时以文件为准。别再怀疑环境变量没生效——就是被文件盖掉了。
2. **改完不用重启。** 下次触发自动读取新的 mtime。
3. **调用的就是标准 OpenAI 兼容接口**：`POST {BASE_URL}{CHAT_PATH}` +
   `Authorization: Bearer {KEY}`，body 是 `{model, messages:[{role,content:[{type:'text'},{type:'image_url',image_url:{url:'data:image/png;base64,...'}}]}]}`。
   没有任何硬编码的地址、密钥或模型名；换任何兼容网关（官方、one-api、new-api、
   自建反代）只要改这三行。

### 3b.4 怎么验收 A 形态

```bash
cd nightwatch

# 1) 逻辑测试（含集成层决策与九宫格闭环）
npm test

# 2) WKWebView 传输层自测（不需要 AI，共 7 项）
#    先起 mock：npm run mock
npm run wkwebview:selftest

# 3) 当前工位自动验证（会操作真实页面；结果须结合 trace 和后续业务响应验收）
npm run guard -- --port 9227 --act
```

`wkwebview:selftest` 的 7 项就是 WKWebView 这条链路的体检表：
导航 → 探针注入 → 发现控件 → 原生截图 → 定位滑块 → 合成拖拽被接受 → 复检通道。

**实测结果**（真实工位 `CDP 9227`，`visible=false`）：

```
✔ 导航到验证页成功
✔ 探针注入 WKWebView 成功
✔ 探针在 WKWebView 里能发现验证控件  —  candidates=1 viewport=1280x828
✔ Page.captureScreenshot 可用  —  398KB 通道=wkwebview_snapshot
✔ 定位到滑块手柄与轨道  —  maxDx=279
✔ 合成拖拽在 WKWebView 里被页面接受  —  偏差 1px / 容差 6px
✔ 复检通道可读（通过后控件消失）
结果：7/7 通过
```

以下是本地模拟页的视觉链路结果，不是第三方真实验证码通过凭证：

```
✔ 判定: triggered=true score=5 reasons=["文案命中 /拖动(?:滑块|下方滑块)/"]
✔ 截图: 400KB
✔ 识别: type=slide conf=0.99  target={x:0.3914,y:0.5587} release={x:0.5,y:0.3936}
结果: {"status":"passed","attempt":1,"plan":"slide"}
页面侧记录: {"diff":0,"tolerance":6,"verdict":{"ok":true}}
```

该模拟页偏差为 0px，一次通过；真实站点必须另行验收。

macOS 的严格原生输入回归从仓库根目录使用已签名调试应用启动，避免终端启动链影响授权：

```bash
open -n src-tauri/target/debug/bundle/macos/随心百宝.app --args --native-input-e2e
```

该入口仅存在于调试构建，使用临时端口和无痕窗口；校验跨域点击、持续按住拖拽、
透明提交副本规避、题目身份、选中回执和编号图片，也覆盖连接互斥、断连释放及
成功消息绑定，不连接业务账号。

### 3b.5 验证状态如何处理

任务故障处理与健康检查分开；后台任务已启动不代表验证已通过。

| 时机 | 钩子位置 | 说明 |
|---|---|---|
| 任务返回验证错误 | `doubao_media.mjs` 的 4 个 catch 点 → `handleVerificationFailure()` | 先持久化 `needs_verify` 并暂停，再做限时只读确认；明确有验证且配置可用时启动后台处理 |
| 周期性探活看到弹窗 | `getDoubaoStatus()` → `syncAccountLiveProbe()` | 只读检测并同步暂停状态，不启动验证操作，也不周期性补跑 |

任务故障后的只读确认最多等待 6 秒。超时、读取失败、返回值无效与弹窗不可见
分别记录原因和耗时；都不能作为通过凭证，账号保持暂停。明确检测到验证时，
启用自动通过且已配置模型才启动后台处理；每次故障只安排一轮，总时限为 150 秒。
后台必须收到当前验证 frame 的 `success` 消息，并连续确认弹窗消失，才解除暂停；
消息须来自允许的来源和本题 frame，并绑定提交前的题目身份。关闭或导航不算成功，
失败不会自行补跑。诊断仅记录元素与事件，不提供跨域文档 HTML。
`nightwatch.log` 中的 `verification_probe_result` 和 `manual_verification_required`
用于追踪检测结论与转人工原因，不记录页面内容或账号凭据。
单工位 `ready` 仅表示当前页面就绪；调度必须使用账号池状态，不能据此解除
`needs_verify`。聚合结果 `imageReady` 会排除仍处于待验证状态的账号。

不会触发的情况（刻意保守）：

- 故障码是别的（额度耗尽 / 限流 / 登录失效 / 超时）→ 走原逻辑，不插手
- `.env.local` 没配 AI、或 `NIGHTWATCH_AUTOPASS=0` → 不触发，直接按原逻辑暂停
- 没有可用浏览器会话 → 不触发

### 3b.6 兜底矩阵

| 情况 | 现在怎么处理 |
|---|---|
| 第一次没通过 | 重试，退避 1.5s → 3s → 6s（factor 2.0，上限 20s） |
| 重试次数用尽 | **停止**，记 `needs_verify` + 暂停，日志写明原因，等人 |
| 挑战过期/刷新了 | 每次重试都**重新截图**再识别，不拿旧图硬套 |
| 操作完假成功（闪一下又弹回） | 本题成功回执与连续 3 次确认弹窗消失必须同时满足，窗口 8s |
| 视觉模型返回不可解析 | 宽松解析（剥 markdown/找花括号）；还失败就重试 1 次 |
| 视觉只给手柄不给缺口 | 回退到 DOM 几何 `findSliderGeometry()`，不瞎拖 |
| 视觉 429 / 5xx / 超时 / 网络抖 | 层内重试 3 次，退避 0.9s → 1.8s |
| **密钥过期 / 401 / 403** | **立即放弃，不烧挑战重试次数**；报「请更新 NIGHTWATCH_AI_API_KEY」，账号暂停 |
| **模型名写错 / 404 / 400 模型不支持** | 同上，立即放弃，报「请检查 BASE_URL / MODEL」 |
| 配置一直坏 | 账号暂停，日志每次都说清楚是配置问题，不会静默失败 |
| 同一账号反复触发（系统性坏掉） | 每次故障最多一轮有界处理；后台每轮新建守卫，不累计跨轮熔断次数 |
| 探活期间处理 | 只读检测和同步状态，不启动验证操作；已有暂停不会因弹窗关闭而解除 |

**已知没做的**（诚实写在前面）：

1. 守卫验证站点成功回执；业务任务本身是否成功仍由任务结果判定，真实验收需追加普通消息响应。
2. 当前站点成功回执仅绑定九宫格流程；其它题型未取得成功凭证时保留暂停。
3. 原生输入需要前台焦点和辅助功能授权；用户移动鼠标或切换窗口可能中断本轮。

## 4. 拿到结论之后怎么做


### 4.1 操作：优先"可信输入"

浏览器能分辨事件是真人产生的还是脚本 `dispatchEvent` 出来的（`event.isTrusted`）。
很多验证会直接检查这一位，所以默认走 **CDP 可信输入**（`chrome.debugger` 的 `Input` 域），
这样产生的事件 `isTrusted === true`。

不可用时（调试端口被占用、权限被拒）自动降级到页面内合成事件，仍然会尝试，只是成功率低一些。
降级不是静默的：日志里会记 `action.path=trusted|synthetic`。

拖拽轨迹不是直线匀速——那样反而更像机器。这里用：
缓入缓出（ease-in-out cubic）+ 垂直于轨迹的轻微抖动 + 略微过冲再拉回，
并且用固定种子的伪随机数，保证**同样输入可复现**，方便测试。

### 4.2 复检：不许"看一眼就走"

操作完不立刻认为成功，而是连续观察：
在 `verify.passWindowMs` 窗口内，**连续 `verify.passStableTicks` 次**都探测不到验证控件，才算通过。
这样能挡掉"点了一下闪过去了、其实又弹回来"的假成功。

### 4.3 失败：有界重试，然后停机

```
第 1 次失败 → 等 ~2.0s
第 2 次失败 → 等 ~4.4s
第 3 次失败 → 停止，截图留档，发系统通知，等人
```

等待时间 = `backoffBaseMs × backoffFactor^(次数-1)`，带 ±20% 抖动，不超过 `backoffMaxMs`。
重试次数用尽就**停**，不会无限重试——这是明确的设计取舍，理由见第 7 节。

另有一条独立的熔断线：连续 `maxConsecutiveTaskFailures` 次任务级失败也会停机。
两条线分开是因为"这个验证过不去"和"整体任务一直失败"是两回事。

### 4.4 断点续跑：绝不重放已完成的步骤

每个步骤执行前后各写一次状态：

```
执行前：inflight（带上时间、尝试次数）
成功后：done
```

重启时做对账：

- `done` → 跳过，永不重放
- `inflight` → 标记为 `uncertain`，**停下来等人确认**，不自动重跑

为什么这么保守：这个步骤可能已经产生了副作用（已经点了发布、已经提交了表单）。
自动重跑等于重复提交。宁可停下来问一句，也不能悄悄把事情做两遍。

确认方式有两种：人工点"重置"，或者提供一个探针函数让程序自己判断（返回 `null` 时保持待确认，绝不猜）。

单实例保护：journal 带租约（lease），同一任务同时只有一个执行者，避免开两个标签页互相抢。

---

## 5. AI 接入：全部由你填，代码里没有任何硬编码

打开扩展的「设置 → AI 接入」，填三项：

- `base_url` —— 例如 `http://127.0.0.1:1455/v1`（可省略 `http://`）
- `api_key` —— 你的密钥
- `model` —— 支持**图片输入**的模型名

填完点 **「测试连接」**：它会发一张 1×1 的最小图片并只要求回一个字，
能在几秒内告诉你"地址通不通、密钥对不对、模型在不在、是不是真的能看图"。

安全细节：

- 密钥只存在本机 `chrome.storage.local`，不上传任何地方
- 日志里所有形如 `sk-`/`Bearer`/`token=` 的内容都会打码（`lib/mask.mjs`）
- **导出配置默认不含真实密钥**，要显式勾选"包含 API Key"才会带上
- 示例配置 `config/nightwatch.config.example.json` 里 `apiKey` 和 `model` 都是空字符串

想迁移到另一台机器：导出（勾上包含密钥）→ 在新机器粘贴 → 导入。

---

## 6. 怎么跑起来

### 6.1 装扩展

1. 打开 `chrome://extensions`
2. 右上角开启「开发者模式」
3. 点「加载已解压的扩展程序」，选中 `nightwatch/extension` 目录
4. 自动弹出设置页，填好 AI 三项并点「测试连接」

### 6.2 启动守护脚本（可选，但建议）

```bash
cd nightwatch
node daemon/nightwatchd.mjs
```

它会监听 `127.0.0.1:1456`，把 token 写到
`~/Library/Application Support/nightwatch/token.txt`。
扩展会自动读取（也可以把 token 填进设置页）。

留档位置：

```
~/Library/Application Support/nightwatch/
├── token.txt
├── logs/2026-12-08.ndjson
└── screenshots/2026-12-08/2026-12-08T12-34-56-789Z_task1_step3_failure.png
```

只保留最近 14 天，超期自动清理。看门狗默认 180 秒没收到心跳就发系统通知。

### 6.3 自测（强烈建议先跑一遍）

```bash
cd nightwatch
npm run mock          # 另开一个终端，起 mock 验证页
npm test              # 60 项单元测试
npm run test:e2e      # 16 项真实浏览器验收
```

打开 `http://127.0.0.1:14550/` 可以手动点四个 mock 页面玩。

---

## 7. 哪些验证类型**做不了**，以及为什么

这一节是刻意写清楚的：一个只报喜的工具没有价值。

### 7.1 完全做不了的

| 类型 | 为什么不行 |
| --- | --- |
| **需要真人身份的验证**（人脸、活体、身份证） | 本质是要证明"屏幕前有个特定的人"，任何自动化都在伪造身份，不应实现。 |
| **手机短信 / 邮箱验证码** | 需要拿到你设备上的另一条通道。技术上能接，但等于把账号安全体系整个绕开。 |
| **硬件密钥 / Passkey（WebAuthn）** | 密钥在安全芯片里，浏览器不提供任何程序化调用的接口，这是设计如此。 |
| **行为风控（鼠标轨迹、键速、停留时长建模）** | 不是一次性挑战，而是持续打分。即使某次通过，账号画像也已经脏了，下次更容易被拦。 |
| **服务端会话级判定** | 有些站点把"是否已验证"记在服务端，前端怎么点都没用。 |
| **需要特定设备的验证** | 绑定了设备指纹的站点，即使用同一账号，换机器就是不认。 |

### 7.2 能试，但不该指望它稳的

| 类型 | 现实情况 |
| --- | --- |
| **Cloudflare / Turnstile 交互挑战** | 会主动检测 `--headless`、自动化标志、异常指纹。**无头浏览器本身就是最强的机器人信号之一。** |
| **极验 / 阿里 / 腾讯滑块** | 除了轨迹，还会看浏览器指纹、TLS 指纹、历史行为。轨迹做得再像，指纹不对一样拦。 |
| **反复出现的验证** | 如果每分钟都弹一次，说明账号已经被判定为高风险——这时候"通过验证"没有意义，该换的是使用方式，不是插件。 |

### 7.3 一个必须说清楚的事实

**无头浏览器（`--headless`）会让验证出现得更频繁，而且更难通过。**

这不是猜测：无头模式会暴露大量特征（`navigator.webdriver`、缺失的插件列表、
异常的 `WebGL` 渲染器、没有真实的窗口尺寸变化、`requestAnimationFrame` 时序异常等），
风控系统把这些当强信号。

所以如果你的用法是"后台无头跑"，那么：

- 验证会被频繁触发（常见是每 30–60 分钟一次）
- 即使这个工具帮你过了，成本也在持续上升

**建议：需要处理验证的那个浏览器，用有界面的正常模式跑。**
把"干活"和"验证"分开——干活可以无头，验证那一下要像正常用户。

### 7.4 边界声明

这个工具只在你**自己已登录的会话**里操作你自己账号的验证弹窗，
用来把"人盯着屏幕等弹窗"换成"弹窗来了再叫人"。
它不绕过任何第三方系统的鉴权，不伪造身份，不破解加密挑战。
如果你的使用场景需要规避服务方的风控策略，那不该用这个工具，
应该改用官方 API 或调整使用方式。

---

## 8. 目录结构

```
nightwatch/
├── extension/                    # MV3 扩展
│   ├── manifest.json
│   ├── background/
│   │   ├── service-worker.mjs    # 组装 + 消息路由 + 生命周期
│   │   └── lib/
│   │       ├── config.mjs        # 配置归一化 / 校验 / 导入导出
│   │       ├── mask.mjs          # 密钥打码
│   │       ├── retry.mjs         # 退避 + 重试预算 + 熔断
│   │       ├── log.mjs           # 结构化日志
│   │       ├── state.mjs         # journal / 断点 / 租约
│   │       ├── geometry.mjs      # 人化拖拽轨迹
│   │       ├── vision.mjs        # 视觉模型调用与解析
│   │       ├── signals.mjs       # 四路信号融合
│   │       ├── input.mjs         # CDP 可信输入
│   │       ├── daemon-client.mjs # 与守护脚本通信
│   │       └── orchestrator.mjs  # 主流程编排
│   ├── content/bridge.mjs        # ISOLATED 世界（经典脚本！不能 import）
│   ├── injected/probe.mjs        # MAIN 世界探针（同上）
│   ├── pages/                    # 设置页 + 弹窗
│   └── assets/                   # 图标
├── daemon/nightwatchd.mjs        # 守护脚本
├── mock/                         # 自测用的验证页面
├── tests/
│   ├── unit.test.mjs             # 纯逻辑，60 项
│   └── e2e.mjs                   # 真实浏览器，16 项
├── tools/
│   ├── serve-mock.mjs
│   └── check-syntax.mjs
└── config/nightwatch.config.example.json
```

---

## 9. 验收清单

跑 `npm test && npm run test:e2e`，应看到 `60/60` 与 `16/16`。

手工验收（对着 `npm run mock` 的页面）：

- [ ] 打开滑块页，扩展能识别出「拖动滑块完成拼图」，并成功拖动
- [ ] 故意拖偏，扩展判失败并重试，用尽后停机 + 弹通知
- [ ] 打开 `?mode=fail-always`，确认它在 N 次后**停下**，不是一直重试
- [ ] 打开普通页面（`task.html`），确认**不误报**
- [ ] 在 `task.html` 里跑到一半刷新，确认已完成的步骤被跳过
- [ ] 设置页填错 API Key，点「测试连接」应给出明确错误
- [ ] 导出配置，检查里面**没有**真实 key
- [ ] 日志里搜 `sk-`，应只看到打码后的形式

---

## 10. 已知限制

1. **跨域 iframe 里的验证看得见、点不到。** 浏览器的同源策略挡着，
   探针进不去。这类只能靠截图识别 + 坐标点击（可信输入可以跨域点击），
   但读不到 DOM 就意味着无法确认它到底是不是验证。
2. **canvas 绘制的验证只能靠视觉模型。** 没有 DOM 可读，全靠模型认图，
   模型认错就会拖错——所以必须有复检和重试兜底。
3. **`chrome.debugger` 与开发者工具互斥。** 开着 F12 时附加会失败，
   会降级到合成事件。日志里能看到 `DEVTOOLS_OCCUPIED`。
4. **MV3 的 service worker 会被回收。** 用 `chrome.alarms` 每 60 秒心跳保活，
   但极端情况下仍可能中断；中断后靠 journal 对账恢复。
5. **端到端测试必须用 Chrome for Testing。** 正式版 Chrome / Edge 从 137 版起
   禁用了 `--load-extension`，会静默忽略，测不了扩展。
