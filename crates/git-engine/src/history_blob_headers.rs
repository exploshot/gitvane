use git2::{ErrorCode, ObjectType, Oid, Sort, TreeWalkMode, TreeWalkResult};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::repository_insights::SIZE_INSIGHT_PATH_BYTES;

use crate::repository::{git_err, open_repository};

const OPERATION: &str = "history_blob_headers";
const MAX_COMMITS: usize = 200_000;
pub const PATH_UNAVAILABLE: &str = "history contains a path that cannot be represented";
pub const WORKTREE_UNAVAILABLE: &str = "history contains an unavailable worktree";
const SCAN_LIMIT: &str = "history size scan exceeds its commit limit";
const FIELD_SEPARATOR: u8 = 0;
const WORKTREE_TIP_PREFIX: &str = "worktree:";
const REPOSITORY_ID_UNAVAILABLE: &str = "repository path is not UTF-8";
const REFERENCE_NAME_UNAVAILABLE: &str = "reference name is not UTF-8";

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
}

pub fn capture_history_blob_snapshot(repo_path: &str) -> Result<HistoryBlobSnapshot> {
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
    let mut references = Vec::new();
    for next in repository.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = next.map_err(|error| git_err(OPERATION, error))?;
        let name = reference.name().ok_or_else(|| Error::Git {
            operation: OPERATION,
            detail: REFERENCE_NAME_UNAVAILABLE.to_owned(),
        })?;
        let object = reference.peel(ObjectType::Any).map_err(|error| git_err(OPERATION, error))?;
        if object.kind() == Some(ObjectType::Commit) {
            references.push((name.to_owned(), object.id()));
        }
    }
    for worktree in crate::list_worktrees(repo_path).map_err(|_| worktree_unavailable())? {
        if worktree.unavailable_reason.is_some() {
            return Err(worktree_unavailable());
        }
        if let Some(head) = worktree.head_oid {
            let oid = Oid::from_str(&head).map_err(|_| worktree_unavailable())?;
            references.push((format!("{WORKTREE_TIP_PREFIX}{}", worktree.path), oid));
        }
    }
    references.sort_unstable();
    let mut hasher = Sha256::new();
    let mut tips = Vec::with_capacity(references.len() + usize::from(head_oid.is_some()));
    for (name, oid) in &references {
        hasher.update(name.as_bytes());
        hasher.update([FIELD_SEPARATOR]);
        hasher.update(oid.as_bytes());
        hasher.update([FIELD_SEPARATOR]);
        tips.push(oid.to_string());
    }
    if let Some(head) = head_oid.as_ref() {
        hasher.update(head.as_bytes());
        tips.push(head.to_string());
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
        .map(Oid::from_str)
        .transpose()
        .map_err(|error| git_err(OPERATION, error))?;
    let odb = repository.odb().map_err(|error| git_err(OPERATION, error))?;
    let mut walk = repository.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|error| git_err(OPERATION, error))?;
    for tip in &snapshot.tips {
        let oid = Oid::from_str(tip).map_err(|error| git_err(OPERATION, error))?;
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
        let at_head = head.as_ref() == Some(&oid);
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
                visit(HistoryBlobHeader {
                    path: &path,
                    oid: entry.id(),
                    size_bytes,
                    commit_oid: oid,
                    at_head,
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

fn worktree_unavailable() -> Error {
    Error::Validation { reason: WORKTREE_UNAVAILABLE.to_owned() }
}
