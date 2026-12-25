use std::time::Duration;

use crate::model::times::SECONDS_PER_MINUTE;

pub const JOB_RELOCATING_REPOSITORY: &str = "Relocating repository";
pub const JOB_OPENING_REPOSITORY: &str = "Opening repository";
pub const JOB_UNTRACKED: &str = "A background job finished without being tracked";
pub const JOBS_HEADING: &str = "Background jobs";
pub const JOBS_IDLE: &str = "No background jobs.";
pub const JOBS_DONE_MARK: &str = "Jobs done";
pub const JOBS_RUNNING: &str = "Running";
pub const JOBS_QUEUED: &str = "Queued";
pub const JOBS_WAITING: &str = "Waiting for you";
pub const JOBS_RECENT: &str = "Recent";
pub const JOB_FINISHED: &str = "Finished";
pub const JOB_FAILED: &str = "Failed";
pub const JOB_CANCELLED: &str = "Cancelled";
pub const JOB_OPEN: &str = "Open";

pub fn more_jobs(others: usize) -> String {
    format!("+{others}")
}

pub fn job_on_subject(label: &str, subject: &str) -> String {
    format!("{label}: {subject}")
}

pub fn percent_label(percent: u8) -> String {
    format!("{percent}%")
}
pub const RUN_HOST_FAILED: &str = "GitVane cannot answer the gv command line";
pub const JOB_QUIT_DRAIN: &str = "Closing GitVane";
pub const JOB_COMPACTING_CACHE: &str = "Compacting the cache";
pub const CACHE_COMPACTION_FAILED: &str = "Could not compact the cache";
pub const QUIT_DRAIN_FAILED: &str = "GitVane could not finish closing its work";
pub const QUIT_DEACTIVATE_FAILED: &str = "dashboard deactivation did not complete";
pub const FORCE_QUIT: &str = "Force quit";

pub fn count_label(completed: u32) -> String {
    format!("{completed}")
}

pub fn elapsed_label(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let seconds_per_minute = SECONDS_PER_MINUTE.cast_unsigned();
    match seconds / seconds_per_minute {
        0 => format!("{seconds}s"),
        minutes => format!("{minutes}m {:02}s", seconds % seconds_per_minute),
    }
}

pub fn job_bytes_label(completed: u64, total: u64) -> String {
    format!("{} of {}", super::diff::image_bytes(completed), super::diff::image_bytes(total))
}
