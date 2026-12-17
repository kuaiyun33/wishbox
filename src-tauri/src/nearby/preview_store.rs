//! 群聊公开网页的本机快照。缓存独立于配对和传输数据库，可由系统回收。

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use tokio::task::spawn_blocking;
use url::Url;

use super::link_preview::{COVER_TYPES, LinkPreview};

/// 同时限制快照数量和实际预览内容字节数，封面按存储后的大小计入。
const MAX_ENTRIES: usize = 512;
const MAX_BYTES: usize = 32 * 1024 * 1024;

/// 仅首次出现可预览链接时打开数据库，各群组共用连接，不持锁等待网络。
#[derive(Clone, Default)]
pub(super) struct PreviewStore {
    db: Arc<Mutex<Option<Connection>>>,
}

impl PreviewStore {
    /// 按网址摘要读取快照。片段不参与 HTTP 请求，查询参数完整参与区分。
    pub(super) async fn get_or_fetch(
        &self,
        root: Option<PathBuf>,
        mut url: Url,
        fetch: impl AsyncFnOnce(Url) -> Option<LinkPreview>,
    ) -> Option<LinkPreview> {
        url.set_fragment(None);
        let key: [u8; 32] = Sha256::digest(url.as_str()).into();
        if let Some(root) = root {
            let store = self.clone();
            if let Ok(Some(preview)) = spawn_blocking(move || store.find(&root, key)).await {
                return Some(preview);
            }
        }

        let preview = fetch(url).await?;
        if preview.title.is_empty() && preview.description.is_empty() && preview.image.is_none() {
            return None;
        }
        let store = self.clone();
        // 写盘失败仍返回已获取的内容，移动所有权避免复制整张封面。
        spawn_blocking(move || {
            let _ = store.insert(key, &preview);
            preview
        })
        .await
        .ok()
    }

