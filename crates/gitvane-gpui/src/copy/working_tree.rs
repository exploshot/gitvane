pub const WORKING_TITLE: &str = "Working tree";
pub const WORKTREE_TITLE_SEPARATOR: &str = " · ";
pub const WORKING_CLEAN: &str = "Working tree clean";
pub const WORKING_UNAVAILABLE: &str = "Working tree unavailable";
pub const JOB_LOADING_WORKING: &str = "Loading working tree";
pub const JOB_LOADING_WORKTREE_STATUS: &str = "Loading worktree status";
pub const WORKTREE_STATE_MISSING: &str = "The worktree state read returned no state";
pub const WORKTREE_STATE_MISMATCH: &str = "The worktree state read did not match the request";
pub const WORKTREE_LOAD_CANCEL_FAILED: &str = "Could not cancel the worktree status read";
pub const WORKTREE_STATUS_FAILED: &str = "Could not load a worktree status";
pub const WORKTREE_PATH_LIST_SEPARATOR: &str = "\n";
pub const JOB_LOADING_WORKING_DIFF: &str = "Loading working tree diff";
pub const JOB_OPENING_WORKING_FILE: &str = "Opening working file";
pub const WORKING_DIFF_SUBJECT: &str = "working tree";
pub const GROUP_STAGED: &str = "Staged";
pub const GROUP_UNSTAGED: &str = "Unstaged";
pub const GROUP_UNTRACKED: &str = "Untracked";
pub const ACTION_STAGE: &str = "Stage";
pub const ACTION_UNSTAGE: &str = "Unstage";
pub const ACTION_DISCARD: &str = "Discard";
pub const ACTION_STAGE_LINES: &str = "Stage selected lines";
pub const ACTION_UNSTAGE_LINES: &str = "Unstage selected lines";
pub const ACTION_DISCARD_LINES: &str = "Discard selected lines";
pub const ACTION_STAGE_ALL: &str = "Stage all";
pub const ACTION_UNSTAGE_ALL: &str = "Unstage all";
pub const ACTION_STAGE_FILTERED: &str = "Stage filtered";
pub const ACTION_UNSTAGE_FILTERED: &str = "Unstage filtered";
pub const WORKING_FILTER_PLACEHOLDER: &str = "Filter files";
pub const WORKING_NO_MATCH: &str = "No files match the filter";
pub const JOB_IGNORING: &str = "Ignoring file";
pub const IGNORE_FAILED: &str = "Could not ignore the file";
pub const COMPOSER_BUSY: &str = "Another change is still running";
pub const COMPOSER_AMEND_HEAD_UNKNOWN: &str = "The commit to amend is unknown";
pub const COMPOSER_AMEND_HEAD_CHANGED: &str =
    "HEAD moved since amend was enabled; toggle amend again to target the current commit";
pub const ACTION_CANCEL: &str = "Cancel";
pub const STATUS_CONFLICTED: &str = "Conflicted";
pub const JOB_STAGING: &str = "Staging changes";
pub const JOB_UNSTAGING: &str = "Unstaging changes";
pub const JOB_DISCARDING: &str = "Discarding changes";
pub const JOB_COMMITTING: &str = "Creating commit";
pub const STAGE_FAILED: &str = "Could not stage the changes";
pub const UNSTAGE_FAILED: &str = "Could not unstage the changes";
pub const DISCARD_FAILED: &str = "Could not discard the changes";
pub const COMMIT_FAILED: &str = "Could not create the commit";
pub const HUNK_NOT_ACTIONABLE: &str = "This hunk cannot be staged or discarded";
pub const DISCARD_TITLE: &str = "Discard this hunk?";
pub const DISCARD_LINES_TITLE: &str = "Discard selected lines?";
pub const DISCARD_LINES_WARNING: &str =
    "The selected lines are removed from the working tree and cannot be recovered.";
pub const DISCARD_WARNING: &str =
    "The changes in this hunk are removed from the working tree and cannot be recovered.";
