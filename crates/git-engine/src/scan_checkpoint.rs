use std::time::{Duration, Instant};

use shared_errors::Error;

// Bounds discover() to the shared scan budget.
pub(crate) const SCAN_TIME_BUDGET: Duration = Duration::from_secs(10);

struct ScanCheckpoint<'a> {
    checkpoint: Option<&'a dyn Fn() -> Result<(), Error>>,
    deadline: Instant,
    budget: Duration,
    operation: &'static str,
}

impl<'a> ScanCheckpoint<'a> {
    fn new(
        checkpoint: Option<&'a dyn Fn() -> Result<(), Error>>,
        budget: Duration,
        operation: &'static str,
    ) -> Self {
        Self { checkpoint, deadline: Instant::now() + budget, budget, operation }
    }

    fn check(&self) -> Result<(), Error> {
        if let Some(checkpoint) = self.checkpoint {
            checkpoint()?;
        }
        if Instant::now() >= self.deadline {
            return Err(Error::OperationTimedOut {
                operation: self.operation,
                budget: self.budget,
                detail: String::new(),
            });
        }
        Ok(())
    }
}

pub(crate) fn with_deadline<'a>(
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
    budget: Duration,
    operation: &'static str,
) -> impl Fn() -> Result<(), Error> + 'a {
    let bounded = ScanCheckpoint::new(Some(checkpoint), budget, operation);
    move || bounded.check()
}

pub(crate) fn deadline_only(
    budget: Duration,
    operation: &'static str,
) -> impl Fn() -> Result<(), Error> {
    let bounded = ScanCheckpoint::new(None, budget, operation);
    move || bounded.check()
}

pub(crate) fn is_budget_exhausted(error: &Error, operation: &str) -> bool {
    matches!(error, Error::OperationTimedOut { operation: timed_out, .. } if *timed_out == operation)
}
