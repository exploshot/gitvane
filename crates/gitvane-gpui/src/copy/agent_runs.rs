use super::DOT_SEPARATOR;
use crate::model::RunAccount;
use workspace_runtime::tool_permissions::{ToolGroup, ToolPermission};

pub const AGENT_RUNS_COST_INCLUDED: &str = "Subscription";
pub const AGENT_RUNS_MODE_FLOWS: &str = "Flows";

pub fn agent_runs_tokens(tokens: u64) -> String {
    super::plural(tokens, "token", "tokens")
}

pub fn agent_runs_cost_usd(micros: u64) -> String {
    const MICROS_PER_DOLLAR: u64 = 1_000_000;
    const MICROS_PER_CENT: u64 = 10_000;
    let dollars = micros / MICROS_PER_DOLLAR;
    let cents = (micros % MICROS_PER_DOLLAR) / MICROS_PER_CENT;
    format!("${dollars}.{cents:02}")
}

pub fn agent_tool_call_title(tool: &str) -> String {
    format!("The agent waits to use {tool}")
}

pub fn agent_tool_call_notice(run: &str, tool: &str) -> String {
    format!("{run} waits to use {tool}. Allow or deny the call in the run.")
}

pub fn agent_tool_call_hidden(characters: usize) -> String {
    format!("Not everything is shown. Hidden or cut characters: {characters}.")
}

pub fn agent_tool_call_deadline(left: &str) -> String {
    format!("Counts for this call only. Denied without an answer in {left}.")
}

pub const AGENT_RUN_TITLE_REVIEW: &str = "Review";

pub fn agent_run_event(title: &str, state: &str) -> String {
    format!("{title}: {}", state.to_lowercase())
}

pub fn agent_runs_log_attempt(attempt: u64) -> String {
    format!("Attempt {attempt}")
}

pub fn agent_runs_short_title(kind: &str, short_id: &str) -> String {
    format!("{kind} {short_id}")
}

pub const AGENT_MARK_PROGRAM_UNKNOWN: &str = "an agent";
pub const AGENT_MARKS_JOB: &str = "Finding commits written by agents";
pub const AGENT_MARKS_LOAD_FAILED: &str = "Commits written by agents could not be marked";
const AGENT_MARK_OPEN: &str = "Click to open the run";

fn agent_mark_hint(line: String, day: Option<&str>) -> String {
    match day {
        Some(day) => format!("{line}, {day}\n{AGENT_MARK_OPEN}"),
        None => format!("{line}\n{AGENT_MARK_OPEN}"),
    }
}

pub fn agent_mark_written(program: &str, run: &str, day: Option<&str>) -> String {
    agent_mark_hint(format!("Written by {program} in the run '{run}'"), day)
}

pub fn agent_mark_changed(run: &str, day: Option<&str>) -> String {
    agent_mark_hint(format!("Started by an agent, changed afterwards\nRun '{run}'"), day)
}

pub fn agent_runs_failure_with_detail(label: &str, detail: &str) -> String {
    format!("{label}: {detail}")
}

pub fn agent_runs_cli_exit(code: i32) -> String {
    format!("The agent stopped with exit code {code}")
}

pub fn agent_runs_runner_exit(code: i32) -> String {
    format!("Runner exited with code {code}")
}

pub const AGENT_RUNS_CANCEL_WARNING: &str = "The run stops now. Its worktree and log stay.";

pub const AGENT_RUNS_CONFIRM_TITLE: &str = "Cancel this run";

pub const AGENT_RUN_STATE_QUEUED: &str = "Queued";
pub const AGENT_RUN_STATE_WAITING_FOR_ACCOUNT: &str = "Waiting for account";
pub const AGENT_RUN_STATE_PREPARING: &str = "Preparing";
pub const AGENT_RUN_STATE_RUNNING: &str = "Running";
pub const AGENT_RUN_STATE_IDLE: &str = "Waiting for you";
pub const AGENT_RUN_STATE_PAUSING: &str = "Pausing";
pub const AGENT_RUN_STATE_PAUSED: &str = "Paused";
pub const AGENT_RUN_STATE_CANCELLING: &str = "Cancelling";
pub const AGENT_RUN_STATE_COMPLETED: &str = "Completed";
pub const AGENT_RUN_STATE_FAILED: &str = "Failed";
pub const AGENT_RUN_STATE_CANCELLED: &str = "Cancelled";
pub const AGENT_RUN_STATE_RECOVERY_BLOCKED: &str = "Recovery blocked";

