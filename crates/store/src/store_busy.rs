use std::time::Duration;

pub const STORE_BUSY_RETRIES: u32 = 4;
const STORE_BUSY_INITIAL_BACKOFF: Duration = Duration::from_millis(100);
const STORE_BUSY_MAX_BACKOFF: Duration = Duration::from_secs(2);

pub fn store_busy_backoff(attempt: u32) -> Duration {
    if attempt >= STORE_BUSY_RETRIES {
        STORE_BUSY_MAX_BACKOFF
    } else {
        STORE_BUSY_INITIAL_BACKOFF.saturating_mul(1_u32 << attempt.saturating_sub(1))
    }
}
