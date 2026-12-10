//! 本地持久化分类备忘录（SQLite 存储，支持分类 CRUD、排序、置顶、标签、Markdown/待办、回收站与 JSON 导入导出）。

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

pub const EVENT_MEMO_UPDATED: &str = "memo://updated";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoCategory {
    pub id: String,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub sort_order: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoItem {
    pub id: String,
    pub category_id: Option<String>,
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    pub color: String,
    pub pinned: bool,
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoSnapshot {
    pub categories: Vec<MemoCategory>,
    pub memos: Vec<MemoItem>,
    pub data_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveCategoryInput {
    pub id: Option<String>,
    pub name: String,
    pub color: Option<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveMemoInput {
    pub id: Option<String>,
    pub category_id: Option<String>,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub color: Option<String>,
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveMemoResult {
    pub item: MemoItem,
    pub snapshot: MemoSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoExportBundle {
    pub version: u32,
    pub exported_at: i64,
    pub categories: Vec<MemoCategory>,
    pub memos: Vec<MemoItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoExportResult {
    pub count: usize,
    pub category_count: usize,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoImportResult {
    pub imported_memos: usize,
    pub imported_categories: usize,
    pub snapshot: MemoSnapshot,
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn memo_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{e}"))?;
    let dir = base.join("memos");
    fs::create_dir_all(&dir).map_err(|e| format!("创建备忘录目录失败：{e}"))?;
    Ok(dir)
}

fn open_db_at(db_path: &Path) -> Result<Connection, String> {
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建备忘录目录失败：{e}"))?;
    }
    let mut conn = Connection::open(db_path).map_err(|e| format!("打开备忘录数据库失败：{e}"))?;
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS memo_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS memo_categories (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            color TEXT NOT NULL DEFAULT '#22a055',
            icon TEXT NOT NULL DEFAULT 'folder',
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS memos (
            id TEXT PRIMARY KEY,
            category_id TEXT NULL REFERENCES memo_categories(id) ON DELETE SET NULL,
            title TEXT NOT NULL DEFAULT '',
            content TEXT NOT NULL DEFAULT '',
            tags_json TEXT NOT NULL DEFAULT '[]',
            color TEXT NOT NULL DEFAULT 'default',
            pinned INTEGER NOT NULL DEFAULT 0,
            deleted_at INTEGER NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_memos_cat ON memos(category_id);
        CREATE INDEX IF NOT EXISTS idx_memos_updated ON memos(updated_at DESC);
        ",
    )
    .map_err(|e| format!("初始化备忘录数据表失败：{e}"))?;

    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("初始化备忘录事务失败：{e}"))?;
    let seeded: Option<String> = tx
        .query_row(
            "SELECT value FROM memo_meta WHERE key = 'seeded'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("读取初始化标记失败：{e}"))?;

    if seeded.is_none() {
        let ts = now_ms();
        let defaults = [
            ("cat_work", "工作", "#22a055", "briefcase", 0i64),
            ("cat_todo", "待办", "#3b82f6", "check-square", 1i64),
            ("cat_idea", "灵感", "#f59e0b", "lightbulb", 2i64),
            ("cat_snippet", "代码片段", "#8b5cf6", "code", 3i64),
        ];
        for (id, name, color, icon, order) in defaults {
            tx.execute(
                "INSERT OR IGNORE INTO memo_categories (id, name, color, icon, sort_order, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                params![id, name, color, icon, order, ts],
            ).map_err(|e| format!("写入默认分类失败：{e}"))?;
        }
        let welcome = "# 欢迎使用随心百宝备忘录\n\n这里适合随手记录日常想法、命令片段、账号备注和待办事项。\n\n## 快速上手\n- [x] 支持**自定义分类**（新建、重命名、配色、排序、删除）\n- [ ] 在编辑器中使用 `- [ ]` 添加可点击勾选的待办清单\n- [ ] 支持富文本排版和 Markdown 快捷输入\n- [ ] 使用 `⌘N` 快速新建备忘，支持标签筛选与全文检索\n- [ ] 所有内容自动保存在本机 SQLite，支持一键 JSON 备份导入导出\n\n```powershell\n# 常用片段可以直接复制\nGet-Date -Format 'yyyy-MM-dd HH:mm:ss'\n```\n";
        tx.execute(
            "INSERT OR IGNORE INTO memos (id, category_id, title, content, tags_json, color, pinned, deleted_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, NULL, ?7, ?7)",
            params![
                "memo_welcome",
                "cat_work",
                "欢迎使用分类备忘录",
                welcome,
                "[\"使用指南\",\"技巧\"]",
                "default",
                ts
            ],
        ).map_err(|e| format!("写入欢迎备忘录失败：{e}"))?;
        tx.execute(
            "INSERT OR REPLACE INTO memo_meta (key, value) VALUES ('seeded', '1')",
            [],
        )
        .map_err(|e| format!("写入初始化标记失败：{e}"))?;
    }

    tx.commit()
        .map_err(|e| format!("提交备忘录初始化失败：{e}"))?;
    Ok(conn)
}

fn open_db(app: &AppHandle) -> Result<(Connection, PathBuf), String> {
    let dir = memo_dir(app)?;
    let conn = open_db_at(&dir.join("memos.sqlite"))?;
    Ok((conn, dir))
}

fn read_snapshot(conn: &Connection, data_dir: &Path) -> Result<MemoSnapshot, String> {
    let mut cat_stmt = conn
        .prepare(
            "SELECT id, name, color, icon, sort_order, created_at, updated_at
             FROM memo_categories
             ORDER BY sort_order ASC, created_at ASC",
        )
        .map_err(|e| format!("查询分类失败：{e}"))?;
    let categories = cat_stmt
        .query_map([], |row| {
            Ok(MemoCategory {
                id: row.get(0)?,
                name: row.get(1)?,
                color: row.get(2)?,
                icon: row.get(3)?,
                sort_order: row.get(4)?,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })
        .map_err(|e| format!("读取分类列表失败：{e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("解析分类记录失败：{e}"))?;

    let mut memo_stmt = conn
        .prepare(
            "SELECT id, category_id, title, content, tags_json, color, pinned, deleted_at, created_at, updated_at
             FROM memos
             ORDER BY pinned DESC, updated_at DESC",
        )
        .map_err(|e| format!("查询备忘录失败：{e}"))?;
    let memos = memo_stmt
        .query_map([], |row| {
            let tags_raw: String = row.get(4)?;
            let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
            let pinned_int: i64 = row.get(6)?;
            Ok(MemoItem {
                id: row.get(0)?,
                category_id: row.get(1)?,
                title: row.get(2)?,
                content: row.get(3)?,
                tags,
                color: row.get(5)?,
                pinned: pinned_int != 0,
                deleted_at: row.get(7)?,
                created_at: row.get(8)?,
                updated_at: row.get(9)?,
            })
        })
        .map_err(|e| format!("读取备忘录列表失败：{e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("解析备忘录记录失败：{e}"))?;

    Ok(MemoSnapshot {
        categories,
        memos,
        data_dir: data_dir.to_string_lossy().to_string(),
    })
}

fn sanitize_tags(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for tag in raw {
        let cleaned = tag.trim().trim_start_matches('#').trim().to_string();
        if cleaned.is_empty() || cleaned.chars().count() > 24 {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&cleaned))
        {
            out.push(cleaned);
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

fn sanitize_hex_color(raw: Option<String>, fallback: &str) -> String {
    let val = raw.unwrap_or_default();
    let trimmed = val.trim();
    let bytes = trimmed.as_bytes();
    let valid_hex =
        bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit());
    if valid_hex {
        trimmed.to_ascii_lowercase()
    } else {
        fallback.to_string()
    }
}

fn sanitize_card_color(raw: Option<String>) -> String {
    const ALLOWED: &[&str] = &["default", "green", "blue", "amber", "purple", "rose"];
    let val = raw.unwrap_or_default();
    let trimmed = val.trim();
    if ALLOWED.contains(&trimmed) {
        trimmed.to_string()
    } else {
        "default".to_string()
    }
}

fn sanitize_icon(raw: Option<String>) -> String {
    let allowed = [
        "folder",
        "briefcase",
        "check-square",
        "lightbulb",
        "code",
        "bookmark",
        "book-open",
        "star",
        "heart",
        "terminal",
        "key",
        "globe",
        "file-text",
        "flame",
        "tag",
        "layers",
    ];
    let val = raw.unwrap_or_default();
    let trimmed = val.trim();
    if allowed.contains(&trimmed) {
        trimmed.to_string()
    } else {
        "folder".to_string()
    }
}

fn validate_category_exists(conn: &Connection, id: Option<String>) -> Option<String> {
    let cid = id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())?;
    let exists: Option<String> = conn
        .query_row(
            "SELECT id FROM memo_categories WHERE id = ?1",
            params![cid],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    exists
}

async fn blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| format!("备忘录后台任务异常：{e}"))?
}

pub async fn memo_snapshot(app: AppHandle) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let (conn, dir) = open_db(&app)?;
        read_snapshot(&conn, &dir)
    })
    .await
}

pub async fn memo_save_category(
    app: AppHandle,
    input: SaveCategoryInput,
) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err("分类名称不能为空".to_string());
        }
        if name.chars().count() > 24 {
            return Err("分类名称最多 24 个字符".to_string());
        }
        let color = sanitize_hex_color(input.color, "#22a055");
        let icon = sanitize_icon(input.icon);
        let ts = now_ms();
        let (conn, dir) = open_db(&app)?;

        if let Some(existing_id) = input.id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            let duplicate: Option<String> = conn
                .query_row(
                    "SELECT id FROM memo_categories WHERE lower(name) = lower(?1) AND id != ?2",
                    params![name, existing_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("校验分类重名失败：{e}"))?;
            if duplicate.is_some() {
                return Err(format!("已存在同名分类「{name}」"));
            }
            let updated = conn
                .execute(
                    "UPDATE memo_categories SET name = ?1, color = ?2, icon = ?3, updated_at = ?4 WHERE id = ?5",
                    params![name, color, icon, ts, existing_id],
                )
                .map_err(|e| format!("更新分类失败：{e}"))?;
            if updated == 0 {
                return Err("未找到要修改的分类".to_string());
            }
        } else {
            let duplicate: Option<String> = conn
                .query_row(
                    "SELECT id FROM memo_categories WHERE lower(name) = lower(?1)",
                    params![name],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("校验分类重名失败：{e}"))?;
            if duplicate.is_some() {
                return Err(format!("已存在同名分类「{name}」"));
            }
            let next_order: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM memo_categories",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            let id = format!("cat_{}", Uuid::new_v4().simple());
            conn.execute(
                "INSERT INTO memo_categories (id, name, color, icon, sort_order, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                params![id, name, color, icon, next_order, ts],
            )
            .map_err(|e| format!("创建分类失败：{e}"))?;
        }

        let snap = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(snap)
    })
    .await
}

pub async fn memo_reorder_categories(
    app: AppHandle,
    ids: Vec<String>,
) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let (mut conn, dir) = open_db(&app)?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启分类排序事务失败：{e}"))?;
        for (idx, id) in ids.iter().enumerate() {
            let _ = tx.execute(
                "UPDATE memo_categories SET sort_order = ?1 WHERE id = ?2",
                params![idx as i64, id.trim()],
            );
        }
        tx.commit().map_err(|e| format!("保存分类排序失败：{e}"))?;
        let snap = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(snap)
    })
    .await
}

pub async fn memo_delete_category(
    app: AppHandle,
    id: String,
    move_to_category_id: Option<String>,
) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let target_id = id.trim().to_string();
        let (mut conn, dir) = open_db(&app)?;
        let fallback_cat = move_to_category_id
            .filter(|m| m.trim() != target_id)
            .and_then(|m| validate_category_exists(&conn, Some(m)));
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启删除分类事务失败：{e}"))?;
        tx.execute(
            "UPDATE memos SET category_id = ?1 WHERE category_id = ?2",
            params![fallback_cat, target_id],
        )
        .map_err(|e| format!("迁移该分类下备忘录失败：{e}"))?;
        tx.execute(
            "DELETE FROM memo_categories WHERE id = ?1",
            params![target_id],
        )
        .map_err(|e| format!("删除分类失败：{e}"))?;
        tx.commit()
            .map_err(|e| format!("提交删除分类事务失败：{e}"))?;
        let snap = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(snap)
    })
    .await
}

