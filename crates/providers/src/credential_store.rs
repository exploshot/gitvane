use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use shared_errors::{CredentialStoreUnavailableReason, Error, Result};

pub const CREDENTIAL_STORE_DEADLINE: Duration = Duration::from_secs(3);
pub const CREDENTIAL_STORE_COOLDOWN: Duration = Duration::from_secs(30);
const MACOS_INTERACTION_NOT_ALLOWED_STATUS: &str = "-25308";
const MACOS_USER_CANCELED_STATUS: &str = "-128";

struct Gate {
    pending: bool,
    reason: CredentialStoreUnavailableReason,
    retry_at: Instant,
}

static GATES: OnceLock<Mutex<HashMap<String, Gate>>> = OnceLock::new();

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
    if message.contains("cancel")
        || message.contains("denied")
        || message.contains(MACOS_USER_CANCELED_STATUS)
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
        CredentialStoreUnavailableReason::Locked
    }
}

pub fn retry_all() -> Result<()> {
    let mut state =
        gates().lock().map_err(|_| unavailable(CredentialStoreUnavailableReason::Locked))?;
    let now = Instant::now();
    for gate in state.values_mut() {
        gate.retry_at = now;
    }
    Ok(())
}

pub fn read(service: &str, account: &str) -> Result<Option<Vec<u8>>> {
    let service = service.to_owned();
    let account = account.to_owned();
    let service_for_call = service.clone();
    let account_for_call = account.clone();
    read_with(&service, &account, move || {
        let entry = keyring::Entry::new(&service_for_call, &account_for_call)?;
        match entry.get_secret() {
            Ok(bytes) => Ok(Some(bytes)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error),
        }
    })
}

pub fn read_with<F>(service: &str, account: &str, call: F) -> Result<Option<Vec<u8>>>
where
    F: FnOnce() -> std::result::Result<Option<Vec<u8>>, keyring::Error> + Send + 'static,
{
    access(service, account, call)
}

pub fn write(service: &str, account: &str, bytes: &[u8]) -> Result<()> {
    let service_for_call = service.to_owned();
    let account_for_call = account.to_owned();
    let bytes = bytes.to_vec();
    access(service, account, move || {
        let entry = keyring::Entry::new(&service_for_call, &account_for_call)?;
        entry.set_secret(&bytes)?;
        Ok(None)
    })?;
    Ok(())
}

pub fn delete(service: &str, account: &str) -> Result<()> {
    let service_for_call = service.to_owned();
    let account_for_call = account.to_owned();
    access(service, account, move || {
        let entry = keyring::Entry::new(&service_for_call, &account_for_call)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error),
        }
    })?;
    Ok(())
}

fn access<F>(service: &str, account: &str, call: F) -> Result<Option<Vec<u8>>>
where
    F: FnOnce() -> std::result::Result<Option<Vec<u8>>, keyring::Error> + Send + 'static,
{
    let account_key = key(service, account);
    {
        let mut state =
            gates().lock().map_err(|_| unavailable(CredentialStoreUnavailableReason::Locked))?;
        if let Some(gate) = state.get(&account_key) {
            if gate.pending || Instant::now() < gate.retry_at {
                return Err(unavailable(gate.reason));
            }
        }
        state.insert(
            account_key.clone(),
            Gate {
                pending: true,
                reason: CredentialStoreUnavailableReason::PromptPending,
                retry_at: Instant::now(),
            },
        );
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    let worker_key = account_key.clone();
    let worker = std::thread::Builder::new().name("credential-store".to_owned()).spawn(move || {
        let result = call().map_err(|error| unavailable(platform_reason(&error)));
        let result = gates()
            .lock()
            .map_err(|_| unavailable(CredentialStoreUnavailableReason::Locked))
            .and_then(|mut state| {
                if let Some(gate) = state.get_mut(&worker_key) {
                    gate.pending = false;
                }
                result
            });
        let _ = sender.send(result);
    });
    if worker.is_err() {
        let mut state =
            gates().lock().map_err(|_| unavailable(CredentialStoreUnavailableReason::Locked))?;
        state.remove(&account_key);
        return Err(unavailable(CredentialStoreUnavailableReason::Locked));
    }
    let result = match receiver.recv_timeout(CREDENTIAL_STORE_DEADLINE) {
        Ok(Ok(bytes)) => {
            let mut state = gates()
                .lock()
                .map_err(|_| unavailable(CredentialStoreUnavailableReason::Locked))?;
            state.remove(&account_key);
            return Ok(bytes);
        }
        Ok(Err(Error::CredentialStoreUnavailable { reason })) => reason,
        Ok(Err(error)) => return Err(error),
        Err(_) => CredentialStoreUnavailableReason::PromptPending,
    };
    let mut state =
        gates().lock().map_err(|_| unavailable(CredentialStoreUnavailableReason::Locked))?;
    if let Some(gate) = state.get_mut(&account_key) {
        gate.reason = result;
        gate.retry_at = Instant::now() + CREDENTIAL_STORE_COOLDOWN;
    }
    Err(unavailable(result))
}
