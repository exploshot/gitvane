mod locked;
mod mutation;

pub use mutation::{apply_stash, drop_stash, pop_stash, save_stash};

use git2::{ErrorCode, Oid, Repository};
use shared_errors::Error;
use shared_types::{StashEntry, StashListing};

use crate::repository::{git_err, open_repository};

const STASH_LIST_OPERATION: &str = "list_stashes";
const STASH_UNTRACKED_PARENT_INDEX: usize = 2;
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

    let mut raw_entries: Vec<(usize, String, Oid)> = Vec::new();
    repository
        .stash_foreach(|index, message, oid| {
            raw_entries.push((index, message.to_string(), *oid));
            true
        })
        .map_err(|err| git_err(STASH_LIST_OPERATION, err))?;

    let mut entries = Vec::with_capacity(raw_entries.len());
    for (index, message, oid) in raw_entries {
        let created_at = reflog
            .as_ref()
            .and_then(|log| log.get(index))
            .map(|entry| entry.committer().when().seconds());
        let (parent_oid, untracked_parent_oid) = stash_parent_oids(&repository, oid)?;
        entries.push(StashEntry {
            index,
            oid: oid.to_string(),
            parent_oid,
            untracked_parent_oid,
            branch_name: branch_name_from_message(&message),
            message,
            created_at,
        });
    }

    Ok(StashListing { entries })
}

fn stash_parent_oids(repository: &Repository, oid: Oid) -> Result<(String, Option<String>), Error> {
    let commit = repository.find_commit(oid).map_err(|err| git_err(STASH_LIST_OPERATION, err))?;
    let parent_oid = commit.parent_id(0).map_err(|err| git_err(STASH_LIST_OPERATION, err))?;
    let untracked_parent_oid = if commit.parent_count() > STASH_UNTRACKED_PARENT_INDEX {
        Some(
            commit
                .parent_id(STASH_UNTRACKED_PARENT_INDEX)
                .map_err(|err| git_err(STASH_LIST_OPERATION, err))?
                .to_string(),
        )
    } else {
        None
    };
    Ok((parent_oid.to_string(), untracked_parent_oid))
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
