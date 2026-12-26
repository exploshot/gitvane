use workspace_runtime::flows::{
    FLOW_AGENT_ANTIGRAVITY, FLOW_AGENT_AUTOMATIC, FLOW_AGENT_CLAUDE, FLOW_AGENT_CODEX,
};

use super::SPACED_ARROW;

pub const FLOWS_RAIL_TITLE: &str = "Flows";
pub const FLOWS_RAIL_RUNS_TITLE: &str = "Runs";
pub const FLOWS_SELECT_PROMPT: &str = "Select a flow to see its steps and runs.";
pub const FLOWS_RAIL_RUNS_EMPTY: &str = "No runs yet.";
pub const FLOWS_MORE: &str = "More flow actions";
pub const FLOW_PANEL_RUN_TITLE: &str = "Run details";
pub const FLOW_PANEL_STEP_TITLE: &str = "Step details";
pub const FLOW_PANEL_FLOW_TITLE: &str = "Flow details";
pub const FLOW_PANEL_COLLAPSE: &str = "»";
pub const FLOW_PANEL_EXPAND: &str = "«";
pub const FLOWS_SEARCH_PLACEHOLDER: &str = "Search flows";
pub const FLOWS_NEW: &str = "New flow";
pub const FLOWS_IMPORT: &str = "Import YAML";
pub const FLOWS_EMPTY_LIBRARY: &str = "No flows match this search.";
pub const FLOW_NAME_PLACEHOLDER: &str = "Flow name";
pub const FLOWS_IMPORT_TEXT_LABEL: &str = "Flow YAML";
pub const FLOWS_IMPORT_TEXT_PLACEHOLDER: &str = "Paste flow YAML";
pub const FLOWS_IMPORT_FILE: &str = "Choose file";
pub const FLOW_CREATE: &str = "Create";
pub const FLOWS_IMPORT_PROMPT: &str = "Import flow";
pub const FLOW_DUPLICATE: &str = "Duplicate";
pub const FLOW_ARCHIVE: &str = "Archive";
pub const FLOW_RESTORE: &str = "Restore";
pub const FLOW_STATE_ACTIVE: &str = "Active";
pub const FLOW_STATE_ARCHIVED: &str = "Archived";
pub const FLOW_VERSION_PREFIX: &str = "v";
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
pub const FLOW_TAB_DESIGNER: &str = "Designer";
pub const FLOW_STEPS_TITLE: &str = "Steps";
pub const FLOW_DETAIL_VERSION: &str = "Current version";
pub const FLOW_DETAIL_NODE_COUNT: &str = "Node count";
pub const FLOW_DETAIL_ENTRY_NODE: &str = "Entry node";
pub const FLOW_DETAIL_MAX_PARALLEL: &str = "Max parallel agents";
pub const FLOW_DETAIL_MAX_STEPS: &str = "Max steps";
pub const FLOW_DETAIL_ISOLATION: &str = "Isolation";
pub const FLOW_DETAIL_CONCURRENCY: &str = "Concurrency";
pub const FLOW_DETAIL_ATTEMPTS: &str = "Max attempts";
pub const FLOW_COLUMN_STATUS: &str = "Status";
pub const FLOW_COLUMN_RUN: &str = "Run";
pub const FLOW_COLUMN_STARTED: &str = "Started";
pub const FLOW_COLUMN_DURATION: &str = "Duration";
pub const FLOW_COLUMN_STEP: &str = "Current step";
pub const FLOW_COLUMN_PACKAGE: &str = "Package";
pub const FLOW_KIND_PACKAGE_RECEIVED: &str = "Package";
pub const FLOW_KIND_PLAN: &str = "Plan";
pub const FLOW_KIND_RUN: &str = "Agents";
pub const FLOW_KIND_REVIEW: &str = "Review";
pub const FLOW_KIND_RETRY: &str = "Retry";
pub const FLOW_KIND_ATTENTION: &str = "Attention";
pub const FLOW_KIND_HARVEST: &str = "Harvest";
pub const FLOW_KIND_INTEGRATE: &str = "Gate";
pub const FLOW_KIND_CLEANUP: &str = "Cleanup";
pub const FLOW_RUN_TITLE_LABEL: &str = "Package title";
pub const FLOW_RUN_TITLE_PLACEHOLDER: &str = "Name this package";
pub const FLOW_RUN_BRIEF_LABEL: &str = "Package brief";
pub const FLOW_RUN_BRIEF_PLACEHOLDER: &str = "Describe what the agents should deliver";
pub const FLOW_RUN_BRANCH_LABEL: &str = "Target branch";
pub const FLOW_RUN_ADD_PLAN: &str = "Add a plan (optional)";
pub const FLOW_RUN_PLAN_LABEL: &str = "Supplied plan, one task per line";
pub const FLOW_RUN_PLAN_PLACEHOLDER: &str = "One task per line";
pub const FLOW_RUN_START: &str = "Start execution";
pub const FLOW_RUN_NEEDS_VERSION: &str = "Save a version in Designer to enable Run flow.";
pub const FLOW_RUN_NEEDS_SAVED_DRAFT: &str = "Save or discard the draft changes to run this flow.";
pub const FLOW_STEPPER_UNSET: &str = "unset";
pub const FLOW_RUN_NEEDS_TITLE: &str = "Enter a package title.";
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
pub const FLOW_RUNS_EMPTY: &str = "No execution has been recorded for this flow.";
pub const FLOW_RUNS_EMPTY_FILTERED: &str = "No executions match this filter.";
pub const FLOW_RUNS_EMPTY_HINT: &str = "Use Run flow to start one.";
pub const FLOW_RUNS_EMPTY_NEEDS_VERSION: &str = "Save a version in Designer to enable Run flow.";
pub const FLOW_RUNS_GROUP: &str = "flows-runs";
pub const FLOW_RUNS_FAILED: &str = "Flow executions unavailable";
pub const JOB_LOADING_RUNS: &str = "Loading flow executions";
pub const FLOW_RUN_DETAIL_PACKAGE: &str = "Package title";
pub const FLOW_RUN_DETAIL_VERSION: &str = "Version details";
pub const FLOW_RUN_DETAIL_BRANCH: &str = "Target branch";
pub const FLOW_RUN_DETAIL_STARTED: &str = "Started";
pub const FLOW_RUN_DETAIL_DURATION: &str = "Duration";
pub const FLOW_RUN_EVENTS_TITLE: &str = "Event timeline";
pub const FLOW_RUN_STATE_RUNNING: &str = "Running";
pub const FLOW_RUN_STATE_INTERRUPTED: &str = "Interrupted";
pub const FLOW_RUN_STATE_WAITING_REVIEW: &str = "Waiting for review";
pub const FLOW_RUN_STATE_WAITING_DELIVERY: &str = "Waiting for delivery";
pub const FLOW_RUN_STATE_WAITING_GATE_RETRY: &str = "Waiting for gate retry";
pub const FLOW_RUN_STATE_COMPLETED: &str = "Completed";
pub const FLOW_RUN_STATE_REJECTED: &str = "Rejected";
pub const FLOW_RUN_STATE_STOPPED: &str = "Stopped";
pub const FLOW_RUN_STATE_NEEDS_ATTENTION: &str = "Needs attention";
pub const FLOW_RUN_STATE_UNAVAILABLE: &str = "Unavailable";
pub const FLOW_NODE_STATE_QUEUED: &str = "Queued";
pub const FLOW_NODE_STATE_RUNNING: &str = "Running";
pub const FLOW_NODE_STATE_WAITING: &str = "Waiting for checkpoint";
pub const FLOW_NODE_STATE_COMPLETED: &str = "Completed";
pub const FLOW_NODE_STATE_FAILED: &str = "Failed";
pub const FLOW_NODE_STATE_NEEDS_ATTENTION: &str = "Needs attention";
pub const FLOW_RUN_TIME_JUST_NOW: &str = "Just now";
pub const FLOW_RUN_DURATION_SECONDS: &str = "s";
pub const FLOW_RUN_DURATION_MINUTES: &str = "m";
pub const FLOW_RUN_HOURS_SUFFIX: &str = "h";
pub const FLOW_RUN_DAYS_SUFFIX: &str = "d";

