# VueUI 更新记录

- 来源：团队 `cloud-en/vueui`，提交 `b98aee0eb8bea939db49af6042735ea4805ded9f`。从该提交提取源码，在独立目录构建，未修改组件库工作树。
- 包：`@sukeyun/vueui@0.1.0`，应用锁定 `vendor/sukeyun-vueui-0.1.0-f03168c4.tgz`。
- SHA-256：`f03168c401ea0d3ef11de740b66f72070cf4e6c47779dc5e1639ae3d291d310f`。上游版本号未变，以内容摘要区分构建。

## 验证

- VueUI：`build:lib`、`check:lib` 通过。
- 随心百宝：构建、单测和界面回归通过。Codex 卡片在 840、1040、1400 px 宽度下验证 100%、2%、4% 进度的轨道与填充均留在卡片内，且没有横向溢出。
- 额度条继续复用 VueUI 进度组件。额度布局指定轨道与外层宽度随容器，不改组件库默认尺寸以及其他场景的环形进度。

## 恢复上一个组件包

在随心百宝项目根目录执行：

```sh
backup=artifacts/vueui-refresh-b98aee0e.7ORuGA
(cd "$backup/before" && shasum -a 256 -c ../source-before.sha256)
cp "$backup/before/package.json" "$backup/before/package-lock.json" "$backup/before/README.md" ./
cp "$backup/before/docs/vueui-update.md" docs/
cp "$backup/before/vendor/sukeyun-vueui-0.1.0-62a3bdf6.tgz" vendor/
npm ci --no-audit --no-fund
npm run build
```

此操作只回退组件依赖，保留额度进度条修复。已安装的桌面应用不受影响。
