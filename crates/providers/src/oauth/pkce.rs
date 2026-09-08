use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

use super::secret::OAuthSecret;

pub const ENTROPY_BYTES: usize = 32;
pub const ATTEMPT_ID_BYTES: usize = 16;
pub const CHALLENGE_METHOD: &str = "S256";

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const BITS_PER_CHARACTER: usize = 6;
const BITS_PER_BYTE: usize = 8;
const SEXTET_MASK: u32 = 0b11_1111;
const RANDOM_UNAVAILABLE: &str = "the operating system random source is unavailable";

pub fn base64url(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut buffer: u32 = 0;
    let mut bits = 0usize;
    for byte in bytes {
        buffer = (buffer << BITS_PER_BYTE) | u32::from(*byte);
        bits += BITS_PER_BYTE;
        while bits >= BITS_PER_CHARACTER {
            bits -= BITS_PER_CHARACTER;
            let index = ((buffer >> bits) & SEXTET_MASK) as usize;
            encoded.push(char::from(ALPHABET[index]));
        }
    }
    if bits > 0 {
        let index = ((buffer << (BITS_PER_CHARACTER - bits)) & SEXTET_MASK) as usize;
        encoded.push(char::from(ALPHABET[index]));
    }
    encoded
}

pub fn os_random(bytes: &mut [u8]) -> Result<()> {
    getrandom::fill(bytes).map_err(|_| Error::Ipc { detail: RANDOM_UNAVAILABLE.to_owned() })
}

pub fn random_hex(byte_count: usize) -> Result<String> {
    let mut bytes = vec![0u8; byte_count];
    os_random(&mut bytes)?;
    let mut hex = String::with_capacity(byte_count * 2);
    for byte in &bytes {
        hex.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(HEX_DIGITS[usize::from(byte & 0x0f)]));
    }
    Ok(hex)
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

    pub fn from_verifier(verifier: OAuthSecret) -> Self {
        let challenge = base64url(Sha256::digest(verifier.expose().as_bytes()).as_slice());
        Self { verifier, challenge }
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
