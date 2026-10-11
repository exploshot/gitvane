use std::future::{Future, poll_fn};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use shared_errors::Error;
use shared_types::{
    JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId, JobPhase,
};
use workspace_runtime::jobs::{
    BACKGROUND_STARVATION_LIMIT, GitOperationKind, GitScheduler, INTERACTIVE_READ_BUDGET,
    MutationInterruption, RUNNING_MUTATION_NOT_INTERRUPTIBLE, SchedulerLimits,
};

const DEADLINE: Duration = Duration::from_secs(10);
const SAFE_POINT_INTERVAL: Duration = Duration::from_millis(1);
const SAFE_POINT_NEVER_FLAGGED: &str = "a resumable mutation never observed its cancellation";
const SAFE_POINT_STOPPED: &str = "the resumable mutation stopped at a node boundary";
const SUPERSEDED_QUERY: &str = "gitvane:superseded-resumable";
const SHUTDOWN_QUERY: &str = "gitvane:shutdown-resumable";
const NEWER_SEQUENCE: u32 = 2;
const EVICTED_QUERY: &str = "gitvane:evicted-mutation";
const EVICTION_QUERY: &str = "gitvane:eviction-trigger";
const EVICTION_CAPACITY: usize = 1;
const EVICTION_RESULT_BYTES: usize = 1024;
const SEQUENCE_MARK_CAPACITY: usize = 256;
const PREVIOUS_LEDGER_MARK_CAPACITY: usize = 65_536;
const DISTINCT_QUERY_PREFIX: &str = "gitvane:distinct-sequence-";
const SCOPED_QUERY: &str = "gitvane:scoped-job";
const OPEN_REPOSITORY_POPULATION: usize = 129;
const OPEN_REPOSITORY_REMOTE_URL: &str = "https://example.test/repository";

#[tokio::test]
async fn job_registry_restricts_progress_and_cancellation_to_the_owning_repository() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let owner = PathBuf::from("/repository/owner");
    let other = PathBuf::from("/repository/other");
    let job = JobId { query_key: SCOPED_QUERY.to_owned(), sequence: 1 };
    scheduler
        .run(GitOperationKind::Read, Some(owner.clone()), Some(job.clone()), |_| Ok(()))
        .await
        .unwrap();
    let request =
        JobCancelRequest { job: job.clone(), reason: JobCancellationReason::RequestedByUser };
    assert!(matches!(scheduler.poll_for_repository(&job, &other), Err(Error::JobNotFound { .. })));
    assert!(matches!(
        scheduler.cancel_for_repository(&request, &other),
        Err(Error::JobNotFound { .. })
    ));
    assert!(matches!(
        scheduler.poll_for_repository(&job, &owner),
        Ok(progress) if progress.phase == JobPhase::Succeeded
    ));
    assert!(matches!(
        scheduler.cancel_for_repository(&request, &owner),
        Ok(progress) if progress.phase == JobPhase::Succeeded
    ));
}

#[tokio::test]
async fn opening_repository_with_many_remotes_and_branches_waits_and_releases_admission() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    let repository = git2::Repository::init(&path).unwrap();
    let tree = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let commit =
        repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    for index in 0..OPEN_REPOSITORY_POPULATION {
        repository.remote(&format!("remote-{index}"), OPEN_REPOSITORY_REMOTE_URL).unwrap();
        repository
            .reference(&format!("refs/heads/branch-{index}"), commit, false, "fixture")
            .unwrap();
    }
    assert!(repository.remotes().unwrap().len() >= OPEN_REPOSITORY_POPULATION);
    assert!(
        repository.branches(Some(git2::BranchType::Local)).unwrap().count()
            >= OPEN_REPOSITORY_POPULATION
    );
    drop(tree);
    drop(repository);

    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let capacity = SchedulerLimits::default().admitted;
    assert!(OPEN_REPOSITORY_POPULATION > capacity);
    let (held, started, release) = hold_read(
        scheduler.clone(),
        GitOperationKind::Read,
        path.to_str().unwrap(),
        "repository-open-held",
    );
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let mut reads = Vec::new();
    for index in 0..OPEN_REPOSITORY_POPULATION {
        let pending_scheduler = scheduler.clone();
        let path = path.clone();
        let id = job(&format!("repository-open-{index}"));
        reads.push(tokio::spawn(async move {
            pending_scheduler
                .run(GitOperationKind::Read, Some(path.clone()), Some(id), move |_| {
                    let repository = git2::Repository::open(&path).unwrap();
                    Ok::<_, Error>((
                        repository.remotes().unwrap().len(),
                        repository.branches(Some(git2::BranchType::Local)).unwrap().count(),
                    ))
                })
                .await
        }));
    }
    assert_eq!(reads.len(), OPEN_REPOSITORY_POPULATION);
    let last = job(&format!("repository-open-{}", OPEN_REPOSITORY_POPULATION - 1));
    tokio::time::timeout(DEADLINE, async {
        while scheduler.admitted_count() < capacity
            || !matches!(scheduler.poll(&last), Ok(progress) if progress.phase == JobPhase::Queued)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    for read in reads {
        let (remotes, branches) =
            tokio::time::timeout(DEADLINE, read).await.unwrap().unwrap().unwrap();
        assert!(remotes >= OPEN_REPOSITORY_POPULATION);
        assert!(branches >= OPEN_REPOSITORY_POPULATION);
    }
    assert_eq!(scheduler.admitted_count(), 0);
}

#[tokio::test]
async fn mutation_marks_remain_memory_bounded_without_replay() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let population = SEQUENCE_MARK_CAPACITY * 2 + 1;
    assert!(population > SEQUENCE_MARK_CAPACITY);
    let first = JobId { query_key: EVICTED_QUERY.to_owned(), sequence: 1 };
    scheduler.run(GitOperationKind::Mutation, None, Some(first.clone()), |_| Ok(())).await.unwrap();
    for index in 1..population {
        let id = JobId { query_key: format!("{DISTINCT_QUERY_PREFIX}{index}"), sequence: 1 };
        scheduler.run(GitOperationKind::Mutation, None, Some(id), |_| Ok(())).await.unwrap();
    }
    assert!(scheduler.retained_sequence_count().unwrap() <= SEQUENCE_MARK_CAPACITY);
    assert!(matches!(
        scheduler.run(GitOperationKind::Mutation, None, Some(first), |_| Ok(())).await,
        Err(Error::Validation { .. })
    ));
}