pub const AGENT_RUN_GROUP_NEEDS_YOU: &str = "Needs you";
pub const AGENT_RUN_GROUP_ACTIVE: &str = "Running";
pub const AGENT_RUN_GROUP_QUEUED: &str = "Queued";
pub const AGENT_RUN_GROUP_FINISHED: &str = "Finished";

pub const AGENT_RUN_CONTROL_PAUSE: &str = "Pause";
pub const AGENT_RUN_CONTROL_RESUME: &str = "Resume";
pub const AGENT_RUN_CONTROL_CHECK_INBOX: &str = "Check inbox";
pub const AGENT_RUN_CONTROL_CANCEL: &str = "Cancel run";
pub const AGENT_RUN_CONTROL_RUN_AGAIN: &str = "Run again";

pub const AGENT_RUN_KIND_LOCAL_TASK: &str = "Local task";
pub const AGENT_RUN_KIND_AUTHOR: &str = "Author";
pub const AGENT_RUN_KIND_REVIEWER: &str = "Reviewer";
pub const AGENT_RUN_KIND_CONFLICT: &str = "Conflict";
pub const AGENT_RUN_KIND_USER_LAYER_BUILD: &str = "Layer build";
pub const AGENT_RUN_KIND_ACCOUNT_SIGN_IN: &str = "Account sign-in";

pub const AGENT_RUN_STEP_ADMISSION: &str = "Admission";
pub const AGENT_RUN_STEP_WORKTREE_CREATE: &str = "Create worktree";
pub const AGENT_RUN_STEP_RUNNER_START: &str = "Start runner";
pub const AGENT_RUN_STEP_EXECUTION: &str = "Execution";
pub const AGENT_RUN_STEP_EGRESS_DENIED: &str = "Blocked request";
pub const AGENT_RUN_STEP_GUEST_EXIT: &str = "Guest exit";
pub const AGENT_RUN_STEP_OUTPUT_ARTIFACT: &str = "Output artifact";
pub const AGENT_RUN_STEP_PAUSE: &str = "Pause";
pub const AGENT_RUN_STEP_STOP: &str = "Stop";
pub const AGENT_RUN_STEP_RECONCILE: &str = "Reconcile";
pub const AGENT_RUN_STEP_WORKTREE_CLEANUP: &str = "Clean up worktree";

pub fn agent_vendor_name(vendor: &str) -> &str {
    match vendor {
        "anthropic" => "Anthropic",
        "openai" => "OpenAI",
        "google" => "Google",
        named => named,
    }
}

pub const AGENT_RUN_FACT_PROVIDER: &str = "Provider";
pub const AGENT_RUN_FACT_TICKET: &str = "Ticket";
pub const AGENT_RUN_FACT_REPOSITORY: &str = "Repository";
pub const AGENT_RUN_FACT_WORKTREE: &str = "Worktree";
pub const AGENT_RUN_FACT_LEASE: &str = "Lease holder";
pub const AGENT_RUN_FACT_ISOLATION: &str = "Runs in";
pub const AGENT_RUN_FACT_TIME: &str = "Time";
pub const AGENT_RUN_FACT_TOKENS_IN: &str = "Tokens in";
pub const AGENT_RUN_FACT_TOKENS_OUT: &str = "Tokens out";
pub const AGENT_RUN_FACT_ATTEMPT: &str = "Attempt";
pub const AGENT_RUN_FACT_STARTED: &str = "Started";
pub const AGENT_RUN_FACT_FLOW: &str = "Flow";

pub fn agent_runs_lease_holder(owner: &str, task: &str) -> String {
    format!("{owner}{DOT_SEPARATOR}{task}")
}

pub fn agent_runs_worktree_fact(path: &str, availability: &str) -> String {
    format!("{path}{DOT_SEPARATOR}{availability}")
}

pub const AGENT_RUN_WORKTREE_NONE: &str = "No worktree";
pub const AGENT_RUN_WORKTREE_AVAILABLE: &str = "Available";
pub const AGENT_RUN_WORKTREE_REMOVED: &str = "Removed";
pub const AGENT_RUN_WORKTREE_MISSING: &str = "Missing";
pub const AGENT_RUN_WORKTREE_UNAVAILABLE: &str = "Unavailable";

pub const AGENT_RUN_TAB_RAW: &str = "Raw output";
pub const AGENT_RUN_TAB_EGRESS: &str = "Network";
pub const AGENT_RUN_FOLLOW: &str = "Follow";

