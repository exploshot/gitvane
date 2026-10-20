use serde::ser::{Serialize, Serializer};
use std::future::{Future, poll_fn};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use shared_errors::Error;
use shared_types::{
    JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId, JobPhase,
};
use workspace_runtime::jobs::{
    BACKGROUND_STARVATION_LIMIT, GitOperationKind, GitScheduler, INTERACTIVE_READ_BUDGET, JobLane,
    MutationInterruption, RUNNING_MUTATION_NOT_INTERRUPTIBLE, SchedulerLimits, issue_job_sequence,
    named_job, named_job_for_request, named_job_for_scope,
};

#[tokio::test]
async fn scheduler_rejects_missing_and_reserved_job_identities() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let missing = scheduler.run(GitOperationKind::Read, None, None, |_| Ok(())).await;
    assert!(matches!(missing, Err(Error::Validation { .. })));
    let reserved = JobId { query_key: "gitvane:anonymous".to_owned(), sequence: 1 };
    let rejected = scheduler.run(GitOperationKind::Read, None, Some(reserved), |_| Ok(())).await;
    assert!(matches!(rejected, Err(Error::Validation { .. })));
}

#[test]
fn request_job_keys_separate_operations_repositories_and_parameters() {
    let owner = Path::new("/repository/owner");
    let other = Path::new("/repository/other");
    let request = serde_json::json!({ "target": "working" });
    let changed = serde_json::json!({ "target": "staged" });
    let first = named_job_for_request("get_diff", owner, &request).unwrap();
    let repeated = named_job_for_request("get_diff", owner, &request).unwrap();
    let operation = named_job_for_request("get_repository_status", owner, &request).unwrap();
    let repository = named_job_for_request("get_diff", other, &request).unwrap();
    let parameters = named_job_for_request("get_diff", owner, &changed).unwrap();
    assert_eq!(first.query_key, repeated.query_key);
    assert_ne!(first.query_key, operation.query_key);
    assert_ne!(first.query_key, repository.query_key);
    assert_ne!(first.query_key, parameters.query_key);
}

