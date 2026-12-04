use super::*;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tempfile::{TempDir, tempdir};

const HOST: &str = "local:/home/tester/.codex";

/// Codex 桌面端 26.1103 按账号归档的全局键（`nh0`）与跨账号共用的 atom（`kg`），
/// 抄自官方包，用来在测试里重放它的启动流程。
const DESKTOP_SCOPED_GLOBALS: [&str; 36] = [
    "open-in-target-preferences",
    "worktree-repository-preferences",
    "desktop-app-beta-preferences-by-account-id",
    "active-workspace-roots",
    "electron-saved-workspace-roots",
    "electron-workspace-root-labels",
    "local-projects",
    "app-server-project-id-by-legacy-project-id-by-host",
    "app-server-projects-migration-by-host",
    "app-server-pending-project-deletions-by-host",
    "selected-project",
    "project-writable-roots",
    "project-appearances",
    "project-files",
    "pinned-thread-ids",
    "app-server-migrated-pinned-thread-ids-by-host",
    "pinned-project-ids",
    "sidebar-project-thread-orders",
    "sidebar-thread-metadata",
    "thread-project-assignments",
    "thread-project-membership-host-ids",
    "thread-writable-roots",
    "thread-workspace-root-hints",
    "thread-projectless-output-directories",
    "projectless-thread-ids",
    "selected-remote-host-id",
    "remote-projects",
    "active-remote-project-id",
    "project-order",
    "connection-group-order",
    "remote-cwds-by-host-and-workspace",
    "host-id-remote-control-allowed",
    "added-remote-control-env-ids",
    "remote-project-connection-backfill-completed",
    "remote-connection-auto-connect-by-host-id",
    "queued-follow-ups",
];
const DESKTOP_SHARED_ATOMS: [&str; 6] = [
    "last_completed_onboarding",
    "electron:onboarding-projectless-completed",
    "electron:bedrock-govcloud-guidance-acknowledged",
    "ctrl-tab-shortcut-notice-shown",
    "number-shortcut-notice-shown",
    "thread-sort-key",
];
const ATOMS: &str = "electron-persisted-atom-state";

/// 官方包里 `selectRendererOwner` 的等价实现。
fn desktop_select_owner(state: &mut Value, next: Option<&str>) {
    let root = state.as_object_mut().unwrap();
    let Some(scopes) = root.get(SCOPES).cloned() else {
        return;
    };
    let owner = scopes["owner"].as_str().map(str::to_string);
    if next.is_some() && owner.as_deref() == next {
        return;
    }
    let atoms = root
        .get(ATOMS)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut inactive = scopes["inactive"].as_object().cloned().unwrap();
    if let Some(owner) = owner {
        let globals = DESKTOP_SCOPED_GLOBALS
            .iter()
            .filter_map(|key| Some((key.to_string(), root.get(*key)?.clone())))
            .collect::<JsonMap>();
        let account_atoms = atoms
            .iter()
            .filter(|(key, _)| !DESKTOP_SHARED_ATOMS.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<JsonMap>();
        inactive.insert(owner, json!({ "atoms": account_atoms, "globals": globals }));
    }
    let restored = next.and_then(|next| inactive.remove(next));
    let mut next_atoms = restored
        .as_ref()
        .and_then(|entry| entry["atoms"].as_object())
        .cloned()
        .unwrap_or_default();
    next_atoms.extend(
        atoms
            .into_iter()
            .filter(|(key, _)| DESKTOP_SHARED_ATOMS.contains(&key.as_str())),
    );
    root.insert(ATOMS.to_string(), Value::Object(next_atoms));
    for key in DESKTOP_SCOPED_GLOBALS {
        match restored
            .as_ref()
            .and_then(|entry| entry["globals"].get(key))
        {
            Some(value) => root.insert(key.to_string(), value.clone()),
            None => root.remove(key),
        };
    }
    root.insert(
        SCOPES.to_string(),
        json!({ "owner": next, "inactive": inactive }),
    );
}

/// 桌面端启动：构造时先归档到「无账号」，拿到登录身份后再恢复该账号的状态。
fn desktop_start(state: &mut Value, owner: &str) {
    desktop_select_owner(state, None);
    desktop_select_owner(state, Some(owner));
}

fn project(id: &str, name: &str, root: &str, updated_at: u64) -> Value {
    json!({ "id": id, "name": name, "rootPaths": [root], "createdAt": 1000, "updatedAt": updated_at })
}

fn assigned(project_id: &str) -> Value {
    json!({ "projectKind": "local", "projectId": project_id })
}

fn home_with_state(state: &Value) -> TempDir {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(STATE_FILE), state.to_string()).unwrap();
    dir
}

