use super::{render_table, sanitize};
use shared_types::{Worktree, WorktreeState};

const TITLE: &str = "Worktrees";
const HEADERS: [&str; 4] = ["BRANCH", "HEAD", "STATUS", "PATH"];
const NO_BRANCH: &str = "(no branch)";
const NO_HEAD: &str = "(none)";
const EMPTY: &str = "Worktrees\nNo worktrees.\n";
const NO_STATUS: &str = "-";
const LOCKED: &str = "locked";
const PRUNABLE: &str = "prunable";

pub fn render(worktrees: &[Worktree]) -> String {
    let Some((first, rest)) = worktrees.split_first() else {
        return EMPTY.to_owned();
    };
    let mut ordered: Vec<_> = rest.iter().collect();
    ordered.sort_by(|left, right| {
        (&left.branch_name, &left.path).cmp(&(&right.branch_name, &right.path))
    });
    ordered.insert(0, first);
    let rows = ordered.into_iter().map(row).collect();
    render_table(TITLE, HEADERS, rows)
}

pub fn render_state(state: &WorktreeState) -> String {
    render_table(TITLE, HEADERS, vec![row(&state.worktree)])
}

fn row(worktree: &Worktree) -> [String; 4] {
    let branch = match &worktree.branch_name {
        Some(branch) => branch.as_str(),
        None => NO_BRANCH,
    };
    let head = match &worktree.head_oid {
        Some(head) => head.as_str(),
        None => NO_HEAD,
    };
    let lock_status = match &worktree.lock_reason {
        Some(reason) => {
            let reason: String =
                reason.chars().filter(|character| !character.is_control()).collect();
            format!("{LOCKED}: {}", sanitize(&reason))
        }
        None => LOCKED.to_owned(),
    };
    let status = match (worktree.locked, worktree.prunable) {
        (true, true) => format!("{lock_status}, {PRUNABLE}"),
        (true, false) => lock_status,
        (false, true) => PRUNABLE.to_owned(),
        (false, false) => NO_STATUS.to_owned(),
    };
    [sanitize(branch), sanitize(head), status, sanitize(&worktree.path)]
}
