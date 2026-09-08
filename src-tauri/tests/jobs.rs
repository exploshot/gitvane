use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use ngg::error::IpcErrorCode;
use ngg::ipc::dispatch::{GitOperationKind, GitScheduler, SchedulerLimits};
use shared_types::{
    JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId, JobPhase,
};

const DEADLINE: Duration = Duration::from_secs(10);
const WORKER_DEADLINE: Duration = Duration::from_secs(20);

fn job(key: &str, sequence: u32) -> JobId {
    JobId { query_key: key.to_string(), sequence }
}

async fn queued(scheduler: &GitScheduler, id: &JobId) {
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(id) {
                assert!(matches!(progress.phase, JobPhase::Queued));
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("job enters queue");
}

type HeldJob = (
    tokio::task::JoinHandle<Result<(), ngg::error::IpcError>>,
    tokio::sync::oneshot::Receiver<()>,
    mpsc::Sender<()>,
);

fn hold(
    scheduler: GitScheduler,
    kind: GitOperationKind,
    repository: Option<PathBuf>,
    id: JobId,
) -> HeldJob {
    let (started, entered) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let handle = tokio::spawn(async move {
        scheduler
            .run(kind, repository, Some(id), move |context| {
                context.report(1, Some(2))?;
                started.send(()).unwrap();
                wait.recv_timeout(WORKER_DEADLINE).unwrap();
                context.checkpoint()?;
                context.report(2, Some(2))?;
                Ok(())
            })
            .await
    });
    (handle, entered, release)
}

#[tokio::test]
async fn saturation_is_typed_and_queued_cancellation_never_executes_the_closure() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 2,
        records: 4,
        ..SchedulerLimits::default()
    })
    .unwrap();
    let (first, started, release) =
        hold(scheduler.clone(), GitOperationKind::HeavyRead, None, job("first", 1));
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let second_id = job("second", 1);
    let other = scheduler.clone();
    let id = second_id.clone();
    let second = tokio::spawn(async move {
        other
            .run(
                GitOperationKind::HeavyRead,
                None,
                Some(id),
                |_| -> Result<(), shared_errors::Error> {
                    panic!("cancelled closure must not run")
                },
            )
            .await
    });
    queued(&scheduler, &second_id).await;
    let error = scheduler
        .run(GitOperationKind::Read, None, Some(job("overflow", 1)), |_| Ok(()))
        .await
        .unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::SchedulerSaturated));
    scheduler
        .cancel(&JobCancelRequest {
            job: second_id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    let error = tokio::time::timeout(DEADLINE, second).await.unwrap().unwrap().unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::JobCancelled));
    assert!(matches!(
        scheduler.poll(&second_id).unwrap().phase,
        JobPhase::Cancelled { point: JobCancellationPoint::BeforeExecution, .. }
    ));
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
}

#[tokio::test]
async fn running_read_cancellation_is_observed_at_a_safe_checkpoint() {
    let scheduler = GitScheduler::default();
    let id = job("read", 1);
    let (handle, started, release) =
        hold(scheduler.clone(), GitOperationKind::HeavyRead, None, id.clone());
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    assert_eq!(scheduler.poll(&id).unwrap().completed_units, 1);
    scheduler
        .cancel(&JobCancelRequest {
            job: id.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    assert!(matches!(scheduler.poll(&id).unwrap().phase, JobPhase::Running));
    release.send(()).unwrap();
    assert!(matches!(handle.await.unwrap().unwrap_err().code, IpcErrorCode::JobCancelled));
    assert!(matches!(
        scheduler.poll(&id).unwrap().phase,
        JobPhase::Cancelled { point: JobCancellationPoint::ReadCheckpoint, .. }
    ));
}

#[tokio::test]
async fn newer_sequence_suppresses_old_read_and_mutations_finish_during_shutdown() {
    let scheduler = GitScheduler::default();
    let old = job("graph", 1);
    let (first, started, release) =
        hold(scheduler.clone(), GitOperationKind::HeavyRead, None, old.clone());
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let newer = job("graph", 2);
    let other = scheduler.clone();
    let id = newer.clone();
    let second = tokio::spawn(async move {
        other.run(GitOperationKind::HeavyRead, None, Some(id), |_| Ok(())).await
    });
    queued(&scheduler, &newer).await;
    release.send(()).unwrap();
    assert!(matches!(first.await.unwrap().unwrap_err().code, IpcErrorCode::JobCancelled));
    second.await.unwrap().unwrap();
    assert!(matches!(
        scheduler.poll(&old).unwrap().phase,
        JobPhase::Cancelled { reason: JobCancellationReason::SupersededByNewerRequest, .. }
    ));
    assert!(matches!(scheduler.poll(&newer).unwrap().phase, JobPhase::Succeeded));
    let mutation = job("mutation", 1);
    let (handle, started, release) = hold(
        scheduler.clone(),
        GitOperationKind::Mutation,
        Some(PathBuf::from("repository")),
        mutation.clone(),
    );
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    assert!(scheduler
        .cancel(&JobCancelRequest {
            job: mutation.clone(),
            reason: JobCancellationReason::RequestedByUser
        })
        .is_err());
    scheduler.shutdown().unwrap();
    let error = scheduler.run(GitOperationKind::Read, None, None, |_| Ok(())).await.unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Ipc));
    release.send(()).unwrap();
    handle.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&mutation).unwrap().phase, JobPhase::Succeeded));
}

