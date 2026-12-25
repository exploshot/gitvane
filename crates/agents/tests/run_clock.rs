use agents::{MAX_RUN_USER_WAIT, MAX_WORKER_PROCESS_RUNTIME, RunClock, longest_run};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, sleep};

const LIMIT: Duration = Duration::from_secs(600);
const MINUTE: Duration = Duration::from_secs(60);
const TIMER_STEP: Duration = Duration::from_millis(50);

async fn end_of(clock: &Arc<RunClock>, limit: Duration) -> Duration {
    let started = Instant::now();
    clock.expired(started, limit).await;
    started.elapsed()
}

fn assert_ends_at(ended: Duration, expected: Duration) {
    assert!(ended >= expected && ended < expected + TIMER_STEP, "{ended:?}, not {expected:?}");
}

#[tokio::test(start_paused = true)]
async fn a_run_that_does_not_wait_ends_at_its_limit() {
    assert_ends_at(end_of(&Arc::default(), LIMIT).await, LIMIT);
}

#[tokio::test(start_paused = true)]
async fn overlapping_waits_are_added_once() {
    let clock = Arc::<RunClock>::default();
    let waits = async {
        sleep(MINUTE).await;
        let first = clock.wait_for_user();
        sleep(MINUTE).await;
        let second = clock.wait_for_user();
        sleep(MINUTE).await;
        drop(first);
        sleep(MINUTE).await;
        drop(second);
    };
    let (ended, ()) = tokio::join!(end_of(&clock, LIMIT), waits);
    assert_ends_at(ended, LIMIT + 3 * MINUTE);
}

#[tokio::test(start_paused = true)]
async fn asking_again_and_again_cannot_prolong_a_run_without_end() {
    let clock = Arc::<RunClock>::default();
    let asking = async {
        for _ in 0..60 {
            let wait = clock.wait_for_user();
            sleep(MINUTE).await;
            drop(wait);
            sleep(Duration::from_secs(1)).await;
        }
    };
    let (ended, ()) = tokio::join!(end_of(&clock, LIMIT), asking);
    assert_ends_at(ended, LIMIT + MAX_RUN_USER_WAIT);
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_never_ends_stops_at_the_bound() {
    let clock = Arc::<RunClock>::default();
    let _wait = clock.wait_for_user();
    assert_ends_at(end_of(&clock, LIMIT).await, LIMIT + MAX_RUN_USER_WAIT);
}

#[test]
fn waiting_never_passes_the_longest_runtime_of_a_worker() {
    assert_eq!(longest_run(LIMIT), LIMIT + MAX_RUN_USER_WAIT);
    assert_eq!(longest_run(MAX_WORKER_PROCESS_RUNTIME), MAX_WORKER_PROCESS_RUNTIME);
}
