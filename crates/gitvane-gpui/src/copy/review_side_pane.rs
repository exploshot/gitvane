use shared_types::provider::{
    ProviderAuthorAssociation, ProviderMinimizeClassifier, ProviderMinimizedReason,
    ProviderReaction,
};

use gpui::SharedString;

use crate::model::{ReviewThreadState, ThreadFilter};

pub const REVIEW_SIDE_TAB_THREADS: &str = "Threads";
pub const REVIEW_SIDE_TAB_CHECKS: &str = "Checks";
pub const REVIEW_THREADS_EMPTY: &str = "No one has commented on this pull request yet";
pub const REVIEW_THREADS_MINE_UNKNOWN: &str = "The signed-in account of this connection is unknown";
pub const REVIEW_THREADS_NO_MATCH: &str = "No threads match";
pub fn thread_filter_title(filter: ThreadFilter) -> &'static str {
    match filter {
        ThreadFilter::Open => "Open",
        ThreadFilter::Outdated => "Outdated",
        ThreadFilter::Resolved => "Resolved",
        ThreadFilter::Mine => "Mine",
        ThreadFilter::Bots => "Bots",
    }
}
pub const REVIEW_CHECKS_EMPTY: &str = "No checks were reported for this pull request";
pub fn review_count_loading_more(count: usize) -> String {
    format!("{count}+")
}

pub fn review_tab_hint(label: &str, count: &str) -> String {
    format!("{label} ({count})")
}

pub fn review_threads_step_hint(next: &[SharedString], previous: &[SharedString]) -> String {
    let join = |tokens: &[SharedString]| {
        tokens.iter().map(SharedString::as_str).collect::<Vec<_>>().join(" ")
    };
    format!("{} next \u{b7} {} previous", join(next), join(previous))
}
pub const REVIEW_THREADS_UNRESOLVED: &str = "Unresolved";
pub const DIFF_THREAD_SHOW_FULL: &str = "Show full thread";
pub const REVIEW_THREADS_RESOLVED: &str = "Resolved";
pub const REVIEW_THREADS_OUTDATED: &str = "Outdated";
pub const REVIEW_THREADS_CONVERSATION: &str = "Pull request comments";
pub const REVIEW_THREAD_GENERAL: &str = "General comment";
pub const DIFF_OUTDATED_THREADS: &str = "Outdated comments";
pub fn thread_state_title(state: ReviewThreadState) -> &'static str {
    match state {
        ReviewThreadState::Unresolved => REVIEW_THREADS_UNRESOLVED,
        ReviewThreadState::Resolved => REVIEW_THREADS_RESOLVED,
        ReviewThreadState::Outdated => REVIEW_THREADS_OUTDATED,
        ReviewThreadState::Conversation => REVIEW_THREADS_CONVERSATION,
    }
}
pub fn diff_thread_replies(count: usize) -> String {
    super::plural(count, "reply", "replies")
}
pub const DIFF_THREAD_FILE_LEVEL: &str = "File comment";
pub const REVIEW_CHECK_FAILED: &str = "Failed";
pub const REVIEW_CHECK_CANCELLED: &str = "Cancelled";
pub const REVIEW_CHECK_RUNNING: &str = "Running";
pub const REVIEW_CHECK_PASSED: &str = "Passed";
pub const REVIEW_CHECK_NEUTRAL: &str = "Skipped";
pub const REVIEW_THREAD_REVEAL_FAILED: &str = "Could not show the commented file";
pub const REVIEW_CHECK_OPEN_FAILED: &str = "Could not open the check in the browser";
pub const REVIEW_CHECK_RERUN: &str = "Re-run";
pub const REVIEW_CHECK_RERUN_TITLE: &str = "Re-run job";
pub const REVIEW_CHECK_RERUN_WARNING: &str = "Starts a new attempt of this job on the provider.";
pub const REVIEW_CHECK_RERUN_QUEUED: &str = "queued \u{b7} progress in Background jobs";
pub const REVIEW_CHECK_OUTDATED: &str = "Outdated";
pub const REVIEW_CHECK_OTHER_CHECKS: &str = "Other checks";
pub const REVIEW_FACT_SEPARATOR: &str = " \u{b7} ";
pub fn attempt_label(attempt: u32) -> String {
    format!("attempt {attempt}")
}

