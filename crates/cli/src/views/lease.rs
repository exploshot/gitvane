use super::{render_table, sanitize};
use workspace_runtime::repository_lease_admin::{RepositoryLeaseState, RepositoryLeaseView};

const TITLE: &str = "Leases";
const HEADERS: [&str; 6] = ["LEASE", "OWNER", "TASK", "FENCE", "STATE", "PATH"];
const EMPTY: &str = "Leases\nNo lease held.\n";

pub fn render(leases: &[RepositoryLeaseView]) -> String {
    if leases.is_empty() {
        return EMPTY.to_owned();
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
    render_table(TITLE, HEADERS, rows)
}

fn state_word(state: RepositoryLeaseState) -> &'static str {
    match state {
        RepositoryLeaseState::Active => "active",
        RepositoryLeaseState::Broken => "broken",
        RepositoryLeaseState::Released => "released",
    }
}
