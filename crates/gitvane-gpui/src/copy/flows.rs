use shared_types::flow::FlowLimits;
use workspace_runtime::flow_edit::FlowChange;
use workspace_runtime::flows::{
    FLOW_AGENT_ANTIGRAVITY, FLOW_AGENT_AUTOMATIC, FLOW_AGENT_CLAUDE, FLOW_AGENT_CODEX,
};

use super::DOT_SEPARATOR;

pub const FLOWS_SELECT_PROMPT: &str = "Select a flow to see its steps and runs.";
pub const FLOWS_SEARCH_PLACEHOLDER: &str = "Search flows";
pub const FLOWS_NEW: &str = "New flow";
pub const FLOWS_IMPORT: &str = "Import";
pub const FLOWS_EMPTY_LIBRARY: &str = "No flows match this search.";
pub const FLOW_NAME_PLACEHOLDER: &str = "Flow name";
pub const FLOWS_IMPORT_TEXT_LABEL: &str = "Flow as text";
pub const FLOWS_IMPORT_TEXT_PLACEHOLDER: &str = "Paste a flow";
pub const FLOWS_IMPORT_FILE: &str = "Choose file";
pub const FLOW_CREATE: &str = "Create";
pub const FLOWS_IMPORT_PROMPT: &str = "Import flow";
pub const FLOW_DUPLICATE: &str = "Duplicate";
pub const FLOW_ARCHIVE: &str = "Archive";
pub const FLOW_RESTORE: &str = "Restore";
pub const FLOW_STATE_ARCHIVED: &str = "Archived";
pub const FLOWS_LOAD_GROUP: &str = "flows-load";
pub const FLOWS_ACTION_GROUP: &str = "flows-action";
pub const FLOWS_LOAD_FAILED: &str = "Flow library unavailable";
pub const FLOWS_CREATE_FAILED: &str = "Flow could not be created";
pub const FLOWS_IMPORT_FAILED: &str = "Flow could not be imported";
pub const FLOWS_DUPLICATE_FAILED: &str = "Flow could not be duplicated";
pub const FLOWS_ARCHIVE_FAILED: &str = "Flow could not be archived";
pub const FLOWS_RESTORE_FAILED: &str = "Flow could not be restored";
pub const JOB_READING_FLOW_FILE: &str = "Reading flow file";
pub const JOB_LOADING_FLOWS: &str = "Loading flows";
pub const JOB_CREATING_FLOW: &str = "Creating flow";
pub const JOB_IMPORTING_FLOW: &str = "Importing flow";
pub const JOB_DUPLICATING_FLOW: &str = "Duplicating flow";
pub const JOB_ARCHIVING_FLOW: &str = "Archiving flow";
pub const JOB_RESTORING_FLOW: &str = "Restoring flow";
pub const FLOWS_OPEN_GROUP: &str = "flows-open";
pub const FLOWS_OPEN_FAILED: &str = "Flow could not be opened";
pub const JOB_OPENING_FLOW: &str = "Opening flow";
pub const FLOW_RUN: &str = "Run flow";
pub const FLOW_TAB_DESIGNER: &str = "Steps";
pub const FLOW_DETAIL_MAX_PARALLEL: &str = "Agents at once";
pub const FLOW_DETAIL_MAX_STEPS: &str = "Stops after";
pub const FLOW_DETAIL_ISOLATION: &str = "Works in";
pub const FLOW_DETAIL_CONCURRENCY: &str = "At once";
pub const FLOW_DETAIL_ATTEMPTS: &str = "Tries at most";
pub const FLOW_COLUMN_STARTED: &str = "Started";
pub const FLOW_COLUMN_DURATION: &str = "Time";
pub const FLOW_COLUMN_STEP: &str = "At step";
pub const FLOW_RUN_TITLE_LABEL: &str = "Task title";
pub const FLOW_RUN_TITLE_PLACEHOLDER: &str = "Name this task";
pub const FLOW_RUN_BRIEF_LABEL: &str = "What should be done";
pub const FLOW_RUN_BRIEF_PLACEHOLDER: &str = "Describe what the agents should deliver";
pub const FLOW_RUN_BRANCH_LABEL: &str = "Into branch";
pub const FLOW_RUN_PLAN_LABEL: &str = "Your plan, one task per line (optional)";
pub const FLOW_RUN_PLAN_PLACEHOLDER: &str = "Left empty, the agents plan";
pub const FLOW_RUN_START: &str = "Start";
pub const FLOW_RUN_NEEDS_VERSION: &str = "Save a version to run this flow.";
pub const FLOW_RUN_NEEDS_SAVED_DRAFT: &str = "Save or discard the draft changes to run this flow.";
pub const FLOW_STEPPER_UNSET: &str = "unset";
pub const FLOW_RUN_NEEDS_TITLE: &str = "Enter a task title.";
pub const FLOW_RUN_NEEDS_BRANCH: &str = "Enter a target branch.";
pub const FLOW_RUN_NEEDS_REPOSITORY: &str = "Open a repository to run this flow in.";
pub const FLOW_RUN_REPOSITORY_LABEL: &str = "Repository";
pub const JOB_STARTING_FLOW: &str = "Starting flow";
pub const FLOWS_START_GROUP: &str = "flows-start";
pub const FLOWS_START_FAILED: &str = "Flow could not be started";
pub const FLOW_TAB_RUNS: &str = "Runs";
pub const FLOW_RUNS_REFRESH: &str = "Refresh";
pub const FLOW_RUNS_FILTER_ALL: &str = "All";
pub const FLOW_RUNS_FILTER_RUNNING: &str = "Running";
pub const FLOW_RUNS_FILTER_COMPLETED: &str = "Completed";
pub const FLOW_RUNS_FILTER_FAILED: &str = "Failed";
pub const FLOW_RUNS_EMPTY: &str = "This flow has not run yet.";
pub const FLOW_RUNS_EMPTY_FILTERED: &str = "No runs match this filter.";
pub const FLOW_RUNS_GROUP: &str = "flows-runs";
pub const FLOW_RUNS_FAILED: &str = "Flow executions unavailable";
pub const JOB_LOADING_RUNS: &str = "Loading flow executions";
pub const FLOW_RUN_DETAIL_VERSION: &str = "Flow version";
pub const FLOW_RUN_DETAIL_STARTED: &str = "Started";
pub const FLOW_RUN_DETAIL_DURATION: &str = "Time";
pub const FLOW_RUN_EVENTS_TITLE: &str = "What happened";
pub const FLOW_RUN_STATE_RUNNING: &str = "Running";
pub const FLOW_RUN_STATE_INTERRUPTED: &str = "Interrupted";
pub const FLOW_RUN_STATE_WAITING_REVIEW: &str = "Waiting for you";
pub const FLOW_RUN_STATE_WAITING_DELIVERY: &str = "Ready to merge";
pub const FLOW_RUN_STATE_WAITING_GATE_RETRY: &str = "Checks did not pass";
pub const FLOW_RUN_STATE_COMPLETED: &str = "Completed";
pub const FLOW_RUN_STATE_REJECTED: &str = "Rejected";
pub const FLOW_RUN_STATE_STOPPED: &str = "Stopped";
pub const FLOW_RUN_STATE_NEEDS_ATTENTION: &str = "Needs attention";
pub const FLOW_RUN_STATE_UNAVAILABLE: &str = "Failed";
pub const FLOW_NODE_STATE_QUEUED: &str = "Queued";
pub const FLOW_NODE_STATE_RUNNING: &str = "Running";
pub const FLOW_NODE_STATE_WAITING: &str = "Waiting for you";
pub const FLOW_NODE_STATE_COMPLETED: &str = "Completed";
pub const FLOW_NODE_STATE_FAILED: &str = "Failed";
pub const FLOW_NODE_STATE_NEEDS_ATTENTION: &str = "Needs attention";
pub const FLOW_RUN_TIME_JUST_NOW: &str = "Just now";
pub const FLOW_RUN_DURATION_SECONDS: &str = "s";
pub const FLOW_RUN_DURATION_MINUTES: &str = "m";
pub const FLOW_RUN_HOURS_SUFFIX: &str = "h";
pub const FLOW_RUN_DAYS_SUFFIX: &str = "d";