pub fn review_check_run_header(
    number: &str,
    ago: Option<&str>,
    attempt: Option<u32>,
    total: Option<&str>,
) -> String {
    [
        Some(format!("Run #{number}")),
        ago.map(str::to_owned),
        attempt.map(attempt_label),
        total.map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(REVIEW_FACT_SEPARATOR)
}
pub fn review_check_bar_hint(duration: &str, longest: &str) -> String {
    format!("{duration} of {longest} longest job")
}
pub const REVIEW_SIDE_TAB_ANALYSIS: &str = "Analysis";
pub const REVIEW_ANALYSIS_INTENT: &str = "Intent";
pub const REVIEW_ANALYSIS_GROUPS: &str = "Change groups";
pub const REVIEW_ANALYSIS_EMPTY: &str = "No review analysis is stored for this pull request";
pub const REVIEW_GROUP_FILE_UNLOADED: &str = "Not loaded";
pub const REVIEW_GROUP_SCOPE: &str = "Show only these files in the tree";
pub const REVIEW_TREE_SCOPE_CLEAR: &str = "Show all files";
pub const REVIEW_GROUP_NOTES_SHOW: &str = "Show change notes";
pub const REVIEW_GROUP_NOTES_HIDE: &str = "Hide change notes";

pub fn review_section_title(title: &str, line: Option<u32>) -> String {
    match line {
        Some(line) => format!("L{line} \u{b7} {title}"),
        None => title.to_owned(),
    }
}
pub const REVIEW_STACK_TITLE: &str = "Stack";
pub const REVIEW_STACK_CURRENT: &str = "This review";
pub const REVIEW_STACK_PARENT: &str = "Parent";
pub const REVIEW_STACK_JOIN_PARENT: &str = "Join parent";
pub const REVIEW_STACK_CHILD: &str = "Child";
pub const REVIEW_STACK_CHOICE: &str = "This pull request is in more than one stack";
pub const REVIEW_STACK_UNBOUND: &str = "No pull request";
pub const REVIEW_STACK_CLOSE: &str = "Close";
pub const REVIEW_LIST_PREVIOUS_HINT: &str = "Previous pull request in the list";
pub const REVIEW_LIST_NEXT_HINT: &str = "Next pull request in the list";
pub fn review_list_position(position: usize, total: usize) -> String {
    format!("{position} of {total}")
}
pub fn review_stack_link(position: usize, total: usize) -> String {
    format!("Part of a stack \u{b7} {position} of {total}")
}
pub const REVIEW_STACK_OTHER_BRANCHES: &str = "Other branches";
pub const REVIEW_STACK_LOWER_SETTLED: &str = "Lower layers are already merged or closed";
pub fn review_stack_designation(designation: &str) -> String {
    format!("Part of stack {designation}")
}
pub const REVIEW_STACK_NAVIGATION_FAILED: &str = "Could not open the neighbouring review";
pub const REVIEW_STACK_NO_NEIGHBOUR: &str = "No further layer of this stack has a pull request";
pub const REVIEW_STACK_ABSENT: &str = "This pull request is not part of a stack";
pub const REVIEW_LINK_REQUIRED: &str = "Link a local repository to see its stack and owners";
pub const REVIEW_STACK_LOAD_FAILED: &str = "Could not read the stack of this pull request";
pub const REVIEW_REPOSITORY_LOAD_FAILED: &str = "Could not find the linked local repository";
pub const JOB_RESOLVING_PREVIEW_TAB: &str = "Finding the repository tab";
pub const JOB_LOADING_REVIEW_COMMENTS: &str = "Loading pull request comments";
pub const JOB_LOADING_REVIEW_REPOSITORY: &str = "Finding the linked repository";
pub const JOB_LOADING_REVIEW_STACK: &str = "Loading the review stack";
pub const REVIEW_OPEN_RUN: &str = "Open run";
pub const JOB_LOADING_REVIEW_RUNS: &str = "Finding the agent runs of this pull request";
pub const REVIEW_RUNS_LOAD_FAILED: &str = "Could not find the agent runs of this pull request";
pub const REVIEW_RUN_OPEN_FAILED: &str = "Could not open the agent run";
pub const REVIEW_RUN_REPOSITORY_CLOSED: &str = "Open the repository of this run first";

pub fn review_runs_unreadable(count: usize) -> String {
    format!("Agent runs that could not be read and are not offered: {count}")
}

pub fn review_run_label(title: &str, state: &str) -> String {
    format!("{title} \u{b7} {state}")
}

pub fn review_thread_location(path: &str, line: Option<u64>) -> String {
    match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    }
}

