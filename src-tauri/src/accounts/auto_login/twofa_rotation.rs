//! ChatGPT 2FA 一键更换的无痕浏览器流程。
//!
//! 登录 ChatGPT 后进入「设置 → 安全」，关闭旧的两步验证，再启用新的验证器，
//! 从页面读取新密钥并用它生成验证码完成验证。新旧密钥都会先写入受保护的本地
//! 恢复备份（目录 700、文件 600，并生成同名 PNG），随后才回传给管理器加密回存；
//! 日志只记录备份路径和密钥长度，不记录密钥内容。

use super::browser::{
    click_script, eval_json, fill_script, prompt_email_code, webview_proxy_url, BrowserRunCallbacks,
    BrowserRunError, ObservedPage, WindowCleanup, MACOS_WEBKIT_UA, OBSERVE_SCRIPT, WINDOW_PREFIX,
};
use super::core::{mask_email, totp_code};
use crate::accounts::ProxySettings;
use crate::applog::log_line;
use chrono::Utc;
use serde::Deserialize;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::utils::config::BackgroundThrottlingPolicy;
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::watch;
use url::Url;
use uuid::Uuid;

/// 一次「更换 ChatGPT 2FA」的浏览器入参。
pub(crate) struct TwofaRotateRequest {
    pub(crate) email: String,
    pub(crate) password: String,
    pub(crate) current_totp: String,
    pub(crate) pickup_url: String,
    pub(crate) proxy: ProxySettings,
    pub(crate) http_client: reqwest::Client,
    pub(crate) window_slot: usize,
    pub(crate) callbacks: BrowserRunCallbacks,
    pub(crate) cancel_rx: watch::Receiver<bool>,
}

/// 更换成功后的结果；新密钥由调用方立即加密回存，不在此结构外传播。
pub(crate) struct TwofaRotateOutcome {
    /// ChatGPT 新生成并由页面展示的 2FA 密钥，调用方需立即加密回存。
    pub(crate) new_totp: String,
    pub(crate) backup_code_count: usize,
    pub(crate) backup_downloaded: bool,
}

const TWOFA_LOGIN_TIMEOUT: Duration = Duration::from_secs(8 * 60);
const TWOFA_SETTINGS_TIMEOUT: Duration = Duration::from_secs(3 * 60);
const TWOFA_WINDOW_TITLE: &str = "ChatGPT 2FA 更换（无痕）";

/// 读取 ChatGPT 安全设置中 2FA 卡片的状态与可用按钮。
const TWOFA_CONTROLS_SCRIPT: &str = r#"(() => {
  try {
    const norm = value => (value || '').replace(/\s+/g, ' ').trim();
    const visible = el => {
      try {
        if (!el) return false;
        const r = el.getBoundingClientRect();
        const s = getComputedStyle(el);
        return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none' && Number(s.opacity) > 0.15;
      } catch { return false; }
    };
    const phrase = /two[- ]?factor|two[- ]?step|2fa|mfa|multi[- ]?factor|两步验证|双重验证|双因素|多因素/gi;
    const nodes = [...document.querySelectorAll('h1,h2,h3,h4,h5,div,span,p,label,button')]
      .filter(visible)
      .map(el => ({ el, text: norm(el.innerText || el.textContent) }))
      .filter(item => item.text && item.text.length <= 160 && phrase.test(item.text))
      .sort((a, b) => a.text.length - b.text.length);
    if (!nodes.length) {
      const labels = [...document.querySelectorAll('button,[role="button"],a')]
        .filter(visible)
        .map(el => norm(el.innerText || el.getAttribute('aria-label')))
        .filter(Boolean)
        .slice(0, 40);
      return JSON.stringify({ found: false, enabled: false, buttons: [], switches: [], labels });
    }
    const container = nodes[0].el.closest('section') || nodes[0].el.parentElement || nodes[0].el;
    const buttons = [...container.querySelectorAll('button,[role="button"],[role="switch"],a,input[type="button"]')]
      .filter(visible)
      .map(el => ({
        label: norm(el.innerText || el.value || el.getAttribute('aria-label')),
        checked: el.getAttribute('aria-checked'),
        role: el.getAttribute('role') || el.tagName.toLowerCase(),
      }))
      .filter(item => item.label || item.checked !== null);
    const switches = [...document.querySelectorAll('[role="switch"]')]
      .filter(visible)
      .map(el => el.getAttribute('aria-checked'));
    const enabled = switches.includes('true') || /(?:is|已)启用|turned on|is on|enabled/i.test(nodes[0].text)
      || buttons.some(b => /disable|turn off|关闭|停用|禁用/i.test(b.label));
    return JSON.stringify({ found: true, enabled, buttons, switches, labels: [], matched: nodes[0].text });
  } catch (error) {
    return JSON.stringify({ found: false, enabled: false, buttons: [], switches: [], labels: [], error: String(error) });
  }
})()"#;

/// 从设置页读取 2FA 新密钥（优先 otpauth URI，其次手动密钥展示框）。
const TWOFA_KEY_SCRIPT: &str = r#"(() => {
  try {
    const norm = value => (value || '').replace(/\s+/g, ' ').trim();
    const visible = el => {
      try {
        const r = el.getBoundingClientRect();
        const s = getComputedStyle(el);
        return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none' && Number(s.opacity) > 0.15;
      } catch { return false; }
    };
    const found = [];
    const push = raw => {
      const value = String(raw || '').toUpperCase().replace(/[^A-Z2-7]/g, '');
      if (value.length >= 16 && value.length <= 64) found.push(value);
    };
    for (const el of document.querySelectorAll('a[href^="otpauth://"], img[src^="otpauth://"]')) {
      if (!visible(el)) continue;
      const href = decodeURIComponent(el.getAttribute('href') || el.getAttribute('src') || '');
      const match = /[?&]secret=([A-Z2-7]+)/i.exec(href);
      if (match) push(match[1]);
    }
    for (const el of document.querySelectorAll('code, pre, kbd, samp, input[readonly], textarea, [data-testid*="key" i], [class*="key" i], [id*="key" i]')) {
      if (!visible(el)) continue;
      const text = el.value || el.innerText || el.textContent || '';
      for (const match of text.matchAll(/(?:[A-Z2-7]{4}[\s-]?){4,16}/g)) push(match[0]);
    }
    const body = norm(document.body ? document.body.innerText : '');
    const anchor = body.search(/setup key|manual key|can't scan|cannot scan|enter.*key|无法扫描|手动输入|设置密钥|密钥/i);
    if (anchor >= 0) {
      const segment = body.slice(anchor, anchor + 600);
      for (const match of segment.matchAll(/(?:[A-Z2-7]{4}[\s-]?){4,16}/g)) push(match[0]);
    }
    return JSON.stringify([...new Set(found)]);
  } catch (error) {
    return JSON.stringify([]);
  }
})()"#;

