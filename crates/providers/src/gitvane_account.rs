use std::sync::Arc;
use std::time::Duration;

use team_docs::{DeviceId, DeviceKey, encode_hex};
use uuid::Uuid;

use reqwest::{
    Method, Request, StatusCode, Url,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue},
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::credential_store;
use crate::credential_store::{Keychain, SystemKeychain};
use crate::oauth::device::{
    ACCESS_DENIED, AUTHORIZATION_PENDING, EXPIRED_TOKEN, SLOW_DOWN, checked_lifetime,
    valid_user_code,
};
use crate::oauth::form::{JSON_CONTENT_TYPE, MAX_OAUTH_RESPONSE_BYTES, insert_json_client_headers};
use crate::oauth::grant::sanitized;
use crate::oauth::secret::OAuthSecret;
use crate::relay_session::{MessagePace, MessagePacer, RelaySession, SPACE_MESSAGE_PACE};
use crate::transport::{HttpTransport, ReqwestTransport, TransportConfig};

pub const ACCOUNT_RELAY_URL_ENV: &str = "GITVANE_ACCOUNT_RELAY_URL";
const KEYCHAIN_SERVICE: &str = "com.gitvane.account.device-token.v1";
const CREDENTIAL_SEPARATOR: char = '\n';
const CREDENTIAL_SEPARATOR_BYTE: u8 = b'\n';
const ERASED_BYTE: u8 = 0;
const PING_PATH: &str = "ping";
const PING_TIMEOUT: Duration = Duration::from_secs(3);
const DEVICES_PATH: &str = "v1/devices";
const ENROLL_PATH: &str = "v1/devices/enroll";
const TOKEN_PATH: &str = "v1/devices/enroll/token";
const ENDPOINT_KEY_PATH: &str = "v1/devices/endpoint-key";
const PHONES_PATH: &str = "v1/devices/phones";
const ENROLL_DOMAIN: &[u8] = b"gitvane.relay.endpoint.enroll.v1";
const BIND_DOMAIN: &[u8] = b"gitvane.relay.endpoint.bind.v1";
const PHONES_DOMAIN: &[u8] = b"gitvane.relay.endpoint.phones.v1";
const VERIFICATION_ORIGIN_CODE: &str = "verification_uri_origin";
const BEARER_PREFIX: &str = "Bearer ";
const INVALID_ORIGIN: &str = "GitVane account relay url is invalid";
const MALFORMED_REPLY: &str = "GitVane account relay response is malformed";
const OVERSIZED_REPLY: &str = "GitVane account relay response exceeds its size limit";
const MALFORMED_CREDENTIAL: &str = "stored GitVane device credential is malformed";
const INVALID_DEVICE_ID: &str = "GitVane device id is invalid";

#[derive(Debug, Clone)]
pub struct RelayOrigin {
    url: Url,
    account: String,
}

impl RelayOrigin {
    pub fn parse(raw: &str) -> Result<Self> {
        let invalid = || Error::Validation { reason: INVALID_ORIGIN.to_owned() };
        let url = Url::parse(raw).map_err(|_| invalid())?;
        let account = match (url.host_str(), url.port_or_known_default()) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            _ => return Err(invalid()),
        };
        let acceptable = matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/";
        if !acceptable {
            return Err(invalid());
        }
        Ok(Self { url, account })
    }

    pub fn keychain_account(&self) -> &str {
        &self.account
    }

    pub fn text(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    pub(crate) fn url(&self) -> &Url {
        &self.url
    }

    fn contains(&self, candidate: &Url) -> bool {
        candidate.scheme() == self.url.scheme()
            && candidate.host_str() == self.url.host_str()
            && candidate.port_or_known_default() == self.url.port_or_known_default()
            && candidate.username().is_empty()
            && candidate.password().is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayAnswer {
    Offered,
    NotOffered,
    Unreachable,
}

pub async fn ask_for_relay(origin: &RelayOrigin) -> Result<RelayAnswer> {
    let transport = ReqwestTransport::new(TransportConfig {
        timeout: PING_TIMEOUT,
        ..TransportConfig::default()
    })?;
    Ok(match RelayClient::new(Arc::new(transport), origin.clone()).offers_relay().await {
        Ok(true) => RelayAnswer::Offered,
        Ok(false) => RelayAnswer::NotOffered,
        Err(_) => RelayAnswer::Unreachable,
    })
}

#[derive(Debug)]
pub struct RelayEnrollment {
    pub device_code: OAuthSecret,
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_seconds: u32,
    pub interval_seconds: u32,
}

#[derive(Debug)]
pub enum RelayPoll {
    Pending,
    SlowDown,
    Denied,
    Expired,
    Approved { device_id: String, token: OAuthSecret },
}

#[derive(Debug, Deserialize)]
pub struct RelayDevice {
    pub id: String,
    pub revoked: bool,
}

#[derive(Serialize)]
struct EnrollRequest<'a> {
    device_name: &'a str,
    platform: &'a str,
}

#[derive(Serialize)]
struct PollRequest<'a> {
    device_code: &'a str,
    #[serde(flatten)]
    endpoint: EndpointProof,
}

