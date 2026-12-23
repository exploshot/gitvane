mod locked;
mod mutation;

pub(crate) use mutation::pop_stash_reporting_removal;
pub use mutation::{apply_stash, drop_stash, pop_stash, save_stash};

use git2::{DiffFormat, DiffOptions, ErrorCode, Index, Oid, Repository};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{StashEntry, StashListing};

use crate::ref_transaction::transaction;
use crate::repository::{git_err, open_repository};

const STASH_LIST_OPERATION: &str = "list_stashes";
const STASH_LOCATE_OPERATION: &str = "locate_stash";
const STASH_OID_NOT_FOUND: &str = "no stash entry matches the saved oid";
const STASH_MESSAGE_MISSING: &str = "stash reflog entry has no message";
const STASH_UNTRACKED_PARENT_INDEX: usize = 2;
const STASH_REF: &str = "refs/stash";
const WIP_ON_PREFIX: &str = "WIP on ";
const ON_PREFIX: &str = "On ";
const BRANCH_MESSAGE_SEPARATOR: &str = ": ";
const STASH_SHOW_CONFIG_OPERATION: &str = "stash_show_config";
const STASH_SHOW_PATCH_OPERATION: &str = "stash_show_patch";
const SHOW_STAT_KEY: &str = "stash.showStat";
const SHOW_PATCH_KEY: &str = "stash.showPatch";
const SHOW_UNTRACKED_KEY: &str = "stash.showIncludeUntracked";
const PATCH_LINE_ORIGINS: [char; 3] = ['+', '-', ' '];
const MISSING_BASE_FOR_UNTRACKED: &str = "untracked stash display requires a base commit";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StashShowConfig {
    pub stat: bool,
    pub patch: bool,
    pub include_untracked: bool,
}

pub fn stash_show_config(repo_path: &str) -> Result<StashShowConfig, Error> {
    let repository = open_repository(repo_path)?;
    let config = repository.config().map_err(|err| git_err(STASH_SHOW_CONFIG_OPERATION, err))?;
    Ok(StashShowConfig {
        stat: show_bool(&config, SHOW_STAT_KEY, true)?,
        patch: show_bool(&config, SHOW_PATCH_KEY, false)?,
        include_untracked: show_bool(&config, SHOW_UNTRACKED_KEY, false)?,
    })
}

fn show_bool(config: &git2::Config, key: &str, default: bool) -> Result<bool, Error> {
    match config.get_bool(key) {
        Ok(value) => Ok(value),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(default),
        Err(err) => Err(git_err(STASH_SHOW_CONFIG_OPERATION, err)),
    }
}

pub fn stash_show_patch(
    repo_path: &str,
    old_sha: Option<&str>,
    new_sha: &str,
    untracked_sha: Option<&str>,
) -> Result<String, Error> {
    let repository = open_repository(repo_path)?;
    let diff = match untracked_sha {
        Some(untracked_sha) => {
            let old_sha = old_sha.ok_or_else(|| Error::Validation {
                reason: MISSING_BASE_FOR_UNTRACKED.to_owned(),
            })?;
            let old_tree = crate::diff::resolve_tree(&repository, old_sha)?;
            let new_tree = crate::diff::resolve_tree(&repository, new_sha)?;
            let untracked_tree = crate::diff::resolve_tree(&repository, untracked_sha)?;
            let mut index = Index::new_ext(repository.object_format())
                .map_err(|err| git_err(STASH_SHOW_PATCH_OPERATION, err))?;
            index.read_tree(&new_tree).map_err(|err| git_err(STASH_SHOW_PATCH_OPERATION, err))?;
            let mut untracked_index = Index::new_ext(repository.object_format())
                .map_err(|err| git_err(STASH_SHOW_PATCH_OPERATION, err))?;
            untracked_index
                .read_tree(&untracked_tree)
                .map_err(|err| git_err(STASH_SHOW_PATCH_OPERATION, err))?;
            for entry in untracked_index.iter() {
                index.add(&entry).map_err(|err| git_err(STASH_SHOW_PATCH_OPERATION, err))?;
            }
            let mut options = DiffOptions::new();
            repository
                .diff_tree_to_index(Some(&old_tree), Some(&index), Some(&mut options))
                .map_err(|err| git_err(STASH_SHOW_PATCH_OPERATION, err))?
        }
        None => crate::diff::tree_diff(&repository, old_sha, new_sha, false)?,
    };
    let mut bytes = Vec::new();
    diff.print(DiffFormat::Patch, |_, _, line| {
        if PATCH_LINE_ORIGINS.contains(&line.origin()) {
            bytes.push(line.origin() as u8);
        }
        bytes.extend_from_slice(line.content());
        true
    })
    .map_err(|err| git_err(STASH_SHOW_PATCH_OPERATION, err))?;
    String::from_utf8(bytes).map_err(|err| Error::Diff { detail: err.to_string() })
}

