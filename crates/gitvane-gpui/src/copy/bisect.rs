use super::plural;

pub const BISECT_HISTORY_MENU_ACTION: &str = "Find what broke\u{2026}";
pub const BISECT_COMMIT_MENU_ACTION: &str = "This commit is bad, find where it broke";
pub const PALETTE_ACTION_BISECT: &str = "Bisect: find the commit that broke something";

pub const BISECT_PREVIEW_TITLE: &str = "Find the commit that broke this";
pub const BISECT_GOOD_LABEL: &str = "Good (worked)";
pub const BISECT_BAD_LABEL: &str = "Bad (broken)";
pub const BISECT_GOOD_PLACEHOLDER: &str = "A commit, branch or tag that still worked";
pub const BISECT_BAD_PLACEHOLDER: &str = "A commit, branch or tag that is broken";
pub const BISECT_SWAP: &str = "Swap";
pub const BISECT_FIRST_PARENT_ONLY: &str = "Follow first parents only";
pub const BISECT_PATHS_LABEL: &str = "Limit to paths (optional)";
pub const BISECT_PATHS_PLACEHOLDER: &str = "One path per line";
pub const BISECT_START: &str = "Start";
pub const BISECT_CANCEL: &str = "Cancel";
pub const BISECT_PREVIEW_LOADING: &str = "Checking the commit range\u{2026}";
pub const BISECT_PREVIEW_NEEDS_PAIR: &str = "Choose a good and a bad commit to continue.";

pub fn bisect_preview_commits(commits: u32) -> String {
    plural(commits, "commit to test", "commits to test")
}

pub fn bisect_preview_steps(steps: u32) -> String {
    format!("About {}", plural(steps, "step", "steps"))
}

pub fn bisect_preview_first_commit(short_oid: &str) -> String {
    format!("First commit to test: {short_oid}")
}

pub fn bisect_preview_worktree(path: &str) -> String {
    format!("Runs in a separate worktree: {path}")
}

pub const BISECT_PREVIEW_MERGE_BASE_NOTE: &str =
    "The good and bad commits share no direct ancestry; bisecting starts from their merge base.";
pub const BISECT_PREVIEW_CLEANUP_NOTE: &str =
    "Build output in this folder is deleted when you stop.";

pub const BISECT_BAR_TESTING: &str = "Bisecting";
pub const BISECT_BAR_NEEDS_GOOD: &str = "Mark the current commit good or bad to continue.";
pub const BISECT_BAR_NEEDS_BAD: &str = "Mark the current commit good or bad to continue.";
pub const BISECT_BAR_OFF_COMMIT: &str = "The bisect worktree is not on the commit to test.";
pub const BISECT_BAR_LEFTOVER: &str = "This bisect finished testing but was not stopped.";
pub const BISECT_BAR_WITHOUT_CHECKOUT: &str = "This bisect has no worktree to test in.";
pub const BISECT_BAR_UNREADABLE: &str = "This bisect's state could not be read.";
pub const BISECT_BAR_FIXED_SINCE: &str =
    "The bad commit is now reachable from the good commit; choose the pair again.";

pub const BISECT_GOOD: &str = "Good";
pub const BISECT_BAD: &str = "Bad";
pub const BISECT_SKIP: &str = "Skip";
pub const BISECT_TAKE_BACK: &str = "Take back the last answer";
pub const BISECT_NEXT: &str = "Go to the commit to test";
pub const BISECT_OPEN: &str = "Open";
pub const BISECT_VIEW_RESULT: &str = "View result";
pub const BISECT_STOP: &str = "Stop";

pub fn bisect_bar_commit_line(short_oid: &str, subject: &str) -> String {
    format!("{short_oid} {subject}")
}

pub fn bisect_commit_detail_line(author: &str, date: &str) -> String {
    format!("{author} \u{2022} {date}")
}