pub const AGENT_RUNS_EMPTY_TITLE: &str = "No agent runs yet";
pub const AGENT_RUNS_EMPTY: &str =
    "Runs start from a flow. Open Flows, pick one and run it against this repository.";
pub const AGENT_RUNS_NEW: &str = "New run";
pub const AGENT_RUNS_OPEN_FLOW: &str = "Open flow";
pub const AGENT_RUNS_SEARCH_PLACEHOLDER: &str = "Search runs";
pub const AGENT_RUNS_NO_MATCHES: &str = "No runs match your search.";
pub const AGENT_RUN_TAIL_STOPPED: &str = "Stopped by you";
pub const AGENT_RUN_TAIL_WAITING: &str = "Waiting for a free slot";
pub const AGENT_RUN_TAIL_REPOSITORY_BUSY: &str = "Waiting for another run in this repository";
pub const AGENT_RUN_TAIL_SIGN_INS_IN_USE: &str = "Waiting for a free sign-in";
pub const AGENT_RUN_TAIL_FORK_CONFIRMATION: &str = "Waiting for you to confirm the fork's code";
pub const AGENT_RUNS_NO_REPOSITORY_TITLE: &str = "No repository open";
pub const AGENT_RUNS_NO_REPOSITORY: &str = "Open a repository to see its agent runs.";
pub const AGENT_RUNS_REMOTE_UNAVAILABLE_TITLE: &str = "Agent runs unavailable";
pub const AGENT_RUNS_REMOTE_UNAVAILABLE: &str =
    "Agent runs for SSH repositories are unavailable in this view.";
pub const AGENT_RUNS_SELECTION_MISSING: &str = "No run selected";
pub const AGENT_RUNS_SELECT_RUN: &str =
    "The run is no longer listed. Pick another run on the left.";
pub const AGENT_RUNS_OUTPUT_PENDING: &str = "Output appears when the run finishes.";
pub const AGENT_RUNS_NO_OUTPUT: &str = "This run left no output.";
pub const AGENT_RUNS_OUTPUT_REJECTED: &str = "The output of this run was rejected.";
pub const AGENT_RUNS_OUTPUT_IN_FILES: &str = "The output is only in the files of this run.";
pub const AGENT_FILE_OUTPUT: &str = "Agent output";
pub const AGENT_FILE_MACHINE_CONSOLE: &str = "Virtual machine console";
pub const AGENT_FILE_ERRORS: &str = "Error output";
pub const AGENT_FILE_CONNECTION: &str = "Connection problem";
pub const AGENT_FILE_REJECTION: &str = "Why output was rejected";
pub const AGENT_FILE_TERMINAL: &str = "Terminal use";
pub const AGENT_RUNS_ARTIFACTS_EMPTY: &str = "This run has no artifacts.";
pub const AGENT_RUNS_EGRESS_EMPTY: &str = "No network requests were recorded.";
pub const AGENT_RUNS_ARTIFACT_STALE: &str = "Artifact chunk arrived out of order";
pub const AGENT_RUNS_ARTIFACT_NOT_TEXT: &str = "Artifact is not valid text";

pub const AGENT_RUNS_LOAD_GROUP: &str = "agent-runs-load";
pub const AGENT_RUNS_METRICS_GROUP: &str = "agent-runs-metrics";
pub const AGENT_RUNS_CONTROL_GROUP: &str = "agent-runs-control";
pub const AGENT_RUNS_START_GROUP: &str = "agent-runs-start";
pub const AGENT_RUNS_DECIDE_GROUP: &str = "agent-runs-decide";
pub const AGENT_RUNS_POLL_GROUP: &str = "agent-runs-poll";
pub const AGENT_RUNS_WATCH_GROUP: &str = "agent-runs-watch";
pub const JOB_LOADING_AGENT_RUNS: &str = "Loading agent runs";
pub const JOB_PAUSING_AGENT_RUN: &str = "Pausing run";
pub const JOB_RESUMING_AGENT_RUN: &str = "Resuming run";
pub const JOB_CHECKING_AGENT_RUN_INBOX: &str = "Checking inbox";
pub const JOB_CANCELLING_AGENT_RUN: &str = "Cancelling run";
pub const JOB_LOADING_AGENT_RUN_DETAIL: &str = "Loading run details";
pub const JOB_LOADING_AGENT_RUN_OUTPUT: &str = "Loading run output";
pub const JOB_LOADING_AGENT_RUN_ARTIFACT: &str = "Loading artifact";
pub const JOB_OPENING_MACHINE_TERMINAL: &str = "Opening a terminal in the virtual machine";
pub const AGENT_RUNS_MACHINE_TERMINAL_FAILED: &str = "The terminal could not be opened";
pub const JOB_LOADING_TASK_BRANCHES: &str = "Loading branches";
pub const JOB_STARTING_AGENT_RUN: &str = "Starting agent";
pub const JOB_DECIDING_FLOW: &str = "Applying flow decision";