pub fn flow_version_summary(version: u32, steps: usize) -> String {
    format!("Version {version}{DOT_SEPARATOR}{steps} steps")
}

pub fn flow_started_from(phone: &str) -> String {
    format!("Started from {phone}")
}

pub fn flow_outcome_text(outcome: &str) -> Option<&'static str> {
    match outcome {
        "received" => Some("received"),
        "completed" => Some("succeeds"),
        "failed" => Some("fails"),
        "accepted" => Some("accepted"),
        "changes_needed" => Some("changes needed"),
        "retry" => Some("try again"),
        "exhausted" => Some("no tries left"),
        "passed" => Some("tests pass"),
        "resumed" => Some("Resumed"),
        "interrupted" => Some("Interrupted"),
        "interrupted_before_start" => Some("Interrupted before start"),
        "task_completed" => Some("Task completed"),
        "approved" => Some("Approved"),
        _ => None,
    }
}

pub fn flow_outcome_label(outcome: &str) -> String {
    match flow_outcome_text(outcome) {
        Some(text) => text.to_owned(),
        None => outcome.to_owned(),
    }
}

pub fn flow_unsaved_blocks(name: &str) -> String {
    format!("Save or discard the changes to {name} before switching flows")
}

pub fn flow_edge(outcome: &str, target: &str) -> String {
    format!("{} \u{2192} {target}", flow_outcome_label(outcome))
}

