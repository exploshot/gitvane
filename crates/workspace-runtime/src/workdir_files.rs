use std::fmt::Display;
use std::path::Path;
#[cfg(all(debug_assertions, unix))]
use std::{io::Read, os::unix::net::UnixStream, path::PathBuf, time::Duration};

use git_engine::VerifiedWorkdirFile;
use shared_errors::Error;

const OPEN_WORKDIR_FILE_FAILED: &str =
    "the file could not be opened with the system default application";
const REVEAL_WORKDIR_FILE_FAILED: &str =
    "the file could not be revealed in the system file manager";
#[cfg(all(debug_assertions, unix))]
const TEST_FILE_HANDOFF_GATE: &str = "GITVANE_TEST_FILE_HANDOFF_GATE";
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

pub fn handoff_verified_workdir_file<E: Display>(
    verified: &VerifiedWorkdirFile,
    action: WorkdirFileAction,
    handoff: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error> {
    #[cfg(all(debug_assertions, unix))]
    wait_for_test_gate(TEST_FILE_HANDOFF_GATE)?;
    handoff(verified.reverified_path()?)
        .map_err(|error| Error::Ipc { detail: format!("{}: {error}", action.failure_message()) })
}
