use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use rustix::io::Errno;
use shared_errors::{Error, Result};
use shared_types::cli_artifact::CLI_ARTIFACT_FILENAME as CLI_NAME;
use std::ffi::OsStr;
use std::fs::File;
use std::fs::Metadata;
use std::io::ErrorKind;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LEASE_DEADLINE_INVALID: &str = "GITVANE_LEASE_DEADLINE_EPOCH_MS is invalid";
const RELEASE_UNAVAILABLE: &str = "release directory cannot be held";
const LAUNCHER_LEASE_UNAVAILABLE: &str = "launcher release lease cannot be closed";
const LAUNCH_UNAVAILABLE: &str = "current gv release cannot be launched";
const EXECUTABLE_UNAVAILABLE: &str = "running executable is unavailable";
pub const REPLACED_EXECUTABLE_SUFFIX: &str = " (deleted)";
const RETIRED_PREFIX: &str = ".retired-";
const LAUNCHER_NAME: &str = "launcher";
const INSTALL_LOCK_NAME: &str = ".gv-install.lock";
const CURRENT_NAME: &str = "current";
const LAUNCH_EXEC_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const LEASE_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(120);
pub const LAUNCHER_LEASE_MIN_FD: i32 = 63;
pub const LAUNCHER_LEASE_FD_ENV: &str = "GITVANE_LAUNCHER_LEASE_FD";
pub const LEASE_DEADLINE_ENV: &str = "GITVANE_LEASE_DEADLINE_EPOCH_MS";

pub struct ReleaseLease(File);

impl AsRawFd for ReleaseLease {
    fn as_raw_fd(&self) -> i32 {
        self.0.as_raw_fd()
    }
}

impl From<File> for ReleaseLease {
    fn from(file: File) -> Self {
        Self(file)
    }
}

impl Drop for ReleaseLease {
    fn drop(&mut self) {
        if let Err(error) = flock(&self.0, FlockOperation::Unlock) {
            eprintln!("{}: {error}", launcher_unavailable(CLI_NAME, RELEASE_UNAVAILABLE));
        }
    }
}

fn launcher_unavailable(path: impl Into<PathBuf>, reason: &'static str) -> Error {
    Error::ReleaseLauncherUnavailable { path: path.into(), reason }
}

fn epoch_now(unavailable: &impl Fn() -> Error) -> Result<Duration> {
    SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| unavailable())
}

fn lock_within_deadline(
    descriptor: &OwnedFd,
    operation: FlockOperation,
    deadline: Duration,
    unavailable: &impl Fn() -> Error,
) -> Result<()> {
    let budget = deadline.saturating_sub(epoch_now(unavailable)?);
    loop {
        match flock(descriptor, operation) {
            Ok(()) => return Ok(()),
            Err(Errno::WOULDBLOCK) if epoch_now(unavailable)? < deadline => {
                std::thread::sleep(POLL_INTERVAL);
            }
            Err(Errno::WOULDBLOCK) => return Err(Error::ReleaseLeaseTimedOut { budget }),
            Err(_) => return Err(unavailable()),
        }
    }
}

fn lock_install(
    releases: &Path,
    deadline: Duration,
    unavailable: &impl Fn() -> Error,
) -> Result<OwnedFd> {
    let guard: OwnedFd =
        open(releases.join(INSTALL_LOCK_NAME), OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| unavailable())?;
    lock_within_deadline(&guard, FlockOperation::NonBlockingLockExclusive, deadline, unavailable)?;
    Ok(guard)
}

fn hold_directory(
    release: &Path,
    deadline: Duration,
    unavailable: &impl Fn() -> Error,
) -> Result<OwnedFd> {
    let directory: OwnedFd =
        open(release, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| unavailable())?;
    lock_within_deadline(&directory, FlockOperation::NonBlockingLockShared, deadline, unavailable)?;
    Ok(directory)
}