fn save_memo_in_db(
    conn: &Connection,
    input: SaveMemoInput,
    ts: i64,
) -> Result<(MemoItem, bool), String> {
    let category_id = validate_category_exists(conn, input.category_id);
    let tags = sanitize_tags(input.tags);
    let tags_json = serde_json::to_string(&tags).map_err(|e| format!("序列化标签失败：{e}"))?;
    let color = sanitize_card_color(input.color);
    let title = input.title.trim().to_string();
    let content = input.content;

    if let Some(existing_id) = input
        .id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        let existing: Option<(
            Option<String>,
            String,
            String,
            String,
            String,
            bool,
            Option<i64>,
            i64,
            i64,
        )> = conn
            .query_row(
                "SELECT category_id, title, content, tags_json, color, pinned, deleted_at, created_at, updated_at FROM memos WHERE id = ?1",
                params![existing_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get::<_, i64>(5)? != 0,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("读取原备忘录失败：{e}"))?;
        if let Some((
            old_category_id,
            old_title,
            old_content,
            old_tags_json,
            old_color,
            old_pinned,
            deleted_at,
            created_at,
            old_updated_at,
        )) = existing
        {
            let pinned = input.pinned.unwrap_or(old_pinned);
            let old_tags_normalized = serde_json::to_string(&sanitize_tags(
                serde_json::from_str::<Vec<String>>(&old_tags_json).unwrap_or_default(),
            ))
            .unwrap_or(old_tags_json);
            let unchanged = old_category_id == category_id
                && old_title.trim() == title
                && old_content == content
                && old_tags_normalized == tags_json
                && sanitize_card_color(Some(old_color)) == color
                && old_pinned == pinned;
            if unchanged {
                return Ok((
                    MemoItem {
                        id: existing_id,
                        category_id,
                        title: old_title,
                        content: old_content,
                        tags,
                        color,
                        pinned,
                        deleted_at,
                        created_at,
                        updated_at: old_updated_at,
                    },
                    false,
                ));
            }
            conn.execute(
                "UPDATE memos SET category_id = ?1, title = ?2, content = ?3, tags_json = ?4, color = ?5, pinned = ?6, updated_at = ?7 WHERE id = ?8",
                params![
                    category_id,
                    title,
                    content,
                    tags_json,
                    color,
                    if pinned { 1i64 } else { 0i64 },
                    ts,
                    existing_id
                ],
            )
            .map_err(|e| format!("更新备忘录失败：{e}"))?;
            Ok((
                MemoItem {
                    id: existing_id,
                    category_id,
                    title,
                    content,
                    tags,
                    color,
                    pinned,
                    deleted_at,
                    created_at,
                    updated_at: ts,
                },
                true,
            ))
        } else {
            let pinned = input.pinned.unwrap_or(false);
            conn.execute(
                "INSERT INTO memos (id, category_id, title, content, tags_json, color, pinned, deleted_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?8)",
                params![
                    existing_id,
                    category_id,
                    title,
                    content,
                    tags_json,
                    color,
                    if pinned { 1i64 } else { 0i64 },
                    ts
                ],
            )
            .map_err(|e| format!("创建备忘录失败：{e}"))?;
            Ok((
                MemoItem {
                    id: existing_id,
                    category_id,
                    title,
                    content,
                    tags,
                    color,
                    pinned,
                    deleted_at: None,
                    created_at: ts,
                    updated_at: ts,
                },
                true,
            ))
        }
    } else {
        let id = format!("memo_{}", Uuid::new_v4().simple());
        let pinned = input.pinned.unwrap_or(false);
        conn.execute(
            "INSERT INTO memos (id, category_id, title, content, tags_json, color, pinned, deleted_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?8)",
            params![
                id,
                category_id,
                title,
                content,
                tags_json,
                color,
                if pinned { 1i64 } else { 0i64 },
                ts
            ],
        )
        .map_err(|e| format!("创建备忘录失败：{e}"))?;
        Ok((
            MemoItem {
                id,
                category_id,
                title,
                content,
                tags,
                color,
                pinned,
                deleted_at: None,
                created_at: ts,
                updated_at: ts,
            },
            true,
        ))
    }
}

