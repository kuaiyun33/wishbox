//! Antigravity 账号总览与会话 Token 用量后端模块。

pub mod commands;
pub mod models;
pub mod oauth;
mod oauth_client;
pub mod protobuf;
pub mod quota;
pub mod runtime;
pub mod store;
pub mod switch;
pub mod token_usage;

use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 在应用启动阶段绑定 Antigravity 数据目录（`app_data_dir/antigravity`）
pub fn init(app: &AppHandle) {
    if let Ok(base) = app.path().app_data_dir() {
        let dir = base.join("antigravity");
        let _ = fs::create_dir_all(&dir);
        let _ = DATA_DIR.set(dir);
    }
}

/// 获取 Antigravity 模块持久化数据目录
pub fn data_dir() -> Result<PathBuf, String> {
    if let Some(dir) = DATA_DIR.get() {
        if !dir.exists() {
            fs::create_dir_all(dir).map_err(|e| format!("创建 Antigravity 数据目录失败: {e}"))?;
        }
        return Ok(dir.clone());
    }
    let fallback = dirs::data_dir()
        .or_else(dirs::home_dir)
        .ok_or_else(|| "无法定位本地应用数据目录".to_string())?
        .join("app.wishbox.desktop")
        .join("antigravity");
    if !fallback.exists() {
        fs::create_dir_all(&fallback).map_err(|e| format!("创建 Antigravity 数据目录失败: {e}"))?;
    }
    Ok(fallback)
}
