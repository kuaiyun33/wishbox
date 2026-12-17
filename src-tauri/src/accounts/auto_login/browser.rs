//! 原生 macOS 无痕 WebviewWindow 自动登录驱动。
//!
//! 每个登录任务创建独立的内存无痕窗口（`WKWebsiteDataStore::nonPersistentDataStore`），
//! 通过 DOM 事件填写邮箱、密码、TOTP 2FA 与邮箱验证码；遇到人机验证时仅置前提示由用户手动完成，
//! 绝不绕过或程序化点击人机验证控件。
//!
//! 多层兜底机制：
//! 1. 结构化 DOM + URL 诊断提取（`error_code` / `request_id` / `role="alert"` / 标题 / 按钮）；
//! 2. 分层错误判定（永久封禁/凭据错/地区受限立即终止，瞬时错误有限重试，耗尽即终止）；
//! 3. 步骤防死循环上限（邮箱/密码/2FA/邮箱验证码/授权确认均设独立重试上限，2FA 跨周期防同码死循环）；
//! 4. 通用停滞与白屏看门狗（未知错误页、静默卡死、跳转白屏、`eval` 持续失败均快速收敛）；
//! 5. 失败前自动多通道截图落盘（WKWebView 原生快照 -> NSView 缓存快照 -> 结构化诊断日志）。

use super::broker::OAuthBroker;
use super::core::{cancellable_sleep, fetch_email_code, mask_email, totp_code, totp_remaining_ms};
use super::diagnostics::capture_failure_screenshot;
use crate::accounts::ProxySettings;
use crate::applog::log_line;
use chrono::Utc;
use rand::Rng;
use regex::Regex;
use serde::Deserialize;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::utils::config::BackgroundThrottlingPolicy;
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::{Notify, oneshot, watch};
use url::Url;
use uuid::Uuid;

pub(super) const MACOS_WEBKIT_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.4 Safari/605.1.15";
const STEP_TIMEOUT: Duration = Duration::from_secs(6 * 60);
const CF_MANUAL_TIMEOUT: Duration = Duration::from_secs(4 * 60);
const EVAL_TIMEOUT: Duration = Duration::from_secs(6);
const INITIAL_LOAD_RETRY_TIMEOUT: Duration = Duration::from_secs(10);
const BLANK_OR_LOADING_STALL_TIMEOUT: Duration = Duration::from_secs(20);
const UNKNOWN_ERROR_STALL_TIMEOUT: Duration = Duration::from_secs(5);
const UNKNOWN_STATIC_WARN_AFTER: Duration = Duration::from_secs(8);
const UNKNOWN_STATIC_STALL_TIMEOUT: Duration = Duration::from_secs(25);
const UNKNOWN_INPUT_WARN_AFTER: Duration = Duration::from_secs(6);
const UNKNOWN_INPUT_STALL_TIMEOUT: Duration = Duration::from_secs(75);
const KNOWN_FORM_STALL_TIMEOUT: Duration = Duration::from_secs(40);
const MAX_LOAD_RETRIES: u32 = 3;
const MAX_EMAIL_TRIES: u32 = 3;
const MAX_PASSWORD_TRIES: u32 = 3;
const MAX_TOTP_TRIES: u32 = 3;
const MAX_MAIL_TRIES: u32 = 3;
const MAX_CONSENT_TRIES: u32 = 3;
const ACTION_DEBOUNCE_MS: i64 = 5_000;
const FILL_TO_CLICK_DELAY: Duration = Duration::from_millis(220);
pub(super) const WINDOW_PREFIX: &str = "codex-auto-login-";

/// 浏览器自动登录失败的结构化错误（携带可选错误分类提示、失败现场截图与诊断摘要）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrowserRunError {
    pub(crate) message: String,
    pub(crate) error_code_hint: Option<String>,
    pub(crate) screenshot_path: Option<String>,
    pub(crate) diagnostic_summary: Option<String>,
}

impl BrowserRunError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            error_code_hint: None,
            screenshot_path: None,
            diagnostic_summary: None,
        }
    }

    pub(crate) fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.error_code_hint = Some(hint.into());
        self
    }

    pub(crate) fn with_screenshot(mut self, path: Option<String>) -> Self {
        self.screenshot_path = path;
        self
    }

    pub(crate) fn with_diagnostic(mut self, summary: Option<String>) -> Self {
        self.diagnostic_summary = summary;
        self
    }
}

impl From<String> for BrowserRunError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for BrowserRunError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl fmt::Display for BrowserRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// 邮箱验证码人工补录请求参数
#[derive(Debug, Clone)]
pub(crate) struct EmailCodePrompt {
    pub(crate) email: String,
    pub(crate) has_pickup_url: bool,
    pub(crate) reason: String,
}

/// 邮箱验证码人工补录答复
#[derive(Debug, Clone)]
pub(crate) struct EmailCodeAnswer {
    pub(crate) code: String,
    pub(crate) url: String,
}

/// 登录流程的进度上报与交互回调
pub(crate) struct BrowserRunCallbacks {
    pub(crate) on_progress: Arc<dyn Fn(&str, &str) + Send + Sync>,
    pub(crate) request_email_code: Arc<
        dyn Fn(EmailCodePrompt) -> Pin<Box<dyn Future<Output = Result<EmailCodeAnswer, String>> + Send>>
            + Send
            + Sync,
    >,
    pub(crate) on_pickup_url_update: Arc<dyn Fn(String) + Send + Sync>,
}

/// 单次无痕浏览器自动登录的入参
pub(crate) struct BrowserRunRequest {
    pub(crate) auth_url: String,
    pub(crate) email: String,
    pub(crate) password: String,
    pub(crate) totp_secret: String,
    pub(crate) pickup_url: String,
    pub(crate) proxy: ProxySettings,
    pub(crate) http_client: reqwest::Client,
    pub(crate) broker: Arc<OAuthBroker>,
    pub(crate) window_slot: usize,
    pub(crate) callbacks: BrowserRunCallbacks,
    pub(crate) cancel_rx: watch::Receiver<bool>,
}

/// 抽象浏览器驱动（生产由 Tauri 无痕 Webview 实现，测试可注入轻量模拟实现）
pub(crate) trait LoginBrowserDriver: Send + Sync {
    fn run(
        &self,
        request: BrowserRunRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, BrowserRunError>> + Send>>;
}

/// 基于 Tauri 2 无痕 WebviewWindow 的真实桌面浏览器驱动
pub(crate) struct TauriLoginBrowser {
    app: AppHandle,
}

impl TauriLoginBrowser {
    pub(crate) fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl LoginBrowserDriver for TauriLoginBrowser {
    fn run(
        &self,
        request: BrowserRunRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, BrowserRunError>> + Send>> {
        let app = self.app.clone();
        Box::pin(async move { run_tauri_login_window(app, request).await })
    }
}

#[derive(Debug, Deserialize, Default, Clone)]
pub(crate) struct ObservedFields {
    #[serde(default)]
    pub(crate) email: bool,
    #[serde(default)]
    pub(crate) current: bool,
    #[serde(default)]
    pub(crate) next: bool,
    #[serde(default)]
    pub(crate) code: bool,
}

#[derive(Debug, Deserialize, Default, Clone)]
pub(crate) struct ObservedDiagnostics {
    #[serde(default)]
    pub(crate) error_code: String,
    #[serde(default)]
    pub(crate) request_id: String,
    #[serde(default)]
    pub(crate) url_error: String,
    #[serde(default)]
    pub(crate) url_error_description: String,
}

#[derive(Debug, Deserialize, Default, Clone)]
pub(crate) struct ObservedPage {
    #[serde(default)]
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) ready_state: String,
    #[serde(default)]
    pub(crate) react_ready: bool,
    #[serde(default)]
    pub(crate) submitting: bool,
    #[serde(default)]
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) text: String,
    #[serde(default)]
    pub(crate) headings: Vec<String>,
    #[serde(default)]
    pub(crate) alerts: Vec<String>,
    #[serde(default)]
    pub(crate) buttons: Vec<String>,
    #[serde(default)]
    pub(crate) cf: bool,
    #[serde(default)]
    pub(crate) has_retry_btn: bool,
    #[serde(default)]
    pub(crate) has_copy_diag_btn: bool,
    #[serde(default)]
    pub(crate) other_inputs: usize,
    #[serde(default)]
    pub(crate) is_blank: bool,
    #[serde(default)]
    pub(crate) diagnostics: ObservedDiagnostics,
    #[serde(default)]
    pub(crate) fields: ObservedFields,
}

impl ObservedPage {
    pub(crate) fn any_known_field(&self) -> bool {
        self.fields.email || self.fields.current || self.fields.next || self.fields.code
    }

    pub(crate) fn primary_heading(&self) -> String {
        self.headings
            .first()
            .map(|h| h.trim())
            .filter(|h| !h.is_empty())
            .or_else(|| {
                let t = self.title.trim();
                (!t.is_empty()).then_some(t)
            })
            .unwrap_or("未知页面")
            .to_string()
    }

    /// 稳定的页面状态指纹，用于检测页面是否卡在原地无推进
    pub(crate) fn fingerprint(&self) -> String {
        let url_part = sanitize_url_str(&self.url);
        let heading_part = self.headings.first().map(String::as_str).unwrap_or("");
        let alert_part = self.alerts.first().map(String::as_str).unwrap_or("");
        let btn_part = self
            .buttons
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join(",");
        let text_head: String = self.text.chars().take(180).collect();
        format!(
            "{url_part}|rs={}|f={}{}{}{}|oi={}|cf={}|ec={}|ue={}|h={heading_part}|a={alert_part}|b={btn_part}|t={text_head}",
            self.ready_state,
            u8::from(self.fields.email),
            u8::from(self.fields.current),
            u8::from(self.fields.next),
            u8::from(self.fields.code),
            self.other_inputs,
            u8::from(self.cf),
            self.diagnostics.error_code,
            self.diagnostics.url_error,
        )
    }