pub async fn memo_save_item(
    app: AppHandle,
    input: SaveMemoInput,
) -> Result<SaveMemoResult, String> {
    blocking(move || {
        let (conn, dir) = open_db(&app)?;
        let (item, changed) = save_memo_in_db(&conn, input, now_ms())?;
        let snapshot = read_snapshot(&conn, &dir)?;
        if changed {
            let _ = app.emit(EVENT_MEMO_UPDATED, ());
        }
        Ok(SaveMemoResult { item, snapshot })
    })
    .await
}

pub async fn memo_toggle_pin(
    app: AppHandle,
    id: String,
    pinned: bool,
) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let (conn, dir) = open_db(&app)?;
        let changed = conn
            .execute(
                "UPDATE memos SET pinned = ?1 WHERE id = ?2 AND pinned != ?1",
                params![if pinned { 1i64 } else { 0i64 }, id.trim()],
            )
            .map_err(|e| format!("更新置顶状态失败：{e}"))?;
        let snap = read_snapshot(&conn, &dir)?;
        if changed > 0 {
            let _ = app.emit(EVENT_MEMO_UPDATED, ());
        }
        Ok(snap)
    })
    .await
}

pub async fn memo_move_category(
    app: AppHandle,
    ids: Vec<String>,
    category_id: Option<String>,
) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let (mut conn, dir) = open_db(&app)?;
        let target_cat = validate_category_exists(&conn, category_id);
        let ts = now_ms();
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启移动分类事务失败：{e}"))?;
        for id in ids {
            let _ = tx.execute(
                "UPDATE memos SET category_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![target_cat, ts, id.trim()],
            );
        }
        tx.commit().map_err(|e| format!("移动分类失败：{e}"))?;
        let snap = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(snap)
    })
    .await
}

