use std::{
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
    time::Duration,
};

use serde::{Deserialize, Serialize};

pub const METRIC_SAMPLE_WINDOW: usize = 1024;
pub const METRICS_PUBLISH_INTERVAL_BATCHES: u64 = 8;
const MICROS_PER_SECOND: u64 = 1_000_000;
const PERCENT_SCALE: usize = 100;
const MEDIAN_PERCENT: usize = 50;
const TAIL_PERCENT: usize = 99;
const BASIS_POINTS_SCALE: u64 = 10_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencyPercentiles {
    pub p50_micros: u64,
    pub p99_micros: u64,
    pub samples: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsSnapshot {
    pub queue_depth: u64,
    pub writes_committed: u64,
    pub write_conflicts: u64,
    pub lock_wait: LatencyPercentiles,
    pub enqueue_to_durable: LatencyPercentiles,
}

impl MetricsSnapshot {
    pub fn conflict_rate_basis_points(&self) -> u64 {
        let attempts = self.writes_committed.saturating_add(self.write_conflicts);
        if attempts == 0 {
            return 0;
        }
        self.write_conflicts.saturating_mul(BASIS_POINTS_SCALE) / attempts
    }

    pub fn aggregate(peers: &[Self]) -> Option<Self> {
        let (first, rest) = peers.split_first()?;
        Some(rest.iter().fold(*first, |total, peer| Self {
            queue_depth: total.queue_depth.saturating_add(peer.queue_depth),
            writes_committed: total.writes_committed.saturating_add(peer.writes_committed),
            write_conflicts: total.write_conflicts.saturating_add(peer.write_conflicts),
            lock_wait: worst(total.lock_wait, peer.lock_wait),
            enqueue_to_durable: worst(total.enqueue_to_durable, peer.enqueue_to_durable),
        }))
    }
}

fn worst(first: LatencyPercentiles, second: LatencyPercentiles) -> LatencyPercentiles {
    LatencyPercentiles {
        p50_micros: first.p50_micros.max(second.p50_micros),
        p99_micros: first.p99_micros.max(second.p99_micros),
        samples: first.samples.saturating_add(second.samples),
    }
}

struct SampleWindow {
    slots: [AtomicU64; METRIC_SAMPLE_WINDOW],
    recorded: AtomicUsize,
}

impl SampleWindow {
    fn new() -> Self {
        Self { slots: std::array::from_fn(|_| AtomicU64::new(0)), recorded: AtomicUsize::new(0) }
    }

    fn record(&self, elapsed: Duration) {
        let micros = elapsed
            .as_secs()
            .saturating_mul(MICROS_PER_SECOND)
            .saturating_add(u64::from(elapsed.subsec_micros()));
        let sequence = self.recorded.fetch_add(1, Ordering::Relaxed);
        if let Some(slot) = self.slots.get(sequence % METRIC_SAMPLE_WINDOW) {
            slot.store(micros, Ordering::Relaxed);
        }
    }

    fn percentiles(&self) -> LatencyPercentiles {
        let recorded = self.recorded.load(Ordering::Relaxed);
        let mut sorted: Vec<u64> = self
            .slots
            .iter()
            .take(recorded.min(METRIC_SAMPLE_WINDOW))
            .map(|slot| slot.load(Ordering::Relaxed))
            .collect();
        sorted.sort_unstable();
        match (nearest_rank(&sorted, MEDIAN_PERCENT), nearest_rank(&sorted, TAIL_PERCENT)) {
            (Some(p50_micros), Some(p99_micros)) => {
                LatencyPercentiles { p50_micros, p99_micros, samples: recorded }
            }
            _ => LatencyPercentiles::default(),
        }
    }
}

fn nearest_rank(sorted: &[u64], percent: usize) -> Option<u64> {
    let rank = (sorted.len().saturating_mul(percent)).div_ceil(PERCENT_SCALE).saturating_sub(1);
    sorted.get(rank).copied()
}

pub(super) struct EngineMetrics {
    queue_depth: AtomicU64,
    batches: AtomicU64,
    committed: AtomicU64,
    conflicts: AtomicU64,
    lock_wait: SampleWindow,
    enqueue_to_durable: SampleWindow,
}

impl EngineMetrics {
    pub(super) fn new() -> Self {
        Self {
            queue_depth: AtomicU64::new(0),
            batches: AtomicU64::new(0),
            committed: AtomicU64::new(0),
            conflicts: AtomicU64::new(0),
            lock_wait: SampleWindow::new(),
            enqueue_to_durable: SampleWindow::new(),
        }
    }

    pub(super) fn enqueued(&self) {
        self.queue_depth.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn dequeued(&self) {
        self.queue_depth.fetch_sub(1, Ordering::Relaxed);
    }

    pub(super) fn lock_waited(&self, elapsed: Duration) {
        self.lock_wait.record(elapsed);
    }

    pub(super) fn committed(&self, enqueue_to_durable: Duration) {
        self.committed.fetch_add(1, Ordering::Relaxed);
        self.enqueue_to_durable.record(enqueue_to_durable);
    }

    pub(super) fn conflicted(&self) {
        self.conflicts.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn publish_due(&self) -> bool {
        self.batches
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(METRICS_PUBLISH_INTERVAL_BATCHES)
    }

    pub(super) fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            queue_depth: self.queue_depth.load(Ordering::Relaxed),
            writes_committed: self.committed.load(Ordering::Relaxed),
            write_conflicts: self.conflicts.load(Ordering::Relaxed),
            lock_wait: self.lock_wait.percentiles(),
            enqueue_to_durable: self.enqueue_to_durable.percentiles(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMetrics {
    pub process_id: u32,
    pub metrics: MetricsSnapshot,
}