pub const FLOW_RUN_NOT_SAVED: &str = "the agent run could not be saved";
pub const FLOW_PALETTE_TITLE: &str = "Add step";
pub const FLOW_SAVE_DRAFT: &str = "Save draft";
pub const FLOW_SAVE_VERSION: &str = "Save as new version";
pub const FLOW_VALIDATE: &str = "Check";
pub const FLOW_DISCARD: &str = "Discard";
pub const FLOW_NEEDS_SAVED_DRAFT: &str = "Save the draft first.";
pub const FLOW_DISCARD_TITLE: &str = "Discard the changes?";
pub const FLOW_DISCARD_EDITS_WARNING: &str = "Unsaved changes are lost.";
pub const FLOW_DISCARD_STORED_WARNING: &str =
    "The draft goes back to the last saved version. This cannot be undone.";
pub const FLOW_UNSAVED: &str = "Unsaved changes";
pub const FLOW_DELETE_STEP: &str = "Delete step";
pub const FLOW_UNDO: &str = "Undo";
pub const FLOW_REDO: &str = "Redo";
pub const FLOW_AUTO_LAYOUT: &str = "Arrange steps";
pub const FLOW_PROBLEM_SETTINGS: &str = "Settings invalid";
pub const FLOW_PROBLEM_UNWIRED: &str = "Not connected";
pub const FLOW_PROBLEM_UNREACHABLE: &str = "Not reachable";
pub const FLOW_YAML_SHOW: &str = "Edit as text";
pub const FLOW_YAML_UNAPPLIED: &str = "Apply the text or press Discard first";
pub const FLOW_TAB_SIMULATE: &str = "Try it out";
pub const FLOW_SIMULATE_RUN: &str = "Show the path";
pub const FLOW_SIMULATE_PREVIOUS: &str = "Previous step";
pub const FLOW_SIMULATE_NEXT: &str = "Next step";
pub const FLOW_SIMULATE_ON_PATH: &str = "On path";
pub const FLOW_NO_CHECKS_SET_UP: &str =
    "No checks are set up for this repository, and the app cannot add one yet.";
pub const FLOW_DECISION_STALE: &str =
    "The run changed since it was shown, so the decision was not sent";
pub const FLOW_CREATED_NOT_OPENED: &str =
    "The new flow is in the list; it was not opened over your unsaved edits";
