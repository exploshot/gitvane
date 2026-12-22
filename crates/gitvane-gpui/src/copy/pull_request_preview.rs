pub const PREVIEW_TITLE_PREFIX: &str = "Preview of pull request #";
pub const PREVIEW_OPEN: &str = "Open preview";
pub const PREVIEW_APPROVE: &str = "Approve configuration";
pub const PREVIEW_START: &str = "Start";
pub const PREVIEW_STOP: &str = "Stop";
pub const PREVIEW_REFRESH: &str = "Refresh";
pub const PREVIEW_CLOSE: &str = "Close";
pub const PREVIEW_NO_CONFIGURATION: &str = "No preview configuration was found for this revision.";
pub const PREVIEW_APPROVAL_REQUIRED: &str =
    "Approve the proposed configuration to start the preview.";
pub const PREVIEW_INSTALL_PREFIX: &str = "Install: ";
pub const PREVIEW_START_PREFIX: &str = "Start: ";
pub const PREVIEW_READY_PREFIX: &str = "Ready route: ";
pub const PREVIEW_REVISION_PREFIX: &str = "Revision: ";
pub const PREVIEW_IMAGE_PREFIX: &str = "Image: ";
pub const PREVIEW_TOOLCHAIN_PREFIX: &str = "Toolchain: ";
pub const PREVIEW_PROJECT_ROOT_PREFIX: &str = "Project root: ";
pub const PREVIEW_PORT_PREFIX: &str = "Readiness port: ";
pub const PREVIEW_REQUIREMENTS_PREFIX: &str = "Requirement (not granted): ";
pub const PREVIEW_REQUIREMENT_SEEDED: &str = " (seeds data)";
pub const PREVIEW_BROWSER_REQUIRED: &str =
    "This configuration does not allow the browser, so it cannot be started.";
pub const PREVIEW_ENDPOINT_PREFIX: &str = "Endpoint: ";
pub const PREVIEW_DROPPED_LOG_PREFIX: &str = "Dropped log bytes: ";
pub const PREVIEW_PHASE_PREPARING: &str = "Preparing";
pub const PREVIEW_PHASE_INSTALLING: &str = "Installing";
pub const PREVIEW_PHASE_STARTING: &str = "Starting";
pub const PREVIEW_PHASE_RUNNING: &str = "Running";
pub const PREVIEW_PHASE_READY: &str = "Ready";
pub const PREVIEW_PHASE_FAILED: &str = "Failed";
pub const PREVIEW_PHASE_STOPPING: &str = "Stopping";
pub const PREVIEW_PHASE_STOPPED: &str = "Stopped";
pub const PREVIEW_FAILURE_WORKSPACE: &str = "The preview workspace could not be prepared.";
pub const PREVIEW_FAILURE_INSTALL: &str = "The install command failed.";
pub const PREVIEW_FAILURE_START: &str = "The start command failed.";
pub const PREVIEW_FAILURE_READINESS: &str = "The preview never became ready.";
pub const PREVIEW_FAILURE_GUEST: &str = "The preview guest failed.";
pub const PREVIEW_FAILURE_CLEANUP: &str = "The preview could not be cleaned up.";
pub const PREVIEW_FAILURE_UNKNOWN: &str = "The preview failed for an unknown reason.";
pub const PREVIEW_UNAVAILABLE_REPOSITORY: &str = "The repository is no longer available.";
pub const PREVIEW_UNAVAILABLE_PROJECT_ROOT: &str = "The preview project root is unavailable.";
pub const PREVIEW_UNAVAILABLE_PULL_REQUEST: &str = "This pull request is not synced locally.";
pub const PREVIEW_UNAVAILABLE_REVISION: &str = "The pull request revision changed. Sync and retry.";
pub const PREVIEW_UNAVAILABLE_CONFIGURATION: &str = "The preview configuration is unavailable.";
pub const PREVIEW_UNAVAILABLE_AUTHORIZATION: &str = "The preview needs authorization first.";
pub const PREVIEW_UNAVAILABLE_CAPACITY: &str = "Too many previews are running. Stop one first.";
pub const PREVIEW_UNAVAILABLE_SESSION: &str = "The preview session is no longer available.";
pub const PREVIEW_UNAVAILABLE_WORKSPACE: &str = "The preview workspace is unavailable.";
pub const PREVIEW_UNAVAILABLE_GUEST_RUNTIME: &str =
    "The preview guest is unavailable; stop the preview and start it again.";
