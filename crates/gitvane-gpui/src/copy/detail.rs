pub const DETAIL_TITLE: &str = "Commit details";
pub const DETAIL_IDLE: &str = "Select a commit to see its details";
pub const DETAIL_LOADING: &str = "Loading commit details…";
pub const DETAIL_LOAD_FAILED: &str = "Could not load the commit details";
pub const DETAIL_COMMIT_MISSING: &str = "Commit unavailable";
pub const DETAIL_COMMIT_MISSING_LINE: &str =
    "This commit is no longer in the loaded history. Select another commit.";
pub const DETAIL_REPOSITORY_UNAVAILABLE: &str = "Repository unavailable";
pub const DETAIL_NO_FILES: &str = "This commit has no changed files";
pub const DETAIL_ROOT_COMMIT: &str = "Root commit";
pub const DETAIL_MERGE_COMMIT: &str = "Merge commit";
pub const DETAIL_FILE_NOT_IN_DIFF: &str = "The selected file is not in the loaded diff";
pub const JOB_LOADING_DETAIL: &str = "Loading commit details";

pub fn detail_parents(parents: &[String]) -> String {
    format!("Parents: {}", parents.join(", "))
}

pub fn detail_signature(author: &str, date: &str) -> String {
    format!("{author}{}{date}", super::SEPARATOR)
}

pub fn detail_files(count: usize) -> String {
    format!("Changed files ({count})")
}
