use std::collections::BTreeSet;

use git_engine::{
    CredentialSource, ReviewCommitFetch, ReviewDiffFileEvidence, ReviewDiffInventoryFile,
    fetch_missing_review_commits, list_remotes, missing_review_commits, review_commit_pair_present,
};
use shared_errors::{Error, Result, ReviewCaptureRejection, ReviewRepositoryRejection};
use shared_types::{DiffFileStatus, RemoteRepositoryKey, validate_oid, validate_repository_path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInventorySnapshot {
    pub repository_id: String,
    pub target_ref: String,
    pub target_tip: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInventoryFence {
    pub base_oid: String,
    pub before: ReviewInventorySnapshot,
    pub after: ReviewInventorySnapshot,
    pub provider_complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ReviewInventorySelection {
    Provider,
    Local,
}

fn refused(reason: ReviewCaptureRejection) -> Error {
    Error::ReviewCapture { reason }
}

enum CommitPairProbe {
    Present,
    Missing,
    Unavailable(Error),
}

enum LocalInventoryProbe {
    Present,
    Unavailable(Error),
}

fn probe_commit_pair(path: &str, base_oid: &str, head_oid: &str) -> CommitPairProbe {
    match review_commit_pair_present(path, base_oid, head_oid) {
        Ok(true) => CommitPairProbe::Present,
        Ok(false) => CommitPairProbe::Missing,
        Err(error) => CommitPairProbe::Unavailable(error),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalReviewFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub status: DiffFileStatus,
    pub additions: usize,
    pub deletions: usize,
}

fn review_path(bytes: &[u8]) -> Result<String> {
    let path = std::str::from_utf8(bytes).map_err(|_| Error::Validation {
        reason: "local review diff path is not UTF-8".to_owned(),
    })?;
    validate_repository_path(path, "local review diff path")?;
    Ok(path.to_owned())
}

pub fn local_review_files(
    path: &str,
    base_oid: &str,
    head_oid: &str,
) -> Result<Vec<LocalReviewFile>> {
    validate_oid(base_oid, "review base oid")?;
    validate_oid(head_oid, "review head oid")?;
    let inventory =
        ReviewDiffFileEvidence::exact_tree_to_tree_review_inventory(path, base_oid, head_oid)?;
    local_files_from_inventory(inventory)
}

fn local_files_from_inventory(
    inventory: Vec<ReviewDiffInventoryFile>,
) -> Result<Vec<LocalReviewFile>> {
    if inventory.is_empty() {
        return Err(refused(ReviewCaptureRejection::LocalComparisonUnavailable));
    }
    let mut paths = BTreeSet::new();
    let mut files = Vec::with_capacity(inventory.len());
    for file in inventory {
        let current = if file.status == DiffFileStatus::Deleted {
            file.old_path.as_deref()
        } else {
            file.new_path.as_deref().or(file.old_path.as_deref())
        }
        .ok_or_else(|| Error::Validation {
            reason: "local review diff path is absent".to_owned(),
        })?;
        let current = review_path(current)?;
        if !paths.insert(current.clone()) {
            return Err(Error::Validation {
                reason: "local review diff repeats a path".to_owned(),
            });
        }
        let previous_path = match (&file.old_path, &file.new_path) {
            (Some(old), Some(new)) if old != new => Some(review_path(old)?),
            _ => None,
        };
        files.push(LocalReviewFile {
            path: current,
            previous_path,
            status: file.status,
            additions: file.added_lines,
            deletions: file.deleted_lines,
        });
    }
    Ok(files)
}

fn probe_local_inventory(path: &str, base_oid: &str, head_oid: &str) -> LocalInventoryProbe {
    match probe_local_files(path, base_oid, head_oid) {
        Ok(()) => LocalInventoryProbe::Present,
        Err(error) => LocalInventoryProbe::Unavailable(error),
    }
}

fn probe_local_files(path: &str, base_oid: &str, head_oid: &str) -> Result<()> {
    validate_oid(base_oid, "review base oid")?;
    validate_oid(head_oid, "review head oid")?;
    let inventory = ReviewDiffFileEvidence::tree_to_tree_changed_paths(path, base_oid, head_oid)?;
    local_files_from_inventory(inventory).map(drop)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewCommitFetchOutcome {
    AlreadyPresent,
    Fetched,
    NoMatchingRemote,
}

pub(crate) fn matching_remote_name(path: &str, remote_url: &str) -> Result<Option<String>> {
    let Ok(expected) = RemoteRepositoryKey::parse(remote_url) else {
        return Ok(None);
    };
    Ok(list_remotes(path)?
        .into_iter()
        .find(|remote| {
            RemoteRepositoryKey::parse(&remote.sanitized_url).ok().as_ref() == Some(&expected)
        })
        .map(|remote| remote.name))
}

pub fn fetch_review_commits(
    path: &str,
    remote_url: &str,
    commit_sources: &[(String, String)],
    credentials: &dyn CredentialSource,
) -> Result<ReviewCommitFetchOutcome> {
    let commit_oids: Vec<_> = commit_sources.iter().map(|(_, oid)| oid.clone()).collect();
    if missing_review_commits(path, &commit_oids)?.is_empty() {
        return Ok(ReviewCommitFetchOutcome::AlreadyPresent);
    }
    match matching_remote_name(path, remote_url)? {
        Some(remote_name) => {
            fetch_review_commits_from(path, &remote_name, commit_sources, credentials)
        }
        None => Ok(ReviewCommitFetchOutcome::NoMatchingRemote),
    }
}

pub fn fetch_review_commits_from(
    path: &str,
    remote_name: &str,
    commit_sources: &[(String, String)],
    credentials: &dyn CredentialSource,
) -> Result<ReviewCommitFetchOutcome> {
    let commit_oids: Vec<_> = commit_sources.iter().map(|(_, oid)| oid.clone()).collect();
    let mut outstanding = missing_review_commits(path, &commit_oids)?;
    if outstanding.is_empty() {
        return Ok(ReviewCommitFetchOutcome::AlreadyPresent);
    }
    for (source_ref, commit_oid) in commit_sources {
        if !outstanding.contains(commit_oid) {
            continue;
        }
        outstanding = fetch_missing_review_commits(
            path,
            &ReviewCommitFetch {
                remote_name: remote_name.to_owned(),
                source_ref: source_ref.clone(),
                commit_oids: outstanding,
            },
            credentials,
        )?;
        if outstanding.is_empty() {
            return Ok(ReviewCommitFetchOutcome::Fetched);
        }
    }
    Err(Error::ReviewRepository { reason: ReviewRepositoryRejection::MissingCommit })
}

pub fn select_review_inventory(
    fence: &ReviewInventoryFence,
    linked_repository: Option<&str>,
) -> Result<ReviewInventorySelection> {
    if fence.before != fence.after {
        return Err(refused(ReviewCaptureRejection::FenceChangedDuringCapture));
    }
    let base_oid = fence.base_oid.as_str();
    let head_oid = fence.before.head_oid.as_str();
    validate_oid(base_oid, "review base oid")?;
    validate_oid(head_oid, "review head oid")?;
    let incomplete = !fence.provider_complete;
    let Some(path) = linked_repository else {
        return if incomplete {
            Err(refused(ReviewCaptureRejection::LocalRepositoryRequired))
        } else {
            Ok(ReviewInventorySelection::Provider)
        };
    };
    match probe_commit_pair(path, base_oid, head_oid) {
        CommitPairProbe::Present => {}
        CommitPairProbe::Missing if incomplete => {
            return Err(refused(ReviewCaptureRejection::LocalComparisonUnavailable));
        }
        CommitPairProbe::Missing => return Ok(ReviewInventorySelection::Provider),
        CommitPairProbe::Unavailable(error) if incomplete => {
            eprintln!("linked repository unavailable for review inventory: {error}");
            return Err(refused(ReviewCaptureRejection::LocalComparisonUnavailable));
        }
        CommitPairProbe::Unavailable(error) => {
            eprintln!("linked repository unavailable for review inventory: {error}");
            return Ok(ReviewInventorySelection::Provider);
        }
    };
    match probe_local_inventory(path, base_oid, head_oid) {
        LocalInventoryProbe::Present => Ok(ReviewInventorySelection::Local),
        LocalInventoryProbe::Unavailable(error) if incomplete => {
            eprintln!("linked repository unavailable for review inventory: {error}");
            Err(refused(ReviewCaptureRejection::LocalComparisonUnavailable))
        }
        LocalInventoryProbe::Unavailable(error) => {
            eprintln!("linked repository unavailable for review inventory: {error}");
            Ok(ReviewInventorySelection::Provider)
        }
    }
}