    /// 构造脱敏的结构化诊断摘要（写入日志、任务卡片与排查抽屉，绝不含敏感凭据）
    pub(crate) fn diagnostic_summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let effective_code = if !self.diagnostics.error_code.trim().is_empty() {
            self.diagnostics.error_code.trim()
        } else {
            self.diagnostics.url_error.trim()
        };
        if !effective_code.is_empty() {
            parts.push(format!("error_code={effective_code}"));
        }
        if !self.diagnostics.request_id.trim().is_empty() {
            parts.push(format!("request_id={}", self.diagnostics.request_id.trim()));
        }
        let heading = self.primary_heading();
        if heading != "未知页面" {
            parts.push(format!("title={heading}"));
        }
        let clean_url = sanitize_url_str(&self.url);
        if !clean_url.is_empty() {
            parts.push(format!("url={clean_url}"));
        }
        if let Some(alert) = self.alerts.first() {
            let trimmed: String = alert.chars().take(120).collect();
            if !trimmed.is_empty() {
                parts.push(format!("alert={trimmed}"));
            }
        }
        parts.join(" · ")
    }
}

/// 分层错误判定动作
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PageErrorAction {
    /// 明确不可恢复错误（封禁/密码错/地区限制等）：立即截图终止，绝不盲目点重试
    FailImmediately,
    /// 可有限重试错误（超时/瞬时服务端故障/带重试按钮的通用错误页）
    RetryThenFail {
        max_retries: u32,
        reload_initial_url: bool,
        is_rate_limit: bool,
    },
}

/// 页面结构化错误识别结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PageErrorDetection {
    pub(crate) error_code: &'static str,
    pub(crate) message: String,
    pub(crate) diagnostic_summary: String,
    pub(crate) action: PageErrorAction,
}

pub(super) const OBSERVE_SCRIPT: &str = r#"(() => {
  try {
    const visible = el => {
      if (!el) return false;
      try {
        const r = el.getBoundingClientRect();
        const s = getComputedStyle(el);
        return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none' && Number(s.opacity) > 0.15;
      } catch {
        return false;
      }
    };
    const norm = value => (value || '').replace(/\s+/g, ' ').trim();
    const findField = selectors => {
      for (const sel of selectors) {
        const nodes = [...document.querySelectorAll(sel)];
        const hit = nodes.find(el => visible(el) && !el.disabled && !el.readOnly);
        if (hit) return hit;
      }
      return null;
    };
    const bodyText = norm((document.body && document.body.innerText) || '').slice(0, 3500);
    const allActionEls = [...document.querySelectorAll('button, [role="button"], a, input[type="submit"]')].filter(visible);
    const labelOf = el => norm(el.innerText || el.value || el.getAttribute('aria-label'));
    const buttons = allActionEls
      .map(labelOf)
      .filter(Boolean)
      .slice(0, 40);

    const headings = [];
    const seenHeadings = new Set();
    for (const h of document.querySelectorAll('h1, h2')) {
      if (!visible(h)) continue;
      const t = norm(h.innerText).slice(0, 140);
      if (t && !seenHeadings.has(t)) {
        seenHeadings.add(t);
        headings.push(t);
        if (headings.length >= 4) break;
      }
    }

    const alerts = [];
    const seenAlerts = new Set();
    const pushAlert = raw => {
      const t = norm(raw).slice(0, 240);
      if (t && t.length >= 2 && !seenAlerts.has(t)) {
        seenAlerts.add(t);
        alerts.push(t);
      }
    };
    const alertSelectors = '[role="alert"], [aria-live="assertive"], [data-testid*="error" i], [data-error="true"], .error-message, .alert-danger';
    for (const node of document.querySelectorAll(alertSelectors)) {
      if (!visible(node)) continue;
      const t = norm(node.innerText);
      if (t && t.length <= 360) pushAlert(t);
      if (alerts.length >= 5) break;
    }
    if (alerts.length < 5) {
      for (const invalidEl of document.querySelectorAll('[aria-invalid="true"]')) {
        const describedBy = (invalidEl.getAttribute('aria-describedby') || '').trim().split(/\s+/).filter(Boolean);
        for (const id of describedBy) {
          const target = document.getElementById(id);
          if (target && visible(target)) {
            const t = norm(target.innerText);
            if (t && t.length <= 260) pushAlert(t);
          }
        }
        if (alerts.length >= 5) break;
      }
    }

    const errorCodeMatch = bodyText.match(/\berror[_\s-]?code\s*[:=]\s*([a-z0-9_.-]{2,80})/i);
    const requestIdMatch = bodyText.match(/\brequest[_\s-]?id\s*[:=]\s*([a-z0-9_.-]{6,80})/i);
    let urlError = '';
    let urlErrorDesc = '';
    try {
      const searchParams = new URLSearchParams(location.search || '');
      urlError = norm(searchParams.get('error') || searchParams.get('error_code') || '').slice(0, 80);
      urlErrorDesc = norm(searchParams.get('error_description') || '').slice(0, 220);
      if (!urlError && location.hash && location.hash.includes('=')) {
        const hashParams = new URLSearchParams(location.hash.replace(/^#/, ''));
        urlError = norm(hashParams.get('error') || hashParams.get('error_code') || '').slice(0, 80);
        if (!urlErrorDesc) urlErrorDesc = norm(hashParams.get('error_description') || '').slice(0, 220);
      }
    } catch {}

    const cfIframe = document.querySelector('iframe[src*="challenges.cloudflare.com"]');
    const cfText = /verify you are human|验证您是真人|just a moment|cloudflare/i.test((document.title || '') + ' ' + bodyText);
    const emailEl = findField(['input[name="email"]', 'input[type="email"]', 'input[autocomplete="email"]']);
    const nextPwdEl = findField(['input[name="new-password"]']);
    const curPwdEl = findField(['input[name="current-password"]', 'input[type="password"]']);
    const codeEl = findField(['input[name="code"]', 'input[autocomplete="one-time-code"]']);
    const knownSet = new Set([emailEl, nextPwdEl, curPwdEl, codeEl].filter(Boolean));
    const otherInputs = [...document.querySelectorAll('input:not([type="hidden"]):not([type="submit"]):not([type="button"]):not([type="checkbox"]):not([type="radio"]), textarea, select')]
      .filter(el => visible(el) && !el.disabled && !el.readOnly && !knownSet.has(el))
      .length;

    const activeField = emailEl || nextPwdEl || curPwdEl || codeEl;
    const reactReady = !!(activeField && Object.keys(activeField).some(k => k.startsWith('__reactProps$') || k.startsWith('__reactFiber$')));
    const primaryLabels = new Set(['继续', 'continue', 'next', '下一步', 'verify', '验证']);
    const busyPrimaryBtn = allActionEls.some(el => {
      const label = labelOf(el).toLowerCase();
      const isPrimary = el.getAttribute('name') === 'intent' || primaryLabels.has(label);
      if (!isPrimary) return false;
      return !!el.disabled || el.getAttribute('aria-disabled') === 'true' || el.getAttribute('aria-busy') === 'true' || el.getAttribute('data-state') === 'loading';
    });
    const submitting = !!(activeField && (activeField.value || '').length > 0 && busyPrimaryBtn);
    const hasRetryBtn = buttons.some(b => /^(重试|再试一次|retry|try again)$/i.test(b));
    const hasCopyDiagBtn = buttons.some(b => /复制诊断|copy diagnostic|copy detail|copy error/i.test(b));
    const isBlank = bodyText.length < 8 && !activeField && otherInputs === 0 && allActionEls.length === 0 && !cfIframe;

    return JSON.stringify({
      url: location.href,
      ready_state: document.readyState || '',
      react_ready: reactReady,
      submitting,
      title: document.title || '',
      text: bodyText,
      headings,
      alerts,
      buttons,
      cf: !!(cfIframe || cfText),
      has_retry_btn: hasRetryBtn,
      has_copy_diag_btn: hasCopyDiagBtn,
      other_inputs: otherInputs,
      is_blank: isBlank,
      diagnostics: {
        error_code: errorCodeMatch ? errorCodeMatch[1] : '',
        request_id: requestIdMatch ? requestIdMatch[1] : '',
        url_error: urlError,
        url_error_description: urlErrorDesc
      },
      fields: {
        email: !!emailEl,
        current: !!curPwdEl && curPwdEl !== nextPwdEl,
        next: !!nextPwdEl,
        code: !!codeEl
      }
    });
  } catch {
    return '';
  }
})()"#;

pub(super) fn fill_script(selectors: &[&str], value: &str) -> String {
    let selectors_json = serde_json::to_string(selectors).unwrap_or_else(|_| "[]".to_string());
    let value_json = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(() => {{
  try {{
    const visible = el => {{
      if (!el) return false;
      const r = el.getBoundingClientRect();
      const s = getComputedStyle(el);
      return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none';
    }};
    const selectors = {selectors_json};
    let el = null;
    for (const sel of selectors) {{
      const hit = [...document.querySelectorAll(sel)].find(node => visible(node) && !node.disabled && !node.readOnly);
      if (hit) {{ el = hit; break; }}
    }}
    if (!el) return JSON.stringify(false);
    el.focus();
    const prevValue = el.value;
    const nextValue = {value_json};
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    if (setter) setter.call(el, nextValue);
    else el.value = nextValue;
    // 同步重置 React 内部 _valueTracker，确保重复填写相同文本时 onChange 仍会被触发
    const tracker = el._valueTracker;
    if (tracker && typeof tracker.setValue === 'function') {{
      tracker.setValue(prevValue === nextValue ? '' : prevValue);
    }}
    try {{
      el.dispatchEvent(new InputEvent('input', {{ bubbles: true, cancelable: true, inputType: 'insertText', data: nextValue }}));
    }} catch {{
      el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    }}
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    return JSON.stringify(true);
  }} catch {{
    return JSON.stringify(false);
  }}
}})()"#
    )
}