fn inherited_lease(unavailable: &impl Fn() -> Error) -> Result<Option<(i32, Metadata)>> {
    let Some(inherited) = std::env::var_os(LAUNCHER_LEASE_FD_ENV) else {
        return Ok(None);
    };
    let inherited =
        inherited.to_str().ok_or_else(unavailable)?.parse::<i32>().map_err(|_| unavailable())?;
    if inherited < LAUNCHER_LEASE_MIN_FD {
        return Err(unavailable());
    }
    match std::fs::metadata(format!("/dev/fd/{inherited}")) {
        Ok(metadata) => Ok(Some((inherited, metadata))),
        Err(error)
            if error.kind() == ErrorKind::NotFound || error.raw_os_error() == Some(libc::EBADF) =>
        {
            Ok(None)
        }
        Err(_) => Err(unavailable()),
    }
}

fn same_file(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

fn lease_deadline(
    executable: &Path,
    release: &Path,
    unavailable: &impl Fn() -> Error,
) -> Result<Duration> {
    let fresh = epoch_now(unavailable)? + LEASE_ACQUIRE_TIMEOUT;
    let Some((_, lease)) = inherited_lease(unavailable)? else {
        return Ok(fresh);
    };
    let handed_over =
        std::fs::metadata(release).is_ok_and(|directory| same_file(&lease, &directory));
    let Some(text) = std::env::var_os(LEASE_DEADLINE_ENV).filter(|_| handed_over) else {
        return Ok(fresh);
    };
    let invalid = || launcher_unavailable(executable, LEASE_DEADLINE_INVALID);
    let deadline =
        Duration::from_millis(text.to_str().ok_or_else(invalid)?.parse().map_err(|_| invalid())?);
    if deadline > fresh {
        return Err(invalid());
    }
    Ok(deadline)
}

fn has_install_lock(path: &Path) -> bool {
    path.join(INSTALL_LOCK_NAME).is_file()
}

fn is_releases_directory(path: &Path) -> bool {
    has_install_lock(path)
        && path.join(CURRENT_NAME).is_symlink()
        && path.join(LAUNCHER_NAME).is_file()
}

pub fn running_executable() -> Result<PathBuf> {
    let reported = std::env::current_exe()
        .map_err(|_| launcher_unavailable(CLI_NAME, EXECUTABLE_UNAVAILABLE))?;
    resolve_running_executable(&reported)
}

pub fn resolve_running_executable(reported: &Path) -> Result<PathBuf> {
    let unavailable = || launcher_unavailable(reported, EXECUTABLE_UNAVAILABLE);
    let located = match std::fs::symlink_metadata(reported) {
        Ok(_) => reported.to_path_buf(),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let bytes = reported.as_os_str().as_bytes();
            let suffix = REPLACED_EXECUTABLE_SUFFIX.as_bytes();
            if bytes.ends_with(suffix) {
                PathBuf::from(OsStr::from_bytes(&bytes[..bytes.len() - suffix.len()]))
            } else {
                reported.to_path_buf()
            }
        }
        Err(_) => return Err(unavailable()),
    };
    let release = located.parent().ok_or_else(unavailable)?;
    let container = release.parent().ok_or_else(unavailable)?;
    let located = if container
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.starts_with(RETIRED_PREFIX))
        && container.parent().is_some_and(is_releases_directory)
        && located.file_name() == Some(OsStr::new(CLI_NAME))
    {
        container
            .parent()
            .ok_or_else(unavailable)?
            .join(release.file_name().ok_or_else(unavailable)?)
            .join(CLI_NAME)
    } else {
        located
    };
    match std::fs::canonicalize(&located) {
        Ok(path) => Ok(path),
        Err(error)
            if error.kind() == ErrorKind::NotFound
                && located.is_absolute()
                && located.file_name() == Some(OsStr::new(CLI_NAME))
                && located.ancestors().skip(2).any(is_releases_directory) =>
        {
            Ok(located)
        }
        Err(_) => Err(unavailable()),
    }
}

