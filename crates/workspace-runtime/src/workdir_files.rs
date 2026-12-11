use std::fmt::Display;
use std::path::Path;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::{fs::File, os::unix::fs::MetadataExt};
#[cfg(all(debug_assertions, unix))]
use std::{io::Read, os::unix::net::UnixStream, path::PathBuf, time::Duration};

use git_engine::VerifiedWorkdirFile;
use shared_errors::Error;

const OPEN_WORKDIR_FILE_FAILED: &str =
    "the file could not be opened with the system default application";
const REVEAL_WORKDIR_FILE_FAILED: &str =
    "the file could not be revealed in the system file manager";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const OPENER_EXIT_FAILURE: &str = "system opener exited unsuccessfully";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const OPENER_UNSUPPORTED: &str = "system opener is unavailable on this platform";
#[cfg(target_os = "linux")]
const REVEAL_PARENT_MISSING: &str = "working file has no parent directory";
#[cfg(target_os = "macos")]
const SYSTEM_OPEN_COMMAND: &str = "open";
#[cfg(target_os = "macos")]
const SYSTEM_REVEAL_FLAG: &str = "-R";
#[cfg(target_os = "linux")]
const SYSTEM_OPEN_COMMAND: &str = "xdg-open";
#[cfg(all(debug_assertions, unix))]
const TEST_FILE_HANDOFF_GATE: &str = "GITVANE_TEST_FILE_HANDOFF_GATE";
#[cfg(all(debug_assertions, unix))]
const TEST_FILE_BOUND_GATE: &str = "GITVANE_TEST_FILE_BOUND_GATE";
#[cfg(all(debug_assertions, unix))]
const TEST_FILE_GATE_OPERATION: &str = "test_workdir_file_gate";
#[cfg(all(debug_assertions, unix))]
const TEST_GATE_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(all(debug_assertions, unix))]
pub fn wait_for_test_gate(key: &str) -> Result<(), Error> {
    let Some(path) = std::env::var_os(key) else {
        return Ok(());
    };
    let path = PathBuf::from(path);
    let mut stream = UnixStream::connect(&path).map_err(|error| Error::Repo {
        operation: TEST_FILE_GATE_OPERATION,
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    stream.set_read_timeout(Some(TEST_GATE_TIMEOUT)).map_err(|error| Error::Repo {
        operation: TEST_FILE_GATE_OPERATION,
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    let mut release = [0];
    stream.read_exact(&mut release).map_err(|error| Error::Repo {
        operation: TEST_FILE_GATE_OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })?;
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_opener(command: &mut Command) -> std::io::Result<()> {
    let status = command.stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other(OPENER_EXIT_FAILURE)) }
}

pub fn open_in_system(path: &Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        run_opener(Command::new(SYSTEM_OPEN_COMMAND).arg(path))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        Err(std::io::Error::other(OPENER_UNSUPPORTED))
    }
}

pub fn reveal_in_system(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        run_opener(Command::new(SYSTEM_OPEN_COMMAND).arg(SYSTEM_REVEAL_FLAG).arg(path))
    }
    #[cfg(target_os = "linux")]
    {
        let parent = path.parent().ok_or_else(|| std::io::Error::other(REVEAL_PARENT_MISSING))?;
        run_opener(Command::new(SYSTEM_OPEN_COMMAND).arg(parent))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        Err(std::io::Error::other(OPENER_UNSUPPORTED))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkdirFileAction {
    Open,
    Reveal,
}

impl WorkdirFileAction {
    fn failure_message(self) -> &'static str {
        match self {
            Self::Open => OPEN_WORKDIR_FILE_FAILED,
            Self::Reveal => REVEAL_WORKDIR_FILE_FAILED,
        }
    }
}

pub fn open_workdir_file<E: Display>(
    repo_path: &str,
    path: &str,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    let verified = git_engine::resolve_workdir_file_for_open(repo_path, path)?;
    handoff_verified_workdir_file(&verified, WorkdirFileAction::Open, handoff)
}

pub fn reveal_workdir_file<E: Display>(
    repo_path: &str,
    path: &str,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    let verified = git_engine::resolve_workdir_file(repo_path, path)?;
    handoff_verified_workdir_file(&verified, WorkdirFileAction::Reveal, handoff)
}

#[cfg(unix)]
pub fn open_bound_workdir_file<E: Display>(
    directory: &File,
    repo_path: &Path,
    path: &str,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    bound_workdir_file(directory, repo_path, path, WorkdirFileAction::Open, handoff)
}

#[cfg(unix)]
pub fn reveal_bound_workdir_file<E: Display>(
    directory: &File,
    repo_path: &Path,
    path: &str,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    bound_workdir_file(directory, repo_path, path, WorkdirFileAction::Reveal, handoff)
}

#[cfg(unix)]
fn bound_workdir_file<E: Display>(
    directory: &File,
    repo_path: &Path,
    path: &str,
    action: WorkdirFileAction,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    #[cfg(debug_assertions)]
    wait_for_test_gate(TEST_FILE_BOUND_GATE)?;
    let verified = match action {
        WorkdirFileAction::Open => {
            git_engine::resolve_workdir_file_for_open_at(directory, repo_path, path)?
        }
        WorkdirFileAction::Reveal => {
            git_engine::resolve_workdir_file_at(directory, repo_path, path)?
        }
    };
    #[cfg(debug_assertions)]
    wait_for_test_gate(TEST_FILE_HANDOFF_GATE)?;
    let target = verified.reverified_path()?;
    let held = directory
        .metadata()
        .map_err(|_| Error::RepositoryPathUnavailable { path: repo_path.to_path_buf() })?;
    let named = repo_path
        .symlink_metadata()
        .map_err(|_| Error::RepositoryPathUnavailable { path: repo_path.to_path_buf() })?;
    if held.dev() != named.dev() || held.ino() != named.ino() {
        return Err(Error::RepositoryPathUnavailable { path: repo_path.to_path_buf() });
    }
    handoff_path(target, action, handoff)
}

pub fn handoff_verified_workdir_file<E: Display>(
    verified: &VerifiedWorkdirFile,
    action: WorkdirFileAction,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    #[cfg(all(debug_assertions, unix))]
    wait_for_test_gate(TEST_FILE_HANDOFF_GATE)?;
    handoff_after_gate(verified, action, handoff)
}

fn handoff_after_gate<E: Display>(
    verified: &VerifiedWorkdirFile,
    action: WorkdirFileAction,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    handoff_path(verified.reverified_path()?, action, handoff)
}

fn handoff_path<E: Display>(
    target: &Path,
    action: WorkdirFileAction,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    handoff(target)
        .map_err(|error| Error::Ipc { detail: format!("{}: {error}", action.failure_message()) })
}
