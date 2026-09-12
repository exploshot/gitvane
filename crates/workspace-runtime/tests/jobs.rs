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
            .run(kind, Some(PathBuf::from("repo")), Some(job("held")), move |_| {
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
            .run(kind, Some(PathBuf::from("repo")), Some(queued_job), move |_| {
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

type HeldRead = (
    tokio::task::JoinHandle<Result<(), Error>>,
    tokio::sync::oneshot::Receiver<()>,
    mpsc::Sender<()>,
);

fn hold_read(
    scheduler: GitScheduler,
    kind: GitOperationKind,
    repository: &str,
    name: &str,
) -> HeldRead {
    let repository = PathBuf::from(repository);
    let id = job(name);
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let handle = tokio::spawn(async move {
        scheduler
            .run(kind, Some(repository), Some(id), move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE * 3).unwrap();
                Ok(())
            })
            .await
    });
    (handle, started, release)
}

async fn assert_pending<T>(future: std::pin::Pin<&mut impl Future<Output = T>>) {
    let mut future = future;
    poll_fn(|context| {
        assert!(future.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
}

#[tokio::test]
async fn one_repository_cannot_reserve_both_read_or_heavy_lanes_with_queued_work() {
    for kind in [GitOperationKind::Read, GitOperationKind::HeavyRead] {
        let scheduler = GitScheduler::default();
        let (held, started, release) = hold_read(scheduler.clone(), kind, "a", "held-a");
        tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
        let mut queued = Vec::new();
        for number in 0..3 {
            let id = job(&format!("queued-a-{number}"));
            let mut future = Box::pin(scheduler.run(
                kind,
                Some(PathBuf::from("a")),
                Some(id.clone()),
                |_| -> Result<(), Error> { panic!("cancelled same-repository work executed") },
            ));
            assert_pending(future.as_mut()).await;
            assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Queued));
            queued.push((id, future));
        }
        assert_eq!(queued.len(), 3);
        let other = tokio::time::timeout(
            DEADLINE,
            scheduler.run(kind, Some(PathBuf::from("b")), None, |_| Ok(7)),
        )
        .await;
        for (id, future) in queued {
            scheduler
                .cancel(&JobCancelRequest {
                    job: id,
                    reason: JobCancellationReason::RequestedByUser,
                })
                .unwrap();
            assert!(matches!(future.await, Err(Error::JobCancelled { .. })));
        }
        release.send(()).unwrap();
        held.await.unwrap().unwrap();
        assert_eq!(other.expect("other repository must execute before a releases").unwrap(), 7);
    }
}

#[tokio::test]
async fn heavy_global_limit_and_repository_limit_survive_running_future_abort() {
    let scheduler = GitScheduler::default();
    let (first, started, release_first) =
        hold_read(scheduler.clone(), GitOperationKind::HeavyRead, "a", "running-a");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let (second, started, release_second) =
        hold_read(scheduler.clone(), GitOperationKind::HeavyRead, "b", "running-b");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let mut same = Box::pin(scheduler.run(
        GitOperationKind::HeavyRead,
        Some(PathBuf::from("a")),
        Some(job("same-a")),
        |_| -> Result<(), Error> { panic!("same repository overlapped aborted running closure") },
    ));
    let mut third = Box::pin(scheduler.run(
        GitOperationKind::HeavyRead,
        Some(PathBuf::from("c")),
        Some(job("third-c")),
        |_| -> Result<(), Error> { panic!("third global heavy lane executed") },
    ));
    assert_pending(same.as_mut()).await;
    assert_pending(third.as_mut()).await;
    assert!(matches!(scheduler.poll(&job("same-a")).unwrap().phase, JobPhase::Queued));
    assert!(matches!(scheduler.poll(&job("third-c")).unwrap().phase, JobPhase::Queued));
    for name in ["same-a", "third-c"] {
        scheduler
            .cancel(&JobCancelRequest {
                job: job(name),
                reason: JobCancellationReason::RequestedByUser,
            })
            .unwrap();
    }
    assert!(matches!(same.await, Err(Error::JobCancelled { .. })));
    assert!(matches!(third.await, Err(Error::JobCancelled { .. })));
    release_first.send(()).unwrap();
    release_second.send(()).unwrap();
    second.await.unwrap().unwrap();
    tokio::time::timeout(
        DEADLINE,
        scheduler.run(GitOperationKind::HeavyRead, Some(PathBuf::from("a")), None, |_| Ok(())),
    )
    .await
    .unwrap()
    .unwrap();
    tokio::time::timeout(
        DEADLINE,
        scheduler.run(GitOperationKind::HeavyRead, Some(PathBuf::from("c")), None, |_| Ok(())),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn refresh_keeps_mutation_exclusion_without_reserving_global_reads_while_queued() {
    let scheduler = GitScheduler::default();
    let (mutation, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Mutation, "a", "mutation-a");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let refreshed = Arc::new(AtomicBool::new(false));
    let called = Arc::clone(&refreshed);
    let mut refresh = Box::pin(scheduler.run(
        GitOperationKind::Refresh,
        Some(PathBuf::from("a")),
        Some(job("refresh-a")),
        move |_| {
            called.store(true, Ordering::SeqCst);
            Ok(())
        },
    ));
    assert_pending(refresh.as_mut()).await;
    assert!(!refreshed.load(Ordering::SeqCst));
    tokio::time::timeout(
        DEADLINE,
        scheduler.run(GitOperationKind::Read, Some(PathBuf::from("b")), None, |_| Ok(())),
    )
    .await
    .unwrap()
    .unwrap();
    release.send(()).unwrap();
    mutation.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, refresh).await.unwrap().unwrap();
    assert!(refreshed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn shutdown_cancels_both_repository_and_global_read_waiters() {
    let scheduler = GitScheduler::default();
    let (first, started, release_first) =
        hold_read(scheduler.clone(), GitOperationKind::HeavyRead, "a", "shutdown-a");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let (second, started, release_second) =
        hold_read(scheduler.clone(), GitOperationKind::HeavyRead, "b", "shutdown-b");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let mut same = Box::pin(scheduler.run(
        GitOperationKind::HeavyRead,
        Some(PathBuf::from("a")),
        None,
        |_| -> Result<(), Error> { panic!("shutdown repository waiter executed") },
    ));
    let mut third = Box::pin(scheduler.run(
        GitOperationKind::HeavyRead,
        Some(PathBuf::from("c")),
        None,
        |_| -> Result<(), Error> { panic!("shutdown global waiter executed") },
    ));
    assert_pending(same.as_mut()).await;
    assert_pending(third.as_mut()).await;
    scheduler.shutdown().unwrap();
    assert!(matches!(same.await, Err(Error::JobCancelled { .. })));
    assert!(matches!(third.await, Err(Error::JobCancelled { .. })));
    release_first.send(()).unwrap();
    release_second.send(()).unwrap();
    assert!(matches!(first.await.unwrap(), Err(Error::JobCancelled { .. })));
    assert!(matches!(second.await.unwrap(), Err(Error::JobCancelled { .. })));
}