pub const AGENT_RUNS_FLOW_LINK_GROUP: &str = "agent-runs-flow-link";
pub const AGENT_RUNS_FLOW_LINK_FAILED: &str = "The flow of this run could not be loaded";
pub const AGENT_RUNS_LOAD_FAILED: &str = "Agent runs could not be loaded";
pub const AGENT_RUNS_WATCH_FAILED: &str = "Agent runs no longer update; restart GitVane";
pub const AGENT_RUNS_CONTROL_FAILED: &str = "Run control failed";
pub const AGENT_RUNS_CANCEL_AFTER_START_FAILED: &str = "Run started; cancel failed";
pub const AGENT_RUNS_START_FAILED: &str = "Agent could not be started";

pub const AGENT_ACCESS_GROUP: &str = "agent-runs-access";
pub const JOB_SAVING_AGENT_ACCESS: &str = "Saving";
pub const AGENT_ACCESS_SAVE_FAILED: &str = "The setting could not be saved";

pub const AGENT_ACCESS_SAVE: &str = "Save";
pub const AGENT_ACCESS_CHOICE_TITLE: &str = "Agent runs";
pub const AGENT_ACCESS_DOCS_LINK: &str = "Compare the choices";
pub const AGENT_ACCESS_DOCS_OPEN_FAILED: &str = "Could not open the page about agents";
pub const AGENT_ACCESS_NOT_ALLOWED_LABEL: &str = "Not allowed";
pub const AGENT_ACCESS_ON_THIS_COMPUTER_LABEL: &str = "On this computer";
pub const AGENT_ACCESS_IN_MICRO_VM_LABEL: &str = "In a microVM";
pub const AGENT_ACCESS_ON_THIS_COMPUTER_WARNING: &str = "Full access as you";
pub const AGENT_ACCESS_ASK_TITLE: &str = "Let agents run on this computer?";
pub const AGENT_ACCESS_ASK_CONFIRM: &str = "Allow";
pub const AGENT_ACCESS_HOST_TERMINAL_NOTE: &str =
    "An agent running on this computer can reach the built-in terminal.";

pub const AGENT_ACCESS_FORK_TITLE: &str = "Unconfirmed commit";
pub const AGENT_ACCESS_FORK_RUN: &str = "Run";

pub const ACCOUNT_PREFERENCE_TITLE: &str = "Model account";
pub const ACCOUNT_PREFERENCE_BOTH_BODY: &str = "You have a subscription account and an API key account. Choose how agent runs use them. You can change this in the account settings.";
pub const ACCOUNT_PREFERENCE_SOLO_BODY: &str = "You have an API key account and no subscription account. May agent runs use it? Its use is charged to the key.";
pub const ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_LABEL: &str =
    "Subscription first, API key when it is at its limit or busy";
pub const ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_DETAIL: &str =
    "The key is charged only while the subscription cannot take the run.";
pub const ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_DETAIL: &str =
    "At its limit a run waits or ends with the reason. The key is used only when you choose it.";
pub const ACCOUNT_PREFERENCE_KEY_FIRST_DETAIL: &str = "At the spending limit of the key the run ends with the reason. It does not move to the \
     subscription.";
pub const ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_LABEL: &str = "Subscription only";
pub const ACCOUNT_PREFERENCE_KEY_FIRST_LABEL: &str = "API key first";
pub const ACCOUNT_PREFERENCE_ALLOW_LABEL: &str = "Agents may use it";
pub const ACCOUNT_PREFERENCE_DENY_LABEL: &str = "Only when I choose it for a run";

pub const ACCOUNT_PREFERENCE_NO_TOTAL_LIMIT: &str = "Outside flows there is no total limit over several runs; flow runs have their own. Change the limit per run in Model providers.";

pub fn account_run_limits<'a>(accounts: impl Iterator<Item = &'a RunAccount>) -> String {
    let lines: Vec<String> = accounts
        .filter_map(|account| {
            let limit = super::model_run_limit(account.limit?);
            Some(format!("{}: {limit}.", account.name))
        })
        .collect();
    lines.join(" ")
}

