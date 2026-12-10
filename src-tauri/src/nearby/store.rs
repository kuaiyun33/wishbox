//! 近传的配对配置、传输进度与本机接收目录

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

use crate::accounts::storage::write_private_file_atomic;

use super::wire::{Offer, Profile};

/// 旧版本曾将配对凭据写入系统钥匙串；切换本地存储后提示用户重连一次，不再触发钥匙串弹窗。
pub const MISSING_TOKEN_ERROR: &str =
    "局域网传输凭据已改用本地文件存储，不再读取系统钥匙串，请点击「+」重新加入一次共享群组";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: Uuid,
    pub name: String,
    pub size: u64,
    pub offset: u64,
    pub upload: bool,
    pub status: TransferStatus,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer: Option<Offer>,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TransferStatus {
    Running,
    Waiting,
    Paused,
    Complete,
    Cancelled,
    Failed,
}

pub struct Store {
    db: Connection,
    pub root: PathBuf,
}

impl Store {
    pub fn open(app: &AppHandle) -> Result<Self, String> {
        let root = app.path().app_data_dir().map_err(display)?.join("nearby");
        Self::open_at(root)
    }

    fn open_at(root: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&root).map_err(display)?;
        let db = Connection::open(root.join("nearby.sqlite")).map_err(display)?;
        db.busy_timeout(std::time::Duration::from_secs(3))
            .map_err(display)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS transfers (
                server_id TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL,
                PRIMARY KEY (server_id, id)
             );",
        )
        .map_err(display)?;
        Ok(Self { db, root })
    }

    fn token_path(&self, device_id: Uuid) -> PathBuf {
        self.root.join(format!("token-{device_id}.key"))
    }

    /// 读取配对设备保存在本地应用目录中的凭据，不访问系统钥匙串。
    pub fn token(&self, profile: &Profile) -> Result<Option<String>, String> {
        match std::fs::read_to_string(self.token_path(profile.device_id)) {
            Ok(raw) => {
                let token = raw.trim();
                Ok((!token.is_empty()).then(|| token.to_string()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(display(error)),
        }
    }

    /// 以仅当前用户可读写（0600）的方式原子写入本地配对凭据。
    pub fn set_token(&self, profile: &Profile, token: &str) -> Result<(), String> {
        write_private_file_atomic(&self.token_path(profile.device_id), token.as_bytes())
            .map_err(display)
    }

    /// 删除指定配对设备的本地凭据文件（不存在时直接忽略）。
    pub fn delete_token(&self, profile: &Profile) -> Result<(), String> {
        match std::fs::remove_file(self.token_path(profile.device_id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(display(error)),
        }
    }

    pub fn profile(&self) -> Result<Option<Profile>, String> {
        self.setting("profile")
    }

    pub fn set_profile(&self, profile: &Profile) -> Result<(), String> {
        self.set_setting("profile", profile)
    }

    pub fn forget(&self) -> Result<(), String> {
        self.db
            .execute("DELETE FROM settings WHERE key = 'profile'", [])
            .map_err(display)?;
        Ok(())
    }

    pub fn receive_folder(&self) -> Result<PathBuf, String> {
        Ok(self
            .setting("receive_folder")?
            .unwrap_or_else(|| self.root.join("received")))
    }

    pub fn set_receive_folder(&self, path: &Path) -> Result<(), String> {
        self.set_setting("receive_folder", &path)
    }

    pub fn reset_receive_folder(&self) -> Result<PathBuf, String> {
        self.db
            .execute("DELETE FROM settings WHERE key = 'receive_folder'", [])
            .map_err(display)?;
        self.receive_folder()
    }

    fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, String> {
        let value: Option<String> = self
            .db
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(display)?;
        value
            .map(|value| serde_json::from_str(&value).map_err(display))
            .transpose()
    }

    fn set_setting(&self, key: &str, value: &impl Serialize) -> Result<(), String> {
        self.db
            .execute(
                "REPLACE INTO settings(key, value) VALUES (?1, ?2)",
                params![key, serde_json::to_string(value).map_err(display)?,],
            )
            .map_err(display)?;
        Ok(())
    }

    pub fn save_transfer(&self, server: Uuid, item: &Transfer) -> Result<(), String> {
        self.db
            .execute(
                "REPLACE INTO transfers(server_id, id, data) VALUES (?1, ?2, ?3)",
                params![
                    server.to_string(),
                    item.id.to_string(),
                    serde_json::to_string(item).map_err(display)?,
                ],
            )
            .map_err(display)?;
        Ok(())
    }

    pub fn transfer(&self, server: Uuid, id: Uuid) -> Result<Option<Transfer>, String> {
        let value: Option<String> = self
            .db
            .query_row(
                "SELECT data FROM transfers WHERE server_id = ?1 AND id = ?2",
                params![server.to_string(), id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(display)?;
        value
            .map(|value| serde_json::from_str(&value).map_err(display))
            .transpose()
    }

    pub fn transfers(&self, server: Uuid) -> Result<Vec<Transfer>, String> {
        let mut statement = self
            .db
            .prepare("SELECT data FROM transfers WHERE server_id = ?1 ORDER BY rowid DESC")
            .map_err(display)?;
        let rows = statement
            .query_map([server.to_string()], |row| row.get::<_, String>(0))
            .map_err(display)?;
        rows.map(|row| serde_json::from_str(&row.map_err(display)?).map_err(display))
            .collect()
    }
}

pub fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_profile() -> Profile {
        Profile {
            server_id: Uuid::new_v4(),
            server_name: "DESKTOP-TEST".into(),
            device_id: Uuid::new_v4(),
            host: "127.0.0.1".into(),
            port: 47717,
            pin: "sha256:test".into(),
        }
    }

    #[test]
    fn token_persists_locally_with_private_permissions() {
        let root = std::env::temp_dir().join(format!("wishbox-nearby-test-{}", Uuid::new_v4()));
        let store = Store::open_at(root.clone()).expect("open store");
        let profile = sample_profile();

        assert_eq!(store.token(&profile).expect("read empty"), None);
        store.set_token(&profile, "secret-token-hex").expect("write token");
        assert_eq!(
            store.token(&profile).expect("read token").as_deref(),
            Some("secret-token-hex")
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.token_path(profile.device_id))
                .expect("token metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        store.delete_token(&profile).expect("delete token");
        store.delete_token(&profile).expect("delete missing token");
        assert_eq!(store.token(&profile).expect("read deleted"), None);
        let _ = std::fs::remove_dir_all(root);
    }
}
