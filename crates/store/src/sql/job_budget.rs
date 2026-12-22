use std::time::Duration;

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

pub(crate) fn measure_job<T>(
    kind: JobKind,
    operation: &'static str,
    work: impl FnOnce() -> T,
) -> T {
    let started = std::time::Instant::now();
    let outcome = work();
    let elapsed = started.elapsed();
    if elapsed > kind.budget() {
        eprintln!(
            "sql {} job over budget: operation={operation} elapsed={elapsed:?} budget={:?}",
            kind.label(),
            kind.budget()
        );
    }
    outcome
}
