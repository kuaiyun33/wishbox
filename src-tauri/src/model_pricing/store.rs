//! 全系统模型定价 SQLite 存储、内存缓存、旧数据迁移与远程同步引擎。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use tauri::{AppHandle, Manager};

use super::catalog::format_million;
use super::constants::{
    CATALOG_REFRESH_INTERVAL_DEFAULT, CATALOG_REFRESH_INTERVAL_KEY, CATALOG_SOURCE_KEY,
    CATALOG_SYNCED_AT_KEY, MIGRATED_LEGACY_CODEX_KEY, catalog_refresh_interval_label,
    snap_catalog_refresh_interval_minutes,
};
use super::lookup::{find_in_rows, model_pricing_candidates};
use super::seed::PRICING_SEED;
use super::types::{
    CatalogPricingRow, FetchedCatalog, ModelPricingItem, ModelPricingListQuery,
    ModelPricingListResult, ModelPricingRates, ModelPricingRefreshIntervalResult,
    ModelPricingSaveInput, ModelPricingSyncResult,
};

const PRICING_DIR_NAME: &str = "model-pricing";
const PRICING_DB_FILE_NAME: &str = "model_pricing.sqlite";

#[derive(Debug, Clone)]
pub(crate) struct PricingMemoryCache {
    pub(crate) rows: Vec<ModelPricingRates>,
    pub(crate) by_id: HashMap<String, usize>,
}

static DB_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static DB_PATH_STORE: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();
static MEMORY_CACHE: OnceLock<RwLock<Option<PricingMemoryCache>>> = OnceLock::new();

fn db_lock() -> &'static Mutex<()> {
    DB_LOCK.get_or_init(|| Mutex::new(()))
}

fn db_path_store() -> &'static RwLock<Option<PathBuf>> {
    DB_PATH_STORE.get_or_init(|| RwLock::new(None))
}

fn memory_cache_lock() -> &'static RwLock<Option<PricingMemoryCache>> {
    MEMORY_CACHE.get_or_init(|| RwLock::new(None))
}

pub(crate) fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub(crate) fn resolve_db_path(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{e}"))?;
    let dir = base.join(PRICING_DIR_NAME);
    fs::create_dir_all(&dir).map_err(|e| format!("创建模型定价数据目录失败：{e}"))?;
    let path = dir.join(PRICING_DB_FILE_NAME);
    if let Ok(mut guard) = db_path_store().write() {
        *guard = Some(path.clone());
    }
    Ok(path)
}

/// 校验并规范化单价字符串（必须为合法非负十进制数字）。
pub(crate) fn normalize_price_str(value: &str, field: &str) -> Result<String, String> {
    let text = value.trim();
    if text.is_empty() {
        return Err(format!("{field}不能为空"));
    }
    let mut dot_count = 0usize;
    let mut has_digit = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            has_digit = true;
        } else if ch == '.' {
            dot_count += 1;
            if dot_count > 1 {
                return Err(format!("{field}必须是非负数"));
            }
        } else {
            return Err(format!("{field}必须是非负数"));
        }
    }
    if !has_digit || text.starts_with('.') || text.ends_with('.') {
        return Err(format!("{field}必须是非负数"));
    }
    let parsed = text
        .parse::<f64>()
        .map_err(|_| format!("{field}必须是非负数"))?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err(format!("{field}必须是非负数"));
    }
    Ok(text.to_string())
}

fn parse_rate_number(value: &str) -> f64 {
    match value.trim().parse::<f64>() {
        Ok(n) if n.is_finite() && n >= 0.0 => n,
        _ => 0.0,
    }
}

fn item_to_rates(item: &ModelPricingItem) -> ModelPricingRates {
    ModelPricingRates {
        model_id: item.model_id.clone(),
        display_name: item.display_name.clone(),
        input: parse_rate_number(&item.input_cost_per_million),
        output: parse_rate_number(&item.output_cost_per_million),
        cache_read: parse_rate_number(&item.cache_read_cost_per_million),
        cache_creation: parse_rate_number(&item.cache_creation_cost_per_million),
        builtin: item.builtin,
    }
}

