use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::{
    GitOperationKind, GitScheduler, GrantSource, SchedulerLimits, grant_repository_to_scope,
    poll_job, remove_repository_grant, repository_identity_from_directory, repository_scope,
    run_custom_repository_mutation, run_git_operation, run_repository_job, run_repository_mutation,
    run_repository_operation, run_repository_read, run_repository_stack_mutation,
};
use shared_types::{BranchRef, CheckoutOutcome, CheckoutRequest, JobId, JobPhase, WorktreeState};
use std::future::{Future, poll_fn};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::task::Poll;
use std::time::Duration;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

async fn mutate(
    repo_path: String,
    operation: MutationOperation,
) -> Result<MutationResult, IpcError> {
    run_repository_mutation(None, repo_path, operation, None).await
}
async fn checkout_branch(
    repo_path: String,
    request: CheckoutRequest,
) -> Result<CheckoutOutcome, IpcError> {
    let operation = MutationOperation::Checkout { request };
    Ok(mutate(repo_path, operation).await?.into_checkout_branch()?)
}
async fn stage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    let operation = MutationOperation::StageFile { path };
    Ok(mutate(repo_path, operation).await?.into_stage_file()?)
}
async fn remove_worktree(
    repo_path: String,
    worktree_path: String,
) -> Result<WorktreeState, IpcError> {
    let operation = MutationOperation::RemoveWorktree { worktree_path, force: 0 };
    Ok(mutate(repo_path, operation).await?.into_remove_worktree()?)
}
async fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    let operation = workspace_runtime::reads::ReadOperation::Branches {};
    let services = workspace_runtime::reads::ReadServices::default();
    Ok(run_repository_read(None, repo_path, operation, services, None).await?.into_branches()?)
}