#[derive(Serialize)]
struct PhonesRequest {
    phones: Vec<String>,
    signed_at: i64,
    #[serde(flatten)]
    endpoint: EndpointProof,
}

#[derive(Serialize)]
struct EndpointProof {
    endpoint_key: String,
    endpoint_proof: String,
}

impl EndpointProof {
    fn new(key: &DeviceKey, origin: &RelayOrigin, domain: &[u8], context: &[u8]) -> Self {
        let public = key.device_id();
        let origin = origin.text();
        let message = [
            domain,
            &(origin.len() as u64).to_be_bytes(),
            origin.as_bytes(),
            context,
            public.as_bytes(),
        ]
        .concat();
        Self { endpoint_key: public.to_hex(), endpoint_proof: encode_hex(&key.sign(&message)) }
    }
}

#[derive(Deserialize)]
struct EnrollResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    device_token: String,
    device_id: String,
}

pub(crate) struct Reply {
    pub(crate) status: StatusCode,
    pub(crate) body: Vec<u8>,
}

impl Reply {
    pub(crate) fn code(&self) -> String {
        sanitized(&String::from_utf8_lossy(&self.body))
    }

    fn rejected(&self) -> Error {
        match (self.status, self.code().as_str()) {
            (StatusCode::BAD_REQUEST, "invalid_endpoint_key") => Error::GitVaneInvalidEndpointKey,
            (StatusCode::BAD_REQUEST, "invalid_endpoint_proof") => {
                Error::GitVaneInvalidEndpointProof
            }
            (StatusCode::BAD_REQUEST, "device_clock_wrong") => Error::GitVaneClockWrong,
            (StatusCode::CONFLICT, "endpoint_key_in_use") => Error::GitVaneEndpointKeyInUse,
            _ => {
                Error::GitVaneRelayRejected { status_code: self.status.as_u16(), code: self.code() }
            }
        }
    }

    fn decode<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|_| malformed())
    }
}

fn malformed() -> Error {
    Error::Validation { reason: MALFORMED_REPLY.to_owned() }
}

fn checked_device_id(id: &str) -> Result<Uuid> {
    let invalid = || Error::Validation { reason: INVALID_DEVICE_ID.to_owned() };
    let uuid = Uuid::parse_str(id).map_err(|_| invalid())?;
    if id != uuid.hyphenated().to_string() {
        return Err(invalid());
    }
    Ok(uuid)
}

#[derive(Clone)]
pub struct RelayClient {
    transport: Arc<dyn HttpTransport>,
    origin: RelayOrigin,
    pacer: MessagePacer,
}

impl RelayClient {
    pub fn new(transport: Arc<dyn HttpTransport>, origin: RelayOrigin) -> Self {
        Self { transport, origin, pacer: MessagePacer::new(SPACE_MESSAGE_PACE) }
    }

    pub fn paced(mut self, pace: MessagePace) -> Self {
        self.pacer = MessagePacer::new(pace);
        self
    }

    pub fn origin(&self) -> &RelayOrigin {
        &self.origin
    }

    pub async fn session(
        &self,
        token: &OAuthSecret,
        limits: &git_engine::network_timeouts::NetworkTimeouts,
    ) -> Result<RelaySession> {
        RelaySession::connect(&self.origin, token, limits, self.pacer.clone()).await
    }

