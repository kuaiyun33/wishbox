//! 自动登录批量队列、并发调度、邮箱验证码补录与后台自动重授权引擎。
//!
//! 令牌交换后直接写入 Wishbox 原生账号库（`upsert_auth_profile_in_store`），
//! 立即触发额度探测并按需加入 Wishbox Codex 服务账号池，完全不依赖 Cockpit Tools。

use super::broker::{ExchangedTokens, OAuthBroker, OAuthEndpoints, exchange_code};
use super::browser::{
    BrowserRunCallbacks, BrowserRunError, BrowserRunRequest, EmailCodeAnswer, EmailCodePrompt,
    LoginBrowserDriver,
};
use super::core::{
    BatchDuplicate, BatchParseError, classify_auth_error_with_hint, normalize_pickup_url,
    parse_batch, parse_credential,
};
use super::secrets::{
    AutoLoginSettings, AutoLoginSettingsPatch, LoginSecretsStore, SavedLoginRow, validate_settings,
};
use crate::accounts::{
    AccountProfileView, ProxySettings, build_probe_client, decode_jwt_claims,
    extract_account_id_from_claims, now_string, refresh_error_requires_relogin,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

const PENDING_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const SUCCESS_GRACE_MS: i64 = 60 * 60 * 1000;
const MAX_JOB_HISTORY: usize = 200;
const SNAPSHOT_JOB_LIMIT: usize = 40;

/// 自动登录成功后的账号摘要（展示在任务列表中）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutoLoginAccountSummary {
    pub(crate) profile_id: String,
    /// 本次是否在本机首次写入该 OAuth 账号，仅供后端判断首次登录。
    #[serde(skip)]
    pub(crate) is_new_account: bool,
    pub(crate) email: String,
    pub(crate) plan: String,
    pub(crate) hourly_remaining: Option<u32>,
    pub(crate) weekly_remaining: Option<u32>,
    pub(crate) joined_api_pool: bool,
}

/// 单个自动登录任务状态（不包含密码或 2FA 密钥）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutoLoginJob {
    pub(crate) id: String,
    pub(crate) email: String,
    pub(crate) reason: String,
    pub(crate) status: String,
    pub(crate) phase: String,
    pub(crate) message: String,
    pub(crate) error: Option<String>,
    pub(crate) error_code: Option<String>,
    #[serde(default)]
    pub(crate) screenshot_path: Option<String>,
    #[serde(default)]
    pub(crate) diagnostic_summary: Option<String>,
    pub(crate) account: Option<AutoLoginAccountSummary>,
    /// 成功时确定是否展示手动更换 2FA 的提醒，之后切换设置不回溯历史任务。
    #[serde(default)]
    pub(crate) twofa_reminder: bool,
    /// 任务入队时间（Unix 毫秒）。
    pub(crate) queued_at: i64,
    pub(crate) started_at: Option<i64>,
    pub(crate) finished_at: Option<i64>,
}

/// 等待人工补录的邮箱验证码请求
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingEmailRequest {
    pub(crate) job_id: String,
    pub(crate) email: String,
    pub(crate) has_pickup_url: bool,
    pub(crate) reason: String,
    pub(crate) requested_at: i64,
}

/// 推送给前端的自动登录整体状态快照
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutoLoginState {
    pub(crate) running: bool,
    pub(crate) settings: AutoLoginSettings,
    pub(crate) jobs: Vec<AutoLoginJob>,
    pub(crate) pending: Vec<PendingEmailRequest>,
}

/// 批量提交后的保存与排队统计
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutoLoginBatchResult {
    pub(crate) saved: usize,
    pub(crate) queued: usize,
    pub(crate) errors: Vec<BatchParseError>,
    pub(crate) duplicates: Vec<BatchDuplicate>,
}