fn build_cache_from_rates(rows: Vec<ModelPricingRates>) -> PricingMemoryCache {
    let mut by_id = HashMap::with_capacity(rows.len());
    for (idx, row) in rows.iter().enumerate() {
        by_id.insert(row.model_id.clone(), idx);
    }
    PricingMemoryCache { rows, by_id }
}

fn build_seed_memory_cache() -> PricingMemoryCache {
    let rows: Vec<ModelPricingRates> = PRICING_SEED
        .iter()
        .map(|&(id, name, input, output, cache_read, cache_creation)| ModelPricingRates {
            model_id: id.to_ascii_lowercase(),
            display_name: name.to_string(),
            input: parse_rate_number(input),
            output: parse_rate_number(output),
            cache_read: parse_rate_number(cache_read),
            cache_creation: parse_rate_number(cache_creation),
            builtin: true,
        })
        .collect();
    build_cache_from_rates(rows)
}

fn row_to_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<ModelPricingItem> {
    Ok(ModelPricingItem {
        model_id: row.get(0)?,
        display_name: row.get(1)?,
        input_cost_per_million: row.get(2)?,
        output_cost_per_million: row.get(3)?,
        cache_read_cost_per_million: row.get(4)?,
        cache_creation_cost_per_million: row.get(5)?,
        builtin: row.get::<_, i64>(6)? == 1,
        updated_at_ms: row.get(7)?,
    })
}

fn read_setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM pricing_settings WHERE key = ?1",
        params![key],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn write_setting(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO pricing_settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(|e| format!("写入定价设置失败：{e}"))?;
    Ok(())
}

/// 打开并初始化定价数据库（含建表与种子写入）。
pub(crate) fn open_and_init_db_at(path: &Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建模型定价目录失败：{e}"))?;
    }
    let conn = Connection::open(path).map_err(|e| format!("打开模型定价数据库失败：{e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");

    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS model_pricing (
            model_id TEXT PRIMARY KEY,
            display_name TEXT NOT NULL DEFAULT '',
            input_cost_per_million TEXT NOT NULL DEFAULT '0',
            output_cost_per_million TEXT NOT NULL DEFAULT '0',
            cache_read_cost_per_million TEXT NOT NULL DEFAULT '0',
            cache_creation_cost_per_million TEXT NOT NULL DEFAULT '0',
            builtin INTEGER NOT NULL DEFAULT 1,
            updated_at_ms INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS pricing_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        "#,
    )
    .map_err(|e| format!("初始化模型定价表失败：{e}"))?;

    seed_pricing(&conn)?;
    Ok(conn)
}

/// 写入内置种子：
/// - 若已成功联网拉价（存在 `pricingCatalogSyncedAt`），仅补缺不覆盖（`DO NOTHING`）；
/// - 否则仅更新 `builtin = 1` 的内置行，绝不覆盖用户改过的自定义行（`builtin = 0`）。
fn seed_pricing(conn: &Connection) -> Result<(), String> {
    let now = now_ms();
    let catalog_synced = read_setting(conn, CATALOG_SYNCED_AT_KEY)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);

    let sql = if catalog_synced {
        r#"
        INSERT INTO model_pricing (
            model_id, display_name, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million, cache_creation_cost_per_million, builtin, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
        ON CONFLICT(model_id) DO NOTHING
        "#
    } else {
        r#"
        INSERT INTO model_pricing (
            model_id, display_name, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million, cache_creation_cost_per_million, builtin, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
        ON CONFLICT(model_id) DO UPDATE SET
            display_name = excluded.display_name,
            input_cost_per_million = excluded.input_cost_per_million,
            output_cost_per_million = excluded.output_cost_per_million,
            cache_read_cost_per_million = excluded.cache_read_cost_per_million,
            cache_creation_cost_per_million = excluded.cache_creation_cost_per_million,
            updated_at_ms = excluded.updated_at_ms
        WHERE model_pricing.builtin = 1
        "#
    };

    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("开启种子写入事务失败：{e}"))?;
    {
        let mut stmt = tx
            .prepare(sql)
            .map_err(|e| format!("准备种子写入语句失败：{e}"))?;
        for &(model_id, display_name, input, output, cache_read, cache_creation) in PRICING_SEED {
            stmt.execute(params![
                model_id.to_ascii_lowercase(),
                display_name,
                input,
                output,
                cache_read,
                cache_creation,
                now
            ])
            .map_err(|e| format!("写入模型种子 {model_id} 失败：{e}"))?;
        }
    }
    tx.commit()
        .map_err(|e| format!("提交种子写入事务失败：{e}"))?;
    Ok(())
}

