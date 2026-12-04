//! Codex 桌面端（26.1103 起）把侧栏的本地项目和会话归属按登录账号分桶，保存在
//! `.codex-global-state.json` 的 `electron-account-renderer-state-v1`：
//! `owner = sha256(JSON.stringify([userId, accountId]))`，当前账号的状态放在顶层，
//! 其他账号的收在 `inactive[owner].globals`。目标账号在本机没有快照时，侧栏就是「没有项目」。
//!
//! 切换账号时把本地项目、排序和会话归属并进目标账号的状态，并补齐 App Server 的项目索引。
//! 云端项目、远程项目和账号级设置留在各自账号。只在 Codex 桌面端已退出时调用。

use chrono::Utc;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

type JsonMap = Map<String, Value>;

const STATE_FILE: &str = ".codex-global-state.json";
const BACKUP_DIR: &str = ".account-switcher-backups";
const BACKUP_PREFIX: &str = "codex-global-state-";
const BACKUP_SUFFIX: &str = ".backup";
const KEPT_BACKUPS: usize = 5;

const SCOPES: &str = "electron-account-renderer-state-v1";
/// 后续版本改用的账号标记；出现时本地项目已由 Codex 自己跨账号保留，这里不再介入。
const NEWER_OWNER_MARKER: &str = "electron-renderer-content-owner";

const LOCAL_PROJECTS: &str = "local-projects";
const PROJECT_ID_MAP: &str = "app-server-project-id-by-legacy-project-id-by-host";
const PROJECT_MIGRATION: &str = "app-server-projects-migration-by-host";
const PENDING_DELETIONS: &str = "app-server-pending-project-deletions-by-host";
const PROJECT_ORDER: &str = "project-order";
const SELECTED_PROJECT: &str = "selected-project";
const PROJECT_APPEARANCES: &str = "project-appearances";
const PINNED_PROJECTS: &str = "pinned-project-ids";
const PROJECT_THREAD_ORDERS: &str = "sidebar-project-thread-orders";
const THREAD_ASSIGNMENTS: &str = "thread-project-assignments";
const THREAD_HOSTS: &str = "thread-project-membership-host-ids";
const PROJECTLESS_THREADS: &str = "projectless-thread-ids";

