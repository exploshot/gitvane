use std::future::{Future, poll_fn};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::task::Poll;
use std::time::Duration;

use shared_errors::Error;
use shared_types::{
    JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId, JobPhase,
};
use workspace_runtime::jobs::{
    GitOperationKind, GitScheduler, INTERACTIVE_READ_BUDGET, MutationInterruption,
    RUNNING_MUTATION_NOT_INTERRUPTIBLE, SchedulerLimits, issue_job_sequence, named_job,
    named_job_for_scope,
};

const DEADLINE: Duration = Duration::from_secs(10);
const SAFE_POINT_STOPPED: &str = "the resumable mutation stopped at a node boundary";
const SUPERSEDED_QUERY: &str = "gitvane:superseded-resumable";
const SHUTDOWN_QUERY: &str = "gitvane:shutdown-resumable";
const NEWER_SEQUENCE: u32 = 2;
const EVICTED_QUERY: &str = "gitvane:evicted-mutation";
const EVICTION_CAPACITY: usize = 1;
const MAX_QUERY_KEY_BYTES: usize = 256;
const SCOPED_QUERY: &str = "gitvane:scoped-job";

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
        Ok(progress) if matches!(progress.phase, JobPhase::Cancelled { .. })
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
async fn cancellation_before_registration_never_executes_or_takes_a_permit() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, ..SchedulerLimits::default() }).unwrap();
    let id = job("cancel-before-register");
    let progress = scheduler
        .cancel(&JobCancelRequest {
            job: id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    assert!(matches!(
        progress.phase,
        JobPhase::Cancelled { point: JobCancellationPoint::BeforeExecution, .. }
    ));
    let executed = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&executed);
    let result = scheduler
        .run(GitOperationKind::Read, None, Some(id.clone()), move |_| {
            observed.store(true, Ordering::Release);
            Ok(())
        })
        .await;
    assert!(matches!(result, Err(Error::JobCancelled { .. })));
    assert!(!executed.load(Ordering::Acquire));
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Cancelled { .. }));
    scheduler
        .run(GitOperationKind::Read, None, Some(job("permit-reuse")), |_| Ok(()))
        .await
        .unwrap();
}

#[tokio::test]
async fn evicted_mutation_and_transport_sequences_are_visible_refusals() {
    const STALE_MUTATION_SEQUENCE: &str = "Git mutation sequence is stale";
    let kinds = [
        GitOperationKind::Mutation,
        GitOperationKind::TransportMutation,
        GitOperationKind::BackgroundTransportMutation,
    ];
    let mut tested = 0;
    for kind in kinds {
        let scheduler = GitScheduler::new(SchedulerLimits {
            admitted: EVICTION_CAPACITY,
            records: EVICTION_CAPACITY,
            ..Default::default()
        })
        .unwrap();
        let previous = JobId { query_key: EVICTED_QUERY.to_owned(), sequence: NEWER_SEQUENCE };
        scheduler.run(kind, None, Some(previous.clone()), |_| Ok(())).await.unwrap();
        scheduler.run(kind, None, Some(job("eviction-occupant")), |_| Ok(())).await.unwrap();
        assert!(matches!(scheduler.poll(&previous), Err(Error::JobNotFound { .. })));
        let stale = JobId { query_key: EVICTED_QUERY.to_owned(), sequence: 1 };
        let refusal = scheduler.run(kind, None, Some(stale), |_| Ok(())).await;
        assert!(
            matches!(refusal, Err(Error::Validation { reason }) if reason == STALE_MUTATION_SEQUENCE)
        );
        tested += 1;
    }
    assert_eq!(tested, 3);
}

fn job(name: &str) -> JobId {
    JobId { query_key: name.to_owned(), sequence: 1 }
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
    let refused = scheduler
        .run(
            GitOperationKind::Read,
            None,
            Some(named_job("scheduler-test").expect("test job")),
            |_| Ok(()),
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, Error::Ipc { .. }));
    tokio::time::timeout(DEADLINE, tokio::task::yield_now()).await.unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, drain).await.unwrap().unwrap();
    active.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&mutation).unwrap().phase, JobPhase::Succeeded));
}

