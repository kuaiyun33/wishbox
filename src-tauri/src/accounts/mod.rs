//! Account engine adapted from CodexSwitcher v0.1.55; see docs/acceptance.md.

mod launch_env;
use launch_env::*;
pub(crate) mod models;
pub(crate) use models::*;
mod preferences;
mod profiles;
mod tokens;
pub(crate) use tokens::*;
mod migration;
mod switching;
pub(crate) mod usage;
use migration::*;
mod config;
pub(crate) use config::*;
pub(crate) mod storage;
pub(crate) use storage::*;
pub(crate) mod auth;
pub(crate) use auth::*;
mod auth_import;
pub(crate) mod auto_login;
pub(crate) mod process;
use process::*;
mod quota;
use quota::*;
mod logging;
pub(crate) use logging::*;
mod codex_desktop_state;
pub(crate) mod codex_sessions;
pub(crate) mod commands;
mod oauth;
pub(crate) mod provider_compat;
mod proxy;
mod routing;
pub(crate) mod routing_anthropic;
pub(crate) mod routing_protocol;
pub(crate) mod routing_sse;
pub(crate) mod runtime;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Local, TimeZone, Utc};
use fs2::FileExt;
use provider_compat::{is_longcat_base_url, is_longcat_model};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{Cursor, Read, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const STORE_FILE: &str = "store.json";
const STORE_RECOVERY_FILE: &str = "store.json.recovery";
const SWITCH_DIAGNOSTICS_FILE: &str = "switch-diagnostics.log";
const APP_LOG_DIR: &str = "logs";
const LOCAL_KEY_FILE: &str = "local-profile.key";
const EXPORT_FORMAT: &str = "codex-switcher.bundle";
const EXPORT_VERSION: u32 = 1;
const KEYRING_SERVICE: &str = "app.wishbox.desktop.codex-accounts";
const KEYRING_USER: &str = "profiles";
const CHATGPT_OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const DEFAULT_API_BASE_URL: &str = "https://api.openai.com/v1";
const OFFICIAL_CLIENT_DISPLAY_NAME: &str = "Codex/ChatGPT";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const LOOPBACK_NO_PROXY_VALUES: [&str; 5] = ["localhost", "127.0.0.1", "::1", "[::1]", "0.0.0.0"];
const CODEX_PROXY_ENV_KEYS: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];
pub(crate) const ROUTER_PROVIDER_ID: &str = "codex-switcher-router";
static STORE_IO_MUTEX: Mutex<()> = Mutex::new(());
static MASTER_KEY_MUTEX: Mutex<()> = Mutex::new(());
static APP_LOG_WRITE_MUTEX: Mutex<()> = Mutex::new(());
pub(crate) use proxy::{CHATGPT_USAGE_URL, ProxySettings, build_probe_client, normalize_proxy_url};

#[cfg(test)]
mod tests;
