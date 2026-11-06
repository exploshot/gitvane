use std::time::Duration;

#[cfg(feature = "test-support")]
use std::sync::Mutex;

pub const READ_JOB_BUDGET: Duration = Duration::from_millis(250);
pub const WRITE_JOB_BUDGET: Duration = Duration::from_millis(500);
pub const MAINTENANCE_JOB_BUDGET: Duration = Duration::from_millis(1_000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Read,
    Write,
    Maintenance,
}

impl JobKind {
    pub const fn budget(self) -> Duration {
        match self {
            Self::Read => READ_JOB_BUDGET,
            Self::Write => WRITE_JOB_BUDGET,
            Self::Maintenance => MAINTENANCE_JOB_BUDGET,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Maintenance => "maintenance",
        }
    }
}

#[cfg(feature = "test-support")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverBudgetJob {
    pub kind: JobKind,
    pub operation: String,
}

#[derive(Default)]
pub(crate) struct JobBudgetLog {
    #[cfg(feature = "test-support")]
    records: Mutex<Vec<OverBudgetJob>>,
}

impl JobBudgetLog {
    pub(crate) fn measure<T>(
        &self,
        kind: JobKind,
        operation: &'static str,
        work: impl FnOnce() -> T,
    ) -> T {
        let started = std::time::Instant::now();
        let outcome = work();
        let elapsed = started.elapsed();
        if elapsed > kind.budget() {
            self.report(kind, operation, elapsed);
        }
        outcome
    }

    fn report(&self, kind: JobKind, operation: &'static str, elapsed: Duration) {
        eprintln!(
            "sql {} job over budget: operation={operation} elapsed={elapsed:?} budget={:?}",
            kind.label(),
            kind.budget()
        );
        #[cfg(feature = "test-support")]
        self.records_guard().push(OverBudgetJob { kind, operation: operation.to_owned() });
    }

    #[cfg(feature = "test-support")]
    fn records_guard(&self) -> std::sync::MutexGuard<'_, Vec<OverBudgetJob>> {
        match self.records.lock() {
            Ok(records) => records,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn snapshot(&self) -> Vec<OverBudgetJob> {
        self.records_guard().clone()
    }
}