pub const FLOW_SPENDING_LIMIT: &str = "Spending limit of this flow";
pub const FLOW_ISOLATION_CHECKING: &str = "Checking agent isolation";
pub const FLOW_ISOLATION_FAILED: &str = "Agent isolation could not be checked";
pub const FLOW_ISOLATION_UNAVAILABLE: &str = "Agent isolation is unavailable";
pub const FLOW_ISOLATION_PREPARE_GUEST: &str = "Prepare microVM";
pub const JOB_CHECKING_ISOLATION: &str = "Checking agent isolation";
pub const FLOW_VERSIONS_EMPTY: &str = "No saved versions yet.";
pub const FLOW_VERSION_YAML: &str = "View as text";
pub const FLOW_VERSION_COPY: &str = "Use as draft";
pub const FLOW_RUN_OPEN_AGENT: &str = "Open run";
pub const FLOW_RUN_OPEN_FAILED: &str = "Agent run could not be opened";
pub const FLOW_ROLE_PLANNER: &str = "Planner";
pub const FLOW_ROLE_AUTHOR: &str = "Author";
pub const FLOW_ROLE_REVIEWER: &str = "Reviewer";
pub const FLOW_INSPECTOR_LABEL: &str = "Name";
pub const FLOW_INSPECTOR_LABEL_PLACEHOLDER: &str = "Name this step";
pub const FLOW_INSPECTOR_ROLE: &str = "Role";
pub const FLOW_INSPECTOR_ROLE_PLACEHOLDER: &str = "Describe the agent role";
pub const FLOW_INSPECTOR_PROVIDER: &str = "Agent";
pub const FLOW_INSPECTOR_PROVIDER_NONE: &str = "Not set";
pub fn flow_agent_label(value: &str) -> &str {
    match value {
        FLOW_AGENT_AUTOMATIC => "Automatic",
        FLOW_AGENT_CODEX => "Codex",
        FLOW_AGENT_CLAUDE => "Claude Code",
        FLOW_AGENT_ANTIGRAVITY => "Antigravity",
        model => model,
    }
}
pub const FLOW_INSPECTOR_DISCONNECT: &str = "Disconnect";
pub const FLOW_INSPECTOR_LIMITS_TITLE: &str = "Limits";
pub const FLOW_EDIT_GROUP: &str = "flows-edit";
pub const FLOW_EDIT_REJECTED: &str = "Flow edit rejected";
pub const FLOW_VALIDATE_REJECTED: &str = "Flow is not valid";
pub const FLOW_VALIDATE_PASSED: &str = "No problems found";
pub const FLOW_SAVE_DRAFT_FAILED: &str = "Draft could not be saved";
pub const FLOW_SAVE_VERSION_FAILED: &str = "Version could not be saved";
pub const FLOW_SAVE_GROUP: &str = "flows-save";
pub const JOB_SAVING_DRAFT: &str = "Saving flow draft";
pub const JOB_SAVING_VERSION: &str = "Saving flow version";

pub const FLOW_RELEASE_REMOTE: &str = "Remote";
pub const FLOW_RELEASE_FROM: &str = "From branch";
pub const FLOW_RELEASE_TO: &str = "To branch";
pub const FLOW_RELEASE_BRANCH: &str = "Branch";
pub const FLOW_RELEASE_COMMAND: &str = "Command";
pub const FLOW_RELEASE_FAST_FORWARD_ONLY: &str = "Fast-forward only";
pub const FLOW_RELEASE_MERGE_COMMIT: &str = "Merge commit";
pub const FLOW_RELEASE_MESSAGE: &str = "Tag message";
pub const FLOW_RELEASE_TIMEOUT: &str = "Timeout in seconds";
pub const FLOW_EDIT_STEP: &str = "Change settings";
pub const FLOW_STEP_SETTINGS: &str = "Step settings";
pub const FLOW_STEP_CLOSE: &str = "Close";
pub const RELEASE_FLOW_TITLE: &str = "Release";
pub const RELEASE_TAG_LABEL: &str = "Tag name";
pub const RELEASE_PREVIEW: &str = "Preview again";
pub const RELEASE_APPROVE: &str = "Approve and run";
pub const RELEASE_CONTINUE: &str = "Continue release";
pub const RELEASE_STOP: &str = "Stop release";
pub const RELEASE_STOP_BACK: &str = "Back";
pub const RELEASE_STOP_PUT_BACK: &str = "Put back and stop";
pub const RELEASE_STOP_QUESTION: &str = "Stop this release?";
pub const RELEASE_STOP_DONE: &str = "Done so far";
pub const RELEASE_STOP_NOTHING_DONE: &str = "Nothing was promoted, tagged or pushed.";
pub const RELEASE_STOP_LOCAL: &str = "Only on this computer, can be put back";
pub const RELEASE_STOP_PUSHED_STAYS: &str = "What was pushed stays on the server.";
pub const RELEASE_STOP_FAILED: &str = "The release was not stopped";
pub const JOB_RELEASE_STOP: &str = "Stopping the release";
pub const RELEASE_RESOLVE: &str = "Resolve conflicts";
pub const RELEASE_OPEN_PULL_REQUEST: &str = "Open pull request";
pub const RELEASE_NOTHING: &str = "Nothing to promote";
pub const RELEASE_CONFLICT: &str = "Stops with conflicts in";
pub const RELEASE_MORE_PATHS: &str = "More files";
pub const RELEASE_TAG_EXISTS: &str = "Tag already exists";
pub const RELEASE_HOOK: &str = "The pre-push hook runs";
pub const RELEASE_DIGEST: &str = "Command digest";
pub const RELEASE_IN_MICRO_VM: &str = "Runs in a microVM";
pub const RELEASE_ON_THIS_COMPUTER: &str = "Runs on this computer, not in a microVM";
pub const RELEASE_UNDECIDED: &str = "Decided after the earlier steps; approved again";
pub const RELEASE_RESULT_OF: &str = "Result of";
pub const JOB_RELEASE_PREVIEW: &str = "Preparing the release preview";
pub const JOB_RELEASE_RUN: &str = "Running the release";
pub const RELEASE_PREVIEW_FAILED: &str = "The release preview failed";
pub const RELEASE_RUN_FAILED: &str = "The release did not run";

