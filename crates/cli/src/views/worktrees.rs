use super::{render_table, sanitize};
use shared_errors::Error;
use workspace_runtime::reads::ReadResult;

const TITLE: &str = "Worktrees";
const HEADERS: [&str; 4] = ["BRANCH", "HEAD", "STATUS", "PATH"];
const NO_BRANCH: &str = "(no branch)";
const NO_HEAD: &str = "(none)";
const EMPTY: &str = "Worktrees\nNo worktrees.\n";
const NO_STATUS: &str = "-";
const LOCKED: &str = "locked";
const PRUNABLE: &str = "prunable";
const WRONG_RESULT: &str = "worktree view received a different read result";

pub fn render(result: &ReadResult) -> Result<String, Error> {
    let ReadResult::Worktrees(worktrees) = result else {
        return Err(Error::Validation { reason: WRONG_RESULT.to_owned() });
    };
    let Some((first, rest)) = worktrees.split_first() else {
        return Ok(EMPTY.to_owned());
    };
    let mut ordered: Vec<_> = rest.iter().collect();
    ordered.sort_by(|left, right| {
        (&left.branch_name, &left.path).cmp(&(&right.branch_name, &right.path))
    });
    ordered.insert(0, first);
    let mut rows = Vec::new();
    for worktree in ordered {
        let branch = match &worktree.branch_name {
            Some(branch) => branch.as_str(),
            None => NO_BRANCH,
        };
        let head = match &worktree.head_oid {
            Some(head) => head.as_str(),
            None => NO_HEAD,
        };
        let status = match (worktree.locked, worktree.prunable) {
            (true, true) => format!("{LOCKED}, {PRUNABLE}"),
            (true, false) => LOCKED.to_owned(),
            (false, true) => PRUNABLE.to_owned(),
            (false, false) => NO_STATUS.to_owned(),
        };
        rows.push([sanitize(branch), sanitize(head), status, sanitize(&worktree.path)]);
    }
    Ok(render_table(TITLE, HEADERS, rows))
}