pub fn agent_access_repository(name: &str) -> String {
    format!("Repository: {name}")
}

pub const AGENT_ACCESS_SETTINGS_NOT_SET: &str = "No choice yet";
pub const AGENT_ACCESS_SETTINGS_LOADING: &str = "Loading\u{2026}";
pub const AGENT_ACCESS_REMOTE_NOTICE: &str = "This choice belongs to the computer where this repository lives. Set it there with \
     gv repo settings set agents.runs.";
pub const AGENT_ACCESS_LOAD_FAILED: &str = "Could not load where agents may run";
pub const AGENT_ACCESS_CHANGE_SETTING: &str = "Change setting";
pub const AGENT_ACCESS_WAITING_FOR_CHOICE: &str =
    "Waiting for you to choose where agents may run in this repository";

pub const AGENT_TOOLS_GROUP: &str = "GitVane tools for agents";
pub const AGENT_TOOLS_MIXED: &str = "Mixed";
pub const AGENT_TOOLS_SAVE_FAILED: &str = "Could not save what agents may do";
pub const AGENT_TOOLS_LOAD_FAILED: &str = "Could not load what agents may do";

pub const AGENT_NOTES_LABEL: &str = "Add notes on code";
pub const AGENT_TOOLS_ABOUT: &[&str] = &[
    "Sets what agents in this repository may do through GitVane, once agents are allowed here.",
    "A change counts for new runs. Running agents lose these tools until they start again.",
    "Notes: an agent may add them once you have added one. It changes and removes only those of its own run.",
    "Notes carry the agent's name, members of a linked space see them, and only this computer can remove them.",
];

pub fn agent_notes_choice(allowed: bool) -> &'static str {
    match allowed {
        true => "On",
        false => "Off",
    }
}

pub const fn agent_tool_group(group: ToolGroup) -> &'static str {
    match group {
        ToolGroup::Read => "Read the repository",
        ToolGroup::Worktree => "Change the run's own copy",
        ToolGroup::Reviews => "Reviews",
        ToolGroup::Tickets => "Tickets",
        ToolGroup::Delivery => "Delivery",
    }
}

pub fn agent_tool_permission(permission: ToolPermission) -> &'static str {
    match permission {
        ToolPermission::Allowed => "Allowed",
        ToolPermission::AskMe => "Ask me",
        ToolPermission::NotAllowed => AGENT_ACCESS_NOT_ALLOWED_LABEL,
    }
}

pub const AGENT_ACCESS_STOP_ACTIVE_RUNS_TITLE: &str = "Stop active runs?";
pub const AGENT_ACCESS_STOP_ACTIVE_RUNS_WARNING: &str =
    "These runs keep the setting they started with; they do not stop on their own.";
pub const AGENT_ACCESS_STOP_ACTIVE_RUNS_CONFIRM: &str = "Stop active runs";
pub const JOB_STOPPING_AGENT_RUNS: &str = "Stopping active runs";
pub const AGENT_ACCESS_STOP_FAILED: &str = "Some active runs could not be stopped";

pub fn agent_access_active_run_count(count: usize) -> String {
    super::plural(count, "active run", "active runs")
}

pub const AGENT_RUNS_RERUN_FLOW_OWNED: &str =
    "This run belongs to a flow and cannot be run again here. Use Open flow, then Run flow.";
pub const AGENT_RUNS_FLOW_DECISION_FAILED: &str = "Flow decision failed";

pub const FLOW_DECISION_APPROVE: &str = "Approve";
pub const FLOW_DECISION_MERGE: &str = "Merge the changes";
pub const FLOW_DECISION_RETRY_CHECKS: &str = "Run the checks again";
pub const FLOW_DECISION_REJECT: &str = "Reject";
pub const FLOW_DECISION_RESUME: &str = "Resume";
pub const FLOW_DECISION_STOP: &str = "Stop";

pub const AGENT_RUN_FAILURE_ADMISSION: &str = "Admission refused";
pub const AGENT_RUN_FAILURE_MODEL_UNAVAILABLE: &str = "Model unavailable";
pub const AGENT_RUN_FAILURE_SIGN_IN_EXPIRED: &str = "The model account has no valid sign-in for \
    this run. Sign in again in Settings, Model providers.";
