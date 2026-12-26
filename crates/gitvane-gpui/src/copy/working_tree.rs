use super::DOT_SEPARATOR;

pub const WORKING_TITLE: &str = "Working tree";
pub const JOB_LOADING_WORKING: &str = "Loading working tree";
pub const JOB_LOADING_WORKTREE_STATUS: &str = "Loading worktree status";
pub const WORKTREE_STATE_MISMATCH: &str = "The worktree state read did not match the request";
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
pub const ACTION_CLEAR_LINES: &str = "Clear selection";
pub const ACTION_STAGE_ALL: &str = "Stage all";
pub const ACTION_UNSTAGE_ALL: &str = "Unstage all";
pub const ACTION_STAGE_FILTERED: &str = "Stage filtered";
pub const ACTION_UNSTAGE_FILTERED: &str = "Unstage filtered";
pub const WORKING_FILTER_PLACEHOLDER: &str = "Filter files";
pub const JOB_IGNORING: &str = "Ignoring file";
pub const IGNORE_FAILED: &str = "Could not ignore the file";
pub const COMPOSER_BUSY: &str = "Another change is still running";
pub const COMMIT_UNSETTLED: &str = "The connection dropped during the commit. Check the history of \
     this branch once it is back; your message is kept";
pub const COMMIT_ARRIVED: &str = "The commit was made before the connection dropped";
pub const COMMIT_ARRIVED_NOT_PUSHED: &str =
    "The commit was made before the connection dropped; it has not been pushed";
pub const COMMIT_MISSING: &str = "The commit was not made; your message is still in the box";
pub const COMMIT_UNCLEAR: &str = "The connection dropped during the commit and the branch shows \
     something else. Check its history before committing again";
pub const PUSH_UNSETTLED: &str = "The connection dropped during the push. Once it is back, fetch \
     and check the remote branch";
pub const PUSH_ARRIVED: &str = "The push reached the remote before the connection dropped";
pub const PUSH_MISSING: &str = "The remote-tracking branch does not show the push. Fetch to check, \
     then push again";
pub const COMPOSER_AMEND_HEAD_UNKNOWN: &str = "The commit to amend is unknown";
pub const COMPOSER_AMEND_HEAD_CHANGED: &str =
    "HEAD moved since amend was enabled; toggle amend again to target the current commit";
pub const STATUS_CONFLICTED: &str = "Conflicted";
pub const JOB_STAGING: &str = "Staging changes";
pub const JOB_UNSTAGING: &str = "Unstaging changes";
pub const JOB_DISCARDING: &str = "Discarding changes";
pub const JOB_REVERTING_FILE: &str = "Reverting file";
pub const FILE_REVERT_FAILED: &str = "Could not revert the file";
pub const JOB_REVERTING_HUNK: &str = "Reverting hunk";
pub const JOB_COMMITTING: &str = "Creating commit";
pub const STAGE_FAILED: &str = "Could not stage the changes";
pub const STAGE_EMBEDDED_REPOSITORY: &str = "Staged an embedded git repository";
pub const UNSTAGE_FAILED: &str = "Could not unstage the changes";
pub const DISCARD_FAILED: &str = "Could not discard the changes";
pub const HUNK_REVERT_FAILED: &str = "Could not revert the hunk";
pub const COMMIT_FAILED: &str = "Could not create the commit";
pub const HUNK_NOT_ACTIONABLE: &str = "This hunk cannot be staged or discarded";
pub const DISCARD_TITLE: &str = "Discard this hunk?";
pub const DISCARD_LINES_TITLE: &str = "Discard selected lines?";
pub const DISCARD_LINES_WARNING: &str = "The selected lines are removed from the working tree. You can bring this back: discarded \
    changes are kept for 14 days or 500 MB per repository, whichever comes first.";
pub const DISCARD_WARNING: &str = "The changes in this hunk are removed from the working tree. You can bring this back: \
    discarded changes are kept for 14 days or 500 MB per repository, whichever comes first.";
pub const COMPOSER_AMEND_WARNING: &str = "Amending rewrites the previous commit";
pub const COMPOSER_AMEND_RETARGET: &str = "Target current HEAD";
pub const COMPOSER_SUMMARY_PLACEHOLDER: &str = "Summary";
pub const COMPOSER_DESCRIPTION_PLACEHOLDER: &str = "Description";
pub const COMPOSER_AMEND: &str = "Amend previous commit";
pub const COMPOSER_OPTIONS: &str = "Commit options";
pub const COMPOSER_PUSH_AFTER: &str = "Push after committing";
pub const COMPOSER_SKIP_HOOKS: &str = "Skip Git hooks";
pub const COMPOSER_STAGE_TO_COMMIT: &str = "Stage changes to commit";
const COMPOSER_COMMIT_LEAD: &str = "Commit changes to ";
pub const COMPOSER_COMMITTING: &str = "Committing…";
pub const COMPOSER_EMPTY_MESSAGE: &str = "Enter a commit summary";
pub const COMPOSER_NOTHING_STAGED: &str = "Stage changes before committing";
pub const COMPOSER_IDENTITY_MISSING: &str = "Git has no name and email for your commits yet. \
    Enter them here, or set user.name and user.email in Git.";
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
    format!("{COMPOSER_COMMIT_LEAD}{}", super::plural(count, "file", "files"))
}

pub fn discard_lines_selected(count: usize) -> String {
    super::plural(count, "line selected", "lines selected")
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
    format!("{WORKING_TITLE}{DOT_SEPARATOR}{name}")
}
