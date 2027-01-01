use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use team_docs::encode_hex;

use super::secret::OAuthSecret;

pub const ENTROPY_BYTES: usize = 32;
pub const ATTEMPT_ID_BYTES: usize = 16;
pub const CHALLENGE_METHOD: &str = "S256";

const RANDOM_UNAVAILABLE: &str = "the operating system random source is unavailable";

pub fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn os_random(bytes: &mut [u8]) -> Result<()> {
    getrandom::fill(bytes).map_err(|_| Error::Ipc { detail: RANDOM_UNAVAILABLE.to_owned() })
}

pub fn random_hex(byte_count: usize) -> Result<String> {
    let mut bytes = vec![0u8; byte_count];
    os_random(&mut bytes)?;
    Ok(encode_hex(&bytes))
}

pub fn random_secret() -> Result<OAuthSecret> {
    let mut bytes = [0u8; ENTROPY_BYTES];
    os_random(&mut bytes)?;
    let encoded = base64url(&bytes);
    bytes.fill(0);
    OAuthSecret::new(&encoded)
}

pub struct PkcePair {
    verifier: OAuthSecret,
    challenge: String,
}

impl PkcePair {
    pub fn generate() -> Result<Self> {
        let verifier = random_secret()?;
        let challenge = base64url(Sha256::digest(verifier.expose().as_bytes()).as_slice());
        Ok(Self { verifier, challenge })
    }

    pub fn verifier(&self) -> &OAuthSecret {
        &self.verifier
    }

    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    pub fn into_verifier(self) -> OAuthSecret {
        self.verifier
    }
}
