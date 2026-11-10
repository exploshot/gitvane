pub const WORKER_HEADING: &str = "Remote worker";
pub const WORKER_PROFILE: &str = "Worker profile";
pub const WORKER_TASK: &str = "Task input";
pub const WORKER_TASK_PLACEHOLDER: &str = "Describe the task for the worker";
pub const WORKER_LAUNCH: &str = "Launch worker";
pub const WORKER_EMPTY: &str = "No approved worker profiles are configured on this host.";
pub const WORKER_LOADING: &str = "Loading worker profiles…";
pub const WORKER_WAITING: &str = "Waiting for a private output connection.";
pub const WORKER_FAILED: &str = "The worker request failed.";
pub const WORKER_INVALID: &str = "The worker response could not be validated.";
pub const WORKER_BUSY: &str = "This worktree is reserved or its lease status is not confirmed.";
pub const WORKER_LOGS: &str = "Worker output";
pub const WORKER_TRUNCATED: &str = "Earlier output was truncated.";
pub const WORKER_INTERRUPTED: &str = "The connection ended; worker status is unknown.";
pub const WORKER_CAPACITY: &str = "The worker output limit was reached.";
pub const WORKER_INPUT_INVALID: &str = "Enter a task within the permitted size.";
pub const WORKER_AWAITING_RELEASE: &str =
    "Waiting for the authoritative lease state before restoring worktree controls.";
pub const WORKER_OUTCOME_EXITED: &str = "Exited with code";
pub const WORKER_OUTCOME_SIGNALED: &str = "Stopped by signal";
pub const WORKER_OUTCOME_FENCED: &str = "Stopped by the lease authority";
pub const WORKER_OUTCOME_LAUNCH_FAILED: &str = "Worker launch failed";
pub const WORKER_BUNDLE_MISSING: &str = "Contained tasks are unavailable while the guest resource bundle is missing. A task request checks again before launch.";
pub const WORKER_BUNDLE_FAILED_VERIFICATION: &str =
    "Contained tasks are unavailable on this host: the guest resource bundle failed verification.";
pub const WORKER_BUNDLE_AVAILABLE: &str =
    "Verified guest resources are ready to stage when a contained task is requested.";
pub const WORKER_BUNDLE_UNKNOWN: &str = "Contained task availability has not been checked.";
