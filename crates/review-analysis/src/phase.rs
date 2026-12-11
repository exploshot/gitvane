use std::time::{Duration, Instant};

use shared_errors::{Error, Result};

const PHASE_LOG_PREFIX: &str = "ngg-review-analysis";
const PHASE_TOTAL_OVERFLOW: &str = "review analysis phase duration overflowed";

fn log_phase(phase: &str, elapsed: Duration, units: usize) -> Duration {
    eprintln!("{PHASE_LOG_PREFIX} phase={phase} elapsed_ms={} units={units}", elapsed.as_millis());
    elapsed
}

pub(crate) struct PhaseTimer {
    started: Instant,
}

impl PhaseTimer {
    pub(crate) fn start() -> Self {
        Self { started: Instant::now() }
    }

    pub(crate) fn finish(self, phase: &str, units: usize) -> Duration {
        log_phase(phase, self.started.elapsed(), units)
    }
}

pub(crate) struct PhaseTotal {
    elapsed: Duration,
}

impl PhaseTotal {
    pub(crate) fn new() -> Self {
        Self { elapsed: Duration::ZERO }
    }

    pub(crate) fn add(&mut self, started: Instant) -> Result<()> {
        self.elapsed = self
            .elapsed
            .checked_add(started.elapsed())
            .ok_or_else(|| Error::Validation { reason: PHASE_TOTAL_OVERFLOW.to_owned() })?;
        Ok(())
    }

    pub(crate) fn finish(self, phase: &str, units: usize) {
        log_phase(phase, self.elapsed, units);
    }
}
