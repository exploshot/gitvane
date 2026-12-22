use crate::vectors;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use shared_errors::{Error, RelaySpaceError, Result};
use team_docs::{
    DeviceCode, DeviceKey, DocumentIdentity, KeyVault, RecordId, Seat, SpaceChange, SpaceId,
    SpaceIdentity, SpaceKeys, TeamDocument, TeamDocumentKind, Threads,
};

pub const OWNER: u8 = 0x11;
pub const WRITER: u8 = 0x22;
pub const STRANGER: u8 = 0x99;
pub const NEWCOMER: u8 = 0x77;
pub const SPACE_BYTE: u8 = 0x5a;
pub const ENTRY_NONCE: [u8; 24] = [0x77; 24];
pub const SIGNING_DOMAIN: &[u8] = b"gitvane.space-entry.v1\0";
pub const SPACE_AT: std::ops::Range<usize> = 5..21;
pub const LINK_AT: std::ops::Range<usize> = 21..53;
pub const AUTHOR_AT: std::ops::Range<usize> = 53..85;
pub const COMMITMENT_AT: usize = 118;
pub const SIGNATURE_BYTES: usize = 64;

struct Seeded(u8);

impl KeyVault for Seeded {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(Some(vec![self.0; 32]))
    }

    fn write(&self, _: &[u8]) -> Result<()> {
        Ok(())
    }
}

pub fn device(seed: u8) -> DeviceKey {
    DeviceKey::load_existing(&Seeded(seed)).unwrap().unwrap()
}

pub fn identity(seed: u8) -> SpaceIdentity {
    SpaceIdentity::of_device(&device(seed)).unwrap()
}

pub fn space() -> SpaceId {
    SpaceId::from_bytes([SPACE_BYTE; 16])
}

pub fn hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

pub fn genesis() -> Vec<u8> {
    hex(vectors::RECORD)
}

pub fn keys_of(seed: u8) -> SpaceKeys {
    let record = genesis();
    SpaceKeys::pinned(space(), RecordId::of(&record), &identity(seed), [record.as_slice()]).unwrap()
}

pub fn code_of(seed: u8) -> DeviceCode {
    DeviceCode::new(&identity(seed), "newcomer").unwrap()
}

pub fn admit(keys: &SpaceKeys, seed: u8, seat: Seat) -> Vec<u8> {
    let code = code_of(seed);
    keys.propose(&identity(OWNER), &[SpaceChange::Admit { code: &code, seat }]).unwrap()
}

pub fn remove_writer(keys: &SpaceKeys) -> Vec<u8> {
    let change = SpaceChange::RemoveDevice(device(WRITER).device_id());
    keys.propose(&identity(OWNER), &[change]).unwrap()
}

pub fn document() -> DocumentIdentity {
    DocumentIdentity::new(&"a".repeat(40), TeamDocumentKind::Threads, "feature/x").unwrap()
}

pub fn updates() -> Vec<u8> {
    TeamDocument::<Threads>::new(7).unwrap().all_updates().unwrap()
}

pub fn update_key() -> [u8; 32] {
    let mut key = [0; 32];
    Hkdf::<Sha256>::new(None, &hex(vectors::EPOCH_KEY))
        .expand_multi_info(
            &[b"gitvane.space-key.v1\0", b"update\0", &[SPACE_BYTE; 16], &0_u64.to_be_bytes()],
            &mut key,
        )
        .unwrap();
    key
}

pub fn plaintext(form: u8, payload: &[u8], padding: &[u8]) -> Vec<u8> {
    let mut out = vec![40];
    out.extend_from_slice("a".repeat(40).as_bytes());
    out.push(1);
    out.extend_from_slice(&9_u16.to_be_bytes());
    out.extend_from_slice(b"feature/x");
    out.push(form);
    out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    out.extend_from_slice(payload);
    out.extend_from_slice(padding);
    out
}

pub fn forge(author: u8, plaintext: &[u8]) -> Vec<u8> {
    let mut out = b"GVS1\x01".to_vec();
    out.extend_from_slice(&[SPACE_BYTE; 16]);
    out.extend_from_slice(RecordId::of(&genesis()).as_bytes());
    out.extend_from_slice(device(author).device_id().as_bytes());
    out.extend_from_slice(&ENTRY_NONCE);
    let aad = [SIGNING_DOMAIN, &out].concat();
    let sealed = XChaCha20Poly1305::new((&update_key()).into())
        .encrypt(&XNonce::from(ENTRY_NONCE), Payload { msg: plaintext, aad: &aad })
        .unwrap();
    out.extend_from_slice(&sealed);
    out.extend_from_slice(&[0; SIGNATURE_BYTES]);
    resign(&out, author)
}

pub fn resign(entry: &[u8], author: u8) -> Vec<u8> {
    let mut out = entry[..entry.len() - SIGNATURE_BYTES].to_vec();
    let signature = device(author).sign(&[SIGNING_DOMAIN, &out].concat());
    out.extend_from_slice(&signature);
    out
}

pub fn reason<T>(result: Result<T>) -> RelaySpaceError {
    match result.err() {
        Some(Error::RelaySpace { reason }) => reason,
        other => panic!("expected a space refusal, got {other:?}"),
    }
}
