use shared_errors::{RelaySpaceError, Result};
use zeroize::Zeroizing;

use super::record::RecordId;
use super::secret::SpaceIdentity;
use super::wire::{Reader, from_hex, malformed, push_hex, push_long, push_short, refuse};
use super::{SPACE_ID_BYTES, SpaceId};
use crate::identity::{DeviceId, KEY_BYTES, SIGNATURE_BYTES};

const DEVICE_PREFIX: &str = "gvd-";
const ADMISSION_PREFIX: &str = "gva-";
const DEVICE_DOMAIN: &[u8] = b"gitvane.space-device.v1\0";
const CODE_VERSION: u8 = 1;
const ORIGIN_SCHEME: &str = "https://";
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
    let bytes = from_hex(code.strip_prefix(prefix).ok_or_else(malformed)?)?;
    if bytes.first() != Some(&CODE_VERSION) {
        return Err(refuse(RelaySpaceError::UnsupportedVersion));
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
    label: String,
    signature: [u8; SIGNATURE_BYTES],
}

impl DeviceCode {
    pub fn new(identity: &SpaceIdentity, label: &str) -> Result<Self> {
        validate_label(label)?;
        let mut code = Self {
            device: identity.device_id(),
            kem: *identity.kem_public(),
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

    pub fn label(&self) -> &str {
        &self.label
    }

    fn body(&self) -> Result<Vec<u8>> {
        let mut out = vec![CODE_VERSION];
        out.extend_from_slice(self.device.as_bytes());
        out.extend_from_slice(&self.kem);
        push_short(&mut out, &self.label)?;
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
        let length = usize::from(reader.byte()?);
        let label = reader.text(length, MAX_LABEL_BYTES)?.to_owned();
        validate_label(&label)?;
        let signature = reader.array()?;
        reader.finish()?;
        let code = Self { device, kem, label, signature };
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
    invite: Option<Zeroizing<String>>,
}

impl AdmissionCode {
    pub fn new(
        origin: &str,
        space: SpaceId,
        record: RecordId,
        invite: Option<&str>,
    ) -> Result<Self> {
        let printable = |text: &str| text.bytes().all(|byte| byte.is_ascii_graphic());
        let origin_allowed = origin.len() <= MAX_ORIGIN_BYTES
            && origin.strip_prefix(ORIGIN_SCHEME).is_some_and(|host| !host.is_empty())
            && printable(origin);
        let invite_allowed = invite.is_none_or(|token| {
            !token.is_empty() && token.len() <= MAX_INVITE_BYTES && printable(token)
        });
        if !origin_allowed || !invite_allowed {
            return Err(malformed());
        }
        Ok(Self {
            origin: origin.to_owned(),
            space,
            record,
            invite: invite.map(|token| Zeroizing::new(token.to_owned())),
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
        self.invite.as_ref().map(|token| token.as_str())
    }

    pub fn encode(&self) -> Result<Zeroizing<String>> {
        let mut bytes = Zeroizing::new(vec![CODE_VERSION]);
        push_long(&mut bytes, &self.origin)?;
        bytes.extend_from_slice(self.space.as_bytes());
        bytes.extend_from_slice(self.record.as_bytes());
        match self.invite() {
            Some(token) => push_long(&mut bytes, token)?,
            None => bytes.extend_from_slice(&0_u16.to_be_bytes()),
        }
        Ok(encoded(ADMISSION_PREFIX, &bytes))
    }

    pub fn decode(code: &str) -> Result<Self> {
        let bytes = decoded(code, ADMISSION_PREFIX)?;
        let mut reader = Reader::new(&bytes);
        reader.byte()?;
        let length = usize::from(reader.u16()?);
        let origin = reader.text(length, MAX_ORIGIN_BYTES)?;
        let space = SpaceId::from_bytes(reader.array::<SPACE_ID_BYTES>()?);
        let record = RecordId::from_bytes(reader.array()?);
        let length = usize::from(reader.u16()?);
        let invite = reader.text(length, MAX_INVITE_BYTES)?;
        reader.finish()?;
        Self::new(origin, space, record, Some(invite).filter(|token| !token.is_empty()))
    }
}
