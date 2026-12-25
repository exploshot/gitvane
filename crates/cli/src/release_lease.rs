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
use std::time::{Duration, Instant, SystemTime};
use store::DURABLE_ENGINE_FILE_NAME;

macro_rules! lease_fd_env {
    () => {
        "GITVANE_LAUNCHER_LEASE_FD"
    };
}

macro_rules! lease_budget_env {
    () => {
        "GITVANE_LEASE_BUDGET_MS"
    };
}

const LEASE_BUDGET_INVALID: &str = concat!(lease_budget_env!(), " is invalid");
const LEASE_FD_INVALID: &str = concat!(lease_fd_env!(), " is invalid");
const RELEASE_UNAVAILABLE: &str = "release directory cannot be held";
const LAUNCHER_LEASE_UNAVAILABLE: &str = "launcher release lease cannot be closed";
const LAUNCH_UNAVAILABLE: &str = "current gv release cannot be launched";
const EXECUTABLE_UNAVAILABLE: &str = "running executable is unavailable";
pub const REPLACED_EXECUTABLE_SUFFIX: &str = " (deleted)";
const RETIRED_PREFIX: &str = ".retired-";
const LAUNCHER_NAME: &str = "launcher";
const INSTALL_LOCK_NAME: &str = ".gv-install.lock";
const CURRENT_NAME: &str = "current";
const SCHEMA_FILE_NAME: &str = "schema";
const HIDDEN_ENTRY_PREFIX: u8 = b'.';
const SCHEMA_RECORD_INVALID: &str = "release schema record is invalid";
const RELEASES_UNREADABLE: &str = "release directory cannot be listed";
const UNRECORDED_SCHEMA: &str = "unrecorded";
const NO_INSTALLED_RELEASE: &str = "none";
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const LEASE_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(120);
pub const LAUNCHER_LEASE_MIN_FD: i32 = 63;
pub const LAUNCHER_LEASE_FD_ENV: &str = lease_fd_env!();
const LEASE_BUDGET_ENV: &str = lease_budget_env!();

struct InstalledRelease {
    path: PathBuf,
    schema: Option<u32>,
    installed: SystemTime,
}

impl InstalledRelease {
    fn describe(&self) -> String {
        let schema = match self.schema {
            Some(schema) => schema.to_string(),
            None => UNRECORDED_SCHEMA.to_owned(),
        };
        format!("{} (schema {schema})", self.path.display())
    }
}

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

fn launcher_unavailable(path: impl Into<PathBuf>, reason: &'static str) -> Error {
    Error::ReleaseLauncherUnavailable { path: path.into(), reason }
}

fn lock_within_deadline(
    descriptor: &OwnedFd,
    operation: FlockOperation,
    deadline: Instant,
    unavailable: &impl Fn() -> Error,
) -> Result<()> {
    let budget = deadline.saturating_duration_since(Instant::now());
    loop {
        match flock(descriptor, operation) {
            Ok(()) => return Ok(()),
            Err(Errno::WOULDBLOCK) if Instant::now() < deadline => {
                std::thread::sleep(POLL_INTERVAL);
            }
            Err(Errno::WOULDBLOCK) => return Err(Error::ReleaseLeaseTimedOut { budget }),
            Err(_) => return Err(unavailable()),
        }
    }
}

fn lock_install(
    releases: &Path,
    deadline: Instant,
    unavailable: &impl Fn() -> Error,
) -> Result<OwnedFd> {
    let guard: OwnedFd =
        open(releases.join(INSTALL_LOCK_NAME), OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| unavailable())?;
    lock_within_deadline(&guard, FlockOperation::NonBlockingLockExclusive, deadline, unavailable)?;
    if !is_releases_directory(releases) {
        return Err(unavailable());
    }
    Ok(guard)
}

fn hold_directory(
    release: &Path,
    deadline: Instant,
    unavailable: &impl Fn() -> Error,
) -> Result<OwnedFd> {
    let directory: OwnedFd =
        open(release, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| unavailable())?;
    lock_within_deadline(&directory, FlockOperation::NonBlockingLockShared, deadline, unavailable)?;
    Ok(directory)
}

fn inherited_lease(
    executable: &Path,
    unavailable: &impl Fn() -> Error,
) -> Result<Option<(i32, Metadata)>> {
    let Some(inherited) = std::env::var_os(LAUNCHER_LEASE_FD_ENV) else {
        return Ok(None);
    };
    let invalid = || launcher_unavailable(executable, LEASE_FD_INVALID);
    let inherited =
        inherited.to_str().ok_or_else(invalid)?.parse::<i32>().map_err(|_| invalid())?;
    if inherited < LAUNCHER_LEASE_MIN_FD {
        return Err(invalid());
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

fn existing_directory(path: &Path, unavailable: &impl Fn() -> Error) -> Result<Option<Metadata>> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(unavailable()),
    }
}

fn lease_deadline(
    executable: &Path,
    release: &Path,
    unavailable: &impl Fn() -> Error,
) -> Result<Instant> {
    let fresh = Instant::now() + LEASE_ACQUIRE_TIMEOUT;
    let Some((_, lease)) = inherited_lease(executable, unavailable)? else {
        return Ok(fresh);
    };
    let handed_over = existing_directory(release, unavailable)?
        .is_some_and(|directory| same_file(&lease, &directory));
    let Some(text) = std::env::var_os(LEASE_BUDGET_ENV).filter(|_| handed_over) else {
        return Ok(fresh);
    };
    let invalid = || launcher_unavailable(executable, LEASE_BUDGET_INVALID);
    let budget =
        Duration::from_millis(text.to_str().ok_or_else(invalid)?.parse().map_err(|_| invalid())?);
    if budget > LEASE_ACQUIRE_TIMEOUT {
        return Err(invalid());
    }
    Ok(Instant::now() + budget)
}