pub(super) fn click_script(texts: &[&str], prefer_name: Option<&str>) -> String {
    let wanted: Vec<String> = texts.iter().map(|t| t.to_ascii_lowercase()).collect();
    let wanted_json = serde_json::to_string(&wanted).unwrap_or_else(|_| "[]".to_string());
    let prefer_json =
        serde_json::to_string(prefer_name.unwrap_or("")).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(() => {{
  try {{
    const normalize = value => (value || '').replace(/\s+/g, ' ').trim().toLowerCase();
    const wanted = {wanted_json};
    const preferName = {prefer_json};
    const clickable = el => {{
      try {{
        if (!el || el.disabled) return false;
        if (el.getAttribute('aria-disabled') === 'true' || el.getAttribute('aria-busy') === 'true') return false;
        const r = el.getBoundingClientRect();
        const s = getComputedStyle(el);
        return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none' && Number(s.opacity) > 0.15;
      }} catch {{
        return false;
      }}
    }};
    const nodes = [...document.querySelectorAll('button, [role="button"], [role="menuitem"], a, input[type="submit"]')].filter(clickable);
    if (preferName) {{
      const named = nodes.find(el => el.getAttribute('name') === preferName);
      if (named) {{ named.click(); return JSON.stringify(preferName); }}
    }}
    const labelOf = el => normalize(el.innerText || el.value || el.getAttribute('aria-label'));
    for (const text of wanted) {{
      const exact = nodes.find(el => labelOf(el) === text);
      if (exact) {{ exact.click(); return JSON.stringify(text); }}
    }}
    for (const text of wanted) {{
      const partial = nodes.find(el => labelOf(el).startsWith(text));
      if (partial) {{ partial.click(); return JSON.stringify(text); }}
    }}
    return JSON.stringify('');
  }} catch {{
    return JSON.stringify('');
  }}
}})()"#
    )
}

pub(super) async fn eval_json<T: for<'de> Deserialize<'de>>(window: &WebviewWindow, script: &str) -> Option<T> {
    let (tx, rx) = oneshot::channel::<String>();
    let tx_slot = Arc::new(Mutex::new(Some(tx)));
    let callback_slot = Arc::clone(&tx_slot);
    if window
        .eval_with_callback(script, move |raw| {
            if let Ok(mut guard) = callback_slot.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.send(raw);
                }
            }
        })
        .is_err()
    {
        return None;
    }

    let raw = tokio::time::timeout(EVAL_TIMEOUT, rx).await.ok()?.ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return None;
    }
    // wry 在 macOS 上会对 JS 返回的 JSON.stringify 字符串再做一次 JSON 字符串编码
    if let Ok(inner_json) = serde_json::from_str::<String>(trimmed) {
        if inner_json.is_empty() {
            return None;
        }
        return serde_json::from_str::<T>(&inner_json).ok();
    }
    serde_json::from_str::<T>(trimmed).ok()
}

fn validate_auth_url(raw: &str) -> Result<Url, String> {
    let parsed = Url::parse(raw).map_err(|_| "自动登录链接无效".to_string())?;
    let allowed = match parsed.scheme() {
        "https" => true,
        "http" => matches!(parsed.host_str(), Some("127.0.0.1") | Some("localhost")),
        _ => false,
    };
    if !allowed {
        return Err("自动登录链接协议不受支持".to_string());
    }
    Ok(parsed)
}

/// 当入口为 `chatgpt.com/codex/desktop-auth?authorize_url=...` 时，直接解包到内层
/// `auth.openai.com/oauth/authorize` 地址，避开易触发连接重置与白屏的 `chatgpt.com` 中转跳。
fn resolve_initial_auth_url(target: &Url) -> Url {
    if target.scheme() != "https"
        || target.host_str() != Some("chatgpt.com")
        || target.path() != "/codex/desktop-auth"
    {
        return target.clone();
    }
    let Some(raw_inner) = target
        .query_pairs()
        .find(|(k, _)| k == "authorize_url")
        .map(|(_, v)| v.into_owned())
    else {
        return target.clone();
    };
    let Ok(mut inner) = Url::parse(&raw_inner) else {
        return target.clone();
    };
    let host_ok = inner
        .host_str()
        .is_some_and(|host| host == "auth.openai.com" || host.ends_with(".openai.com"));
    if inner.scheme() != "https" || !host_ok {
        return target.clone();
    }
    let has_screen_hint = inner.query_pairs().any(|(k, _)| k == "screen_hint");
    if !has_screen_hint {
        inner
            .query_pairs_mut()
            .append_pair("screen_hint", "login_or_signup");
    }
    inner
}

/// 脱敏格式化 URL（仅保留 scheme/host/path，绝不输出任何 query 授权码或令牌）
fn sanitize_url(url: &Url) -> String {
    match url.host_str() {
        Some(host) if !host.is_empty() => format!("{}://{}{}", url.scheme(), host, url.path()),
        _ => format!("{}:{}", url.scheme(), url.path()),
    }
}

fn sanitize_url_str(raw: &str) -> String {
    Url::parse(raw)
        .map(|u| sanitize_url(&u))
        .unwrap_or_else(|_| raw.split('?').next().unwrap_or("").to_string())
}

fn is_blank_url(url: &Url) -> bool {
    url.scheme() == "about"
}

pub(super) fn webview_proxy_url(proxy: &ProxySettings, target: &Url) -> Option<Url> {
    if !proxy.enabled || proxy.url.trim().is_empty() {
        return None;
    }
    if matches!(target.host_str(), Some("127.0.0.1") | Some("localhost")) {
        return None;
    }
    let normalized = crate::accounts::normalize_proxy_url(&proxy.url).ok()?;
    if normalized.is_empty() {
        return None;
    }
    // Tauri Webview proxy_url 仅接受 http:// 或 socks5://
    let rewritten = if normalized.to_ascii_lowercase().starts_with("socks5h://") {
        format!("socks5://{}", &normalized["socks5h://".len()..])
    } else if normalized.to_ascii_lowercase().starts_with("https://") {
        format!("http://{}", &normalized["https://".len()..])
    } else {
        normalized
    };
    Url::parse(&rewritten).ok()
}

fn is_callback_url(url: &Url, broker_port: u16) -> bool {
    url.scheme() == "http"
        && matches!(url.host_str(), Some("localhost") | Some("127.0.0.1"))
        && url.path() == "/auth/callback"
        && url
            .port()
            .is_some_and(|port| port == broker_port || port == 1455 || port == 1457)
}

fn extract_callback_error(raw_url: &str) -> Option<(String, Option<String>)> {
    let parsed = Url::parse(raw_url).ok()?;
    let error = parsed
        .query_pairs()
        .find(|(k, _)| k == "error")
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.trim().is_empty())?;
    let desc = parsed
        .query_pairs()
        .find(|(k, _)| k == "error_description")
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.trim().is_empty());
    Some((error, desc))
}

fn re_authorized() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)授权成功|authorization successful|you can close this window")
            .expect("授权成功正则有效")
    })
}

fn re_wrong_password() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)incorrect email address or password|wrong email or password|invalid[_\s]+(credentials|password|email_or_password)|邮箱或密码错误|邮箱地址或密码不正确|密码错误|密码不正确")
            .expect("密码错误正则有效")
    })
}

fn re_banned() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)account[_\s-]+(has\s+been\s+)?(deleted|deactivated|disabled|banned|suspended|closed)|user[_\s-]+(deleted|deactivated|banned|suspended)|deleted\s+or\s+deactivated|deactivated\s+or\s+deleted|you\s+do\s+not\s+have\s+an\s+account\s+because|(?:账号|账户|帐户).{0,14}(?:被删除|已删除|删除或停用|停用|封禁|禁用|注销|关闭)|你没有账户.{0,14}(?:删除|停用)",
        )
        .expect("封禁正则有效")
    })
}

fn re_access_denied() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)not available in your country|country[_\s-]+not[_\s-]+supported|unsupported[_\s-]+country|access[_\s-]+denied|signup[_\s-]+disabled|password[_\s-]+reset[_\s-]+required|reset your password|地区不支持|地区不可用|所在国家或地区不可用|访问被拒绝|需要重置密码",
        )
        .expect("访问受限正则有效")
    })
}

fn re_rate_limit() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)too[_\s-]+many[_\s-]+(requests|attempts)|rate[_\s-]+limit|try again later|请求过于频繁|操作过于频繁|尝试次数过多|频率限制|请稍后再试",
        )
        .expect("限流正则有效")
    })
}

fn re_op_timeout() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)operation timed out|操作超时|502 bad gateway|503 service unavailable|504 gateway timeout|temporarily[_\s-]+unavailable",
        )
        .expect("超时正则有效")
    })
}

fn re_page_error() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)身份验证错误|认证错误|登录错误|登录失败|糟糕，出错了|出现错误|authentication error|sign-?in error|login error|we couldn't sign you in|unable to sign in|something went wrong|an error occurred|error occurred while|unexpected error|auth login details",
        )
        .expect("错误页正则有效")
    })
}

fn re_invalid_code() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)invalid code|incorrect code|wrong code|code is invalid|code has expired|expired code|验证码无效|验证码不正确|验证码错误|验证码已过期",
        )
        .expect("验证码无效正则有效")
    })
}

fn re_totp_page() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)mfa-challenge|身份验证应用|身份验证器|验证器|authenticator|two-factor|2fa")
            .expect("2FA 页面正则有效")
    })
}

fn re_error_url_path() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)/(auth/|oauth/|login/|log-in/)?error(/|$)").expect("错误路径正则有效")
    })
}

fn is_banned_error_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "account_deactivated"
            | "account_deleted"
            | "account_disabled"
            | "account_suspended"
            | "account_banned"
            | "user_deactivated"
            | "user_deleted"
            | "user_banned"
            | "user_suspended"
            | "organization_disabled"
            | "organization_deactivated"
    )
}

fn is_wrong_credential_error_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "wrong_email_or_password"
            | "invalid_credentials"
            | "invalid_email_or_password"
            | "invalid_password"
            | "user_not_found"
    )
}

fn is_access_denied_error_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "unsupported_country"
            | "country_not_supported"
            | "access_denied"
            | "signup_disabled"
            | "login_disabled"
            | "password_reset_required"
            | "unauthorized_client"
            | "invalid_client"
    )
}

fn is_rate_limit_error_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "too_many_requests" | "rate_limit" | "rate_limit_exceeded"
    )
}

fn is_transient_network_error_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "timeout"
            | "timed_out"
            | "operation_timed_out"
            | "temporarily_unavailable"
            | "service_unavailable"
            | "bad_gateway"
            | "gateway_timeout"
    )
}

fn is_session_reload_error_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "session_expired" | "expired_session" | "invalid_state" | "csrf_error" | "invalid_auth_step"
    )
}

