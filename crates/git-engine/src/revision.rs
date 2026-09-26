use git2::ErrorCode;
use shared_errors::Error;

use crate::repository::{git_err, open_repository};

const RESOLVE_REVISION: &str = "resolve_revision";
const INVALID_REVISION: &str = "revision is invalid";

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

pub fn resolve_log_revision_for_resume(repo_path: &str, revision: &str) -> Result<String, Error> {
    if revision.is_empty()
        || revision.as_bytes().contains(&0)
        || revision.chars().any(char::is_control)
    {
        return Err(Error::Validation { reason: INVALID_REVISION.to_owned() });
    }
    if crate::validation::is_canonical_oid(revision) {
        return Ok(revision.to_owned());
    }
    let repo = open_repository(repo_path)?;
    let reference = match repo.resolve_reference_from_short_name(revision) {
        Ok(reference) => reference,
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::InvalidSpec) => {
            return resolve_revision(repo_path, revision);
        }
        Err(error) => return Err(git_err(RESOLVE_REVISION, error)),
    };
    let direct = reference.resolve().map_err(|error| git_err(RESOLVE_REVISION, error))?;
    if direct.is_tag() {
        let commit = direct.peel_to_commit().map_err(|error| match error.code() {
            ErrorCode::Peel | ErrorCode::NotFound | ErrorCode::InvalidSpec => {
                Error::RevisionNotCommit { revision: revision.to_owned() }
            }
            _ => git_err(RESOLVE_REVISION, error),
        })?;
        return Ok(commit.id().to_string());
    }
    let target = direct
        .target()
        .ok_or_else(|| Error::Validation { reason: format!("{INVALID_REVISION}: {revision}") })?;
    Ok(target.to_string())
}