const OBJECT_KEYS: [&str; 7] = [
    LOCAL_PROJECTS,
    PROJECT_ID_MAP,
    PROJECT_MIGRATION,
    PROJECT_APPEARANCES,
    PROJECT_THREAD_ORDERS,
    THREAD_ASSIGNMENTS,
    THREAD_HOSTS,
];
const ARRAY_KEYS: [&str; 3] = [PROJECT_ORDER, PINNED_PROJECTS, PROJECTLESS_THREADS];
/// 带有这些字段的本地项目绑定了某个 ChatGPT 账号的云端项目，不跨账号带。
const CLOUD_PROJECT_FIELDS: [&str; 4] = [
    "chatGptBacking",
    "chatGptBackingCreation",
    "retiredChatGptBacking",
    "chatGptBackingRecoveryPending",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CarryOutcome {
    /// 没有状态文件，或这个版本的 Codex 不按账号分桶。
    #[default]
    NotAccountScoped,
    /// 目标凭据不是 ChatGPT 登录（API Key），Codex 不会为它建立账号状态。
    NoChatGptIdentity,
    Unchanged,
    Updated,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LocalProjectCarryReport {
    pub(crate) outcome: CarryOutcome,
    pub(crate) projects_added: usize,
    pub(crate) projects_removed: usize,
    pub(crate) threads_regrouped: usize,
    pub(crate) threads_indexed: usize,
    pub(crate) total_projects: usize,
    pub(crate) backup_path: Option<PathBuf>,
}

impl LocalProjectCarryReport {
    fn skipped(outcome: CarryOutcome) -> Self {
        Self {
            outcome,
            ..Self::default()
        }
    }

    pub(crate) fn changed(&self) -> bool {
        self.outcome == CarryOutcome::Updated
    }

    pub(crate) fn summary(&self) -> String {
        match self.outcome {
            CarryOutcome::NotAccountScoped => {
                "Codex 桌面端未按账号保存项目，无需同步本地项目".to_string()
            }
            CarryOutcome::NoChatGptIdentity => {
                "目标账号不是 ChatGPT 登录，未同步 Codex 本地项目".to_string()
            }
            CarryOutcome::Unchanged => {
                format!("Codex 本地项目已是最新（{} 个项目）", self.total_projects)
            }
            CarryOutcome::Updated => {
                let mut parts = Vec::new();
                if self.projects_added > 0 {
                    parts.push(format!("带入 {} 个项目", self.projects_added));
                }
                if self.projects_removed > 0 {
                    parts.push(format!("清理 {} 个已删除项目", self.projects_removed));
                }
                if self.threads_regrouped > 0 {
                    parts.push(format!("恢复 {} 个会话的项目归属", self.threads_regrouped));
                }
                if self.threads_indexed > 0 {
                    parts.push(format!("补齐 {} 条会话的项目索引", self.threads_indexed));
                }
                if parts.is_empty() {
                    parts.push("更新项目排序与显示".to_string());
                }
                format!(
                    "已同步 Codex 本地项目到目标账号：{}，共 {} 个项目",
                    parts.join("、"),
                    self.total_projects
                )
            }
        }
    }
}

/// 按目标账号的 auth.json 同步；调用方保证 Codex 桌面端已退出。
pub(crate) fn carry_local_projects_for_auth(
    codex_home: &Path,
    auth_json: &str,
) -> Result<LocalProjectCarryReport, String> {
    let Some(owner) = desktop_owner_key(auth_json) else {
        return Ok(LocalProjectCarryReport::skipped(
            CarryOutcome::NoChatGptIdentity,
        ));
    };
    carry_local_projects_to_owner(codex_home, &owner)
}

/// 与 Codex 桌面端一致：取 access token 里的账号身份，
/// `sha256(JSON.stringify([userId, accountId]))`。
pub(crate) fn desktop_owner_key(auth_json: &str) -> Option<String> {
    let auth: Value = serde_json::from_str(auth_json).ok()?;
    if auth.get("auth_mode").and_then(Value::as_str) == Some("apikey") {
        return None;
    }
    let claims = auth
        .pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .and_then(super::auth::decode_jwt_claims)?;
    claims
        .get("exp")
        .and_then(Value::as_u64)
        .filter(|exp| *exp > 0)?;
    let identity = claims.get("https://api.openai.com/auth")?;
    let claim = |preferred: &str, fallback: &str| {
        [preferred, fallback]
            .into_iter()
            .find_map(|name| identity.get(name).and_then(Value::as_str))
            .filter(|value| !value.is_empty())
    };
    let account_id = claim("chatgpt_account_id", "account_id")?;
    let user_id = claim("user_id", "chatgpt_user_id")?;
    Some(owner_key(user_id, account_id))
}

fn owner_key(user_id: &str, account_id: &str) -> String {
    let principal = Value::Array(vec![json!(user_id), json!(account_id)]).to_string();
    format!("{:x}", Sha256::digest(principal.as_bytes()))
}

pub(crate) fn carry_local_projects_to_owner(
    codex_home: &Path,
    target_owner: &str,
) -> Result<LocalProjectCarryReport, String> {
    let state_path = codex_home.join(STATE_FILE);
    let original = match fs::symlink_metadata(&state_path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(format!(
                "拒绝通过符号链接读写 Codex 桌面状态: {}",
                state_path.display()
            ));
        }
        Ok(_) => {
            fs::read(&state_path).map_err(|error| format!("读取 Codex 桌面状态失败: {error}"))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LocalProjectCarryReport::default());
        }
        Err(error) => return Err(format!("读取 Codex 桌面状态失败: {error}")),
    };
    let mut state: Value = serde_json::from_slice(&original)
        .map_err(|error| format!("Codex 桌面状态解析失败: {error}"))?;
    let root = state
        .as_object_mut()
        .ok_or_else(|| "Codex 桌面状态不是 JSON 对象".to_string())?;
    if root.contains_key(NEWER_OWNER_MARKER) {
        return Ok(LocalProjectCarryReport::default());
    }
    let Some(scopes) = root.get(SCOPES) else {
        return Ok(LocalProjectCarryReport::default());
    };
    let (owner, inactive) = parse_scopes(scopes)?;
    let target_is_live = owner.as_deref() == Some(target_owner);

    let snapshot_view = |entry: &Value| {
        entry
            .get("globals")
            .and_then(Value::as_object)
            .map(managed_view)
            .unwrap_or_default()
    };

    let target = if target_is_live {
        managed_view(root)
    } else {
        inactive
            .get(target_owner)
            .map(snapshot_view)
            .unwrap_or_default()
    };
    // 顶层是刚用过的账号留下的状态，最新，优先级最高。
    let live = (!target_is_live)
        .then(|| managed_view(root))
        .filter(|view| !view.is_empty());
    let mut others = inactive
        .iter()
        .filter(|(key, _)| key.as_str() != target_owner)
        .map(|(_, entry)| snapshot_view(entry))
        .collect::<Vec<_>>();
    // 项目多的旧快照排前面，排序结果更接近用户原来的主账号。
    others.sort_by_key(|view| std::cmp::Reverse(object(view, LOCAL_PROJECTS).map_or(0, Map::len)));

    let registry = read_project_registry(codex_home);
    let merged = merge_local_organization(
        &target,
        live.as_ref(),
        &others.iter().collect::<Vec<_>>(),
        registry.as_ref(),
    )?;
    let mut report = LocalProjectCarryReport {
        outcome: CarryOutcome::Unchanged,
        projects_added: merged.projects_added,
        projects_removed: merged.projects_removed,
        threads_regrouped: merged.threads_regrouped,
        threads_indexed: 0,
        total_projects: merged.total_projects,
        backup_path: None,
    };
    if merged.globals != target {
        let destination = if target_is_live {
            root
        } else {
            root.get_mut(SCOPES)
                .and_then(|scopes| scopes.get_mut("inactive"))
                .and_then(Value::as_object_mut)
                .map(|inactive| {
                    inactive
                        .entry(target_owner.to_string())
                        .or_insert_with(|| json!({ "atoms": {}, "globals": {} }))
                })
                .and_then(|entry| entry.get_mut("globals"))
                .and_then(Value::as_object_mut)
                .ok_or_else(|| "Codex 账号状态结构不受支持".to_string())?
        };
        for key in OBJECT_KEYS
            .into_iter()
            .chain(ARRAY_KEYS)
            .chain([SELECTED_PROJECT])
        {
            match merged.globals.get(key) {
                Some(value) => {
                    destination.insert(key.to_string(), value.clone());
                }
                None => {
                    destination.remove(key);
                }
            }
        }

        let updated = serde_json::to_vec(&state)
            .map_err(|error| format!("序列化 Codex 桌面状态失败: {error}"))?;
        report.backup_path = Some(write_state_with_backup(
            codex_home,
            &state_path,
            &original,
            &updated,
        )?);
        report.outcome = CarryOutcome::Updated;
    }

    // 即使目标快照已经完整，也要检查 App Server 的索引。Codex 的归属迁移受账号功能开关控制。
    if let Some(registry) = registry {
        report.threads_indexed = super::codex_sessions::restore_local_project_assignments(
            &registry.db_path,
            &merged.index_assignments,
        )?;
        if report.threads_indexed > 0 {
            report.outcome = CarryOutcome::Updated;
        }
    }
    Ok(report)
}

