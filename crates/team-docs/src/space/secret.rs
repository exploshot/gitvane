use chacha20::ChaCha20Rng;
use chacha20::rand_core::SeedableRng;
use hkdf::Hkdf;
use hpke::kem::X25519HkdfSha256;
use hpke::{Kem, Serializable};
use sha2::{Digest, Sha256};
use shared_errors::{RelaySpaceError, Result};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::record::RecordId;
use super::wire::{malformed, refuse, unsupported};
use crate::identity::{DeviceId, DeviceKey, KEY_BYTES, from_hex, push_hex};

const KEM_LABEL: &[u8] = b"gitvane.space-kem.v1\0";
const RECOVERY_SIGN_LABEL: &[u8] = b"gitvane.space-recovery-sign.v1\0";
const RECOVERY_KEM_LABEL: &[u8] = b"gitvane.space-recovery-kem.v1\0";
const RECOVERY_CHECK_LABEL: &[u8] = b"gitvane.space-recovery.v1\0";
const RECOVERY_PREFIX: &str = "gvr-";
const RECOVERY_VERSION: u8 = 1;
const CHECKSUM_BYTES: usize = 4;
const RECOVERY_BYTES: usize = 1 + KEY_BYTES * 2 + CHECKSUM_BYTES;

pub(crate) type Secret = Zeroizing<[u8; KEY_BYTES]>;
pub(crate) type KemPrivate = <X25519HkdfSha256 as Kem>::PrivateKey;

pub(crate) fn crypto_failed() -> shared_errors::Error {
    refuse(RelaySpaceError::CryptoFailed)
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|_| refuse(RelaySpaceError::RandomUnavailable))?;
    Ok(bytes)
}

pub(crate) fn random_secret() -> Result<Secret> {
    let mut bytes = Zeroizing::new([0_u8; KEY_BYTES]);
    getrandom::fill(bytes.as_mut_slice())
        .map_err(|_| refuse(RelaySpaceError::RandomUnavailable))?;
    Ok(bytes)
}

pub(crate) fn rng() -> Result<ChaCha20Rng> {
    let seed = random_secret()?;
    Ok(ChaCha20Rng::from_seed(*seed))
}

pub(crate) fn expand(ikm: &[u8], info: &[&[u8]]) -> Result<Secret> {
    let mut out = Zeroizing::new([0_u8; KEY_BYTES]);
    Hkdf::<Sha256>::new(None, ikm)
        .expand_multi_info(info, out.as_mut_slice())
        .map_err(|_| crypto_failed())?;
    Ok(out)
}

pub struct SpaceIdentity {
    signing: DeviceKey,
    kem_private: KemPrivate,
    kem_public: [u8; KEY_BYTES],
}

impl SpaceIdentity {
    pub fn of_device(key: &DeviceKey) -> Result<Self> {
        let seed = key.secret_bytes();
        let ikm = expand(seed, &[KEM_LABEL])?;
        Self::assemble(DeviceKey::from_seed(seed), &ikm)
    }

    pub fn of_recovery(key: &RecoveryKey) -> Result<Self> {
        let seed = expand(key.secret.as_slice(), &[RECOVERY_SIGN_LABEL])?;
        let ikm = expand(key.secret.as_slice(), &[RECOVERY_KEM_LABEL])?;
        Self::assemble(DeviceKey::from_seed(&seed), &ikm)
    }

    fn assemble(signing: DeviceKey, ikm: &Secret) -> Result<Self> {
        let (kem_private, public) = X25519HkdfSha256::derive_keypair(ikm.as_slice());
        let kem_public = *public.to_bytes().first_chunk().ok_or_else(crypto_failed)?;
        Ok(Self { signing, kem_private, kem_public })
    }

    pub fn device_id(&self) -> DeviceId {
        self.signing.device_id()
    }

    pub fn kem_public(&self) -> &[u8; KEY_BYTES] {
        &self.kem_public
    }

    pub(crate) fn signing(&self) -> &DeviceKey {
        &self.signing
    }

    pub(crate) fn kem_private(&self) -> &KemPrivate {
        &self.kem_private
    }
}

pub struct RecoveryKey {
    secret: Secret,
    genesis: RecordId,
}

impl RecoveryKey {
    pub fn generate(genesis: RecordId) -> Result<Self> {
        Ok(Self { secret: random_secret()?, genesis })
    }

    pub fn genesis(&self) -> RecordId {
        self.genesis
    }

    pub fn to_code(&self) -> Zeroizing<String> {
        let mut code =
            Zeroizing::new(String::with_capacity(RECOVERY_PREFIX.len() + RECOVERY_BYTES * 2));
        code.push_str(RECOVERY_PREFIX);
        push_hex(&mut code, &[RECOVERY_VERSION]);
        push_hex(&mut code, self.secret.as_slice());
        push_hex(&mut code, self.genesis.as_bytes());
        push_hex(&mut code, &checksum(RECOVERY_VERSION, &self.secret, &self.genesis));
        code
    }

    pub fn from_code(code: &str) -> Result<Self> {
        let hex = code.strip_prefix(RECOVERY_PREFIX).ok_or_else(malformed)?;
        if hex.len() != RECOVERY_BYTES * 2 {
            return Err(malformed());
        }
        let bytes = from_hex(hex).ok_or_else(malformed)?;
        let (version, body) = bytes.split_first().ok_or_else(malformed)?;
        if *version != RECOVERY_VERSION {
            return Err(unsupported());
        }
        let (secret, body) = body.split_first_chunk::<KEY_BYTES>().ok_or_else(malformed)?;
        let (genesis, check) = body.split_first_chunk::<KEY_BYTES>().ok_or_else(malformed)?;
        let genesis = RecordId::from_bytes(*genesis);
        if !bool::from(checksum(*version, secret, &genesis).as_slice().ct_eq(check)) {
            return Err(malformed());
        }
        Ok(Self { secret: Zeroizing::new(*secret), genesis })
    }
}

fn checksum(version: u8, secret: &[u8; KEY_BYTES], genesis: &RecordId) -> Vec<u8> {
    let digest = Sha256::new()
        .chain_update(RECOVERY_CHECK_LABEL)
        .chain_update([version])
        .chain_update(secret)
        .chain_update(genesis.as_bytes())
        .finalize();
    digest.iter().copied().take(CHECKSUM_BYTES).collect()
}
