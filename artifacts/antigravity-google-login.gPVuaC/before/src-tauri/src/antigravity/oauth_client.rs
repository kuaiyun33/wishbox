//! 独立管理用户提供的 Google 桌面 OAuth 客户端；密钥只在后端和系统钥匙串之间流动。

use serde::{Deserialize, Serialize};

const SERVICE: &str = "app.wishbox.desktop.antigravity";
const ENTRY: &str = "google-desktop-oauth";

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct GoogleOAuthClient {
    pub(super) id: String,
    pub(super) secret: String,
}

impl GoogleOAuthClient {
    /// 优先使用显式部署配置，否则读取本应用的钥匙串项。
    pub(super) fn load() -> Result<Self, String> {
        if let Ok(id) = std::env::var("WISHBOX_GOOGLE_OAUTH_CLIENT_ID") {
            let secret = std::env::var("WISHBOX_GOOGLE_OAUTH_CLIENT_SECRET")
                .map_err(|_| "Google 桌面 OAuth 配置不完整".to_string())?;
            return Self::validate(&id, &secret);
        }
        match entry()?.get_password() {
            Ok(value) => serde_json::from_str::<Self>(&value)
                .map_err(|_| "无法读取保存的 Google OAuth 客户端，请重新设置".to_string()),
            Err(keyring::Error::NoEntry) => {
                Err("请先在 Antigravity 账号设置中配置自己的 Google 桌面 OAuth 客户端".into())
            }
            Err(_) => Err("无法读取系统钥匙串中的 Google OAuth 客户端".into()),
        }
    }

    pub(super) fn configured() -> Result<bool, String> {
        if let Ok(id) = std::env::var("WISHBOX_GOOGLE_OAUTH_CLIENT_ID") {
            return Ok(Self::validate(
                &id,
                &std::env::var("WISHBOX_GOOGLE_OAUTH_CLIENT_SECRET").unwrap_or_default(),
            )
            .is_ok());
        }
        match entry()?.get_password() {
            Ok(value) => Ok(serde_json::from_str::<Self>(&value).is_ok()),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(_) => Err("无法读取系统钥匙串中的 Google OAuth 客户端".into()),
        }
    }

    /// 每次保存都校验完整的客户端配置，读回值仅用于核对，不返回到前端。
    pub(super) fn save(id: &str, secret: &str) -> Result<(), String> {
        let data = Self::validate(id, secret)?;
        let keychain = entry()?;
        let value = serde_json::to_string(&data).map_err(|_| "无法保存 Google OAuth 客户端")?;
        keychain
            .set_password(&value)
            .map_err(|_| "无法写入系统钥匙串")?;
        if keychain.get_password().ok().as_deref() != Some(value.as_str()) {
            return Err("系统钥匙串未能读回保存的 Google OAuth 客户端".into());
        }
        Ok(())
    }

    pub(super) fn clear() -> Result<(), String> {
        match entry()?.delete_password() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err("无法移除系统钥匙串中的 Google OAuth 客户端".into()),
        }
    }

    fn validate(id: &str, secret: &str) -> Result<Self, String> {
        let id = id.trim();
        let secret = secret.trim();
        let prefix = id
            .strip_suffix(".apps.googleusercontent.com")
            .unwrap_or_default();
        if prefix.is_empty()
            || id.len() > 256
            || !prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || secret.is_empty()
            || secret.len() > 256
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("请输入有效的 Google 桌面客户端 ID 和密钥".into());
        }
        Ok(Self {
            id: id.into(),
            secret: secret.into(),
        })
    }
}

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, ENTRY).map_err(|_| "无法打开系统钥匙串".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_a_google_desktop_client_shape() {
        assert!(
            GoogleOAuthClient::validate("000-demo.apps.googleusercontent.com", "test_fixture-1")
                .is_ok()
        );
        assert!(GoogleOAuthClient::validate("demo.example.com", "test_fixture").is_err());
        assert!(
            GoogleOAuthClient::validate("000-demo.apps.googleusercontent.com", "x\ny").is_err()
        );
    }
}