pub fn diff_thread_range(start: impl std::fmt::Display, end: impl std::fmt::Display) -> String {
    format!("Lines {start}-{end}")
}

pub fn diff_outdated_heading(count: usize) -> String {
    format!("{DIFF_OUTDATED_THREADS} ({count})")
}

pub fn review_thread_file_missing(path: &str) -> String {
    format!("{path} is not part of the files changed by this pull request")
}

pub fn review_confidence(percent: u8) -> String {
    format!("Confidence: {percent}%")
}
pub const JOB_LOADING_CHECK_LOG: &str = "Loading the check log";
pub const REVIEW_CHECK_LOG_FAILED: &str = "Could not load the check log";
pub const REVIEW_CHECK_LOG_QUERY_TOO_LONG: &str = "The search text is too long for the check log";
pub const CHECK_LOG_TIME_FORMAT: &str = "%H:%M:%S%.3f";
pub const REVIEW_CHECK_LOG_CLOSE: &str = "Close check details";
pub const REVIEW_CHECK_NO_LOG: &str =
    "No job log is offered for this check here. Open it in the browser.";
pub const REVIEW_CHECK_LOG_PREVIOUS_ERROR: &str = "Previous error";
pub const REVIEW_CHECK_LOG_NEXT_ERROR: &str = "Next error";
pub const REVIEW_CHECK_LOG_TIMESTAMPS: &str = "Timestamps";
pub const REVIEW_CHECK_LOG_WRAP: &str = "Wrap";
pub const REVIEW_CHECK_LOG_COPY: &str = "Copy log";
pub const REVIEW_CHECK_LOG_COPIED: &str = "Log copied";
pub const REVIEW_CHECK_LOG_COPIED_TRUNCATED: &str = "Log copied; only the fetched part";
pub const REVIEW_CHECK_LOG_COPY_UNAVAILABLE: &str = "There is no log text to copy yet";
pub const REVIEW_CHECK_LOG_COPY_FAILED: &str = "Could not copy the check log";
pub const REVIEW_CHECK_LOG_HINTS: &str =
    "Passing steps start folded \u{b7} Esc closes \u{b7} F8 next error";
