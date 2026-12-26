use git_engine::AgentWorktreeHoldings;

pub const KEPT_GROUP: &str = "Kept worktrees";
pub const KEPT_EMPTY: &str = "No agent worktree is kept for this repository.";
pub const KEPT_OPEN: &str = "Open";
pub const KEPT_DISCARD: &str = "Discard";
pub const KEPT_DISCARD_TITLE: &str = "Discard this worktree";
pub const KEPT_DISCARD_WARNING: &str =
    "The worktree folder is removed. It is checked again, and stays if anything is only there.";
pub const KEPT_NOTHING: &str = "nothing is only here";
pub const KEPT_IN_USE: &str = "in use";
pub const JOB_LOADING_CLEANUP: &str = "Loading kept worktrees";
pub const JOB_DISCARDING_KEPT: &str = "Discarding the worktree";
pub const CLEANUP_LOAD_FAILED: &str = "Could not load the kept worktrees";
pub const KEPT_DISCARD_FAILED: &str = "The worktree was not discarded";

pub fn kept_unchecked(reason: &str) -> String {
    format!("could not be checked: {reason}")
}

pub fn kept_holds(holds: AgentWorktreeHoldings) -> String {
    let counted = |count: usize, one: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{count} {one}s")),
    };
    let held: Vec<String> = [
        counted(holds.commits, "commit"),
        counted(holds.files, "changed or new item"),
        counted(holds.ignored, "ignored item"),
        holds.nested.then(|| "a nested repository or submodule".to_owned()),
        holds.operation.then(|| "an unfinished operation".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    match held.len() {
        0 => KEPT_NOTHING.to_owned(),
        _ => format!("{} only here", held.join(" and ")),
    }
}
