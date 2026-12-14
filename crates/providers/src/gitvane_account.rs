use std::sync::Arc;

use reqwest::{
    Method, Request, StatusCode, Url,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue},
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::credential_store;
use crate::credential_store::{Keychain, SystemKeychain};
use crate::oauth::device::{
    ACCESS_DENIED, AUTHORIZATION_PENDING, EXPIRED_TOKEN, SLOW_DOWN, checked_lifetime, sanitized,
    valid_user_code,
};
use crate::oauth::form::{JSON_CONTENT_TYPE, MAX_OAUTH_RESPONSE_BYTES, insert_json_client_headers};
use crate::oauth::secret::OAuthSecret;
use crate::transport::HttpTransport;

pub const ACCOUNT_RELAY_URL_ENV: &str = "GITVANE_ACCOUNT_RELAY_URL";
pub const BUILD_ACCOUNT_RELAY_URL: Option<&str> = option_env!("GITVANE_ACCOUNT_RELAY_URL_BUILD");
const KEYCHAIN_SERVICE: &str = "com.gitvane.account.device-token.v1";
const CREDENTIAL_SEPARATOR: char = '\n';
const CREDENTIAL_SEPARATOR_BYTE: u8 = b'\n';
const ERASED_BYTE: u8 = 0;
const MAX_DEVICE_ID_BYTES: usize = 64;
const DEVICE_ID_DASH: char = '-';
const API_VERSION_SEGMENT: &str = "v1";
const DEVICES_SEGMENT: &str = "devices";
const ENROLL_SEGMENT: &str = "enroll";
const TOKEN_SEGMENT: &str = "token";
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

    fn endpoint(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.url.clone();
        url.path_segments_mut()
            .map_err(|_| Error::Validation { reason: INVALID_ORIGIN.to_owned() })?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    fn contains(&self, candidate: &Url) -> bool {
        candidate.scheme() == self.url.scheme()
            && candidate.host_str() == self.url.host_str()
            && candidate.port_or_known_default() == self.url.port_or_known_default()
            && candidate.username().is_empty()
            && candidate.password().is_none()
    }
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

struct Reply {
    status: StatusCode,
    body: Vec<u8>,
}

impl Reply {
    fn code(&self) -> String {
        sanitized(&String::from_utf8_lossy(&self.body))
    }

    fn rejected(&self) -> Error {
        Error::GitVaneRelayRejected { status_code: self.status.as_u16(), code: self.code() }
    }

    fn decode<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|_| malformed())
    }
}

fn malformed() -> Error {
    Error::Validation { reason: MALFORMED_REPLY.to_owned() }
}

fn checked_device_id(id: String) -> Result<String> {
    let acceptable = !id.is_empty()
        && id.len() <= MAX_DEVICE_ID_BYTES
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == DEVICE_ID_DASH);
    if acceptable {
        Ok(id)
    } else {
        Err(Error::Validation { reason: INVALID_DEVICE_ID.to_owned() })
    }
}

pub struct RelayClient {
    transport: Arc<dyn HttpTransport>,
    origin: RelayOrigin,
}

impl RelayClient {
    pub fn new(transport: Arc<dyn HttpTransport>, origin: RelayOrigin) -> Self {
        Self { transport, origin }
    }

    async fn send(
        &self,
        method: Method,
        segments: &[&str],
        bearer: Option<&OAuthSecret>,
        body: Option<Vec<u8>>,
    ) -> Result<Reply> {
        let mut request = Request::new(method, self.origin.endpoint(segments)?);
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
        if response.body.len() > MAX_OAUTH_RESPONSE_BYTES {
            return Err(Error::Validation { reason: OVERSIZED_REPLY.to_owned() });
        }
        Ok(Reply { status: response.status, body: response.body })
    }

    pub async fn enroll(&self, device_name: &str, platform: &str) -> Result<RelayEnrollment> {
        let body = serde_json::to_vec(&EnrollRequest { device_name, platform })
            .map_err(|_| malformed())?;
        let reply = self
            .send(
                Method::POST,
                &[API_VERSION_SEGMENT, DEVICES_SEGMENT, ENROLL_SEGMENT],
                None,
                Some(body),
            )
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

    pub async fn poll(&self, device_code: &OAuthSecret) -> Result<RelayPoll> {
        let body = serde_json::to_vec(&PollRequest { device_code: device_code.expose() })
            .map_err(|_| malformed())?;
        let reply = self
            .send(
                Method::POST,
                &[API_VERSION_SEGMENT, DEVICES_SEGMENT, ENROLL_SEGMENT, TOKEN_SEGMENT],
                None,
                Some(body),
            )
            .await?;
        match reply.status {
            StatusCode::OK => {
                let wire: TokenResponse = reply.decode()?;
                Ok(RelayPoll::Approved {
                    device_id: checked_device_id(wire.device_id)?,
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

    pub async fn list_devices(&self, token: &OAuthSecret) -> Result<Vec<RelayDevice>> {
        let reply = self
            .send(Method::GET, &[API_VERSION_SEGMENT, DEVICES_SEGMENT], Some(token), None)
            .await?;
        if reply.status != StatusCode::OK {
            return Err(reply.rejected());
        }
        reply.decode()
    }

    pub async fn revoke(&self, token: &OAuthSecret, device_id: &str) -> Result<()> {
        let device_id = checked_device_id(device_id.to_owned())?;
        let reply = self
            .send(
                Method::DELETE,
                &[API_VERSION_SEGMENT, DEVICES_SEGMENT, &device_id],
                Some(token),
                None,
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
    Some(DeviceCredential {
        device_id: checked_device_id(device_id.to_owned()).ok()?,
        token: OAuthSecret::new(token).ok()?,
    })
}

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