pub fn release_fetch(remote: &str, url: &str) -> String {
    format!("Fetch {remote} ({url})")
}

pub fn release_promoted(target: &str, after: &str) -> String {
    format!("Promoted {target} to {after}")
}

pub fn release_was_pushed(reference: &str, remote: &str) -> String {
    format!("Pushed {reference} to {remote}")
}

pub fn release_maybe_pushed(reference: &str, remote: &str) -> String {
    format!("{reference} may have reached {remote}")
}

pub fn release_was_there(reference: &str, remote: &str) -> String {
    format!("{reference} was already on {remote}")
}

pub fn release_merge_opened(source: &str, target: &str, base: &str) -> String {
    format!("Opened a merge of {source} into {target}, with {target} at {base}")
}

pub fn release_was_put_back(target: &str, before: Option<String>) -> String {
    match before {
        Some(before) => format!("Moved {target} back to {before}"),
        None => format!("Removed {target} again"),
    }
}

pub fn release_was_tag_removed(name: &str) -> String {
    format!("Removed the local tag {name}")
}

pub fn release_put_back(target: &str, before: Option<String>) -> String {
    match before {
        Some(before) => format!("Put {target} back to {before}"),
        None => format!("Remove {target} again"),
    }
}

pub fn release_tag_removed(name: &str) -> String {
    format!("Remove the local tag {name}")
}

pub fn release_promote(source: &str, target: &str) -> String {
    format!("Promote {source} to {target}")
}

pub fn release_tag(name: &str, target: &str) -> String {
    format!("Tag {name} at {target}")
}

pub fn release_push(remote: &str, url: &str) -> String {
    format!("Push to {remote} ({url})")
}

pub fn release_pushed_ref(name: &str, before: Option<String>, after: &str, commits: u32) -> String {
    match before {
        Some(before) => format!("{name}: {before} to {after}, {commits} new commits"),
        None => format!("{name}: new at {after}, {commits} new commits"),
    }
}

pub const RELEASE_REPLACED_KEPT_HINT: &str = "Approving finishes without pushing that branch; a tag stays \
     on the released commit. Stop the release to end it instead.";
pub const RELEASE_REPLACED_HINT: &str = "Approving tags the new commit where the release has a tag. Stop the release to end it instead.";

pub fn release_on_server(name: &str, found: &str) -> String {
    format!("{name}: already on the server at {found}")
}

pub fn release_replaces_tag(old: &str) -> String {
    format!("Replaces the local tag {old}")
}

pub fn release_source_move(name: &str, from: Option<String>) -> String {
    match from {
        Some(from) => format!("Moves {name} here from {from}"),
        None => format!("Creates {name} here"),
    }
}

pub fn release_quoted(line: &str) -> String {
    format!("| {line}")
}

pub fn release_command(commit: &str, timeout_secs: u64) -> String {
    format!("Run at {commit}, at most {timeout_secs} seconds")
}

pub fn release_commits(ref_name: &str, total: u32) -> String {
    format!("{total} commits for {ref_name}")
}

