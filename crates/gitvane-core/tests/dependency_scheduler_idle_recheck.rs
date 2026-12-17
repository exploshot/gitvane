use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitvane_core::dependency_corpus::run_scheduler_with;
use shared_types::AdvisoryCorpusSyncOutcome;

const OBSERVED_WINDOW: Duration = Duration::from_secs(300);
const EXPECTED_MIN_CHECKS: usize = 2;

#[tokio::test(start_paused = true)]
async fn an_offline_scheduler_rechecks_settings_within_minutes() {
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let checks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&checks);
    let scheduler = tokio::spawn(run_scheduler_with(
        stopped,
        move || {
            counted.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Ok::<Option<AdvisoryCorpusSyncOutcome>, String>(None))
        },
        |_| {},
    ));
    tokio::time::sleep(OBSERVED_WINDOW).await;
    stop.send(true).expect("stop scheduler");
    scheduler.await.expect("scheduler task");
    assert!(checks.load(Ordering::SeqCst) >= EXPECTED_MIN_CHECKS);
}
