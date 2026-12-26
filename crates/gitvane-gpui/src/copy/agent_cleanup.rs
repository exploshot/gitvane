use git_engine::AgentWorktreeHoldings;

pub const CLEANUP_HISTORY_GROUP: &str = "Run history";
pub const CLEANUP_HISTORY_DESCRIPTION: &str = "Applies at the next start, for all repositories. \
    Runs whose worktree still exists are never removed.";
pub const CLEANUP_DAYS: &str = "Days to keep";
pub const CLEANUP_RUNS: &str = "Runs to keep";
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
pub const JOB_SAVING_CLEANUP: &str = "Saving the history clean-up";
pub const CLEANUP_LOAD_FAILED: &str = "Could not load the kept worktrees";
pub const CLEANUP_SAVE_FAILED: &str = "Could not save the history clean-up";
pub const KEPT_DISCARD_FAILED: &str = "The worktree was not discarded";

pub fn cleanup_current(value: i64, removals: usize) -> String {
    match removals {
        0 => format!("Now: {value}."),
        count => format!("Now: {value}. Ended runs removed at the next start: {count}."),
    }
}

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
        counted(holds.files, "changed file"),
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
