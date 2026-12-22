use git2::{ErrorCode, ObjectType, Oid, Repository};
use shared_errors::Error;

use crate::repository::{git_err, open_repository};

const RESOLVE_REVISION: &str = "resolve_revision";
const MAX_REVISION_BYTES: usize = 4096;
const RESOLVE_MERGE_BASE: &str = "resolve_merge_base";
const IS_ANCESTOR: &str = "is_ancestor";
const MIN_OID_PREFIX_LENGTH: usize = 4;
const MISSING_COMMIT_SUMMARY: &str = "commit has no summary";
const COMMITS_BETWEEN: &str = "commits_between";
const FIRST_PARENT_ROOT: &str = "first_parent_root";
const SHALLOW_ROOT: &str = "shallow repository has no stable root commit";
const FIRST_PARENT_WALK: &str = "first_parent_window";
const FIRST_PARENT_SUMMARY_CHARS: usize = 1_024;

pub fn resolve_commit_oid_prefix(repo_path: &str, prefix: &str) -> Result<String, Error> {
    if !(MIN_OID_PREFIX_LENGTH..=crate::validation::MAX_OID_HEX_LEN).contains(&prefix.len())
        || !prefix.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::RevisionInvalid { revision: prefix.to_owned() });
    }
    let repo = open_repository(repo_path)?;
    let object = repo.find_object_by_prefix(prefix, None).map_err(|error| match error.code() {
        ErrorCode::NotFound => Error::RevisionNotFound { revision: prefix.to_owned() },
        ErrorCode::Ambiguous => Error::RevisionAmbiguous { revision: prefix.to_owned() },
        ErrorCode::InvalidSpec | ErrorCode::Invalid => {
            Error::RevisionInvalid { revision: prefix.to_owned() }
        }
        _ => git_err(RESOLVE_REVISION, error),
    })?;
    let commit = object
        .as_commit()
        .ok_or_else(|| Error::RevisionNotCommit { revision: prefix.to_owned() })?;
    Ok(commit.id().to_string())
}

pub(crate) fn revparse_checked<'repo>(
    repo: &'repo git2::Repository,
    revision: &str,
) -> Result<git2::Object<'repo>, Error> {
    if revision.is_empty()
        || revision.len() > MAX_REVISION_BYTES
        || revision.chars().any(char::is_control)
    {
        return Err(Error::RevisionInvalid { revision: revision.to_owned() });
    }
    repo.revparse_single(revision).map_err(|error| match error.code() {
        ErrorCode::NotFound => Error::RevisionNotFound { revision: revision.to_owned() },
        ErrorCode::UnbornBranch | ErrorCode::InvalidSpec | ErrorCode::Invalid => {
            Error::RevisionInvalid { revision: revision.to_owned() }
        }
        ErrorCode::Ambiguous => Error::RevisionAmbiguous { revision: revision.to_owned() },
        _ => git_err(RESOLVE_REVISION, error),
    })
}

pub(crate) fn revparse_peeled<'repo>(
    repo: &'repo git2::Repository,
    revision: &str,
    kind: ObjectType,
) -> Result<git2::Object<'repo>, Error> {
    revparse_checked(repo, revision)?.peel(kind).map_err(|error| match error.code() {
        ErrorCode::Peel | ErrorCode::NotFound | ErrorCode::InvalidSpec => {
            Error::RevisionNotCommit { revision: revision.to_owned() }
        }
        _ => git_err(RESOLVE_REVISION, error),
    })
}

pub fn resolve_head_commit(repo_path: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let head = match repo.head() {
        Ok(head) => head,
        Err(error) if error.code() == ErrorCode::UnbornBranch => return Ok(None),
        Err(error) => return Err(git_err(RESOLVE_REVISION, error)),
    };
    let commit = head.peel_to_commit().map_err(|error| git_err(RESOLVE_REVISION, error))?;
    Ok(Some(commit.id().to_string()))
}

pub fn resolve_revision(repo_path: &str, revision: &str) -> Result<String, Error> {
    let repo = open_repository(repo_path)?;
    Ok(revparse_peeled(&repo, revision, ObjectType::Commit)?.id().to_string())
}

pub fn first_parent_root(repo_path: &str, revision: &str) -> Result<String, Error> {
    let repo = open_repository(repo_path)?;
    if repo.is_shallow() {
        return Err(Error::Validation { reason: SHALLOW_ROOT.to_owned() });
    }
    let tip = revparse_peeled(&repo, revision, ObjectType::Commit)?.id();
    let root = first_parent_walk(&repo, tip, FIRST_PARENT_ROOT)?
        .last()
        .ok_or_else(|| Error::RevisionNotCommit { revision: revision.to_owned() })?
        .map_err(|error| git_err(FIRST_PARENT_ROOT, error))?;
    Ok(root.to_string())
}

