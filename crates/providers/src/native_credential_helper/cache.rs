use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use super::Options;
use super::credential::Credential;
use crate::git_config_credentials::{APPROVE_ACTION, FILL_ACTION, REJECT_ACTION};

const SOCKET_OPTION: &str = "socket";
const TIMEOUT_OPTION: &str = "timeout";
pub(super) const OPTIONS: &[&str] = &[SOCKET_OPTION, TIMEOUT_OPTION];
const DEFAULT_TIMEOUT_SECONDS: i32 = 900;
const UNITS: [(char, i32); 3] = [('k', 1 << 10), ('m', 1 << 20), ('g', 1 << 30)];
const SWEEP_INTERVAL: Duration = Duration::from_secs(1);

struct Kept {
    socket: Option<OsString>,
    until: Instant,
    until_clock: SystemTime,
    credential: Credential,
}

impl Kept {
    fn is_alive(&self) -> bool {
        Instant::now() < self.until && SystemTime::now() < self.until_clock
    }
}

struct Memory {
    kept: Vec<Kept>,
    is_swept: bool,
}

static MEMORY: Mutex<Memory> = Mutex::new(Memory { kept: Vec::new(), is_swept: false });

pub(super) fn run(options: Options, action: &str, credential: Credential) -> io::Result<Vec<u8>> {
    let mut socket = None;
    let mut timeout = DEFAULT_TIMEOUT_SECONDS;
    for (option, value) in options {
        if option == SOCKET_OPTION {
            socket = Some(value);
        } else {
            timeout = seconds(&value).ok_or(ErrorKind::InvalidInput)?;
        }
    }
    let mut memory = memory()?;
    memory.kept.retain(Kept::is_alive);
    match action {
        FILL_ACTION => {
            let mut kept = memory.kept.iter().filter(|kept| kept.socket == socket);
            if let Some(found) = kept.find(|kept| kept.credential.serves(&credential)) {
                return Ok(found.credential.answer());
            }
        }
        APPROVE_ACTION if credential.is_complete() => {
            memory
                .kept
                .retain(|kept| kept.socket != socket || !kept.credential.serves(&credential));
            if timeout > 0 {
                if !memory.is_swept {
                    std::thread::Builder::new().spawn(sweep)?;
                    memory.is_swept = true;
                }
                let timeout = Duration::from_secs(timeout.unsigned_abs().into());
                memory.kept.push(Kept {
                    socket,
                    until: Instant::now() + timeout,
                    until_clock: SystemTime::now() + timeout,
                    credential,
                });
            }
        }
        APPROVE_ACTION => {}
        REJECT_ACTION => memory
            .kept
            .retain(|kept| kept.socket != socket || !kept.credential.is_refused_by(&credential)),
        _ => return Err(ErrorKind::InvalidInput.into()),
    }
    Ok(Vec::new())
}

fn sweep() -> io::Result<()> {
    loop {
        std::thread::sleep(SWEEP_INTERVAL);
        let mut memory = memory()?;
        memory.kept.retain(Kept::is_alive);
        if memory.kept.is_empty() {
            memory.is_swept = false;
            return Ok(());
        }
    }
}

fn memory() -> io::Result<MutexGuard<'static, Memory>> {
    MEMORY.lock().map_err(|_| ErrorKind::Other.into())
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