fn extract_readable_error_excerpt(state: &ObservedPage) -> String {
    if !state.diagnostics.url_error_description.trim().is_empty() {
        return state
            .diagnostics
            .url_error_description
            .trim()
            .chars()
            .take(160)
            .collect();
    }
    if let Some(alert) = state.alerts.first().filter(|a| !a.trim().is_empty()) {
        return alert.trim().chars().take(160).collect();
    }
    // 从正文中去除常见页脚和诊断标签，保留人类可读的核心说明
    let trimmed = state.text.trim();
    if trimmed.is_empty() {
        return state.primary_heading();
    }
    let clipped = trimmed
        .split("诊断信息")
        .next()
        .unwrap_or(trimmed)
        .split("Auth login details")
        .next()
        .unwrap_or(trimmed)
        .split("适用 ChatGPT")
        .next()
        .unwrap_or(trimmed)
        .trim();
    let cleaned = clipped
        .trim_end_matches("复制诊断信息")
        .trim()
        .trim_end_matches("重试")
        .trim_end_matches("Retry")
        .trim_end_matches("Try again")
        .trim();
    let candidate = if cleaned.is_empty() { trimmed } else { cleaned };
    candidate.chars().take(160).collect()
}

/// 纯函数：基于结构化 DOM 诊断、URL 路径与中英文规则判定当前页面是否处于错误态
pub(crate) fn detect_page_error(state: &ObservedPage) -> Option<PageErrorDetection> {
    let raw_code = if !state.diagnostics.error_code.trim().is_empty() {
        state.diagnostics.error_code.trim()
    } else {
        state.diagnostics.url_error.trim()
    };
    let alerts_joined = state.alerts.join(" ");
    let headings_joined = state.headings.join(" ");
    let combined = format!(
        "{} {} {} {} {} {}",
        state.title,
        headings_joined,
        alerts_joined,
        raw_code,
        state.diagnostics.url_error_description,
        state.text
    );
    let summary = state.diagnostic_summary();
    let excerpt = extract_readable_error_excerpt(state);

    // 1. 最高优先级：账号已删除 / 停用 / 封禁（绝不重试，立即截图终止）
    if is_banned_error_code(raw_code) || re_banned().is_match(&combined) {
        let code_suffix = if raw_code.is_empty() {
            String::new()
        } else {
            format!("（{raw_code}）")
        };
        return Some(PageErrorDetection {
            error_code: "banned",
            message: format!("账号已被删除、封禁或停用{code_suffix}：{excerpt}"),
            diagnostic_summary: summary,
            action: PageErrorAction::FailImmediately,
        });
    }

    // 2. 邮箱或密码错误（立即截图终止）
    if is_wrong_credential_error_code(raw_code) || re_wrong_password().is_match(&combined) {
        return Some(PageErrorDetection {
            error_code: "auth_failed",
            message: "邮箱或密码错误，请检查密钥账号串".to_string(),
            diagnostic_summary: summary,
            action: PageErrorAction::FailImmediately,
        });
    }

    // 3. 地区不支持 / 拒绝访问 / 需重置密码（立即截图终止）
    if is_access_denied_error_code(raw_code) || re_access_denied().is_match(&combined) {
        let code_suffix = if raw_code.is_empty() {
            String::new()
        } else {
            format!("（{raw_code}）")
        };
        return Some(PageErrorDetection {
            error_code: "access_denied",
            message: format!("访问受限或被拒绝{code_suffix}：{excerpt}"),
            diagnostic_summary: summary,
            action: PageErrorAction::FailImmediately,
        });
    }

    // 4. 请求过于频繁 / 限流（有重试按钮则退避重试 1 次，否则立即截图终止）
    if is_rate_limit_error_code(raw_code) || re_rate_limit().is_match(&combined) {
        let action = if state.has_retry_btn && !state.any_known_field() {
            PageErrorAction::RetryThenFail {
                max_retries: 1,
                reload_initial_url: false,
                is_rate_limit: true,
            }
        } else {
            PageErrorAction::FailImmediately
        };
        return Some(PageErrorDetection {
            error_code: "rate_limit",
            message: format!("OpenAI 触发频率限制，请降低并发或稍后重试：{excerpt}"),
            diagnostic_summary: summary,
            action,
        });
    }

    // 5. 明确操作超时 / 网关临时不可用（可点击重试最多 3 次）
    if is_transient_network_error_code(raw_code) || re_op_timeout().is_match(&combined) {
        return Some(PageErrorDetection {
            error_code: "network",
            message: format!("登录请求超时或服务暂不可用，请降低并发或检查代理：{excerpt}"),
            diagnostic_summary: summary,
            action: PageErrorAction::RetryThenFail {
                max_retries: 3,
                reload_initial_url: !state.has_retry_btn,
                is_rate_limit: false,
            },
        });
    }

    // 6. 通用身份验证错误页 / 诊断信息页 / 错误路径页
    let clean_path = Url::parse(&state.url)
        .map(|u| u.path().to_string())
        .unwrap_or_default();
    let has_diag_signal = !raw_code.is_empty()
        || !state.diagnostics.request_id.trim().is_empty()
        || state.has_copy_diag_btn;
    let is_error_path = re_error_url_path().is_match(&clean_path);
    let matches_page_error_text = re_page_error().is_match(&combined);

    if has_diag_signal || (!state.any_known_field() && (is_error_path || matches_page_error_text)) {
        let code_suffix = if raw_code.is_empty() {
            String::new()
        } else {
            format!("（{raw_code}）")
        };
        let reload_initial = is_session_reload_error_code(raw_code);
        let action = if !state.any_known_field() && (state.has_retry_btn || reload_initial) {
            PageErrorAction::RetryThenFail {
                max_retries: 1,
                reload_initial_url: reload_initial && !state.has_retry_btn,
                is_rate_limit: false,
            }
        } else {
            PageErrorAction::FailImmediately
        };
        return Some(PageErrorDetection {
            error_code: "page_error",
            message: format!("登录页面报错{code_suffix}：{excerpt}"),
            diagnostic_summary: summary,
            action,
        });
    }

    None
}

/// 表单页面上的行内告警判断（仅在页面仍有已知输入框时生效）
pub(crate) fn detect_inline_alert(state: &ObservedPage) -> Option<String> {
    if !state.any_known_field() {
        return None;
    }
    state
        .alerts
        .iter()
        .map(|s| s.trim())
        .find(|s| s.len() >= 2)
        .map(String::from)
}

/// 页面是否带有未归类但明显的错误迹象（用于停滞看门狗提前收敛，不等 25 秒）
pub(crate) fn page_looks_like_unclassified_error(state: &ObservedPage) -> bool {
    if !state.alerts.is_empty() || state.has_copy_diag_btn || !state.diagnostics.error_code.is_empty() {
        return true;
    }
    if state.has_retry_btn && !state.any_known_field() {
        return true;
    }
    let lower = format!("{} {}", state.title, state.headings.join(" ")).to_ascii_lowercase();
    lower.contains("error")
        || lower.contains("failed")
        || lower.contains("oops")
        || lower.contains("错误")
        || lower.contains("失败")
        || lower.contains("异常")
}

pub(super) struct WindowCleanup {
    pub(super) app: AppHandle,
    pub(super) label: String,
}

impl Drop for WindowCleanup {
    fn drop(&mut self) {
        if let Some(win) = self.app.get_webview_window(&self.label) {
            let _ = win.destroy();
        }
    }
}

/// 关闭当前所有残留的无痕登录窗口（应用退出或全部取消时调用）
pub(crate) fn close_all_login_windows(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if label.starts_with(WINDOW_PREFIX) {
            let _ = window.destroy();
        }
    }
}

/// 统一失败收尾：记录脱敏诊断日志、在销毁窗口前多通道截取现场 PNG，并返回结构化错误
async fn fail_with_capture(
    app: &AppHandle,
    window: &WebviewWindow,
    email: &str,
    error_code_hint: &str,
    message: String,
    observed: Option<&ObservedPage>,
    extra_diag: Option<String>,
) -> BrowserRunError {
    let masked = mask_email(email);
    let fallback_observed = if observed.is_none() {
        eval_json::<ObservedPage>(window, OBSERVE_SCRIPT).await
    } else {
        None
    };
    let effective_observed = observed.or(fallback_observed.as_ref());

    let mut diag_parts: Vec<String> = Vec::new();
    if let Some(extra) = extra_diag.filter(|s| !s.trim().is_empty()) {
        diag_parts.push(extra);
    }
    if let Some(page) = effective_observed {
        let summary = page.diagnostic_summary();
        if !summary.is_empty() && !diag_parts.iter().any(|p| p == &summary) {
            diag_parts.push(summary);
        }
    } else if let Ok(url) = window.url() {
        diag_parts.push(format!("url={}", sanitize_url(&url)));
    }
    let diagnostic_summary = if diag_parts.is_empty() {
        None
    } else {
        Some(diag_parts.join(" · "))
    };

    log_line!(
        "[auto-login] [{masked}] 登录终止 code={error_code_hint} msg={message} diag={}",
        diagnostic_summary.as_deref().unwrap_or("-")
    );

    let screenshot_path = capture_failure_screenshot(app, window, email, error_code_hint).await;
    BrowserRunError::new(message)
        .with_hint(error_code_hint)
        .with_screenshot(screenshot_path)
        .with_diagnostic(diagnostic_summary)
}

/// 临时诊断：登录成功后停留在指定页面，便于确认真实 2FA 入口。
async fn maybe_hold_for_inspection(window: &WebviewWindow) {
    let Ok(target) = std::env::var("WISHBOX_TWOFA_INSPECT") else {
        return;
    };
    if let Ok(url) = Url::parse(target.trim()) {
        let _ = window.navigate(url);
    }
    tokio::time::sleep(Duration::from_secs(240)).await;
}

