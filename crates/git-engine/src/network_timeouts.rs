use shared_errors::{Error, Result};

pub const SERVER_CONNECT_TIMEOUT_MILLISECONDS: i32 = 30_000;
pub const SERVER_TIMEOUT_MILLISECONDS: i32 = 60_000;
pub const MAX_SERVER_TIMEOUT_MILLISECONDS: i32 = 1_800_000;
pub const CONNECT_TIMEOUT_ENV: &str = "GITVANE_GIT_CONNECT_TIMEOUT_MS";
pub const SERVER_TIMEOUT_ENV: &str = "GITVANE_GIT_SERVER_TIMEOUT_MS";
const INVALID_TIMEOUT: &str =
    "Git network timeout must be a positive millisecond value within the supported limit";
const TIMEOUT_CONFIGURATION_FAILED: &str = "Git network timeout configuration failed";
const _: () = assert!(SERVER_TIMEOUT_MILLISECONDS <= MAX_SERVER_TIMEOUT_MILLISECONDS);
const _: () = assert!(SERVER_CONNECT_TIMEOUT_MILLISECONDS <= MAX_SERVER_TIMEOUT_MILLISECONDS);

#[derive(Debug, PartialEq, Eq)]
pub struct NetworkTimeouts {
    pub connect_milliseconds: i32,
    pub server_milliseconds: i32,
}

impl NetworkTimeouts {
    pub fn from_overrides(connect: Option<&str>, server: Option<&str>) -> Result<Self> {
        Ok(Self {
            connect_milliseconds: timeout(connect, SERVER_CONNECT_TIMEOUT_MILLISECONDS)?,
            server_milliseconds: timeout(server, SERVER_TIMEOUT_MILLISECONDS)?,
        })
    }
}

fn timeout(value: Option<&str>, default: i32) -> Result<i32> {
    let Some(value) = value else { return Ok(default) };
    let parsed: i32 = value.parse().map_err(|_| invalid_timeout())?;
    if parsed <= 0 || parsed > MAX_SERVER_TIMEOUT_MILLISECONDS {
        return Err(invalid_timeout());
    }
    Ok(parsed)
}

fn invalid_timeout() -> Error {
    Error::Validation { reason: INVALID_TIMEOUT.to_owned() }
}

fn environment(name: &str) -> Result<Option<String>> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(invalid_timeout()),
    }
}

#[doc = "# Safety"]
#[doc = "Writes libgit2 globals; call once before any thread is spawned."]
pub unsafe fn configure_network_timeouts() -> Result<()> {
    let connect = environment(CONNECT_TIMEOUT_ENV)?;
    let server = environment(SERVER_TIMEOUT_ENV)?;
    let timeouts = NetworkTimeouts::from_overrides(connect.as_deref(), server.as_deref())?;
    unsafe {
        git2::opts::set_server_connect_timeout_in_milliseconds(timeouts.connect_milliseconds)
    }
    .map_err(|_| Error::Validation { reason: TIMEOUT_CONFIGURATION_FAILED.to_owned() })?;
    unsafe { git2::opts::set_server_timeout_in_milliseconds(timeouts.server_milliseconds) }
        .map_err(|_| Error::Validation { reason: TIMEOUT_CONFIGURATION_FAILED.to_owned() })
}