pub const AGENT_RUN_FAILURE_MODEL_REJECTED: &str = "Model rejected the request";
pub const AGENT_RUN_FAILURE_KEY_ACCOUNT_ANSWER_REQUIRED: &str = "The only account for this model is \
    paid by API key and agents may not use it on their own. Check it in Settings, Model providers.";
pub const AGENT_RUN_FAILURE_TOOL_DENIED: &str = "Tool use denied";
pub const AGENT_RUN_FAILURE_TOOL_STOPPED: &str = "Tool call stopped";
pub const AGENT_RUN_FAILURE_TOOL_REJECTED: &str = "Tool result rejected";
pub const AGENT_RUN_FAILURE_TOOL_SERVER: &str = "Tool server failed to start";
pub const AGENT_RUN_FAILURE_INVALID_REQUEST: &str = "Invalid request";
pub const AGENT_RUN_FAILURE_VALIDATION: &str = "Validation failed";
pub const AGENT_RUN_FAILURE_OUTPUT_UNREAD: &str = "Output was never read";
pub const AGENT_RUN_FAILURE_OUTPUT_INVALID: &str = "Output rejected";
pub const AGENT_RUN_FAILURE_BUILT_IN_TOOL: &str =
    "Antigravity used one of its own tools, which GitVane does not allow";
pub const AGENT_RUN_FAILURE_ENVIRONMENT_CONFIGURATION: &str = "Environment configuration invalid";
pub const AGENT_RUN_FAILURE_ENVIRONMENT_SETUP: &str = "Environment setup failed";
pub const AGENT_RUN_FAILURE_ENVIRONMENT_LAYER: &str = "Environment layer unavailable";
pub const AGENT_RUN_FAILURE_ISOLATION_UNAVAILABLE: &str = "Isolation unavailable";
pub const AGENT_RUN_FAILURE_FORK_CONFIRMATION: &str = "Commit from a fork not confirmed";
pub const AGENT_RUN_FAILURE_LEASE_OCCUPIED: &str = "Worktree is leased by another run";
pub const AGENT_RUN_FAILURE_LEASE_FENCED: &str = "Worktree lease was fenced";
pub const AGENT_RUN_FAILURE_WORKTREE_CHANGED: &str = "Worktree changed";
pub const AGENT_RUN_FAILURE_SOURCE_UNAVAILABLE: &str = "Source unavailable";
pub const AGENT_RUN_FAILURE_PARENT_FLOW_ENDED: &str = "Parent flow ended";
pub const AGENT_RUN_FAILURE_SESSION_UNAVAILABLE: &str = "Session unavailable";
pub const AGENT_RUN_FAILURE_INBOX: &str = "Inbox delivery failed";
pub const AGENT_RUN_FAILURE_USER_LAYER: &str = "Layer base incompatible";
pub const AGENT_RUN_FAILURE_BUNDLE_MISMATCH: &str = "Staged bundle mismatch";
pub const AGENT_RUN_FAILURE_RUNNER: &str = "Runner failed";
pub const AGENT_RUN_FAILURE_LEFTOVERS_ENDED: &str = "GitVane closed, so the run stopped and its processes were ended. Log and changes are kept; Run again starts a new run.";
pub const AGENT_RUN_FAILURE_APP_CLOSED: &str = "The run stopped when GitVane closed. Its log and \
    changes are kept. Run again starts anew and does not continue this run.";
pub const AGENT_RUN_FAILURE_EGRESS_STALLED: &str = "Network egress stalled";
pub const AGENT_RUN_FAILURE_ATTEMPTS_EXHAUSTED: &str =
    "Every attempt stopped at the account's rate or quota limit.";
pub const AGENT_RUN_FAILURE_STOP_UNCONFIRMED: &str = "Stop was not confirmed";
pub const AGENT_RUN_FAILURE_PERSISTENCE: &str = "GitVane could not read or save the state of \
    this run. Choose Run again.";

pub const AGENT_RUNS_TITLE: &str = "Agents";
pub const AGENT_RUN_FOLDER_MISSING: &str = "Repository folder missing";

pub fn agents_tab(needs_you: usize) -> String {
    match needs_you {
        0 => AGENT_RUNS_TITLE.to_owned(),
        count => format!("{AGENT_RUNS_TITLE} ({count})"),
    }
}
pub const AGENT_RUNS_LOAD_MORE: &str = "Load more";
pub const AGENT_RUNS_LOG_COPY_FAILED: &str = "Could not copy the run log";
pub const AGENT_RUNS_FLOW_DECISION_WARNING: &str = "This decision cannot be undone.";
pub const AGENT_RUNS_OPEN_WORKTREE: &str = "Open worktree";
pub const AGENT_RUNS_OPEN_TERMINAL: &str = "Open terminal";
pub const AGENT_RUNS_OPEN_RUN: &str = "Open run";
pub const AGENT_RUN_FACT_ID: &str = "Run id";
pub const AGENT_RUN_FACT_CONFLICT: &str = "Repository busy with";
pub const AGENT_RUN_USER_LAYER_ABOUT: &[&str] =
    &["User built or modified guest images are unsupported and unverified."];
