use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use shared_errors::CredentialStoreUnavailableReason;
use shared_errors::CredentialStoreUnavailableReason::{
    Denied, PromptPending, Unopenable, Unrecognised,
};
use store::{MAX_SIGN_IN_FILE_BYTES, SignInFile};
use zeroize::Zeroizing;

use super::{Keychain, cooldown, platform_reason};
use crate::former_names::{FORMER_DEVICE_KEY_SERVICE, former_service};

pub const SIGN_IN_KEY_SERVICE: &str = "dev.gitvane.app";
pub const SIGN_IN_KEY_ACCOUNT: &str = "sign-in-key";
pub const DEVICE_KEY_SERVICE: &str = "dev.gitvane.spaces";

const MAGIC: &[u8; 4] = b"GVSI";
const FORMAT_VERSION: u8 = 1;
const RECORD_NAME_CONTEXT: &str = "gitvane sign-in record names v1";
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
const PREFIX_BYTES: usize = MAGIC.len() + 1;
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_RECORDS: usize = 4096;
const ABSENT: u8 = 0;
const PRESENT: u8 = 1;
const ESTABLISH_ATTEMPTS: usize = 4;

static ASK_GENERATION: AtomicU64 = AtomicU64::new(0);

pub(super) fn ask_again() {
    ASK_GENERATION.fetch_add(1, Ordering::Release);
}

#[derive(Debug)]
pub(super) struct SealedFailure(pub(super) CredentialStoreUnavailableReason);

impl std::fmt::Display for SealedFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for SealedFailure {}

fn failure(reason: CredentialStoreUnavailableReason) -> keyring::Error {
    keyring::Error::PlatformFailure(Box::new(SealedFailure(reason)))
}

fn storage(error: shared_errors::Error) -> keyring::Error {
    tracing::warn!(%error, "the sign-in file could not be used");
    failure(Unrecognised)
}

type Key = Zeroizing<[u8; KEY_BYTES]>;
type Value = Option<Vec<u8>>;

enum Held {
    Current(Value),
    Former(Value),
    Nothing,
}

struct Record {
    id: [u8; KEY_BYTES],
    nonce: [u8; NONCE_BYTES],
    sealed: Vec<u8>,
}

#[derive(Clone, Copy)]
enum Unopened {
    Damaged,
    Newer,
}

enum Established {
    Open(Key, Vec<Record>),
    Unstorable(keyring::Error),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Read,
    SetAside,
}

struct Refusal {
    reason: CredentialStoreUnavailableReason,
    until: Option<Instant>,
    generation: u64,
}

impl Refusal {
    fn of(reason: CredentialStoreUnavailableReason) -> Self {
        let until = match reason {
            Denied | PromptPending => None,
            _ => Some(Instant::now() + cooldown(reason)),
        };
        Self { reason, until, generation: ASK_GENERATION.load(Ordering::Acquire) }
    }

    fn holds(&self) -> bool {
        self.generation == ASK_GENERATION.load(Ordering::Acquire)
            && self.until.is_none_or(|until| Instant::now() < until)
    }
}

#[derive(Default)]
struct State {
    key: Option<Key>,
    unopened: Option<(blake3::Hash, u64)>,
    moved_to: Option<PathBuf>,
}

pub struct SealedKeychain {
    inner: Arc<dyn Keychain>,
    path: Option<PathBuf>,
    state: Mutex<State>,
    refused: Mutex<HashMap<(String, String), Refusal>>,
}

impl SealedKeychain {
    pub fn new(inner: Arc<dyn Keychain>, path: PathBuf) -> Self {
        Self { inner, path: Some(path), state: Mutex::default(), refused: Mutex::default() }
    }

    pub(super) fn in_user_data_dir(inner: Arc<dyn Keychain>) -> Self {
        Self { inner, path: None, state: Mutex::default(), refused: Mutex::default() }
    }