fn read_state(dir: &TempDir) -> Value {
    serde_json::from_slice(&fs::read(dir.path().join(STATE_FILE)).unwrap()).unwrap()
}

/// app-server 登记表：`projects` 是现存项目，`imported` 是「旧编号 → 项目」的导入记录。
fn write_registry(dir: &TempDir, projects: &[&str], imported: &[(&str, &str)]) {
    let connection = Connection::open(dir.path().join("state_5.sqlite")).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE projects (id TEXT PRIMARY KEY, metadata TEXT NOT NULL DEFAULT '{}');
             CREATE TABLE project_idempotency_keys (key TEXT PRIMARY KEY, project_id TEXT NOT NULL);",
        )
        .unwrap();
    for id in projects {
        connection
            .execute("INSERT INTO projects (id) VALUES (?1)", [id])
            .unwrap();
    }
    for (key, project_id) in imported {
        connection
            .execute(
                "INSERT INTO project_idempotency_keys (key, project_id) VALUES (?1, ?2)",
                [key, project_id],
            )
            .unwrap();
    }
}

#[test]
fn repairs_missing_app_server_assignments_even_when_the_target_snapshot_is_complete() {
    let dir = home_with_state(&json!({
        SCOPES: { "owner": "target", "inactive": {} },
        LOCAL_PROJECTS: {
            "p": project("p", "项目", "/work/p", 1),
            "cloud": project("cloud", "已迁入云端", "/work/cloud", 1),
            "unknown": project("unknown", "尚未登记", "/work/unknown", 1),
            "pending": project("pending", "待删除", "/work/pending", 1),
        },
        THREAD_ASSIGNMENTS: {
            "missing": assigned("p"),
            "already-set": assigned("p"),
            "archived": assigned("p"),
            "absent": assigned("p"),
            "hosted": assigned("p"),
            "cloud-origin": { "projectKind": "local", "projectId": "p", "projectOrigin": "chatgpt" },
            "cloud-project": assigned("cloud"),
            "unknown": assigned("unknown"),
            "pending": assigned("pending"),
        },
        THREAD_HOSTS: { "missing": "local", "hosted": "remote-1" },
        PENDING_DELETIONS: { HOST: { "pending": { "projectId": "srv-pending" } } },
    }));
    write_registry(
        &dir,
        &["srv-p", "srv-other", "srv-cloud", "srv-pending"],
        &[
            ("p", "srv-p"),
            ("cloud", "srv-cloud"),
            ("pending", "srv-pending"),
        ],
    );
    let db = Connection::open(dir.path().join("state_5.sqlite")).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         UPDATE projects SET metadata = '{\"codex.chatGptBacking\":\"bound\"}' WHERE id = 'srv-cloud';
         CREATE TABLE threads (id TEXT PRIMARY KEY, project_id TEXT, archived INTEGER NOT NULL);
         INSERT INTO threads VALUES
            ('missing', NULL, 0), ('already-set', 'srv-other', 0), ('archived', NULL, 1),
            ('hosted', NULL, 0), ('cloud-origin', NULL, 0), ('cloud-project', NULL, 0),
            ('unknown', NULL, 0), ('pending', NULL, 0), ('unrelated', NULL, 0);",
    )
    .unwrap();
    let before = fs::read(dir.path().join(STATE_FILE)).unwrap();

    let report = carry_local_projects_to_owner(dir.path(), "target").unwrap();
    assert_eq!(report.outcome, CarryOutcome::Updated);
    assert_eq!(report.threads_regrouped, 0);
    assert_eq!(report.threads_indexed, 1);
    assert!(report.backup_path.is_none());
    assert_eq!(fs::read(dir.path().join(STATE_FILE)).unwrap(), before);
    let indexed = db
        .prepare("SELECT id, project_id FROM threads WHERE project_id IS NOT NULL ORDER BY id")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        indexed,
        [
            ("already-set".into(), "srv-other".into()),
            ("missing".into(), "srv-p".into())
        ]
    );
    let again = carry_local_projects_to_owner(dir.path(), "target").unwrap();
    assert_eq!(again.outcome, CarryOutcome::Unchanged);

    let backups = fs::read_dir(dir.path().join(BACKUP_DIR))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(backups.len(), 1);
    let backup = Connection::open(backups[0].path()).unwrap();
    assert_eq!(
        backup.query_row("SELECT COUNT(*) FROM threads", [], |row| row
            .get::<_, usize>(0)),
        Ok(9)
    );
    assert_eq!(
        backup.query_row(
            "SELECT project_id FROM threads WHERE id = 'missing'",
            [],
            |row| { row.get::<_, Option<String>>(0) }
        ),
        Ok(None)
    );
}

