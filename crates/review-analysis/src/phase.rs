use std::time::{Duration, Instant};

const PHASE_LOG_PREFIX: &str = "ngg-review-analysis";

pub(crate) struct PhaseTimer {
    started: Instant,
}

impl PhaseTimer {
    pub(crate) fn start() -> Self {
        Self { started: Instant::now() }
    }

    pub(crate) fn finish(self, phase: &str, units: usize) -> Duration {
        let elapsed = self.started.elapsed();
        eprintln!(
            "{PHASE_LOG_PREFIX} phase={phase} elapsed_ms={} units={units}",
            elapsed.as_millis()
        );
        elapsed
    }
}