fn load_all_items_from_conn(conn: &Connection) -> Result<Vec<ModelPricingItem>, String> {
    let mut stmt = conn
        .prepare(
            r#"
            SELECT model_id, display_name, input_cost_per_million, output_cost_per_million,
                   cache_read_cost_per_million, cache_creation_cost_per_million, builtin, updated_at_ms
            FROM model_pricing
            ORDER BY builtin ASC, model_id ASC
            "#,
        )
        .map_err(|e| format!("查询模型定价列表失败：{e}"))?;
    let rows = stmt
        .query_map([], row_to_item)
        .map_err(|e| format!("读取模型定价列表失败：{e}"))?;
    let mut items = Vec::new();
    for item in rows {
        if let Ok(row) = item {
            items.push(row);
        }
    }
    Ok(items)
}

fn refresh_memory_cache_from_conn(conn: &Connection) -> Result<(), String> {
    let items = load_all_items_from_conn(conn)?;
    let rates: Vec<ModelPricingRates> = items.iter().map(item_to_rates).collect();
    let cache = build_cache_from_rates(rates);
    if let Ok(mut guard) = memory_cache_lock().write() {
        *guard = Some(cache);
    }
    Ok(())
}

/// 一次性将旧版 `codex_service.json` 中用户自定义过（与旧预设不同）的模型单价迁移为全局自定义定价。
fn migrate_legacy_codex_pricings_if_needed(app: &AppHandle, conn: &Connection) -> Result<(), String> {
    if read_setting(conn, MIGRATED_LEGACY_CODEX_KEY).as_deref() == Some("1") {
        return Ok(());
    }

    if let Ok(collection) = crate::codex_service::store::load_collection(app) {
        if !collection.model_pricings.is_empty() {
            let legacy_presets: HashMap<String, (f64, f64, f64)> =
                crate::codex_service::models::default_model_pricing_presets()
                    .into_iter()
                    .map(|p| {
                        (
                            p.model_id.trim().to_ascii_lowercase(),
                            (
                                p.input_usd_per_million,
                                p.output_usd_per_million,
                                p.cached_input_usd_per_million
                                    .unwrap_or(p.input_usd_per_million * 0.1),
                            ),
                        )
                    })
                    .collect();

            let now = now_ms();
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| format!("开启旧版定价迁移事务失败：{e}"))?;
            for old in &collection.model_pricings {
                let model_id = old.model_id.trim().to_ascii_lowercase();
                if model_id.is_empty() {
                    continue;
                }
                let cached = old
                    .cached_input_usd_per_million
                    .unwrap_or(old.input_usd_per_million * 0.1);
                let is_unchanged_legacy_preset = legacy_presets.get(&model_id).is_some_and(
                    |&(pi, po, pc)| {
                        (pi - old.input_usd_per_million).abs() < 1e-9
                            && (po - old.output_usd_per_million).abs() < 1e-9
                            && (pc - cached).abs() < 1e-9
                    },
                );
                if is_unchanged_legacy_preset {
                    continue;
                }
                let existing_name: Option<String> = tx
                    .query_row(
                        "SELECT display_name FROM model_pricing WHERE model_id = ?1",
                        params![model_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten();
                let display_name = existing_name
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| model_id.clone());

                let _ = tx.execute(
                    r#"
                    INSERT INTO model_pricing (
                        model_id, display_name, input_cost_per_million, output_cost_per_million,
                        cache_read_cost_per_million, cache_creation_cost_per_million, builtin, updated_at_ms
                    ) VALUES (?1, ?2, ?3, ?4, ?5, '0', 0, ?6)
                    ON CONFLICT(model_id) DO UPDATE SET
                        input_cost_per_million = excluded.input_cost_per_million,
                        output_cost_per_million = excluded.output_cost_per_million,
                        cache_read_cost_per_million = excluded.cache_read_cost_per_million,
                        builtin = 0,
                        updated_at_ms = excluded.updated_at_ms
                    WHERE model_pricing.builtin = 1
                    "#,
                    params![
                        model_id,
                        display_name,
                        format_million(old.input_usd_per_million),
                        format_million(old.output_usd_per_million),
                        format_million(cached),
                        now
                    ],
                );
            }
            tx.commit()
                .map_err(|e| format!("提交旧版定价迁移事务失败：{e}"))?;
        }
    }

    write_setting(conn, MIGRATED_LEGACY_CODEX_KEY, "1")?;
    Ok(())
}