    pub(crate) async fn send(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&OAuthSecret>,
        body: Option<Vec<u8>>,
        max_reply_bytes: usize,
    ) -> Result<Reply> {
        let url = self.origin.url.join(path).map_err(|_| malformed())?;
        let mut request = Request::new(method, url);
        let headers = request.headers_mut();
        insert_json_client_headers(headers);
        if let Some(token) = bearer {
            let mut value = HeaderValue::from_str(&format!("{BEARER_PREFIX}{}", token.expose()))
                .map_err(|_| malformed())?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        if let Some(body) = body {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON_CONTENT_TYPE));
            *request.body_mut() = Some(body.into());
        }
        let response = self.transport.send(request).await.map_err(|fault| fault.error)?;
        if response.body.len() > max_reply_bytes {
            return Err(Error::Validation { reason: OVERSIZED_REPLY.to_owned() });
        }
        Ok(Reply { status: response.status, body: response.body })
    }

    pub async fn offers_relay(&self) -> Result<bool> {
        let reply = self.send(Method::GET, PING_PATH, None, None, MAX_OAUTH_RESPONSE_BYTES).await?;
        match reply.status {
            status if status.is_success() => Ok(true),
            status if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
                Err(reply.rejected())
            }
            _ => Ok(false),
        }
    }

    pub async fn enroll(&self, device_name: &str, platform: &str) -> Result<RelayEnrollment> {
        let body = serde_json::to_vec(&EnrollRequest { device_name, platform })
            .map_err(|_| malformed())?;
        let reply = self
            .send(Method::POST, ENROLL_PATH, None, Some(body), MAX_OAUTH_RESPONSE_BYTES)
            .await?;
        if reply.status != StatusCode::CREATED {
            return Err(reply.rejected());
        }
        let wire: EnrollResponse = reply.decode()?;
        let verification = Url::parse(&wire.verification_uri).map_err(|_| malformed())?;
        if !self.origin.contains(&verification) {
            return Err(Error::GitVaneRelayRejected {
                status_code: reply.status.as_u16(),
                code: VERIFICATION_ORIGIN_CODE.to_owned(),
            });
        }
        let (expires_in_seconds, interval_seconds) =
            checked_lifetime(wire.expires_in, wire.interval)
                .and_then(|(expires, interval)| {
                    Some((u32::try_from(expires).ok()?, u32::try_from(interval).ok()?))
                })
                .ok_or_else(malformed)?;
        if !valid_user_code(&wire.user_code) {
            return Err(malformed());
        }
        Ok(RelayEnrollment {
            device_code: OAuthSecret::new(&wire.device_code)?,
            user_code: wire.user_code,
            verification_url: verification.to_string(),
            expires_in_seconds,
            interval_seconds,
        })
    }

    pub async fn poll(&self, device_code: &OAuthSecret, key: &DeviceKey) -> Result<RelayPoll> {
        let body = serde_json::to_vec(&PollRequest {
            device_code: device_code.expose(),
            endpoint: EndpointProof::new(
                key,
                &self.origin,
                ENROLL_DOMAIN,
                device_code.expose().as_bytes(),
            ),
        })
        .map_err(|_| malformed())?;
        let reply =
            self.send(Method::POST, TOKEN_PATH, None, Some(body), MAX_OAUTH_RESPONSE_BYTES).await?;
        match reply.status {
            StatusCode::OK => {
                let wire: TokenResponse = reply.decode()?;
                checked_device_id(&wire.device_id)?;
                Ok(RelayPoll::Approved {
                    device_id: wire.device_id,
                    token: OAuthSecret::new(&wire.device_token)?,
                })
            }
            StatusCode::TOO_MANY_REQUESTS => Ok(RelayPoll::SlowDown),
            StatusCode::BAD_REQUEST => match reply.code().as_str() {
                AUTHORIZATION_PENDING => Ok(RelayPoll::Pending),
                SLOW_DOWN => Ok(RelayPoll::SlowDown),
                ACCESS_DENIED => Ok(RelayPoll::Denied),
                EXPIRED_TOKEN => Ok(RelayPoll::Expired),
                _ => Err(reply.rejected()),
            },
            _ => Err(reply.rejected()),
        }
    }

    pub async fn bind_endpoint_key(
        &self,
        token: &OAuthSecret,
        device_id: &str,
        key: &DeviceKey,
    ) -> Result<()> {
        let device = checked_device_id(device_id)?;
        let body = serde_json::to_vec(&EndpointProof::new(
            key,
            &self.origin,
            BIND_DOMAIN,
            device.as_bytes(),
        ))
        .map_err(|_| malformed())?;
        let reply = self
            .send(Method::PUT, ENDPOINT_KEY_PATH, Some(token), Some(body), MAX_OAUTH_RESPONSE_BYTES)
            .await?;
        match reply.status {
            StatusCode::NO_CONTENT => Ok(()),
            _ => Err(reply.rejected()),
        }
    }

    pub async fn replace_phones(
        &self,
        credential: &DeviceCredential,
        key: &DeviceKey,
        signed_at: i64,
        phones: &[DeviceId],
    ) -> Result<bool> {
        let device = checked_device_id(&credential.device_id)?;
        let mut context = device.as_bytes().to_vec();
        context.extend(signed_at.to_be_bytes());
        for phone in phones {
            context.extend(phone.as_bytes());
        }
        let body = serde_json::to_vec(&PhonesRequest {
            phones: phones.iter().map(DeviceId::to_hex).collect(),
            signed_at,
            endpoint: EndpointProof::new(key, &self.origin, PHONES_DOMAIN, &context),
        })
        .map_err(|_| malformed())?;
        let token = Some(&credential.token);
        let reply = self
            .send(Method::PUT, PHONES_PATH, token, Some(body), MAX_OAUTH_RESPONSE_BYTES)
            .await?;
        match reply.status {
            StatusCode::NO_CONTENT => Ok(true),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Ok(false),
            _ => Err(reply.rejected()),
        }
    }

    pub async fn list_devices(&self, token: &OAuthSecret) -> Result<Vec<RelayDevice>> {
        let reply = self
            .send(Method::GET, DEVICES_PATH, Some(token), None, MAX_OAUTH_RESPONSE_BYTES)
            .await?;
        if reply.status != StatusCode::OK {
            return Err(reply.rejected());
        }
        reply.decode()
    }

    pub async fn revoke(&self, token: &OAuthSecret, device_id: &str) -> Result<()> {
        checked_device_id(device_id)?;
        let reply = self
            .send(
                Method::DELETE,
                &format!("{DEVICES_PATH}/{device_id}"),
                Some(token),
                None,
                MAX_OAUTH_RESPONSE_BYTES,
            )
            .await?;
        if reply.status != StatusCode::NO_CONTENT {
            return Err(reply.rejected());
        }
        Ok(())
    }
}

