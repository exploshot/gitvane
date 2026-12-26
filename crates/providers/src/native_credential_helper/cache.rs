use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::Options;
use super::credential::Credential;
use crate::git_config_credentials::{APPROVE_ACTION, FILL_ACTION, REJECT_ACTION};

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
const MAX_ANSWER_BYTES: usize = 64 * 1024;
const ANSWER_CHUNK_BYTES: usize = 4 * 1024;
const OTHERS_WRITE: u32 = 0o022;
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

pub(super) fn run(
    options: Options,
    action: &str,
    input: &[u8],
    credential: Credential,
    timeout: Option<Duration>,
) -> io::Result<Vec<u8>> {
    let mut socket = None;
    let mut kept_seconds = DEFAULT_TIMEOUT_SECONDS;
    for (option, value) in options {
        if option == SOCKET_OPTION {
            socket = Some(value);
        } else {
            kept_seconds = seconds(&value).ok_or(ErrorKind::InvalidInput)?;
        }
    }
    let path = socket.as_ref().map(PathBuf::from).or_else(default_socket);
    if action == REJECT_ACTION {
        forget(socket.as_deref(), &credential)?;
    }
    let Some(daemon) = path.map(|path| connect(&path)).transpose()?.flatten() else {
        return remember(socket, action, credential, kept_seconds);
    };
    let wait = timeout.map_or(ANSWER_WAIT, |timeout| timeout.min(ANSWER_WAIT));
    let deadline = Instant::now() + wait;
    daemon.set_write_timeout(Some(wait))?;
    let mut sender = &daemon;
    sender.write_all(format!("action={action}\ntimeout={kept_seconds}\n").as_bytes())?;
    sender.write_all(input)?;
    daemon.shutdown(Shutdown::Write)?;
    read_answer(&daemon, deadline)
}

fn connect(socket: &Path) -> io::Result<Option<UnixStream>> {
    if !socket.is_absolute() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let folder = socket.parent().ok_or(ErrorKind::InvalidInput)?;
    let connected = std::fs::metadata(socket).and_then(|found| {
        let folder = std::fs::metadata(folder)?;
        let person = rustix::process::geteuid().as_raw();
        if found.uid() != person || folder.uid() != person || folder.mode() & OTHERS_WRITE != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        UnixStream::connect(socket)
    });
    match connected {
        Ok(daemon) => Ok(Some(daemon)),
        Err(error)
            if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn read_answer(mut daemon: &UnixStream, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut answer = Vec::new();
    let mut chunk = [0; ANSWER_CHUNK_BYTES];
    loop {
        let left = deadline.checked_duration_since(Instant::now()).ok_or(ErrorKind::TimedOut)?;
        let left = Timespec::try_from(left).map_err(|_| ErrorKind::InvalidInput)?;
        match poll(&mut [PollFd::new(daemon, PollFlags::IN)], Some(&left)) {
            Ok(0) => return Err(ErrorKind::TimedOut.into()),
            Ok(_) => {}
            Err(error) if error == rustix::io::Errno::INTR => continue,
            Err(error) => return Err(error.into()),
        }
        let read = daemon.read(&mut chunk)?;
        if read == 0 {
            return Ok(answer);
        }
        answer.extend_from_slice(&chunk[..read]);
        if answer.len() > MAX_ANSWER_BYTES {
            return Err(ErrorKind::InvalidData.into());
        }
    }
}

fn forget(socket: Option<&OsStr>, credential: &Credential) -> io::Result<()> {
    memory()?.kept.retain(|kept| {
        kept.socket.as_deref() != socket || !kept.credential.is_refused_by(credential)
    });
    Ok(())
}

fn remember(
    socket: Option<OsString>,
    action: &str,
    credential: Credential,
    seconds: i32,
) -> io::Result<Vec<u8>> {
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
            if seconds > 0 {
                if !memory.is_swept {
                    std::thread::Builder::new().spawn(sweep)?;
                    memory.is_swept = true;
                }
                let timeout = Duration::from_secs(seconds.unsigned_abs().into());
                memory.kept.push(Kept {
                    socket,
                    until: Instant::now() + timeout,
                    until_clock: SystemTime::now() + timeout,
                    credential,
                });
            }
        }
        APPROVE_ACTION | REJECT_ACTION => {}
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
