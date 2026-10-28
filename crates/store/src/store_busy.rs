use std::time::Duration;

use shared_errors::{Error, Result};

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

pub fn retry_store_busy<T>(mut operation: impl FnMut() -> Result<T>) -> Result<T> {
    let mut attempt = 0_u32;
    loop {
        match operation() {
            Err(Error::StoreBusy { .. }) if attempt < STORE_BUSY_RETRIES => {
                attempt = attempt.saturating_add(1);
                std::thread::sleep(store_busy_backoff(attempt));
            }
            outcome => return outcome,
        }
    }
}
