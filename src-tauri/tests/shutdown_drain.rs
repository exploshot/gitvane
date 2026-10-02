use std::future::pending;
use std::time::Duration;

const DRAIN_DEADLINE: Duration = Duration::from_millis(1);

#[tokio::test]
async fn bounded_drain_reports_a_stuck_operation() {
    let result = ngg::shutdown::bounded_drain(pending::<Result<(), ()>>(), DRAIN_DEADLINE).await;

    assert!(matches!(result, Err(ngg::shutdown::DrainError::Timeout)));
}

#[tokio::test]
async fn bounded_history_shutdown_reports_a_stuck_worker() {
    let mut shutdown = Box::pin(pending::<Result<(), ()>>());
    let result = ngg::shutdown::bounded_history_shutdown(&mut shutdown, DRAIN_DEADLINE).await;

    assert!(matches!(result, Err(ngg::shutdown::DrainError::Timeout)));
}
