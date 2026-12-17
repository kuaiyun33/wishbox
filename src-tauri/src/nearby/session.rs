//! 近传客户端会话、证书配对和群组历史

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use rand::{RngCore, rngs::OsRng};
use serde::Serialize;
use serde_json::json;
use tauri::AppHandle;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{
    discovery,
    preview_store::PreviewStore,
    store::{MISSING_TOKEN_ERROR, Store, display},
    wire::{Api, Events, Invitation, PAGE, Page, PairResult, Profile, Sync},
};

#[derive(Clone)]
pub struct Session {
    pub profile: Profile,
    pub api: Api,
}

struct Pending {
    invitation: Invitation,
    name: String,
    token: String,
    device_id: Uuid,
}

#[derive(Clone, Default)]
pub struct Nearby {
    connection: Arc<Mutex<Option<Session>>>,
    pending: Arc<Mutex<Option<Pending>>>,
    /// 公开网页预览在同一本机应用内跨会话复用。
    pub(super) previews: PreviewStore,
    pub running: Arc<std::sync::Mutex<HashMap<Uuid, Arc<AtomicBool>>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub profile: Option<Profile>,
    pub snapshot: Option<Sync>,
    pub pending: bool,
}

impl Nearby {
    pub async fn session(&self, app: &AppHandle) -> Result<Session, String> {
        let mut connection = self.connection.lock().await;
        if let Some(session) = connection.as_ref() {
            return Ok(session.clone());
        }
        let store = Store::open(app)?;
        let profile = store.profile()?.ok_or("请先加入电脑上的共享群组")?;
        let token = store.token(&profile)?.ok_or(MISSING_TOKEN_ERROR)?;
        let api = Api::new(&profile.host, profile.port, &profile.pin, token)?;
        let session = Session { profile, api };
        *connection = Some(session.clone());
        Ok(session)
    }

    pub async fn join(
        &self,
        app: &AppHandle,
        code: Option<String>,
        name: Option<String>,
    ) -> Result<ConnectionView, String> {
        let mut pending = self.pending.lock().await;
        if let Some(code) = code {
            let invitation = Invitation::parse(&code)?;
            let name: String = name.unwrap_or_default().trim().chars().take(64).collect();
            let mut secret = [0u8; 32];
            OsRng.fill_bytes(&mut secret);
            *pending = Some(Pending {
                invitation,
                name: if name.is_empty() {
                    "Wishbox Mac".into()
                } else {
                    name
                },
                device_id: Uuid::new_v4(),
                token: secret.iter().map(|byte| format!("{byte:02x}")).collect(),
            });
        }
        let candidate = pending.as_ref().ok_or("请输入新的入群邀请串")?;
        let invitation = &candidate.invitation;
        let api = Api::new(
            &invitation.host,
            invitation.port,
            &invitation.pin,
            candidate.token.clone(),
        )?;
        let pair: PairResult = api
            .post(
                "/v1/pair",
                json!({
                    "code": invitation.code, "deviceId": candidate.device_id,
                    "deviceName": candidate.name, "token": candidate.token,
                }),
            )
            .await
            .map_err(display)?;
        if pair.status == "pending" {
            return Ok(ConnectionView {
                profile: None,
                snapshot: None,
                pending: true,
            });
        }
        if pair.status != "approved" || pair.version != Some(1) {
            return Err("电脑返回了不支持的配对结果".into());
        }
        let snapshot = full_sync(&api).await?;
        if pair.device_id != Some(snapshot.server.id) || snapshot.self_id != candidate.device_id {
            return Err("电脑配对信息与群组身份不一致".into());
        }
        let profile = Profile {
            server_id: snapshot.server.id,
            server_name: pair.name.unwrap_or_else(|| snapshot.server.name.clone()),
            device_id: snapshot.self_id,
            host: invitation.host.clone(),
            port: invitation.port,
            pin: invitation.pin.clone(),
        };
        let store = Store::open(app)?;
        let previous = store.profile()?;
        store.set_token(&profile, &candidate.token)?;
        if let Err(error) = store.set_profile(&profile) {
            let _ = store.delete_token(&profile);
            return Err(error);
        }
        self.stop_transfers()?;
        *self.connection.lock().await = Some(Session {
            profile: profile.clone(),
            api,
        });
        *pending = None;
        if let Some(previous) = previous
            && previous.device_id != profile.device_id
        {
            let _ = store.delete_token(&previous);
        }
        Ok(ConnectionView {
            profile: Some(profile),
            snapshot: Some(snapshot),
            pending: false,
        })
    }

