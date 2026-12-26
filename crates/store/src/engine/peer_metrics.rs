use std::{
    fs::{self, DirBuilder, File},
    io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::Duration,
};

use rustix::{
    fs::{FlockOperation, OFlags, flock},
    io::Errno,
};
use shared_errors::Error;
use shared_types::text_safety::is_bidi_control;

use super::metrics::{MetricsSnapshot, PeerMetrics};
use crate::{
    error::{store_err, store_failure},
    sidecar_lock::{file_still_at_path, open_private_file_or_gone},
};

const PEER_DIRECTORY_EXTENSION: &str = "peers";
const PEER_FILE_EXTENSION: &str = "json";
const PEER_STAGING_EXTENSION: &str = "tmp";
const PEER_LOCK_EXTENSION: &str = "lock";
const PEER_DIRECTORY_MODE: u32 = 0o700;
const PEER_SUBJECT: &str = "engine_peer_metrics";
const MAX_SELF_LOCK_ATTEMPTS: u32 = 16;
const SELF_LOCK_CONTENDED: &str = "peer lock path kept changing under this process";
const PROCESS_WORD: &str = "process";
const HOLDER_RECHECK_PAUSE: Duration = Duration::from_millis(5);

static PUBLISHING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone)]
pub struct PeerDirectory(PathBuf);

#[derive(Debug)]
pub(super) struct PeerEnrollment {
    directory: PeerDirectory,
    pub(super) announced: Result<(), Error>,
    lock: Option<File>,
}

impl PeerEnrollment {
    pub(super) fn publish(&self, snapshot: &MetricsSnapshot) -> Result<(), Error> {
        if self.lock.is_some() { self.directory.publish(snapshot) } else { Ok(()) }
    }

    pub(super) fn retire(&self) -> Result<(), Error> {
        if self.lock.is_some() { self.directory.retire() } else { Ok(()) }
    }
}

impl PeerDirectory {
    pub fn beside(engine_path: &Path) -> Self {
        Self(engine_path.with_extension(PEER_DIRECTORY_EXTENSION))
    }

    pub(super) fn enroll(&self, initial: &MetricsSnapshot) -> PeerEnrollment {
        match self.create_directory().and_then(|()| self.lock_self()) {
            Ok(lock) => {
                let announced = self.publish(initial).and_then(|()| self.sweep().map(drop));
                PeerEnrollment { directory: self.clone(), announced, lock: Some(lock) }
            }
            Err(error) => {
                PeerEnrollment { directory: self.clone(), announced: Err(error), lock: None }
            }
        }
    }

    fn lock_self(&self) -> Result<File, Error> {
        let path = self.file(PEER_LOCK_EXTENSION);
        for _ in 0..MAX_SELF_LOCK_ATTEMPTS {
            let Some(file) =
                open_private_file_or_gone(&path, OFlags::empty(), "lock", PEER_SUBJECT)?
            else {
                continue;
            };
            flock(&file, FlockOperation::LockShared).map_err(store_err("lock", PEER_SUBJECT))?;
            if file_still_at_path(&file, &path, "lock", PEER_SUBJECT)? {
                return Ok(file);
            }
        }
        Err(store_failure("lock", PEER_SUBJECT, SELF_LOCK_CONTENDED))
    }

    fn create_directory(&self) -> Result<(), Error> {
        DirBuilder::new()
            .recursive(true)
            .mode(PEER_DIRECTORY_MODE)
            .create(&self.0)
            .map_err(store_err("create_directory", PEER_SUBJECT))
    }

    pub(super) fn publish(&self, snapshot: &MetricsSnapshot) -> Result<(), Error> {
        self.create_directory()?;
        let staging = self.file(PEER_STAGING_EXTENSION);
        let encoded = serde_json::to_vec(snapshot).map_err(store_err("encode", PEER_SUBJECT))?;
        let _publishing = PUBLISHING.lock().map_err(store_err("lock", PEER_SUBJECT))?;
        fs::write(&staging, encoded).map_err(store_err("write", PEER_SUBJECT))?;
        fs::rename(&staging, self.file(PEER_FILE_EXTENSION))
            .map_err(store_err("rename", PEER_SUBJECT))
    }

