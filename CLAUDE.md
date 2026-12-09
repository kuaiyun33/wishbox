@AGENTS.md

> 说明：完整 macOS 打包、签名校验与原子安装流程见 [docs/packaging.md](docs/packaging.md)。日常打包一律在仓库根目录原地执行 `npm run tauri -- build --bundles app`（约 12～14s），禁止 `cargo clean`、更换 `CARGO_TARGET_DIR`、拷出临时目录打包或回退 `src-tauri/Cargo.toml` 的增量加速配置；安装前必须校验 `ZiYong Local Signing`（`5874DC7DE8261787CED3D77E2C8D68ADA8A44E5A`）与 `app.wishbox.desktop`。
