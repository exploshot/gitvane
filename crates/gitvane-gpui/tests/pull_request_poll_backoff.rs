use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gitvane_gpui::pull_requests::{PollBackoff, PollHealth, poll_with_backoff};
use shared_errors::Error;
use tokio::sync::Notify;
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::timeout;

const INITIAL: Duration = Duration::from_millis(1);
const MAX: Duration = Duration::from_millis(4);
const HEALTHY_DELAY: Duration = Duration::from_millis(1);
const MIN_FAILED_POLLS: usize = 3;
const MIN_HEALTHY_POLLS: usize = 3;
const WAKE_INITIAL: Duration = Duration::from_millis(50);
const WAKE_MAX: Duration = Duration::from_secs(1);
const BACKED_OFF_POLLS: usize = 3;
const RESTART_TOLERANCE: u32 = 4;
const WAIT: Duration = Duration::from_secs(10);
const MISSING_REVISION: &str = "pull request cache revision is not recorded";

#[test]
fn backoff_doubles_and_never_exceeds_the_maximum() {
    let backoff = PollBackoff { initial: INITIAL, max: MAX };
    let mut delays = vec![backoff.initial];
    for _ in 0..8 {
        let next = backoff.next(delays[delays.len() - 1]);
        delays.push(next);
    }
    assert!(delays.len() > 1);
    assert_eq!(delays[1], INITIAL * 2);
    assert!(delays.iter().all(|delay| *delay <= MAX));
    assert_eq!(delays[delays.len() - 1], MAX);
}

#[test]
fn the_updater_reports_once_then_recovers_after_the_revision_is_recorded() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("rt");
    let recorded = Arc::new(AtomicBool::new(false));
    let polls = Arc::new(AtomicUsize::new(0));
    let (health, mut observed) = unbounded_channel();
    let poll_recorded = Arc::clone(&recorded);
    let poll_count = Arc::clone(&polls);
    let handle = runtime.spawn(poll_with_backoff(
        PollBackoff { initial: INITIAL, max: MAX },
        health,
        Arc::new(Notify::new()),
        move || {
            let recorded = Arc::clone(&poll_recorded);
            let polls = Arc::clone(&poll_count);
            async move {
                polls.fetch_add(1, Ordering::SeqCst);
                if recorded.load(Ordering::SeqCst) {
                    Ok(HEALTHY_DELAY)
                } else {
                    Err(Error::Validation { reason: MISSING_REVISION.to_owned() })
                }
            }
        },
    ));
    runtime.block_on(async {
        let first = timeout(WAIT, observed.recv()).await.expect("failure reported");
        assert!(matches!(first, Some(PollHealth::Failed(_))));
        while polls.load(Ordering::SeqCst) < MIN_FAILED_POLLS {
            tokio::time::sleep(INITIAL).await;
        }
        assert!(observed.try_recv().is_err());
        recorded.store(true, Ordering::SeqCst);
        let second = timeout(WAIT, observed.recv()).await.expect("recovery reported");
        assert!(matches!(second, Some(PollHealth::Recovered)));
        let after_recovery = polls.load(Ordering::SeqCst);
        while polls.load(Ordering::SeqCst) < after_recovery + MIN_HEALTHY_POLLS {
            tokio::time::sleep(INITIAL).await;
        }
        assert!(observed.try_recv().is_err());
        assert!(!handle.is_finished());
        handle.abort();
    });
}

#[test]
fn a_wake_polls_at_once_and_restarts_the_backoff() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("rt");
    let wake = Arc::new(Notify::new());
    let (health, _observed) = unbounded_channel();
    let (calls, mut call_times) = unbounded_channel();
    let handle = runtime.spawn(poll_with_backoff(
        PollBackoff { initial: WAKE_INITIAL, max: WAKE_MAX },
        health,
        Arc::clone(&wake),
        move || {
            let calls = calls.clone();
            async move {
                let _ = calls.send(Instant::now());
                Err(Error::Validation { reason: MISSING_REVISION.to_owned() })
            }
        },
    ));
    runtime.block_on(async {
        for _ in 0..BACKED_OFF_POLLS {
            timeout(WAIT, call_times.recv()).await.expect("poll").expect("open");
        }
        wake.notify_one();
        let woken = timeout(WAIT, call_times.recv()).await.expect("woken poll").expect("open");
        let next = timeout(WAIT, call_times.recv()).await.expect("next poll").expect("open");
        let gap = next.duration_since(woken);
        assert!(gap >= WAKE_INITIAL);
        assert!(gap < WAKE_INITIAL * RESTART_TOLERANCE);
        assert!(!handle.is_finished());
        handle.abort();
    });
}