fn auth_with_access_claims(claims: Value) -> String {
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    json!({ "auth_mode": "chatgpt", "tokens": { "access_token": format!("header.{payload}.sig") } })
        .to_string()
}

#[test]
fn project_index_repair_respects_unassigned_chats_and_recent_reassignments() {
    let dir = home_with_state(&json!({
        SCOPES: {
            "owner": "latest",
            "inactive": {
                "target": { "atoms": {}, "globals": {
                    LOCAL_PROJECTS: { "p": project("p", "项目", "/work/p", 1) },
                    THREAD_ASSIGNMENTS: { "moved-out": assigned("p") },
                } },
                "older": { "atoms": {}, "globals": {
                    LOCAL_PROJECTS: { "p": project("p", "项目", "/work/p", 1) },
                    THREAD_ASSIGNMENTS: { "moved-out": assigned("p") },
                    PROJECTLESS_THREADS: ["reassigned"],
                } },
            },
        },
        LOCAL_PROJECTS: { "p": project("p", "项目", "/work/p", 1) },
        THREAD_ASSIGNMENTS: { "reassigned": assigned("p") },
        PROJECTLESS_THREADS: ["moved-out"],
        PROJECT_MIGRATION: { HOST: {
            "threadAssignmentsReadMigrated": true,
            "threadAssignmentsMigrated": true,
        } },
    }));
    write_registry(&dir, &["srv-p"], &[("p", "srv-p")]);
    let db = Connection::open(dir.path().join("state_5.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, project_id TEXT, archived INTEGER NOT NULL);
         INSERT INTO threads VALUES ('moved-out', NULL, 0), ('reassigned', NULL, 0);",
    )
    .unwrap();

    let report = carry_local_projects_to_owner(dir.path(), "target").unwrap();
    assert_eq!(report.threads_indexed, 1);
    let mut state = read_state(&dir);
    desktop_start(&mut state, "target");
    assert_eq!(
        state[THREAD_ASSIGNMENTS],
        json!({ "reassigned": assigned("p") })
    );
    assert_eq!(
        db.query_row(
            "SELECT project_id FROM threads WHERE id = 'moved-out'",
            [],
            |row| { row.get::<_, Option<String>>(0) }
        ),
        Ok(None)
    );
    assert_eq!(
        db.query_row(
            "SELECT project_id FROM threads WHERE id = 'reassigned'",
            [],
            |row| { row.get::<_, String>(0) }
        ),
        Ok("srv-p".into())
    );

    fs::write(dir.path().join(STATE_FILE), state.to_string()).unwrap();
    let again = carry_local_projects_to_owner(dir.path(), "older").unwrap();
    assert_eq!(again.threads_indexed, 0);
    let mut state = read_state(&dir);
    desktop_start(&mut state, "older");
    assert_eq!(
        state[THREAD_ASSIGNMENTS],
        json!({ "reassigned": assigned("p") })
    );
}

#[test]
fn unmigrated_projectless_state_does_not_erase_a_target_assignment() {
    let dir = home_with_state(&json!({
        SCOPES: {
            "owner": "latest",
            "inactive": {
                "target": { "atoms": {}, "globals": {
                    LOCAL_PROJECTS: { "p": project("p", "项目", "/work/p", 1) },
                    THREAD_ASSIGNMENTS: { "t": assigned("p") },
                } },
            },
        },
        PROJECTLESS_THREADS: ["t"],
    }));
    write_registry(&dir, &["srv-p"], &[("p", "srv-p")]);
    let db = Connection::open(dir.path().join("state_5.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, project_id TEXT, archived INTEGER NOT NULL);
         INSERT INTO threads VALUES ('t', NULL, 0);",
    )
    .unwrap();

    let report = carry_local_projects_to_owner(dir.path(), "target").unwrap();
    assert_eq!(report.outcome, CarryOutcome::Unchanged);
    let mut state = read_state(&dir);
    desktop_start(&mut state, "target");
    assert_eq!(state[THREAD_ASSIGNMENTS], json!({ "t": assigned("p") }));
}

#[test]
fn owner_key_matches_the_desktop_account_hash() {
    // sha256('["user-1","acct-1"]')
    let expected = "4e116c1d606effc6f6146240328f4131a19a6e39cf1d66794ef5358d00982cae";
    assert_eq!(owner_key("user-1", "acct-1"), expected);

    let auth = auth_with_access_claims(json!({
        "exp": 2_000_000_000u64,
        "https://api.openai.com/auth": {
            "chatgpt_account_id": "acct-1",
            "account_id": "ignored",
            "user_id": "user-1",
            "chatgpt_user_id": "ignored",
        },
    }));
    assert_eq!(desktop_owner_key(&auth).as_deref(), Some(expected));

    let fallback = auth_with_access_claims(json!({
        "exp": 2_000_000_000u64,
        "https://api.openai.com/auth": { "account_id": "acct-1", "chatgpt_user_id": "user-1" },
    }));
    assert_eq!(desktop_owner_key(&fallback).as_deref(), Some(expected));
}

#[test]
fn api_key_or_incomplete_credentials_have_no_desktop_owner() {
    let api_key = json!({ "auth_mode": "apikey", "OPENAI_API_KEY": "sk-test" }).to_string();
    assert_eq!(desktop_owner_key(&api_key), None);

    let no_expiry = auth_with_access_claims(json!({
        "https://api.openai.com/auth": { "chatgpt_account_id": "acct-1", "user_id": "user-1" },
    }));
    assert_eq!(desktop_owner_key(&no_expiry), None);

    let no_user = auth_with_access_claims(json!({
        "exp": 2_000_000_000u64,
        "https://api.openai.com/auth": { "chatgpt_account_id": "acct-1" },
    }));
    assert_eq!(desktop_owner_key(&no_user), None);

    let dir = home_with_state(&json!({ SCOPES: { "owner": "a", "inactive": {} } }));
    let report = carry_local_projects_for_auth(dir.path(), &api_key).unwrap();
    assert_eq!(report.outcome, CarryOutcome::NoChatGptIdentity);
}

#[test]
fn projects_follow_the_switch_to_an_account_new_to_this_machine() {
    let dir = home_with_state(&json!({
        SCOPES: { "owner": "account-a", "inactive": {} },
        ATOMS: { "thread-sort-key": "updated_at", "composer-draft": "只属于 A" },
        "electron-main-window-bounds": { "x": 1, "y": 2, "width": 3, "height": 4 },
        "sidebar-cache": { "refreshStartedAtMs": 1793804465411.4001 },
        LOCAL_PROJECTS: { "p1": project("p1", "站点", "/work/site", 2000) },
        PROJECT_ID_MAP: { HOST: { "p1": "srv-1" }, "remote:host": { "p1": "srv-remote" } },
        PROJECT_ORDER: ["p1"],
        SELECTED_PROJECT: { "type": "local", "projectId": "p1" },
        THREAD_ASSIGNMENTS: { "t1": assigned("p1") },
        THREAD_HOSTS: { "t1": "local" },
        "project-writable-roots": { "p1": ["/work/site"] },
    }));
    write_registry(&dir, &["srv-1"], &[("p1", "srv-1")]);

    let report = carry_local_projects_to_owner(dir.path(), "account-b").unwrap();
    assert_eq!(report.outcome, CarryOutcome::Updated);
    assert_eq!((report.projects_added, report.threads_regrouped), (1, 1));
    assert_eq!(report.total_projects, 1);

    // 不归本模块管的内容逐值不变，包括默认浮点解析会丢精度的数。
    let written = fs::read_to_string(dir.path().join(STATE_FILE)).unwrap();
    assert!(written.contains("1793804465411.4001"), "{written}");

    let mut state = read_state(&dir);
    // A 的状态原样留在顶层，由 Codex 启动时自己归档。
    assert_eq!(state[SCOPES]["owner"], "account-a");
    assert_eq!(state[LOCAL_PROJECTS]["p1"]["name"], "站点");

    desktop_start(&mut state, "account-b");
    assert_eq!(state[SCOPES]["owner"], "account-b");
    assert_eq!(
        state[LOCAL_PROJECTS]["p1"]["rootPaths"],
        json!(["/work/site"])
    );
    assert_eq!(state[PROJECT_ID_MAP], json!({ HOST: { "p1": "srv-1" } }));
    assert_eq!(state[PROJECT_ORDER], json!(["p1"]));
    assert_eq!(state[SELECTED_PROJECT]["projectId"], "p1");
    assert_eq!(state[THREAD_ASSIGNMENTS]["t1"], assigned("p1"));
    assert_eq!(state[THREAD_HOSTS]["t1"], "local");
    // 权限和草稿留在原账号。
    assert!(state.get("project-writable-roots").is_none());
    assert_eq!(state[ATOMS], json!({ "thread-sort-key": "updated_at" }));
    assert_eq!(
        state[SCOPES]["inactive"]["account-a"]["globals"]["project-writable-roots"],
        json!({ "p1": ["/work/site"] })
    );
    assert_eq!(state["electron-main-window-bounds"]["width"], 3);
}

#[test]
fn current_account_recovers_projects_parked_under_other_accounts() {
    let dir = home_with_state(&json!({
        SCOPES: {
            "owner": "current",
            "inactive": {
                "small": { "atoms": {}, "globals": {
                    LOCAL_PROJECTS: { "s1": project("s1", "小项目", "/work/small", 1) },
                    PROJECT_ID_MAP: { HOST: { "s1": "srv-s1" } },
                    PROJECT_ORDER: ["s1"],
                    THREAD_ASSIGNMENTS: { "t-small": assigned("s1"), "t-both": assigned("s1") },
                } },
                "main": { "atoms": {}, "globals": {
                    LOCAL_PROJECTS: {
                        "m1": project("m1", "主项目一", "/work/m1", 1),
                        "m2": project("m2", "主项目二", "/work/m2", 1),
                    },
                    PROJECT_ID_MAP: { HOST: { "m1": "srv-m1", "m2": "srv-m2", "old": "srv-old" } },
                    PROJECT_ORDER: ["m2", "m1"],
                    PINNED_PROJECTS: ["m1"],
                    THREAD_ASSIGNMENTS: {
                        "t-main": assigned("m2"),
                        "t-both": assigned("m1"),
                        "t-remote": { "projectKind": "remote", "projectId": "r1" },
                    },
                    THREAD_HOSTS: { "t-main": "local", "t-both": "local" },
                    PROJECTLESS_THREADS: ["t-small"],
                } },
            },
        },
        PROJECT_MIGRATION: { HOST: { "version": 1, "projectsMigrated": true, "threadAssignmentsMigrated": true } },
        PROJECTLESS_THREADS: ["t-main", "t-own"],
        "queued-follow-ups": {},
    }));

    let report = carry_local_projects_to_owner(dir.path(), "current").unwrap();
    assert_eq!(report.outcome, CarryOutcome::Updated);
    assert_eq!((report.projects_added, report.threads_regrouped), (3, 3));

    let state = read_state(&dir);
    assert_eq!(state[SCOPES]["owner"], "current");
    assert_eq!(state[LOCAL_PROJECTS].as_object().unwrap().len(), 3);
    // 项目多的快照排前面；失效的旧映射（old）不带。
    assert_eq!(state[PROJECT_ORDER], json!(["m2", "m1", "s1"]));
    assert_eq!(
        state[PROJECT_ID_MAP],
        json!({ HOST: { "m1": "srv-m1", "m2": "srv-m2", "s1": "srv-s1" } })
    );
    assert_eq!(
        state[THREAD_ASSIGNMENTS],
        json!({ "t-main": assigned("m2"), "t-both": assigned("m1"), "t-small": assigned("s1") })
    );
    assert_eq!(
        state[THREAD_HOSTS],
        json!({ "t-main": "local", "t-both": "local" })
    );
    // 有了明确归属的会话不再算「无项目」；旧快照的置顶不带。
    assert_eq!(state[PROJECTLESS_THREADS], json!(["t-own"]));
    assert!(state.get(PINNED_PROJECTS).is_none());
    assert_eq!(
        state[PROJECT_MIGRATION][HOST],
        json!({
            "version": 1,
            "projectsMigrated": true,
            "threadAssignmentsMigrated": false,
            "pendingThreadAssignmentIds": ["t-both", "t-main", "t-small"],
        })
    );
    // 其他账号的快照不动。
    assert_eq!(
        state[SCOPES]["inactive"]["main"]["globals"][PINNED_PROJECTS],
        json!(["m1"])
    );

    let before = fs::read(dir.path().join(STATE_FILE)).unwrap();
    let again = carry_local_projects_to_owner(dir.path(), "current").unwrap();
    assert_eq!(again.outcome, CarryOutcome::Unchanged);
    assert_eq!(again.total_projects, 3);
    assert_eq!(fs::read(dir.path().join(STATE_FILE)).unwrap(), before);
}

#[test]
fn latest_account_wins_over_the_targets_stale_copy() {
    let dir = home_with_state(&json!({
        SCOPES: {
            "owner": "latest",
            "inactive": {
                "target": { "atoms": { "draft": "保留" }, "globals": {
                    LOCAL_PROJECTS: {
                        "p1": project("p1", "旧名字", "/work/p1", 1000),
                        "p2": project("p2", "二号", "/work/p2", 1000),
                        "g-p-cloud": project("g-p-cloud", "云项目", "/work/cloud", 1000),
                    },
                    PROJECT_ORDER: ["p1", "p2", "remote-1"],
                    PINNED_PROJECTS: ["p1", "remote-1"],
                    PROJECT_APPEARANCES: { "p1": { "color": "red" }, "p2": { "color": "blue" } },
                    SELECTED_PROJECT: { "type": "remote", "projectId": "remote-1" },
                    THREAD_ASSIGNMENTS: {
                        "t1": assigned("p1"),
                        "t2": { "projectKind": "remote", "projectId": "remote-1" },
                    },
                    PROJECTLESS_THREADS: ["t3"],
                } },
            },
        },
        LOCAL_PROJECTS: {
            "p1": project("p1", "新名字", "/work/p1", 5000),
            "p2": project("p2", "二号-未更新", "/work/p2", 500),
            "p3": project("p3", "三号", "/work/p3", 3000),
        },
        PROJECT_ORDER: ["p3", "p2", "p1"],
        PINNED_PROJECTS: ["p2"],
        PROJECT_APPEARANCES: { "p1": { "color": "green" } },
        SELECTED_PROJECT: { "type": "local", "projectId": "p3" },
        THREAD_ASSIGNMENTS: { "t1": assigned("p3"), "t2": assigned("p3"), "t3": assigned("p2") },
    }));

    let report = carry_local_projects_to_owner(dir.path(), "target").unwrap();
    assert_eq!((report.projects_added, report.threads_regrouped), (1, 2));

    let mut state = read_state(&dir);
    desktop_start(&mut state, "target");
    assert_eq!(state[LOCAL_PROJECTS]["p1"]["name"], "新名字");
    assert_eq!(state[LOCAL_PROJECTS]["p2"]["name"], "二号");
    assert_eq!(state[LOCAL_PROJECTS]["g-p-cloud"]["name"], "云项目");
    assert_eq!(state[PROJECT_ORDER], json!(["p3", "p2", "p1", "remote-1"]));
    assert_eq!(state[PINNED_PROJECTS], json!(["remote-1", "p2"]));
    assert_eq!(
        state[PROJECT_APPEARANCES],
        json!({ "p1": { "color": "green" }, "p2": { "color": "blue" } })
    );
    assert_eq!(
        state[SELECTED_PROJECT],
        json!({ "type": "local", "projectId": "p3" })
    );
    // 本地归属以刚用过的账号为准；目标账号的远程归属不被覆盖。
    assert_eq!(
        state[THREAD_ASSIGNMENTS],
        json!({
            "t1": assigned("p3"),
            "t2": { "projectKind": "remote", "projectId": "remote-1" },
            "t3": assigned("p2"),
        })
    );
    assert_eq!(state[PROJECTLESS_THREADS], json!([]));
    assert_eq!(state[ATOMS], json!({ "draft": "保留" }));
}

#[test]
fn deleted_cloud_and_pending_projects_are_not_carried() {
    let cloud = json!({
        "id": "cloud", "name": "云端", "rootPaths": ["/work/cloud"], "createdAt": 1, "updatedAt": 1,
        "chatGptBacking": { "accountId": "a", "userId": "u", "projectId": "g-p-1" },
    });
    let dir = home_with_state(&json!({
        SCOPES: {
            "owner": "target",
            "inactive": {
                "other": { "atoms": {}, "globals": {
                    LOCAL_PROJECTS: {
                        "alive": project("alive", "还在", "/work/alive", 1),
                        "never-imported": project("never-imported", "未导入", "/work/new", 1),
                        "deleted": project("deleted", "已删除", "/work/deleted", 1),
                        "unmapped-gone": project("unmapped-gone", "映射失效", "/work/gone", 1),
                        "pending": project("pending", "待删除", "/work/pending", 1),
                        "cloud": cloud,
                    },
                    PROJECT_ID_MAP: { HOST: {
                        "alive": "srv-alive", "deleted": "srv-deleted",
                        "unmapped-gone": "srv-gone", "pending": "srv-pending",
                    } },
                    PENDING_DELETIONS: { HOST: { "pending": { "projectId": "srv-pending", "deleteAfterMs": 1 } } },
                    PROJECT_ORDER: ["deleted", "alive", "pending", "cloud", "never-imported"],
                    THREAD_ASSIGNMENTS: {
                        "t-alive": assigned("alive"),
                        "t-deleted": assigned("deleted"),
                        "t-cloud": assigned("cloud"),
                    },
                } },
            },
        },
        LOCAL_PROJECTS: {
            "own": project("own", "自己的", "/work/own", 1),
            "own-deleted": project("own-deleted", "别处已删", "/work/own-deleted", 1),
            "own-unknown": project("own-unknown", "登记表里没有", "/work/unknown", 1),
        },
        PROJECT_ID_MAP: { HOST: { "own": "srv-own", "own-deleted": "srv-own-deleted", "own-unknown": "srv-unknown" } },
        PROJECT_ORDER: ["own-deleted", "own", "own-unknown"],
        PINNED_PROJECTS: ["own-deleted"],
        SELECTED_PROJECT: { "type": "local", "projectId": "own-deleted" },
        THREAD_ASSIGNMENTS: { "t-own": assigned("own"), "t-own-deleted": assigned("own-deleted") },
    }));
    write_registry(
        &dir,
        &["srv-alive", "srv-own", "srv-pending"],
        &[
            ("alive", "srv-alive"),
            ("own", "srv-own"),
            ("deleted", "srv-deleted"),
            ("own-deleted", "srv-own-deleted"),
            ("pending", "srv-pending"),
        ],
    );

    let report = carry_local_projects_to_owner(dir.path(), "target").unwrap();
    assert_eq!(
        (
            report.projects_added,
            report.projects_removed,
            report.threads_regrouped
        ),
        (2, 1, 2)
    );
    assert_eq!(report.total_projects, 4);

    let state = read_state(&dir);
    let mut ids = state[LOCAL_PROJECTS]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    ids.sort();
    // 自己那份只有导入记录能证明已删除的才清掉；仅映射失效的（own-unknown）保留。
    assert_eq!(ids, ["alive", "never-imported", "own", "own-unknown"]);
    assert_eq!(
        state[PROJECT_ORDER],
        json!(["own", "own-unknown", "alive", "never-imported"])
    );
    assert_eq!(state[PINNED_PROJECTS], json!([]));
    assert!(state.get(SELECTED_PROJECT).is_none());
    assert_eq!(
        state[THREAD_ASSIGNMENTS],
        json!({ "t-own": assigned("own"), "t-alive": assigned("alive") })
    );
    assert_eq!(
        state[SCOPES]["inactive"]["other"]["globals"][LOCAL_PROJECTS]
            .as_object()
            .unwrap()
            .len(),
        6
    );
}

#[test]
fn unreadable_registry_only_merges() {
    let dir = home_with_state(&json!({
        SCOPES: {
            "owner": "target",
            "inactive": { "other": { "atoms": {}, "globals": {
                LOCAL_PROJECTS: { "p1": project("p1", "一号", "/work/p1", 1) },
                PROJECT_ID_MAP: { HOST: { "p1": "srv-1" } },
            } } },
        },
        LOCAL_PROJECTS: { "own": project("own", "自己的", "/work/own", 1) },
    }));
    fs::write(dir.path().join("state_5.sqlite"), b"not a database").unwrap();

    let report = carry_local_projects_to_owner(dir.path(), "target").unwrap();
    assert_eq!((report.projects_added, report.projects_removed), (1, 0));
    assert_eq!(
        read_state(&dir)[LOCAL_PROJECTS].as_object().unwrap().len(),
        2
    );
}

#[test]
fn newest_state_database_is_the_registry() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("sqlite")).unwrap();
    for name in [
        "state_5.sqlite",
        "state_12.sqlite",
        "sqlite/state_7.sqlite",
        "state_x.sqlite",
    ] {
        fs::write(dir.path().join(name), b"").unwrap();
    }
    assert_eq!(
        latest_state_db(dir.path()),
        Some(dir.path().join("state_12.sqlite"))
    );
}