pub const FLOWS_RAIL_RUNS_TITLE: &str = "Runs";
pub const FLOWS_TITLE: &str = "Flows";
pub const FLOWS_OWN: &str = "Your flows";
pub const FLOWS_OWN_EMPTY: &str = "No flow of your own yet.";
pub const FLOWS_INCLUDED: &str = "Included";
pub const FLOWS_BACK: &str = "\u{2039} Back to flows";
pub const FLOW_IMPORT_TITLE: &str = "Import a flow";
pub const FLOW_EDIT: &str = "Edit";
pub const FLOW_MAKE_OWN_COPY: &str = "Make my own copy";
pub const FLOW_APPLY: &str = "Apply";
pub const FLOW_NOT_VALID: &str = "Not valid";
pub const FLOW_WHY_ARCHIVED: &str = "Not offered for new runs";
pub const FLOW_WHY_INCLUDED: &str = "Included with GitVane";
pub const FLOW_WHY_SAVED: &str = "Saved";
pub const FLOW_WHY_NO_VERSION: &str = "No saved version yet";
pub const FLOW_VERSION_HINT_TITLE: &str = "Drafts and versions";
pub const FLOW_VERSION_HINT: &[&str] = &[
    "A draft is what you edit. A saved version is what runs use, and every run keeps the version \
     it started with.",
];
pub const FLOW_ADD_HINT: &[&str] = &[
    "A flow holds either agent steps or release steps, never both. It has one step where the task \
     comes in.",
];
pub const FLOW_SIMULATE_HINT: &[&str] = &[
    "Choose how each step ends and see which way the flow goes. No agent runs and nothing changes.",
];
pub const FLOW_RELEASE_PATH_HINT: &[&str] =
    &["A release has one path. The run dialog lists what it will do."];
pub const RELEASE_APPROVAL_HINT: &[&str] =
    &["Approving covers exactly the branches, tags, uploads and commands listed here."];
pub const FLOW_SIMULATE_IF: &str = "If\u{2026}";
pub const FLOW_STEP: &str = "Step";
pub const FLOW_STEP_AUTOMATIC: &str = "Automatic";
pub const FLOW_STEP_BACK: &str = "Back to the flow";
pub const FLOW_NEXT_TITLE: &str = "What happens next";
pub const FLOW_NOT_CONNECTED: &str = "not connected";
pub const FLOW_CONNECT: &str = "Connect";
pub const FLOW_RECENT_RUNS: &str = "Recent runs";
pub const FLOW_NOT_RUN: &str = "Not run yet";
pub const FLOW_SAVED_VERSIONS: &str = "Saved versions";
pub const FLOW_VERSION_VIEW: &str = "View";
pub const FLOW_TO_FIX: &str = "To fix";
pub const FLOW_CHANGE_LIMITS: &str = "Change limits";
pub const FLOW_ALL_RUNS: &str = "\u{2039} All runs";
pub const FLOW_DETAILS: &str = "Details";
pub const FLOW_DETAILS_TITLE: &str = "Run details";
pub const FLOW_YOUR_DECISION: &str = "Your decision";
pub const FLOW_RUN_FACTS: &str = "Run";
pub const FLOW_AGENT_RUNS: &str = "Agent runs";
pub const FLOW_STARTED_FROM: &str = "Started from";
pub const FLOW_THIS_COMPUTER: &str = "This computer";
pub const FLOW_PLAN_TITLE: &str = "Plan";
pub const FLOW_ALL_EVENTS: &str = "All events";
pub const FLOW_COLUMN_TASK: &str = "Task";
pub const FLOW_COLUMN_BRANCH: &str = "Into branch";
pub const FLOW_GROUP_START: &str = "Start";
pub const FLOW_GROUP_AGENTS: &str = "Agents";
pub const FLOW_GROUP_WRONG: &str = "When something goes wrong";
pub const FLOW_GROUP_FINISH: &str = "Finish";
pub const FLOW_STEP_PACKAGE_RECEIVED: &str = "Task received";
pub const FLOW_STEP_PLAN: &str = "Plan the tasks";
pub const FLOW_STEP_RUN: &str = "Do the work";
pub const FLOW_STEP_REVIEW: &str = "Review";
pub const FLOW_STEP_RETRY: &str = "Try again";
pub const FLOW_STEP_ATTENTION: &str = "Ask a person";
pub const FLOW_STEP_HARVEST: &str = "Collect the work";
pub const FLOW_STEP_INTEGRATE: &str = "Test and merge";
pub const FLOW_STEP_CLEANUP: &str = "Tidy up";
pub const FLOW_STEP_RELEASE_FETCH: &str = "Update from the server";
pub const FLOW_STEP_RELEASE_PROMOTE: &str = "Move branch forward";
pub const FLOW_STEP_RELEASE_TAG: &str = "Create tag";
pub const FLOW_STEP_RELEASE_PUSH: &str = "Upload";
pub const FLOW_STEP_RELEASE_COMMAND: &str = "Run command";

