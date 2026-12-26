use sha2::{Digest, Sha256};
use shared_errors::Error;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::UnixStream;

pub const SOCKET_NAME: &str = "gitvane.sock";
pub const CONFIG_NAME: &str = "config.json";
pub const CONFIG_VERSION: u16 = 1;
pub const TOKEN_NAME: &str = "token";
pub const TOKEN_BYTES: usize = 32;
pub const SERVE_LOCAL_ARGUMENT: &str = "--serve-local";
pub const FINISH_SIGNAL: libc::c_int = libc::SIGUSR1;
pub const FINISH_SIGNAL_PROTOCOL: u16 = 61;
pub const RUNTIME_DIRECTORY_ENV: &str = "GITVANE_DAEMON_RUNTIME_DIR";
pub const RUNTIME_BASE_ENV: &str = "GITVANE_DAEMON_RUNTIME_BASE";
pub const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(2);
const RUNTIME_BASE_PREFIX: &str = "gv-";
const RUN_HOST_PREFIX: &str = "gv-run-";
#[cfg(target_os = "macos")]
const RUNTIME_PARENT: &str = "/private/tmp";
#[cfg(not(target_os = "macos"))]
const RUNTIME_PARENT: &str = "/tmp";
pub const RUN_HOST_LOCK_EXTENSION: &str = "lock";
pub const IDLE_CHECKS_BEFORE_EXIT: u32 = 30;
const IDLE_CHECK_INTERVAL: Duration = Duration::from_secs(30);
const FINISH_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const HIDDEN_PREFIX: &str = ".";
const RUN_HOST_NAME_BYTES: usize = 16;
const MAX_DISCOVERY_CANDIDATES: usize = 64;
const RUNTIME_OVERFLOW: &str = "too many daemon runtime directories to discover";
const RUNTIME_UNTRUSTED: &str = "daemon runtime directory is not private";
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_MODE_BITS: u32 = 0o7777;
pub const RUNTIME_INSPECTION_OPERATION: &str = "daemon_runtime_inspection";
const RUNTIME_DISCOVERY: &str = "daemon_runtime_discovery";
const SOCKET_INSPECTION: &str = "daemon_socket_inspection";
pub const SOCKET_CONNECT_OPERATION: &str = "daemon_socket_connect";

#[derive(Debug)]
pub enum RuntimeFault {
    Untrusted,
    Overflow,
    RuntimeIo { operation: &'static str, path: PathBuf, error: std::io::Error },
    SocketIo { operation: &'static str, path: PathBuf, error: std::io::Error },
}

impl RuntimeFault {
    pub fn into_error(self) -> Error {
        match self {
            RuntimeFault::Untrusted => Error::Validation { reason: RUNTIME_UNTRUSTED.to_owned() },
            RuntimeFault::Overflow => Error::Validation { reason: RUNTIME_OVERFLOW.to_owned() },
            RuntimeFault::RuntimeIo { operation, path, error }
            | RuntimeFault::SocketIo { operation, path, error } => {
                Error::Repo { operation, path: Some(path), detail: error.to_string() }
            }
        }
    }
}

pub enum RuntimeBase {
    Absent,
    NotPrivate,
    Candidates { daemons: Vec<PathBuf>, run_hosts: Vec<PathBuf> },
}

pub enum SocketProbe {
    Live(UnixStream),
    Absent,
    TimedOut,
}

pub fn runtime_base() -> PathBuf {
    match std::env::var_os(RUNTIME_BASE_ENV) {
        Some(base) => PathBuf::from(base),
        None => Path::new(RUNTIME_PARENT)
            .join(format!("{RUNTIME_BASE_PREFIX}{}", rustix::process::geteuid().as_raw())),
    }
}

pub fn run_host_directory(common: &Path) -> PathBuf {
    let digest = Sha256::digest(common.as_os_str().as_bytes());
    let name = digest
        .iter()
        .take(RUN_HOST_NAME_BYTES)
        .fold(RUN_HOST_PREFIX.to_owned(), |name, byte| format!("{name}{byte:02x}"));
    runtime_base().join(name)
}

pub fn run_host_companion(runtime: &Path, extension: &str) -> Result<PathBuf, RuntimeFault> {
    let name = runtime.file_name().ok_or(RuntimeFault::Untrusted)?;
    let mut hidden = std::ffi::OsString::from(HIDDEN_PREFIX);
    hidden.push(name);
    hidden.push(HIDDEN_PREFIX);
    hidden.push(extension);
    Ok(runtime.with_file_name(hidden))
}

#[derive(Default)]
pub struct HostLifetime {
    idle_checks: u32,
    finishing: bool,
}

impl HostLifetime {
    pub fn check_interval(&self) -> Duration {
        if self.finishing { FINISH_CHECK_INTERVAL } else { IDLE_CHECK_INTERVAL }
    }

    pub fn finish(&mut self) {
        self.finishing = true;
    }

    pub fn is_finishing(&self) -> bool {
        self.finishing
    }

    pub fn ends(&mut self, connected: bool, working: bool) -> bool {
        if working || connected && !self.finishing {
            self.idle_checks = 0;
            return false;
        }
        self.idle_checks += 1;
        self.finishing || self.idle_checks >= IDLE_CHECKS_BEFORE_EXIT
    }
}

pub fn explicit_runtime(requested: Option<&Path>) -> Option<PathBuf> {
    requested
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os(RUNTIME_DIRECTORY_ENV).map(PathBuf::from))
}

pub fn private_runtime_directory(path: &Path) -> Result<bool, RuntimeFault> {
    if !path.is_absolute() {
        return Err(RuntimeFault::Untrusted);
    }
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(RuntimeFault::RuntimeIo {
                operation: RUNTIME_INSPECTION_OPERATION,
                path: path.to_path_buf(),
                error,
            });
        }
    };
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & PRIVATE_MODE_BITS != PRIVATE_DIRECTORY_MODE
    {
        return Err(RuntimeFault::Untrusted);
    }
    Ok(true)
}