/// 启动时初始化存储、迁移旧版自定义单价并预热内存查价缓存。
pub(crate) fn init_storage(app: &AppHandle) -> Result<(), String> {
    let path = resolve_db_path(app)?;
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_and_init_db_at(&path)?;
    migrate_legacy_codex_pricings_if_needed(app, &conn)?;
    refresh_memory_cache_from_conn(&conn)?;
    Ok(())
}

/// 确保内存缓存可用（运行期读 SQLite 预热；纯单元测试无 AppHandle 时直接加载种子）。
fn ensure_memory_cache() -> PricingMemoryCache {
    if let Ok(guard) = memory_cache_lock().read() {
        if let Some(cache) = guard.as_ref() {
            return cache.clone();
        }
    }
    let configured_path = db_path_store().read().ok().and_then(|g| g.clone());
    if let Some(path) = configured_path {
        if let Ok(_guard) = db_lock().lock() {
            if let Ok(conn) = open_and_init_db_at(&path) {
                if refresh_memory_cache_from_conn(&conn).is_ok() {
                    if let Ok(guard) = memory_cache_lock().read() {
                        if let Some(cache) = guard.as_ref() {
                            return cache.clone();
                        }
                    }
                }
            }
        }
    }
    build_seed_memory_cache()
}

/// 热路径查价：直接从进程内缓存按剥壳多级规则查单价（零磁盘 I/O）。
pub(crate) fn find_model_pricing(model_id: &str) -> Option<ModelPricingRates> {
    if let Ok(guard) = memory_cache_lock().read() {
        if let Some(cache) = guard.as_ref() {
            return find_in_rows(&cache.rows, &cache.by_id, model_id);
        }
    }
    let cache = ensure_memory_cache();
    find_in_rows(&cache.rows, &cache.by_id, model_id)
}

/// 获取内存缓存中的全部费率列表（供兼容旧快照字段与前端映射使用）。
pub(crate) fn list_all_rates_cached() -> Vec<ModelPricingRates> {
    if let Ok(guard) = memory_cache_lock().read() {
        if let Some(cache) = guard.as_ref() {
            return cache.rows.clone();
        }
    }
    ensure_memory_cache().rows
}

/// 读取当前持久化的自动刷新间隔（分钟）。
pub(crate) fn get_refresh_interval_minutes_at(path: &Path) -> Result<u32, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_and_init_db_at(path)?;
    Ok(read_refresh_interval_minutes_from_conn(&conn))
}

fn read_refresh_interval_minutes_from_conn(conn: &Connection) -> u32 {
    let parsed = read_setting(conn, CATALOG_REFRESH_INTERVAL_KEY)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(CATALOG_REFRESH_INTERVAL_DEFAULT);
    snap_catalog_refresh_interval_minutes(parsed)
}

/// 读取上次远程同步时间戳（毫秒）。
pub(crate) fn get_last_synced_at_ms_at(path: &Path) -> Result<Option<i64>, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_and_init_db_at(path)?;
    Ok(read_last_synced_at_ms_from_conn(&conn))
}

fn read_last_synced_at_ms_from_conn(conn: &Connection) -> Option<i64> {
    read_setting(conn, CATALOG_SYNCED_AT_KEY)
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&ms| ms > 0)
}

