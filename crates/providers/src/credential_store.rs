use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use shared_errors::{CredentialStoreUnavailableReason, Error, Result};

pub const CREDENTIAL_STORE_DEADLINE: Duration = Duration::from_secs(3);
pub const CREDENTIAL_STORE_COOLDOWN: Duration = Duration::from_secs(30);
const MAX_KEYRING_WORKERS_PER_KEY: usize = 2;
const MACOS_INTERACTION_NOT_ALLOWED_STATUS: &str = "-25308";
const MACOS_USER_CANCELED_STATUS: &str = "-128";
const SERVICE_MISSING_MARKERS: [&str; 8] = [
    "serviceunknown",
    "not provided by any .service",
    "namehasnoowner",
    "noserver",
    "no secret service provider or dbus session found",
    "no dbus session or secret service provider found",
    "failed to connect to socket",
    "unable to autolaunch",
];
const PROMPT_DISMISSED_MARKERS: [&str; 2] = ["prompt dismissed", "prompt was dismissed"];
#[cfg(feature = "test-support")]
const TEST_STORE_MODE: &str = "GITVANE_TEST_CREDENTIAL_STORE";
#[cfg(feature = "test-support")]
const TEST_STORE_UNAVAILABLE: &str = "unavailable";
#[cfg(feature = "test-support")]
const TEST_STORE_AVAILABLE: &str = "available";
#[cfg(feature = "test-support")]
const TEST_STORE_CREDENTIAL: &[u8] = b"test@example.com\ntest-token";

#[derive(Clone, Copy, PartialEq, Eq)]
enum AccessKind {
    Read,
    FreshRead,
    Mutation,
}

struct Gate {
    generation: u64,
    workers: usize,
    pending: bool,
    deadline_at: Instant,
    reason: CredentialStoreUnavailableReason,
    retry_at: Instant,
    cached: Option<Option<Vec<u8>>>,
}

static GATES: OnceLock<Mutex<HashMap<String, Gate>>> = OnceLock::new();
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

pub trait Keychain: Send + Sync {
    fn read(
        &self,
        service: &str,
        account: &str,
    ) -> std::result::Result<Option<Vec<u8>>, keyring::Error>;
    fn write(
        &self,
        service: &str,
        account: &str,
        bytes: &[u8],
    ) -> std::result::Result<(), keyring::Error>;
    fn delete(&self, service: &str, account: &str) -> std::result::Result<(), keyring::Error>;
}

pub struct SystemKeychain;

