mod sealed;

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use CredentialStoreUnavailableReason::{Slow, Unopenable, Unrecognised};
pub use sealed::{
    DEVICE_KEY_SERVICE, LEGACY_DEVICE_KEY_SERVICE, SIGN_IN_KEY_ACCOUNT, SIGN_IN_KEY_SERVICE,
    SealedKeychain,
};
use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use tokio::sync::watch;

pub const CREDENTIAL_STORE_DEADLINE: Duration = Duration::from_secs(3);
pub const CREDENTIAL_STORE_COOLDOWN: Duration = Duration::from_secs(30);
pub const INITIAL_CREDENTIAL_MUTATION_REVISION: u64 = 0;
const MUTATION_REVISION_ADVANCES: u64 = 2;
const MAX_KEYRING_WORKERS_PER_KEY: usize = 2;
#[cfg(target_os = "macos")]
const MACOS_ITEM_NOT_FOUND: i32 = -25300;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
const DBUS_DAEMON: &str = "org.freedesktop.DBus";
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
const DBUS_DAEMON_PATH: &str = "/org/freedesktop/DBus";
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
const DBUS_NAME_LISTINGS: [&str; 2] = ["ListNames", "ListActivatableNames"];
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
const DBUS_SECRET_SERVICE: &str = "org.freedesktop.secrets";
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
const DBUS_SERVICE_MISSING: [&str; 5] = [
    "org.freedesktop.DBus.Error.ServiceUnknown",
    "org.freedesktop.DBus.Error.NameHasNoOwner",
    "org.freedesktop.DBus.Error.NoServer",
    "org.freedesktop.DBus.Error.FileNotFound",
    "org.freedesktop.DBus.Error.NotSupported",
];
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
const DBUS_SECRET_LOCKED: &str = "org.freedesktop.Secret.Error.IsLocked";
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
const DBUS_ACCESS_DENIED: &str = "org.freedesktop.DBus.Error.AccessDenied";
#[derive(Clone, Copy, PartialEq, Eq)]
enum AccessKind {
    Read,
    FreshRead,
    Mutation,
}

struct Gate {
    generation: u64,
    mutation_revision: u64,
    mutation_pending: bool,
    workers: usize,
    pending: bool,
    deadline_at: Instant,
    reason: CredentialStoreUnavailableReason,
    retry_at: Instant,
    waited: bool,
    cached: Option<Option<Vec<u8>>>,
}

static GATES: OnceLock<Mutex<HashMap<String, Gate>>> = OnceLock::new();
static GATE_SETTLED: Condvar = Condvar::new();
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

pub type CredentialMutationGuard = Arc<dyn Send + Sync>;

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

static SYSTEM_KEYCHAIN: LazyLock<Arc<SealedKeychain>> =
    LazyLock::new(|| Arc::new(SealedKeychain::in_user_data_dir(Arc::new(OsKeychain))));

pub fn system() -> Arc<dyn Keychain> {
    SYSTEM_KEYCHAIN.clone()
}

struct OsKeychain;