#[tokio::test]
async fn background_admission_reserves_capacity_for_interactive_work() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 2, records: 8, result_bytes: 1024 }).unwrap();
    let (first, first_started, release_first) = hold_read(
        scheduler.clone(),
        GitOperationKind::BackgroundRead,
        "background-a",
        "background-a",
    );
    tokio::time::timeout(DEADLINE, first_started).await.unwrap().unwrap();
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
    tokio::time::timeout(
        INTERACTIVE_READ_BUDGET,
        scheduler.run(
            GitOperationKind::Read,
            None,
            Some(named_job("scheduler-test").expect("test job")),
            |_| Ok(()),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    release_first.send(()).unwrap();
    first.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, waiting).await.unwrap().unwrap().unwrap();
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
                wait.recv_timeout(DEADLINE * 3)
                    .map_err(|error| Error::Ipc { detail: error.to_string() })?;
                Ok(())
            })
            .await
    });
    (handle, started, release)
}

async fn assert_pending<T: std::fmt::Debug>(future: std::pin::Pin<&mut impl Future<Output = T>>) {
    let mut future = future;
    poll_fn(|context| match future.as_mut().poll(context) {
        Poll::Pending => Poll::Ready(()),
        Poll::Ready(value) => panic!("expected Pending, got Ready({value:?})"),
    })
    .await;
}

#[tokio::test]
async fn exclusive_read_waits_for_a_mutation_on_the_same_repository_only() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (mutation, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Mutation, "a", "mutation-a");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let executed = Arc::new(AtomicBool::new(false));
    let called = Arc::clone(&executed);
    let exclusive_job = job("exclusive-a");
    let mut exclusive = Box::pin(scheduler.run(
        GitOperationKind::ExclusiveRead,
        Some(PathBuf::from("a")),
        Some(exclusive_job.clone()),
        move |_| {
            called.store(true, Ordering::SeqCst);
            Ok(())
        },
    ));
    assert_pending(exclusive.as_mut()).await;
    assert!(matches!(scheduler.poll(&exclusive_job).unwrap().phase, JobPhase::Queued));
    for (kind, repository, name) in [
        (GitOperationKind::ExclusiveRead, "b", "exclusive-b"),
        (GitOperationKind::Read, "a", "plain-a"),
    ] {
        tokio::time::timeout(
            DEADLINE,
            scheduler.run(kind, Some(PathBuf::from(repository)), Some(job(name)), |_| Ok(())),
        )
        .await
        .unwrap()
        .unwrap();
    }
    assert!(!executed.load(Ordering::SeqCst));
    release.send(()).unwrap();
    mutation.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, exclusive).await.unwrap().unwrap();
    assert!(executed.load(Ordering::SeqCst));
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

#[tokio::test]
async fn newer_mutation_does_not_silently_supersede_an_admitted_mutation() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (occupant, started, release) = hold_read(
        scheduler.clone(),
        GitOperationKind::Mutation,
        "queued-sequences",
        "queued-sequences-occupant",
    );
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let executions = Arc::new(AtomicUsize::new(0));
    let first = JobId { query_key: SUPERSEDED_QUERY.to_owned(), sequence: 1 };
    let first_executions = Arc::clone(&executions);
    let mut first_future = Box::pin(scheduler.run(
        GitOperationKind::Mutation,
        Some(PathBuf::from("queued-sequences")),
        Some(first.clone()),
        move |_| {
            first_executions.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    ));
    assert_pending(first_future.as_mut()).await;
    let second = JobId { query_key: SUPERSEDED_QUERY.to_owned(), sequence: NEWER_SEQUENCE };
    let second_executions = Arc::clone(&executions);
    let mut second_future = Box::pin(scheduler.run(
        GitOperationKind::Mutation,
        Some(PathBuf::from("queued-sequences")),
        Some(second.clone()),
        move |_| {
            second_executions.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    ));
    assert_pending(second_future.as_mut()).await;
    assert!(matches!(scheduler.poll(&first).unwrap().phase, JobPhase::Queued));
    assert!(matches!(scheduler.poll(&second).unwrap().phase, JobPhase::Queued));
    release.send(()).unwrap();
    occupant.await.unwrap().unwrap();
    let (first_result, second_result) = tokio::join!(first_future, second_future);
    first_result.unwrap();
    second_result.unwrap();
    assert_eq!(executions.load(Ordering::SeqCst), 2);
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
async fn retained_newer_read_supersedes_an_older_sequence() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        ..Default::default()
    })
    .unwrap();
    let previous =
        JobId { query_key: EVICTED_QUERY.to_owned(), sequence: issue_job_sequence().unwrap() };
    scheduler.run(GitOperationKind::Read, None, Some(previous.clone()), |_| Ok(())).await.unwrap();

    let marked =
        JobId { query_key: EVICTED_QUERY.to_owned(), sequence: issue_job_sequence().unwrap() };
    assert!(marked.sequence > previous.sequence);
    scheduler.run(GitOperationKind::Read, None, Some(marked.clone()), |_| Ok(())).await.unwrap();
    assert!(matches!(scheduler.poll(&previous), Err(Error::JobNotFound { .. })));
    assert!(matches!(
        scheduler.run(GitOperationKind::Read, None, Some(previous), |_| Ok(())).await,
        Err(Error::JobCancelled {
            cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
            ..
        })
    ));

    let repository = PathBuf::from("/repository/owner");
    let maximum_query_key = "k".repeat(MAX_QUERY_KEY_BYTES);
    let scoped = JobId { query_key: maximum_query_key, sequence: issue_job_sequence().unwrap() };
    scheduler
        .run(GitOperationKind::Read, Some(repository), Some(scoped.clone()), |_| Ok(()))
        .await
        .unwrap();
    assert!(matches!(scheduler.poll(&scoped).unwrap().phase, JobPhase::Succeeded));
}