pub async fn memo_trash_items(app: AppHandle, ids: Vec<String>) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let (mut conn, dir) = open_db(&app)?;
        let ts = now_ms();
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启移入回收站事务失败：{e}"))?;
        for id in ids {
            let _ = tx.execute(
                "UPDATE memos SET deleted_at = ?1, pinned = 0, updated_at = ?1 WHERE id = ?2",
                params![ts, id.trim()],
            );
        }
        tx.commit().map_err(|e| format!("移入回收站失败：{e}"))?;
        let snap = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(snap)
    })
    .await
}

pub async fn memo_restore_items(app: AppHandle, ids: Vec<String>) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let (mut conn, dir) = open_db(&app)?;
        let ts = now_ms();
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启恢复事务失败：{e}"))?;
        for id in ids {
            let _ = tx.execute(
                "UPDATE memos SET deleted_at = NULL, updated_at = ?1 WHERE id = ?2",
                params![ts, id.trim()],
            );
        }
        tx.commit().map_err(|e| format!("恢复备忘录失败：{e}"))?;
        let snap = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(snap)
    })
    .await
}

pub async fn memo_delete_permanently(
    app: AppHandle,
    ids: Vec<String>,
) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let (mut conn, dir) = open_db(&app)?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启彻底删除事务失败：{e}"))?;
        for id in ids {
            let _ = tx.execute("DELETE FROM memos WHERE id = ?1", params![id.trim()]);
        }
        tx.commit().map_err(|e| format!("彻底删除失败：{e}"))?;
        let snap = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(snap)
    })
    .await
}