/// 宿主环境适配接口：隔离 Tauri / Wishbox 账号库写入，便于单测和真实运行共用同一套引擎
pub(crate) trait AutoLoginHost: Send + Sync {
    fn proxy_settings(&self) -> ProxySettings;
    fn gateway_port(&self) -> Option<u16>;
    fn candidate_ports(&self) -> Vec<u16> {
        vec![1455, 1457]
    }
    fn oauth_endpoints(&self, stable_id: String) -> OAuthEndpoints {
        OAuthEndpoints {
            stable_id,
            ..OAuthEndpoints::default()
        }
    }
    fn session_timeout(&self) -> Duration {
        Duration::from_secs(10 * 60)
    }
    fn exchange_tokens(
        &self,
        client: reqwest::Client,
        token_endpoint: String,
        code: String,
        verifier: String,
        redirect_uri: String,
    ) -> Pin<Box<dyn Future<Output = Result<ExchangedTokens, String>> + Send>> {
        Box::pin(async move {
            exchange_code(&client, &token_endpoint, &code, &verifier, &redirect_uri).await
        })
    }
    fn save_exchanged_account(
        &self,
        tokens: ExchangedTokens,
        join_api_pool: bool,
        reason: String,
    ) -> Pin<Box<dyn Future<Output = Result<AutoLoginAccountSummary, String>> + Send>>;
    fn publish_state(&self, state: AutoLoginState);
    fn notify_pending(&self, request: PendingEmailRequest);
    fn notify_reauth_failure(&self, email: &str, error_code: &str, error: &str);
    fn close_all_windows(&self);
}

#[derive(Debug, Clone)]
struct QueuedTask {
    job_id: String,
    email: String,
    credential: String,
    reason: String,
    join_api_pool: bool,
    window_slot: usize,
}

struct ManagerInner {
    settings: AutoLoginSettings,
    jobs: Vec<AutoLoginJob>,
    queue: VecDeque<QueuedTask>,
    active: usize,
    next_slot: usize,
    pending: Vec<PendingEmailRequest>,
    waiters: HashMap<String, oneshot::Sender<Result<EmailCodeAnswer, String>>>,
    cancels: HashMap<String, watch::Sender<bool>>,
    broker: Option<Arc<OAuthBroker>>,
    cancelled: bool,
}

/// 线程安全、支持并发与取消的自动登录核心管理器
pub(crate) struct AutoLoginManager {
    secrets: Arc<Mutex<LoginSecretsStore>>,
    host: Arc<dyn AutoLoginHost>,
    browser: Arc<dyn LoginBrowserDriver>,
    inner: Mutex<ManagerInner>,
    broker_lock: tokio::sync::Mutex<()>,
}

impl AutoLoginManager {
    pub(crate) fn new(
        secrets: Arc<Mutex<LoginSecretsStore>>,
        host: Arc<dyn AutoLoginHost>,
        browser: Arc<dyn LoginBrowserDriver>,
    ) -> Arc<Self> {
        let settings = secrets
            .lock()
            .map(|store| store.load_settings())
            .unwrap_or_default();
        Arc::new(Self {
            secrets,
            host,
            browser,
            inner: Mutex::new(ManagerInner {
                settings,
                jobs: Vec::new(),
                queue: VecDeque::new(),
                active: 0,
                next_slot: 0,
                pending: Vec::new(),
                waiters: HashMap::new(),
                cancels: HashMap::new(),
                broker: None,
                cancelled: false,
            }),
            broker_lock: tokio::sync::Mutex::new(()),
        })
    }

    pub(crate) fn state(&self) -> AutoLoginState {
        let Ok(guard) = self.inner.lock() else {
            return AutoLoginState {
                running: false,
                settings: AutoLoginSettings::default(),
                jobs: Vec::new(),
                pending: Vec::new(),
            };
        };
        snapshot_from(&guard)
    }

    fn publish(&self) {
        let snapshot = self.state();
        self.host.publish_state(snapshot);
    }

    pub(crate) fn saved_list(&self) -> Result<Vec<SavedLoginRow>, String> {
        let guard = self
            .secrets
            .lock()
            .map_err(|_| "自动登录密钥库锁已损坏".to_string())?;
        guard.list()
    }

