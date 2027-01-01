use git2::Sort;
use shared_errors::Error;

use crate::purge_repack::shallow_boundaries;
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "read_changelog_commits";
const MAX_COMMITS: usize = 10_000;
const MAX_MESSAGE_BYTES: usize = 128 * 1024;
const MAX_TOTAL_MESSAGE_BYTES: usize = 2 * 1024 * 1024;
const INVALID_MESSAGE: &str = "commit message is not valid UTF-8";
const INVALID_RANGE: &str = "changelog from revision must be an ancestor of to revision";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ChangelogCommit {
    pub oid: String,
    pub message: String,
    pub is_merge: bool,
}

pub fn read_changelog_commits(
    repo_path: &str,
    from_ref: &str,
    to_ref: &str,
) -> Result<Vec<ChangelogCommit>, Error> {
    let from = crate::revision::resolve_revision(repo_path, from_ref)?;
    let to = crate::revision::resolve_revision(repo_path, to_ref)?;
    let repository = open_repository(repo_path)?;
    let from_oid = crate::validation::parse_repository_oid(&repository, &from)
        .map_err(|error| git_err(OPERATION, error))?;
    let to_oid = crate::validation::parse_repository_oid(&repository, &to)
        .map_err(|error| git_err(OPERATION, error))?;
    if from_oid != to_oid
        && !repository
            .graph_descendant_of(to_oid, from_oid)
            .map_err(|error| git_err(OPERATION, error))?
    {
        return Err(Error::Validation { reason: INVALID_RANGE.to_owned() });
    }
    let mut walk = repository.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME).map_err(|error| git_err(OPERATION, error))?;
    walk.push(to_oid).map_err(|error| git_err(OPERATION, error))?;
    walk.hide(from_oid).map_err(|error| git_err(OPERATION, error))?;
    let cut = shallow_boundaries(&repository)?;
    let mut commits = Vec::new();
    let mut total_message_bytes = 0usize;
    for oid in walk {
        if commits.len() == MAX_COMMITS {
            return Err(Error::OutputLimitExceeded { operation: OPERATION, limit: MAX_COMMITS });
        }
        let oid = oid.map_err(|error| git_err(OPERATION, error))?;
        if cut.contains(&oid) {
            return Err(Error::HistoryNotHere);
        }
        let commit = repository.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        let message_bytes = commit.message_bytes();
        if message_bytes.len() > MAX_MESSAGE_BYTES {
            return Err(Error::OutputLimitExceeded {
                operation: OPERATION,
                limit: MAX_MESSAGE_BYTES,
            });
        }
        total_message_bytes = total_message_bytes.saturating_add(message_bytes.len());
        if total_message_bytes > MAX_TOTAL_MESSAGE_BYTES {
            return Err(Error::OutputLimitExceeded {
                operation: OPERATION,
                limit: MAX_TOTAL_MESSAGE_BYTES,
            });
        }
        let message = std::str::from_utf8(message_bytes)
            .map_err(|_| Error::Git { operation: OPERATION, detail: INVALID_MESSAGE.to_owned() })?;
        commits.push(ChangelogCommit {
            oid: oid.to_string(),
            message: message.to_owned(),
            is_merge: commit.parent_count() > 1,
        });
    }
    Ok(commits)
}