/// 列出定价（支持关键词筛选与分页，同时附带自动刷新间隔与上次同步信息）。
pub(crate) fn list_at(
    path: &Path,
    query: Option<&ModelPricingListQuery>,
) -> Result<ModelPricingListResult, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_and_init_db_at(path)?;
    let keyword = query
        .and_then(|q| q.search.as_deref())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let limit = query
        .and_then(|q| q.limit)
        .unwrap_or(1000)
        .clamp(1, 2000);
    let offset = query.and_then(|q| q.offset).unwrap_or(0);

    let (total, items) = if keyword.is_empty() {
        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM model_pricing", [], |r| r.get(0))
            .map_err(|e| format!("统计模型定价总数失败：{e}"))?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT model_id, display_name, input_cost_per_million, output_cost_per_million,
                       cache_read_cost_per_million, cache_creation_cost_per_million, builtin, updated_at_ms
                FROM model_pricing
                ORDER BY builtin ASC, model_id ASC
                LIMIT ?1 OFFSET ?2
                "#,
            )
            .map_err(|e| format!("查询模型定价失败：{e}"))?;
        let rows = stmt
            .query_map(params![limit as i64, offset as i64], row_to_item)
            .map_err(|e| format!("读取模型定价失败：{e}"))?
            .flatten()
            .collect::<Vec<_>>();
        (total.max(0) as usize, rows)
    } else {
        let total: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM model_pricing WHERE LOWER(model_id) LIKE '%' || ?1 || '%' OR LOWER(display_name) LIKE '%' || ?1 || '%'",
                params![keyword],
                |r| r.get(0),
            )
            .map_err(|e| format!("统计模型定价总数失败：{e}"))?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT model_id, display_name, input_cost_per_million, output_cost_per_million,
                       cache_read_cost_per_million, cache_creation_cost_per_million, builtin, updated_at_ms
                FROM model_pricing
                WHERE LOWER(model_id) LIKE '%' || ?1 || '%' OR LOWER(display_name) LIKE '%' || ?1 || '%'
                ORDER BY builtin ASC, model_id ASC
                LIMIT ?2 OFFSET ?3
                "#,
            )
            .map_err(|e| format!("搜索模型定价失败：{e}"))?;
        let rows = stmt
            .query_map(params![keyword, limit as i64, offset as i64], row_to_item)
            .map_err(|e| format!("读取搜索结果失败：{e}"))?
            .flatten()
            .collect::<Vec<_>>();
        (total.max(0) as usize, rows)
    };

    let refresh_interval_minutes = read_refresh_interval_minutes_from_conn(&conn);
    let last_synced_at_ms = read_last_synced_at_ms_from_conn(&conn);
    let last_sync_source = read_setting(&conn, CATALOG_SOURCE_KEY).filter(|s| !s.trim().is_empty());

    Ok(ModelPricingListResult {
        items,
        total,
        refresh_interval_minutes,
        last_synced_at_ms,
        last_sync_source,
    })
}

/// 新增或编辑一条模型定价（标记 `builtin = 0`，避免后续同步覆盖）。
pub(crate) fn save_at(
    path: &Path,
    input: &ModelPricingSaveInput,
) -> Result<ModelPricingItem, String> {
    let model_id = input.model_id.trim().to_ascii_lowercase();
    if model_id.is_empty() {
        return Err("模型 ID 不能为空".to_string());
    }
    let display_name = {
        let trimmed = input.display_name.trim();
        if trimmed.is_empty() {
            model_id.clone()
        } else {
            trimmed.to_string()
        }
    };
    let input_cost = normalize_price_str(&input.input_cost_per_million, "输入成本")?;
    let output_cost = normalize_price_str(&input.output_cost_per_million, "输出成本")?;
    let cache_read_cost = normalize_price_str(&input.cache_read_cost_per_million, "缓存命中成本")?;
    let cache_creation_cost =
        normalize_price_str(&input.cache_creation_cost_per_million, "缓存创建成本")?;
    let now = now_ms();

    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_and_init_db_at(path)?;
    conn.execute(
        r#"
        INSERT INTO model_pricing (
            model_id, display_name, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million, cache_creation_cost_per_million, builtin, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)
        ON CONFLICT(model_id) DO UPDATE SET
            display_name = excluded.display_name,
            input_cost_per_million = excluded.input_cost_per_million,
            output_cost_per_million = excluded.output_cost_per_million,
            cache_read_cost_per_million = excluded.cache_read_cost_per_million,
            cache_creation_cost_per_million = excluded.cache_creation_cost_per_million,
            builtin = 0,
            updated_at_ms = excluded.updated_at_ms
        "#,
        params![
            model_id,
            display_name,
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            now
        ],
    )
    .map_err(|e| format!("保存模型定价失败：{e}"))?;

    refresh_memory_cache_from_conn(&conn)?;

    Ok(ModelPricingItem {
        model_id,
        display_name,
        input_cost_per_million: input_cost,
        output_cost_per_million: output_cost,
        cache_read_cost_per_million: cache_read_cost,
        cache_creation_cost_per_million: cache_creation_cost,
        builtin: false,
        updated_at_ms: now,
    })
}

