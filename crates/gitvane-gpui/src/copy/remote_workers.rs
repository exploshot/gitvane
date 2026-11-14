pub const WORKER_HEADING: &str = "Remote worker";
pub const WORKER_PROFILE: &str = "Worker profile";
pub const WORKER_TASK: &str = "Task input";
pub const WORKER_TASK_PLACEHOLDER: &str = "Describe the task for the worker";
pub const WORKER_LAUNCH: &str = "Launch worker";
pub const WORKER_EMPTY: &str = "No approved worker profiles are configured on this host.";
pub const WORKER_LOADING: &str = "Loading worker profiles…";
pub const WORKER_INVALID: &str = "The worker response could not be validated.";
pub const WORKER_PROFILES_FAILED: &str = "Worker profiles could not be loaded.";
pub const WORKER_BUSY: &str = "This worktree is reserved or its lease status is not confirmed.";
pub const WORKER_INTERRUPTED: &str = "The connection ended; worker status is unknown.";
pub const WORKER_CAPACITY: &str = "The worker output limit was reached.";
pub const WORKER_INPUT_INVALID: &str = "Enter a task within the permitted size.";
pub const WORKER_AWAITING_RELEASE: &str =
    "Waiting for the authoritative lease state before restoring worktree controls.";
pub const WORKER_TRUNCATED: &str = "Earlier output was truncated.";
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
pub const WORKER_CONNECT_FAILED: &str = "The remote worker connection could not be started.";
pub const WORKER_LAUNCH_FAILED: &str = "The worker could not be launched.";
pub const WORKER_LEASES_FAILED: &str = "The worktree lease state could not be confirmed.";
pub const WORKER_RELEASE_FAILED: &str = "Worker output could not be released.";
pub const WORKER_ACKNOWLEDGE_FAILED: &str = "Worker output could not be acknowledged.";
pub const JOB_LOADING_WORKER_PROFILES: &str = "Loading worker profiles";
pub const JOB_LAUNCHING_WORKER: &str = "Launching worker";
pub const JOB_CHECKING_WORKER_LEASES: &str = "Checking worktree leases";
