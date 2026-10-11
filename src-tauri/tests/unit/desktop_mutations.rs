use super::*;
use crate::error::IpcErrorCode;
use shared_types::{BranchRef, CheckoutOutcome, CheckoutRequest, JobPhase, WorktreeState};
use std::future::{Future, poll_fn};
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
const SINGLE_INTERACTIVE_ADMISSION: usize = 1;
fn initialize() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        crate::desktop_workers::initialize().unwrap();
    });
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
    let common = repository_scope().admit(path).unwrap().common().to_owned();
    let (started, entered) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let task = tokio::spawn(scheduler().unwrap().run(
        GitOperationKind::Mutation,
        Some(common),
        None,
        move |_| {
            started.send(()).unwrap();
            wait.recv_timeout(WORKER_DEADLINE).unwrap();
            Ok(())
        },
    ));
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
fn opaque() -> IpcError {
    shared_errors::Error::RepositoryNotInSession { path: None }.into()
}

#[tokio::test]
async fn background_review_fetch_identity_bypasses_held_interactive_admission() {
    let root = tempfile::tempdir().unwrap();
    let path = repository(root.path(), "background-review-fetch");
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: SINGLE_INTERACTIVE_ADMISSION,
        ..SchedulerLimits::default()
    })
    .unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(GitOperationKind::Read, None, None, move |_| {
                started_tx.send(()).unwrap();
                release_rx.recv_timeout(WORKER_DEADLINE).unwrap();
                Ok(())
            })
            .await
    });
    tokio::time::timeout(TEST_DEADLINE, started_rx).await.unwrap().unwrap();
    let result = tokio::time::timeout(
        TEST_DEADLINE,
        custom_repository_mutation_on(
            &scheduler,
            path.to_str().unwrap().to_owned(),
            GitOperationKind::BackgroundTransportMutation,
            || {},
            |_, _, checkpoint| {
                checkpoint()?;
                Ok(())
            },
        ),
    )
    .await;
    release_tx.send(()).unwrap();
    held.await.unwrap().unwrap();
    result.expect("background identity bypasses interactive admission").unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_checkout_returns_a_typed_refusal_without_waiting_for_an_unrelated_mutation() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let active =
        tokio::spawn(scheduler().unwrap().run(GitOperationKind::Mutation, None, None, move |_| {
            started_tx.send(()).expect("mutation starts");
            release_rx.recv_timeout(WORKER_DEADLINE).expect("release mutation");
            Ok(())
        }));
    tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("mutation worker starts")
        .expect("mutation reports start");
    let error = tokio::time::timeout(
        TEST_DEADLINE,
        checkout_branch(String::new(), CheckoutRequest { target: "refs/heads/main".into() }),
    )
    .await
    .expect("invalid checkout must not wait for an unrelated mutation")
    .expect_err("empty repository path must fail");
    release_tx.send(()).expect("release held mutation");
    active.await.expect("mutation task joins").expect("mutation finishes");
    assert!(matches!(error.code, IpcErrorCode::RepositoryUriInvalid));
}

#[tokio::test(flavor = "current_thread")]
async fn mutations_are_serialized_without_excluding_ordinary_reads() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let first =
        tokio::spawn(scheduler().unwrap().run(GitOperationKind::Mutation, None, None, move |_| {
            started_tx.send(()).expect("report first mutation start");
            release_rx.recv_timeout(WORKER_DEADLINE).expect("release first mutation");
            Ok(())
        }));
    tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("first mutation starts")
        .expect("first mutation reports start");
    let (second_tx, second_rx) = mpsc::channel();
    let mut second =
        Box::pin(scheduler().unwrap().run(GitOperationKind::Mutation, None, None, move |_| {
            second_tx.send(()).expect("report second mutation start");
            Ok(())
        }));
    poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    tokio::time::timeout(TEST_DEADLINE, run_git_operation(GitOperationKind::Read, || Ok(())))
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
    blocker.await.unwrap().unwrap();
    let refusal =
        tokio::time::timeout(TEST_DEADLINE, mutation).await.unwrap().unwrap().unwrap_err();
    assert_eq!(refusal, opaque());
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
async fn custom_mutation_rechecks_a_revoked_grant_after_admission() {
    initialize();
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "custom-revoked");
    let identity = repository_identity_from_directory(&repo).unwrap().as_str().to_owned();
    let Held { task: blocker, entered, release } = hold(&repo);
    tokio::time::timeout(TEST_DEADLINE, entered).await.unwrap().unwrap();
    let (admitted, observed) = tokio::sync::oneshot::channel();
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let invoked = std::sync::Arc::clone(&calls);
    let task = tokio::spawn(custom_repository_mutation_on(
        scheduler().unwrap(),
        repo.to_str().unwrap().to_owned(),
        GitOperationKind::Mutation,
        move || {
            admitted.send(()).expect("admission notification");
        },
        move |_path, _common, _checkpoint| {
            invoked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        },
    ));
    tokio::time::timeout(TEST_DEADLINE, observed).await.unwrap().unwrap();
    assert!(remove_repository_grant(&identity).unwrap());
    release.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    let error = tokio::time::timeout(TEST_DEADLINE, task).await.unwrap().unwrap().unwrap_err();
    assert_eq!(error, opaque());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(git(&repo, &["show", ":file.txt"]), "initial");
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
    let owner = crate::desktop_workers::current().unwrap();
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
        assert_eq!(
            refusal,
            IpcError::from(shared_errors::Error::Validation { reason: LEGACY_READ_ONLY.into() })
        );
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