pub const AGENT_RUN_CONTROL_PUBLISH: &str = "Open local pull request";
pub const JOB_PUBLISHING_AGENT_RUN: &str = "Opening local pull request";
pub const AGENT_RUNS_PUBLISH_GROUP: &str = "agent-runs-publish";
pub const AGENT_RUNS_PUBLISH_FAILED: &str = "The local pull request could not be opened";
pub const AGENT_RUNS_PUBLISHED: &str = "Local pull request opened or revised.";
pub const AGENT_RUNS_PUBLISH_PENDING: &str = "The pull request was updated, but it changed again during \
     publishing. Check it before you publish again.";
pub const AGENT_RUNS_PUBLISH_UNAVAILABLE: &str =
    "The committed agent result is no longer available.";
pub const AGENT_RUNS_PUBLISH_UNREADABLE: &str =
    "The agent worktree cannot be read, so its result was not published.";
pub const AGENT_RUNS_PUBLISH_NO_CHANGES: &str =
    "The agent changed no files, so there is nothing to publish.";
pub const AGENT_RUNS_PUBLISH_SIGN_IN_TOKEN: &str = "The changes hold a sign-in token, so they \
    were not committed. Remove it in the run's worktree, then publish again.";
pub const AGENT_RUNS_PUBLISH_NESTED_REPOSITORY: &str = "The changes hold a repository inside the \
    repository, so they were not committed. Remove it in the run's worktree, then publish again.";
pub const AGENT_RUNS_PUBLISH_BUSY: &str = "The repository is busy. Try again.";
pub const AGENT_RUNS_PUBLISH_CHANGED: &str = "The pull request changed since this run started. \
    Start a revision run with Revise with agent on the pull request.";
pub const AGENT_RUNS_PUBLISH_EXISTS: &str = "The pull request of this run exists already, with \
    another result. Start a revision run with Revise with agent on that pull request.";
pub const AGENT_RUNS_PUBLISH_MERGED: &str =
    "The pull request of this run is already merged. Start a new run for further changes.";
pub const AGENT_RUNS_PUBLISH_MISSING: &str = "The pull request of this run no longer exists.";
pub const AGENT_RUNS_PUBLISH_CORRUPT: &str =
    "The stored pull request cannot be read, so it was not changed.";
pub const AGENT_RUNS_PUBLISH_EXHAUSTED: &str = "The pull request takes no more revisions.";

pub fn agent_runs_publish_uncommitted(files: &[String]) -> String {
    format!(
        "These files of the run are not committed: {}. Commit or discard them in the run's \
         worktree, then try again.",
        agent_runs_named_files(files)
    )
}

pub fn agent_runs_publish_ignored(files: &[String]) -> String {
    format!(
        "The agent changed only ignored files, so there is nothing to publish: {}.",
        agent_runs_named_files(files)
    )
}

fn agent_runs_named_files(files: &[String]) -> String {
    let named: Vec<&str> = files.iter().take(AGENT_RUNS_NAMED_FILES).map(String::as_str).collect();
    let more = files.len().saturating_sub(named.len());
    let rest = if more == 0 { String::new() } else { format!(" and {more} more") };
    format!("{}{rest}", named.join(", "))
}
const AGENT_RUNS_NAMED_FILES: usize = 5;

pub const AGENT_RUN_FACT_EARLIER: &str = "Earlier run";

pub fn agent_runs_earlier_changes(run: &str) -> String {
    format!("The changes of run {run} are kept there")
}

pub fn agent_runs_spent(reason: &str, tokens: &str) -> String {
    format!("{reason}. Spent: {tokens}.")
}

pub fn agent_runs_partial_steps(count: usize) -> String {
    format!("Showing the first {count} recorded steps; more history is available.")
}

pub fn agent_runs_partial_artifacts(count: usize) -> String {
    format!("Showing the first {count} recorded artifacts; more history is available.")
}

pub fn agent_runs_user_layer(name: &str) -> String {
    format!("Attached user layer: {name}")
}