    pub fn set_unopened_aside(&self) -> Result<Option<PathBuf>, keyring::Error> {
        match self.establish(&self.file()?, Purpose::SetAside)? {
            Established::Open(..) => {
                Ok(self.state.lock().map_err(|_| failure(Unrecognised))?.moved_to.take())
            }
            Established::Unstorable(error) => Err(error),
        }
    }

    fn file(&self) -> Result<SignInFile, keyring::Error> {
        match &self.path {
            Some(path) => Ok(SignInFile::new(path.clone())),
            None => SignInFile::in_user_data_dir().map_err(storage),
        }
    }

    fn establish(
        &self,
        file: &SignInFile,
        purpose: Purpose,
    ) -> Result<Established, keyring::Error> {
        let mut state = self.state.lock().map_err(|_| failure(Unrecognised))?;
        let snapshot = file.read().map_err(storage)?;
        if let (Some(key), Some(bytes)) = (&state.key, &snapshot) {
            match open(key, bytes) {
                Ok(records) => return Ok(Established::Open(key.clone(), records)),
                Err(Unopened::Newer) => return Err(failure(Unrecognised)),
                Err(Unopened::Damaged) => state.key = None,
            }
        }
        let generation = ASK_GENERATION.load(Ordering::Acquire);
        if purpose == Purpose::Read
            && let (Some((hash, seen)), Some(bytes)) = (&state.unopened, &snapshot)
            && *seen == generation
            && *hash == blake3::hash(bytes)
        {
            return Err(failure(Unopenable));
        }
        for _ in 0..ESTABLISH_ATTEMPTS {
            if let Some(established) = self.attempt(&mut state, file, purpose)? {
                if let Established::Open(key, _) = &established {
                    state.key = Some(key.clone());
                    state.unopened = None;
                }
                return Ok(established);
            }
        }
        Err(failure(Unrecognised))
    }

    fn attempt(
        &self,
        state: &mut State,
        file: &SignInFile,
        purpose: Purpose,
    ) -> Result<Option<Established>, keyring::Error> {
        let snapshot = file.read().map_err(storage)?;
        let key = self.stored_key()?;
        match (key, snapshot) {
            (Some(key), Some(bytes)) => match open(&key, &bytes) {
                Ok(records) => Ok(Some(Established::Open(key, records))),
                Err(Unopened::Newer) => Err(failure(Unrecognised)),
                Err(Unopened::Damaged) => unopenable(state, file, purpose, &bytes),
            },
            (None, Some(bytes)) if is_newer(&bytes) => Err(failure(Unrecognised)),
            (None, Some(bytes)) => unopenable(state, file, purpose, &bytes),
            (Some(key), None) => {
                let lock = match file.lock() {
                    Ok(lock) => lock,
                    Err(error) => return Ok(Some(Established::Unstorable(storage(error)))),
                };
                if lock.read().map_err(storage)?.is_some() {
                    return Ok(None);
                }
                match lock.replace(&seal(&key, &[])?) {
                    Ok(()) => Ok(Some(Established::Open(key, Vec::new()))),
                    Err(error) => Ok(Some(Established::Unstorable(storage(error)))),
                }
            }
            (None, None) => self.create(file),
        }
    }