impl Keychain for SystemKeychain {
    fn read(
        &self,
        service: &str,
        account: &str,
    ) -> std::result::Result<Option<Vec<u8>>, keyring::Error> {
        #[cfg(feature = "test-support")]
        match std::env::var(TEST_STORE_MODE) {
            Ok(mode) if mode == TEST_STORE_UNAVAILABLE => return Err(keyring::Error::NoEntry),
            Ok(mode) if mode == TEST_STORE_AVAILABLE => {
                return Ok(Some(TEST_STORE_CREDENTIAL.to_vec()));
            }
            Ok(_) => return Err(keyring::Error::NoEntry),
            Err(std::env::VarError::NotPresent) => {}
            Err(_) => return Err(keyring::Error::NoEntry),
        }
        let entry = keyring::Entry::new(service, account)?;
        match entry.get_secret() {
            Ok(bytes) => Ok(Some(bytes)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn write(
        &self,
        service: &str,
        account: &str,
        bytes: &[u8],
    ) -> std::result::Result<(), keyring::Error> {
        keyring::Entry::new(service, account)?.set_secret(bytes)
    }

    fn delete(&self, service: &str, account: &str) -> std::result::Result<(), keyring::Error> {
        match keyring::Entry::new(service, account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

fn gates() -> &'static Mutex<HashMap<String, Gate>> {
    GATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn unavailable(reason: CredentialStoreUnavailableReason) -> Error {
    Error::CredentialStoreUnavailable { reason }
}

fn key(service: &str, account: &str) -> String {
    format!("{service}\u{0}{account}")
}

fn platform_reason(error: &keyring::Error) -> CredentialStoreUnavailableReason {
    let message = error.to_string().to_ascii_lowercase();
    if SERVICE_MISSING_MARKERS.iter().any(|marker| message.contains(marker)) {
        CredentialStoreUnavailableReason::ServiceMissing
    } else if message.contains("cancel")
        || message.contains("denied")
        || message.contains(MACOS_USER_CANCELED_STATUS)
        || PROMPT_DISMISSED_MARKERS.iter().any(|marker| message.contains(marker))
    {
        CredentialStoreUnavailableReason::Denied
    } else if message.contains("not allowed")
        || message.contains("locked")
        || message.contains(MACOS_INTERACTION_NOT_ALLOWED_STATUS)
    {
        CredentialStoreUnavailableReason::Locked
    } else if message.contains("interaction") || message.contains("approval") {
        CredentialStoreUnavailableReason::PromptPending
    } else {
        CredentialStoreUnavailableReason::Unrecognised
    }
}

pub fn retry_all() -> Result<()> {
    let mut state =
        gates().lock().map_err(|_| unavailable(CredentialStoreUnavailableReason::Unrecognised))?;
    let now = Instant::now();
    for gate in state.values_mut() {
        gate.retry_at = now;
        if gate.pending && now >= gate.deadline_at {
            gate.pending = false;
            gate.generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

pub fn read(service: &str, account: &str) -> Result<Option<Vec<u8>>> {
    read_kind(service, account, AccessKind::Read, Arc::new(SystemKeychain))
}

pub fn read_fresh(service: &str, account: &str) -> Result<Option<Vec<u8>>> {
    read_fresh_with(service, account, Arc::new(SystemKeychain))
}

pub fn read_fresh_with(
    service: &str,
    account: &str,
    keychain: Arc<dyn Keychain>,
) -> Result<Option<Vec<u8>>> {
    read_kind(service, account, AccessKind::FreshRead, keychain)
}

fn read_kind(
    service: &str,
    account: &str,
    kind: AccessKind,
    keychain: Arc<dyn Keychain>,
) -> Result<Option<Vec<u8>>> {
    let service = service.to_owned();
    let account = account.to_owned();
    let service_for_call = service.clone();
    let account_for_call = account.clone();
    access(&service, &account, kind, move || keychain.read(&service_for_call, &account_for_call))
}

pub fn read_with<F>(service: &str, account: &str, call: F) -> Result<Option<Vec<u8>>>
where
    F: FnOnce() -> std::result::Result<Option<Vec<u8>>, keyring::Error> + Send + 'static,
{
    access(service, account, AccessKind::Read, call)
}

pub fn write(service: &str, account: &str, bytes: &[u8]) -> Result<()> {
    write_with(service, account, bytes, Arc::new(SystemKeychain))
}

pub fn write_with(
    service: &str,
    account: &str,
    bytes: &[u8],
    keychain: Arc<dyn Keychain>,
) -> Result<()> {
    let service_for_call = service.to_owned();
    let account_for_call = account.to_owned();
    let bytes = bytes.to_vec();
    access(service, account, AccessKind::Mutation, move || {
        keychain.write(&service_for_call, &account_for_call, &bytes)?;
        Ok(None)
    })?;
    Ok(())
}

pub fn delete(service: &str, account: &str) -> Result<()> {
    delete_with(service, account, Arc::new(SystemKeychain))
}

pub fn delete_with(service: &str, account: &str, keychain: Arc<dyn Keychain>) -> Result<()> {
    let service_for_call = service.to_owned();
    let account_for_call = account.to_owned();
    access(service, account, AccessKind::Mutation, move || {
        keychain.delete(&service_for_call, &account_for_call)?;
        Ok(None)
    })?;
    Ok(())
}

fn access<F>(service: &str, account: &str, kind: AccessKind, call: F) -> Result<Option<Vec<u8>>>
where
    F: FnOnce() -> std::result::Result<Option<Vec<u8>>, keyring::Error> + Send + 'static,
{
    let account_key = key(service, account);
    let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    {
        let mut state = gates()
            .lock()
            .map_err(|_| unavailable(CredentialStoreUnavailableReason::Unrecognised))?;
        let workers = if let Some(gate) = state.get_mut(&account_key) {
            if kind == AccessKind::Mutation {
                gate.cached = None;
            } else if kind == AccessKind::Read
                && let Some(bytes) = gate.cached.take()
            {
                return Ok(bytes);
            }
            if gate.pending
                || Instant::now() < gate.retry_at
                || gate.workers >= MAX_KEYRING_WORKERS_PER_KEY
            {
                return Err(unavailable(gate.reason));
            }
            gate.workers
        } else {
            0
        };
        state.insert(
            account_key.clone(),
            Gate {
                generation,
                workers: workers + 1,
                pending: true,
                deadline_at: Instant::now() + CREDENTIAL_STORE_DEADLINE,
                reason: CredentialStoreUnavailableReason::PromptPending,
                retry_at: Instant::now(),
                cached: None,
            },
        );
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    let worker_key = account_key.clone();
    let worker = std::thread::Builder::new().name("credential-store".to_owned()).spawn(move || {
        let result = call().map_err(|error| unavailable(platform_reason(&error)));
        let cached = if kind == AccessKind::Read {
            match &result {
                Ok(bytes) => Some(bytes.clone()),
                Err(_) => None,
            }
        } else {
            None
        };
        let state =
            gates().lock().map_err(|_| unavailable(CredentialStoreUnavailableReason::Unrecognised));
        match state {
            Ok(mut state) => {
                if let Some(gate) = state.get_mut(&worker_key) {
                    gate.workers -= 1;
                    if gate.generation != generation {
                        return;
                    }
                    gate.pending = false;
                    gate.cached = cached;
                    drop(sender.send(result));
                }
            }
            Err(error) => drop(sender.send(Err(error))),
        }
    });
    if worker.is_err() {
        let mut state = gates()
            .lock()
            .map_err(|_| unavailable(CredentialStoreUnavailableReason::Unrecognised))?;
        if let Some(gate) = state.get_mut(&account_key).filter(|gate| gate.generation == generation)
        {
            gate.workers -= 1;
            gate.pending = false;
            gate.retry_at = Instant::now();
        }
        return Err(unavailable(CredentialStoreUnavailableReason::Unrecognised));
    }
    let result = match receiver.recv_timeout(CREDENTIAL_STORE_DEADLINE) {
        Ok(Ok(bytes)) => {
            let mut state = gates()
                .lock()
                .map_err(|_| unavailable(CredentialStoreUnavailableReason::Unrecognised))?;
            if let Some(gate) =
                state.get_mut(&account_key).filter(|gate| gate.generation == generation)
            {
                gate.pending = false;
                gate.retry_at = Instant::now();
                gate.cached = None;
            }
            return Ok(bytes);
        }
        Ok(Err(Error::CredentialStoreUnavailable { reason })) => reason,
        Ok(Err(error)) => return Err(error),
        Err(_) => {
            drop(receiver);
            CredentialStoreUnavailableReason::PromptPending
        }
    };
    let mut state =
        gates().lock().map_err(|_| unavailable(CredentialStoreUnavailableReason::Unrecognised))?;
    if let Some(gate) = state.get_mut(&account_key).filter(|gate| gate.generation == generation) {
        gate.reason = result;
        gate.retry_at = Instant::now() + CREDENTIAL_STORE_COOLDOWN;
    }
    Err(unavailable(result))
}