pub const JOB_BISECT_START: &str = "Starting the bisect";
pub const JOB_BISECT_STEP: &str = "Recording the answer";
pub const JOB_BISECT_STOP: &str = "Stopping the bisect";
pub const JOB_BISECT_RUN: &str = "Running the automatic bisect";

pub fn bisect_bar_steps_left(steps: u32) -> String {
    if steps == 0 {
        "Last step".to_owned()
    } else {
        format!("About {} left", plural(steps, "step", "steps"))
    }
}

pub fn bisect_bar_more_running(more: usize) -> String {
    if more == 1 {
        "1 more bisect is running".to_owned()
    } else {
        format!("{more} more bisects are running")
    }
}

pub const BISECT_RESULT_TITLE: &str = "First bad commit";
pub const BISECT_RESULT_AMBIGUOUS_TITLE: &str = "Several commits could be first";
pub const BISECT_RESULT_AMBIGUOUS_LINE: &str =
    "Git could not narrow this to a single commit; choose one below to act on it.";
pub const BISECT_RESULT_PULL_REQUEST_NOT_FOUND: &str = "No pull request found for this commit";
pub const BISECT_RESULT_PULL_REQUEST_NOT_CONNECTED: &str =
    "Connect an account to look up its pull request";
pub const BISECT_RESULT_PULL_REQUEST_FAILED: &str = "Could not ask the provider";
pub const BISECT_RESULT_PULL_REQUEST_UNSUPPORTED: &str =
    "This provider does not support looking up a commit's pull request";
pub fn bisect_pull_request_line(number: u64, title: &str) -> String {
    format!("#{number} {title}")
}

pub const BISECT_RESULT_TESTED_TITLE: &str = "Tested commits";
pub const BISECT_RESULT_REVERT: &str = "Revert";

pub fn bisect_revert_confirm_line(short_oid: &str, branch: Option<&str>) -> String {
    match branch {
        Some(branch) => format!("Revert {short_oid}? The new commit goes to {branch}."),
        None => format!("Revert {short_oid}? The new commit goes to the detached HEAD."),
    }
}
pub const BISECT_RESULT_OPEN: &str = "Open";
pub const BISECT_RESULT_COPY_REPORT: &str = "Copy report";
pub const BISECT_RESULT_STOP: &str = "Stop and clean up";
pub const BISECT_RESULT_CLOSE: &str = "Close";
pub const BISECT_RESULT_COPIED: &str = "Report copied";

