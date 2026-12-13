//! 豆包媒体网关异常告警与单音轨提示音引擎：
//! - 监控豆包账号池、本地 HTTP 网关与火山方舟密钥池的异常状态与自动恢复；
//! - 5 类异常各自对应独立的 MCP 生成提示音（`resources/doubao-media/sounds/*.wav`）；
//! - 严格单实例（Latest-Wins）：同时最多仅存在 1 条活跃警告与 1 条正在播放的提示音，新异常会立即打断并替换旧提示音；
//! - 持久播报不自动超时；支持手动关闭、异常自动恢复时自动取消，以及打开/聚焦随心百宝窗口或工位窗口时自动关闭（免点击）。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use super::models::{
    ArkPoolState, DoubaoAccountEntry, DoubaoAccountPoolState, DoubaoAccountRecord, DoubaoMediaConfig,
    GatewayStatus,
};
use super::{runtime, store};

/// 前端监听的异常告警状态事件名。
pub(crate) const EVENT_ALERT: &str = "doubao-media://alert";
/// 文件 mtime 与冷却到期快速检查间隔（秒）。
const FAST_POLL_INTERVAL: Duration = Duration::from_secs(5);
/// 后台实时网关/CDP 探活间隔（秒，仅在服务启用或存在运行中工位时执行）。
const LIVE_PROBE_INTERVAL: Duration = Duration::from_secs(30);
/// 启动/重启后的宽限期（秒），避免短暂拉起过程误报离线告警。
const BOOT_GRACE_DURATION: Duration = Duration::from_secs(15);
/// 瞬态离线类告警（网关离线 / 工位离线）的连续独立探活去抖阈值。
const OFFLINE_DEBOUNCE_STREAK: u8 = 2;
/// 工位异常自动重启：同一账号两次自动重启的最小间隔（毫秒）。
const WORKER_AUTO_RESTART_MIN_INTERVAL_MS: u64 = 10 * 60 * 1000;
/// 工位异常自动重启：滚动窗口内最多自动重启次数（超过则停手等人处理）。
const WORKER_AUTO_RESTART_WINDOW_MAX: u32 = 3;
/// 工位异常自动重启：滚动窗口长度（毫秒）。
const WORKER_AUTO_RESTART_WINDOW_MS: u64 = 30 * 60 * 1000;

pub(crate) static AUTO_RESTART_LAST_MS: AtomicU64 = AtomicU64::new(0);
pub(crate) static AUTO_RESTART_COUNT: AtomicU32 = AtomicU32::new(0);
pub(crate) static AUTO_RESTART_COOLDOWN_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

/// 豆包媒体异常告警分类（每种分类绑定独立 MCP 音效文件与循环间隔）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DoubaoAlertKind {
    VerificationRequired,
    LoginRequired,
    ServiceError,
    QuotaExhausted,
    RateLimited,
}

impl DoubaoAlertKind {
    pub(crate) fn from_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "verification_required" | "needs_verify" | "verify" => Some(Self::VerificationRequired),
            "login_required" | "login" => Some(Self::LoginRequired),
            "quota_exhausted" | "exhausted" | "quota" => Some(Self::QuotaExhausted),
            "rate_limited" | "ratelimit" | "cooldown" => Some(Self::RateLimited),
            "service_error" | "offline" | "error" | "invalid" => Some(Self::ServiceError),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::VerificationRequired => "verification_required",
            Self::LoginRequired => "login_required",
            Self::ServiceError => "service_error",
            Self::QuotaExhausted => "quota_exhausted",
            Self::RateLimited => "rate_limited",
        }
    }

    pub(crate) fn severity(self) -> &'static str {
        match self {
            Self::VerificationRequired => "critical",
            Self::ServiceError => "error",
            Self::LoginRequired | Self::QuotaExhausted | Self::RateLimited => "warning",
        }
    }

    /// 同一轮同时出现多条新异常时的优先级（数值越大越优先）。
    pub(crate) fn priority(self) -> u8 {
        match self {
            Self::VerificationRequired => 50,
            Self::LoginRequired => 40,
            Self::ServiceError => 30,
            Self::QuotaExhausted => 20,
            Self::RateLimited => 10,
        }
    }

    /// 对应 `resources/doubao-media/sounds/` 下由 MCP 生成的独立 WAV 文件名。
    pub(crate) fn sound_file(self) -> &'static str {
        match self {
            Self::VerificationRequired => "alert_verify.wav",
            Self::LoginRequired => "alert_login.wav",
            Self::ServiceError => "alert_error.wav",
            Self::QuotaExhausted => "alert_quota.wav",
            Self::RateLimited => "alert_ratelimit.wav",
        }
    }

    /// 缺失打包资源时的 macOS 系统兜底音效路径（不同类型仍保持区分）。
    pub(crate) fn fallback_system_sound(self) -> &'static str {
        match self {
            Self::VerificationRequired => "/System/Library/Sounds/Sosumi.aiff",
            Self::LoginRequired => "/System/Library/Sounds/Ping.aiff",
            Self::ServiceError => "/System/Library/Sounds/Basso.aiff",
            Self::QuotaExhausted => "/System/Library/Sounds/Bottle.aiff",
            Self::RateLimited => "/System/Library/Sounds/Tink.aiff",
        }
    }

    pub(crate) fn sound_label(self) -> &'static str {
        match self {
            Self::VerificationRequired => "二次验证警示音（上行三连铃）",
            Self::LoginRequired => "登录失效提示音（双音门铃）",
            Self::ServiceError => "离线异常警示音（低频双蜂鸣）",
            Self::QuotaExhausted => "额度耗尽提示音（下行低电量）",
            Self::RateLimited => "频率限流提示音（双脉冲声呐）",
        }
    }

    /// 两次循环播报之间的总周期（含音频自身时长与留白间隔，避免刺耳无缝轰鸣）。
    pub(crate) fn repeat_interval(self) -> Duration {
        match self {
            Self::VerificationRequired => Duration::from_millis(4600),
            Self::LoginRequired => Duration::from_millis(5300),
            Self::ServiceError => Duration::from_millis(5500),
            Self::QuotaExhausted => Duration::from_millis(5700),
            Self::RateLimited => Duration::from_millis(6100),
        }
    }
}

/// 当前正在生效的唯一异常警告（永远只保留最新一条）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActiveDoubaoAlert {
    pub id: u64,
    pub alert_key: String,
    pub alert_type: String,
    pub severity: String,
    pub title: String,
    pub message: String,
    pub source_kind: String,
    pub target_id: String,
    pub target_label: String,
    pub cdp_port: Option<u16>,
    pub sound_file: String,
    pub sound_label: String,
    pub sound_playing: bool,
    pub created_at: String,
    pub total_anomaly_count: usize,
}

/// 暴露给前后端的全局告警状态快照。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoubaoAlertState {
    pub active: Option<ActiveDoubaoAlert>,
    pub sound_enabled: bool,
    pub total_anomaly_count: usize,
    pub highest_severity: Option<String>,
    pub summary_text: String,
    pub last_dismiss_reason: Option<String>,
    pub updated_at: String,
}

/// 单条候选异常（由实时状态快照归一化生成）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AlertCandidate {
    pub alert_key: String,
    pub kind: DoubaoAlertKind,
    pub title: String,
    pub message: String,
    pub source_kind: String,
    pub target_id: String,
    pub target_label: String,
    pub cdp_port: Option<u16>,
    /// 同轮多条新异常发生时的时间排序参考（如 RFC3339 时间戳，越大越新）。
    pub occurred_hint: String,
}

/// 状态机对账输出动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReconcileEffect {
    Unchanged,
    SummaryUpdated,
    SoundToggled {
        active: ActiveDoubaoAlert,
        sound_enabled: bool,
    },
    Activated {
        alert: ActiveDoubaoAlert,
        replaced_previous: Option<ActiveDoubaoAlert>,
    },
    Cleared {
        previous: ActiveDoubaoAlert,
        reason: String,
    },
}

/// 纯内存异常告警状态机（不直接触发 OS I/O，便于单元测试覆盖全部边界）。
#[derive(Debug, Default)]
pub(crate) struct AlertTracker {
    initialized: bool,
    next_id: u64,
    last_probe_seq: u64,
    sound_enabled: bool,
    acknowledged_keys: HashSet<String>,
    active: Option<ActiveDoubaoAlert>,
    total_anomaly_count: usize,
    highest_severity: Option<String>,
    summary_text: String,
    last_dismiss_reason: Option<String>,
    updated_at: String,
}

