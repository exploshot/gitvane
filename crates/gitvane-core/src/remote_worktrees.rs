use std::path::Path;
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::endpoint::is_remote_endpoint;
use shared_types::{
    RepositoryEndpoint, Worktree, WorktreeUnavailableReason, parse_repository_endpoint,
    repository_endpoint_uri,
};

use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::reads::{ReadOperation, ReadResult};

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

pub async fn remote_worktree_listing(
    session: &Arc<DashboardSession>,
    path: &Path,
    read: Result<Vec<Worktree>>,
) -> Result<Vec<Worktree>> {
    let Some(endpoint) = path.to_str().filter(|text| is_remote_endpoint(text)) else {
        return read;
    };
    let listed = read?;
    let probe = ReadOperation::WorktreeStates {
        paths: listed
            .iter()
            .filter(|worktree| !worktree.prunable && worktree.unavailable_reason.is_none())
            .map(|worktree| worktree.path.clone())
            .collect(),
    };
    let states =
        ReadResult::into_get_worktree_states(session.read(path.to_path_buf(), probe).await?)?;
    let mut first_failure = None;
    for read in states {
        match (read.state, read.error) {
            (Some(state), _) if state.worktree.is_current => {
                return mark_current(endpoint, &state.worktree.path, listed);
            }
            (None, Some(detail)) => {
                first_failure.get_or_insert(detail);
            }
            _ => {}
        }
    }
    let reason = match first_failure {
        Some(detail) => detail,
        None => WORKTREE_STATE_MISSING.to_owned(),
    };
    Err(Error::Validation { reason })
}
