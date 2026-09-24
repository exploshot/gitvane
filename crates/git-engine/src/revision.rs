use git2::ErrorCode;
use shared_errors::Error;

use crate::repository::{git_err, open_repository};

const RESOLVE_REVISION: &str = "resolve_revision";
const INVALID_REVISION: &str = "revision is invalid";
const UNKNOWN_REVISION: &str = "unknown revision";
const AMBIGUOUS_REVISION: &str = "ambiguous revision";
const NON_COMMIT_REVISION: &str = "revision does not resolve to a commit";

pub fn resolve_revision(repo_path: &str, revision: &str) -> Result<String, Error> {
    if revision.is_empty()
        || revision.as_bytes().contains(&0)
        || revision.chars().any(char::is_control)
    {
        return Err(Error::Validation { reason: INVALID_REVISION.to_owned() });
    }
    let repo = open_repository(repo_path)?;
    let object = repo.revparse_single(revision).map_err(|error| match error.code() {
        ErrorCode::NotFound
        | ErrorCode::UnbornBranch
        | ErrorCode::InvalidSpec
        | ErrorCode::Invalid => {
            Error::Validation { reason: format!("{UNKNOWN_REVISION}: {revision}") }
        }
        ErrorCode::Ambiguous => {
            Error::Validation { reason: format!("{AMBIGUOUS_REVISION}: {revision}") }
        }
        _ => git_err(RESOLVE_REVISION, error),
    })?;
    let commit = object.peel_to_commit().map_err(|error| match error.code() {
        ErrorCode::Peel | ErrorCode::NotFound | ErrorCode::InvalidSpec => {
            Error::Validation { reason: format!("{NON_COMMIT_REVISION}: {revision}") }
        }
        _ => git_err(RESOLVE_REVISION, error),
    })?;
    Ok(commit.id().to_string())
}