fn parse_scopes(scopes: &Value) -> Result<(Option<String>, &JsonMap), String> {
    let unsupported = || "Codex 账号状态结构不受支持，已跳过本地项目同步".to_string();
    let scopes = scopes.as_object().ok_or_else(unsupported)?;
    let owner = match scopes.get("owner") {
        None | Some(Value::Null) => None,
        Some(Value::String(owner)) => Some(owner.clone()),
        Some(_) => return Err(unsupported()),
    };
    let inactive = scopes
        .get("inactive")
        .and_then(Value::as_object)
        .ok_or_else(unsupported)?;
    let well_formed = inactive.values().all(|entry| {
        entry.get("atoms").is_some_and(Value::is_object)
            && entry.get("globals").is_some_and(Value::is_object)
    });
    if !well_formed {
        return Err(unsupported());
    }
    Ok((owner, inactive))
}

/// 只取本模块会读到的键。`PENDING_DELETIONS` 只读不写。
fn managed_view(source: &JsonMap) -> JsonMap {
    OBJECT_KEYS
        .into_iter()
        .chain(ARRAY_KEYS)
        .chain([PENDING_DELETIONS, SELECTED_PROJECT])
        .filter_map(|key| {
            source
                .get(key)
                .filter(|value| !value.is_null())
                .map(|value| (key.to_string(), value.clone()))
        })
        .collect()
}

