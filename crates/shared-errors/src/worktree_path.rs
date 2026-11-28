const OCCUPIED_SUFFIX: &str = "is already a registered worktree";
const MISSING_SUFFIX: &str = "is a registered worktree whose folder is missing; run gv worktree prune, after gv worktree unlock if it is locked";
const BRANCH_DETAIL: &str = "branch";
const DETACHED_DETAIL: &str = "detached HEAD";
const HEAD_DETAIL: &str = "HEAD";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreePathState {
    Occupied,
    Missing,
}

pub fn registered_worktree_message(
    operation: &str,
    state: WorktreePathState,
    worktree_path: &str,
    branch_name: Option<&str>,
    head_oid: Option<&str>,
) -> String {
    let suffix = match state {
        WorktreePathState::Occupied => OCCUPIED_SUFFIX,
        WorktreePathState::Missing => MISSING_SUFFIX,
    };
    let mut message = format!("worktree {operation}: path '{worktree_path}' {suffix}");
    match (branch_name, head_oid) {
        (Some(branch), Some(oid)) => {
            message.push_str(&format!(" ({BRANCH_DETAIL} '{branch}', {HEAD_DETAIL} {oid})"));
        }
        (Some(branch), None) => message.push_str(&format!(" ({BRANCH_DETAIL} '{branch}')")),
        (None, Some(oid)) => message.push_str(&format!(" ({DETACHED_DETAIL} {oid})")),
        (None, None) => {}
    }
    message
}