    pub(super) fn retire(&self) -> Result<(), Error> {
        remove_peer_files(&self.file(PEER_FILE_EXTENSION))
    }

    pub fn read(&self) -> Result<Vec<PeerMetrics>, Error> {
        self.sweep()?.iter().filter_map(|path| read_peer(path).transpose()).collect()
    }

    pub(crate) fn processes(&self) -> Result<Vec<u32>, Error> {
        self.sweep()?.iter().map(|path| process_of(path)).collect()
    }

    pub(super) fn other_programs(&self) -> Result<Vec<String>, Error> {
        let seen = self.processes()?;
        thread::sleep(HOLDER_RECHECK_PAUSE);
        let still = self.processes()?;
        let others = seen.into_iter().filter(|other| *other != std::process::id());
        Ok(others.filter(|other| still.contains(other)).map(described).collect())
    }

    fn sweep(&self) -> Result<Vec<PathBuf>, Error> {
        let entries = match fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(store_err("read_directory", PEER_SUBJECT)(error)),
        };
        let mut live = Vec::new();
        for entry in entries {
            let path = entry.map_err(store_err("read_entry", PEER_SUBJECT))?.path();
            if path.extension().is_some_and(|extension| extension == PEER_FILE_EXTENSION)
                && is_live(&path)?
            {
                live.push(path);
            }
        }
        Ok(live)
    }

    fn file(&self, extension: &str) -> PathBuf {
        self.0.join(std::process::id().to_string()).with_extension(extension)
    }
}

fn remove_if_present(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(store_err("remove", PEER_SUBJECT)(error)),
    }
}

fn remove_peer_files(peer_file: &Path) -> Result<(), Error> {
    remove_if_present(peer_file)?;
    remove_if_present(&peer_file.with_extension(PEER_LOCK_EXTENSION))
}

fn is_live(peer_file: &Path) -> Result<bool, Error> {
    let lock_path = peer_file.with_extension(PEER_LOCK_EXTENSION);
    let Some(lock) = open_private_file_or_gone(&lock_path, OFlags::empty(), "lock", PEER_SUBJECT)?
    else {
        return Ok(false);
    };
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            if file_still_at_path(&lock, &lock_path, "lock", PEER_SUBJECT)? {
                remove_peer_files(peer_file)?;
            }
            Ok(false)
        }
        Err(Errno::WOULDBLOCK) => Ok(true),
        Err(error) => Err(store_err("lock", PEER_SUBJECT)(error)),
    }
}

fn described(process: u32) -> String {
    match program_name(process) {
        Some(name) => format!("{name} ({PROCESS_WORD} {process})"),
        None => format!("{PROCESS_WORD} {process}"),
    }
}

#[cfg(target_os = "linux")]
fn program_name(process: u32) -> Option<String> {
    let name = fs::read_to_string(format!("/proc/{process}/comm")).ok()?;
    printable(&name)
}

#[cfg(target_os = "macos")]
fn program_name(process: u32) -> Option<String> {
    let process = libc::pid_t::try_from(process).ok()?;
    let mut buffer = [0_u8; libc::MAXCOMLEN * 2];
    let length = u32::try_from(buffer.len()).ok()?;
    let written = unsafe { libc::proc_name(process, buffer.as_mut_ptr().cast(), length) };
    let name = buffer.get(..usize::try_from(written).ok()?)?;
    printable(&String::from_utf8_lossy(name))
}

fn printable(name: &str) -> Option<String> {
    let visible = |character: &char| !character.is_control() && !is_bidi_control(*character);
    let name: String = name.trim().chars().filter(visible).collect();
    (!name.is_empty()).then_some(name)
}

fn process_of(path: &Path) -> Result<u32, Error> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.parse::<u32>().ok())
        .ok_or_else(|| store_failure("decode_peer_name", PEER_SUBJECT, &path.display().to_string()))
}

fn read_peer(path: &Path) -> Result<Option<PeerMetrics>, Error> {
    let process_id = process_of(path)?;
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(store_err("read", PEER_SUBJECT)(error)),
    };
    let metrics = serde_json::from_slice(&bytes).map_err(store_err("decode", PEER_SUBJECT))?;
    Ok(Some(PeerMetrics { process_id, metrics }))
}