const TEST_DEADLINE: Duration = Duration::from_secs(10);
const WORKER_DEADLINE: Duration = Duration::from_secs(20);
fn initialize() {
    crate::common::initialize_desktop_workers();
}
fn git(path: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
fn enroll(path: &Path) -> String {
    initialize();
    let identity = repository_identity_from_directory(path).unwrap();
    let text = identity.as_str().to_owned();
    grant_repository_to_scope(identity, path, GrantSource::UserDialog).unwrap();
    text
}
fn repository(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir(&path).unwrap();
    git(&path, &["init", "-b", "main"]);
    std::fs::write(path.join("file.txt"), "initial\n").unwrap();
    git(&path, &["add", "file.txt"]);
    git(
        &path,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "fixture",
        ],
    );
    std::fs::write(path.join("file.txt"), "changed\n").unwrap();
    enroll(&path);
    path
}
struct Held {
    task: tokio::task::JoinHandle<Result<(), IpcError>>,
    entered: tokio::sync::oneshot::Receiver<()>,
    release: mpsc::Sender<()>,
}
fn hold(path: &Path) -> Held {
    let (started, entered) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let repo_path = path.to_str().unwrap().to_owned();
    let task = tokio::spawn(run_custom_repository_mutation(repo_path, move |_, checkpoint| {
        checkpoint()?;
        started.send(()).unwrap();
        wait.recv_timeout(WORKER_DEADLINE).unwrap();
        Ok(())
    }));
    Held { task, entered, release }
}
async fn queued(job: &JobId) {
    tokio::time::timeout(TEST_DEADLINE, async {
        loop {
            if let Ok(progress) = poll_job(job) {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

async fn distinct_custom_request(
    repo_path: String,
    value: usize,
    completed: Arc<std::sync::atomic::AtomicUsize>,
) -> Result<(), IpcError> {
    run_custom_repository_mutation(repo_path, move |_, checkpoint| {
        checkpoint()?;
        completed.fetch_add(value, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn distinct_queued_custom_mutations_both_execute() {
    const FIRST_REQUEST: usize = 1;
    const SECOND_REQUEST: usize = 2;
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "distinct-custom-requests");
    let Held { task: blocker, entered, release } = hold(&repo);
    tokio::time::timeout(TEST_DEADLINE, entered).await.unwrap().unwrap();
    let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let path = repo.to_str().unwrap().to_owned();
    let first =
        tokio::spawn(distinct_custom_request(path.clone(), FIRST_REQUEST, Arc::clone(&completed)));
    let second =
        tokio::spawn(distinct_custom_request(path, SECOND_REQUEST, Arc::clone(&completed)));
    tokio::task::yield_now().await;
    assert_eq!(completed.load(std::sync::atomic::Ordering::SeqCst), 0);
    release.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    assert_eq!(completed.load(std::sync::atomic::Ordering::SeqCst), FIRST_REQUEST + SECOND_REQUEST);
}

async fn stack_request(repo_path: String, value: u32) -> Result<u32, IpcError> {
    run_repository_stack_mutation(None, repo_path, None, move |_, _| Ok(value)).await
}

#[tokio::test]
async fn implicit_stack_mutations_keep_distinct_requests_and_explicit_identity() {
    const FIRST_REQUEST: u32 = 1;
    const SECOND_REQUEST: u32 = 2;
    const EXPLICIT_REQUEST: u32 = 3;
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "stack-identity");
    let Held { task: blocker, entered, release } = hold(&repo);
    tokio::time::timeout(TEST_DEADLINE, entered).await.unwrap().unwrap();
    let path = repo.to_str().unwrap().to_owned();
    let first = tokio::spawn(stack_request(path.clone(), FIRST_REQUEST));
    let second = tokio::spawn(stack_request(path.clone(), SECOND_REQUEST));
    tokio::task::yield_now().await;
    release.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    assert_eq!(first.await.unwrap().unwrap(), FIRST_REQUEST);
    assert_eq!(second.await.unwrap().unwrap(), SECOND_REQUEST);

    let explicit = JobId { query_key: format!("explicit-stack:{}", repo.display()), sequence: 1 };
    let value = run_repository_stack_mutation(None, path, Some(explicit.clone()), |_, _| {
        Ok(EXPLICIT_REQUEST)
    })
    .await
    .unwrap();
    assert_eq!(value, EXPLICIT_REQUEST);
    assert_eq!(poll_job(&explicit).unwrap().phase, JobPhase::Succeeded);
}
fn opaque() -> IpcError {
    shared_errors::Error::RepositoryNotInSession { path: None }.into()
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_checkout_returns_a_typed_refusal_without_waiting_for_an_unrelated_mutation() {
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "unrelated-mutation");
    let Held { task: active, entered, release } = hold(&repo);
    tokio::time::timeout(TEST_DEADLINE, entered).await.unwrap().unwrap();
    let error = tokio::time::timeout(
        TEST_DEADLINE,
        checkout_branch(String::new(), CheckoutRequest { target: "refs/heads/main".into() }),
    )
    .await
    .expect("invalid checkout must not wait for an unrelated mutation")
    .expect_err("empty repository path must fail");
    release.send(()).unwrap();
    active.await.unwrap().unwrap();
    assert!(matches!(error.code, IpcErrorCode::RepositoryUriInvalid));
}

#[tokio::test(flavor = "current_thread")]
async fn mutations_are_serialized_without_excluding_ordinary_reads() {
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let first_scheduler = scheduler.clone();
    let first = tokio::spawn(async move {
        first_scheduler
            .run(
                GitOperationKind::Mutation,
                None,
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    started_tx.send(()).expect("report first mutation start");
                    release_rx.recv_timeout(WORKER_DEADLINE).expect("release first mutation");
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("first mutation starts")
        .expect("first mutation reports start");
    let (second_tx, second_rx) = mpsc::channel();
    let mut second = Box::pin(scheduler.run(
        GitOperationKind::Mutation,
        None,
        Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
        move |_| {
            second_tx.send(()).expect("report second mutation start");
            Ok(())
        },
    ));
    poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    tokio::time::timeout(
        TEST_DEADLINE,
        scheduler.run(
            GitOperationKind::Read,
            None,
            Some(workspace_runtime::jobs::named_job("read-beside-mutation").unwrap()),
            |_| Ok(()),
        ),
    )
    .await
    .expect("reads are independent of the mutation slot")
    .expect("read completes");
    release_tx.send(()).expect("first mutation still awaiting release");
    first.await.expect("first dispatcher task").expect("first mutation completes");
    tokio::time::timeout(TEST_DEADLINE, second)
        .await
        .expect("second mutation obtains the slot")
        .expect("second mutation completes");
    second_rx.try_recv().expect("second mutation started");
}

#[derive(Clone, Copy)]
enum ScopeChange {
    Revoke,
    Replace,
    Regrant,
}
async fn queued_scope_change(change: ScopeChange) {
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "queued");
    let granted = enroll(&repo);
    let common = repository_scope().admit(&repo).unwrap().common().to_owned();
    let Held { task: blocker, entered, release } = hold(&repo);
    tokio::time::timeout(TEST_DEADLINE, entered).await.unwrap().unwrap();
    let job = JobId { query_key: format!("desktop-queued:{}", repo.display()), sequence: 1 };
    let mutation = tokio::spawn(run_repository_mutation(
        None,
        repo.to_str().unwrap().into(),
        MutationOperation::StageFile { path: "file.txt".into() },
        Some(job.clone()),
    ));
    queued(&job).await;
    assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
    match change {
        ScopeChange::Revoke => {
            assert!(remove_repository_grant(&granted).unwrap());
        }
        ScopeChange::Replace => {
            let old = root.path().join("original");
            std::fs::rename(&repo, &old).unwrap();
            std::fs::create_dir(&repo).unwrap();
            std::fs::rename(old.join(".git"), repo.join(".git")).unwrap();
            std::fs::write(repo.join("file.txt"), "replacement\n").unwrap();
            assert_ne!(enroll(&repo), granted);
            assert_eq!(repository_scope().admit(&repo).unwrap().common(), common.as_path());
        }
        ScopeChange::Regrant => {
            assert!(remove_repository_grant(&granted).unwrap());
            assert_eq!(enroll(&repo), granted);
            assert_eq!(repository_scope().admit(&repo).unwrap().common(), common.as_path());
        }
    }
    release.send(()).unwrap();
    let scoped =
        IpcError::from(shared_errors::Error::RepositoryNotInSession { path: Some(repo.clone()) });
    // see NGG-304
    assert_eq!(blocker.await.unwrap().unwrap_err(), scoped);
    let refusal =
        tokio::time::timeout(TEST_DEADLINE, mutation).await.unwrap().unwrap().unwrap_err();
    // see NGG-304
    assert_eq!(refusal, scoped);
    assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(git(&repo, &["show", ":file.txt"]), "initial");
    assert!(matches!(poll_job(&job).unwrap().phase, JobPhase::Failed { .. }));
    if matches!(change, ScopeChange::Regrant) {
        let fresh = list_branches(repo.to_str().unwrap().into()).await.unwrap();
        assert_eq!(fresh.len(), 1);
        stage_file(repo.to_str().unwrap().into(), "file.txt".into()).await.unwrap();
        assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "file.txt");
        assert_eq!(git(&repo, &["show", ":file.txt"]), "changed");
    }
}
#[tokio::test]
async fn revoking_a_grant_refuses_an_already_queued_mutation() {
    queued_scope_change(ScopeChange::Revoke).await;
}

#[tokio::test]
async fn custom_mutation_refuses_a_remote_endpoint_before_invoking_the_closure() {
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = std::sync::Arc::clone(&calls);
    let error = run_custom_repository_mutation(
        "remote://fixture.example.test/repository".to_owned(),
        move |_path, _checkpoint| {
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        },
    )
    .await
    .expect_err("remote local-pr mutation must be refused");
    assert_eq!(error.code, IpcErrorCode::RepositoryEndpointUnsupported);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn replacing_and_reenrolling_the_same_path_does_not_reauthorize_an_old_queued_mutation() {
    queued_scope_change(ScopeChange::Replace).await;
}
#[tokio::test]
async fn revoking_and_regranting_the_same_identity_does_not_revive_a_queued_mutation() {
    queued_scope_change(ScopeChange::Regrant).await;
}

#[cfg(unix)]
#[tokio::test]
async fn queued_repository_alias_retarget_is_rejected_before_mutation() {
    let root = tempfile::tempdir().unwrap();
    let first = repository(root.path(), "first");
    let second = repository(root.path(), "second");
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&first, &alias).unwrap();
    let Held { task: blocker, entered, release } = hold(&first);
    tokio::time::timeout(TEST_DEADLINE, entered).await.unwrap().unwrap();
    let job = JobId { query_key: format!("desktop-alias:{}", alias.display()), sequence: 1 };
    let mutation = tokio::spawn(run_repository_mutation(
        None,
        alias.to_str().unwrap().into(),
        MutationOperation::StageFile { path: "file.txt".into() },
        Some(job.clone()),
    ));
    queued(&job).await;
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&second, &alias).unwrap();
    release.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    assert_eq!(mutation.await.unwrap().unwrap_err(), opaque());
    assert!(matches!(poll_job(&job).unwrap().phase, JobPhase::Failed { .. }));
    let unchanged: Vec<_> = [&first, &second]
        .into_iter()
        .map(|path| git(path, &["diff", "--cached", "--name-only"]))
        .collect();
    assert_eq!(unchanged, vec!["", ""]);
    stage_file(alias.to_str().unwrap().into(), "file.txt".into()).await.unwrap();
    assert_eq!(git(&second, &["show", ":file.txt"]), "changed");
    assert_eq!(git(&first, &["diff", "--cached", "--name-only"]), "");
}

#[tokio::test]
async fn ordinary_ipc_mutations_share_worker_occupation_and_real_permit_drain() {
    let root = tempfile::tempdir().unwrap();
    let path = repository(root.path(), "main");
    git(&path, &["worktree", "add", "-b", "agent", "../agent"]);
    let target = root.path().join("agent");
    enroll(&target);
    assert_eq!(std::fs::read(target.join("file.txt")).unwrap(), b"initial\n");
    let owner = crate::common::desktop_workers();
    let leases = owner.leases();
    let worktree =
        owner.gate().admit_worktree(Arc::new(repository_scope().admit(&target).unwrap())).unwrap();
    let session = leases.open_session("desktop-worker").unwrap();
    let worker =
        leases.acquire(&session, &worktree, "desktop-task", Duration::from_secs(60)).unwrap();
    let permit = worker.begin_mutation().unwrap();
    let mut errors = Vec::new();
    errors.push(stage_file(path.to_str().unwrap().into(), "file.txt".into()).await.unwrap_err());
    errors.push(
        remove_worktree(path.to_str().unwrap().into(), target.to_str().unwrap().into())
            .await
            .unwrap_err(),
    );
    leases.break_lease(worker.id()).unwrap();
    drop(worker);
    errors.push(stage_file(path.to_str().unwrap().into(), "file.txt".into()).await.unwrap_err());
    errors.push(
        remove_worktree(path.to_str().unwrap().into(), target.to_str().unwrap().into())
            .await
            .unwrap_err(),
    );
    assert_eq!(errors.len(), 4);
    let occupied = IpcError::from(shared_errors::Error::WorktreeOccupiedByAgent {
        worktree_path: target.canonicalize().unwrap().to_str().unwrap().to_owned(),
        owner: "desktop-worker".into(),
        task_id: "desktop-task".into(),
    });
    for error in errors {
        assert_eq!(error, occupied);
    }
    assert_eq!(git(&path, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(std::fs::read(target.join("file.txt")).unwrap(), b"initial\n");
    drop(permit);
    stage_file(path.to_str().unwrap().into(), "file.txt".into()).await.unwrap();
    assert_eq!(git(&path, &["show", ":file.txt"]), "changed");
    remove_worktree(path.to_str().unwrap().into(), target.to_str().unwrap().into()).await.unwrap();
    assert!(!target.exists());
}

#[tokio::test]
async fn legacy_wrappers_reject_mutation_kinds_before_any_callback() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = tempfile::tempdir().unwrap();
    let path = repository(root.path(), "read-only");
    let effects = Arc::new(AtomicUsize::new(0));
    let mut refusals = Vec::new();
    for kind in [
        GitOperationKind::Mutation,
        GitOperationKind::TransportMutation,
        GitOperationKind::BackgroundTransportMutation,
    ] {
        let called = effects.clone();
        refusals.push(
            run_git_operation(kind, move || {
                called.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
            .unwrap_err(),
        );
        let called = effects.clone();
        refusals.push(
            run_repository_operation(path.to_str().unwrap().into(), kind, move || {
                called.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
            .unwrap_err(),
        );
        let called = effects.clone();
        let job = JobId { query_key: format!("legacy-refusal:{kind:?}"), sequence: 1 };
        refusals.push(
            run_repository_job(path.to_str().unwrap().into(), kind, job, move |_| {
                called.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
            .unwrap_err(),
        );
    }
    assert_eq!(refusals.len(), 9);
    for refusal in refusals {
        assert_eq!(refusal.code, IpcErrorCode::Validation);
    }
    assert_eq!(effects.load(Ordering::SeqCst), 0);
    let mut reads = Vec::new();
    for kind in [
        GitOperationKind::Read,
        GitOperationKind::IndexedRead,
        GitOperationKind::Refresh,
        GitOperationKind::HeavyRead,
        GitOperationKind::BackgroundRead,
    ] {
        let called = effects.clone();
        reads.push(
            run_repository_operation(path.to_str().unwrap().into(), kind, move || {
                called.fetch_add(1, Ordering::SeqCst);
                Ok(7_u32)
            })
            .await
            .unwrap(),
        );
    }
    assert_eq!(reads, vec![7; 5]);
    assert_eq!(effects.load(Ordering::SeqCst), 5);
}
