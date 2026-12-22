use std::collections::HashSet;

use shared_errors::{Result, TeamDocumentRejection};
use shared_types::MAX_TEAM_DOCUMENT_BYTES;

use crate::attributed::{push_text, signing_header, validate_document_name};
use crate::identity::{Attribution, DeviceId, DeviceKey, KEY_BYTES, SIGNATURE_BYTES};
use crate::{VerifiedUpdate, rejected};

const SIGNING_DOMAIN: &[u8] = b"gitvane.team-update.v1\0";
const WIRE_MAGIC: &[u8; 4] = b"GVU1";
const LENGTH_BYTES: usize = 4;

pub struct SignedUpdate {
    document: String,
    attribution: Attribution,
    signature: Vec<u8>,
    payload: Vec<u8>,
}

impl SignedUpdate {
    fn signing_bytes(&self) -> Vec<u8> {
        let mut out = signing_header(SIGNING_DOMAIN, &self.document, &self.attribution);
        out.extend_from_slice(&(self.payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn seal(key: &DeviceKey, document: &str, payload: &[u8]) -> Result<Vec<u8>> {
        validate_document_name(document)?;
        if payload.len() > MAX_TEAM_DOCUMENT_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        let mut update = Self {
            document: document.to_owned(),
            attribution: Attribution { device: key.device_id(), agent: None },
            signature: Vec::new(),
            payload: payload.to_vec(),
        };
        update.signature = key.sign(&update.signing_bytes()).to_vec();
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
        update.attribution.device.verify(&update.signing_bytes(), &update.signature)?;
        if !trusted.contains(&update.attribution.device) {
            return Err(rejected(TeamDocumentRejection::UntrustedDevice));
        }
        Ok(VerifiedUpdate::from_repository(
            scope,
            update.document,
            update.attribution.device,
            update.payload,
        ))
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
