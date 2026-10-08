use std::fmt::Display;
use std::path::Path;

use git_engine::VerifiedWorkdirFile;
use shared_errors::Error;

const OPEN_WORKDIR_FILE_FAILED: &str =
    "the file could not be opened with the system default application";
const REVEAL_WORKDIR_FILE_FAILED: &str =
    "the file could not be revealed in the system file manager";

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
    handoff(verified.reverified_path()?)
        .map_err(|error| Error::Ipc { detail: format!("{}: {error}", action.failure_message()) })
}