impl AlertTracker {
    pub(crate) fn new(sound_enabled: bool) -> Self {
        Self {
            sound_enabled,
            ..Self::default()
        }
    }

    pub(crate) fn snapshot(&self) -> DoubaoAlertState {
        DoubaoAlertState {
            active: self.active.clone(),
            sound_enabled: self.sound_enabled,
            total_anomaly_count: self.total_anomaly_count,
            highest_severity: self.highest_severity.clone(),
            summary_text: self.summary_text.clone(),
            last_dismiss_reason: self.last_dismiss_reason.clone(),
            updated_at: self.updated_at.clone(),
        }
    }

    /// 对账最新异常快照：
    /// 1. 清理已恢复项的已确认记录（下次再次异常时会重新告警）；
    /// 2. 首次冷启动基线只记录现状不响铃，避免刚打开软件就播报历史残留；
    /// 3. 活跃告警对应异常恢复时立即自动取消；
    /// 4. 出现新异常时，始终以最新/最高优先级一条覆盖旧告警（仅存在最后一个提示音）。
    pub(crate) fn reconcile(
        &mut self,
        candidates: Vec<AlertCandidate>,
        sound_enabled: bool,
        now_iso: &str,
    ) -> ReconcileEffect {
        let prev_sound = self.sound_enabled;
        let prev_count = self.total_anomaly_count;
        let prev_severity = self.highest_severity.clone();
        let prev_summary = self.summary_text.clone();
        self.sound_enabled = sound_enabled;

        let mut by_key: HashMap<String, AlertCandidate> = HashMap::with_capacity(candidates.len());
        for cand in candidates {
            by_key.insert(cand.alert_key.clone(), cand);
        }

        // 已恢复的异常从 acknowledged_keys 移除，保证再次出现时能够重新触发告警
        self.acknowledged_keys.retain(|k| by_key.contains_key(k));

        let (total_count, highest_sev, summary) = summarize_candidates(by_key.values());
        self.total_anomaly_count = total_count;
        self.highest_severity = highest_sev;
        self.summary_text = summary;

        if !self.initialized {
            self.initialized = true;
            for key in by_key.keys() {
                self.acknowledged_keys.insert(key.clone());
            }
            self.updated_at = now_iso.to_string();
            return if total_count > 0 || prev_sound != sound_enabled {
                ReconcileEffect::SummaryUpdated
            } else {
                ReconcileEffect::Unchanged
            };
        }

        let mut recovered_prev: Option<ActiveDoubaoAlert> = None;
        let mut active_text_changed = false;
        if let Some(cur) = self.active.as_mut() {
            if let Some(fresh) = by_key.get(&cur.alert_key) {
                if cur.message != fresh.message
                    || cur.title != fresh.title
                    || cur.total_anomaly_count != total_count
                    || cur.sound_playing != sound_enabled
                {
                    cur.title = fresh.title.clone();
                    cur.message = fresh.message.clone();
                    cur.total_anomaly_count = total_count;
                    cur.sound_playing = sound_enabled;
                    active_text_changed = true;
                }
            } else {
                recovered_prev = self.active.take();
            }
        }

        let active_key_opt = self.active.as_ref().map(|a| a.alert_key.clone());
        let mut new_candidates: Vec<AlertCandidate> = by_key
            .values()
            .filter(|c| {
                !self.acknowledged_keys.contains(&c.alert_key)
                    && active_key_opt.as_deref() != Some(c.alert_key.as_str())
            })
            .cloned()
            .collect();

        if !new_candidates.is_empty() {
            // 同轮多条新异常：先按 occurred_hint（更新的靠后），再按严重优先级，最后按 key 稳定排序
            new_candidates.sort_by(|a, b| {
                a.occurred_hint
                    .cmp(&b.occurred_hint)
                    .then_with(|| a.kind.priority().cmp(&b.kind.priority()))
                    .then_with(|| a.alert_key.cmp(&b.alert_key))
            });
            let winner = new_candidates.pop().expect("non-empty checked");

            // 其余同批较早/低优先级异常直接记为已被最新一条替代，避免连续排队轰鸣
            for loser in new_candidates {
                self.acknowledged_keys.insert(loser.alert_key);
            }

            let replaced = self.active.take().or(recovered_prev);
            if let Some(ref prev) = replaced
                && by_key.contains_key(&prev.alert_key)
            {
                self.acknowledged_keys.insert(prev.alert_key.clone());
            }

            self.next_id = self.next_id.saturating_add(1);
            let next_alert = ActiveDoubaoAlert {
                id: self.next_id,
                alert_key: winner.alert_key,
                alert_type: winner.kind.as_str().to_string(),
                severity: winner.kind.severity().to_string(),
                title: winner.title,
                message: winner.message,
                source_kind: winner.source_kind,
                target_id: winner.target_id,
                target_label: winner.target_label,
                cdp_port: winner.cdp_port,
                sound_file: winner.kind.sound_file().to_string(),
                sound_label: winner.kind.sound_label().to_string(),
                sound_playing: sound_enabled,
                created_at: now_iso.to_string(),
                total_anomaly_count: total_count,
            };
            self.active = Some(next_alert.clone());
            self.last_dismiss_reason = None;
            self.updated_at = now_iso.to_string();
            return ReconcileEffect::Activated {
                alert: next_alert,
                replaced_previous: replaced,
            };
        }

        if let Some(prev) = recovered_prev {
            self.last_dismiss_reason = Some("auto_recovered".to_string());
            self.updated_at = now_iso.to_string();
            return ReconcileEffect::Cleared {
                previous: prev,
                reason: "auto_recovered".to_string(),
            };
        }

        if prev_sound != sound_enabled
            && let Some(cur) = self.active.clone()
        {
            self.updated_at = now_iso.to_string();
            return ReconcileEffect::SoundToggled {
                active: cur,
                sound_enabled,
            };
        }

        if active_text_changed
            || prev_sound != sound_enabled
            || prev_count != self.total_anomaly_count
            || prev_severity != self.highest_severity
            || prev_summary != self.summary_text
        {
            self.updated_at = now_iso.to_string();
            return ReconcileEffect::SummaryUpdated;
        }

        ReconcileEffect::Unchanged
    }

    /// 带独立探活序号的对账：丢弃严格早于已应用序号的过期快照，避免双源并发乱序覆写；
    /// 相同序号（如 2s 快速轮询读取磁盘变更并复用当前缓存快照）允许正常对账。
    pub(crate) fn reconcile_with_seq(
        &mut self,
        candidates: Vec<AlertCandidate>,
        sound_enabled: bool,
        now_iso: &str,
        probe_seq: u64,
    ) -> ReconcileEffect {
        if probe_seq > 0 && probe_seq < self.last_probe_seq {
            return ReconcileEffect::Unchanged;
        }
        if probe_seq > self.last_probe_seq {
            self.last_probe_seq = probe_seq;
        }
        self.reconcile(candidates, sound_enabled, now_iso)
    }

    /// 手动关闭或打开软件自动关闭当前活跃告警（在对应异常恢复前不会重复响铃）。
    pub(crate) fn dismiss(&mut self, reason: &str, now_iso: &str) -> Option<ActiveDoubaoAlert> {
        let prev = self.active.take()?;
        self.acknowledged_keys.insert(prev.alert_key.clone());
        self.last_dismiss_reason = Some(reason.to_string());
        self.updated_at = now_iso.to_string();
        Some(prev)
    }

    /// 仅更新声音开关（用于用户修改配置时即时生效）。
    pub(crate) fn set_sound_enabled(&mut self, enabled: bool, now_iso: &str) -> Option<ActiveDoubaoAlert> {
        if self.sound_enabled == enabled {
            return None;
        }
        self.sound_enabled = enabled;
        self.updated_at = now_iso.to_string();
        if let Some(cur) = self.active.as_mut() {
            cur.sound_playing = enabled;
            return Some(cur.clone());
        }
        None
    }
}