    pub(super) fn refusal(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<CredentialStoreUnavailableReason>, keyring::Error> {
        let entry = (service.to_owned(), account.to_owned());
        let refused = self.refused.lock().map_err(|_| failure(Unrecognised))?;
        Ok(refused.get(&entry).filter(|refusal| refusal.holds()).map(|refusal| refusal.reason))
    }

    fn read_entry(&self, service: &str, account: &str) -> Result<Value, keyring::Error> {
        let entry = (service.to_owned(), account.to_owned());
        if let Some(reason) = self.refusal(service, account)? {
            return Err(failure(reason));
        }
        match self.inner.read(service, account) {
            Ok(value) => Ok(value),
            Err(error) => {
                let reason = platform_reason(&error);
                self.refused
                    .lock()
                    .map_err(|_| failure(Unrecognised))?
                    .insert(entry, Refusal::of(reason));
                Err(failure(reason))
            }
        }
    }

    fn stored_key(&self) -> Result<Option<Key>, keyring::Error> {
        let stored = self.read_entry(SIGN_IN_KEY_SERVICE, SIGN_IN_KEY_ACCOUNT)?;
        Ok(stored.map(Zeroizing::new).and_then(|bytes| key_from(&bytes)))
    }

    fn create(&self, file: &SignInFile) -> Result<Option<Established>, keyring::Error> {
        let lock = match file.lock() {
            Ok(lock) => lock,
            Err(error) => return Ok(Some(Established::Unstorable(storage(error)))),
        };
        if lock.read().map_err(storage)?.is_some() || self.stored_key()?.is_some() {
            return Ok(None);
        }
        let key = Zeroizing::new(random::<KEY_BYTES>()?);
        if let Err(error) =
            self.inner.write(SIGN_IN_KEY_SERVICE, SIGN_IN_KEY_ACCOUNT, key.as_slice())
        {
            return Ok(Some(Established::Unstorable(error)));
        }
        match self.stored_key() {
            Ok(Some(stored)) if *stored == *key => {}
            Ok(_) => return Ok(Some(Established::Unstorable(failure(Unrecognised)))),
            Err(error) => return Ok(Some(Established::Unstorable(error))),
        }
        match lock.replace(&seal(&key, &[])?) {
            Ok(()) => Ok(Some(Established::Open(key, Vec::new()))),
            Err(error) => Ok(Some(Established::Unstorable(storage(error)))),
        }
    }

    fn rewrite<T>(
        &self,
        file: &SignInFile,
        key: &Key,
        apply: impl FnOnce(&mut Vec<Record>) -> Result<(T, bool), keyring::Error>,
    ) -> Result<T, keyring::Error> {
        let lock = file.lock().map_err(storage)?;
        let bytes = lock.read().map_err(storage)?.ok_or_else(|| failure(Unrecognised))?;
        let mut records = open(key, &bytes).map_err(|_| failure(Unopenable))?;
        let (found, changed) = apply(&mut records)?;
        if !changed {
            return Ok(found);
        }
        if records.len() > MAX_RECORDS {
            return Err(failure(Unrecognised));
        }
        let sealed = seal(key, &records)?;
        lock.replace(&sealed).map_err(storage)?;
        if lock.read().map_err(storage)?.as_ref() != Some(&sealed) {
            return Err(failure(Unrecognised));
        }
        Ok(found)
    }

    fn replace_record(
        &self,
        file: &SignInFile,
        key: &Key,
        service: &str,
        account: &str,
        value: Option<&[u8]>,
    ) -> Result<(), keyring::Error> {
        self.rewrite(file, key, |records| {
            put_current(key, service, account, value, records)?;
            Ok(((), true))
        })
    }

    fn settle(
        &self,
        file: &SignInFile,
        key: &Key,
        service: &str,
        account: &str,
        otherwise: Option<&[u8]>,
    ) -> Result<Value, keyring::Error> {
        self.rewrite(file, key, |records| {
            let value = match held(key, service, account, records)? {
                Held::Current(kept) => return Ok((kept, false)),
                Held::Former(newer) => newer,
                Held::Nothing => otherwise.map(<[u8]>::to_vec),
            };
            put_current(key, service, account, value.as_deref(), records)?;
            Ok((value, true))
        })
    }

    fn move_in(
        &self,
        file: &SignInFile,
        key: &Key,
        service: &str,
        account: &str,
    ) -> Result<Value, keyring::Error> {
        let mut entry = service.to_owned();
        let mut old = self.read_entry(service, account)?;
        if old.is_none()
            && let Some(former) = former_service(service)
        {
            old = self.read_entry(&former, account)?;
            entry = former;
        }
        match self.settle(file, key, service, account, old.as_deref()) {
            Ok(kept) => {
                if kept.is_some()
                    && kept == old
                    && let Err(error) = self.inner.delete(&entry, account)
                {
                    tracing::warn!(%error, "a moved sign-in kept its old keychain entry");
                }
                Ok(kept)
            }
            Err(error) => {
                tracing::warn!(%error, "a sign-in stays in its old keychain entry");
                Ok(old)
            }
        }
    }

    fn create_device_key(&self, account: &str, bytes: &[u8]) -> Result<(), keyring::Error> {
        let file = self.file()?;
        let _lock = file.lock().map_err(storage)?;
        if self.read_entry(FORMER_DEVICE_KEY_SERVICE, account)?.is_some()
            || self.read_entry(DEVICE_KEY_SERVICE, account)?.is_some()
        {
            return Ok(());
        }
        self.inner.write(DEVICE_KEY_SERVICE, account, bytes)?;
        match self.read_entry(DEVICE_KEY_SERVICE, account)? {
            Some(stored) if stored == bytes => Ok(()),
            _ => Err(failure(Unrecognised)),
        }
    }

    fn read_device_key(&self, account: &str) -> Result<Value, keyring::Error> {
        if let Some(current) = self.read_entry(DEVICE_KEY_SERVICE, account)? {
            return Ok(Some(current));
        }
        let Some(old) = self.read_entry(FORMER_DEVICE_KEY_SERVICE, account)? else {
            return self.read_entry(DEVICE_KEY_SERVICE, account);
        };
        if let Some(current) = self.read_entry(DEVICE_KEY_SERVICE, account)? {
            return Ok(Some(current));
        }
        if let Err(error) = self.inner.write(DEVICE_KEY_SERVICE, account, &old) {
            tracing::warn!(%error, "the device key stays in its old keychain entry");
            return Ok(Some(old));
        }
        match self.read_entry(DEVICE_KEY_SERVICE, account) {
            Ok(Some(current)) if current == old => {
                if let Err(error) = self.inner.delete(FORMER_DEVICE_KEY_SERVICE, account) {
                    tracing::warn!(%error, "the moved device key kept its old keychain entry");
                }
                Ok(Some(old))
            }
            Ok(Some(current)) => Ok(Some(current)),
            Ok(None) => Ok(Some(old)),
            Err(error) => {
                tracing::warn!(%error, "the moved device key could not be read back");
                Ok(Some(old))
            }
        }
    }
}

impl Keychain for SealedKeychain {
    fn read(&self, service: &str, account: &str) -> Result<Value, keyring::Error> {
        if service == DEVICE_KEY_SERVICE {
            return self.read_device_key(account);
        }
        let file = self.file()?;
        match self.establish(&file, Purpose::Read)? {
            Established::Open(key, records) => match held(&key, service, account, &records)? {
                Held::Current(value) => Ok(value),
                Held::Former(value) => {
                    match self.settle(&file, &key, service, account, value.as_deref()) {
                        Ok(settled) => Ok(settled),
                        Err(error) => {
                            tracing::warn!(%error, "a sign-in stays under its former name");
                            Ok(value)
                        }
                    }
                }
                Held::Nothing => self.move_in(&file, &key, service, account),
            },
            Established::Unstorable(error) => {
                tracing::warn!(%error, "sign-ins cannot be sealed yet");
                match (self.read_entry(service, account)?, former_service(service)) {
                    (None, Some(former)) => self.read_entry(&former, account),
                    (found, _) => Ok(found),
                }
            }
        }
    }