pub const PREVIEW_UNAVAILABLE_GUEST_COMMAND: &str =
    "The preview command is unsupported; choose a command supported by the guest.";
pub const PREVIEW_PREFLIGHT_FAILED: &str =
    "The preview check failed; close the preview and open it again.";
pub const PREVIEW_PREFLIGHT_KVM: &str =
    "KVM is inaccessible; enable virtualization and grant this user read/write access to /dev/kvm.";
pub const PREVIEW_PREFLIGHT_USERNS: &str =
    "User namespaces are blocked; allow unprivileged user namespaces for GitVane.";
pub const PREVIEW_PREFLIGHT_APPARMOR: &str = "AppArmor isolation is unavailable; load the GitVane profiles in enforce mode and launch GitVane under its profile.";
pub const PREVIEW_PREFLIGHT_ENTITLEMENT: &str = "The virtualization signature or entitlement could not be verified; use a signed GitVane build with the virtualization entitlement.";
pub const PREVIEW_PREFLIGHT_SCRATCH: &str = "The preview scratch disk is unavailable; configure its path, mount the disk, and grant this user access.";
pub const PREVIEW_PREFLIGHT_IMAGE: &str =
    "The preview guest image is not installed; install it to continue.";
pub const PREVIEW_PREFLIGHT_IMAGE_INVALID: &str =
    "The preview guest image failed verification; reinstall the guest image.";
pub const PREVIEW_PREFLIGHT_SIDECARS: &str =
    "Packaged preview resources are missing or invalid; reinstall GitVane with its sidecars.";
pub const PREVIEW_PREFLIGHT_ISOLATION: &str =
    "The kernel cannot provide preview process isolation; use a kernel with pidfd support.";
pub const PREVIEW_PREFLIGHT_HYPERVISOR: &str =
    "Hardware virtualization is unavailable; use a Mac that supports virtualization.";
pub const PREVIEW_UNAVAILABLE_STORAGE: &str = "Preview storage is unavailable.";
pub const PREVIEW_UNAVAILABLE_GROUP: &str = "pull-request-preview";
pub const PREVIEW_BUSY: &str = "A preview is already in progress";
pub const PREVIEW_OPEN_FAILED: &str = "Could not open the preview";
pub const PREVIEW_APPROVE_FAILED: &str = "Could not approve the preview configuration";
pub const PREVIEW_START_FAILED: &str = "Could not start the preview";
pub const PREVIEW_STOP_FAILED: &str = "Could not stop the preview";
pub const PREVIEW_REFRESH_FAILED: &str = "Could not refresh the preview";
pub const JOB_OPENING_PREVIEW: &str = "Preparing pull request preview";
pub const JOB_APPROVING_PREVIEW: &str = "Approving preview configuration";
pub const JOB_STARTING_PREVIEW: &str = "Starting pull request preview";
pub const JOB_STOPPING_PREVIEW: &str = "Stopping pull request preview";
pub const JOB_REFRESHING_PREVIEW: &str = "Refreshing pull request preview";
pub const PREVIEW_BASE_TITLE_PREFIX: &str = "Base preview of pull request #";
pub const PREVIEW_BASE_UNAVAILABLE_GROUP: &str = "pull-request-preview-base";
pub const PREVIEW_COMPARE_TITLE: &str = "Compare base and head";
pub const PREVIEW_COMPARE: &str = "Compare";
pub const PREVIEW_COMPARE_REFRESH: &str = "Refresh comparison";
pub const PREVIEW_COMPARE_CLOSE: &str = "Close comparison";
pub const PREVIEW_COMPARE_STALE: &str =
    "The pull request changed since this comparison was pinned. Refresh it.";
pub const PREVIEW_COMPARE_BASE_ABSENT: &str = "This pull request has no base revision to compare.";
pub const PREVIEW_COMPARE_BASE_PREFIX: &str = "Base: ";
pub const PREVIEW_COMPARE_HEAD_PREFIX: &str = "Head: ";
pub const JOB_LOADING_PREVIEW_COMPARISON: &str = "Loading preview comparison";
pub const PREVIEW_COMPARISON_FAILED: &str = "Could not load the preview comparison";

pub fn preview_comparison_hidden(count: usize) -> String {
    format!("{count} more changed paths")
}
