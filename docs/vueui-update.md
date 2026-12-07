# VueUI 更新记录

- 来源：团队 `cloud-en/vueui`（基于提交 `d509540fdb1de410ad4be8374c3b11a9e3d40ad8` 及当前工作树本地更新）。从本地源码目录拷贝至独立临时目录构建并打包，未修改组件库工作树。
- 包：`@sukeyun/vueui@0.1.0`，应用锁定 `vendor/sukeyun-vueui-0.1.0-9dcec25a.tgz`。
- SHA-256：`9dcec25ab3ddecde8c0531053c0c996caf31d8dead6ceaf980ab7dd9dd27f8c9`。上游版本号未变，以内容摘要区分构建。

## 验证

- VueUI：`build:lib`、`check:lib` 通过（`vueui.js` 773.76 kB、`vueui.css` 364.85 kB、15 个按需语言包、219 个导出项、358 个声明文件）。
- 随心百宝：`npm run build`（`vue-tsc --noEmit && vite build`）、`npm test` 与 `npm run test:account-ui` 界面回归通过。

## 恢复上一个组件包

上一个快照 `vendor/sukeyun-vueui-0.1.0-f03168c4.tgz` 仍保留在 `vendor/` 目录中（SHA-256：`f03168c401ea0d3ef11de740b66f72070cf4e6c47779dc5e1639ae3d291d310f`）。如需回退，在随心百宝项目根目录将 `package.json` 中的 `vueui` 改回 `"file:vendor/sukeyun-vueui-0.1.0-f03168c4.tgz"` 后执行：

```sh
npm install --no-audit --no-fund
npm run build
```

此操作只回退组件依赖，已安装的桌面应用不受影响。