/// 读取页面上的备用代码（只用于计数与触发下载，不把明文写入日志）。
const TWOFA_BACKUP_CODE_SCRIPT: &str = r#"(() => {
  try {
    const visible = el => {
      try {
        const r = el.getBoundingClientRect();
        const s = getComputedStyle(el);
        return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none';
      } catch { return false; }
    };
    const codes = new Set();
    for (const el of document.querySelectorAll('code, li, td, span, div')) {
      if (!visible(el)) continue;
      const text = (el.innerText || el.textContent || '').trim();
      if (/^[A-Z0-9]{4,6}[- ][A-Z0-9]{4,6}$/i.test(text)) codes.add(text.toUpperCase());
    }
    return JSON.stringify([...codes]);
  } catch (error) {
    return JSON.stringify([]);
  }
})()"#;

/// 读取当前打开的对话框（关闭 2FA 的确认弹窗）结构，仅用于诊断与精确定位按钮。
const TWOFA_DIALOG_SCRIPT: &str = r#"(() => {
  try {
    const norm = value => (value || '').replace(/\s+/g, ' ').trim();
    const visible = el => {
      try {
        const r = el.getBoundingClientRect();
        const s = getComputedStyle(el);
        return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none' && Number(s.opacity) > 0.15;
      } catch { return false; }
    };
    const dialogs = [...document.querySelectorAll('[role="dialog"], [aria-modal="true"], dialog[open]')].filter(visible);
    return JSON.stringify(dialogs.map(dialog => ({
      text: norm(dialog.innerText || '').slice(0, 600),
      html: (dialog.outerHTML || '').slice(0, 6000),
      buttons: [...dialog.querySelectorAll('button, [role="button"], input[type="submit"]')].filter(visible).map(button => ({
        label: norm(button.innerText || button.value || button.getAttribute('aria-label') || ''),
        disabled: Boolean(button.disabled) || button.getAttribute('aria-disabled') === 'true',
      })),
      inputs: [...dialog.querySelectorAll('input, textarea')].filter(visible).map(input => ({
        type: input.type || '',
        name: input.name || '',
        placeholder: input.placeholder || '',
      })),
    })));
  } catch (error) {
    return JSON.stringify([]);
  }
})()"#;

/// 点击用户头像/账号菜单（图标按钮没有可读文本时按常见属性兜底）。
const TWOFA_PROFILE_SCRIPT: &str = r#"(() => {
  try {
    const visible = el => {
      try {
        const r = el.getBoundingClientRect();
        const s = getComputedStyle(el);
        return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none';
      } catch { return false; }
    };
    const candidates = [...document.querySelectorAll('button,[role="button"]')].filter(visible);
    let target = document.querySelector('[data-testid="accounts-profile-button"]')
      || document.querySelector('img[alt*="User" i]')?.closest('button')
      || candidates.find(el => /profile|account|account menu|用户|账户|个人/i.test(el.getAttribute('aria-label') || ''))
      || candidates.find(el => el.querySelector('img'));
    if (!target) return JSON.stringify('');
    const label = (target.getAttribute('aria-label') || target.innerText || 'profile').trim();
    target.click();
    return JSON.stringify(label);
  } catch (error) {
    return JSON.stringify('');
  }
})()"#;

/// 同步读取 ChatGPT 会话，确认登录态与目标账号一致。
const TWOFA_SESSION_SCRIPT: &str = r#"(() => {
  try {
    const xhr = new XMLHttpRequest();
    xhr.open('GET', '/api/auth/session', false);
    xhr.send();
    const data = JSON.parse(xhr.responseText || '{}');
    return JSON.stringify({ status: xhr.status, email: (data && data.user && data.user.email) || '' });
  } catch (error) {
    return JSON.stringify({ status: 0, email: '', error: String(error) });
  }
})()"#;

/// 列出页面输入框的可访问属性，便于定位登录页实际输入控件。
const TWOFA_INPUTS_SCRIPT: &str = r#"(() => {
  try {
    const items = [];
    for (const el of document.querySelectorAll('input,textarea,[contenteditable="true"],[role="textbox"]')) {
      const r = el.getBoundingClientRect();
      const s = getComputedStyle(el);
      items.push({
        tag: el.tagName,
        type: el.getAttribute('type') || '',
        name: el.getAttribute('name') || '',
        placeholder: el.getAttribute('placeholder') || '',
        aria: el.getAttribute('aria-label') || '',
        role: el.getAttribute('role') || '',
        visible: r.width > 1 && r.height > 1 && s.display !== 'none' && s.visibility !== 'hidden',
        w: Math.round(r.width),
        h: Math.round(r.height),
        readonly: !!el.readOnly,
        disabled: !!el.disabled,
      });
    }
    return JSON.stringify(items);
  } catch (error) {
    return JSON.stringify([{ error: String(error) }]);
  }
})()"#;

/// 优先提交当前输入框所在表单/最近按钮，回退 Enter，避免点到社交登录按钮。
const TWOFA_ADVANCE_SCRIPT: &str = r#"(() => {
  try {
    const el = document.querySelector('input[name="email"], input[type="email"], input[autocomplete="username"], input[placeholder*="电子邮件"], input[placeholder*="email" i], input[aria-label*="电子邮"], input[aria-label*="email" i], input[type="text"], input[name="password"], input[type="password"]');
    if (!el) return JSON.stringify('no-input');
    el.focus();
    let node = el;
    for (let i = 0; i < 6 && node; i += 1, node = node.parentElement) {
      const buttons = [...node.querySelectorAll('button,[role="button"],input[type="submit"]')].filter(btn => {
        const r = btn.getBoundingClientRect();
        const s = getComputedStyle(btn);
        return !btn.disabled && r.width > 1 && r.height > 1 && s.display !== 'none' && s.visibility !== 'hidden';
      });
      const btn = buttons.find(btn => /^(continue|next|继续|下一步|log in|登录)$/i.test((btn.innerText || btn.value || btn.getAttribute('aria-label') || '').trim()));
      if (btn) {
        const label = (btn.innerText || btn.value || btn.getAttribute('aria-label') || '').trim();
        btn.click();
        return JSON.stringify('button:' + label);
      }
    }
    const globalButtons = [...document.querySelectorAll('button,[role="button"],input[type="submit"]')].filter(btn => {
      const r = btn.getBoundingClientRect();
      const s = getComputedStyle(btn);
      return !btn.disabled && r.width > 1 && r.height > 1 && s.display !== 'none' && s.visibility !== 'hidden';
    });
    const globalBtn = globalButtons.find(btn => /^(continue|next|继续|下一步|log in|登录)$/i.test((btn.innerText || btn.value || btn.getAttribute('aria-label') || '').trim()));
    if (globalBtn) {
      const label = (globalBtn.innerText || globalBtn.value || globalBtn.getAttribute('aria-label') || '').trim();
      globalBtn.click();
      return JSON.stringify('global:' + label);
    }
    const form = el.closest('form');
    if (form && typeof form.requestSubmit === 'function') {
      form.requestSubmit();
      return JSON.stringify('form');
    }
    for (const type of ['keydown', 'keypress', 'keyup']) {
      el.dispatchEvent(new KeyboardEvent(type, { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }));
    }
    return JSON.stringify('enter');
  } catch (error) {
    return JSON.stringify('error:' + String(error));
  }
})()"#;