    fn write(&self, service: &str, account: &str, bytes: &[u8]) -> Result<(), keyring::Error> {
        if service == DEVICE_KEY_SERVICE {
            return self.create_device_key(account, bytes);
        }
        let file = self.file()?;
        match self.establish(&file, Purpose::Read)? {
            Established::Open(key, _) => {
                self.replace_record(&file, &key, service, account, Some(bytes))
            }
            Established::Unstorable(error) => Err(error),
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), keyring::Error> {
        if service == DEVICE_KEY_SERVICE {
            self.inner.delete(service, account)?;
            return self.inner.delete(FORMER_DEVICE_KEY_SERVICE, account);
        }
        let file = self.file()?;
        match self.establish(&file, Purpose::Read) {
            Ok(Established::Open(key, _)) => {
                self.replace_record(&file, &key, service, account, None)?;
            }
            Ok(Established::Unstorable(error)) => {
                tracing::warn!(%error, "no sealed sign-in to remove");
            }
            Err(error) if platform_reason(&error) == Unopenable => {
                tracing::warn!(%error, "only the old keychain entry can be removed");
            }
            Err(error) => return Err(error),
        }
        self.inner.delete(service, account)?;
        match former_service(service) {
            Some(former) => self.inner.delete(&former, account),
            None => Ok(()),
        }
    }
}

fn unopenable(
    state: &mut State,
    file: &SignInFile,
    purpose: Purpose,
    seen: &[u8],
) -> Result<Option<Established>, keyring::Error> {
    if purpose == Purpose::Read {
        state.unopened = Some((blake3::hash(seen), ASK_GENERATION.load(Ordering::Acquire)));
        return Err(failure(Unopenable));
    }
    let lock = file.lock().map_err(storage)?;
    if lock.read().map_err(storage)?.as_deref() == Some(seen) {
        state.moved_to = Some(lock.move_aside().map_err(storage)?);
    }
    Ok(None)
}

fn key_from(bytes: &[u8]) -> Option<Key> {
    <[u8; KEY_BYTES]>::try_from(bytes).ok().map(Zeroizing::new)
}

fn random<const N: usize>() -> Result<[u8; N], keyring::Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| failure(Unrecognised))?;
    Ok(bytes)
}