pub fn flow_versions_title(count: usize) -> String {
    format!("Versions ({count})")
}

pub fn flow_version_summary(version: u32, nodes: usize, connections: usize) -> String {
    format!(
        "v{version} · {} · {}",
        super::plural(nodes, "step", "steps"),
        super::plural(connections, "connection", "connections")
    )
}

pub fn flow_started_from(phone: &str) -> String {
    format!("Started from {phone}")
}

pub fn flow_version_saved(version: u32) -> String {
    format!("Saved version {version}")
}

pub fn flow_event_attempt(attempt: u32) -> String {
    format!("Attempt {attempt}")
}

pub fn flow_event_outcome(outcome: &str) -> String {
    format!("Outcome {}", flow_outcome_label(outcome))
}

pub fn flow_outcome_text(outcome: &str) -> Option<&'static str> {
    match outcome {
        "received" => Some("Received"),
        "completed" => Some("Completed"),
        "failed" => Some("Failed"),
        "accepted" => Some("Accepted"),
        "changes_needed" => Some("Changes needed"),
        "retry" => Some("Retry"),
        "exhausted" => Some("Attempts exhausted"),
        "passed" => Some("Passed"),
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

pub fn flow_headline(steps: usize, max_parallel: u32) -> String {
    format!(
        "{} · up to {}",
        super::plural(steps, "step", "steps"),
        super::plural(max_parallel, "parallel agent", "parallel agents")
    )
}

pub fn flow_unsaved_blocks(name: &str) -> String {
    format!("Save or discard the changes to {name} before switching flows")
}

pub fn flow_edge(outcome: &str, target: &str) -> String {
    format!("{}{SPACED_ARROW}{target}", flow_outcome_label(outcome))
}
pub const FLOW_PALETTE_TITLE: &str = "Add step";
pub const FLOW_SAVE_DRAFT: &str = "Save draft";
pub const FLOW_SAVE_VERSION: &str = "Save version";
pub const FLOW_VALIDATE: &str = "Validate";
pub const FLOW_DISCARD: &str = "Discard";
pub const FLOW_UNSAVED: &str = "Unsaved changes";
pub const FLOW_VALID: &str = "Valid";
pub const FLOW_DELETE_STEP: &str = "Delete step";
pub const FLOW_UNDO: &str = "Undo";
pub const FLOW_REDO: &str = "Redo";
pub const FLOW_AUTO_LAYOUT: &str = "Arrange steps";
pub const FLOW_PROBLEM_SETTINGS: &str = "Settings invalid";
pub const FLOW_PROBLEM_UNWIRED: &str = "Not connected";
pub const FLOW_PROBLEM_UNREACHABLE: &str = "Not reachable";
pub const FLOW_YAML_SHOW: &str = "Edit YAML";
pub const FLOW_YAML_HIDE: &str = "Show canvas";
pub const FLOW_YAML_APPLY: &str = "Apply YAML";
pub const FLOW_YAML_UNAPPLIED: &str = "Apply the YAML or press Discard first";
pub const FLOW_TAB_SIMULATE: &str = "Simulate";
pub const FLOW_PANEL_TRACE_TITLE: &str = "Step trace";
pub const FLOW_SIMULATE_RUN: &str = "Run simulation";
pub const FLOW_SIMULATE_EMPTY: &str = "Choose outcomes and run a simulation to trace the path.";
pub const FLOW_SIMULATE_PREVIOUS: &str = "Previous step";
pub const FLOW_SIMULATE_NEXT: &str = "Next step";
pub const FLOW_SIMULATE_ON_PATH: &str = "On path";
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
pub const FLOW_VERSION_YAML: &str = "View YAML";
pub const FLOW_VERSION_COPY: &str = "Copy to draft";
pub const FLOW_RUN_OPEN_AGENT: &str = "Open run";
pub const FLOW_RUN_OPEN_FAILED: &str = "Agent run could not be opened";
pub const FLOW_ROLE_PLANNER: &str = "Planner";
pub const FLOW_ROLE_AUTHOR: &str = "Author";
pub const FLOW_ROLE_REVIEWER: &str = "Reviewer";
pub const FLOW_INSPECTOR_LABEL: &str = "Step label";
pub const FLOW_INSPECTOR_LABEL_PLACEHOLDER: &str = "Name this step";
pub const FLOW_INSPECTOR_ROLE: &str = "Agent role";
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
pub const FLOW_INSPECTOR_EDGES_TITLE: &str = "Connections";
pub const FLOW_EDGE_MISSING_TARGET: &str = "missing step";
pub const FLOW_INSPECTOR_EDGES_EMPTY: &str = "Drag from an outcome port to connect a step.";
pub const FLOW_INSPECTOR_DISCONNECT: &str = "Disconnect";
pub const FLOW_INSPECTOR_LIMITS_TITLE: &str = "Limits";
pub const FLOW_EDIT_GROUP: &str = "flows-edit";
pub const FLOW_EDIT_REJECTED: &str = "Flow edit rejected";
pub const FLOW_VALIDATE_REJECTED: &str = "Flow is not valid";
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
pub const FLOW_KIND_RELEASE_FETCH: &str = "Fetch";
pub const FLOW_KIND_RELEASE_PROMOTE: &str = "Promote branch";
pub const FLOW_KIND_RELEASE_TAG: &str = "Create tag";
pub const FLOW_KIND_RELEASE_PUSH: &str = "Push";
pub const FLOW_KIND_RELEASE_COMMAND: &str = "Run command";
pub const FLOW_RELEASE_MESSAGE: &str = "Tag message";
pub const FLOW_RELEASE_TIMEOUT: &str = "Timeout in seconds";
pub const FLOW_EDIT_STEP: &str = "Edit step settings";
pub const FLOW_STEP_SETTINGS: &str = "Step settings";
pub const FLOW_STEP_CLOSE: &str = "Close";
pub const RELEASE_FLOW_TITLE: &str = "Release";
pub const RELEASE_TAG_LABEL: &str = "Tag name";
pub const RELEASE_PREVIEW: &str = "Preview";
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
pub const RELEASE_APPROVAL_NOTE: &str =
    "Approving covers exactly the branches, tags, pushes and commands listed here";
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