    /// SQLite 只保存网址的 SHA-256、卡片字段和大小，不保存原文或网页正文。
    fn open(root: &Path) -> Option<Connection> {
        let path = root.join("nearby");
        let mut dir = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
        dir.recursive(true).create(&path).ok()?;
        let db = Connection::open(path.join("link-previews.sqlite")).ok()?;
        db.busy_timeout(std::time::Duration::from_millis(150))
            .ok()?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS previews (
                url_hash BLOB NOT NULL UNIQUE, bytes INTEGER NOT NULL,
                title TEXT NOT NULL, description TEXT NOT NULL, image TEXT
            );",
        )
        .ok()?;
        Some(db)
    }

    /// 命中只读，不更新访问时间，滚动历史消息不会触发磁盘写入。
    fn find(&self, root: &Path, key: [u8; 32]) -> Option<LinkPreview> {
        let mut db = self.db.lock().ok()?;
        if db.is_none() {
            *db = Self::open(root);
        }
        let mut query = db
            .as_ref()?
            .prepare_cached("SELECT title, description, image FROM previews WHERE url_hash = ?1")
            .ok()?;
        query
            .query_row([key], |row| {
                let image: Option<String> = row.get(2)?;
                Ok(LinkPreview {
                    title: row.get(0)?,
                    description: row.get(1)?,
                    image: image.filter(|value| {
                        value
                            .strip_prefix("data:")
                            .and_then(|uri| uri.split_once(";base64,"))
                            .is_some_and(|(mime, data)| {
                                COVER_TYPES.contains(&mime) && !data.is_empty()
                            })
                    }),
                })
            })
            .ok()
    }

    /// 在一次事务内保存和淘汰最早写入的快照，仅用大小列累计容量。
    fn insert(&self, key: [u8; 32], preview: &LinkPreview) -> rusqlite::Result<()> {
        let mut guard = self.db.lock().unwrap_or_else(|error| error.into_inner());
        let Some(db) = guard.as_mut() else {
            return Ok(());
        };
        let bytes = preview.title.len()
            + preview.description.len()
            + preview.image.as_ref().map_or(0, String::len);
        let tx = db.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO previews (url_hash, bytes, title, description, image)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                key,
                bytes,
                preview.title,
                preview.description,
                preview.image
            ],
        )?;
        tx.execute(
            "DELETE FROM previews WHERE rowid IN (
                SELECT id FROM (
                    SELECT rowid AS id, row_number() OVER newest AS position,
                           sum(bytes) OVER newest AS total
                    FROM previews WINDOW newest AS (ORDER BY rowid DESC)
                ) WHERE position > ?1 OR total > ?2
            )",
            params![MAX_ENTRIES, MAX_BYTES],
        )?;
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article() -> LinkPreview {
        LinkPreview {
            title: "徒步指南".into(),
            description: "从山谷到云端".into(),
            image: Some("data:image/png;base64,aW1hZ2U=".into()),
        }
    }

    #[tokio::test]
    async fn snapshots_survive_restart_and_ignore_only_fragments() {
        let directory = tempfile::tempdir().unwrap();
        let root = Some(directory.path().to_owned());
        let mut url = Url::parse("https://example.org/read?id=1#top").unwrap();
        let store = PreviewStore::default();
        let mut calls = 0;
        let mut fetch = async |target: Url| {
            assert!(target.fragment().is_none());
            calls += 1;
            Some(article())
        };
        for fragment in ["start", "next"] {
            url.set_fragment(Some(fragment));
            store
                .get_or_fetch(root.clone(), url.clone(), &mut fetch)
                .await
                .unwrap();
        }
        assert_eq!(calls, 1);
        drop(store);

        let reopened = PreviewStore::default();
        let saved = reopened
            .get_or_fetch(root.clone(), url.clone(), async |_| panic!("cache miss"))
            .await
            .unwrap();
        assert_eq!(saved.title, article().title);
        assert_eq!(saved.description, article().description);
        assert_eq!(saved.image, article().image);
        url.set_query(Some("id=2"));
        assert!(
            reopened
                .get_or_fetch(root, url, async |_| None)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn failures_and_verification_pages_do_not_prevent_a_later_success() {
        let directory = tempfile::tempdir().unwrap();
        let root = Some(directory.path().to_owned());
        let store = PreviewStore::default();
        let url = Url::parse("https://example.org/").unwrap();
        for result in [None, Some(LinkPreview::default())] {
            assert!(
                store
                    .get_or_fetch(root.clone(), url.clone(), async |_| result)
                    .await
                    .is_none()
            );
        }
        let preview = store
            .get_or_fetch(root, url, async |_| Some(article()))
            .await
            .unwrap();
        assert_eq!(preview.title, article().title);
    }

    #[tokio::test]
    async fn unusable_cache_directory_keeps_the_live_result() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let root = Some(file.path().to_owned());
        let url = Url::parse("https://example.org/").unwrap();
        let result = PreviewStore::default()
            .get_or_fetch(root, url, async |_| Some(article()))
            .await;
        assert_eq!(result.unwrap().image, article().image);
    }

    #[test]
    fn eviction_obeys_entry_and_byte_limits() {
        let folder = tempfile::tempdir().unwrap();
        let store = PreviewStore::default();
        let root = folder.path();
        assert!(store.find(root, [0; 32]).is_none());
        {
            let guard = store.db.lock().unwrap();
            let active = guard.as_ref().unwrap();
            active
                .execute(
                    "WITH RECURSIVE ids(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM ids WHERE i < ?1)
                 INSERT INTO previews (url_hash, bytes, title, description)
                 SELECT randomblob(32), 1, 'a', '' FROM ids",
                    [MAX_ENTRIES],
                )
                .unwrap();
        }
        store.insert([1; 32], &article()).unwrap();
        {
            let guard = store.db.lock().unwrap();
            let active = guard.as_ref().unwrap();
            let count: usize = active
                .query_row("SELECT count(*) FROM previews", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, MAX_ENTRIES);
            active
                .execute(
                    "UPDATE previews SET bytes = ?1 WHERE url_hash = ?2",
                    params![MAX_BYTES, [1u8; 32]],
                )
                .unwrap();
        }
        store.insert([2; 32], &article()).unwrap();
        assert!(store.find(root, [1; 32]).is_none());
        assert_eq!(store.find(root, [2; 32]).unwrap().title, article().title);
    }
}