fn git(path: &Path, args: &[&str]) {
    let result = Command::new("git")
        .arg("-C")
        .arg(path)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

#[tokio::test]
async fn linked_worktrees_serialize_while_an_unrelated_repository_runs_in_parallel() {
    let main = tempfile::tempdir().unwrap();
    let linked = main.path().join("linked");
    let unrelated = tempfile::tempdir().unwrap();
    git(main.path(), &["init"]);
    git(main.path(), &["commit", "--allow-empty", "-m", "initial"]);
    git(main.path(), &["worktree", "add", "-b", "linked", linked.to_str().unwrap()]);
    git(unrelated.path(), &["init"]);
    let main_key = git_engine::repository_identity(main.path().to_str().unwrap()).unwrap();
    let linked_key = git_engine::repository_identity(linked.to_str().unwrap()).unwrap();
    let other_key = git_engine::repository_identity(unrelated.path().to_str().unwrap()).unwrap();
    assert_eq!(main_key, linked_key);
    assert_ne!(main_key, other_key);
    let scheduler = GitScheduler::default();
    let (first, started, release) =
        hold(scheduler.clone(), GitOperationKind::Mutation, Some(main_key), job("main", 1));
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let linked_id = job("linked", 1);
    let (second, linked_started, linked_release) =
        hold(scheduler.clone(), GitOperationKind::Mutation, Some(linked_key), linked_id.clone());
    queued(&scheduler, &linked_id).await;
    tokio::time::timeout(
        DEADLINE,
        scheduler.run(
            GitOperationKind::Mutation,
            Some(other_key),
            Some(job("independent", 1)),
            |_| Ok(()),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(scheduler.poll(&linked_id).unwrap().phase, JobPhase::Queued));
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, linked_started).await.unwrap().unwrap();
    linked_release.send(()).unwrap();
    second.await.unwrap().unwrap();
}

#[tokio::test]
async fn result_payload_and_retained_record_counts_are_bounded() {
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, records: 2, result_bytes: 8 }).unwrap();
    let oversized = job("oversized", 1);
    let error = scheduler
        .run(GitOperationKind::Read, None, Some(oversized.clone()), |_| Ok("0123456789"))
        .await
        .unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Validation));
    assert!(matches!(scheduler.poll(&oversized).unwrap().phase, JobPhase::Failed { .. }));
    for sequence in 1..=3 {
        scheduler
            .run(GitOperationKind::Read, None, Some(job("completed", sequence)), |_| Ok(()))
            .await
            .unwrap();
    }
    assert!(matches!(scheduler.poll(&oversized), Err(shared_errors::Error::JobNotFound { .. })));
    assert!(matches!(
        scheduler.poll(&job("completed", 1)),
        Err(shared_errors::Error::JobNotFound { .. })
    ));
    assert!(matches!(scheduler.poll(&job("completed", 2)).unwrap().phase, JobPhase::Succeeded));
    assert!(matches!(scheduler.poll(&job("completed", 3)).unwrap().phase, JobPhase::Succeeded));
}

