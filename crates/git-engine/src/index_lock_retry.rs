use shared_errors::Error;
use std::time::Duration;

const TOTAL_ATTEMPTS: usize = 4;
const RANDOM_ATTEMPTS: usize = 8;
const BASE_MILLIS: u64 = 25;
const MAX_MILLIS: u64 = 300;
const CHECKPOINT_MILLIS: u64 = 5;
const JITTER_OPERATION: &str = "index_lock_jitter";
const JITTER_UNAVAILABLE: &str = "secure lock retry randomness is unavailable";
const INVALID_JITTER: &str = "lock retry delay exceeds its full-jitter ceiling";

pub trait IndexLockWait {
    fn jitter_millis(&mut self, ceiling: u64) -> Result<u64, Error>;
    fn wait(
        &mut self,
        millis: u64,
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error>;
}
#[derive(Default)]
pub struct SystemIndexLockWait;
impl IndexLockWait for SystemIndexLockWait {
    fn jitter_millis(&mut self, ceiling: u64) -> Result<u64, Error> {
        let bound = ceiling
            .checked_add(1)
            .ok_or_else(|| Error::Validation { reason: INVALID_JITTER.to_string() })?;
        let limit = u64::MAX - u64::MAX % bound;
        for _ in 0..RANDOM_ATTEMPTS {
            let mut bytes = [0; std::mem::size_of::<u64>()];
            getrandom::fill(&mut bytes).map_err(|_| Error::Git {
                operation: JITTER_OPERATION,
                detail: JITTER_UNAVAILABLE.to_string(),
            })?;
            let value = u64::from_ne_bytes(bytes);
            if value < limit {
                return Ok(value % bound);
            }
        }
        Err(Error::Git { operation: JITTER_OPERATION, detail: JITTER_UNAVAILABLE.to_string() })
    }
    fn wait(
        &mut self,
        millis: u64,
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut remaining = millis;
        while remaining > 0 {
            checkpoint()?;
            let step = remaining.min(CHECKPOINT_MILLIS);
            std::thread::sleep(Duration::from_millis(step));
            remaining -= step;
        }
        checkpoint()
    }
}
pub(crate) enum IndexAttempt<T> {
    Complete(T),
    Locked,
}
pub(crate) fn retry_index_lock<T>(
    path: &str,
    policy: &mut impl IndexLockWait,
    checkpoint: &impl Fn() -> Result<(), Error>,
    mut attempt: impl FnMut() -> Result<IndexAttempt<T>, Error>,
) -> Result<T, Error> {
    for number in 0..TOTAL_ATTEMPTS {
        checkpoint()?;
        match attempt()? {
            IndexAttempt::Complete(value) => return Ok(value),
            IndexAttempt::Locked if number + 1 == TOTAL_ATTEMPTS => break,
            IndexAttempt::Locked => {
                let ceiling = (BASE_MILLIS << number).min(MAX_MILLIS);
                let millis = policy.jitter_millis(ceiling)?;
                if millis > ceiling {
                    return Err(Error::Validation { reason: INVALID_JITTER.to_string() });
                }
                policy.wait(millis, checkpoint)?;
            }
        }
    }
    Err(Error::WorktreeLockedByAgent { worktree_path: path.to_string() })
}
