use shared_types::ci_runs::CiRunState;

pub const VIEW_CI: &str = "CI";
pub const CI_COMMIT_MENU_ACTION: &str = "Show CI runs";
pub const CI_APPLY: &str = "Apply";
pub const CI_CLEAR: &str = "Clear";
pub const CI_START: &str = "Start run";
pub const CI_LOAD_MORE: &str = "Load more";
pub const CI_BRANCH_FILTER: &str = "Branch or tag";
pub const CI_WORKFLOW_FILTER: &str = "Workflow";
pub const CI_COMMIT_FILTER: &str = "Full commit id";
pub const CI_ANY_STATE: &str = "Any state";

pub fn ci_state_label(state: CiRunState) -> &'static str {
    match state {
        CiRunState::Queued => "Queued",
        CiRunState::Running => "Running",
        CiRunState::Success => "Success",
        CiRunState::Failure => "Failure",
        CiRunState::Cancelled => "Cancelled",
        CiRunState::Skipped => "Skipped",
        CiRunState::Waiting => "Waiting",
        CiRunState::Unknown => "Unknown",
    }
}

pub const CI_UNLINKED: &str = "No CI runs to show";
pub const CI_UNLINKED_DETAIL: &str = "Link this repository to a provider account, then refresh.";
pub const CI_LOADING: &str = "Loading CI runs";
pub const CI_RUNS_NO_MATCH: &str = "No runs match";
pub const CI_PICK_RUN: &str = "Pick a run to see its jobs";
pub const CI_RUN_GONE: &str = "This run no longer exists";
pub const CI_NO_JOBS: &str = "The provider lists no jobs for this run";
pub const CI_RERUN_ALL: &str = "Run all again";
pub const CI_RERUN_FAILED: &str = "Run failed again";
pub const CI_CANCEL_RUN: &str = "Cancel run";
pub const CI_SHOW_COMMIT: &str = "Show commit";
pub const CI_OPEN_IN_BROWSER: &str = "Open in browser";
pub const CI_CLOSE_RUN: &str = "Close";
pub const CI_OPEN_LOG: &str = "Open log";
pub const CI_REFERENCE: &str = "Branch or tag to run on";
pub const CI_LOAD_WORKFLOWS: &str = "Load workflows";
pub const CI_NO_WORKFLOWS: &str = "Nothing can be started on this branch or tag";
pub const CI_PICK_WORKFLOW: &str = "Pick a workflow";
pub const CI_DIALOG_CLOSE: &str = "Close";
pub const CI_INPUT_PLACEHOLDER: &str = "Value";
pub const CI_REQUIRED_MARK: &str = "required";
pub const CI_JOB_KIND: &str = "job";
pub const CI_CONFIRM_RERUN_ALL: &str = "Run all jobs again?";
pub const CI_CONFIRM_RERUN_FAILED: &str = "Run the failed jobs again?";
pub const CI_CONFIRM_CANCEL: &str = "Cancel this run?";
pub const CI_CONFIRM_START: &str = "Start this run?";
pub const CI_CONFIRM_WARNING: &str = "The provider runs this with the rights of your account.";
pub const CI_JOB_LOADING: &str = "Loading CI runs";
pub const CI_JOB_LOADING_RUN: &str = "Loading a CI run";
pub const CI_JOB_LOADING_WORKFLOWS: &str = "Reading CI workflows";
pub const CI_JOB_SENDING: &str = "Sending a CI request";
pub const CI_LOAD_FAILED: &str = "Could not load CI runs";
pub const CI_LOAD_FAILED_DETAIL: &str = "The reason is in Messages. Refresh to try again.";
pub const CI_RUN_FAILED: &str = "Could not load the CI run";
pub const CI_RUN_PARTIAL: &str = "Some details of the CI run could not be read";
pub const CI_STEPS_FAILED: &str = "Could not read the steps of this job";
pub const CI_GRAPH_FAILED: &str = "Could not read how the jobs depend on each other";
pub const CI_WORKFLOWS_FAILED: &str = "Could not read the CI workflows";
pub const CI_WORKFLOW_UNREADABLE: &str = "A workflow file could not be read";
pub const CI_ACTION_FAILED: &str = "The CI request failed";
pub const CI_START_FAILED: &str = "Could not start the CI run";
pub const CI_REQUESTED: &str = "CI request sent";
pub const CI_RUN_REMOVED: &str = "The CI run was removed at the provider";
pub const CI_REASON_RUNNING: &str = "The run is still going";
pub const CI_REASON_FINISHED: &str = "The run has finished";
pub const CI_REASON_NOTHING_FAILED: &str = "No job of this run failed";
pub const CI_REASON_SENDING: &str = "A request is being sent";
pub const CI_REASON_NO_LOG: &str = "A trigger job has no log";
pub const CI_JOBS: &str = "Jobs";

pub fn ci_action_blocked(action: &str, reason: &str) -> String {
    format!("{action}: {reason}")
}