    pub(crate) fn save_settings(&self, patch: AutoLoginSettingsPatch) -> Result<AutoLoginState, String> {
        let merged = {
            let guard = self
                .inner
                .lock()
                .map_err(|_| "自动登录状态锁已损坏".to_string())?;
            AutoLoginSettings {
                auto_reauth: patch.auto_reauth.unwrap_or(guard.settings.auto_reauth),
                concurrency: patch.concurrency.unwrap_or(guard.settings.concurrency),
                cooldown_minutes: patch
                    .cooldown_minutes
                    .unwrap_or(guard.settings.cooldown_minutes),
                retry_limit: patch.retry_limit.unwrap_or(guard.settings.retry_limit),
                join_api_pool: patch.join_api_pool.unwrap_or(guard.settings.join_api_pool),
                remind_twofa_on_first_login: patch
                    .remind_twofa_on_first_login
                    .unwrap_or(guard.settings.remind_twofa_on_first_login),
            }
        };
        let validated = validate_settings(merged)?;
        {
            let store = self
                .secrets
                .lock()
                .map_err(|_| "自动登录密钥库锁已损坏".to_string())?;
            store.save_settings(&validated)?;
        }
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "自动登录状态锁已损坏".to_string())?;
            guard.settings = validated;
        }
        self.publish();
        Ok(self.state())
    }

    pub(crate) fn has_active(&self, email: &str) -> bool {
        let Ok(guard) = self.inner.lock() else {
            return false;
        };
        has_active_locked(&guard, email)
    }

    pub(crate) fn remove_saved(&self, email: &str) -> Result<Vec<SavedLoginRow>, String> {
        if self.has_active(email) {
            return Err("该账号正在登录，请先取消后再删除".to_string());
        }
        let store = self
            .secrets
            .lock()
            .map_err(|_| "自动登录密钥库锁已损坏".to_string())?;
        store.remove(email)?;
        store.list()
    }

    pub(crate) fn set_saved_enabled(
        &self,
        email: &str,
        enabled: bool,
    ) -> Result<Vec<SavedLoginRow>, String> {
        let store = self
            .secrets
            .lock()
            .map_err(|_| "自动登录密钥库锁已损坏".to_string())?;
        store.set_enabled(email, enabled)?;
        store.list()
    }

    /// 仅写入本机密钥库，不创建登录任务
    pub(crate) fn save_batch(&self, text: &str) -> Result<AutoLoginBatchResult, String> {
        let batch = parse_batch(text)?;
        self.secrets
            .lock()
            .map_err(|_| "自动登录密钥库锁已损坏".to_string())?
            .save_batch(&batch.items, Utc::now().timestamp_millis())?;
        Ok(AutoLoginBatchResult {
            saved: batch.items.len(),
            queued: 0,
            errors: batch.errors,
            duplicates: batch.duplicates,
        })
    }

    /// 批量解析密钥账号串、按需加密保存并加入并发登录队列
    pub(crate) fn start_batch(
        self: &Arc<Self>,
        text: &str,
        save: bool,
        join_api_pool: Option<bool>,
    ) -> Result<AutoLoginBatchResult, String> {
        let batch = parse_batch(text)?;
        let default_join = self.state().settings.join_api_pool;
        let join_pool = join_api_pool.unwrap_or(default_join);
        let now_ms = Utc::now().timestamp_millis();

        let mut duplicates = batch.duplicates;
        let saved = if save { batch.items.len() } else { 0 };
        let mut queued = 0usize;

        for item in batch.items {
            if save {
                let store = self
                    .secrets
                    .lock()
                    .map_err(|_| "自动登录密钥库锁已损坏".to_string())?;
                store.upsert(&item.text, now_ms)?;
            }
            if self.enqueue(
                item.parsed.email.clone(),
                item.text,
                "manual".to_string(),
                join_pool,
            ) {
                queued += 1;
            } else {
                duplicates.push(BatchDuplicate {
                    index: item.index,
                    email: item.parsed.email,
                });
            }
        }
        Ok(AutoLoginBatchResult {
            saved,
            queued,
            errors: batch.errors,
            duplicates,
        })
    }

    /// 使用已存密钥串立即手动登录
    pub(crate) fn start_saved(
        self: &Arc<Self>,
        email: &str,
        join_api_pool: Option<bool>,
    ) -> Result<AutoLoginState, String> {
        let credential = {
            let store = self
                .secrets
                .lock()
                .map_err(|_| "自动登录密钥库锁已损坏".to_string())?;
            store.get(email)?
        };
        let parsed = parse_credential(&credential)?;
        let join_pool = join_api_pool.unwrap_or_else(|| self.state().settings.join_api_pool);
        if !self.enqueue(parsed.email, credential, "manual".to_string(), join_pool) {
            return Err("该账号已在登录队列中".to_string());
        }
        Ok(self.state())
    }

    /// 使用已存密钥串执行重新授权
    pub(crate) fn reauth(self: &Arc<Self>, email: &str) -> Result<AutoLoginState, String> {
        let credential = {
            let store = self
                .secrets
                .lock()
                .map_err(|_| "自动登录密钥库锁已损坏".to_string())?;
            store.get(email)?
        };
        let parsed = parse_credential(&credential)?;
        if !self.enqueue(parsed.email, credential, "reauth".to_string(), false) {
            return Err("该账号已在登录队列中".to_string());
        }
        Ok(self.state())
    }

    /// 扫描需要自动重授权的账号：仅针对明确的 OAuth 授权失效，绝不对普通额度 401 循环重登
    pub(crate) fn scan_profiles(self: &Arc<Self>, profiles: &[AccountProfileView]) -> usize {
        self.scan_profiles_at(profiles, Utc::now().timestamp_millis())
    }

    pub(crate) fn scan_profiles_at(
        self: &Arc<Self>,
        profiles: &[AccountProfileView],
        now_ms: i64,
    ) -> usize {
        let settings = self.state().settings;
        if !settings.auto_reauth {
            return 0;
        }
        let saved_rows = match self.saved_list() {
            Ok(rows) => rows,
            Err(_) => return 0,
        };
        let stored_map: HashMap<String, SavedLoginRow> = saved_rows
            .into_iter()
            .map(|row| (row.email.to_ascii_lowercase(), row))
            .collect();

        let grace_ms = SUCCESS_GRACE_MS.max(i64::from(settings.cooldown_minutes) * 60_000);
        let mut queued = 0usize;

        for profile in profiles {
            if !profile_lost_oauth_authorization(profile, now_ms) {
                continue;
            }
            let Some(email) = profile
                .summary
                .email
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            else {
                continue;
            };
            let Some(row) = stored_map.get(&email.to_ascii_lowercase()) else {
                continue;
            };
            if !row.enabled {
                continue;
            }
            if row.fail_count >= settings.retry_limit {
                continue;
            }
            if row
                .next_attempt_at
                .is_some_and(|next_at| next_at > now_ms)
            {
                continue;
            }
            if row
                .last_login_at
                .is_some_and(|last_at| now_ms.saturating_sub(last_at) < grace_ms)
            {
                continue;
            }
            if self.has_active(&row.email) {
                continue;
            }
            let credential = match self.secrets.lock().ok().and_then(|s| s.get(&row.email).ok()) {
                Some(cred) => cred,
                None => continue,
            };
            if self.enqueue(row.email.clone(), credential, "reauth".to_string(), false) {
                queued += 1;
            }
        }
        queued
    }

    /// 响应等待中的邮箱验证码补录请求
    pub(crate) fn provide_email_code(
        &self,
        email: &str,
        url: Option<&str>,
        code: Option<&str>,
    ) -> Result<AutoLoginState, String> {
        let key = email.trim().to_ascii_lowercase();
        let clean_code = code.unwrap_or("").trim().to_string();
        let clean_url = normalize_pickup_url(url.unwrap_or(""))?;
        if clean_code.is_empty() && clean_url.is_empty() {
            return Err("请填写接码网址或验证码".to_string());
        }
        if !clean_code.is_empty()
            && (!(4..=8).contains(&clean_code.len())
                || !clean_code.chars().all(|ch| ch.is_ascii_digit()))
        {
            return Err("验证码应为 4–8 位数字".to_string());
        }

        let waiter = {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "自动登录状态锁已损坏".to_string())?;
            let Some(pos) = guard
                .pending
                .iter()
                .position(|item| item.email.to_ascii_lowercase() == key)
            else {
                return Err("没有等待验证码的账号".to_string());
            };
            let request = guard.pending.remove(pos);
            if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == request.job_id) {
                job.status = "running".to_string();
            }
            guard
                .waiters
                .remove(&request.job_id)
                .ok_or_else(|| "该验证码请求已失效".to_string())?
        };
        let _ = waiter.send(Ok(EmailCodeAnswer {
            code: clean_code,
            url: clean_url,
        }));
        self.publish();
        Ok(self.state())
    }

    /// 取消所有排队中和进行中的自动登录任务
    pub(crate) fn cancel_all(&self) -> AutoLoginState {
        let (waiters, cancels) = {
            let Ok(mut guard) = self.inner.lock() else {
                return self.state();
            };
            guard.cancelled = true;
            guard.queue.clear();
            let waiters: Vec<_> = guard.waiters.drain().map(|(_, tx)| tx).collect();
            let cancels: Vec<_> = guard.cancels.values().cloned().collect();
            guard.pending.clear();
            for job in &mut guard.jobs {
                if job.status == "queued" {
                    job.status = "failed".to_string();
                    job.phase = "failed".to_string();
                    job.message = "已取消".to_string();
                    job.error = Some("已取消".to_string());
                    job.error_code = Some("cancelled".to_string());
                    job.finished_at = Some(Utc::now().timestamp_millis());
                }
            }
            guard.cancelled = false;
            (waiters, cancels)
        };
        for tx in cancels {
            let _ = tx.send(true);
        }
        for tx in waiters {
            let _ = tx.send(Err("已取消".to_string()));
        }
        self.host.close_all_windows();
        self.publish();
        self.state()
    }

    /// 供共享 Codex 网关在 1455 端口透传 `/auth/callback`
    pub(crate) fn handle_gateway_callback(&self, raw_target: &str) -> Option<(u16, String)> {
        let broker = self
            .inner
            .lock()
            .ok()
            .and_then(|guard| guard.broker.clone())?;
        broker.accept_callback_url(raw_target)
    }

    /// 应用退出时彻底关闭队列与回调监听
    pub(crate) fn shutdown(&self) {
        self.cancel_all();
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(broker) = guard.broker.take() {
                broker.stop();
            }
        }
    }

    fn enqueue(
        self: &Arc<Self>,
        email: String,
        credential: String,
        reason: String,
        join_api_pool: bool,
    ) -> bool {
        {
            let Ok(mut guard) = self.inner.lock() else {
                return false;
            };
            if has_active_locked(&guard, &email) {
                return false;
            }
            let job_id = Uuid::new_v4().to_string();
            let window_slot = guard.next_slot;
            guard.next_slot = guard.next_slot.wrapping_add(1);
            guard.jobs.push(AutoLoginJob {
                id: job_id.clone(),
                email: email.clone(),
                reason: reason.clone(),
                status: "queued".to_string(),
                phase: "queued".to_string(),
                message: "排队中".to_string(),
                error: None,
                error_code: None,
                screenshot_path: None,
                diagnostic_summary: None,
                account: None,
                twofa_reminder: false,
                queued_at: Utc::now().timestamp_millis(),
                started_at: None,
                finished_at: None,
            });
            if guard.jobs.len() > MAX_JOB_HISTORY {
                let excess = guard.jobs.len() - MAX_JOB_HISTORY;
                guard.jobs.drain(0..excess);
            }
            guard.queue.push_back(QueuedTask {
                job_id,
                email,
                credential,
                reason,
                join_api_pool,
                window_slot,
            });
        }
        self.publish();
        self.pump();
        true
    }

    fn pump(self: &Arc<Self>) {
        let mut to_run = Vec::new();
        {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            if guard.cancelled {
                return;
            }
            let limit = guard.settings.concurrency.clamp(1, 5) as usize;
            while guard.active < limit {
                let Some(task) = guard.queue.pop_front() else {
                    break;
                };
                if guard
                    .jobs
                    .iter()
                    .find(|job| job.id == task.job_id)
                    .is_none_or(|job| job.status != "queued")
                {
                    continue;
                }
                guard.active += 1;
                to_run.push(task);
            }
        }
        for task in to_run {
            let manager = Arc::clone(self);
            tokio::spawn(async move {
                manager.execute_task(task).await;
                let should_pump = {
                    if let Ok(mut guard) = manager.inner.lock() {
                        guard.active = guard.active.saturating_sub(1);
                        !guard.cancelled
                    } else {
                        false
                    }
                };
                if should_pump {
                    manager.pump();
                }
                manager.publish();
            });
        }
    }

    async fn ensure_broker(&self) -> Result<Arc<OAuthBroker>, String> {
        let _guard = self.broker_lock.lock().await;
        let current_gateway_port = self.host.gateway_port();
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(existing) = &inner.broker {
                let stale_gateway =
                    existing.is_shared_gateway() && current_gateway_port != Some(existing.port());
                if !stale_gateway {
                    return Ok(Arc::clone(existing));
                }
                existing.stop();
                inner.broker = None;
            }
        }

        let stable_id = self
            .secrets
            .lock()
            .ok()
            .and_then(|store| store.ensure_stable_id().ok())
            .unwrap_or_default();
        let ports = self.host.candidate_ports();
        let endpoints = self.host.oauth_endpoints(stable_id);
        let timeout = self.host.session_timeout();
        let broker = OAuthBroker::start(&ports, current_gateway_port, endpoints, timeout).await?;
        if let Ok(mut inner) = self.inner.lock() {
            inner.broker = Some(Arc::clone(&broker));
        }
        Ok(broker)
    }

    fn update_job_phase(&self, job_id: &str, phase: &str, message: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == job_id) {
                job.phase = phase.to_string();
                job.message = message.to_string();
            }
        }
        self.publish();
    }

    async fn ask_email_code(
        self: &Arc<Self>,
        job_id: String,
        prompt: EmailCodePrompt,
    ) -> Result<EmailCodeAnswer, String> {
        let (tx, rx) = oneshot::channel();
        let request = PendingEmailRequest {
            job_id: job_id.clone(),
            email: prompt.email,
            has_pickup_url: prompt.has_pickup_url,
            reason: if prompt.reason.trim().is_empty() {
                "需要邮箱验证码".to_string()
            } else {
                prompt.reason
            },
            requested_at: Utc::now().timestamp_millis(),
        };
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "自动登录状态锁已损坏".to_string())?;
            if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == job_id) {
                job.status = "pending".to_string();
                job.phase = "email-code".to_string();
                job.message = request.reason.clone();
            }
            guard.pending.push(request.clone());
            guard.waiters.insert(job_id.clone(), tx);
        }
        self.publish();
        self.host.notify_pending(request);

        let result = tokio::time::timeout(PENDING_TIMEOUT, rx).await;
        match result {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("已取消".to_string()),
            Err(_) => {
                if let Ok(mut guard) = self.inner.lock() {
                    guard.waiters.remove(&job_id);
                    guard.pending.retain(|item| item.job_id != job_id);
                    if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == job_id) {
                        job.status = "running".to_string();
                    }
                }
                self.publish();
                Err("等待邮箱验证码超时，请补充接码链接或验证码后重试".to_string())
            }
        }
    }

    async fn execute_task(self: &Arc<Self>, task: QueuedTask) {
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        {
            if let Ok(mut guard) = self.inner.lock() {
                if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == task.job_id) {
                    job.status = "running".to_string();
                    job.phase = "parse".to_string();
                    job.message = "开始自动登录".to_string();
                    job.started_at = Some(Utc::now().timestamp_millis());
                }
                guard.cancels.insert(task.job_id.clone(), cancel_tx);
            }
        }
        self.publish();

        let outcome = self.run_task_body(&task, &mut cancel_rx).await;

        {
            if let Ok(mut guard) = self.inner.lock() {
                guard.cancels.remove(&task.job_id);
                guard.waiters.remove(&task.job_id);
                guard.pending.retain(|item| item.job_id != task.job_id);
            }
        }

        let now_ms = Utc::now().timestamp_millis();
        match outcome {
            Ok(account) => {
                // 密钥库与账号库可分别删除，任一处已有成功记录时均不重复提醒。
                let first_login = self.secrets.lock().is_ok_and(|store| {
                    store
                        .record_success(&task.email, Some(&account.profile_id), now_ms)
                        .unwrap_or(false)
                });
                let done_message = if account.joined_api_pool {
                    format!("已保存到随心百宝并加入 API 池：{}", account.email)
                } else {
                    format!("已保存到随心百宝：{}", account.email)
                };
                if let Ok(mut guard) = self.inner.lock() {
                    let remind = guard.settings.remind_twofa_on_first_login
                        && task.reason == "manual"
                        && first_login
                        && account.is_new_account
                        && task.email.eq_ignore_ascii_case(&account.email);
                    if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == task.job_id) {
                        job.status = "success".to_string();
                        job.twofa_reminder = remind;
                        job.phase = "done".to_string();
                        job.message = done_message;
                        job.error = None;
                        job.error_code = None;
                        job.screenshot_path = None;
                        job.diagnostic_summary = None;
                        job.account = Some(account);
                        job.finished_at = Some(now_ms);
                    }
                }
            }
            Err(error) => {
                let classified = classify_auth_error_with_hint(
                    error.error_code_hint.as_deref(),
                    &error.message,
                );
                let cooldown_ms = i64::from(self.state().settings.cooldown_minutes) * 60_000;
                if classified.code != "cancelled" {
                    if let Ok(store) = self.secrets.lock() {
                        let _ = store.record_failure(
                            &task.email,
                            classified.code,
                            &error.message,
                            error.screenshot_path.as_deref(),
                            now_ms,
                            cooldown_ms,
                        );
                    }
                }
                if let Ok(mut guard) = self.inner.lock() {
                    if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == task.job_id) {
                        job.status = "failed".to_string();
                        job.phase = "failed".to_string();
                        job.message = classified.label.to_string();
                        job.error = Some(error.message.clone());
                        job.error_code = Some(classified.code.to_string());
                        job.screenshot_path = error.screenshot_path.clone();
                        job.diagnostic_summary = error.diagnostic_summary.clone();
                        job.finished_at = Some(now_ms);
                    }
                }
                if task.reason == "reauth" && classified.code != "cancelled" {
                    self.host
                        .notify_reauth_failure(&task.email, classified.code, &error.message);
                }
            }
        }
        self.publish();
    }

    async fn run_task_body(
        self: &Arc<Self>,
        task: &QueuedTask,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<AutoLoginAccountSummary, BrowserRunError> {
        let raw_credential = if task.reason == "reauth" || task.credential.trim().is_empty() {
            let store = self
                .secrets
                .lock()
                .map_err(|_| BrowserRunError::from("自动登录密钥库锁已损坏"))?;
            store.get(&task.email).map_err(BrowserRunError::from)?
        } else {
            task.credential.clone()
        };
        let parsed = parse_credential(&raw_credential).map_err(BrowserRunError::from)?;
        self.update_job_phase(
            &task.job_id,
            "parse",
            &format!("已识别账号 {}", parsed.email),
        );

        let proxy = self.host.proxy_settings();
        let http_client = build_probe_client(&proxy).map_err(BrowserRunError::from)?;
        let broker = self.ensure_broker().await.map_err(BrowserRunError::from)?;
        let mut session = broker.create_session().map_err(BrowserRunError::from)?;
        let token_endpoint = {
            let stable_id = self
                .secrets
                .lock()
                .ok()
                .and_then(|s| s.ensure_stable_id().ok())
                .unwrap_or_default();
            self.host.oauth_endpoints(stable_id).token_endpoint
        };

        let progress_manager = Arc::clone(self);
        let progress_job_id = task.job_id.clone();
        let on_progress: Arc<dyn Fn(&str, &str) + Send + Sync> =
            Arc::new(move |phase, message| {
                progress_manager.update_job_phase(&progress_job_id, phase, message);
            });

        let prompt_manager = Arc::clone(self);
        let prompt_job_id = task.job_id.clone();
        let request_email_code: Arc<
            dyn Fn(
                    EmailCodePrompt,
                ) -> Pin<Box<dyn Future<Output = Result<EmailCodeAnswer, String>> + Send>>
                + Send
                + Sync,
        > = Arc::new(move |prompt| {
            let mgr = Arc::clone(&prompt_manager);
            let jid = prompt_job_id.clone();
            Box::pin(async move { mgr.ask_email_code(jid, prompt).await })
        });

        let pickup_manager = Arc::clone(self);
        let pickup_email = task.email.clone();
        let on_pickup_url_update: Arc<dyn Fn(String) + Send + Sync> =
            Arc::new(move |new_url| {
                if let Ok(store) = pickup_manager.secrets.lock() {
                    let _ =
                        store.update_pickup_url(&pickup_email, &new_url, Utc::now().timestamp_millis());
                }
                pickup_manager.publish();
            });

        self.update_job_phase(&task.job_id, "browser", "正在启动无痕登录窗口");
        let browser_result = self
            .browser
            .run(BrowserRunRequest {
                auth_url: session.auth_url.clone(),
                email: parsed.email.clone(),
                password: parsed.password,
                totp_secret: parsed.totp_secret,
                pickup_url: parsed.pickup_url,
                proxy,
                http_client: http_client.clone(),
                broker: Arc::clone(&broker),
                window_slot: task.window_slot,
                callbacks: BrowserRunCallbacks {
                    on_progress,
                    request_email_code,
                    on_pickup_url_update,
                },
                cancel_rx: cancel_rx.clone(),
            })
            .await;

        if let Err(err) = browser_result {
            session.cancel();
            return Err(err);
        }
        if let Ok(callback_url) = browser_result {
            if callback_url.contains("/auth/callback") {
                let _ = broker.accept_callback_url(&callback_url);
            }
        }

        self.update_job_phase(&task.job_id, "callback", "等待 OAuth 回调");
        let code = session
            .wait_for_code(cancel_rx)
            .await
            .map_err(BrowserRunError::from)?;

        self.update_job_phase(&task.job_id, "exchange", "正在交换 OAuth 令牌");
        let tokens = self
            .host
            .exchange_tokens(
                http_client,
                token_endpoint,
                code,
                session.verifier.clone(),
                session.redirect_uri.clone(),
            )
            .await
            .map_err(BrowserRunError::from)?;

        self.update_job_phase(&task.job_id, "import", "正在写入随心百宝账号库并探测额度");
        self.host
            .save_exchanged_account(tokens, task.join_api_pool, task.reason.clone())
            .await
            .map_err(BrowserRunError::from)
    }
}

