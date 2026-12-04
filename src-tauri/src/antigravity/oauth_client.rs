//! 管理随心百宝发布方配置或本机自建的 Google 桌面 OAuth 客户端。

use serde::{Deserialize, Serialize};

const SERVICE: &str = "app.wishbox.desktop.antigravity";
const ENTRY: &str = "google-desktop-oauth";

/// 登录配置来源，前端只接收状态，不接收客户端凭据
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoogleOAuthStatus {
    Managed,
    Custom,
    Unconfigured,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct GoogleOAuthClient {
    pub(super) id: String,
    pub(super) secret: String,
}

impl GoogleOAuthClient {
    /// 优先使用部署配置，再用发行包预配置，最后读取本应用的钥匙串
    pub(super) fn load() -> Result<Self, String> {
        Self::find()?
            .map(|(client, _)| client)
            .ok_or_else(|| "随心百宝的 Google 登录尚未由发布方启用".to_string())
    }

    pub(super) fn status() -> Result<GoogleOAuthStatus, String> {
        Ok(Self::find()?
            .map(|(_, source)| source)
            .unwrap_or(GoogleOAuthStatus::Unconfigured))
    }

    fn find() -> Result<Option<(Self, GoogleOAuthStatus)>, String> {
        let id = std::env::var("WISHBOX_GOOGLE_OAUTH_CLIENT_ID").ok();
        let secret = std::env::var("WISHBOX_GOOGLE_OAUTH_CLIENT_SECRET").ok();
        if let Some(client) = Self::deployed_pair(id.as_deref(), secret.as_deref())? {
            return Ok(Some((client, GoogleOAuthStatus::Managed)));
        }
        if let Some(client) = Self::deployed_pair(
            option_env!("WISHBOX_DIST_GOOGLE_OAUTH_CLIENT_ID"),
            option_env!("WISHBOX_DIST_GOOGLE_OAUTH_CLIENT_SECRET"),
        )? {
            return Ok(Some((client, GoogleOAuthStatus::Managed)));
        }
        match entry()?.get_password() {
            Ok(value) => {
                let saved = serde_json::from_str::<Self>(&value)
                    .map_err(|_| "无法读取保存的 Google OAuth 客户端".to_string())?;
                let client = Self::validate(&saved.id, &saved.secret)?;
                Ok(Some((client, GoogleOAuthStatus::Custom)))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err("无法读取系统钥匙串中的 Google OAuth 客户端".into()),
        }
    }

    fn deployed_pair(id: Option<&str>, secret: Option<&str>) -> Result<Option<Self>, String> {
        match (id, secret) {
            (None, None) => Ok(None),
            (Some(id), Some(secret)) => Self::validate(id, secret).map(Some),
            _ => Err("随心百宝的 Google 登录部署配置不完整".into()),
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
    fn deployment_is_optional_but_needs_a_complete_pair() {
        assert!(
            GoogleOAuthClient::deployed_pair(None, None)
                .unwrap()
                .is_none()
        );
        assert!(GoogleOAuthClient::deployed_pair(None, Some("test_fixture-1")).is_err());
        assert!(
            GoogleOAuthClient::deployed_pair(Some("000-demo.apps.googleusercontent.com"), None)
                .is_err()
        );
        assert!(
            GoogleOAuthClient::deployed_pair(
                Some("000-demo.apps.googleusercontent.com"),
                Some("test_fixture-1"),
            )
            .unwrap()
            .is_some()
        );
    }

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