async fn run_tauri_login_window(
    app: AppHandle,
    mut req: BrowserRunRequest,
) -> Result<String, BrowserRunError> {
    let raw_target_url = validate_auth_url(&req.auth_url).map_err(BrowserRunError::from)?;
    let initial_url = resolve_initial_auth_url(&raw_target_url);
    let is_remote = initial_url.scheme() == "https";
    let report = |phase: &str, message: &str| {
        (req.callbacks.on_progress)(phase, message);
    };

    report("page", "正在创建无痕登录窗口");
    let label = format!("{WINDOW_PREFIX}{}", Uuid::new_v4().simple());
    let masked = mask_email(&req.email);
    let broker_port = req.broker.port();
    let captured_callback = Arc::new(Mutex::new(None::<String>));
    let callback_notify = Arc::new(Notify::new());
    let load_notify = Arc::new(Notify::new());
    let page_committed = Arc::new(AtomicBool::new(false));
    let page_finished = Arc::new(AtomicBool::new(false));
    let commit_at_ms = Arc::new(AtomicI64::new(0));

    let nav_callback_slot = Arc::clone(&captured_callback);
    let nav_notify = Arc::clone(&callback_notify);
    let nav_broker = Arc::clone(&req.broker);
    let nav_masked = masked.clone();

    let load_committed = Arc::clone(&page_committed);
    let load_finished = Arc::clone(&page_finished);
    let load_commit_at = Arc::clone(&commit_at_ms);
    let load_notify_cb = Arc::clone(&load_notify);
    let load_masked = masked.clone();

    log_line!(
        "[auto-login] [{masked}] 创建无痕窗口 target={} proxy_enabled={}",
        sanitize_url(&initial_url),
        req.proxy.enabled
    );

    let offset = ((req.window_slot % 5) as f64) * 32.0;
    let mut builder =
        WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(initial_url.clone()))
            .title(format!("Codex 自动登录（无痕）· {masked}"))
            .inner_size(980.0, 760.0)
            .min_inner_size(720.0, 540.0)
            .position(120.0 + offset, 90.0 + offset)
            .incognito(true)
            .background_throttling(BackgroundThrottlingPolicy::Disabled)
            .user_agent(MACOS_WEBKIT_UA)
            .visible(true)
            .focused(false)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_navigation(move |url| {
                if is_callback_url(url, broker_port) {
                    log_line!(
                        "[auto-login] [{nav_masked}] 捕获 OAuth 回调 {}",
                        sanitize_url(url)
                    );
                    if let Ok(mut guard) = nav_callback_slot.lock() {
                        if guard.is_none() {
                            *guard = Some(url.to_string());
                        }
                    }
                    let handled = nav_broker.accept_callback_url(url.as_str()).is_some();
                    nav_notify.notify_waiters();
                    return !handled;
                }
                if !is_blank_url(url) {
                    log_line!("[auto-login] [{nav_masked}] 导航 {}", sanitize_url(url));
                }
                true
            })
            .on_page_load(move |_win, payload| {
                let url = payload.url();
                if is_blank_url(url) {
                    return;
                }
                match payload.event() {
                    PageLoadEvent::Started => {
                        load_committed.store(true, Ordering::Release);
                        load_finished.store(false, Ordering::Release);
                        load_commit_at.store(Utc::now().timestamp_millis(), Ordering::Release);
                        log_line!(
                            "[auto-login] [{load_masked}] 页面开始加载 {}",
                            sanitize_url(url)
                        );
                        load_notify_cb.notify_waiters();
                    }
                    PageLoadEvent::Finished => {
                        load_committed.store(true, Ordering::Release);
                        load_finished.store(true, Ordering::Release);
                        log_line!(
                            "[auto-login] [{load_masked}] 页面加载完成 {}",
                            sanitize_url(url)
                        );
                        load_notify_cb.notify_waiters();
                    }
                }
            });

    if let Some(proxy_url) = webview_proxy_url(&req.proxy, &initial_url) {
        builder = builder.proxy_url(proxy_url);
    }

    let window = builder
        .build()
        .map_err(|error| BrowserRunError::new(format!("无法创建无痕登录窗口：{error}")))?;
    let _cleanup = WindowCleanup {
        app: app.clone(),
        label: label.clone(),
    };

    report(
        "page",
        if is_remote {
            "无痕窗口已打开，正在加载 OpenAI 登录页"
        } else {
            "无痕窗口已打开，开始自动登录"
        },
    );

    let deadline = Instant::now() + STEP_TIMEOUT;
    let mut attempts: HashMap<String, i64> = HashMap::new();
    let mut pickup_url = req.pickup_url.clone();
    let mut email_tries: u32 = 0;
    let mut password_tries: u32 = 0;
    let mut totp_tries: u32 = 0;
    let mut last_totp_code = String::new();
    let mut mail_tries: u32 = 0;
    let mut consent_tries: u32 = 0;
    let mut error_retries: HashMap<String, u32> = HashMap::new();
    let mut load_retries: u32 = 0;
    let mut consecutive_eval_failures: u32 = 0;
    let mut last_load_attempt = Instant::now();
    let mut cf_notified = false;
    let mut cf_since: Option<Instant> = None;
    let mut waiting_hydration_reported = false;
    let mut submitting_since: Option<Instant> = None;
    let mut blank_or_loading_since: Option<Instant> = None;
    let mut last_fingerprint = String::new();
    let mut fingerprint_since = Instant::now();
    let mut stall_warned = false;
    let mut last_observed: Option<ObservedPage> = None;

    while Instant::now() < deadline {
        if *req.cancel_rx.borrow() {
            return Err(BrowserRunError::new("已取消").with_hint("cancelled"));
        }
        if app.get_webview_window(&label).is_none() {
            return Err(BrowserRunError::new("登录窗口已被关闭"));
        }
        if let Some(url) = captured_callback.lock().ok().and_then(|g| g.clone()) {
            if let Some((cb_err, cb_desc)) = extract_callback_error(&url) {
                let reason = cb_desc.unwrap_or_else(|| cb_err.clone());
                let hint = if is_banned_error_code(&cb_err) {
                    "banned"
                } else if is_access_denied_error_code(&cb_err) {
                    "access_denied"
                } else {
                    "page_error"
                };
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    hint,
                    format!("OAuth 授权回调报错（{cb_err}）：{reason}"),
                    last_observed.as_ref(),
                    Some(format!("callback_error={cb_err}")),
                )
                .await);
            }
            report("authorized", "浏览器授权成功");
            maybe_hold_for_inspection(&window).await;
            return Ok(url);
        }

        // 在首次主文档提交前绝不调用 eval_with_callback，避免触发 wry pending_scripts 吞回调陷阱；
        // 若超过阈值仍未提交（如代理/网络瞬断导致 WKWebView 白屏），自动重载并在耗尽后截图报错。
        if !page_committed.load(Ordering::Acquire) {
            if last_load_attempt.elapsed() >= INITIAL_LOAD_RETRY_TIMEOUT {
                if load_retries >= MAX_LOAD_RETRIES {
                    return Err(fail_with_capture(
                        &app,
                        &window,
                        &req.email,
                        "network",
                        "无法加载 OpenAI 登录页，请检查网络连接或代理配置".to_string(),
                        None,
                        Some(format!("initial_load_retries={load_retries}")),
                    )
                    .await);
                }
                load_retries += 1;
                let retry_url = if load_retries == MAX_LOAD_RETRIES && raw_target_url != initial_url
                {
                    raw_target_url.clone()
                } else {
                    initial_url.clone()
                };
                log_line!(
                    "[auto-login] [{masked}] 首屏加载超时，第 {load_retries}/{MAX_LOAD_RETRIES} 次重试 {}",
                    sanitize_url(&retry_url)
                );
                report(
                    "page",
                    &format!("登录页加载超时，正在第 {load_retries}/{MAX_LOAD_RETRIES} 次重试"),
                );
                let _ = window.navigate(retry_url);
                last_load_attempt = Instant::now();
            }
            tokio::select! {
                _ = callback_notify.notified() => {},
                _ = load_notify.notified() => {},
                res = cancellable_sleep(Duration::from_millis(500), &mut req.cancel_rx) => {
                    res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                }
            }
            continue;
        }

        let Some(state) = eval_json::<ObservedPage>(&window, OBSERVE_SCRIPT).await else {
            consecutive_eval_failures += 1;
            if consecutive_eval_failures >= 4 {
                let current_url = window
                    .url()
                    .map(|u| sanitize_url(&u))
                    .unwrap_or_else(|_| "unknown".to_string());
                log_line!(
                    "[auto-login] [{masked}] 页面状态读取连续失败 {} 次 url={current_url}",
                    consecutive_eval_failures
                );
                if load_retries < MAX_LOAD_RETRIES {
                    if last_load_attempt.elapsed() >= INITIAL_LOAD_RETRY_TIMEOUT {
                        load_retries += 1;
                        consecutive_eval_failures = 0;
                        page_committed.store(false, Ordering::Release);
                        page_finished.store(false, Ordering::Release);
                        report(
                            "page",
                            &format!(
                                "登录页无响应，正在第 {load_retries}/{MAX_LOAD_RETRIES} 次重新加载"
                            ),
                        );
                        let _ = window.navigate(initial_url.clone());
                        last_load_attempt = Instant::now();
                        continue;
                    }
                } else {
                    // 兜底修复：重载次数已耗尽且持续无响应，立即截图并终止，绝不再空转等待
                    return Err(fail_with_capture(
                        &app,
                        &window,
                        &req.email,
                        "network",
                        format!(
                            "登录页面多次重载后仍无响应，请检查网络或代理设置（{current_url}）"
                        ),
                        last_observed.as_ref(),
                        Some(format!(
                            "eval_failures={consecutive_eval_failures} · load_retries={load_retries}"
                        )),
                    )
                    .await);
                }
            }
            tokio::select! {
                _ = callback_notify.notified() => {},
                _ = load_notify.notified() => {},
                res = cancellable_sleep(Duration::from_millis(600), &mut req.cancel_rx) => {
                    res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                }
            }
            continue;
        };
        consecutive_eval_failures = 0;
        last_observed = Some(state.clone());

        // 更新页面指纹与停滞计时器
        let fp = state.fingerprint();
        if fp != last_fingerprint {
            last_fingerprint = fp;
            fingerprint_since = Instant::now();
            stall_warned = false;
        }

        let text = format!("{} {}", state.title, state.text);
        if re_authorized().is_match(&text) {
            report("authorized", "浏览器授权成功");
            maybe_hold_for_inspection(&window).await;
            return Ok(state.url);
        }

        // 第 1/2 层兜底：结构化页面错误感知与分级处置（封禁/密码错/地区受限立即截图终止，瞬时错有限重试）
        if let Some(detected) = detect_page_error(&state) {
            match detected.action {
                PageErrorAction::FailImmediately => {
                    return Err(fail_with_capture(
                        &app,
                        &window,
                        &req.email,
                        detected.error_code,
                        detected.message,
                        Some(&state),
                        Some(detected.diagnostic_summary),
                    )
                    .await);
                }
                PageErrorAction::RetryThenFail {
                    max_retries,
                    reload_initial_url,
                    is_rate_limit,
                } => {
                    let retry_key = format!(
                        "{}:{}",
                        detected.error_code,
                        state.diagnostics.error_code.to_ascii_lowercase()
                    );
                    let used = error_retries.get(&retry_key).copied().unwrap_or(0);
                    if used < max_retries {
                        let next_try = used + 1;
                        error_retries.insert(retry_key, next_try);
                        if reload_initial_url {
                            log_line!(
                                "[auto-login] [{masked}] 检测到可恢复错误({})，第 {next_try}/{max_retries} 次重新进入授权页 diag={}",
                                detected.error_code,
                                detected.diagnostic_summary
                            );
                            report(
                                "retry",
                                &format!(
                                    "登录状态异常，正在第 {next_try}/{max_retries} 次重新加载授权页"
                                ),
                            );
                            page_committed.store(false, Ordering::Release);
                            page_finished.store(false, Ordering::Release);
                            let _ = window.navigate(initial_url.clone());
                            last_load_attempt = Instant::now();
                        } else {
                            log_line!(
                                "[auto-login] [{masked}] 检测到可恢复错误({})，第 {next_try}/{max_retries} 次点击重试 diag={}",
                                detected.error_code,
                                detected.diagnostic_summary
                            );
                            report(
                                "retry",
                                &format!(
                                    "检测到页面异常，正在第 {next_try}/{max_retries} 次自动重试"
                                ),
                            );
                            let _ = eval_json::<String>(
                                &window,
                                &click_script(&["重试", "再试一次", "Retry", "Try again"], None),
                            )
                            .await;
                        }
                        let wait_ms = if is_rate_limit {
                            rand::thread_rng().gen_range(4000..=6500)
                        } else {
                            rand::thread_rng().gen_range(2200..=4500)
                        };
                        cancellable_sleep(Duration::from_millis(wait_ms), &mut req.cancel_rx)
                            .await
                            .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                        continue;
                    }
                    return Err(fail_with_capture(
                        &app,
                        &window,
                        &req.email,
                        detected.error_code,
                        detected.message,
                        Some(&state),
                        Some(detected.diagnostic_summary),
                    )
                    .await);
                }
            }
        }

        let any_field = state.any_known_field();

        // 遇到 Cloudflare 人机验证时仅置前提示，由用户手动点击确认，绝不自动点击或绕过
        if !any_field && state.cf {
            let started = cf_since.get_or_insert_with(Instant::now);
            fingerprint_since = Instant::now();
            if !cf_notified {
                cf_notified = true;
                log_line!("[auto-login] [{masked}] 检测到人机验证，置前窗口等待人工完成");
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
            if started.elapsed() >= CF_MANUAL_TIMEOUT {
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "page_stalled",
                    "等待人工完成人机验证超时，请重新登录后在弹出窗口中完成确认".to_string(),
                    Some(&state),
                    None,
                )
                .await);
            }
            report(
                "cloudflare",
                "检测到人机验证，请在打开的登录窗口中手动完成确认",
            );
            tokio::select! {
                _ = callback_notify.notified() => {},
                res = cancellable_sleep(Duration::from_millis(1500), &mut req.cancel_rx) => {
                    res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                }
            }
            continue;
        }
        cf_notified = false;
        cf_since = None;

        // 跳转后白屏或长期处于 loading 看门狗
        if !any_field && (state.is_blank || state.ready_state == "loading") {
            let started = blank_or_loading_since.get_or_insert_with(Instant::now);
            if started.elapsed() >= BLANK_OR_LOADING_STALL_TIMEOUT {
                if load_retries < MAX_LOAD_RETRIES {
                    load_retries += 1;
                    blank_or_loading_since = None;
                    page_committed.store(false, Ordering::Release);
                    page_finished.store(false, Ordering::Release);
                    log_line!(
                        "[auto-login] [{masked}] 页面白屏/加载停滞超时，第 {load_retries}/{MAX_LOAD_RETRIES} 次重新进入授权页 url={}",
                        sanitize_url_str(&state.url)
                    );
                    report(
                        "page",
                        &format!(
                            "登录页长时间白屏无响应，正在第 {load_retries}/{MAX_LOAD_RETRIES} 次重试"
                        ),
                    );
                    let _ = window.navigate(initial_url.clone());
                    last_load_attempt = Instant::now();
                    continue;
                }
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "network",
                    "登录页面长时间白屏或加载卡死，请检查网络连接或代理配置".to_string(),
                    Some(&state),
                    Some(format!(
                        "blank={} · ready_state={}",
                        state.is_blank, state.ready_state
                    )),
                )
                .await);
            }
            tokio::select! {
                _ = callback_notify.notified() => {},
                _ = load_notify.notified() => {},
                res = cancellable_sleep(Duration::from_millis(600), &mut req.cancel_rx) => {
                    res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                }
            }
            continue;
        }
        blank_or_loading_since = None;

        // OpenAI 登录页为 React SSR，需等待文档脱离 loading 且 React 完成水合再填表，
        // 避免在裸 HTML 阶段点击无效或污染受控输入框状态；本地模拟页直接为 complete 不受影响。
        if any_field {
            let is_finished = page_finished.load(Ordering::Acquire);
            let commit_elapsed_ms = Utc::now()
                .timestamp_millis()
                .saturating_sub(commit_at_ms.load(Ordering::Acquire));
            let is_openai_auth = state.url.starts_with("https://auth.openai.com/");
            let still_loading =
                state.ready_state == "loading" && !is_finished && commit_elapsed_ms < 15_000;
            let waiting_react =
                is_openai_auth && !state.react_ready && !is_finished && commit_elapsed_ms < 15_000;
            if still_loading || waiting_react {
                if !waiting_hydration_reported {
                    waiting_hydration_reported = true;
                    report("page", "登录页已加载，正在等待表单初始化");
                }
                tokio::select! {
                    _ = callback_notify.notified() => {},
                    _ = load_notify.notified() => {},
                    res = cancellable_sleep(Duration::from_millis(350), &mut req.cancel_rx) => {
                        res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                    }
                }
                continue;
            }
            waiting_hydration_reported = false;

            // 上一步已提交且主按钮处于 loading/disabled 时，等待服务端返回而非重复填表或误触其他按钮
            if state.submitting {
                let started = submitting_since.get_or_insert_with(Instant::now);
                if started.elapsed() < Duration::from_secs(12) {
                    tokio::select! {
                        _ = callback_notify.notified() => {},
                        _ = load_notify.notified() => {},
                        res = cancellable_sleep(Duration::from_millis(450), &mut req.cancel_rx) => {
                            res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                        }
                    }
                    continue;
                }
            } else {
                submitting_since = None;
            }
        } else {
            submitting_since = None;
        }

        let inline_alert = detect_inline_alert(&state);
        let now_ms = Utc::now().timestamp_millis();
        let can_act = |attempts: &mut HashMap<String, i64>, key: String| -> bool {
            let last = attempts.get(&key).copied().unwrap_or(0);
            if now_ms - last < ACTION_DEBOUNCE_MS {
                return false;
            }
            attempts.insert(key, now_ms);
            true
        };

        if state.fields.email {
            if email_tries >= MAX_EMAIL_TRIES {
                let reason = inline_alert
                    .as_deref()
                    .map(|a| format!("邮箱提交多次未通过：{a}"))
                    .unwrap_or_else(|| "邮箱页多次提交后未进入下一步，请查看错误截图排查".to_string());
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "page_error",
                    reason,
                    Some(&state),
                    None,
                )
                .await);
            }
            let step_key = format!("email:{}", sanitize_url_str(&state.url));
            if can_act(&mut attempts, step_key.clone()) {
                let filled = eval_json::<bool>(
                    &window,
                    &fill_script(
                        &[
                            "input[name=\"email\"]",
                            "input[type=\"email\"]",
                            "input[autocomplete=\"email\"]",
                        ],
                        &req.email,
                    ),
                )
                .await
                .unwrap_or(false);
                if filled {
                    cancellable_sleep(FILL_TO_CLICK_DELAY, &mut req.cancel_rx)
                        .await
                        .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                    let clicked = eval_json::<String>(
                        &window,
                        &click_script(&["继续", "Continue", "Next", "下一步"], None),
                    )
                    .await
                    .unwrap_or_default();
                    log_line!(
                        "[auto-login] [{masked}] 填写邮箱 filled={filled} clicked={clicked:?} ready={}",
                        state.ready_state
                    );
                    if !clicked.is_empty() {
                        email_tries += 1;
                        report("email", &format!("已填写邮箱 {}", req.email));
                        cancellable_sleep(Duration::from_millis(1000), &mut req.cancel_rx)
                            .await
                            .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                        continue;
                    }
                    attempts.remove(&step_key);
                }
            }
            if fingerprint_since.elapsed() >= KNOWN_FORM_STALL_TIMEOUT {
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "page_stalled",
                    inline_alert
                        .map(|a| format!("邮箱页面停滞：{a}"))
                        .unwrap_or_else(|| "邮箱页面长时间未推进，请查看错误截图排查".to_string()),
                    Some(&state),
                    None,
                )
                .await);
            }
            cancellable_sleep(Duration::from_millis(600), &mut req.cancel_rx)
                .await
                .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
            continue;
        }

        if state.fields.next || state.fields.current {
            if password_tries >= MAX_PASSWORD_TRIES {
                let reason = inline_alert
                    .as_deref()
                    .map(|a| format!("密码提交多次未通过：{a}"))
                    .unwrap_or_else(|| "密码页多次提交后未进入下一步，请查看错误截图排查".to_string());
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "auth_failed",
                    reason,
                    Some(&state),
                    None,
                )
                .await);
            }
            let step_key = format!("password:{}", sanitize_url_str(&state.url));
            if can_act(&mut attempts, step_key.clone()) {
                let selectors: &[&str] = if state.fields.next {
                    &["input[name=\"new-password\"]"]
                } else {
                    &["input[name=\"current-password\"]", "input[type=\"password\"]"]
                };
                let filled = eval_json::<bool>(&window, &fill_script(selectors, &req.password))
                    .await
                    .unwrap_or(false);
                if filled {
                    cancellable_sleep(FILL_TO_CLICK_DELAY, &mut req.cancel_rx)
                        .await
                        .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                    let clicked = eval_json::<String>(
                        &window,
                        &click_script(&["继续", "Continue", "Next", "下一步"], None),
                    )
                    .await
                    .unwrap_or_default();
                    log_line!(
                        "[auto-login] [{masked}] 填写密码 filled={filled} clicked={clicked:?} ready={}",
                        state.ready_state
                    );
                    if !clicked.is_empty() {
                        password_tries += 1;
                        report("password", "已填写密码");
                        cancellable_sleep(Duration::from_millis(1200), &mut req.cancel_rx)
                            .await
                            .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                        continue;
                    }
                    attempts.remove(&step_key);
                }
            }
            if fingerprint_since.elapsed() >= KNOWN_FORM_STALL_TIMEOUT {
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "page_stalled",
                    inline_alert
                        .map(|a| format!("密码页面停滞：{a}"))
                        .unwrap_or_else(|| "密码页面长时间未推进，请查看错误截图排查".to_string()),
                    Some(&state),
                    None,
                )
                .await);
            }
            cancellable_sleep(Duration::from_millis(600), &mut req.cancel_rx)
                .await
                .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
            continue;
        }

        if state.fields.code {
            let is_totp = re_totp_page().is_match(&text) || re_totp_page().is_match(&state.url);
            if is_totp {
                let totp_rejected = inline_alert
                    .as_deref()
                    .is_some_and(|a| re_invalid_code().is_match(a))
                    || (totp_tries > 0 && re_invalid_code().is_match(&state.text));
                if totp_tries >= MAX_TOTP_TRIES {
                    let detail = inline_alert
                        .map(|a| format!("（{a}）"))
                        .unwrap_or_default();
                    return Err(fail_with_capture(
                        &app,
                        &window,
                        &req.email,
                        "two_factor",
                        format!("2FA 验证码多次无效，请检查密钥账号串中的 2FA 密钥或本机时间{detail}"),
                        Some(&state),
                        None,
                    )
                    .await);
                }
                // 避免在 30 秒边界前发送即将过期的 TOTP 验证码；若上个码已被拒则等下个周期再试
                let current_ms = Utc::now().timestamp_millis().max(0) as u64;
                let remaining = totp_remaining_ms(current_ms, 30);
                let current_code = totp_code(&req.totp_secret, current_ms, 6, 30)
                    .map_err(BrowserRunError::from)?;
                if remaining < 6_000 || (totp_rejected && current_code == last_totp_code) {
                    report(
                        "totp",
                        if totp_rejected {
                            "2FA 验证码未通过，等待下一周期重试"
                        } else {
                            "等待下一周期 2FA 验证码"
                        },
                    );
                    fingerprint_since = Instant::now();
                    cancellable_sleep(Duration::from_millis(remaining + 600), &mut req.cancel_rx)
                        .await
                        .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                }
                let code_ms = Utc::now().timestamp_millis().max(0) as u64;
                let code = totp_code(&req.totp_secret, code_ms, 6, 30)
                    .map_err(BrowserRunError::from)?;
                let step_key = format!("totp:{}:{code}", sanitize_url_str(&state.url));
                if can_act(&mut attempts, step_key.clone()) {
                    let filled = eval_json::<bool>(
                        &window,
                        &fill_script(
                            &["input[name=\"code\"]", "input[autocomplete=\"one-time-code\"]"],
                            &code,
                        ),
                    )
                    .await
                    .unwrap_or(false);
                    if filled {
                        cancellable_sleep(FILL_TO_CLICK_DELAY, &mut req.cancel_rx)
                            .await
                            .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                        let clicked = eval_json::<String>(
                            &window,
                            &click_script(
                                &["继续", "Continue", "Verify", "验证"],
                                Some("intent"),
                            ),
                        )
                        .await
                        .unwrap_or_default();
                        log_line!(
                            "[auto-login] [{masked}] 填写 2FA filled={filled} clicked={clicked:?}"
                        );
                        if !clicked.is_empty() {
                            totp_tries += 1;
                            last_totp_code = code.clone();
                            let prefix: String = code.chars().take(2).collect();
                            report("totp", &format!("已填写 2FA 验证码 {prefix}****"));
                            tokio::select! {
                                _ = callback_notify.notified() => {},
                                res = cancellable_sleep(Duration::from_millis(2500), &mut req.cancel_rx) => {
                                    res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                                }
                            }
                            continue;
                        }
                        attempts.remove(&step_key);
                    }
                }
                if fingerprint_since.elapsed() >= KNOWN_FORM_STALL_TIMEOUT {
                    return Err(fail_with_capture(
                        &app,
                        &window,
                        &req.email,
                        "two_factor",
                        inline_alert
                            .map(|a| format!("2FA 验证页面停滞：{a}"))
                            .unwrap_or_else(|| "2FA 验证页面长时间未推进，请查看错误截图排查".to_string()),
                        Some(&state),
                        None,
                    )
                    .await);
                }
                cancellable_sleep(Duration::from_millis(600), &mut req.cancel_rx)
                    .await
                    .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                continue;
            }

            // 邮箱验证码流程：先轮询接码网址，缺失或超时后交由前端补录链接或 6 位验证码
            if mail_tries >= MAX_MAIL_TRIES {
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "email_code",
                    "邮箱验证码多次无效，请在接码网址确认最新验证码".to_string(),
                    Some(&state),
                    None,
                )
                .await);
            }
            let code = if !pickup_url.is_empty() {
                report("email-code", "正在从接码网址获取邮箱验证码");
                match fetch_email_code(
                    &req.http_client,
                    &pickup_url,
                    Duration::from_secs(20),
                    Duration::from_secs(3),
                    &mut req.cancel_rx,
                    || report("email-code", "接码网址暂未出现验证码，持续刷新中"),
                )
                .await
                {
                    Ok(code) => code,
                    Err(_) if *req.cancel_rx.borrow() => {
                        return Err(BrowserRunError::new("已取消").with_hint("cancelled"));
                    }
                    Err(_) => {
                        report("email-code", "接码网址未出现验证码，等待补充链接或验证码");
                        match prompt_email_code(
                            &req.email,
                            &req.http_client,
                            &req.callbacks,
                            &mut pickup_url,
                            "接码网址未出现验证码",
                            &mut req.cancel_rx,
                        )
                        .await
                        {
                            Ok(code) => code,
                            Err(msg) if msg.contains("已取消") => {
                                return Err(BrowserRunError::new(msg).with_hint("cancelled"));
                            }
                            Err(msg) => {
                                return Err(fail_with_capture(
                                    &app,
                                    &window,
                                    &req.email,
                                    "email_code",
                                    msg,
                                    Some(&state),
                                    None,
                                )
                                .await);
                            }
                        }
                    }
                }
            } else {
                report("email-code", "需要邮箱验证码，等待补充链接或验证码");
                match prompt_email_code(
                    &req.email,
                    &req.http_client,
                    &req.callbacks,
                    &mut pickup_url,
                    "需要邮箱验证码",
                    &mut req.cancel_rx,
                )
                .await
                {
                    Ok(code) => code,
                    Err(msg) if msg.contains("已取消") => {
                        return Err(BrowserRunError::new(msg).with_hint("cancelled"));
                    }
                    Err(msg) => {
                        return Err(fail_with_capture(
                            &app,
                            &window,
                            &req.email,
                            "email_code",
                            msg,
                            Some(&state),
                            None,
                        )
                        .await);
                    }
                }
            };

            let _ = eval_json::<bool>(
                &window,
                &fill_script(
                    &["input[name=\"code\"]", "input[autocomplete=\"one-time-code\"]"],
                    &code,
                ),
            )
            .await;
            cancellable_sleep(FILL_TO_CLICK_DELAY, &mut req.cancel_rx)
                .await
                .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
            let _ = eval_json::<String>(
                &window,
                &click_script(&["继续", "Continue", "Next", "下一步"], None),
            )
            .await;
            mail_tries += 1;
            fingerprint_since = Instant::now();
            let prefix: String = code.chars().take(2).collect();
            report("email-code", &format!("已填写邮箱验证码 {prefix}****"));
            cancellable_sleep(Duration::from_millis(2500), &mut req.cancel_rx)
                .await
                .map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
            continue;
        }

        if state.cf {
            fingerprint_since = Instant::now();
            report(
                "cloudflare",
                "检测到人机验证，请在打开的登录窗口中手动完成确认",
            );
            tokio::select! {
                _ = callback_notify.notified() => {},
                res = cancellable_sleep(Duration::from_millis(1800), &mut req.cancel_rx) => {
                    res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                }
            }
            continue;
        }

        // 授权确认页自动点击同意/继续（仅在非错误页且未超出点击上限时触发，避免误点循环）
        if !page_looks_like_unclassified_error(&state)
            && state.other_inputs == 0
            && consent_tries < MAX_CONSENT_TRIES
            && can_act(&mut attempts, format!("consent:{}", sanitize_url_str(&state.url)))
        {
            if let Some(clicked) = eval_json::<String>(
                &window,
                &click_script(
                    &[
                        "允许", "授权", "同意", "Allow", "Authorize", "Approve", "Continue",
                        "继续",
                    ],
                    None,
                ),
            )
            .await
            .filter(|label| !label.is_empty())
            {
                consent_tries += 1;
                log_line!("[auto-login] [{masked}] 授权确认页已点击 {clicked:?}");
                report("consent", &format!("已确认授权（{clicked}）"));
                tokio::select! {
                    _ = callback_notify.notified() => {},
                    res = cancellable_sleep(Duration::from_millis(1500), &mut req.cancel_rx) => {
                        res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
                    }
                }
                continue;
            }
        }

        // 第 3 层终极兜底：通用未知页面停滞看门狗（绝不傻等几分钟）
        let stalled = fingerprint_since.elapsed();
        let heading = state.primary_heading();
        if page_looks_like_unclassified_error(&state) {
            if stalled >= UNKNOWN_ERROR_STALL_TIMEOUT {
                let excerpt = extract_readable_error_excerpt(&state);
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "page_error",
                    format!("登录页面出现未识别错误（{heading}）：{excerpt}"),
                    Some(&state),
                    None,
                )
                .await);
            }
        } else if state.other_inputs > 0 {
            if !stall_warned && stalled >= UNKNOWN_INPUT_WARN_AFTER {
                stall_warned = true;
                log_line!(
                    "[auto-login] [{masked}] 页面停留在含未知输入框步骤 heading={heading:?} inputs={} url={} buttons={:?}",
                    state.other_inputs,
                    sanitize_url_str(&state.url),
                    state.buttons
                );
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
                report(
                    "manual",
                    &format!("检测到需人工确认的页面「{heading}」，请在打开的登录窗口中手动处理"),
                );
            }
            if stalled >= UNKNOWN_INPUT_STALL_TIMEOUT {
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "page_stalled",
                    format!("页面停留在需人工确认步骤「{heading}」超时，已保存错误截图供排查"),
                    Some(&state),
                    None,
                )
                .await);
            }
        } else {
            if !stall_warned && stalled >= UNKNOWN_STATIC_WARN_AFTER {
                stall_warned = true;
                log_line!(
                    "[auto-login] [{masked}] 页面停滞观察 heading={heading:?} url={} buttons={:?} text_head={:?}",
                    sanitize_url_str(&state.url),
                    state.buttons.iter().take(8).collect::<Vec<_>>(),
                    state.text.chars().take(160).collect::<String>()
                );
                let _ = window.unminimize();
                let _ = window.show();
                report(
                    "stalled",
                    &format!("页面停留在「{heading}」，正在等待响应或自动超时截图…"),
                );
            }
            if stalled >= UNKNOWN_STATIC_STALL_TIMEOUT {
                let excerpt = extract_readable_error_excerpt(&state);
                return Err(fail_with_capture(
                    &app,
                    &window,
                    &req.email,
                    "page_stalled",
                    format!("登录流程在未知页面「{heading}」停滞超时（已保存截图）：{excerpt}"),
                    Some(&state),
                    None,
                )
                .await);
            }
        }

        tokio::select! {
            _ = callback_notify.notified() => {},
            _ = load_notify.notified() => {},
            res = cancellable_sleep(Duration::from_millis(700), &mut req.cancel_rx) => {
                res.map_err(|msg| BrowserRunError::new(msg).with_hint("cancelled"))?;
            }
        }
    }

    Err(fail_with_capture(
        &app,
        &window,
        &req.email,
        "network",
        "登录总时长超时：请查看错误截图，或检查网络代理及是否需要人工验证".to_string(),
        last_observed.as_ref(),
        Some("reason=step_timeout".to_string()),
    )
    .await)
}