#[tokio::test]
async fn persistent_backend_sequence_is_seeded_from_app_data_ledger() {
    const SESSION_ENV: &str = "GITVANE_TEST_JOB_SEQUENCE_SESSION";
    const OPERATION: &str = "repository-identity";
    const REPOSITORY: &str = "/repo";
    const PRIOR_READS: usize = 3;
    if let Ok(session) = std::env::var(SESSION_ENV) {
        let app_data_dir = workspace_runtime::app_data::app_data_dir().unwrap();
        let scheduler =
            GitScheduler::new_persistent(SchedulerLimits::default(), &app_data_dir).unwrap();
        if session == "second" {
            let unissued = JobId { query_key: "unissued-sequence".to_owned(), sequence: u32::MAX };
            assert!(matches!(
                scheduler
                    .run(
                        GitOperationKind::Read,
                        Some(PathBuf::from(REPOSITORY)),
                        Some(unissued),
                        |_| Ok(())
                    )
                    .await,
                Err(Error::Validation { .. })
            ));
            assert!(issue_job_sequence().unwrap() < u32::MAX);
            let prior = std::fs::read_to_string(app_data_dir.join("prior-sequence"))
                .unwrap()
                .parse::<u32>()
                .unwrap();
            let key = named_job_for_scope(&format!("{OPERATION}:0"), Path::new(REPOSITORY))
                .unwrap()
                .query_key;
            let stale = JobId { query_key: key, sequence: prior };
            assert!(matches!(
                scheduler
                    .run(
                        GitOperationKind::Mutation,
                        Some(PathBuf::from(REPOSITORY)),
                        Some(stale),
                        |_| Ok(())
                    )
                    .await,
                Err(Error::Validation { .. })
            ));
        }
        let reads = if session == "first" { PRIOR_READS } else { 1 };
        let mut latest = 0;
        for index in 0..reads {
            let job = named_job_for_scope(&format!("{OPERATION}:{index}"), Path::new(REPOSITORY))
                .unwrap();
            if session == "first" && index == 0 {
                std::fs::write(app_data_dir.join("prior-sequence"), job.sequence.to_string())
                    .unwrap();
            }
            assert!(job.sequence > latest);
            scheduler
                .run(
                    GitOperationKind::Read,
                    Some(PathBuf::from(REPOSITORY)),
                    Some(job.clone()),
                    |_| Ok(()),
                )
                .await
                .unwrap();
            latest = job.sequence;
        }
        if session == "first" {
            let unsubmitted = named_job_for_scope("unsubmitted", Path::new(REPOSITORY)).unwrap();
            assert!(unsubmitted.sequence > latest);
            latest = unsubmitted.sequence;
        }
        std::fs::write(app_data_dir.join(session), latest.to_string()).unwrap();
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let mut issued = Vec::new();
    for session in ["first", "second"] {
        let result = std::process::Command::new(&executable)
            .args(["--exact", "jobs::persistent_backend_sequence_is_seeded_from_app_data_ledger"])
            .env(workspace_runtime::app_data::DATA_DIR_ENV_VAR, directory.path())
            .env(SESSION_ENV, session)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        issued.push(
            std::fs::read_to_string(directory.path().join(session))
                .unwrap()
                .parse::<u32>()
                .unwrap(),
        );
    }
    assert!(issued[0] >= PRIOR_READS as u32);
    assert!(issued[1] > issued[0]);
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
    release.send(()).unwrap();
    assert!(matches!(pending.await.unwrap(), Err(Error::JobCancelled { .. })));
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Cancelled { .. }));
    scheduler
        .run(GitOperationKind::Read, None, Some(job("permit-reuse")), |_| Ok(()))
        .await
        .unwrap();
}