pub const COMPOSER_AMEND_WARNING: &str = "Amending rewrites the previous commit";
pub const COMPOSER_AMEND_RETARGET: &str = "Target current HEAD";
pub const COMPOSER_SUMMARY_PLACEHOLDER: &str = "Summary";
pub const COMPOSER_DESCRIPTION_PLACEHOLDER: &str = "Description";
pub const COMPOSER_AMEND: &str = "Amend previous commit";
pub const COMPOSER_TAB_COMMIT: &str = "Commit";
pub const COMPOSER_TAB_STASH: &str = "Stash";
pub const COMPOSER_OPTIONS: &str = "Commit options";
pub const COMPOSER_PUSH_AFTER: &str = "Push after committing";
pub const COMPOSER_SKIP_HOOKS: &str = "Skip Git hooks";
pub const COMPOSER_STAGE_TO_COMMIT: &str = "Stage changes to commit";
pub const COMPOSER_STASH_TITLE_PLACEHOLDER: &str = "Stash title";
pub const COMPOSER_STASH_ACTION: &str = "Stash changes";
const COMPOSER_COMMIT_LEAD: &str = "Commit changes to ";
pub const COMPOSER_COMMITTING: &str = "Committing…";
pub const COMPOSER_EMPTY_MESSAGE: &str = "Enter a commit summary";
pub const COMPOSER_NOTHING_STAGED: &str = "Stage changes before committing";
pub const COMPOSER_IDENTITY_MISSING: &str = "Set user.name and user.email before committing";
pub const COMPOSER_AUTHOR_INCOMPLETE: &str = "Enter the author name and email";
pub const COMPOSER_AUTHOR_NAME_PLACEHOLDER: &str = "Author name";
pub const COMPOSER_AUTHOR_EMAIL_PLACEHOLDER: &str = "Author email";
pub const COMPOSER_AUTHOR_EDIT: &str = "Edit author";
pub const COMPOSER_AUTHOR_RESET: &str = "Use configured author";
pub const IDENTITY_LOAD_FAILED: &str = "Could not read the commit identity";
pub const JOB_LOADING_IDENTITY: &str = "Loading commit identity";
pub const JOB_LOADING_MESSAGE_INSIGHTS: &str = "Reading commit message conventions";
pub const MESSAGE_INSIGHTS_FAILED: &str = "Could not read the commit message conventions";
pub const MESSAGE_INSIGHTS_UNAVAILABLE: &str =
    "Commit-message guidance is unavailable for this repository.";
pub const MESSAGE_SUBJECT_TOO_LONG_GENERIC: &str =
    "Subject exceeds this repository’s length guideline.";
pub const MESSAGE_EXPECTED_CONVENTIONAL: &str =
    "This repository usually uses conventional commit subjects.";
pub const MESSAGE_EXPECTED_TICKET_PREFIX: &str =
    "This repository usually starts subjects with a ticket key.";
pub const MESSAGE_EXPECTED_TICKET_SUFFIX: &str =
    "This repository usually ends subjects with a ticket key.";
const MESSAGE_SUBJECT_LIMIT_LEAD: &str = "Subject exceeds this repository’s ";
const MESSAGE_SUBJECT_LIMIT_TAIL: &str = "-character guideline.";
pub const COMPOSER_SUGGESTION_APPLY: &str = "Apply";
const COMPOSER_SUGGESTION_LEAD: &str = "Suggested prefix: ";

pub fn message_subject_too_long(limit: usize) -> String {
    format!("{MESSAGE_SUBJECT_LIMIT_LEAD}{limit}{MESSAGE_SUBJECT_LIMIT_TAIL}")
}

pub fn composer_suggestion_line(prefix: &str) -> String {
    format!("{COMPOSER_SUGGESTION_LEAD}{prefix}")
}

pub fn composer_commit_label(count: usize) -> String {
    if count == 1 {
        format!("{COMPOSER_COMMIT_LEAD}{count} file")
    } else {
        format!("{COMPOSER_COMMIT_LEAD}{count} files")
    }
}

pub fn discard_lines_selected(count: usize) -> String {
    if count == 1 { format!("{count} line selected") } else { format!("{count} lines selected") }
}

pub fn filter_count(matched: usize, total: usize) -> String {
    format!("{matched} / {total}")
}

pub fn group_count(label: &str, count: usize) -> String {
    format!("{label} ({count})")
}

pub fn identity_line(name: &str, email: &str) -> String {
    format!("Committing as {name} <{email}>")
}

pub fn worktree_title(name: &str) -> String {
    format!("{WORKING_TITLE}{WORKTREE_TITLE_SEPARATOR}{name}")
}
