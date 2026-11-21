use shared_errors::{Error, Result};
use shared_types::{
    RepositoryEndpoint, Worktree, WorktreeUnavailableReason, parse_repository_endpoint,
    repository_endpoint_uri,
};

const NOT_REMOTE_ENDPOINT: &str = "worktree listing endpoint is not remote";

pub fn remote_worktree_listing(
    endpoint: &str,
    current: &str,
    listed: Vec<Worktree>,
) -> Result<Vec<Worktree>> {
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
