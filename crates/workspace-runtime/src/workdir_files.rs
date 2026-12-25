use std::fmt::Display;
use std::path::Path;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::{fs::File, os::unix::fs::MetadataExt};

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

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_opener(command: &mut Command) -> std::io::Result<()> {
    let status = command.stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other(OPENER_EXIT_FAILURE)) }
}

pub fn open_in_system(path: &Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        run_opener(shared_types::child_environment::command(SYSTEM_OPEN_COMMAND).arg(path))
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
        run_opener(
            shared_types::child_environment::command(SYSTEM_OPEN_COMMAND)
                .arg(SYSTEM_REVEAL_FLAG)
                .arg(path),
        )
    }
    #[cfg(target_os = "linux")]
    {
        let parent = path.parent().ok_or_else(|| std::io::Error::other(REVEAL_PARENT_MISSING))?;
        run_opener(shared_types::child_environment::command(SYSTEM_OPEN_COMMAND).arg(parent))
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
    let verified = match action {
        WorkdirFileAction::Open => {
            git_engine::resolve_workdir_file_for_open_at(directory, repo_path, path)?
        }
        WorkdirFileAction::Reveal => {
            git_engine::resolve_workdir_file_at(directory, repo_path, path)?
        }
    };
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
