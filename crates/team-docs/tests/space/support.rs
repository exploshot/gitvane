use crate::vectors;
use chacha20::ChaCha20Rng;
use chacha20::rand_core::SeedableRng;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::X25519HkdfSha256;
use hpke::{Deserializable, Kem, OpModeS, Serializable};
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
pub const SUITE_AT: usize = 117;
pub const COMMITMENT_AT: usize = 118;
pub const OWNER_NONCE: [u8; 16] = [0xc1; 16];
pub const WRITER_NONCE: [u8; 16] = [0xd2; 16];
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
    let change = SpaceChange::Admit { code: &code, seat, pasted_at: keys.head() };
    keys.propose(&identity(OWNER), &[change]).unwrap()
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

pub fn epoch_key() -> [u8; 32] {
    hex(vectors::EPOCH_KEY).try_into().unwrap()
}

pub fn derived(key: &[u8; 32], label: &[u8], epoch: u64) -> [u8; 32] {
    let mut out = [0; 32];
    Hkdf::<Sha256>::new(None, key)
        .expand_multi_info(
            &[b"gitvane.space-key.v1\0", label, &[SPACE_BYTE; 16], &epoch.to_be_bytes()],
            &mut out,
        )
        .unwrap();
    out
}

fn text(out: &mut Vec<u8>, value: &[u8]) {
    out.extend_from_slice(&u16::try_from(value.len()).unwrap().to_be_bytes());
    out.extend_from_slice(value);
}

pub fn plaintext(form: u8, payload: &[u8], padding: &[u8]) -> Vec<u8> {
    plaintext_of(1, form, payload, padding)
}

pub fn plaintext_of(kind: u8, form: u8, payload: &[u8], padding: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    text(&mut out, "a".repeat(40).as_bytes());
    out.push(kind);
    text(&mut out, b"feature/x");
    out.push(form);
    out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    out.extend_from_slice(payload);
    out.extend_from_slice(padding);
    out
}

fn sealed(head: Vec<u8>, key: &[u8; 32], plaintext: &[u8], author: u8) -> Vec<u8> {
    let aad = [SIGNING_DOMAIN, &head].concat();
    let body = XChaCha20Poly1305::new(key.into())
        .encrypt(&XNonce::from(ENTRY_NONCE), Payload { msg: plaintext, aad: &aad })
        .unwrap();
    let mut out = head;
    out.extend_from_slice(&body);
    out.extend_from_slice(&[0; SIGNATURE_BYTES]);
    resign(&out, author)
}

fn header(kind: u8, link: [u8; 32], author: u8) -> Vec<u8> {
    let mut out = b"GVS1".to_vec();
    out.push(kind);
    out.extend_from_slice(&[SPACE_BYTE; 16]);
    out.extend_from_slice(&link);
    out.extend_from_slice(device(author).device_id().as_bytes());
    out.extend_from_slice(&ENTRY_NONCE);
    out
}

pub struct Listed {
    pub seed: u8,
    pub role: u8,
    pub nonce: [u8; 16],
    pub named_kem: u8,
    pub wrapped_key: Option<[u8; 32]>,
    pub garbled: bool,
}

pub fn listed(seed: u8, role: u8, nonce: [u8; 16]) -> Listed {
    Listed { seed, role, nonce, named_kem: seed, wrapped_key: None, garbled: false }
}

pub fn owner_slot() -> Listed {
    listed(OWNER, 1, OWNER_NONCE)
}

pub fn writer_slot() -> Listed {
    listed(WRITER, 0, WRITER_NONCE)
}

pub struct Forged {
    pub epoch: u64,
    pub link: [u8; 32],
    pub author: u8,
    pub key: [u8; 32],
    pub previous: Option<[u8; 32]>,
    pub slots: Vec<Listed>,
}

pub fn child_of_genesis(slots: Vec<Listed>) -> Forged {
    Forged {
        epoch: 1,
        link: *RecordId::of(&genesis()).as_bytes(),
        author: OWNER,
        key: [0x44; 32],
        previous: Some(epoch_key()),
        slots,
    }
}

impl Forged {
    pub fn record(&self) -> Vec<u8> {
        let epoch = self.epoch.to_be_bytes();
        let mut head = header(2, self.link, self.author);
        head.extend_from_slice(&epoch);
        head.push(1);
        head.extend_from_slice(&derived(&self.key, b"commit\0", self.epoch));
        head.extend_from_slice(&u16::try_from(self.slots.len()).unwrap().to_be_bytes());
        let mut body = Vec::new();
        if let Some(previous) = self.previous {
            body.extend_from_slice(&previous);
        }
        for slot in &self.slots {
            let id = device(slot.seed).device_id();
            let recipient =
                <X25519HkdfSha256 as Kem>::PublicKey::from_bytes(identity(slot.seed).kem_public())
                    .unwrap();
            let info = [
                b"gitvane.space-epoch.v1\0".as_slice(),
                &[SPACE_BYTE; 16],
                &epoch,
                &self.link,
                id.as_bytes(),
            ]
            .concat();
            let wrapped_key = slot.wrapped_key.unwrap_or(self.key);
            let (encapped, mut wrapped) =
                hpke::single_shot_seal_with_rng::<ChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
                    &OpModeS::Base,
                    &recipient,
                    &info,
                    &wrapped_key,
                    &[],
                    &mut ChaCha20Rng::from_seed([slot.seed; 32]),
                )
                .unwrap();
            if slot.garbled {
                wrapped[0] ^= 1;
            }
            head.extend_from_slice(id.as_bytes());
            head.extend_from_slice(&[slot.seed; 16]);
            head.extend_from_slice(identity(slot.named_kem).kem_public());
            head.push(slot.role);
            head.extend_from_slice(&slot.nonce);
            head.extend_from_slice(&encapped.to_bytes());
            head.extend_from_slice(&wrapped);
            text(&mut body, b"device");
        }
        sealed(head, &derived(&self.key, b"record\0", self.epoch), &body, self.author)
    }
}

pub fn forge(author: u8, plaintext: &[u8]) -> Vec<u8> {
    let head = header(1, *RecordId::of(&genesis()).as_bytes(), author);
    sealed(head, &derived(&epoch_key(), b"update\0", 0), plaintext, author)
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