/// 抓取 MFA 卡片附近的 DOM 结构，用于定位真实的开关/管理入口。
const TWOFA_MFA_HTML_SCRIPT: &str = r#"(() => {
  try {
    const norm = value => (value || '').replace(/\s+/g, ' ').trim();
    const visible = el => {
      try {
        const r = el.getBoundingClientRect();
        const s = getComputedStyle(el);
        return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none';
      } catch { return false; }
    };
    const nodes = [...document.querySelectorAll('h1,h2,h3,h4,h5,div,span,p,button')]
      .filter(visible)
      .map(el => ({ el, text: norm(el.innerText || el.textContent) }))
      .filter(item => item.text && item.text.length < 160 && /多因素|MFA|two[- ]?factor/i.test(item.text))
      .sort((a, b) => a.text.length - b.text.length);
    if (!nodes.length) return JSON.stringify('');
    const section = nodes[0].el.closest('section') || nodes[0].el.parentElement?.parentElement || nodes[0].el;
    return JSON.stringify(section.outerHTML.slice(0, 8000));
  } catch (error) {
    return JSON.stringify('error:' + String(error));
  }
})()"#;

fn success_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("two-factor authentication is enabled")
        || lower.contains("two-factor authentication is on")
        || lower.contains("two-factor authentication was enabled")
        || text.contains("已启用两步验证")
        || text.contains("双重验证已启用")
        || text.contains("两步验证已启用")
        || text.contains("已开启两步验证")
}

fn disabled_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("two-factor authentication is disabled")
        || lower.contains("two-factor authentication was disabled")
        || text.contains("已关闭两步验证")
        || text.contains("双重验证已关闭")
        || text.contains("两步验证已关闭")
}

#[derive(Debug, Default, Deserialize)]
struct TwofaDialog {
    #[serde(default)]
    text: String,
    #[serde(default)]
    html: String,
    #[serde(default)]
    buttons: Vec<TwofaDialogButton>,
    #[serde(default)]
    inputs: Vec<TwofaDialogInput>,
}

#[derive(Debug, Default, Deserialize)]
struct TwofaDialogButton {
    #[serde(default)]
    label: String,
    #[serde(default)]
    disabled: bool,
}

#[derive(Debug, Default, Deserialize)]
struct TwofaDialogInput {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    placeholder: String,
}

async fn dialogs(window: &WebviewWindow) -> Vec<TwofaDialog> {
    eval_json::<Vec<TwofaDialog>>(window, TWOFA_DIALOG_SCRIPT)
        .await
        .unwrap_or_default()
}

/// 记录当前对话框结构；只在状态变化或超时未确认时调用，避免刷屏。
async fn log_dialog_digest(window: &WebviewWindow, masked: &str, stage: &str, with_html: bool) {
    let found = dialogs(window).await;
    let url = window.url().map(|value| value.to_string()).unwrap_or_default();
    if found.is_empty() {
        log_line!("[auto-login][{masked}][2fa] {stage} 未发现对话框 url={url}");
        return;
    }
    for dialog in found {
        let buttons = dialog
            .buttons
            .iter()
            .map(|button| {
                if button.disabled {
                    format!("{}(禁用)", button.label)
                } else {
                    button.label.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" | ");
        let inputs = dialog
            .inputs
            .iter()
            .map(|input| format!("{}/{}/{}", input.kind, input.name, input.placeholder))
            .collect::<Vec<_>>()
            .join(" | ");
        if with_html {
            log_line!(
                "[auto-login][{masked}][2fa] {stage} 对话框 text={} buttons=[{buttons}] inputs=[{inputs}] html={}",
                dialog.text,
                dialog.html
            );
        } else {
            log_line!(
                "[auto-login][{masked}][2fa] {stage} 对话框 text={} buttons=[{buttons}] inputs=[{inputs}]",
                dialog.text
            );
        }
    }
}

async fn observe(window: &WebviewWindow) -> Option<ObservedPage> {
    eval_json::<ObservedPage>(window, OBSERVE_SCRIPT).await
}

async fn fill(window: &WebviewWindow, selectors: &[&str], value: &str) -> bool {
    let script = fill_script(selectors, value);
    eval_json::<bool>(window, &script).await.unwrap_or(false)
}

async fn click(window: &WebviewWindow, labels: &[&str]) -> bool {
    let script = click_script(labels, None);
    eval_json::<String>(window, &script)
        .await
        .map(|clicked| !clicked.is_empty())
        .unwrap_or(false)
}

async fn advance(window: &WebviewWindow) -> String {
    eval_json::<String>(window, TWOFA_ADVANCE_SCRIPT)
        .await
        .unwrap_or_else(|| "unreadable".to_string())
}

/// 页面水合竞态兜底：连续填写无进展时强制重载，让 React 重新挂载。
async fn reload_page(window: &WebviewWindow) {
    let _ = eval_json::<String>(
        window,
        "(() => { try { location.reload(); return 'ok'; } catch { return ''; } })()",
    )
    .await;
}

fn page_digest(page: &ObservedPage) -> String {
    let mut parts = vec![format!("url={}", page.url)];
    if !page.title.trim().is_empty() {
        parts.push(format!("title={}", page.title.trim()));
    }
    let headings: Vec<&str> = page
        .headings
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .take(4)
        .collect();
    if !headings.is_empty() {
        parts.push(format!("headings={}", headings.join(" | ")));
    }
    let buttons: Vec<&str> = page
        .buttons
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .take(18)
        .collect();
    if !buttons.is_empty() {
        parts.push(format!("buttons={}", buttons.join(" | ")));
    }
    let text: String = page.text.chars().take(260).collect();
    if !text.trim().is_empty() {
        parts.push(format!("text={}", text.trim()));
    }
    parts.join(" · ")
}

/// 开启阶段的短摘要：仅 URL + 标题 + 前几个标题，避免刷屏。
fn page_digest_short(page: &ObservedPage) -> String {
    let headings: Vec<&str> = page
        .headings
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .take(3)
        .collect();
    format!(
        "url={} title={} headings={}",
        page.url,
        page.title.trim(),
        headings.join(" | ")
    )
}

async fn pause(ms: u64, cancel_rx: &watch::Receiver<bool>) -> Result<(), BrowserRunError> {
    if *cancel_rx.borrow() {
        return Err(BrowserRunError::new("已取消").with_hint("cancelled"));
    }
    tokio::time::sleep(Duration::from_millis(ms)).await;
    if *cancel_rx.borrow() {
        return Err(BrowserRunError::new("已取消").with_hint("cancelled"));
    }
    Ok(())
}

/// 把密钥写入仅当前用户可读的恢复备份，并尽力生成一张同名 PNG。
///
/// 这是用户在更换 2FA 前明确要求的安全网：一旦回存或验证失败，仍可从备份找回。
/// 返回文本备份路径；PNG 生成失败不影响文本备份。
fn backup_secret(email: &str, secret: &str, stage: &str) -> Result<PathBuf, BrowserRunError> {
    let home = std::env::var("HOME")
        .map_err(|error| BrowserRunError::new(format!("无法定位用户目录：{error}")))?;
    let dir = PathBuf::from(home).join("Desktop").join("随心百宝-2FA备份");
    fs::create_dir_all(&dir)
        .map_err(|error| BrowserRunError::new(format!("无法创建 2FA 备份目录：{error}")))?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));

    let safe_email: String = email
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '@' | '+' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let base = format!(
        "{safe_email}-{stage}-{}",
        Utc::now().format("%Y%m%d-%H%M%S")
    );
    let txt = dir.join(format!("{base}.txt"));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&txt)
        .map_err(|error| BrowserRunError::new(format!("无法写入 2FA 备份：{error}")))?;
    writeln!(file, "email: {email}")
        .map_err(|error| BrowserRunError::new(format!("无法写入 2FA 备份：{error}")))?;
    writeln!(file, "stage: {stage}")
        .map_err(|error| BrowserRunError::new(format!("无法写入 2FA 备份：{error}")))?;
    writeln!(file, "created: {}", Utc::now().to_rfc3339())
        .map_err(|error| BrowserRunError::new(format!("无法写入 2FA 备份：{error}")))?;
    writeln!(file, "secret: {secret}")
        .map_err(|error| BrowserRunError::new(format!("无法写入 2FA 备份：{error}")))?;
    file.sync_all()
        .map_err(|error| BrowserRunError::new(format!("无法落盘 2FA 备份：{error}")))?;

    let escaped_email = email.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let escaped_secret = secret.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let created = Utc::now().to_rfc3339();
    let svg_body = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="700">