#[test]
fn unsupported_layouts_are_left_untouched() {
    let projects = json!({ "p1": project("p1", "一号", "/work/p1", 1) });
    let cases = [
        // 旧版：不按账号分桶，项目本来就在顶层共用。
        (json!({ LOCAL_PROJECTS: projects }), true),
        // 新版：Codex 自己跨账号保留本地项目。
        (
            json!({
                NEWER_OWNER_MARKER: "owner",
                SCOPES: { "owner": "a", "inactive": {} },
                LOCAL_PROJECTS: projects,
            }),
            true,
        ),
        (json!({ SCOPES: { "owner": 7, "inactive": {} } }), false),
        (
            json!({ SCOPES: { "owner": "a", "inactive": { "b": { "atoms": {} } } } }),
            false,
        ),
        (
            json!({ SCOPES: { "owner": "target", "inactive": {} }, LOCAL_PROJECTS: ["p1"] }),
            false,
        ),
    ];
    for (state, supported) in cases {
        let dir = home_with_state(&state);
        let before = fs::read(dir.path().join(STATE_FILE)).unwrap();
        let result = carry_local_projects_to_owner(dir.path(), "target");
        match result {
            Ok(report) => {
                assert!(supported, "{state}");
                assert_eq!(report.outcome, CarryOutcome::NotAccountScoped);
            }
            Err(_) => assert!(!supported, "{state}"),
        }
        assert_eq!(fs::read(dir.path().join(STATE_FILE)).unwrap(), before);
        assert!(!dir.path().join(BACKUP_DIR).exists());
    }

    let empty = tempdir().unwrap();
    let report = carry_local_projects_to_owner(empty.path(), "target").unwrap();
    assert_eq!(report.outcome, CarryOutcome::NotAccountScoped);
}

