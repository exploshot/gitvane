use shared_errors::{Error, Result};

pub const SERVER_CONNECT_TIMEOUT_MILLISECONDS: i32 = 30_000;
pub const SERVER_TIMEOUT_MILLISECONDS: i32 = 60_000;
const CONFIGURE_NETWORK_TIMEOUTS: &str = "configure_network_timeouts";

/// # Safety
/// Writes libgit2 globals; call once, before any thread is spawned.
pub unsafe fn configure_network_timeouts() -> Result<()> {
    git2::opts::set_server_connect_timeout_in_milliseconds(SERVER_CONNECT_TIMEOUT_MILLISECONDS)
        .map_err(timeout_error)?;
    git2::opts::set_server_timeout_in_milliseconds(SERVER_TIMEOUT_MILLISECONDS)
        .map_err(timeout_error)
}

fn timeout_error(err: git2::Error) -> Error {
    Error::Git { operation: CONFIGURE_NETWORK_TIMEOUTS, detail: err.message().to_owned() }
}
