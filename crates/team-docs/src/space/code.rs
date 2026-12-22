use std::net::IpAddr;

use shared_errors::{RelaySpaceError, Result};
use url::Url;
use zeroize::Zeroizing;

use super::record::{NONCE_BYTES, RecordId};
use super::secret::{SpaceIdentity, random};
use super::wire::{Reader, malformed, push_text, refuse, unsupported};
use super::{SPACE_ID_BYTES, SpaceId};
use crate::identity::{DeviceId, KEY_BYTES, SIGNATURE_BYTES, from_hex, push_hex};

const DEVICE_PREFIX: &str = "gvd-";
const ADMISSION_PREFIX: &str = "gva-";
const DEVICE_DOMAIN: &[u8] = b"gitvane.space-device.v1\0";
const CODE_VERSION: u8 = 1;
const SECURE_SCHEME: &str = "https";
const LOOPBACK_SCHEME: &str = "http";
const LOOPBACK_HOST: &str = "localhost";
const MAX_LABEL_BYTES: usize = 64;
const MAX_ORIGIN_BYTES: usize = 256;
const MAX_INVITE_BYTES: usize = 256;
const MAX_CODE_BYTES: usize = 2048;

pub(crate) fn validate_label(label: &str) -> Result<()> {
    if label.len() > MAX_LABEL_BYTES {
        return Err(refuse(RelaySpaceError::TooLarge));
    }
    if label.is_empty() || label.chars().any(char::is_control) {
        return Err(malformed());
    }
    Ok(())
}

fn decoded(code: &str, prefix: &str) -> Result<Zeroizing<Vec<u8>>> {
    if code.len() > MAX_CODE_BYTES {
        return Err(refuse(RelaySpaceError::TooLarge));
    }
    if code.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(malformed());
    }
    let hex = code.strip_prefix(prefix).ok_or_else(malformed)?;
    let bytes = from_hex(hex).ok_or_else(malformed)?;
    if bytes.first() != Some(&CODE_VERSION) {
        return Err(unsupported());
    }
    Ok(bytes)
}

fn encoded(prefix: &str, bytes: &[u8]) -> Zeroizing<String> {
    let mut code = Zeroizing::new(String::with_capacity(prefix.len() + bytes.len() * 2));
    code.push_str(prefix);
    push_hex(&mut code, bytes);
    code
}

pub struct DeviceCode {
    device: DeviceId,
    kem: [u8; KEY_BYTES],
    nonce: [u8; NONCE_BYTES],
    label: String,
    signature: [u8; SIGNATURE_BYTES],
}

impl DeviceCode {
    pub fn new(identity: &SpaceIdentity, label: &str) -> Result<Self> {
        validate_label(label)?;
        let mut code = Self {
            device: identity.device_id(),
            kem: *identity.kem_public(),
            nonce: random()?,
            label: label.to_owned(),
            signature: [0; SIGNATURE_BYTES],
        };
        code.signature = identity.signing().sign(&[DEVICE_DOMAIN, &code.body()?].concat());
        Ok(code)
    }

    pub fn device(&self) -> DeviceId {
        self.device
    }

    pub fn kem_public(&self) -> &[u8; KEY_BYTES] {
        &self.kem
    }

    pub(crate) fn nonce(&self) -> [u8; NONCE_BYTES] {
        self.nonce
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    fn body(&self) -> Result<Vec<u8>> {
        let mut out = vec![CODE_VERSION];
        out.extend_from_slice(self.device.as_bytes());
        out.extend_from_slice(&self.kem);
        out.extend_from_slice(&self.nonce);
        push_text(&mut out, &self.label)?;
        Ok(out)
    }

    pub fn encode(&self) -> Result<String> {
        let mut bytes = self.body()?;
        bytes.extend_from_slice(&self.signature);
        Ok(encoded(DEVICE_PREFIX, &bytes).to_string())
    }

    pub fn decode(code: &str) -> Result<Self> {
        let bytes = decoded(code, DEVICE_PREFIX)?;
        let mut reader = Reader::new(&bytes);
        reader.byte()?;
        let device = DeviceId::from_bytes(reader.array()?);
        let kem = reader.array()?;
        let nonce = reader.array()?;
        let label = reader.text(MAX_LABEL_BYTES)?.to_owned();
        validate_label(&label)?;
        let signature = reader.array()?;
        reader.finish()?;
        let code = Self { device, kem, nonce, label, signature };
        device
            .verify(&[DEVICE_DOMAIN, &code.body()?].concat(), &code.signature)
            .map_err(|_| refuse(RelaySpaceError::Unauthentic))?;
        Ok(code)
    }
}

pub struct AdmissionCode {
    origin: String,
    space: SpaceId,
    record: RecordId,
    invite: Zeroizing<String>,
}

impl AdmissionCode {
    pub fn new(
        origin: &str,
        space: SpaceId,
        record: RecordId,
        invite: Option<&str>,
    ) -> Result<Self> {
        let printable = |text: &str| text.bytes().all(|byte| byte.is_ascii_graphic());
        let invite_allowed = invite.is_none_or(|token| {
            !token.is_empty() && token.len() <= MAX_INVITE_BYTES && printable(token)
        });
        if !printable(origin) || !bare_origin(origin) || !invite_allowed {
            return Err(malformed());
        }
        Ok(Self {
            origin: origin.to_owned(),
            space,
            record,
            invite: Zeroizing::new(invite.into_iter().collect()),
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn record(&self) -> RecordId {
        self.record
    }

    pub fn invite(&self) -> Option<&str> {
        Some(self.invite.as_str()).filter(|token| !token.is_empty())
    }

    pub fn encode(&self) -> Result<Zeroizing<String>> {
        let capacity =
            1 + 2 + self.origin.len() + SPACE_ID_BYTES + KEY_BYTES + 2 + self.invite.len();
        let mut bytes = Zeroizing::new(Vec::with_capacity(capacity));
        bytes.push(CODE_VERSION);
        push_text(&mut bytes, &self.origin)?;
        bytes.extend_from_slice(self.space.as_bytes());
        bytes.extend_from_slice(self.record.as_bytes());
        push_text(&mut bytes, &self.invite)?;
        Ok(encoded(ADMISSION_PREFIX, &bytes))
    }

    pub fn decode(code: &str) -> Result<Self> {
        let bytes = decoded(code, ADMISSION_PREFIX)?;
        let mut reader = Reader::new(&bytes);
        reader.byte()?;
        let origin = reader.text(MAX_ORIGIN_BYTES)?;
        let space = SpaceId::from_bytes(reader.array::<SPACE_ID_BYTES>()?);
        let record = RecordId::from_bytes(reader.array()?);
        let invite = reader.text(MAX_INVITE_BYTES)?;
        reader.finish()?;
        Self::new(origin, space, record, Some(invite).filter(|token| !token.is_empty()))
    }
}

fn bare_origin(origin: &str) -> bool {
    if origin.len() > MAX_ORIGIN_BYTES || origin.contains(['?', '#', '@', '\\']) {
        return false;
    }
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let loopback = host == LOOPBACK_HOST
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    let secure = url.scheme() == SECURE_SCHEME || (url.scheme() == LOOPBACK_SCHEME && loopback);
    secure && url.path() == "/"
}
