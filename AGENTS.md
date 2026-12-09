# Wishbox（随心百宝）Agent 协作规范

本仓库为独立的 macOS 14+ Tauri 2 桌面应用（Vue 3 + TypeScript + VueUI + Rust）。

## 打包与安装（必须遵守）

执行打包或安装到 `/Applications/随心百宝.app` 前，**先遵循以下规则**，完整步骤与安全替换脚本见 `docs/packaging.md`：

1. **直接原地快速增量打包**：
   - 在仓库根目录运行 `npm run tauri -- build --bundles app`（缓存已预热时约 **12～14 秒**完成），产物位于 `src-tauri/target/release/bundle/macos/随心百宝.app`。
   - 除非用户明确要求 `.dmg` 分发镜像，否则**不要**额外打包 `.dmg`。
2. **禁止破坏构建缓存**：
   - **禁止**无故执行 `cargo clean` 或删除 `src-tauri/target/release`、`node_modules/.tmp/tsconfig.app.tsbuildinfo`。
   - **禁止**把仓库拷贝到 `/tmp` 等临时目录打包，也不要覆盖 `CARGO_TARGET_DIR`（否则会丢弃 646 个依赖缓存，从 ~13 秒退化为 ~4 分钟）。
3. **禁止回退加速配置**：
   - 保留 `src-tauri/Cargo.toml` 中的 `crate-type = ["rlib"]`、`[profile.release]`（`opt-level = 2`、`lto = "off"`、`incremental = true`、`panic = "abort"`、`strip = true`）、`[profile.release.package."*"]`（`opt-level = 3`）、`[profile.release.build-override]`（`opt-level = 2`），以及 `tsconfig.json` 中的 `incremental: true`。
   - 仅当用户明确要求对外发布极限小体积包（少约 1 MB）时，才追加 `-- --profile release-dist`（会执行 Fat LTO，耗时 3～5 分钟）。
4. **固定签名与验签红线**：
   - 正式包固定使用 `src-tauri/tauri.macos.conf.json` 中的本机证书 `ZiYong Local Signing`（SHA-1：`5874DC7DE8261787CED3D77E2C8D68ADA8A44E5A`），Bundle ID 为 `app.wishbox.desktop`。
   - **禁止**用 `APPLE_SIGNING_IDENTITY`、ad-hoc（`-`）或 `--no-sign` 覆盖；证书不可用时立即停止，严禁覆盖 `/Applications/随心百宝.app`。
   - 安装前必须同时通过 `codesign --verify --deep --strict` 与 `codesign -d -r-`（核对 `identifier "app.wishbox.desktop"` 与叶证书指纹 `5874dc7de8261787ced3d77e2c8d68ada8a44e5a`），并使用 `docs/packaging.md` 中的 `ditto` 同卷原子替换流程。
