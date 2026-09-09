use std::future::{poll_fn, Future};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use shared_errors::Error;
use shared_types::{JobCancelRequest, JobCancellationReason, JobId, JobPhase};
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};

const DEADLINE: Duration = Duration::from_secs(10);

#[tokio::test]
async fn background_read_keeps_foreground_lanes_available_and_observes_shutdown() {
    let scheduler = GitScheduler::default();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(GitOperationKind::BackgroundRead, None, Some(job("background")), move |context| {
                let _ = entered.send(());
                wait.recv_timeout(DEADLINE * 3).unwrap();
                context.checkpoint()
            })
            .await
    });
    let started = tokio::time::timeout(DEADLINE, started).await;
    let foreground = tokio::time::timeout(DEADLINE, async {
        let read = scheduler.run(GitOperationKind::Read, None, None, |_| Ok(()));
        let heavy = scheduler.run(GitOperationKind::HeavyRead, None, None, |_| Ok(()));
        tokio::join!(read, heavy)
    })
    .await;
    let shutdown = scheduler.shutdown();
    let _ = release.send(());
    let held = held.await;

    started.unwrap().unwrap();
    let (read, heavy) = foreground.expect("background work must not occupy foreground lanes");
    read.unwrap();
    heavy.unwrap();
    shutdown.unwrap();
    assert!(matches!(held.unwrap(), Err(Error::JobCancelled { .. })));
}

fn job(name: &str) -> JobId {
    JobId { query_key: name.to_owned(), sequence: 1 }
}

#[test]
fn missing_runtime_returns_a_typed_error_before_executing() {
    let scheduler = GitScheduler::default();
    let called = Arc::new(AtomicBool::new(false));
    let operation_called = Arc::clone(&called);
    let mut operation = Box::pin(scheduler.run(GitOperationKind::Read, None, None, move |_| {
        operation_called.store(true, Ordering::SeqCst);
        Ok(())
    }));
    let mut context = Context::from_waker(Waker::noop());
    assert!(matches!(operation.as_mut().poll(&mut context), Poll::Ready(Err(Error::Ipc { .. }))));
    assert!(!called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn queued_headless_job_cancellation_keeps_the_closure_unexecuted() {
    assert_queued_cancellation(GitOperationKind::HeavyRead).await;
    assert_queued_cancellation(GitOperationKind::BackgroundRead).await;
    assert_queued_cancellation(GitOperationKind::IndexedRead).await;
}

async fn assert_queued_cancellation(kind: GitOperationKind) {
    let scheduler = GitScheduler::default();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(kind, None, Some(job("held")), move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE).unwrap();
                Ok(())
            })
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let operation_called = Arc::clone(&called);
    let queued_id = job("queued");
    let queued_job = queued_id.clone();
    let queued_scheduler = scheduler.clone();
    let queued = tokio::spawn(async move {
        queued_scheduler
            .run(kind, None, Some(queued_job), move |_| {
                operation_called.store(true, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(&queued_id) {
                assert!(matches!(progress.phase, JobPhase::Queued));
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    scheduler
        .cancel(&JobCancelRequest {
            job: queued_id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    let refusal = tokio::time::timeout(DEADLINE, queued).await.unwrap().unwrap().unwrap_err();
    assert!(matches!(refusal, Error::JobCancelled { .. }));
    assert!(!called.load(Ordering::SeqCst));
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&job("held")).unwrap().phase, JobPhase::Succeeded));
}

#[tokio::test]
async fn shutdown_drains_a_running_headless_mutation_without_blocking_tokio() {
    let scheduler = GitScheduler::default();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let active_scheduler = scheduler.clone();
    let mutation = job("active-mutation");
    let active_job = mutation.clone();
    let active = tokio::spawn(async move {
        active_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(PathBuf::from("repo")),
                Some(active_job),
                move |context| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    context.checkpoint()?;
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let mut drain = Box::pin(scheduler.shutdown_and_drain());
    poll_fn(|context| {
        assert!(drain.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(scheduler.poll(&mutation).unwrap().phase, JobPhase::Running));
    let refused = scheduler.run(GitOperationKind::Read, None, None, |_| Ok(())).await.unwrap_err();
    assert!(matches!(refused, Error::Ipc { .. }));
    tokio::time::timeout(DEADLINE, tokio::task::yield_now()).await.unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, drain).await.unwrap().unwrap();
    active.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&mutation).unwrap().phase, JobPhase::Succeeded));
}

#[tokio::test]
async fn worker_failure_is_typed_and_retains_a_terminal_job_record() {
    let scheduler = GitScheduler::default();
    let id = job("worker-failure");
    let result = scheduler
        .run::<(), _>(GitOperationKind::Read, None, Some(id.clone()), |_| {
            panic!("worker failure fixture")
        })
        .await;
    assert!(matches!(result, Err(Error::Ipc { .. })));
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Failed { .. }));
}

#[tokio::test]
async fn indexed_read_keeps_ordinary_reads_available_and_observes_shutdown() {
    let scheduler = GitScheduler::default();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(GitOperationKind::IndexedRead, None, Some(job("indexed-held")), move |context| {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE * 3).unwrap();
                context.checkpoint()
            })
            .await
    });
    let started = tokio::time::timeout(DEADLINE, started).await;
    let ordinary = tokio::time::timeout(
        DEADLINE,
        scheduler.run(GitOperationKind::Read, None, None, |_| Ok(17_u32)),
    )
    .await;
    let shutdown = scheduler.shutdown();
    let _ = release.send(());
    let result = held.await;
    started.unwrap().unwrap();
    assert_eq!(ordinary.expect("ordinary read must not wait for indexed worker").unwrap(), 17);
    shutdown.unwrap();
    assert!(matches!(result.unwrap(), Err(Error::JobCancelled { .. })));
}

#[tokio::test]
async fn indexed_reads_preserve_global_admission_limits() {
    let scheduler = GitScheduler::new(workspace_runtime::jobs::SchedulerLimits {
        admitted: 1,
        records: 8,
        result_bytes: 1024,
    })
    .unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(GitOperationKind::Read, None, None, move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE * 3).unwrap();
                Ok(())
            })
            .await
    });
    let started = tokio::time::timeout(DEADLINE, started).await;
    let called = Arc::new(AtomicBool::new(false));
    let executed = Arc::clone(&called);
    let indexed = scheduler
        .run(GitOperationKind::IndexedRead, None, None, move |_| {
            executed.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    let _ = release.send(());
    let result = held.await;
    started.unwrap().unwrap();
    result.unwrap().unwrap();
    assert!(matches!(indexed, Err(Error::SchedulerSaturated { queued: 1, capacity: 1 })));
    assert!(!called.load(Ordering::SeqCst));
}
