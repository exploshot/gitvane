pub const WORKTREES_MODAL_TITLE: &str = "Manage worktrees";
pub const WORKTREES_FIND_PLACEHOLDER: &str = "Find by name, path or branch";
pub const WORKTREES_FILTER_ALL: &str = "All";
pub const WORKTREES_CLOSE: &str = "Close";
pub const WORKTREES_PRUNE_STALE: &str = "Prune stale\u{2026}";
pub const WORKTREES_NEW: &str = "New worktree";
pub const WORKTREES_OPEN: &str = "Open";
pub const WORKTREES_REVEAL: &str = "Reveal";
pub const WORKTREES_REMOVE: &str = "Remove";
pub const WORKTREES_EMPTY: &str = "No worktrees match";
pub const WORKTREES_LOADING: &str = "Reading worktrees";
pub const WORKTREES_CHANGES_UNKNOWN: &str = "\u{2013}";
pub const WORKTREES_CLEAN_MARKER: &str = "Clean";
pub const WORKTREES_COLUMN_NAME: &str = "Name";
pub const WORKTREES_COLUMN_PATH: &str = "Path";
pub const WORKTREES_COLUMN_BRANCH: &str = "Branch";
pub const WORKTREES_COLUMN_CHANGES: &str = "Changes";
pub const WORKTREES_KEY_HINT: &str =
    "\u{2191}\u{2193} select, Enter opens, Shift+F10 shows the menu, Esc closes";
pub const WORKTREES_REVEAL_REMOTE: &str = "Remote worktrees cannot be revealed locally";
pub const WORKTREES_CREATE_NEW_BRANCH: &str = "New branch";
pub const WORKTREES_CREATE_EXISTING_BRANCH: &str = "Existing branch";
pub const WORKTREES_CREATE_BRANCH_PLACEHOLDER: &str = "Branch name";
pub const WORKTREES_CREATE_FROM_PLACEHOLDER: &str = "From (default HEAD)";
pub const WORKTREES_CREATE_SUBMIT: &str = "Create";
pub const WORKTREES_CREATE_PATH_LABEL: &str = "Path";

pub const WORKTREE_GROUP_CURRENT: &str = "Current";
pub const WORKTREE_GROUP_CHANGES: &str = "With changes";
pub const WORKTREE_GROUP_CLEAN: &str = "Clean";
pub const WORKTREE_GROUP_LOCKED: &str = "Locked";
pub const WORKTREE_GROUP_STALE: &str = "Stale registrations";

pub const FORCE_REMOVE_WORKTREE_TITLE: &str = "Force remove this worktree?";
pub const FORCE_REMOVE_WORKTREE_WARNING: &str =
    "The worktree has uncommitted changes. They are deleted with the directory.";
pub const WORKTREE_FORCE_REMOVE: &str = "Force remove";

pub fn worktrees_total(count: usize) -> String {
    super::plural(count, "worktree", "worktrees")
}

pub fn worktrees_with_changes(count: usize) -> String {
    format!("{count} with changes")
}

pub fn worktrees_stale(count: usize) -> String {
    format!("{count} stale")
}

pub fn worktrees_filter_chip(label: &str, count: usize) -> String {
    format!("{label} {count}")
}

pub fn worktrees_shown(shown: usize, total: usize) -> String {
    format!("Showing {shown} of {total}")
}

pub fn worktrees_changes(count: usize) -> String {
    format!("{count} changed")
}
