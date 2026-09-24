use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::Error;
use shared_types::LocalRepositoryIdentity;
use tauri::{Manager, Window};

use crate::error::IpcError;

pub(crate) const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
pub(crate) const STORE_UNAVAILABLE: &str = "local pull request store is not registered";
pub(crate) const CLOCK_UNREPRESENTABLE: &str =
    "local pull request projection timestamp is unavailable";

pub(crate) fn repository_path_str(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_owned() })
}

pub(crate) fn repository_identity(path: &Path) -> Result<(&str, LocalRepositoryIdentity), Error> {
    let path = repository_path_str(path)?;
    Ok((path, LocalRepositoryIdentity::new(path)))
}

pub(crate) fn store(window: &Window) -> Result<Arc<store::SqlStore>, IpcError> {
    store_with_reason(window, STORE_UNAVAILABLE)
}

pub(crate) fn store_with_reason(
    window: &Window,
    reason: &'static str,
) -> Result<Arc<store::SqlStore>, IpcError> {
    window
        .try_state::<Arc<store::SqlStore>>()
        .map(|state| Arc::clone(state.inner()))
        .ok_or_else(|| Error::Ipc { detail: reason.to_owned() }.into())
}

pub(crate) fn unix_timestamp_secs(reason: &'static str) -> Result<i64, Error> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: reason.to_owned() })?
        .as_secs();
    i64::try_from(seconds).map_err(|_| Error::Validation { reason: reason.to_owned() })
}

#[cfg(test)]
#[path = "../tests/unit/local_command_support.rs"]
mod tests;
