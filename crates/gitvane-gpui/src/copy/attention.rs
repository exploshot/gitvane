pub const ATTENTION_TITLE: &str = "Needs your attention";
pub const ATTENTION_CLEAR: &str = "No local changes or conflicts need attention.";
pub const ATTENTION_EMPTY: &str = "Open a repository to see changes and conflicts here.";
pub const ATTENTION_CHECKING: &str = "Checking repositories…";
pub const ATTENTION_STALE: &str = "Open to check again";
pub const ATTENTION_CONFLICTS: &str = "Conflicts";
pub const ATTENTION_CHANGES: &str = "Uncommitted changes";
pub const ATTENTION_BRANCHES: &str = "Branch state";
pub const RESOLVE_CONFLICTS: &str = "Resolve conflicts";
pub const REVIEW_CHANGES: &str = "Review changes";
pub const INSPECT_BRANCHES: &str = "View branches";
pub const DETACHED_BRANCH: &str = "This repository is not on a branch";
pub const ATTENTION_UNAVAILABLE: &str = "Unavailable repositories";
pub const SHOW_STATUS: &str = "Open repository status";

pub fn attention_incomplete(count: usize) -> String {
    match count {
        1 => "1 repository could not be checked.".to_owned(),
        _ => format!("{count} repositories could not be checked."),
    }
}