pub fn held_by_local_daemon(runtime: &Path) -> Result<bool, RuntimeFault> {
    let token = runtime.join(TOKEN_NAME);
    let fault = |error| RuntimeFault::RuntimeIo {
        operation: RUNTIME_INSPECTION_OPERATION,
        path: token.clone(),
        error,
    };
    let file = std::fs::File::open(&token).map_err(fault)?;
    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockShared) {
        Ok(()) => Ok(false),
        Err(error) if error == rustix::io::Errno::WOULDBLOCK => Ok(true),
        Err(error) => Err(fault(error.into())),
    }
}

pub fn runtime_candidates(base: &Path) -> Result<RuntimeBase, RuntimeFault> {
    let entries = match std::fs::read_dir(base) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(RuntimeBase::Absent),
        Err(error) => {
            return Err(RuntimeFault::RuntimeIo {
                operation: RUNTIME_DISCOVERY,
                path: base.to_path_buf(),
                error,
            });
        }
    };
    if !private_runtime_directory(base)? {
        return Ok(RuntimeBase::NotPrivate);
    }
    let mut daemons = Vec::new();
    let mut run_hosts = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| RuntimeFault::RuntimeIo {
            operation: RUNTIME_DISCOVERY,
            path: base.to_path_buf(),
            error,
        })?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(RUN_HOST_PREFIX) {
            run_hosts.push(entry.path());
        } else if name.starts_with(RUNTIME_BASE_PREFIX) {
            daemons.push(entry.path());
            if daemons.len() > MAX_DISCOVERY_CANDIDATES {
                return Err(RuntimeFault::Overflow);
            }
        }
    }
    daemons.sort();
    Ok(RuntimeBase::Candidates { daemons, run_hosts })
}

pub fn socket_absent(socket: &Path, error: &std::io::Error) -> Result<bool, RuntimeFault> {
    let listener_gone =
        matches!(error.kind(), ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset);
    if !listener_gone && error.kind() != ErrorKind::NotFound {
        return Ok(false);
    }
    match std::fs::symlink_metadata(socket) {
        Ok(metadata) => Ok(listener_gone && metadata.file_type().is_socket()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(RuntimeFault::SocketIo {
            operation: SOCKET_INSPECTION,
            path: socket.to_path_buf(),
            error,
        }),
    }
}

pub async fn probe_socket(socket: &Path) -> Result<SocketProbe, RuntimeFault> {
    match tokio::time::timeout(DISCOVERY_TIMEOUT, UnixStream::connect(socket)).await {
        Ok(Ok(stream)) => Ok(SocketProbe::Live(stream)),
        Ok(Err(error)) if socket_absent(socket, &error)? => Ok(SocketProbe::Absent),
        Ok(Err(error)) => Err(RuntimeFault::SocketIo {
            operation: SOCKET_CONNECT_OPERATION,
            path: socket.to_path_buf(),
            error,
        }),
        Err(_) => Ok(SocketProbe::TimedOut),
    }
}
