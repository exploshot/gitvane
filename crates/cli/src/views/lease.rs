use super::{render_table, sanitize};
use crate::copy;
use workspace_runtime::repository_lease_admin::{RepositoryLeaseState, RepositoryLeaseView};

pub fn render(leases: &[RepositoryLeaseView]) -> String {
    if leases.is_empty() {
        return format!("{}\n{}\n", copy::LEASE_TITLE, copy::LEASE_NONE);
    }
    let rows = leases
        .iter()
        .map(|lease| {
            [
                sanitize(&lease.lease_id),
                sanitize(&lease.owner),
                sanitize(&lease.task_id),
                lease.fence.to_string(),
                state_word(lease.state).to_owned(),
                sanitize(&lease.worktree_path.display().to_string()),
            ]
        })
        .collect();
    let headers = [
        copy::LEASE_HEADER_LEASE.as_str(),
        copy::LEASE_HEADER_OWNER.as_str(),
        copy::LEASE_HEADER_TASK.as_str(),
        copy::LEASE_HEADER_FENCE.as_str(),
        copy::COMMON_STATE_HEADER.as_str(),
        copy::COMMON_PATH_HEADER.as_str(),
    ];
    render_table(&copy::LEASE_TITLE, headers, rows)
}

fn state_word(state: RepositoryLeaseState) -> &'static str {
    match state {
        RepositoryLeaseState::Active => "active",
        RepositoryLeaseState::Broken => "broken",
        RepositoryLeaseState::Released => "released",
    }
}