fn first_parent_walk<'repo>(
    repo: &'repo Repository,
    tip: Oid,
    operation: &'static str,
) -> Result<git2::Revwalk<'repo>, Error> {
    let mut walk = repo.revwalk().map_err(|error| git_err(operation, error))?;
    walk.simplify_first_parent().map_err(|error| git_err(operation, error))?;
    walk.push(tip).map_err(|error| git_err(operation, error))?;
    Ok(walk)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstParentCommit {
    pub sha: String,
    pub summary: String,
    pub author_time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstParentWindow {
    pub commits: Vec<FirstParentCommit>,
    pub truncated: bool,
}

pub fn first_parent_window(
    repo_path: &str,
    commit_sha: &str,
    limit: usize,
) -> Result<FirstParentWindow, Error> {
    let repo = open_repository(repo_path)?;
    let oid = parse_oid(&repo, commit_sha)?;
    let walk = first_parent_walk(&repo, oid, FIRST_PARENT_WALK)?;
    let mut commits = Vec::new();
    let mut truncated = false;
    for next in walk {
        let id = next.map_err(|error| git_err(FIRST_PARENT_WALK, error))?;
        if commits.len() == limit {
            truncated = true;
            break;
        }
        let commit = repo.find_commit(id).map_err(|error| git_err(FIRST_PARENT_WALK, error))?;
        commits.push(FirstParentCommit {
            sha: id.to_string(),
            summary: String::from_utf8_lossy(
                commit.summary_bytes().ok_or_else(|| Error::Validation {
                    reason: MISSING_COMMIT_SUMMARY.to_owned(),
                })?,
            )
            .chars()
            .take(FIRST_PARENT_SUMMARY_CHARS)
            .collect(),
            author_time: commit.author().when().seconds(),
        });
    }
    Ok(FirstParentWindow { commits, truncated })
}

pub fn resolve_merge_base(
    repo_path: &str,
    base_sha: &str,
    head_sha: &str,
) -> Result<String, Error> {
    let repo = open_repository(repo_path)?;
    let base_oid = parse_oid(&repo, base_sha)?;
    let head_oid = parse_oid(&repo, head_sha)?;
    require_commits(&repo, [base_oid, head_oid], RESOLVE_MERGE_BASE)?;
    repo.merge_base(base_oid, head_oid).map(|oid| oid.to_string()).map_err(|error| {
        missing_revision(format!("{base_oid}...{head_oid}"), RESOLVE_MERGE_BASE, error)
    })
}

fn missing_revision(revision: String, operation: &'static str, error: git2::Error) -> Error {
    match error.code() {
        ErrorCode::NotFound => Error::RevisionNotFound { revision },
        _ => git_err(operation, error),
    }
}

fn require_commits(
    repo: &Repository,
    oids: [Oid; 2],
    operation: &'static str,
) -> Result<(), Error> {
    for oid in oids {
        repo.find_commit(oid)
            .map_err(|error| missing_revision(oid.to_string(), operation, error))?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeCommit {
    pub sha: String,
    pub is_merge: bool,
}

pub fn commits_between(
    repo_path: &str,
    base_sha: &str,
    head_sha: &str,
    limit: usize,
) -> Result<Option<Vec<RangeCommit>>, Error> {
    let repo = open_repository(repo_path)?;
    let base = parse_oid(&repo, base_sha)?;
    let head = parse_oid(&repo, head_sha)?;
    require_commits(&repo, [base, head], COMMITS_BETWEEN)?;
    let failed = |error: git2::Error| git_err(COMMITS_BETWEEN, error);
    let mut walk = repo.revwalk().map_err(failed)?;
    walk.push(head).map_err(failed)?;
    walk.hide(base).map_err(failed)?;
    let mut commits = Vec::new();
    for oid in walk {
        if commits.len() == limit {
            return Ok(None);
        }
        let oid = oid.map_err(failed)?;
        let is_merge = repo.find_commit(oid).map_err(failed)?.parent_count() > 1;
        commits.push(RangeCommit { sha: oid.to_string(), is_merge });
    }
    Ok(Some(commits))
}

pub fn is_ancestor(
    repo_path: &str,
    ancestor_sha: &str,
    descendant_sha: &str,
) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let ancestor = parse_oid(&repo, ancestor_sha)?;
    let descendant = parse_oid(&repo, descendant_sha)?;
    reachable_from_head(&repo, descendant, ancestor, IS_ANCESTOR)
}

fn parse_oid(repo: &Repository, sha: &str) -> Result<Oid, Error> {
    crate::validation::parse_repository_oid(repo, sha)
        .map_err(|_| Error::RevisionInvalid { revision: sha.to_owned() })
}

pub(crate) fn reachable_from_head(
    repository: &Repository,
    head: Oid,
    target: Oid,
    operation: &'static str,
) -> Result<bool, Error> {
    if head == target {
        return Ok(true);
    }
    repository.graph_descendant_of(head, target).map_err(|err| git_err(operation, err))
}
