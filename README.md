# 随心百宝 · Wishbox

独立的 macOS 14+ 桌面工具集。使用 Vue 3、TypeScript、团队 VueUI 和 Tauri 2。不会读取旧项目的应用配置，也不会安装 Flux 同步。

## 工具

- 主窗口：侧栏折叠、深色外观、工具导航、通用设置、Dock 和登录项设置。
- 截图翻译：默认全局快捷键 ⇧⌘2。支持冻结多屏、窗口高亮和区域框选、Vision 本地 OCR、原文/译文/对照、四种文本提取格式、复制译图、置顶钉图、重新截图、翻译剪贴板、切换结果窗口、提示音和朗读。
- 默认浏览器：识别本机浏览器，显示 HTTPS、HTTP 和 HTML 的真实绑定，支持打开浏览器、发起系统切换及重新读取。
- 2FA 验证：本地 Base32/TOTP、30 秒刷新、复制验证码和生成导入二维码。密钥不联网、不写盘。
- Codex 账号：OAuth／JSON／API Key 添加、额度与 Token 管理、切号和会话保留、协议转换、配置编辑与恢复、迁移包及操作日志。
- Antigravity：OAuth／Token／本机及 Cockpit Tools 导入、账号切换、配额刷新与提醒、本地会话用量趋势和审计，OAuth 授权与 Token 续期链路对齐 Cockpit Tools。
- 豆包媒体网关：macOS 原生隔离无头 Chrome 工位（免费 Seedream 5.5 无水印透明底生图、多参考图与多轮会话续接）、火山方舟 Seed-Audio-1.5 多密钥池熔断调度、14 套官方角色声优 TTS 2.0/3.0、15 套纯 Node.js 零依赖物理建模本地 SFX、OpenAI 兼容本地 HTTP 网关、LaunchAgent 开机自启与 6 大 AI 客户端 MCP 一键接入。

截图保留在本机。发送到 MyMemory 的是所选区域识别出的文字；使用「翻译剪贴板」时发送的是剪贴板文字。在线翻译不需要密钥，但受 [MyMemory 匿名额度](https://mymemory.translated.net/doc/usagelimits.php) 限制；避免翻译含密码、验证码或机密的内容。

## 开发与验证

```sh
npm ci
npm run tauri -- dev
npm run build
npm test
npm run test:account-ui
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib live_snapshot_reads_system_browsers -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml translates_fixture_png_online -- --ignored --nocapture
npm run tauri -- build --bundles app
```

真实框选须在「系统设置 → 隐私与安全性 → 屏幕与系统音频录制」中授权。若旧应用也在运行，先退出冲突应用或在截图偏好中修改快捷键。在线测试只发送仓库中的合成样图文字，不读取屏幕或剪贴板。浏览器预览不模拟系统权限。账号 UI 验证脚本使用独立 Chrome 配置和模拟 IPC，只加载本地构建，可用 `CHROME_BIN` 指定 Chrome 位置。审核范围与服务依赖的验证边界见 [验收记录](docs/acceptance.md)。

### macOS 快速打包与发布签名

完整打包、缓存复用、验签与安装到 `/Applications/随心百宝.app` 的标准流程见 [打包与安装规范](docs/packaging.md)（所有 AI Agent 打包前必读）。

- **日常快速打包**：在仓库根目录直接运行 `npm run tauri -- build --bundles app`（已开启 Rust 增量并行编译、移除桌面端无用的 `staticlib`/`cdylib` 并开启 `vue-tsc` 增量检查，缓存预热后单次增量打包约 12～14 秒）。不要无故执行 `cargo clean`、更换 `CARGO_TARGET_DIR` 或拷贝到临时目录打包。
- **极限压缩包（可选）**：仅对外分发需减少约 1 MB 体积时，追加 `-- --profile release-dist`（会执行 Fat LTO，耗时约 3～5 分钟）。
- **固定签名要求**：正式包沿用本机的 `ZiYong Local Signing` 证书，证书指纹固定在 `src-tauri/tauri.macos.conf.json`。打包前不要用 `APPLE_SIGNING_IDENTITY` 或临时签名覆盖此配置。若该证书不可用，停止发布，不覆盖已安装版本。安装前用 `codesign --verify --deep --strict <应用包>` 与 `codesign -d -r- <应用包>` 核对签名要求：Bundle ID 为 `app.wishbox.desktop`，且叶证书指纹与配置一致。

## UI 组件来源

`vendor/sukeyun-vueui-0.1.0-9dcec25a.tgz` 是团队 `cloud-en/vueui` 的本地构建快照（包含组件、样式、图标和许可证）。应用通过本地 `vueui` 别名引用整个包，安装时不需要访问私有 npm 源。构建与恢复方法见 [VueUI 更新记录](docs/vueui-update.md)。