pub async fn memo_empty_trash(app: AppHandle) -> Result<MemoSnapshot, String> {
    blocking(move || {
        let (conn, dir) = open_db(&app)?;
        conn.execute("DELETE FROM memos WHERE deleted_at IS NOT NULL", [])
            .map_err(|e| format!("清空回收站失败：{e}"))?;
        let snap = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(snap)
    })
    .await
}

pub async fn memo_export_json(app: AppHandle, path: String) -> Result<MemoExportResult, String> {
    blocking(move || {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err("导出路径不能为空".to_string());
        }
        let (conn, dir) = open_db(&app)?;
        let snap = read_snapshot(&conn, &dir)?;
        let bundle = MemoExportBundle {
            version: 1,
            exported_at: now_ms(),
            categories: snap.categories,
            memos: snap.memos,
        };
        let content = serde_json::to_string_pretty(&bundle)
            .map_err(|e| format!("序列化备忘录备份失败：{e}"))?;
        let target = PathBuf::from(trimmed);
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&target, content).map_err(|e| format!("写入导出文件失败：{e}"))?;
        Ok(MemoExportResult {
            count: bundle.memos.len(),
            category_count: bundle.categories.len(),
            path: target.to_string_lossy().to_string(),
        })
    })
    .await
}

pub async fn memo_import_json(
    app: AppHandle,
    path: String,
    merge: Option<bool>,
) -> Result<MemoImportResult, String> {
    blocking(move || {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err("导入路径不能为空".to_string());
        }
        let meta = fs::metadata(trimmed).map_err(|e| format!("读取备份文件信息失败：{e}"))?;
        if meta.len() > 20 * 1024 * 1024 {
            return Err("备份文件超过 20MB 上限".to_string());
        }
        let raw = fs::read_to_string(trimmed).map_err(|e| format!("读取备份文件失败：{e}"))?;
        let bundle: MemoExportBundle =
            serde_json::from_str(&raw).map_err(|e| format!("备份 JSON 格式无效：{e}"))?;
        let (mut conn, dir) = open_db(&app)?;
        let do_merge = merge.unwrap_or(true);
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启导入事务失败：{e}"))?;
        if !do_merge {
            tx.execute("DELETE FROM memos", [])
                .map_err(|e| format!("清空旧备忘录失败：{e}"))?;
            tx.execute("DELETE FROM memo_categories", [])
                .map_err(|e| format!("清空旧分类失败：{e}"))?;
        }
        let mut cat_count = 0usize;
        for cat in &bundle.categories {
            let name = cat.name.trim();
            if name.is_empty() {
                continue;
            }
            let id = if cat.id.trim().is_empty() {
                format!("cat_{}", Uuid::new_v4().simple())
            } else {
                cat.id.trim().to_string()
            };
            let color = sanitize_hex_color(Some(cat.color.clone()), "#22a055");
            let icon = sanitize_icon(Some(cat.icon.clone()));
            let changed = tx
                .execute(
                    "INSERT INTO memo_categories (id, name, color, icon, sort_order, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(id) DO UPDATE SET name=excluded.name, color=excluded.color, icon=excluded.icon, sort_order=excluded.sort_order, updated_at=excluded.updated_at",
                    params![id, name, color, icon, cat.sort_order, cat.created_at, cat.updated_at],
                )
                .map_err(|e| format!("导入分类失败：{e}"))?;
            cat_count += changed;
        }
        let mut memo_count = 0usize;
        for m in &bundle.memos {
            let id = if m.id.trim().is_empty() {
                format!("memo_{}", Uuid::new_v4().simple())
            } else {
                m.id.trim().to_string()
            };
            let tags_json = serde_json::to_string(&sanitize_tags(m.tags.clone()))
                .unwrap_or_else(|_| "[]".to_string());
            let color = sanitize_card_color(Some(m.color.clone()));
            let valid_cat: Option<String> = m
                .category_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|cid| {
                    tx.query_row(
                        "SELECT id FROM memo_categories WHERE id = ?1",
                        params![cid],
                        |r| r.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                });
            let changed = tx
                .execute(
                    "INSERT INTO memos (id, category_id, title, content, tags_json, color, pinned, deleted_at, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(id) DO UPDATE SET
                        category_id=excluded.category_id,
                        title=excluded.title,
                        content=excluded.content,
                        tags_json=excluded.tags_json,
                        color=excluded.color,
                        pinned=excluded.pinned,
                        deleted_at=excluded.deleted_at,
                        updated_at=excluded.updated_at",
                    params![
                        id,
                        valid_cat,
                        m.title.trim(),
                        m.content,
                        tags_json,
                        color,
                        if m.pinned { 1i64 } else { 0i64 },
                        m.deleted_at,
                        m.created_at,
                        m.updated_at
                    ],
                )
                .map_err(|e| format!("导入备忘录失败：{e}"))?;
            memo_count += changed;
        }
        tx.commit().map_err(|e| format!("提交导入事务失败：{e}"))?;
        let snapshot = read_snapshot(&conn, &dir)?;
        let _ = app.emit(EVENT_MEMO_UPDATED, ());
        Ok(MemoImportResult {
            imported_memos: memo_count,
            imported_categories: cat_count,
            snapshot,
        })
    })
    .await
}