fn record_name(service: &str, account: &str) -> Vec<u8> {
    [service.as_bytes(), &[0], account.as_bytes()].concat()
}

fn prefix() -> Vec<u8> {
    [MAGIC.as_slice(), &[FORMAT_VERSION]].concat()
}

fn record_id(key: &Key, name: &[u8]) -> [u8; KEY_BYTES] {
    let names = Zeroizing::new(blake3::derive_key(RECORD_NAME_CONTEXT, key.as_slice()));
    *blake3::keyed_hash(&names, name).as_bytes()
}

fn encrypt(
    key: &Key,
    nonce: [u8; NONCE_BYTES],
    message: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, keyring::Error> {
    XChaCha20Poly1305::new((&**key).into())
        .encrypt(&XNonce::from(nonce), Payload { msg: message, aad })
        .map_err(|_| failure(Unrecognised))
}

fn decrypt(
    key: &Key,
    nonce: [u8; NONCE_BYTES],
    sealed: &[u8],
    aad: &[u8],
) -> Option<Zeroizing<Vec<u8>>> {
    XChaCha20Poly1305::new((&**key).into())
        .decrypt(&XNonce::from(nonce), Payload { msg: sealed, aad })
        .ok()
        .map(Zeroizing::new)
}

fn seal_record(key: &Key, name: &[u8], value: Option<&[u8]>) -> Result<Record, keyring::Error> {
    let plain = Zeroizing::new(match value {
        Some(bytes) => [&[PRESENT][..], bytes].concat(),
        None => vec![ABSENT],
    });
    let nonce = random::<NONCE_BYTES>()?;
    let sealed = encrypt(key, nonce, &plain, &[prefix().as_slice(), name].concat())?;
    Ok(Record { id: record_id(key, name), nonce, sealed })
}

fn find(key: &Key, name: &[u8], records: &[Record]) -> Result<Option<Value>, keyring::Error> {
    let id = record_id(key, name);
    let Some(record) = records.iter().find(|record| record.id == id) else {
        return Ok(None);
    };
    let plain = decrypt(key, record.nonce, &record.sealed, &[prefix().as_slice(), name].concat())
        .ok_or_else(|| failure(Unopenable))?;
    match plain.split_first() {
        Some((&PRESENT, value)) => Ok(Some(Some(value.to_vec()))),
        Some((&ABSENT, [])) => Ok(Some(None)),
        _ => Err(failure(Unopenable)),
    }
}

fn set(
    key: &Key,
    name: &[u8],
    value: Option<&[u8]>,
    records: &mut Vec<Record>,
) -> Result<(), keyring::Error> {
    if value.is_some_and(|bytes| bytes.len() > MAX_VALUE_BYTES) {
        return Err(failure(Unrecognised));
    }
    let record = seal_record(key, name, value)?;
    records.retain(|kept| kept.id != record.id);
    records.push(record);
    Ok(())
}

fn put_current(
    key: &Key,
    service: &str,
    account: &str,
    value: Option<&[u8]>,
    records: &mut Vec<Record>,
) -> Result<(), keyring::Error> {
    set(key, &record_name(service, account), value, records)?;
    match former_service(service) {
        Some(former) => set(key, &record_name(&former, account), None, records),
        None => Ok(()),
    }
}

fn held(
    key: &Key,
    service: &str,
    account: &str,
    records: &[Record],
) -> Result<Held, keyring::Error> {
    let current = find(key, &record_name(service, account), records)?;
    let former = match former_service(service) {
        Some(former) => find(key, &record_name(&former, account), records)?,
        None => None,
    };
    Ok(match (current, former) {
        (Some(None), _) => Held::Current(None),
        (_, Some(Some(newer))) => Held::Former(Some(newer)),
        (Some(kept), _) => Held::Current(kept),
        (None, Some(None)) => Held::Former(None),
        (None, None) => Held::Nothing,
    })
}

fn seal(key: &Key, records: &[Record]) -> Result<Vec<u8>, keyring::Error> {
    let mut body = Vec::new();
    for record in records {
        let length = u32::try_from(record.sealed.len()).map_err(|_| failure(Unrecognised))?;
        body.extend_from_slice(&record.id);
        body.extend_from_slice(&record.nonce);
        body.extend_from_slice(&length.to_le_bytes());
        body.extend_from_slice(&record.sealed);
    }
    let nonce = random::<NONCE_BYTES>()?;
    let tag = encrypt(key, nonce, &[], &[prefix().as_slice(), &body].concat())?;
    let sealed = [prefix().as_slice(), &nonce, &tag, &body].concat();
    if sealed.len() > MAX_SIGN_IN_FILE_BYTES {
        return Err(failure(Unrecognised));
    }
    Ok(sealed)
}

fn is_newer(bytes: &[u8]) -> bool {
    bytes.strip_prefix(MAGIC).and_then(<[u8]>::first).is_some_and(|&found| found > FORMAT_VERSION)
}

fn open(key: &Key, bytes: &[u8]) -> Result<Vec<Record>, Unopened> {
    if is_newer(bytes) {
        return Err(Unopened::Newer);
    }
    parse(key, bytes).ok_or(Unopened::Damaged)
}

fn parse(key: &Key, bytes: &[u8]) -> Option<Vec<Record>> {
    if bytes.len() > MAX_SIGN_IN_FILE_BYTES {
        return None;
    }
    let (head, rest) = bytes.split_at_checked(PREFIX_BYTES)?;
    if head != prefix() {
        return None;
    }
    let (nonce, rest) = rest.split_first_chunk::<NONCE_BYTES>()?;
    let (tag, mut body) = rest.split_first_chunk::<TAG_BYTES>()?;
    decrypt(key, *nonce, tag, &[head, body].concat())?;
    let mut records = Vec::new();
    while !body.is_empty() {
        let (id, rest) = body.split_first_chunk::<KEY_BYTES>()?;
        let (nonce, rest) = rest.split_first_chunk::<NONCE_BYTES>()?;
        let (length, rest) = rest.split_first_chunk::<{ size_of::<u32>() }>()?;
        let length = usize::try_from(u32::from_le_bytes(*length)).ok()?;
        let (sealed, rest) = rest.split_at_checked(length)?;
        if records.len() == MAX_RECORDS {
            return None;
        }
        records.push(Record { id: *id, nonce: *nonce, sealed: sealed.to_vec() });
        body = rest;
    }
    Some(records)
}
