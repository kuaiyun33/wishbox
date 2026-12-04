# VueUI 更新记录

- 来源：团队 `cloud-en/vueui` 本机当前工作树。复制源码和共享的加载动效样式，在隔离目录重编，不修改组件项目。
- 版本：`@sukeyun/vueui@0.1.0`。上游版本号未变，使用内容摘要标识本次构建。
- 包：`vendor/sukeyun-vueui-0.1.0-62a3bdf6.tgz`
- SHA-256：`62a3bdf62fec071f71c176fc7e31da0bbb63d4dea8836ddd0501ae3a4ee5f1cb`
- 应用不再指定灰阶；亮色和深色均使用 VueUI 默认 Zinc。主界面的背景、文字、边框和滚动条颜色使用 VueUI 自带的语义变量。仅指定模式，不修改组件库源码。

## 验证

- 组件库的 `npm run build:lib`、`npm run check:lib` 通过。
- 随心百宝的 `npm run build`、`npm test`（7 项）和 `npm run test:account-ui` 通过。亮 → 暗 → 亮测试确认无自定义灰阶，外壳和滚动条使用 VueUI 默认颜色。
- 全局移除了应用层额外的焦点外框；Codex 别名、API Key 和 Antigravity 多行输入框的键盘焦点由 VueUI 绘制。加入界面回归断言，确保组件自身焦点边框可见、无额外外圈。

## 恢复旧版

在随心百宝项目根目录运行：

```sh
backup=artifacts/vueui-backup-20261204-62a3bdf6
(cd "$backup" && shasum -a 256 -c SHA256SUMS)
cp "$backup/package.json" "$backup/package-lock.json" "$backup/README.md" ./
cp "$backup/vendor/sukeyun-vueui-0.1.0-16dc1890.tgz" vendor/
# 两个包版本号相同，清掉已安装的组件副本，避免 npm 复用它。
rm -rf node_modules/vueui
npm install --no-audit --no-fund
npm run build
```

恢复仅切换组件包，不影响页面功能和默认中性色配置。
