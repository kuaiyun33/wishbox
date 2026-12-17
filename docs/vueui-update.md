# VueUI 更新记录

当前依赖为 `@sukeyun/vueui@0.1.0`，由团队 `verlan/vueui` 提交 `f57c805c9a75adfc69c07d94f48131c5792f99f5` 加本次毫秒单位变更独立构建。版本号保持不变，通过文件内容摘要区分构建。

- 本地快照为 `vendor/sukeyun-vueui-0.1.0-f223fac9.tgz`
- SHA-256 为 `f223fac958343d7ecf7f2f4717baadb335ab069189583cecc2e402be7ed30934`

## 时间单位

`Message`、`Notification` 和任务通知的 `duration` 均按毫秒传递，`0` 或 `null` 让提示常驻。普通消息和通知默认显示 4500 毫秒。任务通知默认仅成功时自动关闭，可显式指定时长。

账号页的操作失败和切换账号提示沿用 `duration: 5000`，鼠标未悬停时显示 5 秒。账号控件直接转交这个值，无需再次换算。

倒计时的 `duration`、`urgent`、`start(ms)` 和相对时间的 `justNowThreshold` 也按毫秒传递。倒计时的 `seconds` 仍返回向上取整的秒数。

## 构建与验证

在 VueUI 源码目录执行 `npm run verify` 和 `npm pack`。取压缩包 SHA-256 的前 8 位作为文件名后缀，将快照放入随心百宝的 `vendor/`，更新 `package.json` 中的 `vueui` 文件路径。在随心百宝项目根目录执行以下命令刷新锁文件并验证前端。

```sh
npm install --no-audit --no-fund
npm run build
node --experimental-test-module-mocks --test --test-concurrency=2 tests/*.test.ts tests/*.test.mjs
npm run test:account-ui
```

## 恢复上一个组件包

上一个快照 `vendor/sukeyun-vueui-0.1.0-9dcec25a.tgz` 仍保留在 `vendor/` 目录中（SHA-256：`9dcec25ab3ddecde8c0531053c0c996caf31d8dead6ceaf980ab7dd9dd27f8c9`）。如需回退，在随心百宝项目根目录将 `package.json` 中的 `vueui` 改回 `"file:vendor/sukeyun-vueui-0.1.0-9dcec25a.tgz"` 后执行：

```sh
npm install --no-audit --no-fund
npm run build
```

上一个快照按秒解释消息时长。回退后账号页的 `5000` 会再次表示 5000 秒。以上操作不会替换已安装的桌面应用。
