use std::collections::HashSet;
use std::time::Duration;

use shared_types::agent_runtime::AgentRunId;
use tokio::time::Instant;
use workspace_runtime::dispatch_backoff::{
    DISPATCH_BACKOFF_INITIAL, DISPATCH_BACKOFF_MAX, DispatchBackoff,
};

const TICK: Duration = Duration::from_millis(100);
const SIMULATED_HOURS: u64 = 5;
const SECONDS_PER_HOUR: u64 = 3_600;
const RUN_ID_BYTES: usize = 16;
const BLOCKED_RUN: u8 = 1;
const OTHER_RUN: u8 = 2;
const DOUBLINGS_TO_CAP: u64 = 8;

fn run(id: u8) -> AgentRunId {
    AgentRunId::from_bytes([id; RUN_ID_BYTES])
}

fn attempts_over(duration: Duration) -> (u64, u64) {
    let origin = Instant::now();
    let mut backoff = DispatchBackoff::default();
    let blocked = run(BLOCKED_RUN);
    let mut ticks = 0_u64;
    let mut attempts = 0_u64;
    let mut elapsed = Duration::ZERO;
    while elapsed < duration {
        let now = origin + elapsed;
        ticks += 1;
        if !backoff.is_waiting(blocked, now) {
            attempts += 1;
            backoff.record_conflict(blocked, now);
        }
        elapsed += TICK;
    }
    (ticks, attempts)
}

#[test]
fn conflicting_run_attempts_are_far_fewer_than_queue_ticks() {
    let duration = Duration::from_secs(SIMULATED_HOURS * SECONDS_PER_HOUR);
    let (ticks, attempts) = attempts_over(duration);
    let ticks_per_hour = SECONDS_PER_HOUR * 1_000 / u64::try_from(TICK.as_millis()).expect("tick");
    assert_eq!(ticks, ticks_per_hour * SIMULATED_HOURS);
    assert!(attempts > 0);
    let steady_state_attempts_per_hour =
        Duration::from_secs(SECONDS_PER_HOUR).as_millis() / DISPATCH_BACKOFF_MAX.as_millis();
    let ramp_attempts = DOUBLINGS_TO_CAP + 1;
    let bound = u128::from(SIMULATED_HOURS) * (steady_state_attempts_per_hour + 1)
        + u128::from(ramp_attempts);
    assert!(u128::from(attempts) <= bound, "{attempts} attempts exceeds {bound}");
    assert!(attempts * 100 < ticks, "{attempts} attempts over {ticks} ticks");
}

#[test]
fn delay_doubles_from_the_initial_delay_up_to_the_maximum() {
    let origin = Instant::now();
    let mut backoff = DispatchBackoff::default();
    let blocked = run(BLOCKED_RUN);
    let mut delays = Vec::new();
    let mut now = origin;
    for _ in 0..=DOUBLINGS_TO_CAP + 1 {
        backoff.record_conflict(blocked, now);
        let mut waited = Duration::ZERO;
        while backoff.is_waiting(blocked, now + waited) {
            waited += Duration::from_millis(1);
        }
        delays.push(waited);
        now += waited;
    }
    assert!(!delays.is_empty());
    assert_eq!(delays[0], DISPATCH_BACKOFF_INITIAL);
    assert!(delays.windows(2).all(|pair| pair[1] >= pair[0]));
    assert_eq!(delays.last().copied(), Some(DISPATCH_BACKOFF_MAX));
    assert!(delays.iter().all(|delay| *delay <= DISPATCH_BACKOFF_MAX));
}

#[test]
fn clearing_a_run_releases_its_backoff() {
    let now = Instant::now();
    let mut backoff = DispatchBackoff::default();
    backoff.record_conflict(run(BLOCKED_RUN), now);
    backoff.record_conflict(run(OTHER_RUN), now);
    assert_eq!(backoff.tracked_runs(), 2);
    assert!(backoff.is_waiting(run(BLOCKED_RUN), now));
    backoff.clear(run(BLOCKED_RUN));
    assert!(!backoff.is_waiting(run(BLOCKED_RUN), now));
    assert!(backoff.is_waiting(run(OTHER_RUN), now));
    assert_eq!(backoff.tracked_runs(), 1);
}

#[test]
fn retaining_queued_runs_drops_settled_runs() {
    let now = Instant::now();
    let mut backoff = DispatchBackoff::default();
    backoff.record_conflict(run(BLOCKED_RUN), now);
    backoff.record_conflict(run(OTHER_RUN), now);
    assert_eq!(backoff.tracked_runs(), 2);
    backoff.retain_queued(&HashSet::from([run(OTHER_RUN)]));
    assert_eq!(backoff.tracked_runs(), 1);
    assert!(!backoff.is_waiting(run(BLOCKED_RUN), now));
    assert!(backoff.is_waiting(run(OTHER_RUN), now));
}
