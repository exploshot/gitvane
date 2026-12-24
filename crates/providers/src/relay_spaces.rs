use std::collections::BTreeMap;

use reqwest::{Method, StatusCode};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RelayRole {
    Owner,
    Writer,
    Reader,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelaySpace {
    #[serde(deserialize_with = "space_field")]
    pub id: SpaceId,
    pub role: RelayRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RelayMember {
    #[serde(rename = "account_id", deserialize_with = "account_field")]
    pub account: Uuid,
    #[serde(deserialize_with = "member_text_field")]
    pub provider: String,
    #[serde(deserialize_with = "member_text_field")]
    pub subject: String,
    pub role: RelayRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RelaySpaceDevice {
    #[serde(deserialize_with = "device_key_field")]
    pub endpoint_key: Option<DeviceId>,
    #[serde(rename = "account_id", deserialize_with = "account_field")]
    pub account: Uuid,
    pub active: bool,
}

#[derive(Deserialize)]
struct Created {
    #[serde(deserialize_with = "space_field")]
    id: SpaceId,
}

#[derive(Deserialize)]
struct DevicePage {
    devices: Vec<RelaySpaceDevice>,
    next: Option<String>,
}

#[derive(Deserialize)]
struct Invite {
    token: String,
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

fn account_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Uuid, D::Error> {
    canonical_id(&String::deserialize(deserializer)?).map_err(D::Error::custom)
}

pub(crate) fn space_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<SpaceId, D::Error> {
    account_field(deserializer).map(|id| SpaceId::from_bytes(id.into_bytes()))
}

fn device_key_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<DeviceId>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .map(|key| DeviceId::from_hex(&key))
        .transpose()
        .map_err(D::Error::custom)
}

fn member_text_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    let text = String::deserialize(deserializer)?;
    let acceptable = !text.is_empty()
        && text.len() <= MAX_MEMBER_TEXT_BYTES
        && !text.chars().any(|character| character.is_control() || is_bidi_control(character));
    if !acceptable {
        return Err(D::Error::custom(malformed()));
    }
    Ok(text)
}

pub(crate) fn malformed() -> Error {
    Error::RelaySpace { reason: RelaySpaceError::Malformed }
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
        Ok(decoded::<Created>(reply)?.id)
    }

    pub async fn list_spaces(&self, token: &OAuthSecret) -> Result<Vec<RelaySpace>> {
        decoded(self.space_call(Method::GET, SPACES_PATH, token, None, StatusCode::OK).await?)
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
        decoded(self.space_call(Method::GET, &path, token, None, StatusCode::OK).await?)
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
        let mut path = base.clone();
        let mut after: Option<Uuid> = None;
        for _ in 0..MAX_SPACE_DEVICE_PAGES {
            let reply = self.space_call(Method::GET, &path, token, None, StatusCode::OK).await?;
            let page: DevicePage = decoded(reply)?;
            devices.extend(page.devices);
            let Some(next) = page.next else { return Ok(devices) };
            let next = canonical_id(&next)?;
            if after.is_some_and(|previous| next <= previous) {
                return Err(malformed());
            }
            path = format!("{base}?after={next}");
            after = Some(next);
        }
        Err(Error::RelaySpace { reason: RelaySpaceError::TooLarge })
    }

    pub async fn create_invite(&self, token: &OAuthSecret, space: SpaceId) -> Result<OAuthSecret> {
        let path = format!("{SPACES_PATH}/{}/invites", space_uuid(space));
        let body = invite_body("role", INVITED_ROLE)?;
        let reply =
            self.space_call(Method::POST, &path, token, Some(body), StatusCode::CREATED).await?;
        OAuthSecret::new(&decoded::<Invite>(reply)?.token).map_err(|_| malformed())
    }

    pub async fn accept_invite(
        &self,
        token: &OAuthSecret,
        invite: &OAuthSecret,
    ) -> Result<SpaceId> {
        let body = invite_body("token", invite.expose())?;
        let reply = self
            .space_call(Method::POST, INVITE_ACCEPT_PATH, token, Some(body), StatusCode::OK)
            .await?;
        Ok(decoded::<Created>(reply)?.id)
    }
}

fn invite_body(field: &str, value: &str) -> Result<Vec<u8>> {
    serde_json::to_vec(&BTreeMap::from([(field, value)])).map_err(|_| malformed())
}
