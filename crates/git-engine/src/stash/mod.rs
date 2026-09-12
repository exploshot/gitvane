mod mutation;

pub use mutation::{apply_stash, drop_stash, pop_stash, save_stash};

use git2::ErrorCode;
use shared_errors::Error;
use shared_types::{StashEntry, StashListing};

use crate::repository::{git_err, open_repository};

const STASH_LIST_OPERATION: &str = "list_stashes";
const STASH_REF: &str = "refs/stash";
const WIP_ON_PREFIX: &str = "WIP on ";
const ON_PREFIX: &str = "On ";
const BRANCH_MESSAGE_SEPARATOR: &str = ": ";

pub fn list_stashes(repo_path: &str) -> Result<StashListing, Error> {
    let mut repository = open_repository(repo_path)?;
    let reflog = match repository.reflog(STASH_REF) {
        Ok(reflog) => Some(reflog),
        Err(err) if err.code() == ErrorCode::NotFound => None,
        Err(err) => return Err(git_err(STASH_LIST_OPERATION, err)),
    };

    let mut entries = Vec::new();
    repository
        .stash_foreach(|index, message, oid| {
            let created_at = reflog
                .as_ref()
                .and_then(|log| log.get(index))
                .map(|entry| entry.committer().when().seconds());
            entries.push(StashEntry {
                index,
                message: message.to_string(),
                oid: oid.to_string(),
                branch_name: branch_name_from_message(message),
                created_at,
            });
            true
        })
        .map_err(|err| git_err(STASH_LIST_OPERATION, err))?;

    Ok(StashListing { entries })
}

fn branch_name_from_message(message: &str) -> Option<String> {
    let rest = message.strip_prefix(WIP_ON_PREFIX).or_else(|| message.strip_prefix(ON_PREFIX))?;
    let (branch, _) = rest.split_once(BRANCH_MESSAGE_SEPARATOR)?;
    if branch.is_empty() {
        None
    } else {
        Some(branch.to_string())
    }
}