fn object<'a>(source: &'a JsonMap, key: &str) -> Option<&'a JsonMap> {
    source.get(key).and_then(Value::as_object)
}

fn strings<'a>(source: &'a JsonMap, key: &str) -> impl Iterator<Item = &'a str> {
    source
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// 每个「local:<codex home>」下的子表；远程主机的不看。
fn local_host_maps<'a>(
    source: &'a JsonMap,
    key: &str,
) -> impl Iterator<Item = (&'a String, &'a JsonMap)> {
    object(source, key)
        .into_iter()
        .flatten()
        .filter(|(host, _)| host.starts_with("local:"))
        .filter_map(|(host, value)| Some((host, value.as_object()?)))
}

fn is_local_project(id: &str, entry: &Value) -> bool {
    let Some(entry) = entry.as_object() else {
        return false;
    };
    !id.starts_with("g-p-")
        && entry.get("name").is_some_and(Value::is_string)
        && entry
            .get("rootPaths")
            .and_then(Value::as_array)
            .is_some_and(|paths| paths.iter().all(Value::is_string))
        && CLOUD_PROJECT_FIELDS
            .iter()
            .all(|field| entry.get(*field).is_none_or(Value::is_null))
}

fn updated_at(entry: &Value) -> f64 {
    entry
        .get("updatedAt")
        .and_then(Value::as_f64)
        .unwrap_or_default()
}

fn local_assignment_project(assignment: &Value) -> Option<&str> {
    (assignment.get("projectKind").and_then(Value::as_str) == Some("local")
        && assignment.get("projectOrigin").is_none())
    .then(|| assignment.get("projectId").and_then(Value::as_str))
    .flatten()
}

/// 归属和无项目标记同时存在时，以该快照里的明确归属为准。
fn unassigned_local_threads(source: &JsonMap) -> impl Iterator<Item = &str> {
    let assignments = object(source, THREAD_ASSIGNMENTS);
    let hosts = object(source, THREAD_HOSTS);
    strings(source, PROJECTLESS_THREADS).filter(move |thread| {
        assignments.is_none_or(|assignments| !assignments.contains_key(*thread))
            && hosts
                .and_then(|hosts| hosts.get(*thread))
                .is_none_or(|host| host.as_str() == Some("local"))
    })
}

fn ensure_target_shapes(target: &JsonMap) -> Result<(), String> {
    let mismatched = OBJECT_KEYS
        .iter()
        .any(|key| target.get(*key).is_some_and(|value| !value.is_object()))
        || ARRAY_KEYS
            .iter()
            .any(|key| target.get(*key).is_some_and(|value| !value.is_array()));
    if mismatched {
        return Err("目标账号的 Codex 项目状态结构不受支持，已跳过本地项目同步".to_string());
    }
    Ok(())
}

/// 用户已点删除、还在撤销窗口里的项目：旧编号和 app-server 编号都记下，不再带给别的账号。
fn pending_deletion_ids<'a>(sources: impl Iterator<Item = &'a JsonMap>) -> HashSet<String> {
    let mut blocked = HashSet::new();
    for source in sources {
        for (_, deletions) in local_host_maps(source, PENDING_DELETIONS) {
            for (legacy_id, deletion) in deletions {
                blocked.insert(legacy_id.clone());
                if let Some(server_id) = deletion.get("projectId").and_then(Value::as_str) {
                    blocked.insert(server_id.to_string());
                }
            }
        }
    }
    blocked
}

struct MergeResult {
    globals: JsonMap,
    projects_added: usize,
    projects_removed: usize,
    threads_regrouped: usize,
    total_projects: usize,
    index_assignments: HashMap<String, String>,
}

