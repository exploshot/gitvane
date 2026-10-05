use super::*;

#[tokio::test]
async fn advisory_scheduler_shutdown_aborts_and_joins_the_task() {
    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    let (closed, worker) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        stopped.changed().await.expect("shutdown signal");
        assert!(*stopped.borrow());
        closed.send(()).expect("shutdown observed");
    });
    stop_advisory_scheduler(AdvisorySchedulerTask { handle, stop }).await;
    worker.await.expect("scheduler joined after cancellation");
}
