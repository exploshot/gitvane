use git2::ErrorCode;
use git2::Oid;
use shared_errors::Error;

use crate::repository::{git_err, open_repository};

const RESOLVE_REVISION: &str = "resolve_revision";
const INVALID_REVISION: &str = "revision is invalid";
const RESOLVE_MERGE_BASE: &str = "resolve_merge_base";

pub fn resolve_revision(repo_path: &str, revision: &str) -> Result<String, Error> {
    if revision.is_empty()
        || revision.as_bytes().contains(&0)
        || revision.chars().any(char::is_control)
    {
        return Err(Error::Validation { reason: INVALID_REVISION.to_owned() });
    }
    let repo = open_repository(repo_path)?;
    let object = repo.revparse_single(revision).map_err(|error| match error.code() {
        ErrorCode::NotFound => Error::RevisionNotFound { revision: revision.to_owned() },
        ErrorCode::UnbornBranch | ErrorCode::InvalidSpec | ErrorCode::Invalid => {
            Error::Validation { reason: format!("{INVALID_REVISION}: {revision}") }
        }
        ErrorCode::Ambiguous => Error::RevisionAmbiguous { revision: revision.to_owned() },
        _ => git_err(RESOLVE_REVISION, error),
    })?;
    let commit = object.peel_to_commit().map_err(|error| match error.code() {
        ErrorCode::Peel | ErrorCode::NotFound | ErrorCode::InvalidSpec => {
            Error::RevisionNotCommit { revision: revision.to_owned() }
        }
        _ => git_err(RESOLVE_REVISION, error),
    })?;
    Ok(commit.id().to_string())
}

pub fn resolve_merge_base(
    repo_path: &str,
    base_sha: &str,
    head_sha: &str,
) -> Result<String, Error> {
    let base_oid = Oid::from_str(base_sha)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_REVISION}: {error}") })?;
    let head_oid = Oid::from_str(head_sha)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_REVISION}: {error}") })?;
    let repo = open_repository(repo_path)?;
    let base = repo.find_commit(base_oid).map_err(|error| git_err(RESOLVE_MERGE_BASE, error))?;
    let head = repo.find_commit(head_oid).map_err(|error| git_err(RESOLVE_MERGE_BASE, error))?;
    repo.merge_base(base.id(), head.id())
        .map(|oid| oid.to_string())
        .map_err(|error| git_err(RESOLVE_MERGE_BASE, error))
}
