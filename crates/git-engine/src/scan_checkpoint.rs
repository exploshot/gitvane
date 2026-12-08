use std::time::{Duration, Instant};

use shared_errors::Error;

// see NGG-193: bounds discover() to the shared scan budget.
pub(crate) const SCAN_TIME_BUDGET: Duration = Duration::from_secs(10);

struct ScanCheckpoint<'a> {
    checkpoint: Option<&'a dyn Fn() -> Result<(), Error>>,
    deadline: Instant,
    timeout_reason: &'static str,
}

impl<'a> ScanCheckpoint<'a> {
    fn new(
        checkpoint: Option<&'a dyn Fn() -> Result<(), Error>>,
        budget: Duration,
        timeout_reason: &'static str,
    ) -> Self {
        Self { checkpoint, deadline: Instant::now() + budget, timeout_reason }
    }

    fn check(&self) -> Result<(), Error> {
        if let Some(checkpoint) = self.checkpoint {
            checkpoint()?;
        }
        if Instant::now() >= self.deadline {
            return Err(Error::Validation { reason: self.timeout_reason.to_string() });
        }
        Ok(())
    }
}

pub(crate) fn with_deadline<'a>(
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
    budget: Duration,
    timeout_reason: &'static str,
) -> impl Fn() -> Result<(), Error> + 'a {
    let bounded = ScanCheckpoint::new(Some(checkpoint), budget, timeout_reason);
    move || bounded.check()
}

pub(crate) fn deadline_only(
    budget: Duration,
    timeout_reason: &'static str,
) -> impl Fn() -> Result<(), Error> {
    let bounded = ScanCheckpoint::new(None, budget, timeout_reason);
    move || bounded.check()
}

pub(crate) fn is_budget_exhausted(error: &Error, timeout_reason: &str) -> bool {
    matches!(error, Error::Validation { reason } if reason == timeout_reason)
}
