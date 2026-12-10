//! Transfer 共享群组的 HTTPS 客户端

use std::{fmt, net::IpAddr, sync::Arc, time::Duration};

use reqwest::{Client, Response, redirect::Policy};
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use url::{Host, Url};
use uuid::Uuid;

pub const CHUNK: usize = 4 * 1024 * 1024;
pub const PAGE: u32 = 60;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub server_id: Uuid,
    pub server_name: String,
    pub device_id: Uuid,
    pub host: String,
    pub port: u16,
    pub pin: String,
}

/// 邀请串仅留在内存，配对完成后只保存地址、证书指纹及设备标识。
pub struct Invitation {
    pub host: String,
    pub port: u16,
    pub pin: String,
    pub code: String,
}

impl Invitation {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let parts: Vec<_> = raw.trim().split('|').collect();
        let ["JC1", host, port, pin, code] = parts.as_slice() else {
            return Err("请粘贴电脑端生成的 JC1 邀请串".into());
        };
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or("邀请串端口无效")?;
        if !valid_hash(pin) || !valid_hash(code) {
            return Err("邀请串的证书指纹或邀请码无效".into());
        }
        let host = endpoint(host, port)?
            .host_str()
            .ok_or("邀请串地址无效")?
            .trim_matches(['[', ']'])
            .to_owned();
        Ok(Self {
            host,
            port,
            pin: (*pin).into(),
            code: (*code).into(),
        })
    }
}

pub fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn endpoint(host: &str, port: u16) -> Result<Url, String> {
    let host = match host.parse::<IpAddr>() {
        Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
        _ if host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
            && Host::parse(host).is_ok() =>
        {
            host.to_owned()
        }
        _ => return Err("邀请串地址无效".into()),
    };
    Url::parse(&format!("https://{host}:{port}")).map_err(|_| "邀请串地址无效".into())
}

