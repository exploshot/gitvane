use crate::repository::repository_identity;
use git2::Repository;
use shared_errors::Error;
use std::path::{Component, Path};
#[cfg(unix)]
use std::time::{Duration, Instant};

const OPERATION: &str = "checkout_refused";
const ADMIN_DIRECTORY: &str = "worktrees";
#[cfg(unix)]
const LOCK_FILE: &str = "gitvane-checkout.lock";
#[cfg(unix)]
const LOCK_WAIT: Duration = Duration::from_secs(30);
#[cfg(unix)]
const LOCK_RETRY: Duration = Duration::from_millis(10);
#[cfg(unix)]
const LOCK_TASK: &str = "checkout reservation";
#[cfg(unix)]
const UNRECORDED_HOLDER: &str = "a process that recorded no id";
#[cfg(unix)]
const MAX_HOLDER_BYTES: usize = 16;
#[cfg(unix)]
const HEAD_FILE: &str = "HEAD";
const SYMBOLIC_PREFIX: &str = "ref: ";
#[cfg(unix)]
const MAX_HEAD_BYTES: usize = 4096;
#[cfg(unix)]
const MAX_RESERVATIONS: usize = 4096;
const INVALID_HEAD: &str = "worktree administrative HEAD is invalid";

pub(crate) fn lock(repo_path: &str) -> Result<std::fs::File, Error> {
    lock_common(&repository_identity(repo_path)?)
}

#[cfg(unix)]
pub(crate) fn lock_common(common: &Path) -> Result<std::fs::File, Error> {
    let file = open_common_lock(common)?;
    hold_within_wait(&file, common)?;
    note_holder(&file);
    Ok(file)
}

#[cfg(unix)]
fn note_holder(file: &std::fs::File) {
    if let Err(error) = record_holder(file) {
        tracing::warn!(%error, "checkout reservation holder was not recorded");
    }
}

#[cfg(unix)]
pub(crate) fn try_lock_common(common: &Path) -> Result<Option<std::fs::File>, Error> {
    use rustix::fs::{FlockOperation, flock};

    let file = open_common_lock(common)?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            note_holder(&file);
            Ok(Some(file))
        }
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(refusal(error.to_string())),
    }
}

#[cfg(unix)]
fn open_common_lock(common: &Path) -> Result<std::fs::File, Error> {
    use rustix::fs::{Mode, OFlags, open, openat};

    let directory = open(
        common,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| refusal(format!("{}: {error}", common.display())))?;
    let descriptor = openat(
        &directory,
        LOCK_FILE,
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|error| refusal(error.to_string()))?;
    let file = std::fs::File::from(descriptor);
    if !file.metadata().map_err(|error| refusal(error.to_string()))?.is_file() {
        return Err(refusal("checkout reservation lock is not a regular file"));
    }
    Ok(file)
}

#[cfg(unix)]
fn hold_within_wait(file: &std::fs::File, common: &Path) -> Result<(), Error> {
    use rustix::fs::{FlockOperation, flock};
    use rustix::io::Errno;

    let started = Instant::now();
    loop {
        match flock(file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(()),
            Err(Errno::WOULDBLOCK) if started.elapsed() < LOCK_WAIT => {
                std::thread::sleep(LOCK_RETRY);
            }
            Err(Errno::WOULDBLOCK) => {
                return Err(Error::RepositoryLeaseBusy {
                    worktree_path: common.display().to_string(),
                    owner: recorded_holder(file)?,
                    task_id: LOCK_TASK.to_owned(),
                });
            }
            Err(Errno::INTR) => {}
            Err(error) => return Err(refusal(error.to_string())),
        }
    }
}

#[cfg(unix)]
fn record_holder(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;

    file.set_len(0)?;
    file.write_all_at(std::process::id().to_string().as_bytes(), 0)
}

#[cfg(unix)]
fn recorded_holder(file: &std::fs::File) -> Result<String, Error> {
    use std::os::unix::fs::FileExt;

    let mut bytes = [0; MAX_HOLDER_BYTES];
    let length = file.read_at(&mut bytes, 0).map_err(|error| refusal(error.to_string()))?;
    let holder = String::from_utf8_lossy(&bytes[..length]);
    if holder.is_empty() || !holder.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(UNRECORDED_HOLDER.to_owned());
    }
    Ok(format!("process {holder}, the last one recorded"))
}

#[cfg(not(unix))]
pub(crate) fn lock_common(_common: &Path) -> Result<std::fs::File, Error> {
    Err(refusal("checkout reservation lock is unavailable on this platform"))
}

