use std::collections::HashSet;

use shared_errors::{Result, TeamDocumentRejection};
use shared_types::MAX_TEAM_DOCUMENT_BYTES;

use crate::attributed::{push_text, signing_header, validate_document_name};
use crate::identity::{Attribution, DeviceId, DeviceKey, KEY_BYTES, SIGNATURE_BYTES};
use crate::{VerifiedUpdate, rejected};

const UPDATE_DOMAIN: &[u8] = b"gitvane.team-update.v1\0";
pub(crate) const RECORD_DOMAIN: &[u8] = b"gitvane.programme-record.v1\0";
const WIRE_MAGIC: &[u8; 4] = b"GVU1";
const LENGTH_BYTES: usize = 4;

pub struct SignedUpdate {
    document: String,
    attribution: Attribution,
    signature: Vec<u8>,
    payload: Vec<u8>,
}

fn signing_bytes(domain: &[u8], device: DeviceId, document: &str, payload: &[u8]) -> Vec<u8> {
    let attribution = Attribution { device, agent: None };
    let mut out = signing_header(domain, document, &attribution);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub(crate) fn sign_payload(
    domain: &[u8],
    key: &DeviceKey,
    document: &str,
    payload: &[u8],
) -> [u8; SIGNATURE_BYTES] {
    key.sign(&signing_bytes(domain, key.device_id(), document, payload))
}

pub(crate) fn verify_payload(
    domain: &[u8],
    device: DeviceId,
    document: &str,
    payload: &[u8],
    signature: &[u8],
) -> Result<()> {
    device.verify(&signing_bytes(domain, device, document, payload), signature)
}

impl SignedUpdate {
    pub fn seal(key: &DeviceKey, document: &str, payload: &[u8]) -> Result<Vec<u8>> {
        validate_document_name(document)?;
        if payload.len() > MAX_TEAM_DOCUMENT_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        let update = Self {
            document: document.to_owned(),
            attribution: Attribution { device: key.device_id(), agent: None },
            signature: sign_payload(UPDATE_DOMAIN, key, document, payload).to_vec(),
            payload: payload.to_vec(),
        };
        Ok(update.encode())
    }

    pub fn open(
        bytes: &[u8],
        document: &str,
        scope: &str,
        trusted: &HashSet<DeviceId>,
    ) -> Result<VerifiedUpdate> {
        let update = Self::decode(bytes)?;
        if update.document != document {
            return Err(rejected(TeamDocumentRejection::DocumentMismatch));
        }
        validate_document_name(&update.document)?;
        let device = update.attribution.device;
        verify_payload(UPDATE_DOMAIN, device, document, &update.payload, &update.signature)?;
        if !trusted.contains(&device) {
            return Err(rejected(TeamDocumentRejection::UntrustedDevice));
        }
        Ok(VerifiedUpdate::from_repository(scope, update.document, device, update.payload))
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = WIRE_MAGIC.to_vec();
        out.extend_from_slice(self.attribution.device.as_bytes());
        out.extend_from_slice(&self.signature);
        push_text(&mut out, &self.document);
        out.extend_from_slice(&self.payload);
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let body = bytes
            .strip_prefix(WIRE_MAGIC.as_slice())
            .ok_or_else(|| rejected(TeamDocumentRejection::UnsignedUpdate))?;
        let (device, body) = take(body, KEY_BYTES)?;
        let (signature, body) = take(body, SIGNATURE_BYTES)?;
        let (length, body) = take(body, LENGTH_BYTES)?;
        let length = u32::from_be_bytes(array(length)?) as usize;
        let (document, payload) = take(body, length)?;
        if payload.len() > MAX_TEAM_DOCUMENT_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        Ok(Self {
            document: String::from_utf8(document.to_vec())
                .map_err(|_| rejected(TeamDocumentRejection::Decode))?,
            attribution: Attribution { device: DeviceId::from_bytes(array(device)?), agent: None },
            signature: signature.to_vec(),
            payload: payload.to_vec(),
        })
    }
}

fn take(bytes: &[u8], length: usize) -> Result<(&[u8], &[u8])> {
    bytes.split_at_checked(length).ok_or_else(|| rejected(TeamDocumentRejection::Decode))
}

fn array<const N: usize>(bytes: &[u8]) -> Result<[u8; N]> {
    bytes.try_into().map_err(|_| rejected(TeamDocumentRejection::Decode))
}
