use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};

pub const KEY_BYTES: usize = 32;
pub const SIGNATURE_BYTES: usize = 64;
pub const MAX_AGENT_BYTES: usize = 128;

pub trait KeyVault {
    fn read(&self) -> Result<Option<Vec<u8>>>;
    fn write(&self, secret: &[u8]) -> Result<()>;
}

fn encode_hex(bytes: &[u8; KEY_BYTES]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(hex: &str) -> Result<[u8; KEY_BYTES]> {
    let malformed = || rejected(TeamDocumentRejection::KeyMalformed);
    if hex.len() != KEY_BYTES * 2 || !hex.is_ascii() {
        return Err(malformed());
    }
    let mut bytes = [0_u8; KEY_BYTES];
    for (slot, pair) in bytes.iter_mut().zip(hex.as_bytes().chunks(2)) {
        let pair = std::str::from_utf8(pair).map_err(|_| malformed())?;
        *slot = u8::from_str_radix(pair, 16).map_err(|_| malformed())?;
    }
    Ok(bytes)
}

fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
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
        if let Some(secret) = vault.read()? {
            return Ok((Self::from_secret(&secret)?, false));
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
        Ok(Self { signing: SigningKey::from_bytes(&bytes) })
    }

    pub fn device_id(&self) -> DeviceId {
        DeviceId(self.signing.verifying_key().to_bytes())
    }

    pub fn secret_bytes(&self) -> &[u8; KEY_BYTES] {
        self.signing.as_bytes()
    }

    pub(crate) fn sign(&self, message: &[u8]) -> [u8; SIGNATURE_BYTES] {
        self.signing.sign(message).to_bytes()
    }
}