#[tokio::test]
async fn matching_reads_on_different_lanes_do_not_join() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 2, ..SchedulerLimits::default() }).unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let occupant_scheduler = scheduler.clone();
    let occupant = tokio::spawn(async move {
        occupant_scheduler
            .run_read_in_lane(
                GitOperationKind::Read,
                JobLane::Background,
                None,
                Some(named_job("lane-occupant").unwrap()),
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    started.await.unwrap();
    let background_id = named_job("lane-matched-read").unwrap();
    let interactive_id = named_job("lane-matched-read").unwrap();
    let queued_id = background_id.clone();
    let queued_scheduler = scheduler.clone();
    let queued = tokio::spawn(async move {
        queued_scheduler
            .run_read_in_lane(
                GitOperationKind::Read,
                JobLane::Background,
                None,
                Some(background_id),
                |_| Ok("background"),
            )
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&queued_id), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let result = tokio::time::timeout(
        INTERACTIVE_READ_BUDGET,
        scheduler.run_read_in_lane(
            GitOperationKind::Read,
            JobLane::Interactive,
            None,
            Some(interactive_id),
            |_| Ok("interactive"),
        ),
    )
    .await
    .expect("interactive read must not join queued background work")
    .unwrap();
    assert_eq!(result, "interactive");
    release.send(()).unwrap();
    assert_eq!(occupant.await.unwrap().unwrap(), ());
    assert_eq!(queued.await.unwrap().unwrap(), "background");
}

#[test]
fn background_kinds_and_named_identities_have_explicit_contracts() {
    let cases = [
        ("review-repository-analysis", GitOperationKind::BackgroundRead),
        ("history-index", GitOperationKind::BackgroundRead),
        ("review-commit-fetch", GitOperationKind::BackgroundTransportMutation),
    ];
    let population = cases.iter().count();
    assert!(population >= 2);
    for (name, kind) in cases {
        let job = named_job(name).unwrap();
        assert_eq!(job.query_key, format!("gitvane:{name}"));
        assert!(job.sequence > 0);
        assert_eq!(kind.lane(), JobLane::Background);
    }
}

#[tokio::test]
async fn repeated_scoped_submissions_join_queued_scheduler_work() {
    const OPERATION: &str = "get_diff";
    const OTHER_OPERATION: &str = "get_repository_status";
    const REPOSITORY: &str = "/repository/owner";
    const OTHER_REPOSITORY: &str = "/repository/other";
    let repository = Path::new(REPOSITORY);
    let first = named_job_for_scope(OPERATION, repository).unwrap();
    let repeated = named_job_for_scope(OPERATION, repository).unwrap();
    let other_operation = named_job_for_scope(OTHER_OPERATION, repository).unwrap();
    let other_repository = named_job_for_scope(OPERATION, Path::new(OTHER_REPOSITORY)).unwrap();
    assert_eq!(first.query_key, repeated.query_key);
    assert!(first.sequence < repeated.sequence);
    assert_ne!(first.query_key, other_operation.query_key);
    assert_ne!(first.query_key, other_repository.query_key);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (held, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, REPOSITORY, "scoped-occupant");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let first_id = first.clone();
    let repeated_id = repeated.clone();
    let executions = Arc::new(AtomicUsize::new(0));
    let queued_scheduler = scheduler.clone();
    let first_executions = Arc::clone(&executions);
    let queued = tokio::spawn(async move {
        queued_scheduler
            .run(
                GitOperationKind::Read,
                Some(PathBuf::from(REPOSITORY)),
                Some(first.clone()),
                move |_| {
                    first_executions.fetch_add(1, Ordering::SeqCst);
                    Ok("shared")
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&first_id), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    let replacement_scheduler = scheduler.clone();
    let replacement_executions = Arc::clone(&executions);
    let replacement = tokio::spawn(async move {
        replacement_scheduler
            .run(
                GitOperationKind::Read,
                Some(PathBuf::from(REPOSITORY)),
                Some(repeated),
                move |_| {
                    replacement_executions.fetch_add(1, Ordering::SeqCst);
                    Ok("replacement")
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&repeated_id), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert_eq!(queued.await.unwrap().unwrap(), "shared");
    assert_eq!(replacement.await.unwrap().unwrap(), "shared");
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert_eq!(scheduler.poll(&first_id).unwrap().phase, JobPhase::Succeeded);
    assert_eq!(scheduler.poll(&repeated_id).unwrap().phase, JobPhase::Succeeded);
    assert_eq!(scheduler.submitted_job_count(), 3);
}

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
const MAX_QUERY_KEY_BYTES: usize = 256;
const PREVIOUS_LEDGER_MARK_CAPACITY: usize = 65_536;
const DISTINCT_QUERY_PREFIX: &str = "gitvane:distinct-sequence-";
const SCOPED_QUERY: &str = "gitvane:scoped-job";
const OPEN_REPOSITORY_POPULATION: usize = 129;
const OPEN_REPOSITORY_ADMISSION_CAPACITY: usize = 1;
const OPEN_REPOSITORY_DEADLINE: Duration = Duration::from_secs(30);
const OPEN_REPOSITORY_REMOTE_URL: &str = "https://example.test/repository";
const BOUNDED_LANE_WAITERS: usize = 4;
const MIXED_RECORD_CAPACITY: usize = 3;
const MIXED_QUEUED_READS: usize = MIXED_RECORD_CAPACITY - 1;
const FIFO_RECORD_CAPACITY: usize = 5;
const REFRESH_EXCLUSION_STRESS_CASES: usize = 16;

#[derive(Debug, Clone)]
struct PanickingResult;

impl Serialize for PanickingResult {
    fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        panic!("result serialization failed")
    }
}

#[tokio::test]
async fn result_serialization_panic_finishes_the_job_with_a_typed_error() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let id = job("serialization-panic");
    let error = scheduler
        .run(GitOperationKind::Read, None, Some(id.clone()), |_| Ok(PanickingResult))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Ipc { .. }));
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Failed { .. }));
    assert_eq!(scheduler.admitted_count(), 0);
}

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
async fn execution_slot_waiters_count_toward_the_registered_job_bound() {
    let lane_capacity = GitScheduler::new(Default::default()).unwrap().interactive_read_capacity();
    let record_capacity = lane_capacity + BOUNDED_LANE_WAITERS;
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: lane_capacity,
        records: record_capacity,
        result_bytes: SchedulerLimits::default().result_bytes,
    })
    .unwrap();
    let mut holders = Vec::new();
    for index in 0..lane_capacity {
        let repository = format!("/repository/{index}");
        let (held, started, release) = hold_read(
            scheduler.clone(),
            GitOperationKind::Read,
            &repository,
            &format!("bound-held-{index}"),
        );
        tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
        holders.push((held, release));
    }
    assert_eq!(holders.len(), lane_capacity);
    let mut waiters = Vec::new();
    for index in 0..BOUNDED_LANE_WAITERS {
        let id = job(&format!("bound-waiter-{index}"));
        let pending = scheduler.clone();
        let waiter_id = id.clone();
        waiters.push(tokio::spawn(async move {
            pending
                .run(
                    GitOperationKind::Read,
                    Some(PathBuf::from("/repository")),
                    Some(waiter_id),
                    |_| Ok(()),
                )
                .await
        }));
        tokio::time::timeout(DEADLINE, async {
            while !matches!(scheduler.poll(&id), Ok(progress) if progress.phase == JobPhase::Queued)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    assert_eq!(waiters.len() + holders.len(), record_capacity);
    let rejected = scheduler
        .run(
            GitOperationKind::Read,
            Some(PathBuf::from("/repository")),
            Some(job("bound-rejected")),
            |_| Ok(()),
        )
        .await;
    assert!(matches!(rejected, Err(Error::SchedulerSaturated { queued, capacity })
        if queued as usize == record_capacity && capacity as usize == record_capacity));
    for (_, release) in &holders {
        release.send(()).unwrap();
    }
    for (held, _) in holders {
        held.await.unwrap().unwrap();
    }
    for waiter in waiters {
        waiter.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn diff_file_list_registers_when_background_records_cannot_be_evicted() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 1,
        records: MIXED_RECORD_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let (holder, started, release_holder) = hold_read(
        scheduler.clone(),
        GitOperationKind::BackgroundRead,
        "mixed-records",
        "mixed-records-holder",
    );
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let mut queued_background = Vec::new();
    for index in 0..MIXED_QUEUED_READS {
        let id = job(&format!("mixed-records-waiter-{index}"));
        let mut waiting = Box::pin(scheduler.run(
            GitOperationKind::BackgroundRead,
            Some(PathBuf::from("mixed-records")),
            Some(id.clone()),
            |_| Ok(()),
        ));
        assert_pending(waiting.as_mut()).await;
        queued_background.push((id, waiting));
    }
    let queued_population = queued_background
        .iter()
        .filter(|(id, _)| {
            matches!(scheduler.poll(id), Ok(progress) if progress.phase == JobPhase::Queued)
        })
        .count();
    assert_eq!(queued_population, MIXED_QUEUED_READS);
    let file_id = job("mixed-records-file-list");
    let (release_file, wait_file) = mpsc::channel();
    let mut file_list = Box::pin(scheduler.run(
        GitOperationKind::DiffFiles,
        Some(PathBuf::from("mixed-records")),
        Some(file_id.clone()),
        move |_| {
            wait_file.recv_timeout(DEADLINE).unwrap();
            Ok(())
        },
    ));
    assert_pending(file_list.as_mut()).await;
    let file_was_registered = scheduler.poll(&file_id).is_ok();
    let submitted_before_release = scheduler.submitted_job_count();
    release_file.send(()).unwrap();
    tokio::time::timeout(DEADLINE, file_list).await.unwrap().unwrap();
    assert!(!holder.is_finished());
    release_holder.send(()).unwrap();
    holder.await.unwrap().unwrap();
    for (_, waiting) in queued_background {
        tokio::time::timeout(DEADLINE, waiting).await.unwrap().unwrap();
    }
    assert_eq!(submitted_before_release, MIXED_RECORD_CAPACITY + 1);
    assert!(file_was_registered);
}

#[tokio::test]
async fn cancellation_before_registration_never_executes_or_takes_a_permit() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
    assert_eq!(scheduler.admitted_count(), 0);
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Cancelled { .. }));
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

    let limits = SchedulerLimits::default();
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: OPEN_REPOSITORY_ADMISSION_CAPACITY,
        records: limits.records,
        result_bytes: limits.result_bytes,
    })
    .unwrap();
    let capacity = OPEN_REPOSITORY_ADMISSION_CAPACITY;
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
            tokio::time::timeout(OPEN_REPOSITORY_DEADLINE, read).await.unwrap().unwrap().unwrap();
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
async fn stale_mutation_and_transport_sequences_are_visible_refusals() {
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
        scheduler.run(kind, None, Some(previous), |_| Ok(())).await.unwrap();
        let stale = JobId { query_key: EVICTED_QUERY.to_owned(), sequence: 1 };
        let refusal = scheduler.run(kind, None, Some(stale), |_| Ok(())).await;
        assert!(
            matches!(refusal, Err(Error::Validation { reason }) if reason == STALE_MUTATION_SEQUENCE)
        );
        tested += 1;
    }
    assert_eq!(tested, 3);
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
        Err(Error::JobCancelled {
            cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
            ..
        })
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
    assert!(matches!(
        replay,
        Err(Error::JobCancelled {
            cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
            ..
        })
    ));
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
        let read = scheduler.run(
            GitOperationKind::Read,
            None,
            Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
            |_| Ok(()),
        );
        let heavy = scheduler.run(
            GitOperationKind::HeavyRead,
            None,
            Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
            |_| Ok(()),
        );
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
    let mut operation = Box::pin(scheduler.run(
        GitOperationKind::Read,
        None,
        Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
        move |_| {
            operation_called.store(true, Ordering::SeqCst);
            Ok(())
        },
    ));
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

fn repository_concurrency(scheduler: &GitScheduler, kind: GitOperationKind) -> usize {
    match kind {
        GitOperationKind::IndexedRead => scheduler.indexed_read_capacity(),
        GitOperationKind::BackgroundRead => scheduler.background_read_capacity(),
        _ => 1,
    }
}

async fn assert_queued_cancellation(kind: GitOperationKind) {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let concurrency = repository_concurrency(&scheduler, kind);
    assert!(concurrency >= 1);
    let mut releases = Vec::with_capacity(concurrency);
    let mut holders = Vec::with_capacity(concurrency);
    for index in 0..concurrency {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, wait) = mpsc::channel::<()>();
        let held_scheduler = scheduler.clone();
        let held_id = job(&format!("held-{index}"));
        let held_job = held_id.clone();
        holders.push((
            held_id,
            tokio::spawn(async move {
                held_scheduler
                    .run(kind, Some(PathBuf::from("repo")), Some(held_job), move |_| {
                        entered.send(()).unwrap();
                        wait.recv_timeout(DEADLINE).unwrap();
                        Ok(())
                    })
                    .await
            }),
        ));
        tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
        releases.push(release);
    }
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
    for release in &releases {
        release.send(()).unwrap();
    }
    assert_eq!(holders.len(), concurrency);
    for (held_id, held) in holders {
        held.await.unwrap().unwrap();
        assert!(matches!(scheduler.poll(&held_id).unwrap().phase, JobPhase::Succeeded));
    }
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
            Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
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
        scheduler.run(
            GitOperationKind::Read,
            None,
            Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
            |_| Ok(17_u32),
        ),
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
async fn indexed_reads_keep_a_separate_admission_from_ordinary_reads() {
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
            .run(
                GitOperationKind::Read,
                None,
                Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE * 3).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let executed = Arc::clone(&called);
    let waiting_scheduler = scheduler.clone();
    let indexed = tokio::spawn(async move {
        waiting_scheduler
            .run(
                GitOperationKind::IndexedRead,
                None,
                Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
                move |_| {
                    executed.store(true, Ordering::SeqCst);
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, indexed).await.unwrap().unwrap().unwrap();
    assert!(called.load(Ordering::SeqCst));
    assert!(!held.is_finished());
    assert_eq!(scheduler.admitted_count(), 1);
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert_eq!(scheduler.admitted_count(), 0);
}

#[tokio::test]
async fn admission_waiters_preserve_fifo_within_each_lane() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 1,
        records: FIFO_RECORD_CAPACITY,
        result_bytes: 1024,
    })
    .unwrap();
    let (held_interactive, started, release_interactive) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "priority", "priority-held");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let (held_background, started, release_background) = hold_read(
        scheduler.clone(),
        GitOperationKind::BackgroundRead,
        "priority-background",
        "priority-background-held",
    );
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
    release_interactive.send(()).unwrap();
    release_background.send(()).unwrap();
    held_interactive.await.unwrap().unwrap();
    held_background.await.unwrap().unwrap();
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

#[tokio::test(start_paused = true)]
async fn background_admission_progresses_during_a_steady_interactive_stream() {
    const STREAM_JOBS: usize = 64;
    const MIN_INTERACTIVE_WAITERS: usize = 2;
    const ADMISSION_POLL_INTERVAL: Duration = Duration::from_millis(10);
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, records: 128, result_bytes: 1024 })
            .unwrap();
    let (started, entered) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run_read_async(job("interactive-held"), move |_| async move {
                started.send(()).unwrap();
                released.await.unwrap();
                Ok(())
            })
            .await
    });
    entered.await.unwrap();
    let (background_holder_started, background_holder_entered) = tokio::sync::oneshot::channel();
    let (release_background_holder, background_holder_released) = tokio::sync::oneshot::channel();
    let background_holder_scheduler = scheduler.clone();
    let background_holder = tokio::spawn(async move {
        background_holder_scheduler
            .run_background_async(job("background-held"), move |_| async move {
                background_holder_started.send(()).unwrap();
                background_holder_released.await.unwrap();
                Ok(())
            })
            .await
    });
    background_holder_entered.await.unwrap();
    assert_eq!(scheduler.admitted_count(), 2);
    let interactive_admissions = Arc::new(AtomicUsize::new(0));
    let interactive_releases = Arc::new(tokio::sync::Semaphore::new(0));
    let (interactive_events, mut interactive_event_stream) = tokio::sync::mpsc::unbounded_channel();
    let mut stream = Vec::new();
    let mut stream_ids = Vec::new();
    for index in 0..STREAM_JOBS {
        let name = format!("interactive-stream-{index}");
        let id = job(&name);
        stream_ids.push(id.clone());
        let stream_scheduler = scheduler.clone();
        let admissions = Arc::clone(&interactive_admissions);
        let releases = Arc::clone(&interactive_releases);
        let events = interactive_events.clone();
        stream.push(tokio::spawn(async move {
            stream_scheduler
                .run_read_async(id, move |_| async move {
                    let admitted = admissions.fetch_add(1, Ordering::SeqCst) + 1;
                    events.send(admitted).unwrap();
                    releases.acquire().await.unwrap().forget();
                    Ok(())
                })
                .await
        }));
    }
    drop(interactive_events);
    assert!(stream_ids.len() > scheduler.interactive_read_capacity() + BACKGROUND_STARVATION_LIMIT);
    tokio::time::timeout(DEADLINE, async {
        while !stream_ids.iter().all(
            |id| matches!(scheduler.poll(id), Ok(progress) if progress.phase == JobPhase::Queued),
        ) || stream_ids
            .iter()
            .filter(|id| matches!(scheduler.waiting_for_admission(id), Ok(true)))
            .count()
            < MIN_INTERACTIVE_WAITERS
        {
            tokio::time::sleep(ADMISSION_POLL_INTERVAL).await;
        }
    })
    .await
    .unwrap();
    let background_id = job("background-stream-waiter");
    let queued_id = background_id.clone();
    let background_scheduler = scheduler.clone();
    let admissions = Arc::clone(&interactive_admissions);
    let (admitted, admission_event) = tokio::sync::oneshot::channel();
    let background = tokio::spawn(async move {
        background_scheduler
            .run_background_async(queued_id, move |_| async move {
                admitted.send(admissions.load(Ordering::SeqCst)).unwrap();
                Ok(())
            })
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&background_id), Ok(progress) if progress.phase == JobPhase::Queued)
        {
            tokio::time::sleep(ADMISSION_POLL_INTERVAL).await;
        }
    })
    .await
    .unwrap();
    release_background_holder.send(()).unwrap();
    background_holder.await.unwrap().unwrap();
    assert_eq!(scheduler.admitted_count(), 1);
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.waiting_for_admission(&background_id), Ok(true)) {
            tokio::time::sleep(ADMISSION_POLL_INTERVAL).await;
        }
    })
    .await
    .unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    for expected in 1..=BACKGROUND_STARVATION_LIMIT {
        tokio::time::timeout(DEADLINE, async {
            while stream_ids
                .iter()
                .filter(|id| matches!(scheduler.waiting_for_admission(id), Ok(true)))
                .count()
                < MIN_INTERACTIVE_WAITERS
            {
                tokio::time::sleep(ADMISSION_POLL_INTERVAL).await;
            }
        })
        .await
        .unwrap();
        if expected > 1 {
            interactive_releases.add_permits(1);
        }
        let admitted =
            tokio::time::timeout(DEADLINE, interactive_event_stream.recv()).await.unwrap().unwrap();
        assert_eq!(admitted, expected);
    }
    let admitted_after = tokio::time::timeout(DEADLINE, admission_event).await.unwrap().unwrap();
    assert!((1..=BACKGROUND_STARVATION_LIMIT).contains(&admitted_after));
    assert!(admitted_after < STREAM_JOBS);
    assert!(stream_ids.iter().any(|id| matches!(scheduler.waiting_for_admission(id), Ok(true))));
    background.await.unwrap().unwrap();
    interactive_releases.add_permits(STREAM_JOBS);
    tokio::time::timeout(DEADLINE, async {
        for runner in stream {
            runner.await.unwrap().unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(scheduler.admitted_count(), 0);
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
    let (background_holder, background_started, background_release) = hold_read(
        scheduler.clone(),
        GitOperationKind::BackgroundRead,
        "fairness-background-holder",
        "fairness-background-holder",
    );
    tokio::time::timeout(DEADLINE, background_started).await.unwrap().unwrap();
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
    for pending in interactive {
        pending.await.unwrap().unwrap();
    }
    let admissions: Vec<_> = std::iter::once(first).chain(observed.try_iter()).collect();
    assert_eq!(admissions.len(), INTERACTIVE_BACKLOG);
    assert!(admissions.iter().all(|name| *name == "interactive"));
    assert!(
        matches!(scheduler.poll(&background_id), Ok(progress) if progress.phase == JobPhase::Queued)
    );
    background_release.send(()).unwrap();
    background_holder.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, background).await.unwrap().unwrap().unwrap();
    assert_eq!(observed.recv_timeout(DEADLINE).unwrap(), "background");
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
            Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
            |_| Ok(()),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(scheduler.admitted_count(), 1);
    release_first.send(()).unwrap();
    first.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, waiting).await.unwrap().unwrap().unwrap();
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
                wait.recv_timeout(DEADLINE * 3)
                    .map_err(|error| Error::Ipc { detail: error.to_string() })?;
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

async fn assert_pending<T: std::fmt::Debug>(future: std::pin::Pin<&mut impl Future<Output = T>>) {
    let mut future = future;
    poll_fn(|context| match future.as_mut().poll(context) {
        Poll::Pending => Poll::Ready(()),
        Poll::Ready(value) => panic!("expected Pending, got Ready({value:?})"),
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
            scheduler.run(
                kind,
                Some(PathBuf::from("b")),
                Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
                |_| Ok(7),
            ),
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
        scheduler.run(
            GitOperationKind::HeavyRead,
            Some(PathBuf::from("a")),
            Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
            |_| Ok(()),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    tokio::time::timeout(
        DEADLINE,
        scheduler.run(
            GitOperationKind::HeavyRead,
            Some(PathBuf::from("c")),
            Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
            |_| Ok(()),
        ),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn refresh_keeps_mutation_exclusion_without_reserving_global_reads_while_queued() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    for index in 0..REFRESH_EXCLUSION_STRESS_CASES {
        let (mutation, started, release) = hold_read(
            scheduler.clone(),
            GitOperationKind::Mutation,
            "a",
            &format!("mutation-a-{index}"),
        );
        tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
        let held_admitted = scheduler.admitted_count();
        assert!(held_admitted > 0);
        let refreshed = Arc::new(AtomicBool::new(false));
        let called = Arc::clone(&refreshed);
        let refresh_job = job(&format!("refresh-a-{index}"));
        let mut refresh = Box::pin(scheduler.run(
            GitOperationKind::Refresh,
            Some(PathBuf::from("a")),
            Some(refresh_job.clone()),
            move |_| {
                called.store(true, Ordering::SeqCst);
                Ok(())
            },
        ));
        assert_pending(refresh.as_mut()).await;
        assert_eq!(scheduler.admitted_count(), held_admitted);
        assert!(matches!(scheduler.poll(&refresh_job).unwrap().phase, JobPhase::Queued));
        assert!(!refreshed.load(Ordering::SeqCst));
        tokio::time::timeout(
            DEADLINE,
            scheduler.run(
                GitOperationKind::Read,
                Some(PathBuf::from("b")),
                Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
                |_| Ok(()),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(scheduler.admitted_count(), held_admitted);
        assert!(!refreshed.load(Ordering::SeqCst));
        release.send(()).unwrap();
        mutation.await.unwrap().unwrap();
        tokio::time::timeout(DEADLINE, refresh).await.unwrap().unwrap();
        assert!(refreshed.load(Ordering::SeqCst));
    }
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
        Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
        |_| -> Result<(), Error> { panic!("shutdown repository waiter executed") },
    ));
    let mut third = Box::pin(scheduler.run(
        GitOperationKind::HeavyRead,
        Some(PathBuf::from("c")),
        Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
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
        .run(
            GitOperationKind::Mutation,
            Some(PathBuf::from("opaque")),
            Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
            move |context| {
                report.send(context.complete_safe_point_cancellation().unwrap_err()).unwrap();
                Ok(())
            },
        )
        .await
        .unwrap();
    let refused = refusals.recv_timeout(DEADLINE).unwrap();
    assert!(matches!(refused, Error::Validation { .. }), "found {refused:?}");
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
async fn per_key_ledger_rejects_a_non_increasing_read_sequence() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: EVICTION_CAPACITY,
        records: EVICTION_CAPACITY,
        ..Default::default()
    })
    .unwrap();
    let previous =
        JobId { query_key: EVICTED_QUERY.to_owned(), sequence: issue_job_sequence().unwrap() };
    scheduler.run(GitOperationKind::Read, None, Some(previous.clone()), |_| Ok(())).await.unwrap();
    assert_eq!(scheduler.retained_sequence_count().unwrap(), 1);

    let marked =
        JobId { query_key: EVICTED_QUERY.to_owned(), sequence: issue_job_sequence().unwrap() };
    assert!(marked.sequence > previous.sequence);
    scheduler.run(GitOperationKind::Read, None, Some(marked.clone()), |_| Ok(())).await.unwrap();
    assert_eq!(scheduler.retained_sequence_count().unwrap(), 1);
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
    const SESSION_ENV: &str = "NGG2009_JOB_SEQUENCE_SESSION";
    const OPERATION: &str = "repository-identity";
    const REPOSITORY: &str = "/repo";
    const PRIOR_READS: usize = 3;
    if let Ok(session) = std::env::var(SESSION_ENV) {
        let app_data_dir = workspace_runtime::app_data::app_data_dir().unwrap();
        let scheduler =
            GitScheduler::new_persistent(SchedulerLimits::default(), &app_data_dir).unwrap();
        let reads = if session == "first" { PRIOR_READS } else { 1 };
        let mut latest = 0;
        for _ in 0..reads {
            let job = named_job_for_scope(OPERATION, Path::new(REPOSITORY)).unwrap();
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
async fn queued_interactive_read_precedes_background_stream_with_one_permit() {
    use workspace_runtime::jobs::INTERACTIVE_READ_BUDGET;

    const BACKGROUND_STREAM_JOBS: usize = 16;
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 1,
        records: BACKGROUND_STREAM_JOBS + 3,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let (held, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "held", "held");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let (background_held, background_started, background_release) = hold_read(
        scheduler.clone(),
        GitOperationKind::BackgroundRead,
        "background-held",
        "background-held",
    );
    tokio::time::timeout(DEADLINE, background_started).await.unwrap().unwrap();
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
    background_release.send(()).unwrap();
    background_held.await.unwrap().unwrap();
    for task in background {
        tokio::time::timeout(DEADLINE, task).await.unwrap().unwrap().unwrap();
    }
}

#[tokio::test]
async fn startup_sized_background_burst_queues_without_saturating_interactive_read() {
    const STARTUP_JOBS: usize = 40;
    const RECORD_CAPACITY: usize = 32;
    const ADMISSION_CAPACITY: usize = 1;
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: ADMISSION_CAPACITY,
        records: RECORD_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let (held, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "startup", "startup-holder");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let mut background = Vec::new();
    for index in 0..STARTUP_JOBS {
        let runner = scheduler.clone();
        background.push(tokio::spawn(async move {
            runner
                .run(
                    GitOperationKind::BackgroundRead,
                    None,
                    Some(job(&format!("startup-{index}"))),
                    |_| Ok(()),
                )
                .await
        }));
    }
    assert_eq!(background.len(), STARTUP_JOBS);
    tokio::time::timeout(DEADLINE, async {
        while scheduler.submitted_job_count() < RECORD_CAPACITY {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let interactive_id = job("startup-interactive");
    let runner = scheduler.clone();
    let pending_id = interactive_id.clone();
    let interactive = tokio::spawn(async move {
        runner.run(GitOperationKind::Read, None, Some(pending_id), |_| Ok(())).await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&interactive_id), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert!(!matches!(interactive.await.unwrap(), Err(Error::SchedulerSaturated { .. })));
    for task in background {
        assert!(!matches!(
            tokio::time::timeout(DEADLINE, task).await.unwrap().unwrap(),
            Err(Error::SchedulerSaturated { .. })
        ));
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
        scheduler
            .run(
                GitOperationKind::Read,
                None,
                Some(workspace_runtime::jobs::named_job("scheduler-test").expect("test job")),
                |_| Ok(()),
            )
            .await
            .unwrap();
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
async fn newer_query_sequence_joins_running_read_result() {
    const REPOSITORY: &str = "/repository/shared-read";
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let first_id = JobId { query_key: "executing-superseded-read".to_owned(), sequence: 1 };
    let second_id = JobId { query_key: first_id.query_key.clone(), sequence: NEWER_SEQUENCE };
    let (entered, started) = tokio::sync::oneshot::channel();
    let alias_id = second_id.clone();
    let (release, waiting) = mpsc::channel();
    let executions = Arc::new(AtomicUsize::new(0));
    let runner = scheduler.clone();
    let first_executions = Arc::clone(&executions);
    let first = tokio::spawn(async move {
        runner
            .run(
                GitOperationKind::Read,
                Some(PathBuf::from(REPOSITORY)),
                Some(first_id),
                move |_| {
                    first_executions.fetch_add(1, Ordering::SeqCst);
                    entered.send(()).unwrap();
                    waiting.recv_timeout(DEADLINE).unwrap();
                    Ok("stale")
                },
            )
            .await
    });
    started.await.unwrap();
    let repeated = scheduler.clone();
    let repeated_executions = Arc::clone(&executions);
    let second = tokio::spawn(async move {
        repeated
            .run(
                GitOperationKind::Read,
                Some(PathBuf::from(REPOSITORY)),
                Some(second_id),
                move |_| {
                    repeated_executions.fetch_add(1, Ordering::SeqCst);
                    Ok("current")
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        while scheduler.submitted_job_count() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let alias_progress = scheduler.poll(&alias_id).unwrap();
    assert_eq!(alias_progress.job, alias_id);
    assert_eq!(alias_progress.phase, JobPhase::Running);
    assert_eq!(
        scheduler.poll_for_repository(&alias_id, Path::new(REPOSITORY)).unwrap().job,
        alias_id
    );
    release.send(()).unwrap();
    assert_eq!(first.await.unwrap().unwrap(), "stale");
    assert_eq!(second.await.unwrap().unwrap(), "stale");
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert_eq!(scheduler.admitted_count(), 0);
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
async fn shared_read_stops_when_its_last_submitter_cancels() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let first_id = job("shared-last-cancel");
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
    scheduler
        .cancel(&JobCancelRequest {
            job: first_id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    assert!(matches!(scheduler.poll(&first_id).unwrap().phase, JobPhase::Cancelled { .. }));
    assert_eq!(scheduler.poll(&alias_id).unwrap().phase, JobPhase::Running);
    scheduler
        .cancel(&JobCancelRequest {
            job: alias_id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    assert!(matches!(scheduler.poll(&alias_id).unwrap().phase, JobPhase::Cancelled { .. }));
    release.send(()).unwrap();
    assert!(matches!(first.await.unwrap(), Err(Error::JobCancelled { .. })));
    assert!(matches!(joined.await.unwrap(), Err(Error::JobCancelled { .. })));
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

#[tokio::test]
async fn joined_queued_read_survives_original_waiter_drop() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 1,
        records: FIFO_RECORD_CAPACITY,
        result_bytes: EVICTION_RESULT_BYTES,
    })
    .unwrap();
    let (held, started, release) =
        hold_read(scheduler.clone(), GitOperationKind::Read, "held-shared-drop", "held");
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let original_id = job("shared-queued-drop");
    let alias_id = JobId { query_key: original_id.query_key.clone(), sequence: NEWER_SEQUENCE };
    let runner = scheduler.clone();
    let id = original_id.clone();
    let original = tokio::spawn(async move {
        runner.run(GitOperationKind::Read, None, Some(id), |_| Ok("shared")).await
    });
    tokio::time::timeout(DEADLINE, async {
        while !matches!(scheduler.poll(&original_id), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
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
    assert_eq!(scheduler.poll(&alias_id).unwrap().phase, JobPhase::Queued);
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert_eq!(joined.await.unwrap().unwrap(), "shared");
}

#[tokio::test]
async fn dropped_joined_waiter_allows_last_submitter_to_cancel() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let original_id = job("shared-joined-drop");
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
    joined.abort();
    assert!(joined.await.unwrap_err().is_cancelled());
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
    assert_eq!(scheduler.poll(&original_id).unwrap().phase, JobPhase::Running);
    assert!(matches!(
        scheduler
            .cancel(&JobCancelRequest {
                job: original_id.clone(),
                reason: JobCancellationReason::RequestedByUser,
            })
            .unwrap()
            .phase,
        JobPhase::Cancelled { .. }
    ));
    release.send(()).unwrap();
    assert!(matches!(original.await.unwrap(), Err(Error::JobCancelled { .. })));
}

#[tokio::test]
async fn joined_async_read_survives_original_waiter_drop() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let original_id = job("shared-async-drop");
    let alias_id = JobId { query_key: original_id.query_key.clone(), sequence: NEWER_SEQUENCE };
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = tokio::sync::oneshot::channel();
    let runner = scheduler.clone();
    let id = original_id.clone();
    let original = tokio::spawn(async move {
        runner
            .run_read_async(id, move |_| async move {
                entered.send(()).unwrap();
                waiting.await.unwrap();
                Ok("shared")
            })
            .await
    });
    started.await.unwrap();
    let runner = scheduler.clone();
    let id = alias_id.clone();
    let joined =
        tokio::spawn(async move { runner.run_read_async(id, |_| async { Ok("duplicate") }).await });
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

#[tokio::test]
async fn scoped_async_read_exposes_progress_only_to_its_repository() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let owner = PathBuf::from("/repository/review-owner");
    let other = PathBuf::from("/repository/other");
    let id = job("review-file-scope");
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = tokio::sync::oneshot::channel();
    let runner = scheduler.clone();
    let task_id = id.clone();
    let repository = owner.clone();
    let pending = tokio::spawn(async move {
        runner
            .run_read_async_scoped(task_id, repository, |_| async move {
                entered.send(()).unwrap();
                waiting.await.unwrap();
                Ok(())
            })
            .await
    });
    started.await.unwrap();
    assert_eq!(scheduler.poll_for_repository(&id, &owner).unwrap().phase, JobPhase::Running);
    assert!(matches!(scheduler.poll_for_repository(&id, &other), Err(Error::JobNotFound { .. })));
    release.send(()).unwrap();
    pending.await.unwrap().unwrap();
}
