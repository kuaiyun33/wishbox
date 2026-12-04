# 随心百宝 · Wishbox

独立的 macOS 14+ 桌面工具集。使用 Vue 3、TypeScript、团队 VueUI 和 Tauri 2。不会读取旧项目的应用配置，也不会安装 Flux 同步。

## 工具

- 主窗口：侧栏折叠、深色外观、工具导航、通用设置、Dock 和登录项设置。
- 截图翻译：默认全局快捷键 ⇧⌘2。支持冻结多屏、窗口高亮和区域框选、Vision 本地 OCR、原文/译文/对照、四种文本提取格式、复制译图、置顶钉图、重新截图、翻译剪贴板、切换结果窗口、提示音和朗读。
- 默认浏览器：识别本机浏览器，显示 HTTPS、HTTP 和 HTML 的真实绑定，支持打开浏览器、发起系统切换及重新读取。
- 2FA 验证：本地 Base32/TOTP、30 秒刷新、复制验证码和生成导入二维码。密钥不联网、不写盘。
- Codex 账号：OAuth／JSON／API Key 添加、额度与 Token 管理、切号和会话保留、协议转换、配置编辑与恢复、迁移包及操作日志。
- Antigravity：OAuth／Token／本机及 Cockpit Tools 导入、账号切换、配额刷新与提醒、本地会话用量趋势和审计。发布方预配置后，用户直接在浏览器完成 Google 授权，不用填写客户端信息。未配置的版本可打开官方客户端登录，不会自动导入账号。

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

### macOS 发布签名

正式包沿用本机的 `ZiYong Local Signing` 证书，证书指纹固定在 `src-tauri/tauri.macos.conf.json`。打包前不要用 `APPLE_SIGNING_IDENTITY` 或临时签名覆盖此配置。若该证书不可用，停止发布，不覆盖已安装版本。安装前用 `codesign -d -r- <应用包>` 核对签名要求：Bundle ID 为 `app.wishbox.desktop`，且叶证书指纹与配置一致。

### Google 登录发布配置

发布方须为随心百宝注册并获准使用自己的 [Google 桌面 OAuth 客户端](https://developers.google.com/identity/protocols/oauth2/native-app)。构建时从发布环境同时注入 `WISHBOX_DIST_GOOGLE_OAUTH_CLIENT_ID` 和 `WISHBOX_DIST_GOOGLE_OAUTH_CLIENT_SECRET`。桌面应用属于公共客户端：只允许放供本应用分发的桌面配置，不得把服务器密钥、账号 Token 或其他应用的凭据打入应用包，也不得将值写入仓库或构建日志。

优先级：运行时自建部署变量 `WISHBOX_GOOGLE_OAUTH_CLIENT_ID` / `WISHBOX_GOOGLE_OAUTH_CLIENT_SECRET`、构建时发布配置、在高级设置保存的自有客户端。切换 OAuth 客户端后，先前基于其他客户端授权的账号可能需要重新授权。发布前须在 Google 确认所需权限范围及实际授权结果，不能用基础 Google 登录成功替代 Antigravity 接入验证。

## UI 组件来源

`vendor/sukeyun-vueui-0.1.0-f03168c4.tgz` 是团队 `cloud-en/vueui` 的本地构建快照（包含组件、样式、图标和许可证）。应用通过本地 `vueui` 别名引用整个包，安装时不需要访问私有 npm 源。构建与恢复方法见 [VueUI 更新记录](docs/vueui-update.md)。