fn summarize_candidates<'a, I>(iter: I) -> (usize, Option<String>, String)
where
    I: Iterator<Item = &'a AlertCandidate>,
{
    let list: Vec<&AlertCandidate> = iter.collect();
    if list.is_empty() {
        return (0, None, String::new());
    }
    // 按优先级、发生时间提示与 alert_key 稳定排序，避免 HashMap 遍历随机导致 summary_text 抖动触发多余 SummaryUpdated
    let top = list
        .iter()
        .max_by(|a, b| {
            a.kind
                .priority()
                .cmp(&b.kind.priority())
                .then_with(|| a.occurred_hint.cmp(&b.occurred_hint))
                .then_with(|| a.alert_key.cmp(&b.alert_key))
        })
        .copied()
        .expect("non-empty checked");
    let count = list.len();
    let summary = if count == 1 {
        format!("{}：{}", top.title, top.target_label)
    } else {
        format!("当前共 {} 项异常（含 {}：{}）", count, top.title, top.target_label)
    };
    (count, Some(top.kind.severity().to_string()), summary)
}

/// 实时验证弹窗消除跟踪（仅针对亲眼观测过 `has_verification=true` 且在严格更新的独立探活中恢复为 `false` 的账号）。
#[derive(Debug, Default)]
pub(crate) struct LiveVerifyTracker {
    saw_live_verify_seq: HashMap<String, u64>,
    cleared_until_status_changes: HashSet<String>,
}

