use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use super::Options;
use crate::git_config_credentials::APPROVE_ACTION;

const SOCKET_OPTION: &str = "socket";
const TIMEOUT_OPTION: &str = "timeout";
pub(super) const OPTIONS: &[&str] = &[SOCKET_OPTION, TIMEOUT_OPTION];
const DEFAULT_TIMEOUT_SECONDS: i32 = 900;
const UNITS: [(char, i32); 3] = [('k', 1 << 10), ('m', 1 << 20), ('g', 1 << 30)];
const HOME: &str = "HOME";
const HOME_DIRECTORY: &str = ".git-credential-cache";
const HOME_SOCKET: &str = "socket";
const CACHE_HOME: &str = "XDG_CACHE_HOME";
const CACHE_BENEATH_HOME: &str = ".cache";
const CACHE_SOCKET: &str = "git/credential/socket";
const ANSWER_WAIT: Duration = Duration::from_secs(5);
const MAX_ANSWER_BYTES: u64 = 64 * 1024;

pub(super) fn run(
    options: Options,
    action: &str,
    credential: &[u8],
    timeout: Option<Duration>,
) -> io::Result<Vec<u8>> {
    let mut socket = default_socket();
    let mut kept_seconds = DEFAULT_TIMEOUT_SECONDS;
    for (option, value) in options {
        if option == SOCKET_OPTION {
            socket = Some(PathBuf::from(value));
        } else {
            kept_seconds = seconds(&value).ok_or(ErrorKind::InvalidInput)?;
        }
    }
    let socket = socket.filter(|socket| socket.is_absolute()).ok_or(ErrorKind::InvalidInput)?;
    let mut daemon = match UnixStream::connect(socket) {
        Ok(daemon) => daemon,
        Err(error)
            if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
        {
            return match action {
                APPROVE_ACTION => Err(ErrorKind::NotConnected.into()),
                _ => Ok(Vec::new()),
            };
        }
        Err(error) => return Err(error),
    };
    let wait = timeout.map_or(ANSWER_WAIT, |timeout| timeout.min(ANSWER_WAIT));
    daemon.set_read_timeout(Some(wait))?;
    daemon.set_write_timeout(Some(wait))?;
    daemon.write_all(format!("action={action}\ntimeout={kept_seconds}\n").as_bytes())?;
    daemon.write_all(credential)?;
    daemon.shutdown(Shutdown::Write)?;
    let mut answer = Vec::new();
    daemon.take(MAX_ANSWER_BYTES).read_to_end(&mut answer)?;
    Ok(answer)
}

fn default_socket() -> Option<PathBuf> {
    let directory = |variable: &str| {
        std::env::var_os(variable).filter(|value: &OsString| !value.is_empty()).map(PathBuf::from)
    };
    let home = directory(HOME);
    let own = home.as_ref().map(|home| home.join(HOME_DIRECTORY)).filter(|own| own.is_dir());
    own.map(|own| own.join(HOME_SOCKET)).or_else(|| {
        directory(CACHE_HOME)
            .or_else(|| home.map(|home| home.join(CACHE_BENEATH_HOME)))
            .map(|cache| cache.join(CACHE_SOCKET))
    })
}

fn seconds(value: &OsStr) -> Option<i32> {
    let value = value.to_str()?.to_ascii_lowercase();
    for (unit, factor) in UNITS {
        if let Some(count) = value.strip_suffix(unit) {
            return count.parse::<i32>().ok()?.checked_mul(factor);
        }
    }
    value.parse().ok()
}