pub async fn memo_export_markdown(path: String, content: String) -> Result<String, String> {
    blocking(move || {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err("导出路径不能为空".to_string());
        }
        if content.len() > 10 * 1024 * 1024 {
            return Err("备忘录内容超过 10MB 导出上限".to_string());
        }
        let target = PathBuf::from(trimmed);
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&target, content).map_err(|e| format!("写入 Markdown 文件失败：{e}"))?;
        Ok(target.to_string_lossy().to_string())
    })
    .await
}

pub async fn memo_open_data_dir(app: AppHandle) -> Result<(), String> {
    blocking(move || {
        let dir = memo_dir(&app)?;
        crate::accounts::open_path_in_file_manager(&dir)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_once_and_preserves_notes_on_category_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("memos.sqlite");
        let conn = open_db_at(&db).unwrap();
        let snap = read_snapshot(&conn, tmp.path()).unwrap();
        assert_eq!(snap.categories.len(), 4);
        assert_eq!(snap.memos.len(), 1);
        assert_eq!(snap.memos[0].category_id.as_deref(), Some("cat_work"));

        // Deleting a category moves memo to uncategorized instead of deleting it
        conn.execute(
            "UPDATE memos SET category_id = NULL WHERE category_id = 'cat_work'",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM memo_categories WHERE id = 'cat_work'", [])
            .unwrap();
        drop(conn);

        // Re-opening must NOT re-seed deleted category
        let conn2 = open_db_at(&db).unwrap();
        let snap2 = read_snapshot(&conn2, tmp.path()).unwrap();
        assert_eq!(snap2.categories.len(), 3);
        assert_eq!(snap2.memos.len(), 1);
        assert_eq!(snap2.memos[0].category_id, None);
    }

    #[test]
    fn saving_unchanged_memo_preserves_updated_at() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("memos.sqlite");
        let conn = open_db_at(&db).unwrap();

        let (created, did_create) = save_memo_in_db(
            &conn,
            SaveMemoInput {
                id: None,
                category_id: Some("cat_work".into()),
                title: "测试备忘".into(),
                content: "原始内容".into(),
                tags: vec!["标签A".into()],
                color: Some("default".into()),
                pinned: Some(false),
            },
            1_000_000,
        )
        .unwrap();
        assert!(did_create);
        assert_eq!(created.updated_at, 1_000_000);

        // Saving identical content later must NOT bump updated_at
        let (same, did_change) = save_memo_in_db(
            &conn,
            SaveMemoInput {
                id: Some(created.id.clone()),
                category_id: Some("cat_work".into()),
                title: "  测试备忘  ".into(),
                content: "原始内容".into(),
                tags: vec!["标签A".into()],
                color: Some("default".into()),
                pinned: Some(false),
            },
            2_000_000,
        )
        .unwrap();
        assert!(!did_change);
        assert_eq!(same.updated_at, 1_000_000);

        // Real edit DOES bump updated_at
        let (edited, did_edit) = save_memo_in_db(
            &conn,
            SaveMemoInput {
                id: Some(created.id.clone()),
                category_id: Some("cat_work".into()),
                title: "测试备忘".into(),
                content: "修改后的内容".into(),
                tags: vec!["标签A".into()],
                color: Some("default".into()),
                pinned: Some(false),
            },
            3_000_000,
        )
        .unwrap();
        assert!(did_edit);
        assert_eq!(edited.updated_at, 3_000_000);
    }
}