pub struct DeviceCredential {
    pub device_id: String,
    pub token: OAuthSecret,
}

pub enum StoredAccount {
    Absent,
    Malformed,
    Present(DeviceCredential),
}

fn parse_credential(bytes: Vec<u8>) -> Option<DeviceCredential> {
    let text = String::from_utf8(bytes).ok()?;
    let (device_id, token) = text.split_once(CREDENTIAL_SEPARATOR)?;
    checked_device_id(device_id).ok()?;
    Some(DeviceCredential { device_id: device_id.to_owned(), token: OAuthSecret::new(token).ok()? })
}

#[derive(Clone)]
pub struct OsGitVaneAccountStore {
    account: String,
    keychain: Arc<dyn Keychain>,
}

impl OsGitVaneAccountStore {
    pub fn new(origin: &RelayOrigin) -> Self {
        Self::with_keychain(origin, Arc::new(SystemKeychain))
    }

    pub fn with_keychain(origin: &RelayOrigin, keychain: Arc<dyn Keychain>) -> Self {
        Self { account: origin.keychain_account().to_owned(), keychain }
    }

    pub fn inspect(&self) -> Result<StoredAccount> {
        let Some(bytes) = credential_store::read_fresh_with(
            KEYCHAIN_SERVICE,
            &self.account,
            self.keychain.clone(),
        )?
        else {
            return Ok(StoredAccount::Absent);
        };
        Ok(parse_credential(bytes).map_or(StoredAccount::Malformed, StoredAccount::Present))
    }

    pub fn load(&self) -> Result<Option<DeviceCredential>> {
        match self.inspect()? {
            StoredAccount::Absent => Ok(None),
            StoredAccount::Malformed => {
                Err(Error::Validation { reason: MALFORMED_CREDENTIAL.to_owned() })
            }
            StoredAccount::Present(credential) => Ok(Some(credential)),
        }
    }

    pub fn save(&self, credential: &DeviceCredential) -> Result<()> {
        let mut secret = Vec::new();
        secret.extend_from_slice(credential.device_id.as_bytes());
        secret.push(CREDENTIAL_SEPARATOR_BYTE);
        secret.extend_from_slice(credential.token.expose().as_bytes());
        let written = credential_store::write_with(
            KEYCHAIN_SERVICE,
            &self.account,
            &secret,
            self.keychain.clone(),
        );
        secret.fill(ERASED_BYTE);
        std::hint::black_box(&mut secret);
        written
    }

    pub fn delete(&self) -> Result<()> {
        credential_store::delete_with(KEYCHAIN_SERVICE, &self.account, self.keychain.clone())
    }
}