pub(crate) fn require_available(
    repo: &Repository,
    repo_path: &str,
    target: &str,
) -> Result<(), Error> {
    let common = repository_identity(repo_path)?;
    let current = repo.path().canonicalize().map_err(|error| refusal(error.to_string()))?;
    let names = reservation_names(&common)?;
    for name in &names {
        validate_reservation_name(name)?;
        let admin = common.join(ADMIN_DIRECTORY).join(name);
        if admin == current {
            continue;
        }
        if head_reference(&common, name)?.as_deref() == Some(target) {
            return Err(refusal(format!(
                "branch is reserved by another worktree: {target} ({name})"
            )));
        }
    }
    Ok(())
}

fn validate_reservation_name(name: &str) -> Result<(), Error> {
    if !matches!(Path::new(name).components().next(), Some(Component::Normal(_)))
        || Path::new(name).components().count() != 1
    {
        return Err(refusal(INVALID_HEAD));
    }
    Ok(())
}

pub(crate) fn head_reference(common: &Path, name: &str) -> Result<Option<String>, Error> {
    validate_reservation_name(name)?;
    let bytes = read_head(common, name)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| refusal(INVALID_HEAD))?;
    let head = text.trim_end_matches(['\r', '\n']);
    if let Some(reference) = head.strip_prefix(SYMBOLIC_PREFIX) {
        if !git2::Reference::is_valid_name(reference) {
            return Err(refusal(INVALID_HEAD));
        }
        Ok(Some(reference.to_owned()))
    } else {
        crate::validation::parse_oid(head).map_err(|_| refusal(INVALID_HEAD))?;
        Ok(None)
    }
}

#[cfg(unix)]
fn read_head(common: &Path, name: &str) -> Result<Vec<u8>, Error> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::io::Read;
    let directory_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let root =
        open(common, directory_flags, Mode::empty()).map_err(|error| refusal(error.to_string()))?;
    let entries = openat(&root, ADMIN_DIRECTORY, directory_flags, Mode::empty())
        .map_err(|error| refusal(error.to_string()))?;
    let entry = openat(&entries, name, directory_flags, Mode::empty())
        .map_err(|error| refusal(error.to_string()))?;
    let descriptor = openat(
        &entry,
        HEAD_FILE,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| refusal(error.to_string()))?;
    let file = std::fs::File::from(descriptor);
    let metadata = file.metadata().map_err(|error| refusal(error.to_string()))?;
    if !metadata.is_file() || metadata.len() > MAX_HEAD_BYTES as u64 {
        return Err(refusal(INVALID_HEAD));
    }
    let mut bytes = Vec::new();
    file.take(MAX_HEAD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| refusal(error.to_string()))?;
    if bytes.is_empty() || bytes.len() > MAX_HEAD_BYTES {
        return Err(refusal(INVALID_HEAD));
    }
    Ok(bytes)
}

#[cfg(not(unix))]
fn read_head(_common: &Path, _name: &str) -> Result<Vec<u8>, Error> {
    Err(refusal("safe administrative worktree reservation reads are unavailable on this platform"))
}

fn refusal(detail: impl Into<String>) -> Error {
    Error::Git { operation: OPERATION, detail: detail.into() }
}

#[cfg(unix)]
pub(crate) fn reservation_names(common: &Path) -> Result<Vec<String>, Error> {
    use rustix::fs::{Dir, Mode, OFlags, open, openat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let root = open(common, flags, Mode::empty()).map_err(|error| refusal(error.to_string()))?;
    let entries = match openat(&root, ADMIN_DIRECTORY, flags, Mode::empty()) {
        Ok(entries) => entries,
        Err(rustix::io::Errno::NOENT) => return Ok(Vec::new()),
        Err(error) => return Err(refusal(error.to_string())),
    };
    let directory = Dir::read_from(&entries).map_err(|error| refusal(error.to_string()))?;
    let mut names = Vec::new();
    for entry in directory {
        let entry = entry.map_err(|error| refusal(error.to_string()))?;
        let name = entry.file_name().to_str().map_err(|_| refusal(INVALID_HEAD))?;
        if name == "." || name == ".." {
            continue;
        }
        if names.len() == MAX_RESERVATIONS {
            return Err(refusal("worktree reservation scan exceeds its limit"));
        }
        names.push(name.to_string());
    }
    Ok(names)
}

#[cfg(not(unix))]
fn reservation_names(_common: &Path) -> Result<Vec<String>, Error> {
    Err(refusal("safe administrative worktree reservation reads are unavailable on this platform"))
}
