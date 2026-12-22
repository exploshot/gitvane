use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize, Serializer};
use sha2::{Digest, Sha256};
use shared_errors::{Result, TeamDocumentRejection};
use zeroize::Zeroizing;

use crate::rejected;

pub const KEY_BYTES: usize = 32;
pub const SIGNATURE_BYTES: usize = 64;
pub const MAX_AGENT_BYTES: usize = 128;
const FINGERPRINT_BYTES: usize = 16;

pub trait KeyVault {
    fn read(&self) -> Result<Option<Vec<u8>>>;
    fn write(&self, secret: &[u8]) -> Result<()>;
}

pub(crate) fn push_hex(out: &mut String, bytes: &[u8]) {
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            out.extend(char::from_digit(u32::from(nibble), 16));
        }
    }
}

pub(crate) fn from_hex(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let digit = |symbol: u8| char::from(symbol).to_digit(16);
    let mut out = Zeroizing::new(Vec::with_capacity(text.len() / 2));
    for [high, low] in text.as_bytes().as_chunks::<2>().0 {
        out.push(u8::try_from((digit(*high)? << 4) | digit(*low)?).ok()?);
    }
    Some(out)
}

pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    push_hex(&mut out, bytes);
    out
}

pub fn device_hex<S: Serializer>(
    device: &DeviceId,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&device.to_hex())
}

pub fn devices_hex<'a, C, S>(devices: &'a C, serializer: S) -> std::result::Result<S::Ok, S::Error>
where
    &'a C: IntoIterator<Item = &'a DeviceId>,
    S: Serializer,
{
    serializer.collect_seq(devices.into_iter().map(DeviceId::to_hex))
}

fn decode_hex(hex: &str) -> Result<[u8; KEY_BYTES]> {
    from_hex(hex)
        .filter(|bytes| bytes.len() == KEY_BYTES)
        .and_then(|bytes| bytes.first_chunk::<KEY_BYTES>().copied())
        .ok_or_else(|| rejected(TeamDocumentRejection::KeyMalformed))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId([u8; KEY_BYTES]);

impl DeviceId {
    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }

    pub fn from_hex(hex: &str) -> Result<Self> {
        let device = Self(decode_hex(hex)?);
        if device.verifying_key()?.is_weak() {
            return Err(rejected(TeamDocumentRejection::KeyMalformed));
        }
        Ok(device)
    }

    pub fn to_hex(&self) -> String {
        encode_hex(&self.0)
    }

    pub fn fingerprint(&self) -> String {
        let digest = Sha256::digest(self.0);
        let short: Vec<u8> = digest.iter().copied().take(FINGERPRINT_BYTES).collect();
        encode_hex(&short)
    }

    fn verifying_key(&self) -> Result<VerifyingKey> {
        VerifyingKey::from_bytes(&self.0).map_err(|_| rejected(TeamDocumentRejection::KeyMalformed))
    }

    pub(crate) fn verify(&self, message: &[u8], signature: &[u8]) -> Result<()> {
        let signature: [u8; SIGNATURE_BYTES] =
            signature.try_into().map_err(|_| rejected(TeamDocumentRejection::SignatureInvalid))?;
        self.verifying_key()?
            .verify_strict(message, &Signature::from_bytes(&signature))
            .map_err(|_| rejected(TeamDocumentRejection::SignatureInvalid))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChangeId([u8; KEY_BYTES]);

impl ChangeId {
    pub(crate) fn of(signed: &[u8], signature: &[u8]) -> Self {
        let mut digest = Sha256::new();
        digest.update(signed);
        digest.update(signature);
        Self(digest.finalize().into())
    }

    pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }

    pub fn from_hex(hex: &str) -> Result<Self> {
        decode_hex(hex).map(Self)
    }

    pub fn to_hex(&self) -> String {
        encode_hex(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    pub device: DeviceId,
    pub agent: Option<String>,
}

impl Attribution {
    pub(crate) fn validate(&self) -> Result<()> {
        match &self.agent {
            Some(agent) if agent.is_empty() || agent.len() > MAX_AGENT_BYTES => {
                Err(rejected(TeamDocumentRejection::InvalidAttribution))
            }
            _ => Ok(()),
        }
    }
}

pub struct DeviceKey {
    signing: SigningKey,
}

impl DeviceKey {
    pub fn load_existing(vault: &dyn KeyVault) -> Result<Option<Self>> {
        vault.read()?.map(|secret| Self::from_secret(&secret)).transpose()
    }

    pub fn load_or_create_marked(vault: &dyn KeyVault) -> Result<(Self, bool)> {
        if let Some(key) = Self::load_existing(vault)? {
            return Ok((key, false));
        }
        let mut bytes = [0_u8; KEY_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| rejected(TeamDocumentRejection::KeyUnavailable))?;
        vault.write(&bytes)?;
        let stored =
            vault.read()?.ok_or_else(|| rejected(TeamDocumentRejection::KeyUnavailable))?;
        Ok((Self::from_secret(&stored)?, true))
    }

    fn from_secret(secret: &[u8]) -> Result<Self> {
        let bytes: [u8; KEY_BYTES] =
            secret.try_into().map_err(|_| rejected(TeamDocumentRejection::KeyMalformed))?;
        Ok(Self::from_seed(&bytes))
    }

    pub(crate) fn from_seed(seed: &[u8; KEY_BYTES]) -> Self {
        Self { signing: SigningKey::from_bytes(seed) }
    }

    pub fn device_id(&self) -> DeviceId {
        DeviceId(self.signing.verifying_key().to_bytes())
    }

    pub fn secret_bytes(&self) -> &[u8; KEY_BYTES] {
        self.signing.as_bytes()
    }

    pub fn sign(&self, message: &[u8]) -> [u8; SIGNATURE_BYTES] {
        self.signing.sign(message).to_bytes()
    }
}