<rect width="100%" height="100%" fill="#ffffff"/>
<text x="50" y="80" font-family="PingFang SC, Helvetica, sans-serif" font-size="34" fill="#111111">随心百宝 2FA 恢复备份</text>
<text x="50" y="140" font-family="PingFang SC, Helvetica, sans-serif" font-size="22" fill="#444444">账号：{escaped_email}</text>
<text x="50" y="180" font-family="PingFang SC, Helvetica, sans-serif" font-size="22" fill="#444444">类型：{stage}</text>
<text x="50" y="220" font-family="PingFang SC, Helvetica, sans-serif" font-size="22" fill="#444444">时间：{created}</text>
<text x="50" y="320" font-family="Menlo, monospace" font-size="32" fill="#b00020">密钥：{escaped_secret}</text>
<text x="50" y="430" font-family="PingFang SC, Helvetica, sans-serif" font-size="20" fill="#444444">请勿分享此截图；确认新密钥可登录后，请妥善保管或删除。</text>
</svg>"##
    );
    let svg = dir.join(format!("{base}.svg"));
    let mut svg_file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&svg)
        .map_err(|error| BrowserRunError::new(format!("无法写入 2FA 截图：{error}")))?;
    svg_file
        .write_all(svg_body.as_bytes())
        .map_err(|error| BrowserRunError::new(format!("无法写入 2FA 截图：{error}")))?;
    svg_file
        .sync_all()
        .map_err(|error| BrowserRunError::new(format!("无法落盘 2FA 截图：{error}")))?;

    let png = dir.join(format!("{base}.png"));
    let rendered = Command::new("/usr/bin/qlmanage")
        .args(["-t", "-s", "1600", "-o"])
        .arg(&dir)
        .arg(&svg)
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if rendered {
        let generated = dir.join(format!("{base}.svg.png"));
        if generated.exists() {
            let _ = fs::rename(&generated, &png);
            let _ = fs::set_permissions(&png, fs::Permissions::from_mode(0o600));
        }
    }
    if png.exists() {
        let _ = fs::remove_file(&svg);
    }
    Ok(txt)
}

async fn authenticator_checked(window: &WebviewWindow) -> Option<bool> {
    eval_json::<Option<bool>>(
        window,
        r#"(() => {
            const el = document.querySelector('#security-authenticator button[role="switch"]');
            if (!el) return null;
            return el.getAttribute('aria-checked') === 'true';
        })()"#,
    )
    .await
    .flatten()
}

/// 直接切换「身份验证器应用」开关。ChatGPT 的 MFA 行没有文字按钮，
/// 只有 `#security-authenticator button[role=switch]`；文字匹配永远找不到它。
async fn toggle_authenticator(window: &WebviewWindow) -> bool {
    eval_json::<bool>(
        window,
        r#"(() => {
            const row = document.querySelector('#security-authenticator');
            const el = row && row.querySelector('button[role="switch"]');
            if (!el) return false;
            el.click();
            return true;
        })()"#,
    )
    .await
    .unwrap_or(false)
}