pub const REVIEW_COLLAPSE_ALL: &str = "Collapse all";
pub const REVIEW_EXPAND_ALL: &str = "Expand all";
pub const REVIEW_CHECK_DURATION_UNAVAILABLE: &str = "Duration unavailable";
const NO_CURRENT_ERROR: &str = "\u{2013}";
pub fn review_check_log_errors(rank: Option<usize>, total: usize) -> String {
    match (rank, total) {
        (_, 0) => format!("{total} errors"),
        (Some(at), _) => format!("Error {} of {total}", at + 1),
        (None, _) => format!("Error {NO_CURRENT_ERROR} of {total}"),
    }
}
pub fn review_check_log_entry_errors(count: usize) -> String {
    super::plural(count, "error", "errors")
}
pub fn review_check_log_lines(count: &str) -> String {
    super::plural(count, "line", "lines")
}
pub fn review_check_log_lines_shown_all(count: &str) -> String {
    format!("{} \u{b7} showing all", review_check_log_lines(count))
}
pub fn review_check_log_fetched(label: &str) -> String {
    format!("Log fetched {label}")
}
pub fn review_check_log_facts(
    attempt: Option<u32>,
    duration: Option<&str>,
    runner: Option<&str>,
) -> String {
    [
        duration.map(str::to_owned),
        attempt.map(|attempt| format!("attempt {attempt}")),
        runner.map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(REVIEW_FACT_SEPARATOR)
}
pub const REVIEW_CHECK_LOG_TRUNCATED: &str = "The log was cut at the size limit";
pub const REVIEW_CHECK_LOG_EMPTY: &str = "This check produced no log output";
pub const REVIEW_CHECK_LOG_FIND_PLACEHOLDER: &str = "Find in log";
pub const REVIEW_CHECK_LOG_PENDING: &str = "The log is not available yet; checking again";
pub const REVIEW_CHECK_INVALID: &str = "The selected check is no longer listed";
pub const REVIEW_SUGGESTION_LABEL: &str = "Suggested change";
pub const DIAGRAM_SOURCE_LABEL: &str = "mermaid";
pub const DIAGRAM_UNSUPPORTED_NOTICE: &str =
    "This diagram type or syntax cannot be drawn yet; showing its source";
pub const FULL_SIZE_OPEN: &str = "Open full size";
pub const FULL_SIZE_CLOSE: &str = "Close full size";
pub fn diagram_too_large_notice(bytes: usize, cap: usize) -> String {
    format!("This diagram source is {bytes} bytes, above the {cap} byte limit; showing its source")
}
pub fn diagram_frame_label(keyword: &str, label: &str) -> String {
    match label.is_empty() {
        true => keyword.to_owned(),
        false => format!("{keyword} [{label}]"),
    }
}
pub fn diagram_pie_slice(label: &str, value: f32, percent: f32, show_data: bool) -> String {
    match show_data {
        true => format!("{label}: {value} ({percent:.1}%)"),
        false => format!("{label}: {percent:.1}%"),
    }
}
pub fn diagram_annotation(name: &str) -> String {
    format!("\u{ab}{name}\u{bb}")
}
pub fn diagram_branch_label(label: &str) -> String {
    format!("[{label}]")
}
pub fn diagram_numbered_label(number: usize, label: &str) -> String {
    match label.is_empty() {
        true => format!("{number}."),
        false => format!("{number}. {label}"),
    }
}
pub const DIAGRAM_DESTROY_MARK: &str = "\u{2715}";
pub const DIAGRAM_STATE_START: &str = "start";
pub const DIAGRAM_STATE_END: &str = "end";
pub const REVIEW_SUGGESTION_REMOVES_LINES: &str = "Removes the selected lines";

pub const THREAD_EDITED: &str = "edited";
pub const THREAD_REPLY: &str = "Reply";
pub const THREAD_RESOLVE: &str = "Resolve";
pub const THREAD_UNRESOLVE: &str = "Unresolve";
pub const THREAD_EDIT: &str = "Edit";
pub const THREAD_ADD_REACTION: &str = "Add reaction";
pub const THREAD_APPLY_SUGGESTION: &str = "Apply suggestion";
pub const JOB_APPLYING_SUGGESTION: &str = "Applying the suggestion";
pub const SUGGESTION_AUTHOR_FAILED: &str = "Could not insert the suggestion";
pub const SUGGESTION_APPLY_FAILED: &str = "Could not apply the suggestion";
pub const SUGGESTION_APPLY_UNLINKED: &str =
    "Link a local checkout of the pull request to apply suggestions";
pub const THREAD_DELETE: &str = "Delete";
pub const THREAD_MINIMIZE: &str = "Minimize";
pub const THREAD_SHOW_COMMENT: &str = "Show";
pub const THREAD_HIDE_COMMENT: &str = "Hide";
pub const THREAD_DELETE_ASK: &str = "Delete this comment?";
pub const THREAD_MINIMIZE_ASK: &str = "Minimize as";
pub const THREAD_MINIMIZED_PREFIX: &str = "Hidden";
pub const THREAD_REPLY_TITLE: &str = "Reply to the thread";
pub const THREAD_NEW_TITLE: &str = "Start a thread now";
pub const THREAD_CONVERSATION_TITLE: &str = "Comment on the pull request";
pub const THREAD_EDIT_TITLE: &str = "Edit the comment";
pub const THREAD_PENDING_EDIT_TITLE: &str = "Edit the pending review summary";
pub const THREAD_DISMISS_TITLE: &str = "Dismiss the review";
pub const THREAD_DISMISS_CONFIRM: &str = "Dismiss";
pub const THREAD_DISMISS_REVIEW: &str = "Dismiss review";
pub const PENDING_REVIEW_TITLE: &str = "Your pending review";
pub const PENDING_REVIEW_EMPTY_BODY: &str = "No summary written";
pub const PENDING_REVIEW_COMMENT: &str = "Submit as comment";
pub const PENDING_REVIEW_APPROVE: &str = "Approve";
pub const PENDING_REVIEW_REQUEST_CHANGES: &str = "Request changes";
pub const PENDING_REVIEW_EDIT: &str = "Edit summary";
pub const PENDING_REVIEW_DELETE: &str = "Delete review";
pub const PENDING_REVIEW_DELETE_ASK: &str = "Delete your pending review and its comments?";
pub const THREAD_COMPOSE_PLACEHOLDER: &str = "Write the comment";
pub const THREAD_COMPOSE_TOO_LONG: &str = "The comment is too long";
pub const THREAD_COMPOSE_SEND: &str = "Send";
pub const THREAD_COMPOSE_SAVE: &str = "Save";
pub const THREAD_COMPOSE_BUSY: &str = "Sending\u{2026}";
pub const THREAD_COMPOSE_OPEN: &str = "Finish or cancel the open reply before commenting now";
pub const THREAD_WRITE_FAILED: &str = "Could not update the review comment";
pub const THREAD_WRITE_BUSY: &str = "That comment is already being updated";
pub const THREAD_WRITE_UNCONFIRMED: &str = "The provider did not confirm the comment update";
pub const THREAD_WRITE_UNAVAILABLE: &str = "The comment cannot be changed from this view";
pub const JOB_WRITING_REVIEW_COMMENT: &str = "Updating the review comment";
pub const THREAD_SEND_TO_AGENT: &str = "Add to agent messages";
pub const JOB_BRIDGING_REVIEW_COMMENT: &str = "Adding the comment to the agent messages";
pub const REVIEW_AGENT_BRIDGE_FAILED: &str = "Could not add the comment to the agent messages";
pub const REVIEW_OPEN_AGENT_THREAD: &str = "Open agent thread";

pub fn reaction_emoji(reaction: ProviderReaction) -> &'static str {
    match reaction {
        ProviderReaction::ThumbsUp => "\u{1F44D}",
        ProviderReaction::ThumbsDown => "\u{1F44E}",
        ProviderReaction::Laugh => "\u{1F604}",
        ProviderReaction::Confused => "\u{1F615}",
        ProviderReaction::Heart => "\u{2764}\u{FE0F}",
        ProviderReaction::Hooray => "\u{1F389}",
        ProviderReaction::Rocket => "\u{1F680}",
        ProviderReaction::Eyes => "\u{1F440}",
    }
}