fn stash_created_ats(repository: &Repository) -> Result<Vec<i64>, Error> {
    match repository.reflog(STASH_REF) {
        Ok(reflog) => Ok(reflog.iter().map(|entry| entry.committer().when().seconds()).collect()),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(Vec::new()),
        Err(err) => Err(git_err(STASH_LIST_OPERATION, err)),
    }
}

pub fn list_stashes(repo_path: &str) -> Result<StashListing, Error> {
    let mut repository = open_repository(repo_path)?;
    let created_ats = stash_created_ats(&repository)?;

    let mut raw_entries: Vec<(usize, String, Oid)> = Vec::new();
    repository
        .stash_foreach(|index, message, oid| {
            raw_entries.push((index, message.to_string(), *oid));
            true
        })
        .map_err(|err| git_err(STASH_LIST_OPERATION, err))?;

    let mut entries = Vec::with_capacity(raw_entries.len());
    for (index, message, oid) in raw_entries {
        let created_at = created_ats.get(index).copied();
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

// see NGG-4366: stash identity is the oid a save returned, found under the
// same ref lock `LockedStash` uses, never by re-reading stash@{0}.
pub(crate) fn locate_stash_by_oid(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    oid: Oid,
) -> Result<StashEntry, Error> {
    let repository = open_repository(repo_path)?;
    let mut lock = transaction(&repository, environment, STASH_LOCATE_OPERATION)?;
    lock.lock_ref(STASH_REF)?;
    let target = oid.to_string();
    let mut found: Option<(usize, String)> = None;
    {
        let reflog =
            repository.reflog(STASH_REF).map_err(|err| git_err(STASH_LOCATE_OPERATION, err))?;
        for index in 0..reflog.len() {
            let Some(entry) = reflog.get(index) else { continue };
            if entry.id_new().to_string() != target {
                continue;
            }
            let message = entry
                .message()
                .map_err(|err| git_err(STASH_LOCATE_OPERATION, err))?
                .ok_or_else(|| Error::Git {
                    operation: STASH_LOCATE_OPERATION,
                    detail: STASH_MESSAGE_MISSING.to_owned(),
                })?
                .to_owned();
            found = Some((index, message));
            break;
        }
    }
    drop(lock);
    let (index, message) = found.ok_or_else(|| Error::Git {
        operation: STASH_LOCATE_OPERATION,
        detail: format!("{STASH_OID_NOT_FOUND}: {target}"),
    })?;
    let created_ats = stash_created_ats(&repository)?;
    let (parent_oid, untracked_parent_oid) = stash_parent_oids(&repository, oid)?;
    Ok(StashEntry {
        index,
        oid: target,
        parent_oid,
        untracked_parent_oid,
        branch_name: branch_name_from_message(&message),
        message,
        created_at: created_ats.get(index).copied(),
    })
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
    if branch.is_empty() { None } else { Some(branch.to_string()) }
}