pub fn bisect_report(
    good: &str,
    bad: &str,
    first_bad: &str,
    tested: &[(String, &'static str)],
) -> String {
    let mut report = format!("Bisect: good {good}, bad {bad}\nFirst bad commit: {first_bad}\n");
    report.push_str("Tested commits:\n");
    for (sha, verdict) in tested {
        report.push_str(&format!("  {sha} {verdict}\n"));
    }
    report
}

pub const BISECT_STOP_CONFIRM_TITLE: &str = "Stop this bisect?";
pub const BISECT_STOP_CONFIRM_WARNING: &str =
    "Stopping deletes this worktree folder, including ignored files such as build output.";
pub const BISECT_STOP_CONFIRM_WARNING_OTHER: &str =
    "This bisect was started elsewhere; stopping it only ends the test, its worktree is kept.";
pub const BISECT_STOP_CONFIRM: &str = "Stop";
pub const BISECT_STOP_DIRTY_TITLE: &str = "This worktree has unsaved changes";
pub const BISECT_STOP_DIRTY_WARNING: &str = "Stopping deletes the worktree. A copy of these files is kept under Discarded changes, \
    ignored files such as build output are not kept.";
pub const BISECT_STOP_DIRTY_CONFIRM: &str = "Stop anyway";

pub fn bisect_stop_dirty_subject(modified: usize, untracked: usize) -> String {
    format!("{modified} modified and {untracked} untracked paths")
}

pub const BISECT_STOPPED: &str = "Bisect stopped";
pub const BISECT_STOPPED_WORKTREE_REMOVED: &str = "Bisect stopped and its worktree removed";
pub const BISECT_START_FAILED: &str = "Could not start the bisect";
pub const BISECT_STEP_FAILED: &str = "Could not record that answer";
pub const BISECT_STOP_FAILED: &str = "Could not stop the bisect";
pub const BISECT_PREVIEW_FAILED: &str = "Could not check the commit range";

pub const BISECT_MARK_POSSIBLE: &str = "Still to test";
pub const BISECT_POSSIBLE_FAILED: &str = "The commits still to test could not be marked.";
pub const BISECT_MARK_CURRENT: &str = "Currently being tested";
pub const BISECT_MARK_GOOD: &str = "Marked good";
pub const BISECT_MARK_BAD: &str = "Marked bad";
pub const BISECT_MARK_SKIPPED: &str = "Skipped";

pub const WORKTREE_REMOVE_BISECT: &str = "This worktree is running a bisect; stop it first";

pub const BISECT_AUTOMATIC: &str = "Automatic\u{2026}";
pub const BISECT_RUN_TITLE: &str = "Run a command for each tested commit";
pub const BISECT_RUN_COMMAND_LABEL: &str = "Command";
pub const BISECT_RUN_COMMAND_PLACEHOLDER: &str = "Typed each time; never saved";
pub const BISECT_RUN_TIMEOUT_PLACEHOLDER: &str = "60";
pub const BISECT_RUN_LOCATION_HOST: &str = "On this computer, with your rights";
pub const BISECT_RUN_RESOLVING: &str = "Checking where this can run\u{2026}";
pub const BISECT_RUN_NOT_ALLOWED_TITLE: &str = "Not allowed";
pub const BISECT_RUN_NOT_ALLOWED_REMOTE: &str =
    "Automatic runs only work on a repository open on this computer.";
pub const BISECT_RUN_CONFIRM: &str = "Confirm";
pub const BISECT_RUN_RUN: &str = "Run";
pub const BISECT_RUN_STOP: &str = "Stop";
pub const BISECT_RUN_STOPPING: &str = "Stopping…";
pub const BISECT_RUN_STOPPED: &str = "Stopped";
pub const BISECT_RUN_INTERRUPTED: &str = "The automatic bisect run was interrupted when GitVane closed. The bisect stays where it is; run the command again to continue.";
pub const BISECT_RUN_BACK: &str = "Back";
pub const BISECT_RUN_ACCESS_SCOPE: &str =
    "This is saved for the repository and also applies to agent runs.";
pub const BISECT_RUN_GONE: &str = "This bisect is no longer available.";
pub const BISECT_RUN_PAUSED_TITLE: &str = "Confirm this commit";
pub const BISECT_RUN_TESTED_PREFIX: &str = "Tested: ";
pub const BISECT_RUN_STEPS_LEFT_PREFIX: &str = "Steps left: ";
pub const BISECT_RUN_CANCELLED: &str =
    "Automatic run cancelled. The answers recorded so far are kept.";
pub const BISECT_RUN_START_FAILED: &str = "Could not run the automatic bisect";
pub const BISECT_RUN_ACCESS_FAILED: &str = "Could not check where this can run";
pub const BISECT_RUN_GUEST_UNAVAILABLE: &str = "the repository's run method is unavailable";

pub const BISECT_RUN_VIEW_CLOSED: &str = "the repository view was closed during the run";

pub fn bisect_run_timeout_label() -> String {
    format!("Time limit per run, in seconds (1 to {})", shared_types::MAX_LOCAL_CHECK_TIMEOUT_SECS)
}

pub fn bisect_run_testing_line(short_oid: &str) -> String {
    format!("Testing {short_oid}")
}

pub fn bisect_run_stopped_line(reason: &str) -> String {
    format!("Stopped: {reason}. No further commits were marked.")
}