/// 严格判定账号是否确实发生 OAuth 授权失效（避免因额度查询 401 或未确认订阅到期造成死循环重登）
pub(crate) fn profile_lost_oauth_authorization(
    profile: &AccountProfileView,
    now_ms: i64,
) -> bool {
    if !profile.enabled || profile.api_config.is_some() {
        return false;
    }
    if profile.usage.last_token_refresh_status.as_deref() == Some("relogin_required") {
        return true;
    }
    if profile
        .usage
        .last_token_refresh_error
        .as_deref()
        .is_some_and(refresh_error_requires_relogin)
    {
        return true;
    }
    let now_secs = now_ms / 1000;
    let access_expired = profile
        .summary
        .access_token_exp
        .is_some_and(|exp| exp <= now_secs);
    let refresh_failed = matches!(
        profile.usage.last_token_refresh_status.as_deref(),
        Some("error") | Some("relogin_required")
    );
    access_expired && refresh_failed
}

/// 将交换到的 OAuth 令牌封装为 Wishbox 标准的 ChatGPT `auth.json`
pub(crate) fn build_auth_json_from_tokens(tokens: &ExchangedTokens) -> Result<String, String> {
    let access_claims = decode_jwt_claims(&tokens.access_token);
    let account_id = access_claims
        .as_ref()
        .and_then(extract_account_id_from_claims);
    serde_json::to_string_pretty(&serde_json::json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": tokens.id_token,
            "access_token": tokens.access_token,
            "refresh_token": tokens.refresh_token,
            "account_id": account_id
        },
        "last_refresh": now_string()
    }))
    .map_err(|err| err.to_string())
}

fn has_active_locked(guard: &ManagerInner, email: &str) -> bool {
    let key = email.trim().to_ascii_lowercase();
    guard.jobs.iter().any(|job| {
        job.email.to_ascii_lowercase() == key
            && matches!(job.status.as_str(), "queued" | "running" | "pending")
    })
}

fn snapshot_from(guard: &ManagerInner) -> AutoLoginState {
    // 和列表显示的时间一致，先按完成、开始或入队时间排好，再截取快照。
    let mut jobs: Vec<_> = guard.jobs.iter().rev().collect();
    jobs.sort_by_key(|job| {
        std::cmp::Reverse(job.finished_at.or(job.started_at).unwrap_or(job.queued_at))
    });
    let mut pending: Vec<_> = guard.pending.iter().rev().cloned().collect();
    pending.sort_by_key(|request| std::cmp::Reverse(request.requested_at));
    AutoLoginState {
        running: guard.active > 0 || !guard.queue.is_empty() || !guard.pending.is_empty(),
        settings: guard.settings.clone(),
        jobs: jobs.into_iter().take(SNAPSHOT_JOB_LIMIT).cloned().collect(),
        pending,
    }
}