/// 删除一条模型定价。
pub(crate) fn delete_at(path: &Path, model_id: &str) -> Result<bool, String> {
    let key = model_id.trim().to_ascii_lowercase();
    if key.is_empty() {
        return Err("模型 ID 不能为空".to_string());
    }
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_and_init_db_at(path)?;
    let affected = conn
        .execute("DELETE FROM model_pricing WHERE model_id = ?1", params![key])
        .map_err(|e| format!("删除模型定价失败：{e}"))?;
    refresh_memory_cache_from_conn(&conn)?;
    Ok(affected > 0)
}

/// 修改自动刷新间隔并持久化。
pub(crate) fn set_refresh_interval_minutes_at(
    path: &Path,
    minutes: u32,
) -> Result<ModelPricingRefreshIntervalResult, String> {
    let snapped = snap_catalog_refresh_interval_minutes(minutes);
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_and_init_db_at(path)?;
    write_setting(&conn, CATALOG_REFRESH_INTERVAL_KEY, &snapped.to_string())?;
    Ok(ModelPricingRefreshIntervalResult {
        refresh_interval_minutes: snapped,
        message: format!("已设为{}", catalog_refresh_interval_label(snapped)),
    })
}

fn same_prices(row: &ModelPricingItem, src: &CatalogPricingRow) -> bool {
    row.input_cost_per_million == src.input_cost_per_million
        && row.output_cost_per_million == src.output_cost_per_million
        && row.cache_read_cost_per_million == src.cache_read_cost_per_million
        && row.cache_creation_cost_per_million == src.cache_creation_cost_per_million
}