fn has_install_lock(path: &Path) -> bool {
    path.join(INSTALL_LOCK_NAME).is_file()
}

fn releases_of(release: &Path) -> Option<&Path> {
    release.ancestors().skip(1).find(|path| has_install_lock(path))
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

fn recorded_schema(release: &Path, executable: &Path) -> Result<Option<u32>> {
    match std::fs::read_to_string(release.join(SCHEMA_FILE_NAME)) {
        Ok(text) => text
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| launcher_unavailable(executable, SCHEMA_RECORD_INVALID)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(launcher_unavailable(executable, SCHEMA_RECORD_INVALID)),
    }
}

fn installed_releases(releases: &Path, executable: &Path) -> Result<Vec<InstalledRelease>> {
    let unreadable = || launcher_unavailable(executable, RELEASES_UNREADABLE);
    let mut installed = Vec::new();
    for entry in std::fs::read_dir(releases).map_err(|_| unreadable())? {
        let entry = entry.map_err(|_| unreadable())?;
        let metadata = entry.metadata().map_err(|_| unreadable())?;
        let path = entry.path();
        if entry.file_name().as_bytes().first() == Some(&HIDDEN_ENTRY_PREFIX)
            || !metadata.is_dir()
            || !path.join(CLI_NAME).is_file()
        {
            continue;
        }
        installed.push(InstalledRelease {
            schema: recorded_schema(&path, executable)?,
            installed: metadata.modified().map_err(|_| unreadable())?,
            path,
        });
    }
    installed.sort_by_key(|release| std::cmp::Reverse(release.installed));
    Ok(installed)
}

fn compatible_release(executable: &Path, releases: &Path, current: PathBuf) -> Result<PathBuf> {
    let database_path = workspace_runtime::app_data::app_data_dir()?.join(DURABLE_ENGINE_FILE_NAME);
    let Some(database) = store::engine::stored_engine_format(&database_path)? else {
        return Ok(current);
    };
    let serves = |schema: Option<u32>| schema.is_some_and(|schema| schema >= database);
    if serves(recorded_schema(&current, executable)?) {
        return Ok(current);
    }
    let installed = installed_releases(releases, executable)?;
    if let Some(release) = installed.iter().find(|release| serves(release.schema)) {
        eprintln!(
            "gv: starting {} because the current release cannot read database schema {database}",
            release.describe()
        );
        return Ok(release.path.clone());
    }
    let newest = match installed.first() {
        Some(release) => release.describe(),
        None => NO_INSTALLED_RELEASE.to_owned(),
    };
    Err(Error::Validation {
        reason: format!(
            "no installed gv release supports database schema {database}; \
             newest installed release: {newest}"
        ),
    })
}

pub fn launch_current(executable: &Path) -> Result<()> {
    let unavailable = || launcher_unavailable(executable, LAUNCH_UNAVAILABLE);
    let release = executable.parent().ok_or_else(unavailable)?;
    let Some(releases) = releases_of(release) else {
        return Ok(());
    };
    let current = existing_directory(&releases.join(CURRENT_NAME), &unavailable)?;
    let running = existing_directory(release, &unavailable)?;
    if !current.zip(running).is_some_and(|(current, running)| same_file(&current, &running)) {
        return Ok(());
    }
    let compatible = compatible_release(executable, releases, release.to_path_buf())?;
    if compatible == release {
        return Ok(());
    }
    let deadline = Instant::now() + LEASE_ACQUIRE_TIMEOUT;
    let _guard = lock_install(releases, deadline, &unavailable)?;
    launch_release(executable, &compatible, deadline)
}

fn launch_locked_current(executable: &Path, releases: &Path, deadline: Instant) -> Result<()> {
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
    launch_release(executable, &compatible_release(executable, releases, release)?, deadline)
}

fn launch_release(executable: &Path, release: &Path, deadline: Instant) -> Result<()> {
    let unavailable = || launcher_unavailable(executable, LAUNCH_UNAVAILABLE);
    let directory = hold_directory(release, deadline, &unavailable)?;
    let inherited =
        unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_DUPFD, LAUNCHER_LEASE_MIN_FD) };
    if inherited < 0 {
        return Err(unavailable());
    }
    let inherited = unsafe { OwnedFd::from_raw_fd(inherited) };
    let binary = release.join(CLI_NAME);
    let mut command = shared_types::child_environment::command(binary);
    command
        .args(std::env::args_os().skip(1))
        .env(LAUNCHER_LEASE_FD_ENV, inherited.as_raw_fd().to_string());
    let error = loop {
        command.env(
            LEASE_BUDGET_ENV,
            deadline.saturating_duration_since(Instant::now()).as_millis().to_string(),
        );
        let error = command.exec();
        if error.kind() != ErrorKind::ExecutableFileBusy || Instant::now() >= deadline {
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
    let Some(releases) = releases_of(release) else {
        return Ok(None);
    };
    let deadline = lease_deadline(executable, release, &unavailable)?;
    let _install_guard = lock_install(releases, deadline, &unavailable)?;
    if !release.is_dir() {
        launch_locked_current(executable, releases, deadline)?;
        return Err(unavailable());
    }
    let directory = hold_directory(release, deadline, &unavailable)?;
    Ok(Some(ReleaseLease(File::from(directory))))
}

pub fn close_launcher_lease(executable: &Path, release: &Option<ReleaseLease>) -> Result<()> {
    let Some(release) = release else {
        return Ok(());
    };
    let unavailable = || launcher_unavailable(executable, LAUNCHER_LEASE_UNAVAILABLE);
    let Some((inherited, inherited_metadata)) = inherited_lease(executable, &unavailable)? else {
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