#[tokio::test]
async fn abandoning_a_queued_future_records_cancellation_and_releases_admission() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 2,
        records: 4,
        ..SchedulerLimits::default()
    })
    .unwrap();
    let (first, started, release) =
        hold(scheduler.clone(), GitOperationKind::HeavyRead, None, job("first", 1));
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let id = job("abandoned", 1);
    let other = scheduler.clone();
    let submitted = id.clone();
    let queued_task = tokio::spawn(async move {
        other.run(GitOperationKind::HeavyRead, None, Some(submitted), |_| Ok(())).await
    });
    queued(&scheduler, &id).await;
    queued_task.abort();
    assert!(queued_task.await.unwrap_err().is_cancelled());
    assert!(matches!(
        scheduler.poll(&id).unwrap().phase,
        JobPhase::Cancelled { point: JobCancellationPoint::BeforeExecution, .. }
    ));
    scheduler.run(GitOperationKind::Read, None, None, |_| Ok(())).await.unwrap();
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
}

#[cfg(unix)]
fn enroll(path: &std::path::Path) {
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(path).unwrap();
    ngg::ipc::dispatch::grant_repository_identity(
        identity,
        path,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn queued_repository_alias_retarget_is_rejected_before_mutation() {
    use ngg::ipc::dispatch::{poll_job, run_repository_job, run_repository_operation};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let root = tempfile::tempdir().unwrap();
    let first_path = root.path().join("first");
    let second_path = root.path().join("second");
    let alias = root.path().join("alias");
    std::fs::create_dir(&first_path).unwrap();
    std::fs::create_dir(&second_path).unwrap();
    git(&first_path, &["init"]);
    git(&second_path, &["init"]);
    enroll(&first_path);
    enroll(&second_path);
    std::os::unix::fs::symlink(&first_path, &alias).unwrap();
    let (started, entered) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let held = tokio::spawn(run_repository_operation(
        first_path.to_str().unwrap().to_string(),
        GitOperationKind::Mutation,
        move || {
            started.send(()).unwrap();
            wait.recv_timeout(WORKER_DEADLINE).unwrap();
            Ok(())
        },
    ));
    tokio::time::timeout(DEADLINE, entered).await.unwrap().unwrap();
    let id = job("queued-alias-retarget", 1);
    let called = Arc::new(AtomicBool::new(false));
    let operation_called = Arc::clone(&called);
    let queued = tokio::spawn(run_repository_job(
        alias.to_str().unwrap().to_string(),
        GitOperationKind::Mutation,
        id.clone(),
        move |_| {
            operation_called.store(true, Ordering::Release);
            Ok(())
        },
    ));
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = poll_job(&id) {
                assert!(matches!(progress.phase, JobPhase::Queued));
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&second_path, &alias).unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    let error = queued.await.unwrap().unwrap_err();
    assert_eq!(
        error,
        ngg::error::IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None })
    );
    assert!(matches!(poll_job(&id).unwrap().phase, JobPhase::Failed { .. }));
    assert!(!called.load(Ordering::Acquire));
}

#[tokio::test]
async fn shutdown_drain_waits_for_running_mutations_without_blocking_the_runtime() {
    use std::future::{poll_fn, Future};
    use std::task::Poll;
    let scheduler = GitScheduler::default();
    let mutation = job("drained-mutation", 1);
    let (handle, started, release) = hold(
        scheduler.clone(),
        GitOperationKind::Mutation,
        Some(PathBuf::from("draining-repository")),
        mutation.clone(),
    );
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let mut drain = Box::pin(scheduler.shutdown_and_drain());
    poll_fn(|context| {
        assert!(drain.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(scheduler.poll(&mutation).unwrap().phase, JobPhase::Running));
    let error = scheduler.run(GitOperationKind::Read, None, None, |_| Ok(())).await.unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Ipc));
    tokio::time::timeout(DEADLINE, tokio::task::yield_now()).await.unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, drain).await.unwrap().unwrap();
    handle.await.unwrap().unwrap();
    assert!(matches!(scheduler.poll(&mutation).unwrap().phase, JobPhase::Succeeded));
}
