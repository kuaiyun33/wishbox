# 随心百宝（Wishbox）macOS 打包与安装规范

本文档面向开发者与所有 AI Agent（Claude Code、Codex、Cursor、Antigravity、OpenCode、Pi 等），约定本仓库日常快速打包、签名校验与安装到 `/Applications/随心百宝.app` 的标准做法。

## 1. 默认快速打包命令（日常必须使用）

在仓库根目录直接执行：

```sh
npm run tauri -- build --bundles app
```

- **产物位置**：`src-tauri/target/release/bundle/macos/随心百宝.app`
- **正常耗时**：缓存已预热时，单次增量打包约 **12～14 秒**（改前端约 14s，改 Rust 约 12s）。首次切换构建配置或全新环境需要预热一次依赖缓存（约 4 分钟）。
- **默认只打 `.app`**：日常本地安装不要额外打 `.dmg`，跳过 `hdiutil` 磁盘映像打包即可大幅减少等待；仅当用户明确需要 `.dmg` 安装镜像时，才使用 `--bundles app,dmg`。

### 为什么这么快（勿回退）

当前仓库已在零副作用前提下完成增量构建优化：

1. `src-tauri/Cargo.toml`：
   - `[lib]` 仅保留 `crate-type = ["rlib"]`（本项目为纯 macOS 桌面应用，移除移动端 FFI 用的 `staticlib`/`cdylib`，避免每次白打包 187MB `.a` 与 `.dylib`）。
   - `[profile.release]` 使用 `opt-level = 2`、`lto = "off"`、`incremental = true`、`panic = "abort"`、`strip = true`，避免单核全量重编与跨 646 个依赖的 Fat LTO。
   - `[profile.release.package."*"]` 保持 `opt-level = 3`、`codegen-units = 16`（加密、压缩、SQLite、网络、Tokio 等依赖全速优化并长期复用缓存）。
   - `[profile.release.build-override]` 启用 `opt-level = 2`、`codegen-units = 16`（加速 `tauri::generate_handler!`、`serde_derive` 及嵌入资源 Brotli 压缩）。
2. `tsconfig.json`：
   - 开启 `"incremental": true`，缓存写入 `./node_modules/.tmp/tsconfig.app.tsbuildinfo`（已被 `.gitignore` 忽略），类型检查严格度不变。

## 2. 给 Agent 的构建红线（避免把 13 秒拖回 5 分钟）

1. **禁止无故清理缓存**：不要执行 `cargo clean`、不要删除 `src-tauri/target/release` 或 `node_modules/.tmp/tsconfig.app.tsbuildinfo`。
2. **禁止脱离原工作区缓存打包**：不要把仓库整体拷贝到 `/tmp` 等临时目录再执行 `tauri build`，也不要自定义新的 `CARGO_TARGET_DIR`，否则会丢弃依赖与增量缓存，重新全量编译约 4 分钟。
3. **禁止回退加速配置**：不要将 `src-tauri/Cargo.toml` 的 `[profile.release]` 改回 `lto = true` / `codegen-units = 1` / `incremental = false`，也不要重新加回 `staticlib` / `cdylib`。
4. **极致压缩仅用于显式对外发布**：只有在用户明确要求“对外分发极限小体积包（少约 1 MB）”时，才显式指定备选 profile（会走 Fat LTO，耗时 3～5 分钟）：
   ```sh
   npm run tauri -- build --bundles app -- --profile release-dist
   ```

## 3. macOS 固定签名要求（红线）

正式包固定使用本机证书 **`ZiYong Local Signing`**，指纹已固定在 `src-tauri/tauri.macos.conf.json`：

- **Bundle ID**：`app.wishbox.desktop`
- **叶证书 SHA-1 指纹**：`5874DC7DE8261787CED3D77E2C8D68ADA8A44E5A`

规则：
- 打包前**禁止**通过 `APPLE_SIGNING_IDENTITY`、临时签名（`-` / ad-hoc）或 `--no-sign` 覆盖该配置。
- 若本机找不到该证书，**立即停止发布**，严禁覆盖 `/Applications/随心百宝.app`（否则会导致 macOS 录屏、辅助功能等 TCC 权限身份失效）。
- 安装前必须执行以下两条校验且全部通过：

```sh
APP="src-tauri/target/release/bundle/macos/随心百宝.app"
codesign --verify --deep --strict --verbose=2 "$APP"
codesign -d -r- "$APP"
```

期望输出中 `designated` 必须同时包含：
- `identifier "app.wishbox.desktop"`
- `certificate leaf = H"5874dc7de8261787ced3d77e2c8d68ada8a44e5a"`

## 4. 安全安装到 `/Applications/随心百宝.app`

仅在用户要求安装/覆盖本机应用且上述签名校验通过后执行：

```zsh
set -euo pipefail
NEW_APP="src-tauri/target/release/bundle/macos/随心百宝.app"
INSTALLED="/Applications/随心百宝.app"

# 1. 复核新包身份与签名
[[ $(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$NEW_APP/Contents/Info.plist") == "app.wishbox.desktop" ]]
codesign --verify --deep --strict "$NEW_APP"
codesign -d -r- "$NEW_APP" 2>&1 | grep -q '5874dc7de8261787ced3d77e2c8d68ada8a44e5a'

# 2. 退出运行中的旧实例（若未运行则忽略）
osascript -e 'tell application id "app.wishbox.desktop" to quit' 2>/dev/null || true
sleep 1

# 3. 同卷暂存并原子替换，失败自动回滚
STAGE=$(mktemp -d /Applications/.wishbox-install.XXXXXX)
REPLACED=0
cleanup() {
  if (( REPLACED == 0 )) && [[ -d "$STAGE/previous.app" ]]; then
    [[ -d "$INSTALLED" ]] && mv "$INSTALLED" "$STAGE/rejected.app" || true
    mv "$STAGE/previous.app" "$INSTALLED" || true
  fi
  rm -rf -- "$STAGE"
}
trap cleanup EXIT

ditto "$NEW_APP" "$STAGE/随心百宝.app"
codesign --verify --deep --strict "$STAGE/随心百宝.app"
if [[ -d "$INSTALLED" ]]; then
  mv "$INSTALLED" "$STAGE/previous.app"
fi
mv "$STAGE/随心百宝.app" "$INSTALLED"
codesign --verify --deep --strict "$INSTALLED"
REPLACED=1

# 4. 启动确认
open -a "$INSTALLED"
```

## 5. 磁盘缓存提示

- `src-tauri/target/release` 为快速增量打包的核心缓存，日常请保留。
- 若仅需清理磁盘空间，可按需清理 `src-tauri/target/debug`（不影响 release 增量打包缓存）。