pub fn flow_archived(count: usize) -> String {
    format!("Archived ({count})")
}

pub fn flow_row_meta(steps: Option<usize>, version: u32, unsaved: bool) -> String {
    let parts = [
        steps.map(|steps| format!("{steps} steps")),
        (version > 0).then(|| format!("version {version}")),
        unsaved.then(|| "unsaved".to_owned()),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(DOT_SEPARATOR)
}

pub fn flow_version_stays(version: u32) -> String {
    format!("Version {version} stays in use until you save")
}

pub fn flow_shape(steps: usize, limits: &FlowLimits) -> String {
    [
        format!("{steps} steps"),
        format!("Up to {} agents at once", limits.max_parallel_agents),
        "Each agent works in its own copy".to_owned(),
        format!("Stops after {}", flow_steps_limit(limits.max_steps)),
    ]
    .join(DOT_SEPARATOR)
}

pub fn flow_release_shape(steps: usize) -> String {
    format!("{steps} steps{DOT_SEPARATOR}Every run is approved from a list first")
}

pub fn flow_steps_limit(steps: u32) -> String {
    format!("{steps} steps")
}

pub fn flow_up_to_at_once(agents: u32) -> String {
    format!("up to {agents} at once")
}

pub fn flow_at_most_times(tries: u32) -> String {
    format!("At most {tries} times")
}

pub fn flow_branch_to_branch(from: &str, to: &str) -> String {
    format!("{from} to {to}")
}

pub fn flow_on_branch(branch: &str) -> String {
    format!("on {branch}")
}

pub fn flow_unwired(step: &str, outcome: &str) -> String {
    format!("\u{201c}{step}\u{201d} does not say what happens when {}", flow_outcome_label(outcome))
}

pub fn flow_changed_since(version: u32) -> String {
    format!("Changed since version {version}")
}

pub fn flow_change(change: &FlowChange) -> String {
    let link = |verb: &str, from: &str, outcome: &str, to: &str| {
        format!("{verb} \u{201c}{from}\u{201d} {}", flow_edge(outcome, to))
    };
    match change {
        FlowChange::Renamed => "Renamed the flow".to_owned(),
        FlowChange::Limits => "Changed the limits".to_owned(),
        FlowChange::Moved => "Moved steps".to_owned(),
        FlowChange::Added(step) => format!("Added \u{201c}{step}\u{201d}"),
        FlowChange::Removed(step) => format!("Removed \u{201c}{step}\u{201d}"),
        FlowChange::Changed(step) => format!("Changed \u{201c}{step}\u{201d}"),
        FlowChange::Connected { from, outcome, to } => link("Connected", from, outcome, to),
        FlowChange::Disconnected { from, outcome, to } => link("Disconnected", from, outcome, to),
    }
}

pub fn flow_connect_title(outcome: &str) -> String {
    format!("When {}, continue with", flow_outcome_label(outcome))
}

pub fn flow_path_title(steps: usize) -> String {
    format!("Path{DOT_SEPARATOR}{steps} steps")
}

pub fn flow_clock(minutes: i64, seconds: i64) -> String {
    format!("{minutes}:{seconds:02}")
}

pub fn flow_at_step(step: &str) -> String {
    format!("at {step}")
}

pub fn flow_plan_line(number: usize, task: &str) -> String {
    format!("{number}. {task}")
}

pub fn flow_text_title(version: u32) -> String {
    format!("Flow as text{DOT_SEPARATOR}version {version}")
}

pub fn flow_run_title(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("Run \u{201c}{name}\u{201d}"),
        None => FLOW_RUN.to_owned(),
    }
}

pub fn flow_version_label(version: u32) -> String {
    format!("Version {version}")
}