#[test]
fn original_state_is_backed_up_and_old_backups_are_pruned() {
    let state = json!({
        SCOPES: { "owner": "a", "inactive": {} },
        LOCAL_PROJECTS: { "p1": project("p1", "一号", "/work/p1", 1) },
    });
    let dir = home_with_state(&state);
    let backup_dir = dir.path().join(BACKUP_DIR);
    fs::create_dir(&backup_dir).unwrap();
    for index in 0..7 {
        let name = format!("{BACKUP_PREFIX}2026010100000{index}{BACKUP_SUFFIX}");
        fs::write(backup_dir.join(name), b"old").unwrap();
    }
    fs::write(backup_dir.join("auth-20260101000000.json"), b"auth").unwrap();

    let report = carry_local_projects_to_owner(dir.path(), "b").unwrap();
    let backup_path = report.backup_path.unwrap();
    assert_eq!(
        fs::read(&backup_path).unwrap(),
        state.to_string().as_bytes()
    );

    let mut names = fs::read_dir(&backup_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names.len(), KEPT_BACKUPS + 1);
    assert_eq!(names[0], "auth-20260101000000.json");
    assert!(
        !names
            .iter()
            .any(|name| name.contains("20260101000000.backup"))
    );
    // 恢复 auth.json 时取最新的 .json 备份，状态备份不能混进去。
    assert_eq!(
        crate::accounts::config::latest_backup(dir.path()),
        Some(backup_dir.join("auth-20260101000000.json"))
    );
    assert!(
        fs::read_dir(dir.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("tmp"))
    );
}