#[tokio::test]
async fn fresh_query_key_runs_after_previous_ledger_mark_capacity() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    for index in 0..PREVIOUS_LEDGER_MARK_CAPACITY {
        let id = JobId { query_key: format!("{DISTINCT_QUERY_PREFIX}{index}"), sequence: 1 };
        scheduler.run(GitOperationKind::Read, None, Some(id), |_| Ok(())).await.unwrap();
    }

    let next = JobId { query_key: EVICTION_QUERY.to_owned(), sequence: 1 };
    scheduler.run(GitOperationKind::Read, None, Some(next.clone()), |_| Ok(())).await.unwrap();
    assert!(matches!(scheduler.poll(&next), Ok(progress) if progress.phase == JobPhase::Succeeded));
    assert!(matches!(
        scheduler
            .run(
                GitOperationKind::Read,
                None,
                Some(JobId { query_key: format!("{DISTINCT_QUERY_PREFIX}0"), sequence: 1 }),
                |_| Ok(())
            )
            .await,
        Err(Error::Validation { .. })
    ));
}

#[tokio::test]
async fn evicted_single_sequence_read_cannot_run_again() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let first = JobId { query_key: EVICTED_QUERY.to_owned(), sequence: 1 };
    scheduler.run(GitOperationKind::Read, None, Some(first.clone()), |_| Ok(())).await.unwrap();
    for index in 1..=SEQUENCE_MARK_CAPACITY {
        let id = JobId { query_key: format!("{DISTINCT_QUERY_PREFIX}{index}"), sequence: 1 };
        scheduler.run(GitOperationKind::Read, None, Some(id), |_| Ok(())).await.unwrap();
    }
    assert!(matches!(scheduler.poll(&first), Err(Error::JobNotFound { .. })));
    let called = Arc::new(AtomicBool::new(false));
    let replay_called = Arc::clone(&called);
    let replay = scheduler
        .run(GitOperationKind::Read, None, Some(first), move |_| {
            replay_called.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(matches!(replay, Err(Error::Validation { .. })));
    assert!(!called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn new_query_keys_remain_available_without_allowing_evicted_replays() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let first = JobId { query_key: EVICTED_QUERY.to_owned(), sequence: NEWER_SEQUENCE };
    scheduler.run(GitOperationKind::Read, None, Some(first.clone()), |_| Ok(())).await.unwrap();
    for index in 1..SEQUENCE_MARK_CAPACITY {
        let id = JobId { query_key: format!("{DISTINCT_QUERY_PREFIX}{index}"), sequence: 1 };
        scheduler.run(GitOperationKind::Read, None, Some(id), |_| Ok(())).await.unwrap();
    }
    assert!(matches!(scheduler.poll(&first), Err(Error::JobNotFound { .. })));

    let executions = Arc::new(AtomicUsize::new(0));
    let called = Arc::clone(&executions);
    let replay = scheduler
        .run(GitOperationKind::Mutation, None, Some(first.clone()), move |_| {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(matches!(replay, Err(Error::Validation { .. })));
    assert_eq!(executions.load(Ordering::SeqCst), 0);

    let next = JobId { query_key: EVICTION_QUERY.to_owned(), sequence: 1 };
    scheduler.run(GitOperationKind::Read, None, Some(next.clone()), |_| Ok(())).await.unwrap();
    assert!(matches!(scheduler.poll(&next), Ok(progress) if progress.phase == JobPhase::Succeeded));
    assert_eq!(scheduler.retained_sequence_count().unwrap(), SEQUENCE_MARK_CAPACITY);

    let called = Arc::clone(&executions);
    let replay = scheduler
        .run(GitOperationKind::Mutation, None, Some(first.clone()), move |_| {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(matches!(replay, Err(Error::Validation { .. })));
    assert_eq!(executions.load(Ordering::SeqCst), 0);

    let called = Arc::clone(&executions);
    scheduler
        .run(
            GitOperationKind::Mutation,
            None,
            Some(JobId { query_key: EVICTED_QUERY.to_owned(), sequence: NEWER_SEQUENCE + 1 }),
            move |_| {
                called.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap();
    assert_eq!(executions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn oldest_mutation_mark_survives_record_and_mark_pressure() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let first = JobId { query_key: format!("{DISTINCT_QUERY_PREFIX}0"), sequence: 1 };
    let executions = Arc::new(AtomicUsize::new(0));
    let called = Arc::clone(&executions);
    scheduler
        .run(GitOperationKind::Mutation, None, Some(first.clone()), move |_| {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();
    for index in 1..=SEQUENCE_MARK_CAPACITY {
        let id = JobId { query_key: format!("{DISTINCT_QUERY_PREFIX}{index}"), sequence: 1 };
        scheduler.run(GitOperationKind::Mutation, None, Some(id), |_| Ok(())).await.unwrap();
    }
    assert_eq!(scheduler.retained_sequence_count().unwrap(), SEQUENCE_MARK_CAPACITY);

    let called = Arc::clone(&executions);
    let replay = scheduler
        .run(GitOperationKind::Mutation, None, Some(first), move |_| {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(matches!(replay, Err(Error::Validation { .. })));
    assert_eq!(executions.load(Ordering::SeqCst), 1);

    let latest = JobId {
        query_key: format!("{DISTINCT_QUERY_PREFIX}{SEQUENCE_MARK_CAPACITY}"),
        sequence: 1,
    };
    let replay = scheduler.run(GitOperationKind::Mutation, None, Some(latest), |_| Ok(())).await;
    assert!(matches!(replay, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn fresh_query_keys_remain_available_after_mutation_mark_capacity() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let first = JobId { query_key: EVICTED_QUERY.to_owned(), sequence: 1 };
    scheduler.run(GitOperationKind::Mutation, None, Some(first.clone()), |_| Ok(())).await.unwrap();
    for index in 1..=SEQUENCE_MARK_CAPACITY {
        let id = JobId { query_key: format!("{DISTINCT_QUERY_PREFIX}{index}"), sequence: 1 };
        scheduler.run(GitOperationKind::Mutation, None, Some(id), |_| Ok(())).await.unwrap();
    }
    for index in 0..=SEQUENCE_MARK_CAPACITY {
        let id = JobId { query_key: format!("{EVICTION_QUERY}{index}"), sequence: 1 };
        scheduler.run(GitOperationKind::Read, None, Some(id), |_| Ok(())).await.unwrap();
    }
    assert_eq!(scheduler.retained_sequence_count().unwrap(), SEQUENCE_MARK_CAPACITY);
    let called = Arc::new(AtomicBool::new(false));
    let replay_called = Arc::clone(&called);
    let replay = scheduler
        .run(GitOperationKind::Mutation, None, Some(first), move |_| {
            replay_called.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(matches!(replay, Err(Error::Validation { .. })));
    assert!(!called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn evicted_mutation_sequence_cannot_run_again() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let executions = Arc::new(AtomicUsize::new(0));
    let first = JobId { query_key: EVICTED_QUERY.to_owned(), sequence: NEWER_SEQUENCE };
    let called = Arc::clone(&executions);
    scheduler
        .run(GitOperationKind::Mutation, None, Some(first.clone()), move |_| {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();
    scheduler
        .run(GitOperationKind::Read, None, Some(job(EVICTION_QUERY)), |_| Ok(()))
        .await
        .unwrap();
    assert!(matches!(scheduler.poll(&first), Err(Error::JobNotFound { .. })));

    for sequence in [1, NEWER_SEQUENCE] {
        let called = Arc::clone(&executions);
        let replay = scheduler
            .run(
                GitOperationKind::Mutation,
                None,
                Some(JobId { query_key: EVICTED_QUERY.to_owned(), sequence }),
                move |_| {
                    called.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                },
            )
            .await;
        assert!(matches!(replay, Err(Error::Validation { .. })));
    }
    assert_eq!(executions.load(Ordering::SeqCst), 1);

    let called = Arc::clone(&executions);
    scheduler
        .run(
            GitOperationKind::Mutation,
            None,
            Some(JobId { query_key: EVICTED_QUERY.to_owned(), sequence: NEWER_SEQUENCE + 1 }),
            move |_| {
                called.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap();
    assert_eq!(executions.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn background_read_keeps_foreground_lanes_available_and_observes_shutdown() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
async fn indexed_reads_wait_for_global_admission() {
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
    let waiting_scheduler = scheduler.clone();
    let indexed = tokio::spawn(async move {
        waiting_scheduler
            .run(GitOperationKind::IndexedRead, None, None, move |_| {
                executed.store(true, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    assert_eq!(scheduler.admitted_count(), 1);
    let _ = release.send(());
    let result = held.await;
    started.unwrap().unwrap();
    result.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, indexed).await.unwrap().unwrap().unwrap();
    assert!(called.load(Ordering::SeqCst));
    assert_eq!(scheduler.admitted_count(), 0);
}

#[tokio::test]
async fn waiting_superseding_job_reclaims_queued_admission() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, records: 8, result_bytes: 1024 }).unwrap();
    let (held, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "sequence-retry", "occupant");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let old_id = job(SUPERSEDED_QUERY);
    let (queued, _queued_started, _queued_release) =
        hold_read_as(scheduler.clone(), GitOperationKind::Read, "sequence-retry", old_id.clone());
    tokio::time::timeout(DEADLINE, async {
        loop {
            if matches!(scheduler.poll(&old_id), Ok(progress) if progress.phase == JobPhase::Queued)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let replacement = JobId { query_key: SUPERSEDED_QUERY.to_owned(), sequence: NEWER_SEQUENCE };
    let replacing_scheduler = scheduler.clone();
    let replacing = tokio::spawn(async move {
        replacing_scheduler.run(GitOperationKind::Read, None, Some(replacement), |_| Ok(())).await
    });
    assert!(matches!(queued.await.unwrap(), Err(Error::JobCancelled { .. })));
    assert!(matches!(scheduler.poll(&old_id).unwrap().phase, JobPhase::Cancelled { .. }));
    assert_eq!(scheduler.admitted_count(), 1);
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, replacing).await.unwrap().unwrap().unwrap();
    assert_eq!(scheduler.admitted_count(), 0);
}

#[tokio::test]
async fn admission_waiters_preserve_fifo_within_each_lane() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, records: 4, result_bytes: 1024 }).unwrap();
    let (held, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "priority", "priority-held");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let (sender, receiver) = mpsc::channel();
    let mut pending = Vec::new();
    for (name, kind) in [
        ("background-first", GitOperationKind::BackgroundRead),
        ("interactive-first", GitOperationKind::Read),
        ("background-second", GitOperationKind::BackgroundRead),
        ("interactive-second", GitOperationKind::Read),
    ] {
        let pending_scheduler = scheduler.clone();
        let sender = sender.clone();
        let id = job(name);
        pending.push(tokio::spawn(async move {
            pending_scheduler
                .run(kind, None, Some(id), move |_| {
                    sender.send(name).unwrap();
                    Ok(())
                })
                .await
        }));
        tokio::time::timeout(DEADLINE, async {
            while !matches!(scheduler.poll(&job(name)), Ok(progress) if progress.phase == JobPhase::Queued) {
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
    }
    assert_eq!(pending.len(), 4);
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    for task in pending {
        tokio::time::timeout(DEADLINE, task).await.unwrap().unwrap().unwrap();
    }
    let order: Vec<_> = receiver.try_iter().collect();
    assert_eq!(order.len(), 4);
    let interactive: Vec<_> =
        order.iter().copied().filter(|name| name.starts_with("interactive")).collect();
    let background: Vec<_> =
        order.iter().copied().filter(|name| name.starts_with("background")).collect();
    assert_eq!(interactive, ["interactive-first", "interactive-second"]);
    assert_eq!(background, ["background-first", "background-second"]);
    assert_eq!(scheduler.admitted_count(), 0);
}

#[tokio::test]
async fn background_admission_progresses_during_a_steady_interactive_stream() {
    const STREAM_JOBS: usize = 64;
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 4, records: 128, result_bytes: 1024 })
            .unwrap();
    let mut holders = Vec::new();
    let mut releases = Vec::new();
    for index in 0..4 {
        let name = format!("interactive-held-{index}");
        let (held, started, release) =
            hold_read(scheduler.clone(), GitOperationKind::Read, &name, &name);
        tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
        holders.push(held);
        releases.push(release);
    }
    assert_eq!(holders.len(), 4);
    let background_id = job("background-stream-waiter");
    let queued_id = background_id.clone();
    let background_scheduler = scheduler.clone();
    let background = tokio::spawn(async move {
        background_scheduler
            .run(GitOperationKind::BackgroundRead, None, Some(queued_id), |_| Ok(()))
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&background_id), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    let stream_scheduler = scheduler.clone();
    let stream = tokio::spawn(async move {
        for _ in 0..STREAM_JOBS {
            stream_scheduler.run(GitOperationKind::Read, None, None, |_| Ok(())).await?;
        }
        Ok::<(), Error>(())
    });
    releases.remove(0).send(()).unwrap();
    holders.remove(0).await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, background).await.unwrap().unwrap().unwrap();
    for release in releases {
        release.send(()).unwrap();
    }
    for holder in holders {
        holder.await.unwrap().unwrap();
    }
    tokio::time::timeout(DEADLINE, stream).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn interactive_admission_is_prompt_and_background_admission_is_bounded() {
    const INTERACTIVE_BACKLOG: usize = BACKGROUND_STARVATION_LIMIT + 4;
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, records: 16, result_bytes: 1024 })
            .unwrap();
    let (holder, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "fairness-holder", "fairness-holder");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let (order, observed) = mpsc::channel();
    let background_id = job("fairness-background");
    let background_scheduler = scheduler.clone();
    let background_order = order.clone();
    let background_job = background_id.clone();
    let background = tokio::spawn(async move {
        background_scheduler
            .run(GitOperationKind::BackgroundRead, None, Some(background_job), move |_| {
                background_order.send("background").unwrap();
                Ok(())
            })
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while scheduler.poll(&background_id).is_err() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut interactive = Vec::new();
    for index in 0..INTERACTIVE_BACKLOG {
        let name = format!("fairness-interactive-{index}");
        let id = job(&name);
        let runner = scheduler.clone();
        let sender = order.clone();
        let pending_id = id.clone();
        interactive.push(tokio::spawn(async move {
            runner
                .run(GitOperationKind::Read, None, Some(pending_id), move |_| {
                    sender.send("interactive").unwrap();
                    Ok(())
                })
                .await
        }));
        tokio::time::timeout(DEADLINE, async {
            while scheduler.poll(&id).is_err() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    let released = Instant::now();
    release.send(()).unwrap();
    holder.await.unwrap().unwrap();
    let (first, observed) =
        tokio::task::spawn_blocking(move || (observed.recv_timeout(DEADLINE).unwrap(), observed))
            .await
            .unwrap();
    assert_eq!(first, "interactive");
    assert!(released.elapsed() <= INTERACTIVE_READ_BUDGET);
    tokio::time::timeout(DEADLINE, background).await.unwrap().unwrap().unwrap();
    for pending in interactive {
        pending.await.unwrap().unwrap();
    }
    let admissions: Vec<_> = std::iter::once(first).chain(observed.try_iter()).collect();
    assert_eq!(admissions.len(), INTERACTIVE_BACKLOG + 1);
    assert!(admissions[..BACKGROUND_STARVATION_LIMIT].iter().all(|name| *name == "interactive"));
    assert_eq!(admissions[BACKGROUND_STARVATION_LIMIT], "background");
}

#[tokio::test]
async fn background_admission_reserves_capacity_for_interactive_work() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 4, records: 8, result_bytes: 1024 }).unwrap();
    let (first, first_started, release_first) = hold_read(
        scheduler.clone(),
        GitOperationKind::BackgroundRead,
        "background-a",
        "background-a",
    );
    tokio::time::timeout(DEADLINE, first_started).await.unwrap().unwrap();
    let (second, second_started, release_second) = hold_read(
        scheduler.clone(),
        GitOperationKind::BackgroundRead,
        "background-b",
        "background-b",
    );
    tokio::time::timeout(DEADLINE, second_started).await.unwrap().unwrap();
    let background_scheduler = scheduler.clone();
    let queued = job("background-waiting");
    let queued_id = queued.clone();
    let waiting = tokio::spawn(async move {
        background_scheduler
            .run(GitOperationKind::BackgroundRead, None, Some(queued_id), |_| Ok(()))
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&queued), Ok(progress) if progress.phase == JobPhase::Queued)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(DEADLINE, scheduler.run(GitOperationKind::Read, None, None, |_| Ok(())))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(scheduler.admitted_count(), 2);
    release_first.send(()).unwrap();
    release_second.send(()).unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, waiting).await.unwrap().unwrap().unwrap();
    assert_eq!(scheduler.admitted_count(), 0);
}

#[tokio::test]
async fn full_admission_wait_queue_reuses_cancelled_and_superseded_entries() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, records: 1, result_bytes: 1024 }).unwrap();
    let (held, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "bounded", "bounded-held");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let old = job("bounded-old");
    let queued_scheduler = scheduler.clone();
    let old_job = old.clone();
    let waiting = tokio::spawn(async move {
        queued_scheduler.run(GitOperationKind::Read, None, Some(old_job), |_| Ok(())).await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&old), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        scheduler.run(GitOperationKind::Read, None, Some(job("overflow")), |_| Ok(())).await,
        Err(Error::SchedulerSaturated { queued: 1, capacity: 1 })
    ));
    scheduler
        .cancel(&JobCancelRequest { job: old, reason: JobCancellationReason::RequestedByUser })
        .unwrap();
    assert!(matches!(waiting.await.unwrap(), Err(Error::JobCancelled { .. })));
    let replaced = JobId { query_key: "bounded-replaced".to_owned(), sequence: 1 };
    let old_scheduler = scheduler.clone();
    let old_replaced = replaced.clone();
    let waiting = tokio::spawn(async move {
        old_scheduler.run(GitOperationKind::Read, None, Some(old_replaced), |_| Ok(())).await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&replaced), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    let newer = JobId { query_key: replaced.query_key.clone(), sequence: NEWER_SEQUENCE };
    let next_scheduler = scheduler.clone();
    let next = tokio::spawn(async move {
        next_scheduler.run(GitOperationKind::Read, None, Some(newer), |_| Ok(())).await
    });
    assert!(matches!(waiting.await.unwrap(), Err(Error::JobCancelled { .. })));
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, next).await.unwrap().unwrap().unwrap();
    assert_eq!(scheduler.admitted_count(), 0);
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
    hold_read_as(scheduler, kind, repository, job(name))
}

fn hold_read_as(
    scheduler: GitScheduler,
    kind: GitOperationKind,
    repository: &str,
    id: JobId,
) -> HeldRead {
    let repository = PathBuf::from(repository);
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

#[cfg(feature = "test-support")]
#[tokio::test]
async fn failed_ledger_write_does_not_cancel_incumbent_read() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let first = JobId { query_key: SUPERSEDED_QUERY.to_owned(), sequence: 1 };
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let (observed, cancellation) = mpsc::channel();
    let incumbent = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            scheduler
                .run(GitOperationKind::Read, None, Some(first), move |context| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    observed.send(context.cancellation_requested()?).unwrap();
                    Ok(())
                })
                .await
        }
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    scheduler.fail_next_sequence_write().unwrap();
    let newer = JobId { query_key: SUPERSEDED_QUERY.to_owned(), sequence: NEWER_SEQUENCE };
    assert!(matches!(
        scheduler.run(GitOperationKind::Read, None, Some(newer), |_| Ok(())).await,
        Err(Error::Store { .. })
    ));
    release.send(()).unwrap();
    assert!(!cancellation.recv_timeout(DEADLINE).unwrap());
    incumbent.await.unwrap().unwrap();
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
        let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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

#[tokio::test]
async fn a_running_mutation_without_a_safe_point_still_refuses_cancellation() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let id = job("running-opaque-mutation");
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held = scheduler.clone();
    let worker_id = id.clone();
    let running = tokio::spawn(async move {
        held.run(
            GitOperationKind::Mutation,
            Some(PathBuf::from("opaque")),
            Some(worker_id),
            move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE).unwrap();
                Ok(())
            },
        )
        .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Running));

    let refused = scheduler
        .cancel(&JobCancelRequest {
            job: id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap_err();
    assert!(
        matches!(&refused, Error::Validation { reason } if reason == RUNNING_MUTATION_NOT_INTERRUPTIBLE),
        "expected the running-mutation refusal, found {refused:?}"
    );
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Running));

    release.send(()).unwrap();
    running.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Succeeded));
}

#[tokio::test]
async fn a_running_mutation_resumable_at_a_safe_point_is_flagged_for_its_own_worker() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let id = job("running-resumable-mutation");
    let (entered, started) = tokio::sync::oneshot::channel();
    let observed = Arc::new(AtomicBool::new(false));
    let worker_observed = Arc::clone(&observed);
    let held = scheduler.clone();
    let worker_id = id.clone();
    let running = tokio::spawn(async move {
        held.run_mutation(
            MutationInterruption::ResumableAtSafePoint,
            Some(PathBuf::from("resumable")),
            Some(worker_id),
            move |context| {
                entered.send(()).unwrap();
                let deadline = Instant::now() + DEADLINE;
                while !context.cancellation_requested()? {
                    if Instant::now() > deadline {
                        return Err(Error::Validation {
                            reason: SAFE_POINT_NEVER_FLAGGED.to_owned(),
                        });
                    }
                    std::thread::sleep(SAFE_POINT_INTERVAL);
                }
                worker_observed.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Running));

    let progress = scheduler
        .cancel(&JobCancelRequest {
            job: id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    assert!(matches!(progress.phase, JobPhase::Running));
    tokio::time::timeout(DEADLINE, running).await.unwrap().unwrap().unwrap();
    assert!(observed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn queued_mutations_cancel_before_execution_whatever_their_interruption() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (occupant, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Mutation, "queued", "queued-occupant");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();

    let opaque = job("queued-opaque");
    let mut opaque_future = Box::pin(scheduler.run(
        GitOperationKind::Mutation,
        Some(PathBuf::from("queued")),
        Some(opaque.clone()),
        |_| -> Result<(), Error> { panic!("cancelled queued mutation executed") },
    ));
    let resumable = job("queued-resumable");
    let mut resumable_future = Box::pin(scheduler.run_mutation(
        MutationInterruption::ResumableAtSafePoint,
        Some(PathBuf::from("queued")),
        Some(resumable.clone()),
        |_| -> Result<(), Error> { panic!("cancelled queued resumable mutation executed") },
    ));
    assert_pending(opaque_future.as_mut()).await;
    assert_pending(resumable_future.as_mut()).await;

    let queued = [opaque, resumable];
    for id in &queued {
        assert!(matches!(scheduler.poll(id).unwrap().phase, JobPhase::Queued));
        scheduler
            .cancel(&JobCancelRequest {
                job: id.clone(),
                reason: JobCancellationReason::RequestedByUser,
            })
            .unwrap();
    }
    assert!(matches!(opaque_future.await, Err(Error::JobCancelled { .. })));
    assert!(matches!(resumable_future.await, Err(Error::JobCancelled { .. })));

    release.send(()).unwrap();
    occupant.await.unwrap().unwrap();
}

struct HeldResumableMutation {
    running: tokio::task::JoinHandle<Result<(), Error>>,
    release: mpsc::Sender<()>,
    flagged: mpsc::Receiver<bool>,
}

fn hold_resumable_mutation(
    scheduler: GitScheduler,
    repository: &str,
    id: JobId,
) -> (HeldResumableMutation, tokio::sync::oneshot::Receiver<()>) {
    let repository = PathBuf::from(repository);
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let (record_flag, flagged) = mpsc::channel();
    let running = tokio::spawn(async move {
        scheduler
            .run_mutation(
                MutationInterruption::ResumableAtSafePoint,
                Some(repository),
                Some(id),
                move |context| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    record_flag.send(context.cancellation_requested()?).unwrap();
                    Ok(())
                },
            )
            .await
    });
    (HeldResumableMutation { running, release, flagged }, started)
}

#[tokio::test]
async fn superseding_a_query_key_leaves_a_running_resumable_mutation_alone() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let id = JobId { query_key: SUPERSEDED_QUERY.to_owned(), sequence: 1 };
    let (held, started) = hold_resumable_mutation(scheduler.clone(), "supersede", id.clone());
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Running));

    let newer = JobId { query_key: SUPERSEDED_QUERY.to_owned(), sequence: NEWER_SEQUENCE };
    let (occupant, newer_started, release_newer) =
        hold_read_as(scheduler.clone(), GitOperationKind::Read, "supersede-read", newer);
    tokio::time::timeout(DEADLINE, newer_started).await.unwrap().unwrap();

    held.release.send(()).unwrap();
    assert!(!held.flagged.recv_timeout(DEADLINE).unwrap());
    held.running.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Succeeded));
    release_newer.send(()).unwrap();
    occupant.await.unwrap().unwrap();
}

#[tokio::test]
async fn scheduler_shutdown_leaves_a_running_resumable_mutation_alone() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let id = JobId { query_key: SHUTDOWN_QUERY.to_owned(), sequence: 1 };
    let (held, started) = hold_resumable_mutation(scheduler.clone(), "shutdown", id.clone());
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Running));

    scheduler.shutdown().unwrap();
    held.release.send(()).unwrap();
    assert!(!held.flagged.recv_timeout(DEADLINE).unwrap());
    held.running.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Succeeded));
}

#[tokio::test]
async fn a_safe_point_cancellation_is_the_terminal_phase_of_a_resumable_mutation() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let id = job("safe-point-mutation");
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held = scheduler.clone();
    let worker_id = id.clone();
    let running = tokio::spawn(async move {
        held.run_mutation(
            MutationInterruption::ResumableAtSafePoint,
            Some(PathBuf::from("safe-point")),
            Some(worker_id),
            move |context| -> Result<(), Error> {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE).unwrap();
                context.complete_safe_point_cancellation()?;
                Err(Error::Validation { reason: SAFE_POINT_STOPPED.to_owned() })
            },
        )
        .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    scheduler
        .cancel(&JobCancelRequest {
            job: id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    release.send(()).unwrap();
    let stopped = running.await.unwrap().unwrap_err();
    assert!(
        matches!(&stopped, Error::Validation { reason } if reason == SAFE_POINT_STOPPED),
        "expected the node-boundary stop, found {stopped:?}"
    );
    assert!(matches!(
        scheduler.poll(&id).unwrap().phase,
        JobPhase::Cancelled {
            reason: JobCancellationReason::RequestedByUser,
            point: JobCancellationPoint::SafePoint,
        }
    ));
}

#[tokio::test]
async fn history_purge_progress_checkpoint_marks_cancellation() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let id = job("history-purge-progress");
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held = scheduler.clone();
    let worker_id = id.clone();
    let running = tokio::spawn(async move {
        held.run_mutation(
            MutationInterruption::ResumableAtSafePoint,
            Some(PathBuf::from("history-purge")),
            Some(worker_id),
            move |context| -> Result<(), Error> {
                context.report(1, Some(2))?;
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE).unwrap();
                context.checkpoint_mutation_safe_point()
            },
        )
        .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let before = scheduler.poll(&id).unwrap();
    assert_eq!(before.completed_units, 1);
    assert_eq!(before.total_units, Some(2));
    scheduler
        .cancel(&JobCancelRequest {
            job: id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    release.send(()).unwrap();
    let stopped = running.await.unwrap().unwrap_err();
    assert!(matches!(stopped, Error::JobCancelled { .. }));
    let after = scheduler.poll(&id).unwrap();
    assert_eq!(after.completed_units, 1);
    assert!(matches!(
        after.phase,
        JobPhase::Cancelled {
            reason: JobCancellationReason::RequestedByUser,
            point: JobCancellationPoint::SafePoint,
        }
    ));
}

#[tokio::test]
async fn history_purge_publication_barrier_refuses_late_cancellation() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let id = job("history-purge-publication");
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held = scheduler.clone();
    let worker_id = id.clone();
    let running = tokio::spawn(async move {
        held.run_mutation(
            MutationInterruption::ResumableAtSafePoint,
            Some(PathBuf::from("history-purge-publication")),
            Some(worker_id),
            move |context| -> Result<(), Error> {
                context.begin_mutation_publication()?;
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE).unwrap();
                Ok(())
            },
        )
        .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let error = scheduler
        .cancel(&JobCancelRequest {
            job: id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
    release.send(()).unwrap();
    running.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Succeeded));
}

#[tokio::test]
async fn a_mutation_without_a_safe_point_cannot_declare_one() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (report, refusals) = mpsc::channel();
    scheduler
        .run(GitOperationKind::Mutation, Some(PathBuf::from("opaque")), None, move |context| {
            report.send(context.complete_safe_point_cancellation().unwrap_err()).unwrap();
            Ok(())
        })
        .await
        .unwrap();
    let refused = refusals.recv_timeout(DEADLINE).unwrap();
    assert!(matches!(refused, Error::Validation { .. }), "found {refused:?}");
}

#[tokio::test]
async fn superseded_review_diff_burst_reclaims_admission_and_slot_waiters() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let capacity = SchedulerLimits::default().admitted;
    let population = capacity * 2 + 1;
    assert!(population > capacity);
    let query_key = "review-card-diff";
    let repository = PathBuf::from("review-card-repository");
    let first = JobId { query_key: query_key.to_owned(), sequence: 1 };
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let running_scheduler = scheduler.clone();
    let running_repository = repository.clone();
    let running_id = first.clone();
    let running = tokio::spawn(async move {
        running_scheduler
            .run(
                GitOperationKind::HeavyRead,
                Some(running_repository),
                Some(running_id),
                move |context| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    context.checkpoint()
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let executions = Arc::new(AtomicUsize::new(0));
    let mut requests = Vec::new();
    for offset in 0..population {
        let id = JobId {
            query_key: query_key.to_owned(),
            sequence: u32::try_from(offset).unwrap() + NEWER_SEQUENCE,
        };
        let executions = Arc::clone(&executions);
        let mut request = Box::pin(scheduler.run(
            GitOperationKind::HeavyRead,
            Some(repository.clone()),
            Some(id.clone()),
            move |_| {
                executions.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        ));
        assert_pending(request.as_mut()).await;
        requests.push((id, request));
    }
    assert_eq!(requests.len(), population);
    let (newest_id, newest) = requests.pop().unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, newest).await.unwrap().unwrap();
    assert!(matches!(running.await.unwrap(), Err(Error::JobCancelled { .. })));
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert_eq!(scheduler.poll(&newest_id).unwrap().phase, JobPhase::Succeeded);
    assert!(matches!(
        scheduler.poll(&first).unwrap().phase,
        JobPhase::Cancelled {
            reason: JobCancellationReason::SupersededByNewerRequest,
            point: JobCancellationPoint::ReadCheckpoint,
        }
    ));
    assert_eq!(requests.len(), population - 1);
    for (id, request) in requests {
        assert!(matches!(
            scheduler.poll(&id).unwrap().phase,
            JobPhase::Cancelled {
                reason: JobCancellationReason::SupersededByNewerRequest,
                point: JobCancellationPoint::BeforeExecution,
            }
        ));
        assert!(matches!(request.await, Err(Error::JobCancelled { .. })));
    }
}

#[tokio::test]
async fn superseded_async_resolution_releases_capacity_and_cancels_its_context() {
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let job = |sequence| JobId { query_key: "async-review-resolution".to_owned(), sequence };
    let (send_context, receive_context) = tokio::sync::oneshot::channel();
    let old = scheduler.run_read_async(job(1), |context| async move {
        send_context.send(context).ok().expect("context receiver");
        std::future::pending::<Result<(), Error>>().await
    });
    tokio::pin!(old);
    let context = tokio::select! {
        result = &mut old => panic!("resolution completed unexpectedly: {result:?}"),
        context = receive_context => context.unwrap(),
    };
    let newest = scheduler.run_read_async(job(2), |context| async move {
        context.checkpoint()?;
        Ok(())
    });
    let (old, newest) =
        tokio::time::timeout(DEADLINE, async { tokio::join!(old, newest) }).await.unwrap();
    assert!(matches!(old, Err(Error::JobCancelled { .. })));
    newest.unwrap();
    assert!(matches!(context.checkpoint(), Err(Error::JobCancelled { .. })));
    assert!(matches!(scheduler.poll(&job(1)).unwrap().phase, JobPhase::Cancelled { .. }));
    assert_eq!(scheduler.poll(&job(2)).unwrap().phase, JobPhase::Succeeded);
}

#[tokio::test]
async fn dropping_async_resolution_cancels_detached_blocking_context() {
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let job = JobId { query_key: "dropped-review-resolution".to_owned(), sequence: 1 };
    let (send_context, receive_context) = tokio::sync::oneshot::channel();
    let mut read = Box::pin(scheduler.run_read_async(job.clone(), |context| async move {
        send_context.send(context).ok().expect("context receiver");
        std::future::pending::<Result<(), Error>>().await
    }));
    let context = tokio::select! {
        result = &mut read => panic!("resolution completed unexpectedly: {result:?}"),
        context = receive_context => context.unwrap(),
    };
    drop(read);
    assert!(matches!(context.checkpoint(), Err(Error::JobCancelled { .. })));
    assert!(matches!(scheduler.poll(&job).unwrap().phase, JobPhase::Cancelled { .. }));
}

#[tokio::test]
async fn superseding_reads_reclaims_queued_capacity_before_replacement_registration() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 2, ..SchedulerLimits::default() }).unwrap();
    let repository = PathBuf::from("superseded-queued-repository");
    let (held, started, release) = hold_read(
        scheduler.clone(),
        GitOperationKind::HeavyRead,
        repository.to_str().unwrap(),
        "unrelated-occupant",
    );
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let old_id = job(SUPERSEDED_QUERY);
    let mut old = Box::pin(scheduler.run(
        GitOperationKind::HeavyRead,
        Some(repository),
        Some(old_id.clone()),
        |_| -> Result<(), Error> { panic!("superseded queued read executed") },
    ));
    assert_pending(old.as_mut()).await;
    let replacement = JobId { query_key: SUPERSEDED_QUERY.to_owned(), sequence: NEWER_SEQUENCE };
    scheduler.supersede_reads(&replacement).unwrap();
    assert!(matches!(
        scheduler.poll(&old_id).unwrap().phase,
        JobPhase::Cancelled {
            reason: JobCancellationReason::SupersededByNewerRequest,
            point: JobCancellationPoint::BeforeExecution,
        }
    ));
    scheduler.run_read_async(replacement, |_| async { Ok(()) }).await.unwrap();
    assert!(matches!(old.await, Err(Error::JobCancelled { .. })));
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
}

#[tokio::test]
async fn superseding_reads_cancels_running_async_read_but_keeps_equal_or_newer_requests() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let old_id = job(SUPERSEDED_QUERY);
    let mut old = Box::pin(scheduler.run_read_async(old_id.clone(), |_| async {
        std::future::pending::<Result<(), Error>>().await
    }));
    assert_pending(old.as_mut()).await;
    let mut stale = old_id.clone();
    stale.sequence -= 1;
    scheduler.supersede_reads(&stale).unwrap();
    scheduler.supersede_reads(&old_id).unwrap();
    assert_eq!(scheduler.poll(&old_id).unwrap().phase, JobPhase::Running);
    scheduler
        .supersede_reads(&JobId {
            query_key: SUPERSEDED_QUERY.to_owned(),
            sequence: NEWER_SEQUENCE,
        })
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(DEADLINE, old).await.unwrap(),
        Err(Error::JobCancelled { .. })
    ));
}

#[tokio::test]
async fn superseding_reads_preserves_queued_and_running_mutations() {
    let kinds = [
        GitOperationKind::Mutation,
        GitOperationKind::TransportMutation,
        GitOperationKind::BackgroundTransportMutation,
    ];
    assert_eq!(kinds.len(), 3);
    for kind in kinds {
        let scheduler = GitScheduler::new(Default::default()).unwrap();
        let id = job(SUPERSEDED_QUERY);
        let (held, started, release) =
            hold_read_as(scheduler.clone(), kind, "mutation-repository", id.clone());
        tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
        let queued_id = job("queued-mutation");
        let mut queued = Box::pin(scheduler.run(
            kind,
            Some(PathBuf::from("mutation-repository")),
            Some(queued_id.clone()),
            |_| Ok(()),
        ));
        assert_pending(queued.as_mut()).await;
        for previous in [&id, &queued_id] {
            scheduler
                .supersede_reads(&JobId {
                    query_key: previous.query_key.clone(),
                    sequence: NEWER_SEQUENCE,
                })
                .unwrap();
        }
        assert_eq!(scheduler.poll(&id).unwrap().phase, JobPhase::Running);
        assert_eq!(scheduler.poll(&queued_id).unwrap().phase, JobPhase::Queued);
        release.send(()).unwrap();
        held.await.unwrap().unwrap();
        tokio::time::timeout(DEADLINE, queued).await.unwrap().unwrap();
    }
}

#[test]
fn superseding_reads_rejects_invalid_identity_and_shutdown() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    assert!(matches!(
        scheduler.supersede_reads(&JobId { query_key: String::new(), sequence: NEWER_SEQUENCE }),
        Err(Error::Validation { .. })
    ));
    scheduler.shutdown().unwrap();
    assert!(matches!(scheduler.supersede_reads(&job(SUPERSEDED_QUERY)), Err(Error::Ipc { .. })));
}
#[test]
fn issued_job_sequences_advance_in_the_shared_runtime() {
    let first = workspace_runtime::jobs::issue_job_sequence().expect("first sequence");
    let next = workspace_runtime::jobs::issue_job_sequence().expect("next sequence");
    assert_eq!(next, first + 1);
}

#[tokio::test]
async fn queued_interactive_read_precedes_background_stream_with_one_permit() {
    use workspace_runtime::jobs::INTERACTIVE_READ_BUDGET;

    const BACKGROUND_STREAM_JOBS: usize = 16;
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 1,
        records: BACKGROUND_STREAM_JOBS + 2,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let (held, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "held", "held");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let interactive_started = Arc::new(AtomicBool::new(false));
    let mut background = Vec::new();
    for index in 0..BACKGROUND_STREAM_JOBS {
        let runner = scheduler.clone();
        let started = Arc::clone(&interactive_started);
        background.push(tokio::spawn(async move {
            runner
                .run(
                    GitOperationKind::BackgroundRead,
                    None,
                    Some(job(&format!("stream-{index}"))),
                    move |_| {
                        assert!(started.load(Ordering::SeqCst));
                        Ok(())
                    },
                )
                .await
        }));
    }
    let interactive_id = job("interactive-after-stream");
    let runner = scheduler.clone();
    let pending_id = interactive_id.clone();
    let started = Arc::clone(&interactive_started);
    let interactive = tokio::spawn(async move {
        runner
            .run(GitOperationKind::Read, None, Some(pending_id), move |_| {
                started.store(true, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&interactive_id), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let released = Instant::now();
    release.send(()).unwrap();
    tokio::time::timeout(INTERACTIVE_READ_BUDGET, interactive).await.unwrap().unwrap().unwrap();
    assert!(released.elapsed() <= INTERACTIVE_READ_BUDGET);
    held.await.unwrap().unwrap();
    for task in background {
        tokio::time::timeout(DEADLINE, task).await.unwrap().unwrap().unwrap();
    }
}

#[test]
fn blocking_pool_wait_remains_queued() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let scheduler = GitScheduler::new(Default::default()).unwrap();
        let id = job("blocked-pool-waiter");
        let (release, waiting) = mpsc::channel();
        let (entered, started) = tokio::sync::oneshot::channel();
        let blocker = tokio::task::spawn_blocking(move || {
            entered.send(()).unwrap();
            waiting.recv_timeout(DEADLINE).unwrap();
        });
        started.await.unwrap();
        let runner = scheduler.clone();
        let pending_id = id.clone();
        let pending = tokio::spawn(async move {
            runner.run(GitOperationKind::Read, None, Some(pending_id), |_| Ok(())).await
        });
        tokio::time::timeout(DEADLINE, async {
            while scheduler.admitted_count() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(scheduler.poll(&id).unwrap().phase, JobPhase::Queued);
        release.send(()).unwrap();
        blocker.await.unwrap();
        tokio::time::timeout(DEADLINE, pending).await.unwrap().unwrap().unwrap();
        assert_eq!(scheduler.poll(&id).unwrap().phase, JobPhase::Succeeded);
    });
}

#[test]
fn abandoned_job_waiting_for_blocking_pool_never_executes_and_releases_permits() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let scheduler =
            GitScheduler::new(SchedulerLimits { admitted: 1, ..Default::default() }).unwrap();
        let id = job("abandoned-blocking-pool-waiter");
        let executed = Arc::new(AtomicBool::new(false));
        let (release, waiting) = mpsc::channel();
        let (entered, started) = tokio::sync::oneshot::channel();
        let blocker = tokio::task::spawn_blocking(move || {
            entered.send(()).unwrap();
            waiting.recv_timeout(DEADLINE).unwrap();
        });
        started.await.unwrap();
        let runner = scheduler.clone();
        let pending_id = id.clone();
        let called = Arc::clone(&executed);
        let pending = tokio::spawn(async move {
            runner
                .run(GitOperationKind::Read, None, Some(pending_id), move |_| {
                    called.store(true, Ordering::SeqCst);
                    Ok(())
                })
                .await
        });
        tokio::time::timeout(DEADLINE, async {
            while scheduler.admitted_count() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        pending.abort();
        assert!(pending.await.is_err());
        release.send(()).unwrap();
        blocker.await.unwrap();
        tokio::time::timeout(DEADLINE, async {
            while scheduler.admitted_count() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!executed.load(Ordering::SeqCst));
        assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Cancelled { .. }));
        scheduler.run(GitOperationKind::Read, None, None, |_| Ok(())).await.unwrap();
        assert_eq!(scheduler.admitted_count(), 0);
    });
}

#[tokio::test]
async fn cancelling_running_blocking_read_discards_result_and_releases_permit_on_return() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, ..SchedulerLimits::default() }).unwrap();
    let id = job("cancel-running-blocking-read");
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let runner = scheduler.clone();
    let pending_id = id.clone();
    let pending = tokio::spawn(async move {
        runner
            .run(GitOperationKind::Read, None, Some(pending_id), move |_| {
                entered.send(()).unwrap();
                waiting.recv_timeout(DEADLINE).unwrap();
                Ok(())
            })
            .await
    });
    started.await.unwrap();
    let progress = scheduler
        .cancel(&JobCancelRequest {
            job: id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    assert!(matches!(progress.phase, JobPhase::Cancelled { .. }));
    assert_eq!(scheduler.admitted_count(), 1);
    release.send(()).unwrap();
    assert!(matches!(pending.await.unwrap(), Err(Error::JobCancelled { .. })));
    assert_eq!(scheduler.admitted_count(), 0);
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Cancelled { .. }));
}

#[tokio::test]
async fn superseding_executing_read_drops_its_result() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let first_id = JobId { query_key: "executing-superseded-read".to_owned(), sequence: 1 };
    let second_id = JobId { query_key: first_id.query_key.clone(), sequence: NEWER_SEQUENCE };
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let runner = scheduler.clone();
    let first = tokio::spawn(async move {
        runner
            .run(GitOperationKind::Read, None, Some(first_id), move |_| {
                entered.send(()).unwrap();
                waiting.recv_timeout(DEADLINE).unwrap();
                Ok("stale")
            })
            .await
    });
    started.await.unwrap();
    scheduler.run(GitOperationKind::Read, None, Some(second_id), |_| Ok("current")).await.unwrap();
    release.send(()).unwrap();
    assert!(
        matches!(first.await.unwrap(), Err(Error::JobCancelled { reason, .. }) if reason == "SupersededByNewerRequest")
    );
    assert_eq!(scheduler.admitted_count(), 0);
}