    pub async fn cancel_join(&self) {
        *self.pending.lock().await = None;
    }

    /// 只在证书和群组身份与原配对一致时更新已保存的地址。
    pub async fn rediscover(&self, app: &AppHandle) -> Result<Option<ConnectionView>, String> {
        let original = self.session(app).await?.profile;
        let computers = discovery::discover().await.map_err(display)?;
        let candidates = computers.into_iter().filter(|computer| {
            computer.id == original.server_id
                && (computer.host != original.host || computer.port != original.port)
        });
        let token = Store::open(app)?
            .token(&original)?
            .ok_or(MISSING_TOKEN_ERROR)?;
        let verified = tokio::time::timeout(Duration::from_secs(6), async {
            for computer in candidates {
                let Ok(api) = Api::new(&computer.host, computer.port, &original.pin, token.clone())
                else {
                    continue;
                };
                if let Ok(snapshot) = full_sync(&api).await
                    && snapshot.server.id == original.server_id
                    && snapshot.self_id == original.device_id
                {
                    return Some((computer, api, snapshot));
                }
            }
            None
        })
        .await
        .ok()
        .flatten();
        let Some((computer, api, snapshot)) = verified else {
            return Ok(None);
        };
        let _pairing = self.pending.lock().await;
        let mut connection = self.connection.lock().await;
        if !connection.as_ref().is_some_and(|session| {
            session.profile.device_id == original.device_id
                && session.profile.host == original.host
                && session.profile.port == original.port
        }) {
            return Ok(None);
        }
        let profile = Profile {
            host: computer.host,
            port: computer.port,
            server_name: snapshot.server.name.clone(),
            ..original
        };
        Store::open(app)?.set_profile(&profile)?;
        *connection = Some(Session {
            profile: profile.clone(),
            api,
        });
        Ok(Some(ConnectionView {
            profile: Some(profile),
            snapshot: Some(snapshot),
            pending: false,
        }))
    }

    pub async fn disconnect(&self, app: &AppHandle) -> Result<(), String> {
        let mut pending = self.pending.lock().await;
        *pending = None;
        let mut connection = self.connection.lock().await;
        self.stop_transfers()?;
        let store = Store::open(app)?;
        if let Some(profile) = store.profile()? {
            store.delete_token(&profile)?;
            store.forget()?;
        }
        *connection = None;
        Ok(())
    }

    fn stop_transfers(&self) -> Result<(), String> {
        for cancel in self.running.lock().map_err(display)?.values() {
            cancel.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}

pub async fn full_sync(api: &Api) -> Result<Sync, String> {
    api.get(&format!("/v1/group/sync?limit={PAGE}"))
        .await
        .map_err(display)
}

pub async fn events(api: &Api, after: u64, presence: u64, wait_ms: u32) -> Result<Events, String> {
    let wait_ms = wait_ms.min(18_000);
    api.get(&format!(
        "/v1/group/events?after={after}&pv={presence}&waitMs={wait_ms}"
    ))
    .await
    .map_err(display)
}

pub async fn page(api: &Api, before: Option<u64>) -> Result<Page, String> {
    let mut route = format!("/v1/group/messages?limit={PAGE}");
    if let Some(sequence) = before {
        route.push_str(&format!("&beforeSequence={sequence}"));
    }
    api.get(&route).await.map_err(display)
}
