use std::time::Duration;

use crate::model::times::SECONDS_PER_MINUTE;

pub fn more_jobs(others: usize) -> String {
    format!("+{others}")
}

pub fn job_on_subject(label: &str, subject: &str) -> String {
    format!("{label}: {subject}")
}

pub fn percent_label(percent: u8) -> String {
    format!("{percent}%")
}

pub fn count_label(completed: u32) -> String {
    format!("{completed}")
}

pub fn elapsed_label(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let seconds_per_minute = SECONDS_PER_MINUTE.cast_unsigned();
    match seconds / seconds_per_minute {
        0 => format!("{seconds}s"),
        minutes if minutes < seconds_per_minute => {
            format!("{minutes}m {:02}s", seconds % seconds_per_minute)
        }
        minutes => super::elapsed_hours(minutes / seconds_per_minute, minutes % seconds_per_minute),
    }
}

pub fn job_bytes_label(completed: u64, total: u64) -> String {
    super::job_bytes(super::diff::image_bytes(completed), super::diff::image_bytes(total))
}