pub fn agent_runs_artifact_digest(digest: &str) -> String {
    format!("SHA-256 {digest}")
}
pub const AGENT_RUNS_FACTS_TITLE: &str = "Facts";

pub fn agent_runs_dropped_lines(count: usize) -> String {
    format!("Earlier lines dropped: {count}")
}

pub fn agent_runs_log_file(name: &str, size_bytes: u64) -> String {
    format!("{name}{DOT_SEPARATOR}{size_bytes} B")
}

pub fn agent_runs_artifact_meta(size_bytes: u64, age: &str) -> String {
    format!("{size_bytes} B{DOT_SEPARATOR}{age}")
}

pub fn agent_runs_egress_denial(host: &str, port: Option<u16>, reason: &str, count: u64) -> String {
    match port {
        Some(port) => {
            format!("{host}:{port}{DOT_SEPARATOR}{reason}{DOT_SEPARATOR}{count}x")
        }
        None => format!("{host}{DOT_SEPARATOR}{reason}{DOT_SEPARATOR}{count}x"),
    }
}

pub fn agent_runs_egress_allowed(host: &str, status: Option<u16>, elapsed_ms: u64) -> String {
    let taken = format!("{elapsed_ms} ms");
    match status {
        Some(status) => format!("{host}{DOT_SEPARATOR}{status}{DOT_SEPARATOR}{taken}"),
        None => format!("{host}{DOT_SEPARATOR}{taken}"),
    }
}

pub fn agent_runs_egress_overflow(count: u64) -> String {
    format!("{count} more not shown")
}

pub const AGENT_RUN_EGRESS_HOST_NOT_ALLOWED: &str = "Host not allowed";
pub const AGENT_RUN_EGRESS_HOST_APPROVAL_REQUIRED: &str = "Host needs approval";
pub const AGENT_RUN_EGRESS_FLOW_LIMIT: &str = "Flow limit reached";
pub const AGENT_RUN_EGRESS_SOCKET_STALLED: &str = "Socket stalled";
pub const AGENT_RUN_EGRESS_RESOLUTION_TIMED_OUT: &str = "Resolution timed out";
pub const AGENT_RUN_EGRESS_ADDRESS_FORBIDDEN: &str = "Address forbidden";
pub const AGENT_RUN_EGRESS_INVALID_REQUEST: &str = "Invalid request";
pub const AGENT_RUN_EGRESS_REQUEST_TOO_LARGE: &str = "Request over 32 MiB";
pub const AGENT_RUN_EGRESS_IDENTITY_UNVERIFIED: &str = "Google account of a token not checked";
pub const AGENT_RUN_EGRESS_REDIRECT_NOT_ALLOWED: &str = "Redirect not allowed";
pub const AGENT_RUN_EGRESS_RESOLUTION_CHANGED: &str = "Resolution changed";
pub const AGENT_RUN_EGRESS_CREDENTIAL_UNAVAILABLE: &str = "Credential unavailable";
pub const AGENT_RUN_EGRESS_PATH_NOT_ALLOWED: &str =
    "Address path not allowed. A newer agent program may need a newer GitVane";
pub const AGENT_RUN_EGRESS_FOREIGN_CREDENTIAL: &str =
    "A key or token of another account was refused";
pub const AGENT_RUN_EGRESS_TRANSPORT_FAILED: &str = "Transport failed";

pub fn flow_waits_for_sign_in(title: &str) -> String {
    format!(
        "{title} waits: its model account has no valid sign-in. Sign in in Settings, Model \
         providers, then resume the flow."
    )
}
pub const AGENT_RUN_ATTENTION_GROUP: &str = "agent-run-attention";
pub const AGENT_TOOL_CALLS_GROUP: &str = "agent-tool-calls";
pub const AGENT_TOOL_CALLS_LOAD_GROUP: &str = "agent-tool-calls-load";
pub const AGENT_TOOL_CALLS_LOAD_FAILED: &str = "Waiting tool calls could not be loaded";
pub const AGENT_TOOL_CALL_ANSWER_GROUP: &str = "agent-tool-call-answer";
pub const AGENT_TOOL_CALL_ANSWER_FAILED: &str = "The tool call was not answered";
pub const AGENT_TOOL_CALL_ALLOW: &str = "Allow once";
pub const AGENT_TOOL_CALL_DENY: &str = "Deny";
pub const JOB_ANSWERING_TOOL_CALL: &str = "Answering tool call";