/// 把其他账号的本地项目并进目标账号的状态。优先级：`live`（刚用过的账号）> 目标账号原有
/// > `others`（更早的快照）。除了 app-server 已确认删除的项目，目标账号原有内容只增不减。
fn merge_local_organization(
    target: &JsonMap,
    live: Option<&JsonMap>,
    others: &[&JsonMap],
    registry: Option<&ProjectRegistry>,
) -> Result<MergeResult, String> {
    ensure_target_shapes(target)?;
    let donors = live
        .map(|view| (view, true))
        .into_iter()
        .chain(others.iter().map(|view| (*view, false)))
        .collect::<Vec<_>>();
    let blocked =
        pending_deletion_ids(std::iter::once(target).chain(donors.iter().map(|(view, _)| *view)));

    let mut projects = object(target, LOCAL_PROJECTS).cloned().unwrap_or_default();
    let mut id_map = object(target, PROJECT_ID_MAP).cloned().unwrap_or_default();

    // 在别的账号下删掉的项目，app-server 里已经没有了，目标账号的旧副本一并清掉。
    let removed = projects
        .iter()
        .filter(|(id, entry)| {
            is_local_project(id, entry)
                && registry.is_some_and(|registry| registry.confirmed_deleted(id))
        })
        .map(|(id, _)| id.clone())
        .collect::<HashSet<_>>();
    projects.retain(|id, _| !removed.contains(id));

    let mut added = Vec::new();
    let mut shareable_by_donor = Vec::with_capacity(donors.len());
    for (donor, is_live) in &donors {
        let mut shareable = HashSet::new();
        for (id, entry) in object(donor, LOCAL_PROJECTS).into_iter().flatten() {
            if !is_local_project(id, entry) || blocked.contains(id) {
                continue;
            }
            let server_id = registry
                .and_then(|registry| registry.idempotency.get(id))
                .map(String::as_str)
                .or_else(|| {
                    local_host_maps(donor, PROJECT_ID_MAP)
                        .find_map(|(_, mapping)| mapping.get(id).and_then(Value::as_str))
                });
            if let Some(server_id) = server_id {
                let deleted =
                    registry.is_some_and(|registry| !registry.project_ids.contains(server_id));
                if deleted || blocked.contains(server_id) {
                    continue;
                }
            }
            shareable.insert(id.clone());
            match projects.get(id) {
                None => {
                    projects.insert(id.clone(), entry.clone());
                    added.push(id.clone());
                }
                // 刚用过的账号里改过名称或目录，以较新的为准。
                Some(existing)
                    if *is_live
                        && is_local_project(id, existing)
                        && updated_at(entry) > updated_at(existing) =>
                {
                    projects.insert(id.clone(), entry.clone());
                }
                Some(_) => {}
            }
            for (host, mapping) in local_host_maps(donor, PROJECT_ID_MAP) {
                let Some(server_id) = mapping.get(id) else {
                    continue;
                };
                let slot = id_map
                    .entry(host.clone())
                    .or_insert_with(|| Value::Object(JsonMap::new()));
                if let Some(slot) = slot.as_object_mut() {
                    slot.entry(id.clone()).or_insert_with(|| server_id.clone());
                }
            }
        }
        shareable_by_donor.push(shareable);
    }
    // `live` 存在时排在 donors 最前面。
    let live = live.map(|view| (view, &shareable_by_donor[0]));

    // 排序：刚用过的账号的顺序在前，然后是目标账号原有的，最后是旧快照里的。
    let mut order = Vec::new();
    let mut ordered = HashSet::new();
    if let Some((live, shareable)) = live {
        for id in strings(live, PROJECT_ORDER) {
            if shareable.contains(id) && ordered.insert(id.to_string()) {
                order.push(json!(id));
            }
        }
    }
    for value in target
        .get(PROJECT_ORDER)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match value.as_str() {
            Some(id) if removed.contains(id) || !ordered.insert(id.to_string()) => {}
            _ => order.push(value.clone()),
        }
    }
    for ((donor, is_live), shareable) in donors.iter().zip(&shareable_by_donor) {
        if *is_live {
            continue;
        }
        for id in strings(donor, PROJECT_ORDER) {
            if shareable.contains(id) && ordered.insert(id.to_string()) {
                order.push(json!(id));
            }
        }
    }
    for id in &added {
        if ordered.insert(id.clone()) {
            order.push(json!(id));
        }
    }

    let mut selected = target
        .get(SELECTED_PROJECT)
        .filter(|selected| local_selection(selected).is_none_or(|id| !removed.contains(id)))
        .cloned();
    if let Some((live, shareable)) = live
        && let Some(live_selected) = live
            .get(SELECTED_PROJECT)
            .filter(|selected| local_selection(selected).is_some_and(|id| shareable.contains(id)))
    {
        selected = Some(live_selected.clone());
    }

    // 置顶：刚用过的账号认识的项目，置顶与否跟它走；其余保持目标账号原样。
    let mut pins = target
        .get(PINNED_PROJECTS)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    pins.retain(|value| value.as_str().is_none_or(|id| !removed.contains(id)));
    if let Some((live, shareable)) = live
        && live.get(PINNED_PROJECTS).is_some_and(Value::is_array)
    {
        let live_pins = strings(live, PINNED_PROJECTS)
            .filter(|id| shareable.contains(*id))
            .collect::<Vec<_>>();
        pins.retain(|value| {
            value
                .as_str()
                .is_none_or(|id| !shareable.contains(id) || live_pins.contains(&id))
        });
        for id in live_pins {
            if !pins.iter().any(|value| value.as_str() == Some(id)) {
                pins.push(json!(id));
            }
        }
    }

    let merge_by_project = |key: &str| {
        let mut merged = object(target, key).cloned().unwrap_or_default();
        merged.retain(|id, _| !removed.contains(id));
        for ((donor, is_live), shareable) in donors.iter().zip(&shareable_by_donor) {
            for (id, value) in object(donor, key).into_iter().flatten() {
                if !shareable.contains(id) {
                    continue;
                }
                if *is_live {
                    merged.insert(id.clone(), value.clone());
                } else {
                    merged.entry(id.clone()).or_insert_with(|| value.clone());
                }
            }
        }
        merged
    };
    let appearances = merge_by_project(PROJECT_APPEARANCES);
    let thread_orders = merge_by_project(PROJECT_THREAD_ORDERS);

    // 尚未读取 App Server 的快照会自动把未识别的聊天记作无项目。只有完成归属迁移
    // 的快照才能据此阻止旧归属合并。
    let latest = live.map_or(target, |(view, _)| view);
    let latest_assignments = object(latest, THREAD_ASSIGNMENTS);
    let no_recent_assignment = |thread: &&str| {
        latest_assignments
            .and_then(|assignments| assignments.get(*thread))
            .and_then(local_assignment_project)
            .is_none()
    };
    let sources = std::iter::once(target).chain(donors.iter().map(|(view, _)| *view));
    let kept_projectless = registry
        .map(|_| {
            sources
                .clone()
                .filter(|view| {
                    local_host_maps(view, PROJECT_MIGRATION).any(|(_, record)| {
                        record.get("threadAssignmentsReadMigrated") == Some(&Value::Bool(true))
                            && record.get("threadAssignmentsMigrated") == Some(&Value::Bool(true))
                    })
                })
                .flat_map(unassigned_local_threads)
                .filter(no_recent_assignment)
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();
    let mut assignments = object(target, THREAD_ASSIGNMENTS)
        .cloned()
        .unwrap_or_default();
    let mut hosts = object(target, THREAD_HOSTS).cloned().unwrap_or_default();
    let mut touched = BTreeSet::new();
    assignments.retain(|thread, assignment| {
        let stale = local_assignment_project(assignment)
            .is_some_and(|id| removed.contains(id) || kept_projectless.contains(thread.as_str()));
        if stale {
            touched.insert(thread.clone());
        }
        !stale
    });
    for ((donor, is_live), shareable) in donors.iter().zip(&shareable_by_donor) {
        let donor_hosts = object(donor, THREAD_HOSTS);
        for (thread, assignment) in object(donor, THREAD_ASSIGNMENTS).into_iter().flatten() {
            let donor_host = donor_hosts.and_then(|hosts| hosts.get(thread));
            if kept_projectless.contains(thread.as_str())
                || donor_host.is_some_and(|host| host.as_str() != Some("local"))
                || hosts
                    .get(thread)
                    .is_some_and(|host| host.as_str() != Some("local"))
                || !local_assignment_project(assignment).is_some_and(|id| shareable.contains(id))
            {
                continue;
            }
            match assignments.get(thread) {
                Some(existing) if existing == assignment => continue,
                // 目标账号的远程 / 云端归属不动；旧快照不覆盖目标账号已有的归属。
                Some(existing) if !*is_live || local_assignment_project(existing).is_none() => {
                    continue;
                }
                _ => {}
            }
            assignments.insert(thread.clone(), assignment.clone());
            if let Some(host) = donor_host {
                hosts.insert(thread.clone(), host.clone());
            }
            touched.insert(thread.clone());
        }
    }
    let projectless = target
        .get(PROJECTLESS_THREADS)
        .and_then(Value::as_array)
        .map(|threads| {
            threads
                .iter()
                .filter(|value| {
                    value
                        .as_str()
                        .is_none_or(|id| !(touched.contains(id) && assignments.contains_key(id)))
                })
                .cloned()
                .collect::<Vec<_>>()
        });

    let mut index_assignments = HashMap::new();
    if let Some(registry) = registry {
        // NULL 也可能是主动移出项目的结果。旧快照的无项目标记有歧义时，保留共享索引。
        let unassigned = sources
            .flat_map(unassigned_local_threads)
            .filter(no_recent_assignment)
            .collect::<HashSet<_>>();
        for (thread, assignment) in &assignments {
            if unassigned.contains(thread.as_str())
                || hosts
                    .get(thread)
                    .is_some_and(|host| host.as_str() != Some("local"))
            {
                continue;
            }
            let Some(project_id) = local_assignment_project(assignment) else {
                continue;
            };
            let Some(server_id) = registry.idempotency.get(project_id) else {
                continue;
            };
            if projects
                .get(project_id)
                .is_some_and(|entry| is_local_project(project_id, entry))
                && registry.project_ids.contains(server_id)
                && !blocked.contains(project_id)
                && !blocked.contains(server_id)
            {
                index_assignments.insert(thread.clone(), server_id.clone());
            }
        }
    }

    let mut globals = target.clone();
    let mut put_object = |key: &str, value: JsonMap| {
        if !value.is_empty() || target.contains_key(key) {
            globals.insert(key.to_string(), Value::Object(value));
        }
    };
    let total_projects = projects
        .iter()
        .filter(|(id, entry)| is_local_project(id, entry))
        .count();
    put_object(LOCAL_PROJECTS, projects);
    put_object(PROJECT_ID_MAP, id_map);
    put_object(PROJECT_APPEARANCES, appearances);
    put_object(PROJECT_THREAD_ORDERS, thread_orders);
    put_object(THREAD_ASSIGNMENTS, assignments);
    put_object(THREAD_HOSTS, hosts);
    let mut put_array = |key: &str, value: Vec<Value>| {
        if !value.is_empty() || target.contains_key(key) {
            globals.insert(key.to_string(), Value::Array(value));
        }
    };
    put_array(PROJECT_ORDER, order);
    put_array(PINNED_PROJECTS, pins);
    if let Some(projectless) = projectless {
        put_array(PROJECTLESS_THREADS, projectless);
    }
    match selected {
        Some(selected) => {
            globals.insert(SELECTED_PROJECT.to_string(), selected);
        }
        None => {
            globals.remove(SELECTED_PROJECT);
        }
    }
    if !touched.is_empty() {
        mark_assignments_pending(&mut globals, &touched);
    }

    Ok(MergeResult {
        globals,
        projects_added: added.len(),
        projects_removed: removed.len(),
        threads_regrouped: touched.len(),
        total_projects,
        index_assignments,
    })
}

fn local_selection(selected: &Value) -> Option<&str> {
    (selected.get("type").and_then(Value::as_str) == Some("local"))
        .then(|| selected.get("projectId").and_then(Value::as_str))
        .flatten()
}

/// 与 Codex 自己改动归属时的记账一致：归属变过的会话标记为待同步到 app-server，
/// 该功能开启后由 Codex 自己补推。
fn mark_assignments_pending(globals: &mut JsonMap, touched: &BTreeSet<String>) {
    let Some(migration) = globals
        .get_mut(PROJECT_MIGRATION)
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    for (host, record) in migration.iter_mut() {
        let Some(record) = record
            .as_object_mut()
            .filter(|_| host.starts_with("local:"))
        else {
            continue;
        };
        let mut pending = record
            .get("pendingThreadAssignmentIds")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for thread in touched {
            if !pending
                .iter()
                .any(|value| value.as_str() == Some(thread.as_str()))
            {
                pending.push(json!(thread));
            }
        }
        record.insert("threadAssignmentsMigrated".to_string(), json!(false));
        record.insert("pendingThreadAssignmentIds".to_string(), json!(pending));
    }
}

/// app-server 里的项目登记表：现存项目，以及「旧编号 → 项目」的导入记录。
/// 导入记录在项目删除后仍保留，据此能确认一个项目是被删掉的而不是还没导入。
struct ProjectRegistry {
    db_path: PathBuf,
    project_ids: HashSet<String>,
    idempotency: HashMap<String, String>,
}

impl ProjectRegistry {
    fn confirmed_deleted(&self, legacy_id: &str) -> bool {
        self.idempotency
            .get(legacy_id)
            .is_some_and(|server_id| !self.project_ids.contains(server_id))
    }
}

/// 读不到登记表时返回 `None`：不做删除判断，只做合并。
fn read_project_registry(codex_home: &Path) -> Option<ProjectRegistry> {
    let db_path = latest_state_db(codex_home)?;
    let connection = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    connection.busy_timeout(Duration::from_secs(2)).ok()?;
    let project_ids = connection
        .prepare("SELECT id FROM projects")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<HashSet<_>, _>>()
        })
        .ok()?;
    let idempotency = connection
        .prepare("SELECT key, project_id FROM project_idempotency_keys")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<HashMap<String, String>, _>>()
        })
        .unwrap_or_default();
    Some(ProjectRegistry {
        db_path,
        project_ids,
        idempotency,
    })
}