/// 将从远程拉取的价目表合并写入数据库（跳过用户自定义行 `builtin = 0`，更新内置行并补新模型）。
pub(crate) fn apply_fetched_catalog_at(
    path: &Path,
    pulled: &FetchedCatalog,
) -> Result<ModelPricingSyncResult, String> {
    let _guard = db_lock().lock().map_err(|e| e.to_string())?;
    let conn = open_and_init_db_at(path)?;
    let existing_rows = load_all_items_from_conn(&conn)?;
    let mut existing: HashMap<String, ModelPricingItem> = existing_rows
        .iter()
        .cloned()
        .map(|row| (row.model_id.clone(), row))
        .collect();
    let catalog_by_id: HashMap<String, &CatalogPricingRow> = pulled
        .rows
        .iter()
        .map(|row| (row.model_id.clone(), row))
        .collect();

    let now = now_ms();
    let mut updated = 0usize;
    let mut added = 0usize;
    let mut skipped_custom = 0usize;
    let mut unchanged = 0usize;
    let mut changed_ids: HashSet<String> = HashSet::new();

    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("开启价目同步事务失败：{e}"))?;
    {
        let mut upsert = tx
            .prepare(
                r#"
                INSERT INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million, builtin, updated_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
                ON CONFLICT(model_id) DO UPDATE SET
                    display_name = excluded.display_name,
                    input_cost_per_million = excluded.input_cost_per_million,
                    output_cost_per_million = excluded.output_cost_per_million,
                    cache_read_cost_per_million = excluded.cache_read_cost_per_million,
                    cache_creation_cost_per_million = excluded.cache_creation_cost_per_million,
                    updated_at_ms = excluded.updated_at_ms
                WHERE model_pricing.builtin = 1
                "#,
            )
            .map_err(|e| format!("准备价目同步语句失败：{e}"))?;

        let mut apply_one = |model_id: &str, src: &CatalogPricingRow, rename: bool| -> Result<(), String> {
            if let Some(current) = existing.get(model_id) {
                if !current.builtin {
                    skipped_custom += 1;
                    return Ok(());
                }
                let display_name = if rename {
                    src.display_name.clone()
                } else {
                    current.display_name.clone()
                };
                if current.display_name == display_name && same_prices(current, src) {
                    unchanged += 1;
                    return Ok(());
                }
                upsert
                    .execute(params![
                        model_id,
                        display_name,
                        src.input_cost_per_million,
                        src.output_cost_per_million,
                        src.cache_read_cost_per_million,
                        src.cache_creation_cost_per_million,
                        now
                    ])
                    .map_err(|e| format!("更新模型 {model_id} 单价失败：{e}"))?;
                updated += 1;
                changed_ids.insert(model_id.to_string());
                existing.insert(
                    model_id.to_string(),
                    ModelPricingItem {
                        model_id: model_id.to_string(),
                        display_name,
                        input_cost_per_million: src.input_cost_per_million.clone(),
                        output_cost_per_million: src.output_cost_per_million.clone(),
                        cache_read_cost_per_million: src.cache_read_cost_per_million.clone(),
                        cache_creation_cost_per_million: src.cache_creation_cost_per_million.clone(),
                        builtin: true,
                        updated_at_ms: now,
                    },
                );
            } else {
                upsert
                    .execute(params![
                        model_id,
                        src.display_name,
                        src.input_cost_per_million,
                        src.output_cost_per_million,
                        src.cache_read_cost_per_million,
                        src.cache_creation_cost_per_million,
                        now
                    ])
                    .map_err(|e| format!("新增模型 {model_id} 单价失败：{e}"))?;
                added += 1;
                changed_ids.insert(model_id.to_string());
                existing.insert(
                    model_id.to_string(),
                    ModelPricingItem {
                        model_id: model_id.to_string(),
                        display_name: src.display_name.clone(),
                        input_cost_per_million: src.input_cost_per_million.clone(),
                        output_cost_per_million: src.output_cost_per_million.clone(),
                        cache_read_cost_per_million: src.cache_read_cost_per_million.clone(),
                        cache_creation_cost_per_million: src.cache_creation_cost_per_million.clone(),
                        builtin: true,
                        updated_at_ms: now,
                    },
                );
            }
            Ok(())
        };

        // 1. 直接应用远程拉到的每一条官方模型单价
        for src in &pulled.rows {
            apply_one(&src.model_id, src, true)?;
        }

        // 2. 对库中既有 builtin 别名/带日期/带思考后缀模型，尝试回溯候选基础模型同步单价（保留原显示名）
        for row in &existing_rows {
            if !row.builtin || catalog_by_id.contains_key(&row.model_id) {
                continue;
            }
            let hit = model_pricing_candidates(&row.model_id)
                .into_iter()
                .find_map(|candidate| catalog_by_id.get(&candidate).copied());
            if let Some(src) = hit {
                apply_one(&row.model_id, src, false)?;
            }
        }
    }

    write_setting(&tx, CATALOG_SYNCED_AT_KEY, &now.to_string())?;
    write_setting(&tx, CATALOG_SOURCE_KEY, &pulled.source)?;
    tx.commit()
        .map_err(|e| format!("提交价目同步事务失败：{e}"))?;

    refresh_memory_cache_from_conn(&conn)?;

    Ok(ModelPricingSyncResult {
        source: pulled.source.clone(),
        updated,
        added,
        skipped_custom,
        unchanged,
        total: pulled.rows.len(),
        synced_at_ms: now,
        codex_logs_repriced: 0,
    })
}