impl LiveVerifyTracker {
    pub(crate) fn update(
        &mut self,
        account_id: &str,
        status_needs_verify: bool,
        cdp_alive: Option<bool>,
        logged_in: Option<bool>,
        has_verification: Option<bool>,
        probe_seq: u64,
    ) -> bool {
        if !status_needs_verify && has_verification != Some(true) {
            // 复用旧缓存或乱序旧快照（probe_seq 未前进）时，绝不误清刚观测到的实时验证状态
            if let Some(&saw_seq) = self.saw_live_verify_seq.get(account_id) {
                if probe_seq <= saw_seq {
                    return true;
                }
            }
            self.saw_live_verify_seq.remove(account_id);
            self.cleared_until_status_changes.remove(account_id);
            return false;
        }
        if has_verification == Some(true) {
            let prev = self.saw_live_verify_seq.get(account_id).copied().unwrap_or(0);
            if probe_seq >= prev {
                self.saw_live_verify_seq
                    .insert(account_id.to_string(), probe_seq);
            }
            self.cleared_until_status_changes.remove(account_id);
            return true;
        }
        // 仅在收到严格更新的独立探活（probe_seq > saw_seq）且确认在线已登录无验证弹窗时才解除
        if cdp_alive == Some(true) && logged_in == Some(true) && has_verification == Some(false) {
            if let Some(&saw_seq) = self.saw_live_verify_seq.get(account_id) {
                if probe_seq > saw_seq {
                    self.saw_live_verify_seq.remove(account_id);
                    self.cleared_until_status_changes
                        .insert(account_id.to_string());
                    return false;
                }
            }
        }
        status_needs_verify && !self.cleared_until_status_changes.contains(account_id)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct LiveAccountProbeCache {
    pub cdp_alive: Option<bool>,
    pub logged_in: Option<bool>,
    pub has_verification: Option<bool>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct SharedLiveProbeSnapshot {
    pub probe_seq: u64,
    pub updated_at: Option<Instant>,
    pub gateway_alive: Option<bool>,
    pub accounts: HashMap<String, LiveAccountProbeCache>,
}

/// 跨 `sync_from_live_state` 与后台 `start_monitor` 共享的探活快照缓存。
/// - 合并时绝不以 `None` 反向覆盖已有有效字段（明确离线 `cdp_alive = Some(false)` 时重置过期 DOM 登录态）；
/// - 每次真实新探活递增 `probe_seq`，供离线防抖与 `LiveVerifyTracker` 区分新探活与缓存复用。
#[derive(Debug, Default)]
pub(crate) struct SharedLiveProbeCache {
    snap: SharedLiveProbeSnapshot,
}

impl SharedLiveProbeCache {
    pub(crate) fn snapshot(&self) -> SharedLiveProbeSnapshot {
        self.snap.clone()
    }

    pub(crate) fn is_fresh(&self, now: Instant, interval: Duration) -> bool {
        self.snap
            .updated_at
            .map(|at| now.saturating_duration_since(at) < interval)
            .unwrap_or(false)
    }

    pub(crate) fn update(
        &mut self,
        gateway_alive: Option<bool>,
        accounts: HashMap<String, LiveAccountProbeCache>,
        valid_account_ids: Option<&HashSet<String>>,
        now: Instant,
    ) -> SharedLiveProbeSnapshot {
        self.apply_merge(gateway_alive, accounts, valid_account_ids, now)
    }

    /// 仅当后台探活期间缓存未被实时路径刷新（`probe_seq == expected_seq`）时写入，防止过期探活倒灌覆盖。
    pub(crate) fn update_if_seq_matches(
        &mut self,
        expected_seq: u64,
        gateway_alive: Option<bool>,
        accounts: HashMap<String, LiveAccountProbeCache>,
        valid_account_ids: Option<&HashSet<String>>,
        now: Instant,
    ) -> SharedLiveProbeSnapshot {
        if self.snap.probe_seq != expected_seq {
            return self.snap.clone();
        }
        self.apply_merge(gateway_alive, accounts, valid_account_ids, now)
    }

    fn apply_merge(
        &mut self,
        gateway_alive: Option<bool>,
        accounts: HashMap<String, LiveAccountProbeCache>,
        valid_account_ids: Option<&HashSet<String>>,
        now: Instant,
    ) -> SharedLiveProbeSnapshot {
        self.snap.probe_seq = self.snap.probe_seq.saturating_add(1);
        self.snap.updated_at = Some(now);
        if let Some(gw) = gateway_alive {
            self.snap.gateway_alive = Some(gw);
        }
        if let Some(valid) = valid_account_ids {
            self.snap.accounts.retain(|id, _| valid.contains(id));
        }
        for (id, incoming) in accounts {
            let entry = self.snap.accounts.entry(id).or_default();
            if incoming.cdp_alive.is_some() {
                entry.cdp_alive = incoming.cdp_alive;
            }
            if incoming.cdp_alive == Some(false) {
                // 明确离线时清空旧在线 DOM 登录态，避免后续误判
                entry.logged_in = incoming.logged_in;
            } else if incoming.logged_in.is_some() {
                entry.logged_in = incoming.logged_in;
            }
            if incoming.has_verification.is_some() {
                entry.has_verification = incoming.has_verification;
            }
        }
        self.snap.clone()
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct OfflineDebounceEntry {
    confirmed_offline: bool,
    opposite_streak: u8,
    last_probe_seq: u64,
    seen: bool,
}

/// 瞬态离线类告警（`gateway_offline` / `worker_offline`）连续独立探活去抖器。
/// 同一 `probe_seq`（如 2s 快速轮询复用缓存）或更旧序号绝不重复计数。
#[derive(Debug, Default)]
pub(crate) struct TransientOfflineDebouncer {
    entries: HashMap<String, OfflineDebounceEntry>,
}

impl TransientOfflineDebouncer {
    pub(crate) fn observe(
        &mut self,
        key: &str,
        raw_offline: Option<bool>,
        probe_seq: u64,
    ) -> bool {
        let Some(is_offline) = raw_offline else {
            return self
                .entries
                .get(key)
                .map(|e| e.confirmed_offline)
                .unwrap_or(false);
        };
        let entry = self.entries.entry(key.to_string()).or_default();
        if probe_seq == 0 {
            return entry.confirmed_offline;
        }
        if entry.seen && probe_seq <= entry.last_probe_seq {
            return entry.confirmed_offline;
        }
        entry.seen = true;
        entry.last_probe_seq = probe_seq;

        if is_offline == entry.confirmed_offline {
            entry.opposite_streak = 0;
        } else {
            entry.opposite_streak = entry.opposite_streak.saturating_add(1);
            if entry.opposite_streak >= OFFLINE_DEBOUNCE_STREAK {
                entry.confirmed_offline = is_offline;
                entry.opposite_streak = 0;
            }
        }
        entry.confirmed_offline
    }

    pub(crate) fn reset(&mut self, key: &str) {
        self.entries.remove(key);
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

/// 单音轨音频调度命令（任何时刻仅允许一个声音存在）。
#[derive(Debug, Clone)]
enum AudioCommand {
    Idle,
    Once {
        generation: u64,
        path: PathBuf,
    },
    Loop {
        generation: u64,
        path: PathBuf,
        interval: Duration,
    },
    Shutdown,
}

struct AudioScheduler {
    state: Mutex<AudioCommand>,
    cvar: Condvar,
}

static MONITOR_STARTED: AtomicBool = AtomicBool::new(false);
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static GATEWAY_MANUALLY_STOPPED: AtomicBool = AtomicBool::new(false);
static AUDIO_GEN: AtomicU64 = AtomicU64::new(0);

static TRACKER: OnceLock<Mutex<AlertTracker>> = OnceLock::new();
static VERIFY_TRACKER: OnceLock<Mutex<LiveVerifyTracker>> = OnceLock::new();
static SHARED_PROBE_CACHE: OnceLock<Mutex<SharedLiveProbeCache>> = OnceLock::new();
static OFFLINE_DEBOUNCER: OnceLock<Mutex<TransientOfflineDebouncer>> = OnceLock::new();
static BOOT_GRACE_UNTIL: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
static AUDIO_SCHED: OnceLock<AudioScheduler> = OnceLock::new();
static AUDIO_THREAD_STARTED: AtomicBool = AtomicBool::new(false);

fn tracker_lock() -> &'static Mutex<AlertTracker> {
    TRACKER.get_or_init(|| Mutex::new(AlertTracker::new(true)))
}

fn verify_tracker_lock() -> &'static Mutex<LiveVerifyTracker> {
    VERIFY_TRACKER.get_or_init(|| Mutex::new(LiveVerifyTracker::default()))
}

fn shared_probe_cache_lock() -> &'static Mutex<SharedLiveProbeCache> {
    SHARED_PROBE_CACHE.get_or_init(|| Mutex::new(SharedLiveProbeCache::default()))
}

fn offline_debouncer_lock() -> &'static Mutex<TransientOfflineDebouncer> {
    OFFLINE_DEBOUNCER.get_or_init(|| Mutex::new(TransientOfflineDebouncer::default()))
}

fn boot_grace_lock() -> &'static Mutex<Option<Instant>> {
    BOOT_GRACE_UNTIL.get_or_init(|| Mutex::new(None))
}

fn audio_sched() -> &'static AudioScheduler {
    AUDIO_SCHED.get_or_init(|| AudioScheduler {
        state: Mutex::new(AudioCommand::Idle),
        cvar: Condvar::new(),
    })
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// 标记进入短暂启动/重启宽限期（避免重启期间误报离线告警，并清空残留的离线防抖计数）。
/// 工位异常自动重启护栏状态是否允许本次重启（滚动窗口限次 + 最小间隔）。
pub(crate) fn worker_auto_restart_allowed(now_ms: u64) -> bool {
    let window_start = now_ms.saturating_sub(WORKER_AUTO_RESTART_WINDOW_MS);
    // 窗口过期则清零计数
    let last = AUTO_RESTART_LAST_MS.load(Ordering::SeqCst);
    if last != 0 && last < window_start {
        AUTO_RESTART_COUNT.store(0, Ordering::SeqCst);
    }
    let cooldown_until = AUTO_RESTART_COOLDOWN_UNTIL_MS.load(Ordering::SeqCst);
    if now_ms < cooldown_until {
        return false;
    }
    let since_last = now_ms.saturating_sub(last);
    if last != 0 && since_last < WORKER_AUTO_RESTART_MIN_INTERVAL_MS {
        return false;
    }
    AUTO_RESTART_COUNT.load(Ordering::SeqCst) < WORKER_AUTO_RESTART_WINDOW_MAX
}

pub(crate) fn record_worker_auto_restart(now_ms: u64) {
    AUTO_RESTART_LAST_MS.store(now_ms, Ordering::SeqCst);
    AUTO_RESTART_COUNT.fetch_add(1, Ordering::SeqCst);
    if AUTO_RESTART_COUNT.load(Ordering::SeqCst) >= WORKER_AUTO_RESTART_WINDOW_MAX {
        // 达到上限：本窗口内停手，等人处理；用户下次手动操作或窗口过期后恢复
        AUTO_RESTART_COOLDOWN_UNTIL_MS
            .store(now_ms + WORKER_AUTO_RESTART_WINDOW_MS, Ordering::SeqCst);
    }
}

/// 账号工位异常自动重启：只针对本应用自管工位的离线/异常告警，带限次护栏，
/// 避免异常风暴时无限重启。成功与否都写活动日志，方便排查。
fn try_auto_restart_worker(app: &AppHandle, alert: &ActiveDoubaoAlert) {
    // 只自动处理"豆包工位离线或异常"，其它类型（验证/登录/额度/限流）各有专属处理链路
    if alert.title != "豆包工位离线或异常" {
        return;
    }
    // 候选构造里 target_id 就是纯账号 ID（前缀在 alert_key 上），直接使用
    let account_id = alert.target_id.clone();
    if account_id.trim().is_empty() {
        return;
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if !worker_auto_restart_allowed(now_ms) {
        runtime::push_activity(
            "info",
            "alert",
            format!(
                "工位异常自动重启已跳过（限流护栏：30 分钟窗口内最多 {} 次），等待人工处理：{}",
                WORKER_AUTO_RESTART_WINDOW_MAX, alert.target_label
            ),
            None,
        );
        return;
    }
    record_worker_auto_restart(now_ms);
    let app_handle = app.clone();
    let target_label = alert.target_label.clone();
    // 重启动作放到独立线程：apply_reconcile 持有告警锁，不能在这里同步等重启完成
    std::thread::spawn(move || {
        // 稍等片刻，让本条告警的通知先发出去；也给瞬时抖动留出自愈时间
        std::thread::sleep(Duration::from_secs(3));
        runtime::push_activity(
            "info",
            "worker",
            format!("工位异常，自动重启工位：{}", target_label),
            None,
        );
        // 重启窗口内（stop→start 数秒）CDP 必然瞬断，进入宽限期避免误报二次离线
        mark_boot_grace();
        let result = runtime::stop_account_worker(&app_handle, &account_id)
            .and_then(|_| runtime::start_account_worker(&app_handle, Some(&account_id), false));
        match result {
            Ok(()) => {
                runtime::push_activity(
                    "success",
                    "worker",
                    format!("工位异常自动重启完成：{}", target_label),
                    None,
                );
            }
            Err(error) => {
                runtime::push_activity(
                    "error",
                    "worker",
                    format!("工位异常自动重启失败（{}）：{}，请人工处理", target_label, error),
                    None,
                );
            }
        }
    });
}

pub(crate) fn mark_boot_grace() {
    {
        let mut guard = boot_grace_lock().lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(Instant::now() + BOOT_GRACE_DURATION);
    }
    offline_debouncer_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

fn in_boot_grace() -> bool {
    let guard = boot_grace_lock().lock().unwrap_or_else(|e| e.into_inner());
    guard.map(|until| Instant::now() < until).unwrap_or(false)
}

/// 标记用户是否主动停止了本地 HTTP 网关（主动停止不触发离线告警，并重置网关防抖状态）。
pub(crate) fn set_gateway_manually_stopped(stopped: bool) {
    GATEWAY_MANUALLY_STOPPED.store(stopped, Ordering::SeqCst);
    if stopped {
        offline_debouncer_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset("gateway");
    }
}

fn state_files_fingerprint(data_dir: &Path) -> [(u64, Option<std::time::SystemTime>); 3] {
    ["config.json", "doubao_accounts.json", "ark_keys.json"].map(|name| {
        match std::fs::metadata(data_dir.join(name)) {
            Ok(meta) => (meta.len(), meta.modified().ok()),
            Err(_) => (0, None),
        }
    })
}

/// 启动后台异常监听线程（幂等，仅启动一次）。
pub(crate) fn start_monitor(app: AppHandle) {
    if MONITOR_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    SHUTTING_DOWN.store(false, Ordering::SeqCst);
    mark_boot_grace();
    ensure_audio_thread(&app);

    std::thread::Builder::new()
        .name("doubao-media-alert-monitor".to_string())
        .spawn(move || {
            let mut last_fp: Option<[(u64, Option<std::time::SystemTime>); 3]> = None;
            let mut last_reconcile: Option<Instant> = None;
            loop {
                if SHUTTING_DOWN.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(data_dir) = store::data_dir(&app) {
                    let now = Instant::now();
                    let fp = state_files_fingerprint(&data_dir);
                    let fp_changed = last_fp.as_ref() != Some(&fp);
                    let (snap_before, is_fresh) = {
                        let cache = shared_probe_cache_lock()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        (cache.snapshot(), cache.is_fresh(now, LIVE_PROBE_INTERVAL))
                    };
                    let has_active_alert = tracker_lock()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .active
                        .is_some();
                    let periodic_due = last_reconcile
                        .map(|t| now.duration_since(t) >= LIVE_PROBE_INTERVAL)
                        .unwrap_or(true);

                    if !fp_changed && is_fresh && !has_active_alert && !periodic_due {
                        std::thread::sleep(FAST_POLL_INTERVAL);
                        continue;
                    }
                    let Ok(cfg) = store::load_config(&app) else {
                        std::thread::sleep(FAST_POLL_INTERVAL);
                        continue;
                    };
                    last_fp = Some(fp);
                    last_reconcile = Some(now);

                    // 若共享缓存刚被 `sync_from_live_state` 刷新（< LIVE_PROBE_INTERVAL），跳过重复探活
                    let should_live_probe =
                        (cfg.enabled || !snap_before.accounts.is_empty()) && !is_fresh;

                    let live_snap = if should_live_probe {
                        let expected_seq = snap_before.probe_seq;
                        let pool_file = store::load_accounts_pool_file_in(&data_dir, &cfg);
                        let valid_ids: HashSet<String> =
                            pool_file.accounts.iter().map(|r| r.id.clone()).collect();
                        let (health, gateway_running) =
                            runtime::probe_gateway_snapshot(cfg.gateway_port);
                        let mut probed_accounts = health
                            .as_ref()
                            .map(extract_live_probes_from_health)
                            .unwrap_or_default();
                        // 直接探测网关快照未覆盖、仍应运行的工位。
                        for rec in &pool_file.accounts {
                            if !rec.enabled || probed_accounts.contains_key(&rec.id) {
                                continue;
                            }
                            let saved_mode =
                                store::read_account_worker_mode_in(&data_dir, &rec.id);
                            if saved_mode == "stopped"
                                && !crate::embedded_browser::has_session(&app, &rec.session_id)
                            {
                                continue;
                            }
                            let probe = runtime::probe_cdp_worker_detail(rec.cdp_port);
                            probed_accounts.insert(
                                rec.id.clone(),
                                LiveAccountProbeCache {
                                    cdp_alive: Some(probe.cdp_alive),
                                    logged_in: probe.logged_in,
                                    has_verification: probe.has_verification,
                                },
                            );
                        }
                        let mut cache = shared_probe_cache_lock()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        cache.update_if_seq_matches(
                            expected_seq,
                            Some(gateway_running),
                            probed_accounts,
                            Some(&valid_ids),
                            Instant::now(),
                        )
                    } else {
                        // 始终读取最新共享缓存，绝不拿过期线程局部缓存覆写刚更新的实时状态
                        shared_probe_cache_lock()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .snapshot()
                    };

                    let pool_file = store::load_accounts_pool_file_in(&data_dir, &cfg);
                    let ark_pool = runtime::read_ark_pool_state_fast(&data_dir);
                    let candidates = collect_candidates_from_disk(
                        &data_dir,
                        &cfg,
                        &pool_file.accounts,
                        &ark_pool,
                        live_snap.gateway_alive,
                        &live_snap.accounts,
                        live_snap.probe_seq,
                    );
                    apply_reconcile(
                        &app,
                        candidates,
                        cfg.alert_sound_enabled,
                        live_snap.probe_seq,
                    );
                }
                std::thread::sleep(FAST_POLL_INTERVAL);
            }
        })
        .ok();
}

/// 退出应用时立刻停止所有告警提示音并终止调度线程。
pub(crate) fn shutdown(app: &AppHandle) {
    SHUTTING_DOWN.store(true, Ordering::SeqCst);
    AUDIO_GEN.fetch_add(1, Ordering::SeqCst);
    let sched = audio_sched();
    if let Ok(mut guard) = sched.state.lock() {
        *guard = AudioCommand::Shutdown;
    }
    sched.cvar.notify_all();
    stop_sound_on_main(app);
}

/// 读取当前全局告警快照。
pub(crate) fn current_state() -> DoubaoAlertState {
    tracker_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .snapshot()
}

/// 由 `build_state` 直接复用实时快照同步告警状态（同步刷新共享探活缓存，零额外探活开销）。
pub(crate) fn sync_from_live_state(
    app: &AppHandle,
    cfg: &DoubaoMediaConfig,
    account_pool: &DoubaoAccountPoolState,
    gateway: &GatewayStatus,
    ark_pool: &ArkPoolState,
) {
    if SHUTTING_DOWN.load(Ordering::SeqCst) {
        return;
    }
    ensure_audio_thread(app);
    let mut incoming_accounts = HashMap::with_capacity(account_pool.accounts.len());
    let mut valid_ids = HashSet::with_capacity(account_pool.accounts.len());
    for acc in &account_pool.accounts {
        valid_ids.insert(acc.id.clone());
        incoming_accounts.insert(
            acc.id.clone(),
            LiveAccountProbeCache {
                cdp_alive: Some(acc.cdp_alive),
                logged_in: acc.logged_in,
                has_verification: acc.has_verification,
            },
        );
    }
    let snap = {
        let mut cache = shared_probe_cache_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.update(
            Some(gateway.running),
            incoming_accounts,
            Some(&valid_ids),
            Instant::now(),
        )
    };
    let candidates = collect_candidates_from_live(
        cfg,
        &account_pool.accounts,
        gateway,
        ark_pool,
        snap.probe_seq,
    );
    apply_reconcile(app, candidates, cfg.alert_sound_enabled, snap.probe_seq);
}

/// 用户修改 `alert_sound_enabled` 配置后立即同步声音播放状态。
pub(crate) fn sync_sound_enabled(app: &AppHandle, enabled: bool) {
    ensure_audio_thread(app);
    let (changed_alert, snapshot) = {
        let mut guard = tracker_lock().lock().unwrap_or_else(|e| e.into_inner());
        let alert = guard.set_sound_enabled(enabled, &now_iso());
        (alert, guard.snapshot())
    };
    if let Some(alert) = changed_alert {
        if enabled {
            if let Some(kind) = DoubaoAlertKind::from_str(&alert.alert_type) {
                start_loop_sound(app, kind);
            }
        } else {
            stop_sound(app);
        }
    } else if !enabled {
        stop_sound(app);
    }
    emit_alert_state(app, &snapshot);
}

/// 打开或聚焦随心百宝窗口 / 豆包工位窗口时自动关闭当前警告并静音（免手动点击）。
pub(crate) fn on_app_opened(app: &AppHandle, source: &str) {
    let _ = dismiss_active(app, &format!("app_opened:{source}"));
}

/// 手动或自动关闭当前活跃警告（并立即停止提示音）。
pub(crate) fn dismiss_active(app: &AppHandle, reason: &str) -> DoubaoAlertState {
    let (dismissed, snapshot) = {
        let mut guard = tracker_lock().lock().unwrap_or_else(|e| e.into_inner());
        let prev = guard.dismiss(reason, &now_iso());
        (prev, guard.snapshot())
    };
    if let Some(prev) = dismissed {
        stop_sound(app);
        let note = if reason.starts_with("app_opened") {
            format!("打开应用已自动关闭告警：{}（{}）", prev.title, prev.target_label)
        } else {
            format!("已手动关闭告警：{}（{}）", prev.title, prev.target_label)
        };
        runtime::push_activity("info", "alert", note, None);
        emit_alert_state(app, &snapshot);
    }
    snapshot
}

/// 试听指定异常类型对应的 MCP 生成警告提示音（同样遵循单音轨：会立即打断上一条声音）。
pub(crate) fn preview_sound(app: &AppHandle, alert_type: &str) -> Result<String, String> {
    let kind = DoubaoAlertKind::from_str(alert_type)
        .ok_or_else(|| format!("不支持的警告音类型：{alert_type}"))?;
    ensure_audio_thread(app);
    let path = resolve_sound_path(app, kind);
    if !path.is_file() {
        return Err(format!("未找到提示音文件：{}", path.display()));
    }
    let play_gen = AUDIO_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let sched = audio_sched();
    if let Ok(mut guard) = sched.state.lock() {
        *guard = AudioCommand::Once {
            generation: play_gen,
            path: path.clone(),
        };
    }
    sched.cvar.notify_all();
    Ok(kind.sound_label().to_string())
}

/// 立即停止任何正在播放的告警或试听提示音。
pub(crate) fn stop_sound(app: &AppHandle) {
    AUDIO_GEN.fetch_add(1, Ordering::SeqCst);
    let sched = audio_sched();
    if let Ok(mut guard) = sched.state.lock() {
        if !matches!(*guard, AudioCommand::Shutdown) {
            *guard = AudioCommand::Idle;
        }
    }
    sched.cvar.notify_all();
    stop_sound_on_main(app);
}

fn start_loop_sound(app: &AppHandle, kind: DoubaoAlertKind) {
    ensure_audio_thread(app);
    let path = resolve_sound_path(app, kind);
    if !path.is_file() {
        runtime::push_activity(
            "warn",
            "alert",
            format!("缺少警告音效文件，无法播报：{}", path.display()),
            None,
        );
        return;
    }
    let play_gen = AUDIO_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let sched = audio_sched();
    if let Ok(mut guard) = sched.state.lock() {
        *guard = AudioCommand::Loop {
            generation: play_gen,
            path,
            interval: kind.repeat_interval(),
        };
    }
    sched.cvar.notify_all();
}

/// 解析对应告警音效路径（优先打包资源目录 `resources/doubao-media/sounds/`，缺失时降级到 macOS 系统音效）。
pub(crate) fn resolve_sound_path(app: &AppHandle, kind: DoubaoAlertKind) -> PathBuf {
    let engine_dir = runtime::resolve_engine_dir(app);
    let bundled = engine_dir.join("sounds").join(kind.sound_file());
    if bundled.is_file() {
        return bundled;
    }
    if let Ok(res_dir) = app.path().resource_dir() {
        let p1 = res_dir.join("resources").join("doubao-media").join("sounds").join(kind.sound_file());
        if p1.is_file() {
            return p1;
        }
        let p2 = res_dir.join("doubao-media").join("sounds").join(kind.sound_file());
        if p2.is_file() {
            return p2;
        }
    }
    PathBuf::from(kind.fallback_system_sound())
}

fn apply_reconcile(
    app: &AppHandle,
    candidates: Vec<AlertCandidate>,
    sound_enabled: bool,
    probe_seq: u64,
) {
    let (effect, snapshot) = {
        let mut guard = tracker_lock().lock().unwrap_or_else(|e| e.into_inner());
        let eff = guard.reconcile_with_seq(candidates, sound_enabled, &now_iso(), probe_seq);
        (eff, guard.snapshot())
    };

    match effect {
        ReconcileEffect::Unchanged => {}
        ReconcileEffect::SummaryUpdated => {
            emit_alert_state(app, &snapshot);
        }
        ReconcileEffect::SoundToggled {
            active,
            sound_enabled,
        } => {
            if sound_enabled {
                if let Some(kind) = DoubaoAlertKind::from_str(&active.alert_type) {
                    start_loop_sound(app, kind);
                }
            } else {
                stop_sound(app);
            }
            emit_alert_state(app, &snapshot);
        }
        ReconcileEffect::Activated {
            alert,
            replaced_previous,
        } => {
            // 先立即切断任何上一条声音，严格保证只存在最新一条警告提示音
            stop_sound(app);
            if sound_enabled
                && let Some(kind) = DoubaoAlertKind::from_str(&alert.alert_type)
            {
                start_loop_sound(app, kind);
            }
            let replaced_note = replaced_previous
                .as_ref()
                .map(|p| format!("（已替换上一条：{}）", p.title))
                .unwrap_or_default();
            runtime::push_activity(
                "warn",
                "alert",
                format!("触发异常警告：{} — {}{}", alert.title, alert.message, replaced_note),
                None,
            );
            try_auto_restart_worker(app, &alert);
            let _ = app
                .notification()
                .builder()
                .title(&alert.title)
                .body(&alert.message)
                .show();
            emit_alert_state(app, &snapshot);
        }
        ReconcileEffect::Cleared { previous, reason } => {
            stop_sound(app);
            if reason == "auto_recovered" {
                runtime::push_activity(
                    "success",
                    "alert",
                    format!("异常已自动恢复，已取消告警：{}（{}）", previous.title, previous.target_label),
                    None,
                );
            }
            emit_alert_state(app, &snapshot);
        }
    }
}

fn emit_alert_state(app: &AppHandle, state: &DoubaoAlertState) {
    let _ = app.emit(EVENT_ALERT, state);
}

fn extract_live_probes_from_health(health: &Value) -> HashMap<String, LiveAccountProbeCache> {
    let mut map = HashMap::new();
    let Some(arr) = health
        .pointer("/providers/doubaoAccounts/accounts")
        .and_then(Value::as_array)
    else {
        return map;
    };
    for item in arr {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        map.insert(
            id.to_string(),
            LiveAccountProbeCache {
                cdp_alive: item.get("cdpAlive").and_then(Value::as_bool),
                logged_in: item.get("loggedIn").and_then(Value::as_bool),
                has_verification: item.get("hasVerification").and_then(Value::as_bool),
            },
        );
    }
    map
}

fn observe_offline_debounced(key: &str, active_guard: bool, raw_offline: Option<bool>, probe_seq: u64) -> bool {
    let mut debouncer = offline_debouncer_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if active_guard {
        debouncer.observe(key, raw_offline, probe_seq)
    } else {
        debouncer.reset(key);
        false
    }
}

fn collect_candidates_from_disk(
    data_dir: &Path,
    cfg: &DoubaoMediaConfig,
    accounts: &[DoubaoAccountRecord],
    ark_pool: &ArkPoolState,
    gateway_alive: Option<bool>,
    live_map: &HashMap<String, LiveAccountProbeCache>,
    probe_seq: u64,
) -> Vec<AlertCandidate> {
    let mut out = Vec::new();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let boot_grace = in_boot_grace();
    let gw_stopped = GATEWAY_MANUALLY_STOPPED.load(Ordering::SeqCst);

    let gw_confirmed_offline = observe_offline_debounced(
        "gateway",
        cfg.enabled && !gw_stopped && !boot_grace,
        gateway_alive.map(|alive| !alive),
        probe_seq,
    );
    if gw_confirmed_offline {
        out.push(AlertCandidate {
            alert_key: "doubao_gateway:gateway:service_error".to_string(),
            kind: DoubaoAlertKind::ServiceError,
            title: "豆包本地媒体网关已离线".to_string(),
            message: format!("本地 HTTP 网关（端口 {}）当前无响应，请重启网关或检查端口占用。", cfg.gateway_port),
            source_kind: "doubao_gateway".to_string(),
            target_id: "gateway".to_string(),
            target_label: format!("本地网关 :{}", cfg.gateway_port),
            cdp_port: None,
            occurred_hint: String::new(),
        });
    }

    for rec in accounts {
        let worker_key = format!("worker:{}", rec.id);
        if !rec.enabled || runtime::is_account_logging_in(&rec.id) {
            observe_offline_debounced(&worker_key, false, None, probe_seq);
            continue;
        }
        let live = live_map.get(&rec.id);
        let cdp_alive = live.and_then(|l| l.cdp_alive);
        let logged_in = live.and_then(|l| l.logged_in);
        let has_verification = live.and_then(|l| l.has_verification);

        let verify_active = {
            let mut vt = verify_tracker_lock().lock().unwrap_or_else(|e| e.into_inner());
            vt.update(
                &rec.id,
                rec.status == "needs_verify",
                cdp_alive,
                logged_in,
                has_verification,
                probe_seq,
            )
        };

        let rem_sec = if rec.cooldown_until > now_ms {
            ((rec.cooldown_until - now_ms + 999) / 1000) as u64
        } else {
            0
        };
        let cooling = rem_sec > 0;
        let used_today = if rec.daily_used_date == today {
            rec.daily_used_today
        } else {
            0
        };
        let daily_limit = rec.daily_quota_limit.filter(|&l| l > 0);
        let daily_exhausted = daily_limit.map(|l| used_today >= l).unwrap_or(false);
        let saved_mode = store::read_account_worker_mode_in(data_dir, &rec.id);
        let explicitly_stopped = saved_mode == "stopped";

        let worker_confirmed_offline = observe_offline_debounced(
            &worker_key,
            cfg.enabled && !explicitly_stopped && !boot_grace,
            cdp_alive.map(|alive| !alive),
            probe_seq,
        );

        if verify_active {
            out.push(account_candidate(
                rec.id.as_str(),
                rec.label.as_str(),
                rec.cdp_port,
                DoubaoAlertKind::VerificationRequired,
                "豆包账号触发二次验证",
                format!(
                    "「{}」(CDP {}) 出现人机/安全验证，已暂停派发新任务，请打开前台窗口手动完成验证。",
                    rec.label, rec.cdp_port
                ),
                rec.last_used_at.as_str(),
            ));
        } else if logged_in == Some(false) || (rec.status == "login_required" && logged_in != Some(true)) {
            out.push(account_candidate(
                rec.id.as_str(),
                rec.label.as_str(),
                rec.cdp_port,
                DoubaoAlertKind::LoginRequired,
                "豆包账号需要重新登录",
                format!(
                    "「{}」(CDP {}) 登录态已失效或尚未登录，请扫码重新登录。",
                    rec.label, rec.cdp_port
                ),
                rec.last_used_at.as_str(),
            ));
        } else if daily_exhausted || (rec.status == "exhausted" && (cooling || rec.auto_paused)) {
            let msg = if let Some(lim) = daily_limit.filter(|_| daily_exhausted) {
                format!(
                    "「{}」(CDP {}) 已达到今日参考上限（{}/{}），已自动暂停，次日自动恢复。",
                    rec.label, rec.cdp_port, used_today, lim
                )
            } else {
                format!(
                    "「{}」(CDP {}) 生图额度已耗尽，已自动暂停分配新任务。",
                    rec.label, rec.cdp_port
                )
            };
            out.push(account_candidate(
                rec.id.as_str(),
                rec.label.as_str(),
                rec.cdp_port,
                DoubaoAlertKind::QuotaExhausted,
                "豆包账号额度已耗尽",
                msg,
                rec.last_used_at.as_str(),
            ));
        } else if cooling && rec.status == "rate_limited" {
            out.push(account_candidate(
                rec.id.as_str(),
                rec.label.as_str(),
                rec.cdp_port,
                DoubaoAlertKind::RateLimited,
                "豆包账号触发频率限流",
                format!(
                    "「{}」(CDP {}) 请求过于频繁，冷却中（约剩 {} 秒），到期后自动恢复。",
                    rec.label, rec.cdp_port, rem_sec
                ),
                rec.last_used_at.as_str(),
            ));
        } else if cfg.enabled
            && !explicitly_stopped
            && !boot_grace
            && (worker_confirmed_offline
                || (rec.status == "error" && (cooling || rec.consecutive_fails > 0))
                || (rec.status == "offline" && cdp_alive.is_none() && (cooling || rec.consecutive_fails > 0)))
        {
            let detail = rec.last_error.trim();
            let msg = if !detail.is_empty() {
                format!("「{}」(CDP {}) 异常：{}", rec.label, rec.cdp_port, truncate_chars(detail, 110))
            } else {
                format!("「{}」(CDP {}) 工位连接中断，请检查或重启工位。", rec.label, rec.cdp_port)
            };
            out.push(account_candidate(
                rec.id.as_str(),
                rec.label.as_str(),
                rec.cdp_port,
                DoubaoAlertKind::ServiceError,
                "豆包工位离线或异常",
                msg,
                rec.last_used_at.as_str(),
            ));
        }
    }

    append_ark_candidates(ark_pool, &mut out);
    out
}

fn collect_candidates_from_live(
    cfg: &DoubaoMediaConfig,
    accounts: &[DoubaoAccountEntry],
    gateway: &GatewayStatus,
    ark_pool: &ArkPoolState,
    probe_seq: u64,
) -> Vec<AlertCandidate> {
    let mut out = Vec::new();
    let boot_grace = in_boot_grace();
    let gw_stopped = GATEWAY_MANUALLY_STOPPED.load(Ordering::SeqCst);

    let gw_confirmed_offline = observe_offline_debounced(
        "gateway",
        cfg.enabled && !gw_stopped && !boot_grace,
        Some(!gateway.running),
        probe_seq,
    );
    if gw_confirmed_offline {
        out.push(AlertCandidate {
            alert_key: "doubao_gateway:gateway:service_error".to_string(),
            kind: DoubaoAlertKind::ServiceError,
            title: "豆包本地媒体网关已离线".to_string(),
            message: format!("本地 HTTP 网关（端口 {}）当前无响应，请重启网关或检查端口占用。", cfg.gateway_port),
            source_kind: "doubao_gateway".to_string(),
            target_id: "gateway".to_string(),
            target_label: format!("本地网关 :{}", cfg.gateway_port),
            cdp_port: None,
            occurred_hint: String::new(),
        });
    }

    for acc in accounts {
        let worker_key = format!("worker:{}", acc.id);
        if !acc.enabled || acc.mode == "logging_in" {
            observe_offline_debounced(&worker_key, false, None, probe_seq);
            continue;
        }
        let verify_active = {
            let mut vt = verify_tracker_lock().lock().unwrap_or_else(|e| e.into_inner());
            vt.update(
                &acc.id,
                acc.status == "needs_verify",
                Some(acc.cdp_alive),
                acc.logged_in,
                acc.has_verification,
                probe_seq,
            )
        };
        let worker_confirmed_offline = observe_offline_debounced(
            &worker_key,
            cfg.enabled && acc.mode != "stopped" && !boot_grace,
            Some(!acc.cdp_alive),
            probe_seq,
        );
        if verify_active {
            out.push(account_candidate(
                acc.id.as_str(),
                acc.label.as_str(),
                acc.cdp_port,
                DoubaoAlertKind::VerificationRequired,
                "豆包账号触发二次验证",
                format!(
                    "「{}」(CDP {}) 出现人机/安全验证，已暂停派发新任务，请打开前台窗口手动完成验证。",
                    acc.label, acc.cdp_port
                ),
                acc.last_used_at.as_str(),
            ));
        } else if acc.status == "login_required" || acc.logged_in == Some(false) {
            out.push(account_candidate(
                acc.id.as_str(),
                acc.label.as_str(),
                acc.cdp_port,
                DoubaoAlertKind::LoginRequired,
                "豆包账号需要重新登录",
                format!(
                    "「{}」(CDP {}) 登录态已失效或尚未登录，请扫码重新登录。",
                    acc.label, acc.cdp_port
                ),
                acc.last_used_at.as_str(),
            ));
        } else if acc.status == "exhausted" {
            let msg = if let Some(lim) = acc.daily_quota.limit.filter(|&l| l > 0 && acc.daily_quota.used_today >= l) {
                format!(
                    "「{}」(CDP {}) 已达到今日参考上限（{}/{}），已自动暂停，次日自动恢复。",
                    acc.label, acc.cdp_port, acc.daily_quota.used_today, lim
                )
            } else {
                format!(
                    "「{}」(CDP {}) 生图额度已耗尽，已自动暂停分配新任务。",
                    acc.label, acc.cdp_port
                )
            };
            out.push(account_candidate(
                acc.id.as_str(),
                acc.label.as_str(),
                acc.cdp_port,
                DoubaoAlertKind::QuotaExhausted,
                "豆包账号额度已耗尽",
                msg,
                acc.last_used_at.as_str(),
            ));
        } else if acc.status == "rate_limited" && acc.cooldown_remaining_sec > 0 {
            out.push(account_candidate(
                acc.id.as_str(),
                acc.label.as_str(),
                acc.cdp_port,
                DoubaoAlertKind::RateLimited,
                "豆包账号触发频率限流",
                format!(
                    "「{}」(CDP {}) 请求过于频繁，冷却中（约剩 {} 秒），到期后自动恢复。",
                    acc.label, acc.cdp_port, acc.cooldown_remaining_sec
                ),
                acc.last_used_at.as_str(),
            ));
        } else if cfg.enabled
            && acc.mode != "stopped"
            && !boot_grace
            && (worker_confirmed_offline || acc.status == "error")
        {
            let detail = acc.last_error.trim();
            let msg = if !detail.is_empty() {
                format!("「{}」(CDP {}) 异常：{}", acc.label, acc.cdp_port, truncate_chars(detail, 110))
            } else {
                format!("「{}」(CDP {}) 工位连接中断，请检查或重启工位。", acc.label, acc.cdp_port)
            };
            out.push(account_candidate(
                acc.id.as_str(),
                acc.label.as_str(),
                acc.cdp_port,
                DoubaoAlertKind::ServiceError,
                "豆包工位离线或异常",
                msg,
                acc.last_used_at.as_str(),
            ));
        }
    }

    append_ark_candidates(ark_pool, &mut out);
    out
}

fn append_ark_candidates(ark_pool: &ArkPoolState, out: &mut Vec<AlertCandidate>) {
    for key in &ark_pool.keys {
        if !key.enabled {
            continue;
        }
        let label = if key.label.trim().is_empty() {
            key.masked_key.as_str()
        } else {
            key.label.as_str()
        };
        if key.status == "invalid" {
            out.push(AlertCandidate {
                alert_key: format!("ark_key:{}:service_error", key.id),
                kind: DoubaoAlertKind::ServiceError,
                title: "火山方舟密钥失效".to_string(),
                message: format!("密钥「{}」({}) 鉴权失效，请检查或更换 API Key。", label, key.masked_key),
                source_kind: "ark_key".to_string(),
                target_id: key.id.clone(),
                target_label: label.to_string(),
                cdp_port: None,
                occurred_hint: key.last_used_at.clone(),
            });
        } else if key.status == "exhausted" || key.auto_paused {
            let reason = if key.auto_pause_reason.trim().is_empty() {
                "余额或免费额度不足"
            } else {
                key.auto_pause_reason.trim()
            };
            out.push(AlertCandidate {
                alert_key: format!("ark_key:{}:quota_exhausted", key.id),
                kind: DoubaoAlertKind::QuotaExhausted,
                title: "火山方舟密钥额度耗尽".to_string(),
                message: format!("密钥「{}」({}) {}，已自动暂停。", label, key.masked_key, reason),
                source_kind: "ark_key".to_string(),
                target_id: key.id.clone(),
                target_label: label.to_string(),
                cdp_port: None,
                occurred_hint: key.last_used_at.clone(),
            });
        } else if key.cooldown_remaining_sec > 0 {
            if key.status == "rate_limited" {
                out.push(AlertCandidate {
                    alert_key: format!("ark_key:{}:rate_limited", key.id),
                    kind: DoubaoAlertKind::RateLimited,
                    title: "火山方舟密钥触发限流".to_string(),
                    message: format!(
                        "密钥「{}」({}) 触发频率限流，冷却中（约剩 {} 秒），到期后自动恢复。",
                        label, key.masked_key, key.cooldown_remaining_sec
                    ),
                    source_kind: "ark_key".to_string(),
                    target_id: key.id.clone(),
                    target_label: label.to_string(),
                    cdp_port: None,
                    occurred_hint: key.last_used_at.clone(),
                });
            } else if key.status == "error" {
                out.push(AlertCandidate {
                    alert_key: format!("ark_key:{}:service_error", key.id),
                    kind: DoubaoAlertKind::ServiceError,
                    title: "火山方舟密钥调用异常".to_string(),
                    message: format!(
                        "密钥「{}」({}) 临时异常，冷却中（约剩 {} 秒）。",
                        label, key.masked_key, key.cooldown_remaining_sec
                    ),
                    source_kind: "ark_key".to_string(),
                    target_id: key.id.clone(),
                    target_label: label.to_string(),
                    cdp_port: None,
                    occurred_hint: key.last_used_at.clone(),
                });
            }
        }
    }
}

fn account_candidate(
    id: &str,
    label: &str,
    cdp_port: u16,
    kind: DoubaoAlertKind,
    title: &str,
    message: String,
    occurred_hint: &str,
) -> AlertCandidate {
    AlertCandidate {
        alert_key: format!("doubao_account:{}:{}", id, kind.as_str()),
        kind,
        title: title.to_string(),
        message,
        source_kind: "doubao_account".to_string(),
        target_id: id.to_string(),
        target_label: format!("{label} (:{cdp_port})"),
        cdp_port: Some(cdp_port),
        occurred_hint: occurred_hint.to_string(),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn ensure_audio_thread(app: &AppHandle) {
    if AUDIO_THREAD_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let app_handle = app.clone();
    std::thread::Builder::new()
        .name("doubao-media-alert-audio".to_string())
        .spawn(move || {
            let sched = audio_sched();
            let mut last_played_gen: u64 = 0;
            loop {
                let cmd = {
                    let mut guard = sched.state.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        match guard.clone() {
                            AudioCommand::Shutdown => return,
                            AudioCommand::Idle => {
                                last_played_gen = 0;
                                guard = sched.cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                            }
                            AudioCommand::Once { generation, path } => {
                                *guard = AudioCommand::Idle;
                                break AudioCommand::Once { generation, path };
                            }
                            AudioCommand::Loop {
                                generation,
                                path,
                                interval,
                            } => {
                                if last_played_gen != generation {
                                    last_played_gen = generation;
                                    break AudioCommand::Loop {
                                        generation,
                                        path,
                                        interval,
                                    };
                                }
                                let (next_guard, wait_res) = sched
                                    .cvar
                                    .wait_timeout(guard, interval)
                                    .unwrap_or_else(|e| e.into_inner());
                                guard = next_guard;
                                if wait_res.timed_out()
                                    && let AudioCommand::Loop {
                                        generation: cur_gen,
                                        path: cur_path,
                                        interval: cur_interval,
                                    } = guard.clone()
                                    && cur_gen == generation
                                {
                                    break AudioCommand::Loop {
                                        generation: cur_gen,
                                        path: cur_path,
                                        interval: cur_interval,
                                    };
                                }
                            }
                        }
                    }
                };

                match cmd {
                    AudioCommand::Once { generation, path }
                    | AudioCommand::Loop {
                        generation, path, ..
                    } => {
                        play_sound_on_main(&app_handle, path, generation);
                    }
                    AudioCommand::Idle | AudioCommand::Shutdown => {}
                }
            }
        })
        .ok();
}

fn play_sound_on_main(app: &AppHandle, path: PathBuf, expected_gen: u64) {
    let _ = app.run_on_main_thread(move || {
        if AUDIO_GEN.load(Ordering::SeqCst) != expected_gen {
            return;
        }
        platform_audio::play_exclusive(&path);
    });
}

fn stop_sound_on_main(app: &AppHandle) {
    let _ = app.run_on_main_thread(|| {
        platform_audio::stop_exclusive();
    });
}

#[cfg(target_os = "macos")]
mod platform_audio {
    use std::cell::RefCell;
    use std::path::Path;

    use objc2::AnyThread;
    use objc2::rc::Retained;
    use objc2_app_kit::NSSound;
    use objc2_foundation::NSString;

    thread_local! {
        /// 全局唯一正在播放的异常警告音（严格保证同时最多 1 条声音）。
        static ACTIVE_SOUND: RefCell<Option<Retained<NSSound>>> = const { RefCell::new(None) };
    }

    pub(crate) fn stop_exclusive() {
        ACTIVE_SOUND.with(|slot| {
            if let Ok(mut guard) = slot.try_borrow_mut()
                && let Some(prev) = guard.take()
            {
                let _ = prev.stop();
            }
        });
    }

    pub(crate) fn play_exclusive(path: &Path) {
        if objc2::MainThreadMarker::new().is_none() {
            return;
        }
        stop_exclusive();
        let path_str = path.to_string_lossy();
        let ns_path = NSString::from_str(&path_str);
        let Some(sound) = NSSound::initWithContentsOfFile_byReference(NSSound::alloc(), &ns_path, true)
        else {
            crate::applog::log_line!("[doubao-media:alert] 加载提示音失败：{path_str}");
            return;
        };
        sound.setLoops(false);
        sound.setVolume(0.92);
        let played = sound.play();
        if !played {
            crate::applog::log_line!("[doubao-media:alert] 提示音播放返回 false：{path_str}");
            return;
        }
        ACTIVE_SOUND.with(|slot| {
            if let Ok(mut guard) = slot.try_borrow_mut() {
                *guard = Some(sound);
            }
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod platform_audio {
    use std::path::Path;

    pub(crate) fn stop_exclusive() {}
    pub(crate) fn play_exclusive(_path: &Path) {}
}