/// `state_<n>.sqlite` 取版本号最大的；Codex 升级库版本后旧文件可能还留在原地。
fn latest_state_db(codex_home: &Path) -> Option<PathBuf> {
    [codex_home.join("sqlite"), codex_home.to_path_buf()]
        .iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let version = name
                .to_str()?
                .strip_prefix("state_")?
                .strip_suffix(".sqlite")?
                .parse::<u32>()
                .ok()?;
            entry
                .file_type()
                .ok()
                .filter(|kind| kind.is_file())
                .map(|_| (version, entry.path()))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, path)| path)
}

fn write_state_with_backup(
    codex_home: &Path,
    state_path: &Path,
    original: &[u8],
    updated: &[u8],
) -> Result<PathBuf, String> {
    let backup_dir = codex_home.join(BACKUP_DIR);
    fs::create_dir_all(&backup_dir)
        .map_err(|error| format!("创建 Codex 桌面状态备份目录失败: {error}"))?;
    // 不用 .json 扩展名：恢复 auth.json 备份时按扩展名找最新的 .json。
    let backup_path = backup_dir.join(format!(
        "{BACKUP_PREFIX}{}{BACKUP_SUFFIX}",
        Utc::now().format("%Y%m%d%H%M%S")
    ));
    super::write_private_file(&backup_path, original)
        .map_err(|error| format!("备份 Codex 桌面状态失败: {error}"))?;
    prune_state_backups(&backup_dir);

    let tmp = state_path.with_file_name(format!(
        "{STATE_FILE}.account-switcher-tmp-{}",
        Uuid::new_v4()
    ));
    let publish = || -> Result<(), String> {
        fs::write(&tmp, updated).map_err(|error| error.to_string())?;
        if let Ok(metadata) = fs::metadata(state_path) {
            fs::set_permissions(&tmp, metadata.permissions()).map_err(|error| error.to_string())?;
        }
        // Codex 桌面端运行时会整份重写这个文件；读取之后被改过就放弃，避免覆盖它的新状态。
        if fs::read(state_path).ok().as_deref() != Some(original) {
            return Err("状态文件在切换期间被改动，请确认 Codex 已完全退出后重试".to_string());
        }
        #[cfg(windows)]
        fs::remove_file(state_path).map_err(|error| error.to_string())?;
        fs::rename(&tmp, state_path).map_err(|error| error.to_string())
    };
    publish().map_err(|error| {
        let _ = fs::remove_file(&tmp);
        format!("写入 Codex 桌面状态失败: {error}")
    })?;
    Ok(backup_path)
}

fn prune_state_backups(backup_dir: &Path) {
    let Ok(entries) = fs::read_dir(backup_dir) else {
        return;
    };
    let mut backups = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with(BACKUP_PREFIX) && name.ends_with(BACKUP_SUFFIX)
                })
        })
        .collect::<Vec<_>>();
    backups.sort();
    let excess = backups.len().saturating_sub(KEPT_BACKUPS);
    for path in backups.into_iter().take(excess) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
#[path = "codex_desktop_state_tests.rs"]
mod tests;