pub(super) async fn prompt_email_code(
    email: &str,
    http_client: &reqwest::Client,
    callbacks: &BrowserRunCallbacks,
    pickup_url: &mut String,
    reason: &str,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<String, String> {
    let answer = (callbacks.request_email_code)(EmailCodePrompt {
        email: email.to_string(),
        has_pickup_url: !pickup_url.is_empty(),
        reason: reason.to_string(),
    })
    .await?;

    if !answer.url.trim().is_empty() {
        *pickup_url = answer.url.trim().to_string();
        (callbacks.on_pickup_url_update)(pickup_url.clone());
    }
    if !answer.code.trim().is_empty() {
        return Ok(answer.code.trim().to_string());
    }
    if !pickup_url.is_empty() {
        (callbacks.on_progress)("email-code", "正在等待补充的接码网址出现验证码");
        return fetch_email_code(
            http_client,
            pickup_url,
            Duration::from_secs(180),
            Duration::from_secs(4),
            cancel_rx,
            || {
                (callbacks.on_progress)(
                    "email-code",
                    "补充的接码网址暂未出现验证码，持续刷新中",
                );
            },
        )
        .await;
    }
    Err("未提供邮箱验证码".to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        ObservedDiagnostics, ObservedFields, ObservedPage, PageErrorAction, detect_page_error,
        extract_callback_error, page_looks_like_unclassified_error, resolve_initial_auth_url,
        sanitize_url,
    };
    use url::Url;

    #[test]
    fn unwraps_desktop_auth_to_direct_openai_authorize_url() {
        let inner = "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_test&state=secret_state";
        let mut wrapped = Url::parse("https://chatgpt.com/codex/desktop-auth").unwrap();
        wrapped
            .query_pairs_mut()
            .append_pair("authorize_url", inner)
            .append_pair("codex_streamlined_login", "true");

        let resolved = resolve_initial_auth_url(&wrapped);
        assert_eq!(resolved.scheme(), "https");
        assert_eq!(resolved.host_str(), Some("auth.openai.com"));
        assert_eq!(resolved.path(), "/oauth/authorize");
        assert!(resolved
            .query_pairs()
            .any(|(k, v)| k == "screen_hint" && v == "login_or_signup"));
    }

    #[test]
    fn keeps_non_openai_or_local_urls_unchanged_and_sanitizes_queries() {
        let local = Url::parse("http://127.0.0.1:19000/oauth/authorize?code=abc&state=xyz").unwrap();
        assert_eq!(resolve_initial_auth_url(&local), local);
        assert_eq!(sanitize_url(&local), "http://127.0.0.1/oauth/authorize");

        let untrusted = Url::parse(
            "https://chatgpt.com/codex/desktop-auth?authorize_url=https%3A%2F%2Fevil.example%2Fauth",
        )
        .unwrap();
        assert_eq!(resolve_initial_auth_url(&untrusted), untrusted);
    }

    #[test]
    fn detects_real_openai_account_deactivated_auth_error_page_immediately() {
        let page = ObservedPage {
            url: "https://auth.openai.com/error?error=account_deactivated".to_string(),
            ready_state: "complete".to_string(),
            title: "OpenAI".to_string(),
            headings: vec!["身份验证错误".to_string()],
            text: "身份验证错误 你没有账户，因为该账户已被删除或停用。如果你认为这是错误，请通过我们的帮助中心 help.openai.com 联系我们。 重试 诊断信息 Auth login details request_id: 549c46f4-1700-48ee-870f-44afbe40f136 error_code: account_deactivated 复制诊断信息".to_string(),
            buttons: vec!["重试".to_string(), "复制诊断信息".to_string()],
            has_retry_btn: true,
            has_copy_diag_btn: true,
            diagnostics: ObservedDiagnostics {
                error_code: "account_deactivated".to_string(),
                request_id: "549c46f4-1700-48ee-870f-44afbe40f136".to_string(),
                url_error: "account_deactivated".to_string(),
                url_error_description: String::new(),
            },
            ..ObservedPage::default()
        };

        let detected = detect_page_error(&page).expect("应立即识别停用账户错误页");
        assert_eq!(detected.error_code, "banned");
        assert_eq!(detected.action, PageErrorAction::FailImmediately);
        assert!(detected.message.contains("account_deactivated"));
        assert!(detected.diagnostic_summary.contains("request_id=549c46f4-1700-48ee-870f-44afbe40f136"));
    }

    #[test]
    fn detects_chinese_deactivated_text_even_without_error_code() {
        let page = ObservedPage {
            url: "https://auth.openai.com/log-in".to_string(),
            ready_state: "complete".to_string(),
            headings: vec!["身份验证错误".to_string()],
            text: "身份验证错误 你没有账户，因为该账户已被删除或停用。".to_string(),
            ..ObservedPage::default()
        };
        let detected = detect_page_error(&page).unwrap();
        assert_eq!(detected.error_code, "banned");
        assert_eq!(detected.action, PageErrorAction::FailImmediately);
    }

    #[test]
    fn distinguishes_retryable_auth_error_from_fatal_and_ignores_normal_login_form() {
        let generic_with_retry = ObservedPage {
            url: "https://auth.openai.com/error".to_string(),
            ready_state: "complete".to_string(),
            headings: vec!["身份验证错误".to_string()],
            text: "身份验证错误 Auth login details request_id: abc-123456 error_code: internal_error".to_string(),
            buttons: vec!["重试".to_string(), "复制诊断信息".to_string()],
            has_retry_btn: true,
            has_copy_diag_btn: true,
            diagnostics: ObservedDiagnostics {
                error_code: "internal_error".to_string(),
                request_id: "abc-123456".to_string(),
                ..ObservedDiagnostics::default()
            },
            ..ObservedPage::default()
        };
        let detected = detect_page_error(&generic_with_retry).unwrap();
        assert_eq!(detected.error_code, "page_error");
        assert_eq!(
            detected.action,
            PageErrorAction::RetryThenFail {
                max_retries: 1,
                reload_initial_url: false,
                is_rate_limit: false
            }
        );

        let normal_login = ObservedPage {
            url: "https://auth.openai.com/log-in-or-create-account".to_string(),
            ready_state: "complete".to_string(),
            title: "Log in".to_string(),
            headings: vec!["Welcome back".to_string()],
            text: "Welcome back Email address Continue".to_string(),
            buttons: vec!["Continue".to_string()],
            fields: ObservedFields {
                email: true,
                ..ObservedFields::default()
            },
            ..ObservedPage::default()
        };
        assert!(detect_page_error(&normal_login).is_none());
        assert!(!page_looks_like_unclassified_error(&normal_login));
    }

    #[test]
    fn extracts_oauth_callback_error_params_safely() {
        let err = extract_callback_error(
            "http://localhost:1455/auth/callback?error=access_denied&error_description=User+denied&state=secret",
        )
        .unwrap();
        assert_eq!(err.0, "access_denied");
        assert_eq!(err.1.as_deref(), Some("User denied"));
        assert!(extract_callback_error("http://localhost:1455/auth/callback?code=ok&state=s").is_none());
    }
}