#[tokio::test]
async fn cancelling_a_joined_read_detaches_only_that_submitter() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let first_id = job("shared-cancel-first");
    let alias_id = JobId { query_key: first_id.query_key.clone(), sequence: NEWER_SEQUENCE };
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let runner = scheduler.clone();
    let original_id = first_id.clone();
    let first = tokio::spawn(async move {
        runner
            .run(GitOperationKind::Read, None, Some(original_id), move |_| {
                entered.send(()).unwrap();
                waiting.recv_timeout(DEADLINE).unwrap();
                Ok("shared")
            })
            .await
    });
    started.await.unwrap();
    let runner = scheduler.clone();
    let joined_id = alias_id.clone();
    let joined = tokio::spawn(async move {
        runner.run(GitOperationKind::Read, None, Some(joined_id), |_| Ok("duplicate")).await
    });
    tokio::time::timeout(DEADLINE, async {
        while scheduler.poll(&alias_id).is_err() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(scheduler.poll(&alias_id).unwrap().phase, JobPhase::Running);
    assert!(matches!(
        scheduler
            .cancel(&JobCancelRequest {
                job: alias_id.clone(),
                reason: JobCancellationReason::RequestedByUser,
            })
            .unwrap()
            .phase,
        JobPhase::Cancelled { .. }
    ));
    assert!(matches!(scheduler.poll(&alias_id).unwrap().phase, JobPhase::Cancelled { .. }));
    assert_eq!(scheduler.poll(&first_id).unwrap().phase, JobPhase::Running);
    assert!(matches!(joined.await.unwrap(), Err(Error::JobCancelled { .. })));
    release.send(()).unwrap();
    assert_eq!(first.await.unwrap().unwrap(), "shared");
    assert_eq!(scheduler.poll(&first_id).unwrap().phase, JobPhase::Succeeded);
}

#[tokio::test]
async fn joined_running_read_survives_original_waiter_drop() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let original_id = job("shared-running-drop");
    let alias_id = JobId { query_key: original_id.query_key.clone(), sequence: NEWER_SEQUENCE };
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let runner = scheduler.clone();
    let id = original_id.clone();
    let original = tokio::spawn(async move {
        runner
            .run(GitOperationKind::Read, None, Some(id), move |_| {
                entered.send(()).unwrap();
                waiting.recv_timeout(DEADLINE).unwrap();
                Ok("shared")
            })
            .await
    });
    started.await.unwrap();
    let runner = scheduler.clone();
    let id = alias_id.clone();
    let joined = tokio::spawn(async move {
        runner.run(GitOperationKind::Read, None, Some(id), |_| Ok("duplicate")).await
    });
    tokio::time::timeout(DEADLINE, async {
        while scheduler.poll(&alias_id).is_err() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    original.abort();
    assert!(original.await.unwrap_err().is_cancelled());
    assert_eq!(scheduler.poll(&alias_id).unwrap().phase, JobPhase::Running);
    release.send(()).unwrap();
    assert_eq!(joined.await.unwrap().unwrap(), "shared");
}

const DECLARED_BOUND_LIMIT_BYTES: usize = 1024;
const DECLARED_BOUND_OVERSIZED_PAYLOAD: usize = 4096;

async fn run_declaring_bound(declared: usize) -> Result<Vec<u8>, Error> {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 1,
        records: 8,
        result_bytes: DECLARED_BOUND_LIMIT_BYTES,
    })
    .unwrap();
    scheduler
        .run(
            GitOperationKind::Read,
            None,
            Some(named_job("scheduler-test").expect("test job")),
            move |context| {
                context.declare_result_bound(declared);
                Ok(vec![0_u8; DECLARED_BOUND_OVERSIZED_PAYLOAD])
            },
        )
        .await
}

#[tokio::test]
async fn an_undeclared_oversized_result_fails_the_serialization_check() {
    let outcome = run_declaring_bound(0).await;
    assert!(
        matches!(
            outcome,
            Err(Error::OutputLimitExceeded { limit: DECLARED_BOUND_LIMIT_BYTES, .. })
        ),
        "{outcome:?}"
    );
}
