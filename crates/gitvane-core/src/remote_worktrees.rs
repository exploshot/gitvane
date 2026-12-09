use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::endpoint::is_remote_endpoint;
use shared_types::{
    RepositoryEndpoint, Worktree, WorktreeUnavailableReason, parse_repository_endpoint,
    repository_endpoint_uri,
};

pub const WORKTREE_STATE_MISSING: &str = "The worktree state read returned no state";
const NOT_REMOTE_ENDPOINT: &str = "worktree listing endpoint is not remote";

fn mark_current(endpoint: &str, current: &str, listed: Vec<Worktree>) -> Result<Vec<Worktree>> {
    let RepositoryEndpoint::Remote { host, port, .. } = parse_repository_endpoint(endpoint)? else {
        return Err(Error::Validation { reason: NOT_REMOTE_ENDPOINT.to_owned() });
    };
    listed
        .into_iter()
        .map(|worktree| {
            if worktree.path == current {
                return Ok(Worktree { path: endpoint.to_owned(), ..worktree });
            }
            let uri = repository_endpoint_uri(&RepositoryEndpoint::Remote {
                host: host.clone(),
                port,
                path: worktree.path.clone(),
            })?;
            let unavailable_reason =
                worktree.unavailable_reason.or(Some(WorktreeUnavailableReason::Missing));
            Ok(Worktree { path: uri, unavailable_reason, ..worktree })
        })
        .collect()
}

pub fn remote_worktree_listing(path: &Path, read: Result<Vec<Worktree>>) -> Result<Vec<Worktree>> {
    let Some(endpoint) = path.to_str().filter(|text| is_remote_endpoint(text)) else {
        return read;
    };
    let listed = read?;
    let current = listed
        .iter()
        .find(|worktree| worktree.is_current)
        .map(|worktree| worktree.path.clone())
        .ok_or_else(|| Error::Validation { reason: WORKTREE_STATE_MISSING.to_owned() })?;
    mark_current(endpoint, &current, listed)
}
