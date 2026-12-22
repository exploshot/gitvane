use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::text_safety::is_bidi_control;
use team_docs::{DeviceId, SpaceId};
use uuid::Uuid;

use crate::gitvane_account::{RelayClient, Reply};
use crate::oauth::secret::OAuthSecret;

pub const MAX_SPACE_REPLY_BYTES: usize = 256 * 1024;
pub const MAX_SPACE_DEVICE_PAGES: usize = 64;
pub const MAX_MEMBER_TEXT_BYTES: usize = 256;
const SPACES_PATH: &str = "v1/spaces";
const INVITE_ACCEPT_PATH: &str = "v1/invites/accept";
const INVITED_ROLE: &str = "writer";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RelayRole {
    Owner,
    Writer,
    Reader,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelaySpace {
    pub id: SpaceId,
    pub role: RelayRole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayMember {
    pub account: Uuid,
    pub provider: String,
    pub subject: String,
    pub role: RelayRole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelaySpaceDevice {
    pub endpoint_key: Option<DeviceId>,
    pub account: Uuid,
    pub active: bool,
}

#[derive(Deserialize)]
struct WireCreated {
    id: String,
}

#[derive(Deserialize)]
struct WireSpace {
    id: String,
    role: RelayRole,
}

#[derive(Deserialize)]
struct WireMember {
    account_id: String,
    provider: String,
    subject: String,
    role: RelayRole,
}

#[derive(Deserialize)]
struct WireDevice {
    endpoint_key: Option<String>,
    account_id: String,
    active: bool,
}

#[derive(Deserialize)]
struct WireDevices {
    devices: Vec<WireDevice>,
    next: Option<String>,
}

#[derive(Deserialize)]
struct WireInvite {
    token: String,
}

#[derive(Serialize)]
struct InviteRequest {
    role: &'static str,
}

#[derive(Serialize)]
struct AcceptRequest<'a> {
    token: &'a str,
}

pub(crate) fn canonical_id(text: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(text).map_err(|_| malformed())?;
    if text != id.hyphenated().to_string() {
        return Err(malformed());
    }
    Ok(id)
}

pub(crate) fn space_uuid(space: SpaceId) -> String {
    Uuid::from_bytes(*space.as_bytes()).hyphenated().to_string()
}

fn space_id(text: &str) -> Result<SpaceId> {
    canonical_id(text).map(|id| SpaceId::from_bytes(id.into_bytes()))
}

fn malformed() -> Error {
    Error::RelaySpace { reason: RelaySpaceError::Malformed }
}

fn member_text(text: String) -> Result<String> {
    let acceptable = !text.is_empty()
        && text.len() <= MAX_MEMBER_TEXT_BYTES
        && !text.chars().any(|character| character.is_control() || is_bidi_control(character));
    if !acceptable {
        return Err(malformed());
    }
    Ok(text)
}

fn require_status(reply: Reply, status: StatusCode) -> Result<Reply> {
    if reply.status != status {
        let reason = RelaySpaceError::from_relay_code(&reply.code())?;
        return Err(Error::RelaySpace { reason });
    }
    Ok(reply)
}

fn decoded<T: DeserializeOwned>(reply: Reply) -> Result<T> {
    serde_json::from_slice(&reply.body).map_err(|_| malformed())
}

impl RelayClient {
    async fn space_call(
        &self,
        method: Method,
        path: &str,
        token: &OAuthSecret,
        body: Option<Vec<u8>>,
        status: StatusCode,
    ) -> Result<Reply> {
        let reply = self.send(method, path, Some(token), body, MAX_SPACE_REPLY_BYTES).await?;
        require_status(reply, status)
    }

    pub async fn create_space(&self, token: &OAuthSecret) -> Result<SpaceId> {
        let reply =
            self.space_call(Method::POST, SPACES_PATH, token, None, StatusCode::CREATED).await?;
        space_id(&decoded::<WireCreated>(reply)?.id)
    }

    pub async fn list_spaces(&self, token: &OAuthSecret) -> Result<Vec<RelaySpace>> {
        let reply = self.space_call(Method::GET, SPACES_PATH, token, None, StatusCode::OK).await?;
        decoded::<Vec<WireSpace>>(reply)?
            .into_iter()
            .map(|space| Ok(RelaySpace { id: space_id(&space.id)?, role: space.role }))
            .collect()
    }

    pub async fn delete_space(&self, token: &OAuthSecret, space: SpaceId) -> Result<()> {
        let path = format!("{SPACES_PATH}/{}", space_uuid(space));
        self.space_call(Method::DELETE, &path, token, None, StatusCode::NO_CONTENT).await?;
        Ok(())
    }

    pub async fn list_members(
        &self,
        token: &OAuthSecret,
        space: SpaceId,
    ) -> Result<Vec<RelayMember>> {
        let path = format!("{SPACES_PATH}/{}/members", space_uuid(space));
        let reply = self.space_call(Method::GET, &path, token, None, StatusCode::OK).await?;
        decoded::<Vec<WireMember>>(reply)?
            .into_iter()
            .map(|member| {
                Ok(RelayMember {
                    account: canonical_id(&member.account_id)?,
                    provider: member_text(member.provider)?,
                    subject: member_text(member.subject)?,
                    role: member.role,
                })
            })
            .collect()
    }

    pub async fn remove_member(
        &self,
        token: &OAuthSecret,
        space: SpaceId,
        account: Uuid,
    ) -> Result<()> {
        let path = format!("{SPACES_PATH}/{}/members/{account}", space_uuid(space));
        self.space_call(Method::DELETE, &path, token, None, StatusCode::NO_CONTENT).await?;
        Ok(())
    }

    pub async fn list_space_devices(
        &self,
        token: &OAuthSecret,
        space: SpaceId,
    ) -> Result<Vec<RelaySpaceDevice>> {
        let base = format!("{SPACES_PATH}/{}/devices", space_uuid(space));
        let mut devices = Vec::new();
        let mut after: Option<Uuid> = None;
        for _ in 0..MAX_SPACE_DEVICE_PAGES {
            let path = match after {
                Some(cursor) => format!("{base}?after={cursor}"),
                None => base.clone(),
            };
            let reply = self.space_call(Method::GET, &path, token, None, StatusCode::OK).await?;
            let page: WireDevices = decoded(reply)?;
            for device in page.devices {
                let endpoint_key = device
                    .endpoint_key
                    .map(|key| DeviceId::from_hex(&key).map_err(|_| malformed()))
                    .transpose()?;
                devices.push(RelaySpaceDevice {
                    endpoint_key,
                    account: canonical_id(&device.account_id)?,
                    active: device.active,
                });
            }
            let Some(next) = page.next else { return Ok(devices) };
            let next = canonical_id(&next)?;
            if after.is_some_and(|previous| next <= previous) {
                return Err(malformed());
            }
            after = Some(next);
        }
        Err(Error::RelaySpace { reason: RelaySpaceError::TooLarge })
    }

    pub async fn create_invite(&self, token: &OAuthSecret, space: SpaceId) -> Result<OAuthSecret> {
        let path = format!("{SPACES_PATH}/{}/invites", space_uuid(space));
        let body =
            serde_json::to_vec(&InviteRequest { role: INVITED_ROLE }).map_err(|_| malformed())?;
        let reply =
            self.space_call(Method::POST, &path, token, Some(body), StatusCode::CREATED).await?;
        OAuthSecret::new(&decoded::<WireInvite>(reply)?.token).map_err(|_| malformed())
    }

    pub async fn accept_invite(
        &self,
        token: &OAuthSecret,
        invite: &OAuthSecret,
    ) -> Result<SpaceId> {
        let body = serde_json::to_vec(&AcceptRequest { token: invite.expose() })
            .map_err(|_| malformed())?;
        let reply = self
            .space_call(Method::POST, INVITE_ACCEPT_PATH, token, Some(body), StatusCode::OK)
            .await?;
        space_id(&decoded::<WireCreated>(reply)?.id)
    }
}
