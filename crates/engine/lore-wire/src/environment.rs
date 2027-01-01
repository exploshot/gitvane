use std::ffi::OsString;
use std::path::Path;

use shared_errors::{LoreRefusal, Result};

use crate::refused;

const USE_SERVICE: &str = "LORE_USE_SERVICE";
const NO_SERVICE: &str = "0";
const SIGN_IN_STORE: (&str, &str) = ("LORE_AUTH_STORE", "fallback");
const SERVICE_SOCKET: (&str, &str) = ("LORE_SERVICE_SOCKET", "gitvane-none");
const PRIVATE_FOLDERS: [(&str, &str); 4] =
    [("LORE_AUTH_PATH", "auth"), ("LORE_GLOBAL_PATH", "global"), ("HOME", "home"), ("TMPDIR", "")];

pub fn environment(private: &Path) -> Vec<(&'static str, OsString)> {
    let folders = PRIVATE_FOLDERS
        .into_iter()
        .map(|(name, folder)| (name, private.join(folder).into_os_string()));
    let (socket, unused) = SERVICE_SOCKET;
    let (store, in_files) = SIGN_IN_STORE;
    folders
        .chain([
            (USE_SERVICE, NO_SERVICE.into()),
            (socket, unused.into()),
            (store, in_files.into()),
        ])
        .collect()
}

pub fn require_environment() -> Result<()> {
    let without_service = std::env::var_os(USE_SERVICE).is_some_and(|value| value == NO_SERVICE);
    let private = PRIVATE_FOLDERS.iter().all(|(name, _)| std::env::var_os(name).is_some());
    if without_service && private && std::env::var_os(SERVICE_SOCKET.0).is_some() {
        return Ok(());
    }
    Err(refused(LoreRefusal::HelperUnavailable, "only GitVane starts this program"))
}