pub(crate) async fn run_window(
    app: AppHandle,
    req: TwofaRotateRequest,
) -> Result<TwofaRotateOutcome, BrowserRunError> {
    let masked = mask_email(&req.email);
    let report_cb = Arc::clone(&req.callbacks.on_progress);
    let report_masked = masked.clone();
    let report = move |phase: &str, message: &str| {
        log_line!("[auto-login][{report_masked}][2fa] {message}");
        report_cb(phase, message);
    };

    report("prepare", "正在创建无痕窗口并打开 ChatGPT");
    let label = format!("{WINDOW_PREFIX}{}", Uuid::new_v4().simple());
    let offset = ((req.window_slot % 5) as f64) * 32.0;
    let initial_url = Url::parse("https://auth.openai.com/log-in")
        .map_err(|error| BrowserRunError::new(format!("ChatGPT 登录地址无效：{error}")))?;
    let mut builder =
        WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(initial_url.clone()))
            .title(format!("{TWOFA_WINDOW_TITLE} · {masked}"))
            .inner_size(1080.0, 820.0)
            .min_inner_size(760.0, 560.0)
            .position(140.0 + offset, 80.0 + offset)
            .incognito(true)
            .background_throttling(BackgroundThrottlingPolicy::Disabled)
            .user_agent(MACOS_WEBKIT_UA)
            .visible(true)
            .focused(false)
            .on_new_window(|_, _| NewWindowResponse::Deny);
    if let Some(proxy_url) = webview_proxy_url(&req.proxy, &initial_url) {
        builder = builder.proxy_url(proxy_url);
    }
    let window = builder
        .build()
        .map_err(|error| BrowserRunError::new(format!("无法创建无痕窗口：{error}")))?;
    let _cleanup = WindowCleanup {
        app: app.clone(),
        label: label.clone(),
    };

    // ---------- 第一步：登录 ChatGPT ----------
    report("login", "窗口已打开，正在等待 ChatGPT 登录页");
    let deadline = Instant::now() + TWOFA_LOGIN_TIMEOUT;
    let mut email_tries = 0u32;
    let mut password_tries = 0u32;
    let mut code_tries = 0u32;
    let mut mail_tries = 0u32;
    let mut last_code = String::new();
    let mut last_fingerprint = String::new();
    let mut fingerprint_since = Instant::now();
    let mut reported_initial = false;
    let mut reported_inputs = false;
    let mut logged_in = false;
    let mut last_session_probe = Instant::now() - Duration::from_secs(10);

    while Instant::now() < deadline {
        if *req.cancel_rx.borrow() {
            return Err(BrowserRunError::new("已取消").with_hint("cancelled"));
        }
        if app.get_webview_window(&label).is_none() {
            return Err(BrowserRunError::new("无痕窗口已被关闭").with_hint("window_closed"));
        }
        let Some(page) = observe(&window).await else {
            pause(700, &req.cancel_rx).await?;
            continue;
        };
        if !reported_initial {
            reported_initial = true;
            report("login", &format!("登录页初始诊断：{}", page_digest(&page)));
        }
        if page.cf {
            report("login", "遇到人机验证，请在窗口中手动完成后继续");
            pause(2500, &req.cancel_rx).await?;
            continue;
        }
        let url = page.url.to_ascii_lowercase();
        let on_chatgpt = url.contains("chatgpt.com") || url.contains("chat.openai.com");

        let lower_text = page.text.to_ascii_lowercase();
        let _login_landing = lower_text.contains("log in")
            || lower_text.contains("sign up")
            || page.text.contains("登录或注册")
            || page.text.contains("登录/注册");

        if on_chatgpt
            && !page.fields.email
            && !page.fields.current
            && !page.fields.code
        {
            let session = eval_json::<serde_json::Value>(&window, TWOFA_SESSION_SCRIPT).await;
            let session_email = session
                .as_ref()
                .and_then(|value| value.get("email"))
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            // ChatGPT 主界面（应用壳）出现即视为登录完成；会话接口偶发返回空，
            // 不能因此一直等到超时。仍优先用会话邮箱确认账号一致。
            let app_shell = page.text.contains("新聊天")
                || page.text.contains("今天有什么安排")
                || page.text.contains("新對話")
                || page.text.contains("臨時聊天")
                || lower_text.contains("new chat")
                || lower_text.contains("temporary chat")
                || lower_text.contains("what can i help");
            if !session_email.is_empty() && session_email.eq_ignore_ascii_case(&req.email) {
                logged_in = true;
                break;
            }
            if !session_email.is_empty() {
                report(
                    "login",
                    &format!("当前会话账号为 {}，与目标账号不一致，继续切换", mask_email(&session_email)),
                );
            } else if app_shell {
                report("login", "会话接口未返回邮箱，按 ChatGPT 主界面判定已登录");
                logged_in = true;
                break;
            } else if last_session_probe.elapsed() >= Duration::from_secs(4) {
                last_session_probe = Instant::now();
                let status = session
                    .as_ref()
                    .and_then(|value| value.get("status"))
                    .and_then(|value| value.as_i64())
                    .unwrap_or(0);
                report(
                    "login",
                    &format!(
                        "登录页已跳转 chatgpt.com，但会话接口未返回邮箱（status={status}，ready={}）",
                        page.ready_state
                    ),
                );
            }
        }


        // 未登录落地页（含“你的会话已结束”）需要先点进登录入口。
        if !page.fields.email && !page.fields.current && !page.fields.code {
            if click(
                &window,
                &[
                    "use another account",
                    "使用其他账户",
                    "其他账户",
                    "log in",
                    "登录",
                    "sign in",
                    "continue with email",
                ],
            )
            .await
            {
                report("login", "已点击登录入口，等待账号输入页");
                pause(1600, &req.cancel_rx).await?;
                continue;
            }
        }

        // OpenAI 可能先要求邮箱验证码；已存密码可用时直接切换“使用密码继续”。
        let email_verification = url.contains("email-verification")
            || page.text.contains("检查你的收件箱")
            || lower_text.contains("check your inbox");
        if email_verification
            && click(
                &window,
                &["使用密码继续", "continue with password"],
            )
            .await
        {
            report("login", "检测到邮箱验证码页，改用密码继续");
            pause(1800, &req.cancel_rx).await?;
            continue;
        }

        let password_page = page.fields.current
            || page.text.contains("输入密码")
            || lower_text.contains("enter your password");
        let email_page = !password_page
            && (page.fields.email
                || page.text.contains("电子邮件地址")
                || lower_text.contains("email address"));
        if email_page {
            // 连续填写同一邮箱无进展时，先降速再重载：狂点提交会触发风控。
            if email_tries >= 8 {
                return Err(BrowserRunError::new("邮箱步骤重复失败").with_hint("email_stuck"));
            }
            email_tries += 1;
            report("login", "填写账号邮箱并继续");
            if matches!(email_tries, 4 | 8) {
                report("login", "邮箱页无进展，重载页面后重试");
                reload_page(&window).await;
                pause(6000, &req.cancel_rx).await?;
                continue;
            }
            if !reported_inputs {
                reported_inputs = true;
                if let Some(inputs) = eval_json::<serde_json::Value>(&window, TWOFA_INPUTS_SCRIPT).await {
                    report("login", &format!("邮箱页输入框诊断：{inputs}"));
                }
            }
            if fill(
                &window,
                &[
                    "input[name=email]",
                    "input[type=email]",
                    "input[autocomplete=username]",
                    "input[placeholder*=\"电子邮件\"]",
                    "input[placeholder*=\"email\" i]",
                    "input[aria-label*=\"电子邮\"]",
                    "input[aria-label*=\"email\" i]",
                    "input[type=text]",
                ],
                &req.email,
            )
            .await
            {
                email_tries += 1;
                let advanced = advance(&window).await;
                report("login", &format!("邮箱已填写，提交结果：{advanced}"));
                pause(4000, &req.cancel_rx).await?;
                continue;
            }
        } else if password_page {
            if password_tries >= 8 {
                return Err(BrowserRunError::new("密码步骤重复失败").with_hint("password_stuck"));
            }
            report("login", "填写账号密码并继续");
            if matches!(password_tries, 3 | 7) {
                password_tries += 1;
                report("login", "密码页无进展，重载页面后重试");
                reload_page(&window).await;
                pause(3500, &req.cancel_rx).await?;
                continue;
            }
            if fill(
                &window,
                &[
                    "input[name=password]",
                    "input[type=password]",
                    "input[name=current-password]",
                    "input[placeholder*=\"密码\"]",
                    "input[placeholder*=\"password\" i]",
                    "input[aria-label*=\"密码\"]",
                    "input[aria-label*=\"password\" i]",
                ],
                &req.password,
            )
            .await
            {
                password_tries += 1;
                let advanced = advance(&window).await;
                report("login", &format!("密码已填写，提交结果：{advanced}"));
                // 密码提交后等足 4 秒：过早轮询会在跳转中途又填一遍密码，
                // 把正在进行的提交打断，页面于是永远停在密码页。
                pause(4000, &req.cancel_rx).await?;
                continue;
            }
        } else if page.fields.code {
            // 先判断是否邮箱验证码页（密码后强制验证）：此时必须填邮箱验证码，
            // 绝不能填 TOTP，否则必然被拒并触发“尝试次数过多”限流。
            let email_verify_page = url.contains("email-verification")
                || page.text.contains("检查你的收件箱")
                || lower_text.contains("check your inbox")
                || page.text.contains("验证您的邮箱")
                || lower_text.contains("check your email");
            if email_verify_page {
                if mail_tries >= 6 {
                    return Err(BrowserRunError::new("邮箱验证码多次未通过").with_hint("email_code"));
                }
                mail_tries += 1;
                report("email-code", "需要邮箱验证码，正在读取接码网址");
                let mut pickup_url = req.pickup_url.clone();
                let mut cancel_rx = req.cancel_rx.clone();
                let code = prompt_email_code(
                    &req.email,
                    &req.http_client,
                    &req.callbacks,
                    &mut pickup_url,
                    "更换 2FA 需要邮箱验证码",
                    &mut cancel_rx,
                )
                .await
                .map_err(BrowserRunError::from)?;
                last_code = code.clone();
                if fill(
                    &window,
                    &[
                        "input[name=code]",
                        "input[autocomplete=one-time-code]",
                        "input[inputmode=numeric]",
                        "input[type=tel]",
                    ],
                    &code,
                )
                .await
                {
                    report("email-code", "已填写邮箱验证码，提交");
                    click(&window, &["continue", "继续", "verify", "验证"]).await;
                    pause(1800, &req.cancel_rx).await?;
                    continue;
                }
            }
            let code = totp_code(&req.current_totp, Utc::now().timestamp_millis() as u64, 6, 30)
                .map_err(BrowserRunError::from)?;
            if code == last_code {
                pause(1200, &req.cancel_rx).await?;
                continue;
            }
            if code_tries >= 10 {
                return Err(BrowserRunError::new("2FA 验证码多次未通过").with_hint("two_factor"));
            }
            report("login", "填写当前 2FA 验证码");
            if fill(
                &window,
                &[
                    "input[name=code]",
                    "input[autocomplete=one-time-code]",
                    "input[inputmode=numeric]",
                    "input[type=tel]",
                ],
                &code,
            )
            .await
            {
                code_tries += 1;
                last_code = code;
                click(
                    &window,
                    &["continue", "继续", "verify", "验证", "next", "下一步"],
                )
                .await;
                pause(1500, &req.cancel_rx).await?;
                continue;
            }
        }

        let mail_hint = page.text.to_ascii_lowercase().contains("check your email")
            || page.text.contains("验证您的邮箱")
            || page.text.contains("查收邮件");
        if mail_hint && mail_tries < 4 {
            mail_tries += 1;
            report("email-code", "需要邮箱验证码，正在读取接码网址");
            let mut pickup_url = req.pickup_url.clone();
            let mut cancel_rx = req.cancel_rx.clone();
            let code = prompt_email_code(
                &req.email,
                &req.http_client,
                &req.callbacks,
                &mut pickup_url,
                "更换 2FA 需要邮箱验证码",
                &mut cancel_rx,
            )
            .await
            .map_err(BrowserRunError::from)?;
            fill(
                &window,
                &["input[name=code]", "input[autocomplete=one-time-code]"],
                &code,
            )
            .await;
            click(&window, &["continue", "继续", "verify", "验证"]).await;
            pause(1500, &req.cancel_rx).await?;
            continue;
        }

        let fingerprint = page.fingerprint();
        if fingerprint != last_fingerprint {
            last_fingerprint = fingerprint;
            fingerprint_since = Instant::now();
        } else if fingerprint_since.elapsed() > Duration::from_secs(75) {
            return Err(BrowserRunError::new(format!(
                "登录页面长时间无进展（诊断：{}）",
                page_digest(&page)
            ))
            .with_hint("stalled")
            .with_diagnostic(Some(page.diagnostic_summary())));
        }
        // OpenAI 的 login_with 过渡页偶尔会停在空白页，重新打开首页继续。
        if url.contains("/auth/login_with") && fingerprint_since.elapsed() > Duration::from_secs(12) {
            report("login", "登录跳转页停滞，重新打开 ChatGPT 首页");
            if let Ok(home) = Url::parse("https://chatgpt.com/") {
                let _ = window.navigate(home);
            }
            fingerprint_since = Instant::now();
            pause(1600, &req.cancel_rx).await?;
            continue;
        }
        pause(800, &req.cancel_rx).await?;
    }

    if !logged_in {
        return Err(
            BrowserRunError::new("登录 ChatGPT 超时，未进入主界面").with_hint("login_timeout")
        );
    }
    report("settings", "已登录 ChatGPT，正在打开安全设置");

    // ---------- 第二步：定位 2FA 卡片 ----------
    // 登录后立即 hash 导航会触发站点降级（mweb_fallback，无桌面设置面板）；
    // 因此先确认落在标准首页，再打开设置；若发现降级变体则整页重载。
    for _attempt in 0..4 {
        let Some(page) = observe(&window).await else {
            pause(1500, &req.cancel_rx).await?;
            continue;
        };
        let base = page.url.split(['#', '?']).next().unwrap_or("").to_string();
        let degraded = page.url.contains("mweb_fallback");
        if degraded || !base.starts_with("https://chatgpt.com") {
            report(
                "settings",
                &format!("页面为降级变体（{}），整页重载后重试", page.url),
            );
            if let Ok(home) = Url::parse("https://chatgpt.com/") {
                let _ = window.navigate(home);
            }
            pause(3500, &req.cancel_rx).await?;
            continue;
        }
        break;
    }
    if let Ok(settings_url) = Url::parse("https://chatgpt.com/settings/security") {
        let _ = window.navigate(settings_url);
    }
    pause(2500, &req.cancel_rx).await?;
    if let Some(page) = observe(&window).await {
        report("settings", &format!("设置页诊断：{}", page_digest(&page)));
    }

    let mut controls = None;
    let mut controls_found = false;
    for attempt in 0..30 {
        pause(1000, &req.cancel_rx).await?;
        controls = eval_json::<serde_json::Value>(&window, TWOFA_CONTROLS_SCRIPT).await;
        controls_found = controls
            .as_ref()
            .and_then(|value| value.get("found"))
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        if controls_found {
            report("settings", "已识别到 2FA 设置卡片");
            break;
        }
        // 设置面板打开过程中也可能被降级到移动版：整页重载再重试。
        if matches!(attempt, 2 | 6 | 10) {
            if let Some(page) = observe(&window).await {
                if page.url.contains("mweb_fallback") {
                    report("settings", "设置页被降级为移动版，整页重载");
                    if let Ok(home) = Url::parse("https://chatgpt.com/") {
                        let _ = window.navigate(home);
                    }
                    pause(3500, &req.cancel_rx).await?;
                    if let Ok(settings_url) = Url::parse("https://chatgpt.com/settings/security") {
                        let _ = window.navigate(settings_url);
                    }
                    pause(2500, &req.cancel_rx).await?;
                    continue;
                }
            }
        }
        // 设置页默认可能停在「安全与健康」，MFA 在「账户安全与登录」。
        if matches!(attempt, 1 | 5 | 9 | 13 | 17 | 21) {
            let clicked = click(
                &window,
                &[
                    "账户安全与登录",
                    "account security",
                    "security and login",
                    "登录与安全",
                    "安全与登录",
                ],
            )
            .await;
            if clicked {
                report("settings", "已点击「账户安全与登录」入口");
                pause(1400, &req.cancel_rx).await?;
            }
        }
        // 直接改 hash 不一定会打开设置面板，兜底走「头像菜单 → 设置 → 安全」。
        if matches!(attempt, 4 | 12 | 20) {
            report("settings", "设置页未出现，尝试从头像菜单进入");
            let _ = eval_json::<String>(&window, TWOFA_PROFILE_SCRIPT).await;
            pause(900, &req.cancel_rx).await?;
            let _ = click(&window, &["设置", "settings"]).await;
            pause(1400, &req.cancel_rx).await?;
            let _ = click(
                &window,
                &[
                    "账户安全与登录",
                    "account security",
                    "security and login",
                    "登录与安全",
                    "安全与登录",
                ],
            )
            .await;
            pause(1200, &req.cancel_rx).await?;
        }
        if attempt == 8 || attempt == 16 {
            let _ = eval_json::<String>(
                &window,
                "(() => { try { for (const el of document.querySelectorAll('*')) { if (el.scrollHeight > el.clientHeight + 40) el.scrollTop = el.scrollHeight; } window.scrollTo(0, document.body.scrollHeight); return 'ok'; } catch (e) { return ''; } })()",
            )
            .await;
        }
    }
    let Some(controls) = controls.filter(|_| controls_found) else {
        let digest = observe(&window)
            .await
            .map(|page| page_digest(&page))
            .unwrap_or_else(|| "页面不可读取".to_string());
        return Err(BrowserRunError::new(format!(
            "未找到“两步验证”设置卡片，请确认账号已登录且页面为中文/英文（诊断：{digest}）"
        ))
        .with_hint("settings_not_found"));
    };
    if let Some(html) = eval_json::<String>(&window, TWOFA_MFA_HTML_SCRIPT).await {
        report("settings", &format!("MFA 卡片 HTML：{html}"));
    }
    let enabled = controls
        .get("enabled")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let labels: Vec<String> = controls
        .get("buttons")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("label").and_then(|label| label.as_str()))
                .filter(|label| !label.trim().is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let matched = controls
        .get("matched")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    report(
        "settings",
        &format!(
            "已找到 2FA 设置（当前{}，匹配“{}”）；可点击项：{}",
            if enabled { "已启用" } else { "未启用" },
            matched,
            if labels.is_empty() {
                "无".to_string()
            } else {
                labels.join(" / ")
            }
        ),
    );

    let has_label = |needles: &[&str]| {
        labels.iter().any(|label| {
            let lower = label.to_ascii_lowercase();
            needles.iter().any(|needle| lower.contains(needle))
        })
    };
    let is_change = has_label(&[
        "change", "replace", "reset", "更换", "替换", "重置", "重新设置",
    ]);
    let is_disable = has_label(&["disable", "turn off", "关闭", "停用", "禁用"]);

    // ---------- 第三步：停用旧 2FA ----------
    let mut need_enable = true;
    if is_change {
        report("disable", "检测到“更换/重置”入口，直接更换");
        if !click(
            &window,
            &["change", "replace", "reset", "更换", "替换", "重置"],
        )
        .await
        {
            return Err(BrowserRunError::new("点击“更换 2FA”失败").with_hint("click_change"));
        }
        need_enable = false;
        pause(1500, &req.cancel_rx).await?;
    } else if enabled || is_disable {
        report("disable", "正在关闭旧的 2FA");
        let old_backup = backup_secret(&req.email, &req.current_totp, "old")?;
        report(
            "disable",
            &format!("旧密钥已生成本地恢复备份：{}", old_backup.display()),
        );
        if !toggle_authenticator(&window).await {
            return Err(BrowserRunError::new("未找到身份验证器开关").with_hint("click_disable"));
        }
        report("disable", "已点击身份验证器开关，等待关闭确认");
        match authenticator_checked(&window).await {
            Some(true) => report("disable", "开关仍为开启，等待页面确认"),
            Some(false) => report("disable", "开关已变为关闭"),
            None => report("disable", "未读取到开关状态，继续等待页面"),
        }
        pause(1500, &req.cancel_rx).await?;
        let disable_deadline = Instant::now() + TWOFA_SETTINGS_TIMEOUT;
        let mut confirmed = false;
        let mut used_code = String::new();
        let mut last_dialog_log = Instant::now() - Duration::from_secs(10);
        let mut seen_dialog_text = String::new();
        while Instant::now() < disable_deadline {
            if *req.cancel_rx.borrow() {
                return Err(BrowserRunError::new("已取消").with_hint("cancelled"));
            }
            let Some(page) = observe(&window).await else {
                pause(600, &req.cancel_rx).await?;
                continue;
            };
            if matches!(authenticator_checked(&window).await, Some(false)) {
                confirmed = true;
                report("disable", "身份验证器开关已关闭");
                break;
            }
            if disabled_text(&page.text) {
                confirmed = true;
                break;
            }
            let current_dialogs = dialogs(&window).await;
            let dialog_text = current_dialogs
                .iter()
                .map(|dialog| dialog.text.as_str())
                .collect::<Vec<_>>()
                .join(" / ");
            if current_dialogs.is_empty() {
                if last_dialog_log.elapsed() >= Duration::from_secs(4) {
                    last_dialog_log = Instant::now();
                    log_dialog_digest(&window, &masked, "关闭 2FA", false).await;
                }
            } else if dialog_text != seen_dialog_text {
                seen_dialog_text = dialog_text;
                last_dialog_log = Instant::now();
                log_dialog_digest(&window, &masked, "关闭 2FA", true).await;
            }
            if page.fields.current {
                if fill(
                    &window,
                    &["input[type=password]", "input[name=password]"],
                    &req.password,
                )
                .await
                {
                    report("disable", "已填写密码，继续确认");
                    click(
                        &window,
                        &["continue", "继续", "confirm", "确认", "disable", "关闭"],
                    )
                    .await;
                    pause(1200, &req.cancel_rx).await?;
                    continue;
                }
            } else if page.fields.code {
                let code = totp_code(&req.current_totp, Utc::now().timestamp_millis() as u64, 6, 30)
                    .map_err(BrowserRunError::from)?;
                if code != used_code {
                    used_code = code.clone();
                    report("disable", "已填写当前 2FA 验证码，继续确认");
                    fill(
                        &window,
                        &[
                            "input[name=code]",
                            "input[autocomplete=one-time-code]",
                            "input[inputmode=numeric]",
                        ],
                        &code,
                    )
                    .await;
                    click(
                        &window,
                        &[
                            "continue", "继续", "verify", "验证", "confirm", "确认", "disable", "关闭",
                        ],
                    )
                    .await;
                    pause(1300, &req.cancel_rx).await?;
                    continue;
                }
            } else {
                let clicked = click(
                    &window,
                    &[
                        "移除",
                        "remove",
                        "确认移除",
                        "confirm",
                        "关闭两步验证",
                        "turn off",
                        "disable",
                        "关闭",
                        "continue",
                        "继续",
                    ],
                )
                .await;
                if clicked {
                    report("disable", "已点击关闭确认按钮");
                    pause(1200, &req.cancel_rx).await?;
                    continue;
                }
            }
            pause(700, &req.cancel_rx).await?;
        }
        if !confirmed {
            if authenticator_checked(&window).await != Some(false) {
                log_dialog_digest(&window, &masked, "关闭 2FA 失败", true).await;
                let observed = observe(&window).await;
                let diagnostic = observed
                    .as_ref()
                    .map(ObservedPage::diagnostic_summary)
                    .unwrap_or_default();
                let screenshot = super::diagnostics::capture_failure_screenshot(
                    &app,
                    &window,
                    &req.email,
                    "disable_failed",
                )
                .await;
                return Err(BrowserRunError::new(
                    "关闭旧 2FA 未确认成功，可能密码或当前验证码不正确",
                )
                .with_hint("disable_failed")
                .with_screenshot(screenshot)
                .with_diagnostic(if diagnostic.is_empty() {
                    None
                } else {
                    Some(diagnostic)
                }));
            }
        }
        report("disable", "旧 2FA 已关闭");
        need_enable = true;
        pause(1000, &req.cancel_rx).await?;
    }

    // ---------- 第四步：启用新 2FA 并读取新密钥 ----------
    if need_enable {
        report("enable", "正在开启新的 2FA");
        if !toggle_authenticator(&window).await {
            return Err(BrowserRunError::new("未找到身份验证器开关").with_hint("click_enable"));
        }
        report("enable", "已点击身份验证器开关，等待新密钥");
        pause(1800, &req.cancel_rx).await?;
    } else {
        report("enable", "正在读取新的 2FA 密钥");
    }

    let setup_deadline = Instant::now() + TWOFA_SETTINGS_TIMEOUT;
    let mut new_key = String::new();
    let mut submitted_new_code = false;
    let mut used_new_code = String::new();
    let mut enabled_ok = false;
    let mut backup_code_count = 0usize;
    let mut backup_downloaded = false;
    let mut enable_fingerprint = String::new();
    let mut enable_fingerprint_since = Instant::now();
    while Instant::now() < setup_deadline {
        if *req.cancel_rx.borrow() {
            return Err(BrowserRunError::new("已取消").with_hint("cancelled"));
        }
        let Some(page) = observe(&window).await else {
            pause(600, &req.cancel_rx).await?;
            continue;
        };
        // 诊断：开启阶段若页面长时间无变化，输出摘要帮助定位卡点。
        let enable_fp = page_digest(&page);
        if enable_fp != enable_fingerprint {
            enable_fingerprint = enable_fp;
            enable_fingerprint_since = Instant::now();
            report(
                "enable",
                &format!("开启阶段页面变化：{}", page_digest_short(&page)),
            );
        } else if enable_fingerprint_since.elapsed() > Duration::from_secs(20) {
            report(
                "enable",
                &format!("开启阶段页面已停留 {}s：{}", enable_fingerprint_since.elapsed().as_secs(), page_digest(&page)),
            );
            enable_fingerprint_since = Instant::now();
            log_dialog_digest(&window, &masked, "开启 2FA", true).await;
        }
        if success_text(&page.text) && !page.fields.code {
            enabled_ok = true;
            break;
        }
        // 启用成功后 OpenAI 会引导设置短信备份 MFA，点「Not now」跳过。
        if enable_fingerprint.contains("Authenticator app added") {
            let skipped = click(
                &window,
                &["Not now", "以后再说", "稍后", "not now"],
            )
            .await;
            if skipped {
                report("enable", "已跳过短信备份引导");
            }
            pause(1500, &req.cancel_rx).await?;
            continue;
        }
        if new_key.is_empty() {
            let keys = eval_json::<Vec<String>>(&window, TWOFA_KEY_SCRIPT)
                .await
                .unwrap_or_default();
            if let Some(candidate) = keys
                .into_iter()
                .filter(|key| key.len() >= 16)
                .max_by_key(|key| key.len())
            {
                new_key = candidate;
                let backup = backup_secret(&req.email, &new_key, "new")?;
                report(
                    "enable",
                    &format!(
                        "已读取到新 2FA 密钥（{} 位），已生成本地恢复备份：{}",
                        new_key.len(),
                        backup.display()
                    ),
                );
            }
        }
        if page.fields.current {
            if fill(
                &window,
                &["input[type=password]", "input[name=password]"],
                &req.password,
            )
            .await
            {
                report("enable", "已填写密码，继续");
                click(
                    &window,
                    &["continue", "继续", "confirm", "确认", "next", "下一步"],
                )
                .await;
                pause(1200, &req.cancel_rx).await?;
                continue;
            }
        }
        if page.fields.code {
            if new_key.is_empty() {
                let code = totp_code(&req.current_totp, Utc::now().timestamp_millis() as u64, 6, 30)
                    .map_err(BrowserRunError::from)?;
                if code != used_new_code {
                    used_new_code = code.clone();
                    report("enable", "先填写当前 2FA 验证码");
                    fill(
                        &window,
                        &[
                            "input[name=code]",
                            "input[autocomplete=one-time-code]",
                            "input[inputmode=numeric]",
                        ],
                        &code,
                    )
                    .await;
                    click(
                        &window,
                        &["continue", "继续", "verify", "验证", "next", "下一步"],
                    )
                    .await;
                    pause(1300, &req.cancel_rx).await?;
                    continue;
                }
            } else if !submitted_new_code {
                let code = totp_code(&new_key, Utc::now().timestamp_millis() as u64, 6, 30)
                    .map_err(BrowserRunError::from)?;
                report("enable", "已生成新密钥验证码，提交验证");
                fill(
                    &window,
                    &[
                        "input[name=code]",
                        "input[autocomplete=one-time-code]",
                        "input[inputmode=numeric]",
                    ],
                    &code,
                )
                .await;
                click(
                    &window,
                    &[
                        "continue", "继续", "verify", "验证", "next", "下一步", "done", "完成",
                    ],
                )
                .await;
                submitted_new_code = true;
                pause(1600, &req.cancel_rx).await?;
                continue;
            }
        }
        if new_key.is_empty() {
            let _ = click(
                &window,
                &[
                    "can't scan",
                    "cannot scan",
                    "enter key",
                    "manual",
                    "无法扫描",
                    "手动",
                    "显示密钥",
                ],
            )
            .await;
        }
        let codes = eval_json::<Vec<String>>(&window, TWOFA_BACKUP_CODE_SCRIPT)
            .await
            .unwrap_or_default();
        if codes.len() >= 4 {
            backup_code_count = codes.len();
            report(
                "enable",
                &format!("页面已生成 {} 个备用代码", backup_code_count),
            );
            if !backup_downloaded {
                backup_downloaded = click(&window, &["download", "下载"]).await;
            }
            enabled_ok = true;
            break;
        }
        pause(700, &req.cancel_rx).await?;
    }

    if new_key.is_empty() {
        let page = observe(&window).await;
        let diagnostic = page
            .as_ref()
            .map(ObservedPage::diagnostic_summary)
            .unwrap_or_default();
        return Err(BrowserRunError::new("未能在页面读取到新的 2FA 密钥")
            .with_hint("key_not_found")
            .with_diagnostic(Some(diagnostic)));
    }
    if new_key == req.current_totp {
        return Err(BrowserRunError::new("读取到的新密钥与旧密钥相同，已中止回存")
            .with_hint("key_unchanged"));
    }
    if !enabled_ok {
        let page = observe(&window).await;
        if page
            .as_ref()
            .map(|page| page.fields.code || page.text.to_ascii_lowercase().contains("error"))
            .unwrap_or(true)
        {
            return Err(
                BrowserRunError::new("新密钥验证未完成，请查看窗口截图").with_hint("verify_failed")
            );
        }
    }
    report("done", "ChatGPT 端 2FA 已更换为新密钥");
    Ok(TwofaRotateOutcome {
        new_totp: new_key,
        backup_code_count,
        backup_downloaded,
    })
}