pub fn launch_current(executable: &Path) -> Result<()> {
    if executable.file_name() != Some(OsStr::new(LAUNCHER_NAME))
        || !executable.parent().is_some_and(has_install_lock)
    {
        return Ok(());
    }
    let unavailable = || launcher_unavailable(executable, LAUNCH_UNAVAILABLE);
    let deadline = epoch_now(&unavailable)? + LEASE_ACQUIRE_TIMEOUT;
    let releases = executable.parent().ok_or_else(unavailable)?;
    let _guard = lock_install(releases, deadline, &unavailable)?;
    if !is_releases_directory(releases) {
        return Err(unavailable());
    }
    launch_locked_current(executable, releases, deadline)
}

fn launch_locked_current(executable: &Path, releases: &Path, deadline: Duration) -> Result<()> {
    let unavailable = || launcher_unavailable(executable, LAUNCH_UNAVAILABLE);
    let target = std::fs::read_link(releases.join(CURRENT_NAME)).map_err(|_| unavailable())?;
    if !target.components().any(|component| matches!(component, Component::Normal(_)))
        || !target
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(unavailable());
    }
    let release = releases.join(target);
    let resolved = std::fs::canonicalize(&release).map_err(|_| unavailable())?;
    let root = std::fs::canonicalize(releases).map_err(|_| unavailable())?;
    if resolved == root || !resolved.starts_with(root) {
        return Err(unavailable());
    }
    let directory = hold_directory(&release, deadline, &unavailable)?;
    let inherited =
        unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_DUPFD, LAUNCHER_LEASE_MIN_FD) };
    if inherited < 0 {
        return Err(unavailable());
    }
    let inherited = unsafe { OwnedFd::from_raw_fd(inherited) };
    let binary = release.join(CLI_NAME);
    let mut command = Command::new(binary);
    command
        .args(std::env::args_os().skip(1))
        .env(LAUNCHER_LEASE_FD_ENV, inherited.as_raw_fd().to_string())
        .env(LEASE_DEADLINE_ENV, deadline.as_millis().to_string());
    let exec_deadline = Instant::now() + LAUNCH_EXEC_TIMEOUT;
    let error = loop {
        let error = command.exec();
        if error.kind() != ErrorKind::ExecutableFileBusy || Instant::now() >= exec_deadline {
            break error;
        }
        std::thread::sleep(POLL_INTERVAL);
    };
    Err(launcher_unavailable(
        executable,
        if error.kind() == ErrorKind::NotFound { RELEASE_UNAVAILABLE } else { LAUNCH_UNAVAILABLE },
    ))
}

pub fn hold_release(executable: &Path) -> Result<Option<ReleaseLease>> {
    let unavailable = || launcher_unavailable(executable, RELEASE_UNAVAILABLE);
    let release = executable.parent().ok_or_else(unavailable)?;
    let Some(releases) = release.ancestors().skip(1).find(|path| has_install_lock(path)) else {
        return Ok(None);
    };
    let deadline = lease_deadline(executable, release, &unavailable)?;
    let install_guard = lock_install(releases, deadline, &unavailable)?;
    if !is_releases_directory(releases) {
        return Err(unavailable());
    }
    if !release.is_dir() {
        launch_locked_current(executable, releases, deadline)?;
        return Err(unavailable());
    }
    let directory = hold_directory(release, deadline, &unavailable)?;
    flock(&install_guard, FlockOperation::Unlock).map_err(|_| unavailable())?;
    drop(install_guard);
    Ok(Some(ReleaseLease(File::from(directory))))
}

pub fn close_launcher_lease(executable: &Path, release: &Option<ReleaseLease>) -> Result<()> {
    let Some(release) = release else {
        return Ok(());
    };
    let unavailable = || launcher_unavailable(executable, LAUNCHER_LEASE_UNAVAILABLE);
    let Some((inherited, inherited_metadata)) = inherited_lease(&unavailable)? else {
        return Ok(());
    };
    if release.as_raw_fd() == inherited {
        return Ok(());
    }
    let held = release.0.metadata().map_err(|_| unavailable())?;
    if !same_file(&inherited_metadata, &held) {
        return Ok(());
    }
    if unsafe { libc::close(inherited) } != 0 {
        return Err(unavailable());
    }
    Ok(())
}
