use std::io::ErrorKind;
use std::path::Path;

use shared_errors::Error;

pub(crate) const JUJUTSU_DIRECTORY: &str = ".jj";
const JUJUTSU_STORE: &str = "repo";
const GIT_DIRECTORY: &str = ".git";
const DETECT_OPERATION: &str = "detect_jujutsu";

pub fn jujutsu_manages(worktree: &Path, common: &Path) -> Result<bool, Error> {
    if holds_jujutsu(worktree)? {
        return Ok(true);
    }
    match common.parent().filter(|_| common.ends_with(GIT_DIRECTORY)) {
        Some(main_worktree) => holds_jujutsu(main_worktree),
        None => Ok(false),
    }
}

pub fn require_without_jujutsu(worktree: &Path, common: &Path) -> Result<(), Error> {
    if jujutsu_manages(worktree, common)? {
        return Err(Error::JujutsuRepository);
    }
    Ok(())
}

fn holds_jujutsu(directory: &Path) -> Result<bool, Error> {
    let store = directory.join(JUJUTSU_DIRECTORY).join(JUJUTSU_STORE);
    match std::fs::symlink_metadata(&store) {
        Ok(_) => Ok(true),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(error) => Err(Error::Repo {
            operation: DETECT_OPERATION,
            path: Some(store),
            detail: error.to_string(),
        }),
    }
}