pub fn reaction_chip(reaction: ProviderReaction, count: u32) -> String {
    match count {
        0 => reaction_emoji(reaction).to_owned(),
        count => format!("{} {count}", reaction_emoji(reaction)),
    }
}

pub fn minimize_classifier_title(classifier: ProviderMinimizeClassifier) -> &'static str {
    match classifier {
        ProviderMinimizeClassifier::Abuse => "Abuse",
        ProviderMinimizeClassifier::Duplicate => "Duplicate",
        ProviderMinimizeClassifier::LowQuality => "Low quality",
        ProviderMinimizeClassifier::OffTopic => "Off topic",
        ProviderMinimizeClassifier::Outdated => "Outdated",
        ProviderMinimizeClassifier::Resolved => "Resolved",
        ProviderMinimizeClassifier::Spam => "Spam",
    }
}

pub fn minimized_reason_label(reason: &ProviderMinimizedReason) -> String {
    match reason {
        ProviderMinimizedReason::Known { classifier } => {
            format!("{THREAD_MINIMIZED_PREFIX}: {}", minimize_classifier_title(*classifier))
        }
        ProviderMinimizedReason::Other { .. } | ProviderMinimizedReason::Unspecified => {
            THREAD_MINIMIZED_PREFIX.to_owned()
        }
    }
}

