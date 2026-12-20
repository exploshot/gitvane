use git2::{ErrorCode, ObjectType, Oid, Sort, TreeWalkMode, TreeWalkResult};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::history_purge::RefScope;
use shared_types::repository_insights::SIZE_INSIGHT_PATH_BYTES;
use std::collections::HashSet;

use crate::history_purge::{commit_target, selected_refs};
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "history_blob_headers";
const MAX_COMMITS: usize = 200_000;
pub const PATH_UNAVAILABLE: &str = "history contains a path that cannot be represented";
const SCAN_LIMIT: &str = "history size scan exceeds its commit limit";
const FIELD_SEPARATOR: u8 = 0;
const REPOSITORY_ID_UNAVAILABLE: &str = "repository path is not UTF-8";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryBlobSnapshot {
    pub repository_id: String,
    pub digest: String,
    pub head_oid: Option<String>,
    pub tips: Vec<String>,
    pub shallow: bool,
}

pub struct HistoryBlobHeader<'a> {
    pub path: &'a str,
    pub oid: Oid,
    pub size_bytes: u64,
    pub commit_oid: Oid,
    pub at_head: bool,
    pub reachable_at_head: bool,
}

pub fn capture_history_blob_snapshot(
    repo_path: &str,
    scope: &RefScope,
) -> Result<HistoryBlobSnapshot> {
    let repository = open_repository(repo_path)?;
    let repository_id = repository.path().to_str().ok_or_else(|| Error::Git {
        operation: OPERATION,
        detail: REPOSITORY_ID_UNAVAILABLE.to_owned(),
    })?;
    let head_oid = match repository.head() {
        Ok(head) => Some(head.peel_to_commit().map_err(|error| git_err(OPERATION, error))?.id()),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let references =
        if head_oid.is_some() { selected_refs(&repository, scope)? } else { Vec::new() };
    let mut hasher = Sha256::new();
    let mut tips = Vec::with_capacity(references.len());
    for (name, oid) in &references {
        hasher.update(name.as_bytes());
        hasher.update([FIELD_SEPARATOR]);
        hasher.update(oid.as_bytes());
        hasher.update([FIELD_SEPARATOR]);
        if let Some(commit) = commit_target(&repository, *oid)? {
            tips.push(commit.to_string());
        }
    }
    if let Some(head) = head_oid.as_ref() {
        hasher.update(head.as_bytes());
    }
    let shallow = repository.is_shallow();
    Ok(HistoryBlobSnapshot {
        repository_id: repository_id.to_owned(),
        digest: format!("{:x}", hasher.finalize()),
        head_oid: head_oid.map(|oid| oid.to_string()),
        tips,
        shallow,
    })
}

pub fn walk_history_blob_headers(
    repo_path: &str,
    snapshot: &HistoryBlobSnapshot,
    checkpoint: &impl Fn() -> Result<()>,
    visit: &mut impl FnMut(HistoryBlobHeader<'_>) -> Result<()>,
) -> Result<bool> {
    let repository = open_repository(repo_path)?;
    let head = snapshot
        .head_oid
        .as_deref()
        .map(|oid| crate::validation::parse_repository_oid(&repository, oid))
        .transpose()
        .map_err(|error| git_err(OPERATION, error))?;
    let mut head_paths = std::collections::HashMap::new();
    let mut head_blobs = HashSet::new();
    if let Some(head_oid) = head {
        let head_commit =
            repository.find_commit(head_oid).map_err(|error| git_err(OPERATION, error))?;
        let head_tree = head_commit.tree().map_err(|error| git_err(OPERATION, error))?;
        let mut failure = None;
        let walked = head_tree.walk(TreeWalkMode::PreOrder, |root, entry| {
            if let Err(error) = checkpoint() {
                failure = Some(error);
                return TreeWalkResult::Abort;
            }
            if entry.kind() == Some(ObjectType::Blob) {
                head_blobs.insert(entry.id());
                match entry.name() {
                    Ok(name) => {
                        head_paths.insert(format!("{root}{name}"), entry.id());
                    }
                    Err(_) => {
                        failure = Some(path_unavailable());
                        return TreeWalkResult::Abort;
                    }
                }
            }
            TreeWalkResult::Ok
        });
        if let Some(error) = failure {
            return Err(error);
        }
        walked.map_err(|error| git_err(OPERATION, error))?;
    }
    let odb = repository.odb().map_err(|error| git_err(OPERATION, error))?;
    let mut walk = repository.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|error| git_err(OPERATION, error))?;
    for tip in &snapshot.tips {
        let oid = crate::validation::parse_repository_oid(&repository, tip)
            .map_err(|error| git_err(OPERATION, error))?;
        walk.push(oid).map_err(|error| git_err(OPERATION, error))?;
    }
    let mut commits = 0usize;
    for next in walk {
        checkpoint()?;
        commits = commits.checked_add(1).ok_or_else(scan_limit)?;
        if commits > MAX_COMMITS {
            return Ok(false);
        }
        let oid = next.map_err(|error| git_err(OPERATION, error))?;
        let commit = repository.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        let tree = commit.tree().map_err(|error| git_err(OPERATION, error))?;
        let mut failure = None;
        let walked = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
            if entry.kind() != Some(ObjectType::Blob) {
                return TreeWalkResult::Ok;
            }
            let outcome = (|| {
                checkpoint()?;
                let name = entry.name().map_err(|_| path_unavailable())?;
                let path = format!("{root}{name}");
                if path.len() > SIZE_INSIGHT_PATH_BYTES
                    || path.chars().any(char::is_control)
                    || path.trim() != path
                    || path.contains('\\')
                    || path.split('/').any(|segment| matches!(segment, "" | "." | ".."))
                {
                    return Err(path_unavailable());
                }
                let (size, kind) =
                    odb.read_header(entry.id()).map_err(|error| git_err(OPERATION, error))?;
                if kind != ObjectType::Blob {
                    return Err(Error::Git {
                        operation: OPERATION,
                        detail: "tree entry does not resolve to a blob".to_owned(),
                    });
                }
                let size_bytes = u64::try_from(size).map_err(|_| scan_limit())?;
                let at_head = head_paths.get(&path) == Some(&entry.id());
                let reachable_at_head = head_blobs.contains(&entry.id());
                visit(HistoryBlobHeader {
                    path: &path,
                    oid: entry.id(),
                    size_bytes,
                    commit_oid: oid,
                    at_head,
                    reachable_at_head,
                })
            })();
            match outcome {
                Ok(()) => TreeWalkResult::Ok,
                Err(error) => {
                    failure = Some(error);
                    TreeWalkResult::Abort
                }
            }
        });
        if let Some(error) = failure {
            return Err(error);
        }
        walked.map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(true)
}

fn scan_limit() -> Error {
    Error::Validation { reason: SCAN_LIMIT.to_owned() }
}

fn path_unavailable() -> Error {
    Error::Validation { reason: PATH_UNAVAILABLE.to_owned() }
}
