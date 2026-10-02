use shared_errors::{Error, Result};

use crate::transport::rate_limit::MAX_RETRY_AFTER_SECONDS;

pub const MAX_JITTER_CEILING_MILLIS: u64 = MAX_RETRY_AFTER_SECONDS * MILLIS_PER_SECOND;

const MILLIS_PER_SECOND: u64 = 1_000;
const RANDOM_ATTEMPTS: usize = 8;
const RANDOM_BYTES: usize = 8;
const UNAVAILABLE_ENTROPY: &str = "provider retry randomness is unavailable";
const UNSUPPORTED_CEILING: &str = "provider retry jitter ceiling is outside its supported bounds";

pub trait Jitter: Send + Sync {
    fn millis_upto(&self, ceiling_millis: u64) -> Result<u64>;
}

pub struct SystemJitter;

impl Jitter for SystemJitter {
    fn millis_upto(&self, ceiling_millis: u64) -> Result<u64> {
        if ceiling_millis > MAX_JITTER_CEILING_MILLIS {
            return Err(Error::Validation { reason: UNSUPPORTED_CEILING.to_owned() });
        }
        let bound = ceiling_millis
            .checked_add(1)
            .ok_or_else(|| Error::Validation { reason: UNSUPPORTED_CEILING.to_owned() })?;
        let limit = u64::MAX - u64::MAX % bound;
        for _ in 0..RANDOM_ATTEMPTS {
            let mut bytes = [0; RANDOM_BYTES];
            getrandom::fill(&mut bytes)
                .map_err(|_| Error::Ipc { detail: UNAVAILABLE_ENTROPY.to_owned() })?;
            let value = u64::from_ne_bytes(bytes);
            if value < limit {
                return Ok(value % bound);
            }
        }
        Err(Error::Ipc { detail: UNAVAILABLE_ENTROPY.to_owned() })
    }
}