impl Keychain for OsKeychain {
    fn read(
        &self,
        service: &str,
        account: &str,
    ) -> std::result::Result<Option<Vec<u8>>, keyring::Error> {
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

    #[cfg(target_os = "macos")]
    fn delete(&self, service: &str, account: &str) -> std::result::Result<(), keyring::Error> {
        match delete_from_user_keychain(service, account) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == MACOS_ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(keyring::Error::PlatformFailure(Box::new(error))),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn delete(&self, service: &str, account: &str) -> std::result::Result<(), keyring::Error> {
        match keyring::Entry::new(service, account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(target_os = "macos")]
fn delete_from_user_keychain(
    service: &str,
    account: &str,
) -> std::result::Result<(), security_framework::base::Error> {
    use security_framework::item::{ItemClass, ItemSearchOptions};
    use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};

    let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User)?;
    ItemSearchOptions::new()
        .keychains(&[keychain])
        .class(ItemClass::generic_password())
        .service(service)
        .account(account)
        .delete()
}

static ANSWERS: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

pub fn answers() -> watch::Receiver<u64> {
    ANSWERS.subscribe()
}

pub fn answer_count() -> u64 {
    *ANSWERS.borrow()
}

pub fn still_waiting() -> Result<bool> {
    let state = gates().lock().map_err(|_| unavailable(Unrecognised))?;
    Ok(state.values().any(|gate| gate.pending && gate.waited))
}

fn unfinished(error: Error) -> Error {
    match error {
        Error::CredentialStoreUnavailable { reason } if reason.is_unanswered() => {
            unavailable(CredentialStoreUnavailableReason::Unfinished)
        }
        other => other,
    }
}

pub fn announce_answer() {
    ANSWERS.send_modify(|answers| *answers += 1);
}

pub fn ask_again() -> Result<()> {
    let mut state = gates().lock().map_err(|_| unavailable(Unrecognised))?;
    let now = Instant::now();
    state.values_mut().for_each(|gate| gate.retry_at = now);
    sealed::ask_again();
    Ok(())
}

fn gates() -> &'static Mutex<HashMap<String, Gate>> {
    GATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn unavailable(reason: CredentialStoreUnavailableReason) -> Error {
    Error::CredentialStoreUnavailable { reason }
}

fn cooldown(reason: CredentialStoreUnavailableReason) -> Duration {
    match reason {
        Slow | Unopenable => Duration::ZERO,
        _ => CREDENTIAL_STORE_COOLDOWN,
    }
}

fn key(service: &str, account: &str) -> String {
    format!("{service}\u{0}{account}")
}

pub fn mutation_revision(service: &str, account: &str) -> Result<Option<u64>> {
    let state = gates().lock().map_err(|_| unavailable(Unrecognised))?;
    match state.get(&key(service, account)) {
        Some(gate) if gate.mutation_pending => Ok(None),
        Some(gate) => Ok(Some(gate.mutation_revision)),
        None => Ok(Some(INITIAL_CREDENTIAL_MUTATION_REVISION)),
    }
}

fn finish_mutation(gate: &mut Gate, kind: AccessKind) -> Result<()> {
    if kind == AccessKind::Mutation {
        let next =
            gate.mutation_revision.checked_add(1).ok_or_else(|| unavailable(Unrecognised))?;
        gate.mutation_revision = next;
        gate.mutation_pending = false;
        gate.cached = None;
    }
    Ok(())
}

fn platform_reason(error: &keyring::Error) -> CredentialStoreUnavailableReason {
    use CredentialStoreUnavailableReason::*;

    let cause = std::error::Error::source(error);
    if let Some(sealed) = cause.and_then(|cause| cause.downcast_ref::<sealed::SealedFailure>()) {
        return sealed.0;
    }
    match cause {
        #[cfg(target_os = "macos")]
        Some(cause) => {
            const USER_CANCELED: i32 = -128;
            const AUTHORIZATION_FAILED: i32 = -25293;
            const INTERACTION_NOT_ALLOWED: i32 = -25308;
            const INTERACTION_REQUIRED: i32 = -25315;
            match cause.downcast_ref::<security_framework::base::Error>().map(|error| error.code())
            {
                Some(USER_CANCELED | AUTHORIZATION_FAILED) => Denied,
                Some(INTERACTION_NOT_ALLOWED) => Locked,
                Some(INTERACTION_REQUIRED) => PromptPending,
                _ => Unrecognised,
            }
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
        Some(cause) => match cause.downcast_ref::<dbus_secret_service::Error>() {
            Some(dbus_secret_service::Error::Locked) => Locked,
            Some(dbus_secret_service::Error::Prompt) => Denied,
            Some(dbus_secret_service::Error::Dbus(error)) => match error.name() {
                Some(name) if DBUS_SERVICE_MISSING.contains(&name) => ServiceMissing,
                Some(DBUS_SECRET_LOCKED) => Locked,
                Some(DBUS_ACCESS_DENIED) => Denied,
                _ => Unrecognised,
            },
            _ => Unrecognised,
        },
        _ => Unrecognised,
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
fn secret_service_listed() -> std::result::Result<bool, dbus::Error> {
    let bus = dbus::blocking::Connection::new_session()?;
    let daemon = bus.with_proxy(DBUS_DAEMON, DBUS_DAEMON_PATH, CREDENTIAL_STORE_DEADLINE);
    for listing in DBUS_NAME_LISTINGS {
        let (names,): (Vec<String>,) = daemon.method_call(DBUS_DAEMON, listing, ())?;
        if names.iter().any(|name| name == DBUS_SECRET_SERVICE) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn refusal_without_asking(
    service: &str,
    account: &str,
) -> Result<Option<CredentialStoreUnavailableReason>> {
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
    match secret_service_absent() {
        Ok(None) => {}
        Ok(Some(_)) => return Ok(Some(CredentialStoreUnavailableReason::ServiceMissing)),
        Err(Error::CredentialStoreUnavailable { .. }) => return Ok(None),
        Err(error) => return Err(error),
    }
    SYSTEM_KEYCHAIN.refusal(service, account).map_err(|error| unavailable(platform_reason(&error)))
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
fn secret_service_absent() -> Result<Option<Vec<u8>>> {
    let kind = AccessKind::FreshRead;
    access(
        DBUS_SECRET_SERVICE,
        "",
        kind,
        CREDENTIAL_STORE_DEADLINE,
        || match secret_service_listed() {
            Ok(listed) => Ok((!listed).then(Vec::new)),
            Err(error) if error.name().is_some_and(|name| DBUS_SERVICE_MISSING.contains(&name)) => {
                Ok(Some(Vec::new()))
            }
            Err(error) => Err(keyring::Error::PlatformFailure(Box::new(error))),
        },
    )
}

pub fn read(service: &str, account: &str) -> Result<Option<Vec<u8>>> {
    read_kind(service, account, AccessKind::Read, system())
}

pub fn sign_in_file_path() -> Result<PathBuf> {
    Ok(store::SignInFile::in_user_data_dir()?.path().to_path_buf())
}

pub fn set_unopened_aside() -> Result<Option<PathBuf>> {
    let sealed = Arc::clone(&SYSTEM_KEYCHAIN);
    let kind = AccessKind::Mutation;
    let moved = access(SIGN_IN_KEY_SERVICE, "", kind, CREDENTIAL_STORE_DEADLINE, move || {
        Ok(sealed.set_unopened_aside()?.map(|path| path.into_os_string().into_vec()))
    })
    .map_err(unfinished)?;
    Ok(moved.map(|bytes| PathBuf::from(OsString::from_vec(bytes))))
}

pub fn read_fresh(service: &str, account: &str) -> Result<Option<Vec<u8>>> {
    read_fresh_with(service, account, system())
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
    access(&service, &account, kind, CREDENTIAL_STORE_DEADLINE, move || {
        keychain.read(&service_for_call, &account_for_call)
    })
}

pub fn write(service: &str, account: &str, bytes: &[u8]) -> Result<()> {
    write_with(service, account, bytes, system())
}

pub fn write_with(
    service: &str,
    account: &str,
    bytes: &[u8],
    keychain: Arc<dyn Keychain>,
) -> Result<()> {
    write_kind(service, account, bytes, keychain, None, CREDENTIAL_STORE_DEADLINE)
}

pub fn write_guarded(
    service: &str,
    account: &str,
    bytes: &[u8],
    guard: CredentialMutationGuard,
) -> Result<()> {
    write_guarded_with(service, account, bytes, system(), guard)
}

pub fn write_guarded_with(
    service: &str,
    account: &str,
    bytes: &[u8],
    keychain: Arc<dyn Keychain>,
    guard: CredentialMutationGuard,
) -> Result<()> {
    write_guarded_with_deadline(service, account, bytes, keychain, guard, CREDENTIAL_STORE_DEADLINE)
}

pub fn write_guarded_with_deadline(
    service: &str,
    account: &str,
    bytes: &[u8],
    keychain: Arc<dyn Keychain>,
    guard: CredentialMutationGuard,
    deadline: Duration,
) -> Result<()> {
    write_kind(service, account, bytes, keychain, Some(guard), deadline)
}

fn write_kind(
    service: &str,
    account: &str,
    bytes: &[u8],
    keychain: Arc<dyn Keychain>,
    guard: Option<CredentialMutationGuard>,
    deadline: Duration,
) -> Result<()> {
    let service_for_call = service.to_owned();
    let account_for_call = account.to_owned();
    let bytes = bytes.to_vec();
    access(service, account, AccessKind::Mutation, deadline, move || {
        let _guard = guard;
        keychain.write(&service_for_call, &account_for_call, &bytes)?;
        Ok(None)
    })
    .map_err(unfinished)?;
    Ok(())
}

pub fn delete(service: &str, account: &str) -> Result<()> {
    delete_with(service, account, system())
}

pub fn delete_with(service: &str, account: &str, keychain: Arc<dyn Keychain>) -> Result<()> {
    delete_kind(service, account, keychain, None)
}

pub fn delete_guarded(service: &str, account: &str, guard: CredentialMutationGuard) -> Result<()> {
    delete_guarded_with(service, account, system(), guard)
}

pub fn delete_guarded_with(
    service: &str,
    account: &str,
    keychain: Arc<dyn Keychain>,
    guard: CredentialMutationGuard,
) -> Result<()> {
    delete_kind(service, account, keychain, Some(guard))
}

fn delete_kind(
    service: &str,
    account: &str,
    keychain: Arc<dyn Keychain>,
    guard: Option<CredentialMutationGuard>,
) -> Result<()> {
    let service_for_call = service.to_owned();
    let account_for_call = account.to_owned();
    access(service, account, AccessKind::Mutation, CREDENTIAL_STORE_DEADLINE, move || {
        let _guard = guard;
        keychain.delete(&service_for_call, &account_for_call)?;
        Ok(None)
    })
    .map_err(unfinished)?;
    Ok(())
}

fn access<F>(
    service: &str,
    account: &str,
    kind: AccessKind,
    deadline: Duration,
    call: F,
) -> Result<Option<Vec<u8>>>
where
    F: FnOnce() -> std::result::Result<Option<Vec<u8>>, keyring::Error> + Send + 'static,
{
    let account_key = key(service, account);
    let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    let give_up_at = Instant::now() + deadline;
    {
        let mut state = gates().lock().map_err(|_| unavailable(Unrecognised))?;
        if kind != AccessKind::Mutation {
            state = GATE_SETTLED
                .wait_timeout_while(state, deadline, |gates| {
                    gates.get(&account_key).is_some_and(|gate| {
                        gate.pending && !gate.mutation_pending && Instant::now() < gate.deadline_at
                    })
                })
                .map_err(|_| unavailable(Unrecognised))?
                .0;
        }
        let (workers, mutation_revision, waited) = if let Some(gate) = state.get_mut(&account_key) {
            if gate.mutation_pending {
                gate.waited = true;
                return Err(unavailable(Slow));
            }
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
                gate.waited |= gate.pending;
                return Err(unavailable(gate.reason));
            }
            (gate.workers, gate.mutation_revision, gate.waited)
        } else {
            (0, INITIAL_CREDENTIAL_MUTATION_REVISION, false)
        };
        let mutation_revision = if kind == AccessKind::Mutation {
            mutation_revision
                .checked_add(MUTATION_REVISION_ADVANCES)
                .ok_or_else(|| unavailable(Unrecognised))?;
            mutation_revision + 1
        } else {
            mutation_revision
        };
        state.insert(
            account_key.clone(),
            Gate {
                generation,
                mutation_revision,
                mutation_pending: kind == AccessKind::Mutation,
                workers: workers + 1,
                pending: true,
                deadline_at: give_up_at,
                reason: Slow,
                retry_at: Instant::now(),
                waited,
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
        let state = gates().lock().map_err(|_| unavailable(Unrecognised));
        match state {
            Ok(mut state) => {
                if let Some(gate) = state.get_mut(&worker_key) {
                    gate.workers -= 1;
                    if let Err(error) = finish_mutation(gate, kind) {
                        drop(sender.send(Err(error)));
                        return;
                    }
                    if gate.generation != generation {
                        return;
                    }
                    gate.pending = false;
                    gate.cached = cached;
                    if let Err(Error::CredentialStoreUnavailable { reason }) = &result {
                        gate.reason = *reason;
                        gate.retry_at = Instant::now() + cooldown(*reason);
                    }
                    drop(sender.send(result));
                    GATE_SETTLED.notify_all();
                    if std::mem::take(&mut gate.waited) {
                        announce_answer();
                    }
                }
            }
            Err(error) => drop(sender.send(Err(error))),
        }
    });
    if worker.is_err() {
        let mut state = gates().lock().map_err(|_| unavailable(Unrecognised))?;
        if let Some(gate) = state.get_mut(&account_key) {
            gate.workers -= 1;
            finish_mutation(gate, kind)?;
            if gate.generation == generation {
                gate.pending = false;
                gate.retry_at = Instant::now();
            }
        }
        GATE_SETTLED.notify_all();
        return Err(unavailable(Unrecognised));
    }
    let answered = match receiver.recv_timeout(give_up_at.saturating_duration_since(Instant::now()))
    {
        Ok(answered) => answered,
        Err(_) => {
            let mut state = gates().lock().map_err(|_| unavailable(Unrecognised))?;
            match receiver.try_recv() {
                Ok(answered) => answered,
                Err(_) => {
                    if let Some(gate) = state.get_mut(&account_key) {
                        gate.waited = true;
                    }
                    return Err(unavailable(Slow));
                }
            }
        }
    };
    let bytes = answered?;
    let mut state = gates().lock().map_err(|_| unavailable(Unrecognised))?;
    if let Some(gate) = state.get_mut(&account_key).filter(|gate| gate.generation == generation) {
        gate.pending = false;
        gate.retry_at = Instant::now();
        gate.cached = None;
    }
    Ok(bytes)
}
