pub const AGENT_CHANGES_TITLE: &str = "Changed files";
pub const AGENT_CHANGES_OPEN: &str = "Open changes";
pub const AGENT_CHANGES_NONE: &str = "No files changed.";
pub const AGENT_CHANGES_NOT_COMMITTED: &str = "Not committed";
pub const AGENT_CHANGES_COMMITS_PENDING: &str = "Commits can be read when the turn ends.";
pub const AGENT_CHANGES_PARTIAL: &str = "The list is cut, the totals are partial.";
pub const AGENT_CHANGES_COMMITS_CUT: &str = "Not every commit is listed.";
pub const AGENT_CHANGES_NOT_STARTED: &str = "The run has not started yet.";
pub const AGENT_CHANGES_WORKTREE_GONE: &str = "The copy of the run no longer exists.";
pub const AGENT_CHANGES_WORKTREE_CHANGED: &str =
    "The copy of the run was changed by something else.";
pub const AGENT_CHANGES_START_UNKNOWN: &str = "Where the run started is not known.";
pub const AGENT_CHANGES_NOT_READ: &str = "The changes could not be read in time.";
pub const AGENT_CHANGES_STARTED_FROM: &str = "Started from";
pub const AGENT_OUTPUT_LATEST: &str = "Latest output";
pub const AGENT_OUTPUT_NONE_YET: &str = "No output yet.";
pub const JOB_LOADING_AGENT_CHANGES: &str = "Reading the changed files";
pub const AGENT_CHANGES_LOAD_FAILED: &str = "Could not read the changed files of the run";
pub const AGENT_CHANGES_LOAD_GROUP: &str = "agent-changes-load";
pub const AGENT_OUTPUT_LOAD_FAILED: &str = "Could not read the latest output of the run";
pub const AGENT_OUTPUT_LOAD_GROUP: &str = "agent-output-load";

pub fn agent_changed_file(name: &str, folder: &str) -> String {
    format!("{name}  {folder}/")
}

pub fn agent_changes_totals(files: u64, added: u64, removed: u64) -> String {
    let files = super::plural(files, "file", "files");
    format!("{files}, +{added} \u{2212}{removed}")
}

pub fn agent_activity_commit(short_id: &str, subject: &str) -> String {
    format!("Committed {short_id} {subject}")
}

pub fn agent_changes_more(files: u64) -> String {
    let files = super::plural(files, "more file", "more files");
    format!("{files} not listed here")
}
