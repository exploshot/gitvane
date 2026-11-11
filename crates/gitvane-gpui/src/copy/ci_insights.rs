pub const CI_TITLE: &str = "CI trends";
pub const CI_OPEN: &str = "CI trends";
pub const CI_CLOSE: &str = "Close";
pub const CI_REFRESH: &str = "Refresh trends";
pub const JOB_LOADING_CI: &str = "Loading CI trends";
pub const CI_FAILED: &str = "Could not load CI trends.";
pub const CI_CHECKS: &str = "Flaky checks";
pub const CI_CHECK: &str = "Check";
pub const CI_FLAKE_RATE: &str = "Flake rate";
pub const CI_OBSERVED_HEADS: &str = "Heads observed";
pub const CI_DURATION_TREND: &str = "Duration trend";
pub const CI_SLOWEST: &str = "Slowest jobs";
pub const CI_DURATION: &str = "Duration";
pub const CI_NO_DURATIONS: &str = "No completed job durations are available.";
pub const CI_NOT_ENOUGH_DATA: &str = "No completed pass or fail heads";
pub const CI_REPOSITORY_UNAVAILABLE: &str = "CI trends are unavailable for this repository.";
pub const CI_REMOTE_SESSION: &str =
    "The remote session is unavailable. Reconnect to load CI trends.";
pub const CI_PROVIDER_UNAVAILABLE: &str =
    "The provider is unavailable. Retry when the connection returns.";
pub const CI_NO_CHECK_HISTORY: &str = "No check history is available for this branch.";
pub const CI_HISTORY_INCOMPLETE: &str = "The available check history is incomplete. Retry later.";

pub fn ci_attempts(count: u32) -> String {
    format!("{count} observed attempts")
}

pub fn ci_seconds(seconds: u64) -> String {
    format!("{seconds}s")
}

pub fn ci_percent(percent: u32) -> String {
    format!("{percent}%")
}