pub fn author_association_label(association: ProviderAuthorAssociation) -> Option<&'static str> {
    match association {
        ProviderAuthorAssociation::Owner => Some("Owner"),
        ProviderAuthorAssociation::Member => Some("Member"),
        ProviderAuthorAssociation::Collaborator => Some("Collaborator"),
        ProviderAuthorAssociation::Contributor => Some("Contributor"),
        ProviderAuthorAssociation::FirstTimer => Some("First timer"),
        ProviderAuthorAssociation::FirstTimeContributor => Some("First-time contributor"),
        ProviderAuthorAssociation::Mannequin => Some("Mannequin"),
        ProviderAuthorAssociation::None => None,
    }
}

pub fn truncated_preview(head: &str) -> String {
    format!("{head}\u{2026}")
}

pub const REVIEW_TREE_COLLAPSE: &str = "«";
pub const REVIEW_TREE_EXPAND: &str = "»";

pub fn review_check_log_find_counter(
    position: Option<usize>,
    total: usize,
    truncated: bool,
) -> String {
    if !truncated {
        return super::find_counter(position, total);
    }
    match position {
        Some(at) => format!("{} of {total}+", at + 1),
        None => format!("{total}+ results"),
    }
}

pub const FULL_SIZE_TITLE: &str = "Diagram";
pub const FULL_SIZE_FIT: &str = "Fit";
pub const FULL_SIZE_ACTUAL: &str = "100 %";
pub const FULL_SIZE_COPY: &str = "Copy source";

pub fn full_size_zoom(percent: f32) -> String {
    format!("{percent:.0} %")
}

pub const FULL_SIZE_IMAGE: &str = "Image";

pub const REVIEW_AGENT_THREAD_UNAVAILABLE: &str =
    "The agent thread requires a receiving run and a linked repository";

pub const REVIEW_AGENT_BRIDGE_OTHER: &str =
    "Saved in your messages only; agents get only comments of a connected account, not edited";

pub const REVIEW_AGENT_BRIDGE_NOT_LOOKED_UP: &str =
    "Saved in your messages only; no linked repository to look up an agent";

pub fn review_agent_bridge_lookup_failed(error: &shared_errors::Error) -> String {
    format!("Saved in your messages only; agent lookup failed: {error}")
}
pub const REVIEW_SIDE_TAB_COMMITS: &str = "Commits";
pub const REVIEW_COMMITS_ALL: &str = "All changes";
pub const REVIEW_COMMITS_LOADING: &str = "Loading commits...";
pub const REVIEW_COMMITS_FAILED: &str = "Could not read the commits of this pull request";
pub const REVIEW_COMMITS_UNSYNCED: &str =
    "The commits are not synced for this head yet. Refresh to sync them.";
pub const REVIEW_COMMIT_NO_BASE: &str = "The pull request names no base commit to compare with";
pub const REVIEW_COMMIT_GONE: &str =
    "The commit you were reading is no longer part of this pull request";
pub const REVIEW_COMMIT_OPEN_FAILED: &str = "Could not switch commits";
pub const REVIEW_COMMIT_NO_PARENT: &str = "This commit has no parent to compare with";
pub const REVIEW_COMMITS_EMPTY: &str = "This pull request has no commits";
pub const REVIEW_COMMIT_UNLINKED: &str =
    "Open a local clone of this repository to see the changes of one commit";