/// 邀请指纹是 DER 证书的 SHA-256，握手签名仍由 rustls 验证。
#[derive(Debug)]
struct InvitationPin {
    pin: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for InvitationPin {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if format!("{:x}", Sha256::digest(certificate.as_ref())) != self.pin {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[derive(Clone)]
pub struct Api {
    client: Client,
    endpoint: Url,
    token: String,
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    message: String,
}

impl ApiError {
    fn network(error: reqwest::Error) -> Self {
        let message = if error.is_timeout() {
            "连接电脑超时"
        } else if error.is_connect() {
            "连接电脑失败，请检查局域网和邀请串的证书指纹"
        } else {
            "近传连接中断，请稍后重试"
        };
        Self {
            message: message.into(),
        }
    }

    fn invalid() -> Self {
        Self {
            message: "电脑返回了无效的近传数据".into(),
        }
    }
}

impl Api {
    pub fn new(host: &str, port: u16, pin: &str, token: String) -> Result<Self, String> {
        let provider = rustls::crypto::ring::default_provider();
        let verifier = InvitationPin {
            pin: pin.into(),
            algorithms: provider.signature_verification_algorithms,
        };
        let tls = ClientConfig::builder_with_provider(provider.into())
            .with_safe_default_protocol_versions()
            .map_err(|error| error.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        let client = Client::builder()
            .use_preconfigured_tls(tls)
            .https_only(true)
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(35))
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            client,
            endpoint: endpoint(host, port)?,
            token,
        })
    }

    fn request(&self, method: reqwest::Method, route: &str) -> reqwest::RequestBuilder {
        let mut url = self.endpoint.clone();
        let (path, query) = route
            .split_once('?')
            .map_or((route, None), |(p, q)| (p, Some(q)));
        url.set_path(path);
        url.set_query(query);
        let request = self.client.request(method, url);
        if path == "/v1/pair" {
            request
        } else {
            request.bearer_auth(&self.token)
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, route: &str) -> Result<T, ApiError> {
        parse_json(self.request(reqwest::Method::GET, route).send().await).await
    }

    pub async fn post<T: DeserializeOwned>(
        &self,
        route: &str,
        body: impl Serialize,
    ) -> Result<T, ApiError> {
        parse_json(
            self.request(reqwest::Method::POST, route)
                .json(&body)
                .send()
                .await,
        )
        .await
    }

    pub async fn upload(&self, id: Uuid, offset: u64, bytes: Vec<u8>) -> Result<Message, ApiError> {
        let route = format!("/v1/group/files/{id}/data?offset={offset}");
        parse_json(
            self.request(reqwest::Method::PUT, &route)
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .header(reqwest::header::CONTENT_LENGTH, bytes.len())
                .body(bytes)
                .send()
                .await,
        )
        .await
    }

    pub async fn download(&self, id: Uuid, offset: u64, len: usize) -> Result<Vec<u8>, ApiError> {
        let route = format!("/v1/group/files/{id}/data?offset={offset}&length={len}");
        let response = success(self.request(reqwest::Method::GET, &route).send().await).await?;
        let bytes = response_bytes(response, len).await?;
        if bytes.len() != len {
            return Err(ApiError::invalid());
        }
        Ok(bytes)
    }
}

async fn success(result: reqwest::Result<Response>) -> Result<Response, ApiError> {
    let response = result.map_err(ApiError::network)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let message = response_bytes(response, 4096)
        .await
        .ok()
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
        .and_then(|value| value["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("电脑返回 HTTP {status}"));
    Err(ApiError { message })
}

async fn parse_json<T: DeserializeOwned>(result: reqwest::Result<Response>) -> Result<T, ApiError> {
    let data = response_bytes(success(result).await?, 8 * 1024 * 1024).await?;
    serde_json::from_slice(&data).map_err(|_| ApiError::invalid())
}

async fn response_bytes(mut response: Response, limit: usize) -> Result<Vec<u8>, ApiError> {
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(ApiError::invalid());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(ApiError::network)? {
        if chunk.len() > limit - bytes.len() {
            return Err(ApiError::invalid());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    File,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Delivered,
    Offered,
    Accepted,
    Paused,
    Complete,
    Cancelled,
    Rejected,
    Failed,
}

impl fmt::Display for Status {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Delivered => "delivered",
            Self::Offered => "offered",
            Self::Accepted => "accepted",
            Self::Paused => "paused",
            Self::Complete => "complete",
            Self::Cancelled => "cancelled",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: Uuid,
    pub sequence: u64,
    pub sender_id: Uuid,
    pub sender_name: String,
    pub kind: Kind,
    pub text: Option<String>,
    pub name: Option<String>,
    pub size: u64,
    pub sha256: Option<String>,
    pub created_at: String,
    pub status: Status,
    pub offset: u64,
    pub reply_to_id: Option<Uuid>,
    pub reply_sender: Option<String>,
    pub reply_preview: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub id: Uuid,
    pub kind: Kind,
    pub text: Option<String>,
    pub name: Option<String>,
    pub size: u64,
    pub sha256: Option<String>,
    pub created_at: String,
    pub reply_to_id: Option<Uuid>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: Uuid,
    pub name: String,
    pub is_host: bool,
    pub is_online: bool,
    pub is_self: bool,
    pub last_seen: Option<String>,
    pub platform: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairResult {
    pub status: String,
    pub device_id: Option<Uuid>,
    pub name: Option<String>,
    pub version: Option<u32>,
}

#[derive(Deserialize, Serialize)]
pub struct Server {
    pub id: Uuid,
    pub name: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sync {
    pub cursor: u64,
    pub presence_version: u64,
    pub members: Vec<Member>,
    pub server: Server,
    pub self_id: Uuid,
    pub messages: Vec<Message>,
    pub has_more: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub messages: Vec<Message>,
    pub has_more: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Event {
    Upsert {
        payload: Message,
    },
    Delete {
        #[serde(rename = "messageId")]
        message_id: Uuid,
    },
    Clear {
        payload: Clear,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clear {
    pub through_seq: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Events {
    pub cursor: u64,
    pub presence_version: u64,
    pub members: Vec<Member>,
    pub events: Vec<Event>,
}
