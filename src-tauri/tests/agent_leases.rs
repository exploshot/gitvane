use crate::common;
use agents::{LeaseError, WorktreeAuthority};
use ngg::desktop_workers::DesktopWorkers;
use ngg::error::IpcError;
use ngg::ipc::break_local_agent_worktree_lease as break_agent_worktree_lease;
use ngg::ipc::dispatch::{
    GitOperationKind, GrantSource, grant_repository_to_scope, repository_identity_from_directory,
    run_repository_operation,
};
use shared_types::{AgentLeaseStatus, AgentWorktreeLease};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn owner() -> Arc<DesktopWorkers> {
    common::desktop_workers()
}

async fn list_agent_worktree_leases(
    repo_path: String,
) -> Result<Vec<AgentWorktreeLease>, IpcError> {
    let leases = owner().leases();
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        workspace_runtime::agent_leases::list_repository_leases(&repo_path, leases.as_ref())
    })
    .await
}

async fn serialized() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.lock().await
}

#[cfg(unix)]
#[tokio::test]
async fn retargeted_repository_symlink_cannot_break_a_lease_from_the_new_target() {
    let _guard = serialized().await;
    let first_root = tempfile::tempdir().unwrap();
    let second_root = tempfile::tempdir().unwrap();
    let alias_root = tempfile::tempdir().unwrap();
    git(first_root.path(), &["init", "-b", "main"]);
    git(second_root.path(), &["init", "-b", "main"]);
    let alias = alias_root.path().join("repository-alias");
    let first_repository = first_root.path().canonicalize().unwrap();
    let second_repository = second_root.path().canonicalize().unwrap();
    std::os::unix::fs::symlink(&first_repository, &alias).unwrap();
    let alias_text = alias.to_str().unwrap();
    let admitted_identity = git_engine::repository_identity(alias_text).unwrap();
    let second_repository_text = second_repository.to_str().unwrap();
    let second_identity = git_engine::repository_identity(second_repository_text).unwrap();
    let leases = owner().leases();
    let session = leases.open_session("AgentQ").unwrap();
    let authority = Arc::new(FixtureAuthority {
        canonical: second_repository.clone(),
        common: second_identity,
    });
    let handle = leases.register_worktree(authority).unwrap();
    let worker = leases.acquire(&session, &handle, "run-1181", Duration::from_secs(600)).unwrap();
    let lease_id = worker.id().to_hex();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&second_repository, &alias).unwrap();

    let result = workspace_runtime::agent_leases::break_agent_lease(
        &admitted_identity,
        &lease_id,
        leases.as_ref(),
    );

    assert!(matches!(result, Err(shared_errors::Error::AgentLeaseNotFound { .. })));
    let snapshot = leases.snapshot().unwrap();
    assert!(!snapshot.is_empty(), "the retargeted repository lease must remain observable");
    let surviving = snapshot.iter().find(|entry| entry.lease_id == worker.id());
    assert!(matches!(surviving.map(|entry| entry.status), Some(agents::LeaseStatus::Active)));
    drop(worker);
    drop(session);
}

struct FixtureAuthority {
    canonical: PathBuf,
    common: PathBuf,
}
impl WorktreeAuthority for FixtureAuthority {
    fn canonical_path(&self) -> &Path {
        &self.canonical
    }
    fn common_repository_path(&self) -> &Path {
        &self.common
    }
    fn validate(&self) -> Result<(), LeaseError> {
        if self.canonical.is_dir() { Ok(()) } else { Err(LeaseError::AuthorityRefused) }
    }
    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(agents::LeaseError::AuthorityRefused)
        }
    }
}

fn git(path: &Path, args: &[&str]) {
    let output = std::process::Command::new("git").arg("-C").arg(path).args(args).output();
    let output = match output {
        Ok(output) => output,
        Err(error) => panic!("failed to invoke git {args:?}: {error}"),
    };
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn enrolled_repository() -> (tempfile::TempDir, String, PathBuf, PathBuf) {
    let root = match tempfile::tempdir() {
        Ok(root) => root,
        Err(error) => panic!("failed to create tempdir: {error}"),
    };
    git(root.path(), &["init", "-b", "main"]);
    let path = match root.path().canonicalize() {
        Ok(path) => path,
        Err(error) => panic!("failed to canonicalize {}: {error}", root.path().display()),
    };
    let identity = match repository_identity_from_directory(&path) {
        Ok(identity) => identity,
        Err(error) => panic!("failed to derive repository identity: {error}"),
    };
    if let Err(error) = grant_repository_to_scope(identity, &path, GrantSource::UserDialog) {
        panic!("failed to grant repository identity: {error}");
    }
    let repo_path = match path.to_str() {
        Some(text) => text.to_owned(),
        None => panic!("fixture repository path is not UTF-8"),
    };
    let common = match git_engine::repository_identity(&repo_path) {
        Ok(common) => common,
        Err(error) => panic!("failed to derive common repository path: {error}"),
    };
    (root, repo_path, path, common)
}

#[tokio::test]
async fn active_lease_is_listed_with_its_owner_task_and_remaining_time() {
    let _guard = serialized().await;
    let (_root, repo_path, canonical, common) = enrolled_repository();
    let leases = owner().leases();
    let session = match leases.open_session("AgentQ") {
        Ok(session) => session,
        Err(error) => panic!("failed to open lease session: {error}"),
    };
    let authority = Arc::new(FixtureAuthority { canonical: canonical.clone(), common });
    let handle = match leases.register_worktree(authority) {
        Ok(handle) => handle,
        Err(error) => panic!("failed to register worktree: {error}"),
    };
    let worker = match leases.acquire(&session, &handle, "run-284", Duration::from_secs(600)) {
        Ok(worker) => worker,
        Err(error) => panic!("failed to acquire lease: {error}"),
    };

    let listed = match list_agent_worktree_leases(repo_path.clone()).await {
        Ok(listed) => listed,
        Err(error) => panic!("expected a listing, got {error:?}"),
    };
    assert_eq!(listed.len(), 1, "expected exactly the one lease just acquired, got {listed:?}");
    let entry = &listed[0];
    assert_eq!(entry.lease_id, worker.id().to_hex());
    assert_eq!(entry.worktree_path, canonical.display().to_string());
    assert_eq!(entry.owner, "AgentQ");
    assert_eq!(entry.task_id, "run-284");
    assert_eq!(entry.status, AgentLeaseStatus::Active);
    assert!(entry.remaining_ms > 0 && entry.remaining_ms <= 600_000, "{}", entry.remaining_ms);

    drop(worker);
    drop(session);
}

#[tokio::test]
async fn expired_lease_remains_visible_until_its_reservation_is_released() {
    let _guard = serialized().await;
    let (_root, repo_path, canonical, common) = enrolled_repository();
    let leases = owner().leases();
    let session = match leases.open_session("AgentQ") {
        Ok(session) => session,
        Err(error) => panic!("failed to open lease session: {error}"),
    };
    let authority = Arc::new(FixtureAuthority { canonical, common });
    let handle = match leases.register_worktree(authority) {
        Ok(handle) => handle,
        Err(error) => panic!("failed to register worktree: {error}"),
    };
    let worker = match leases.acquire(&session, &handle, "run-285", Duration::from_millis(1)) {
        Ok(worker) => worker,
        Err(error) => panic!("failed to acquire lease: {error}"),
    };
    tokio::time::sleep(Duration::from_millis(75)).await;

    let listed = match list_agent_worktree_leases(repo_path.clone()).await {
        Ok(listed) => listed,
        Err(error) => panic!("expected a listing, got {error:?}"),
    };
    assert_eq!(listed.len(), 1, "expired lease still reserves the worktree: {listed:?}");
    assert_eq!(listed[0].status, AgentLeaseStatus::Expired);

    drop(worker);
    let released = list_agent_worktree_leases(repo_path.clone()).await.unwrap();
    assert!(released.is_empty(), "released lease must leave the listing: {released:?}");

    drop(session);
}

#[tokio::test]
async fn lease_listing_outside_session_repositories_is_refused_with_the_scope_error() {
    let _guard = serialized().await;
    let root = match tempfile::tempdir() {
        Ok(root) => root,
        Err(error) => panic!("failed to create tempdir: {error}"),
    };
    git(root.path(), &["init", "-b", "main"]);
    let path = match root.path().canonicalize() {
        Ok(path) => path,
        Err(error) => panic!("failed to canonicalize {}: {error}", root.path().display()),
    };
    let repo_path = match path.to_str() {
        Some(text) => text.to_owned(),
        None => panic!("fixture repository path is not UTF-8"),
    };

    let _ = owner();
    let result = list_agent_worktree_leases(repo_path.clone()).await;
    let error = match result {
        Err(error) => error,
        Ok(listed) => panic!("expected a scope refusal, got {listed:?}"),
    };
    let expected =
        ngg::error::IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None });
    assert_eq!(error, expected);
}

#[tokio::test]
async fn breaking_a_lease_with_a_stale_lease_id_is_refused_and_leaves_the_current_lease_intact() {
    let _guard = serialized().await;
    let (_root, repo_path, canonical, common) = enrolled_repository();
    let leases = owner().leases();
    let authority = Arc::new(FixtureAuthority { canonical, common });
    let handle = match leases.register_worktree(authority) {
        Ok(handle) => handle,
        Err(error) => panic!("failed to register worktree: {error}"),
    };

    let first_session = match leases.open_session("AgentQ") {
        Ok(session) => session,
        Err(error) => panic!("failed to open lease session: {error}"),
    };
    let first_worker =
        match leases.acquire(&first_session, &handle, "run-286", Duration::from_secs(600)) {
            Ok(worker) => worker,
            Err(error) => panic!("failed to acquire first lease: {error}"),
        };
    let stale_id = first_worker.id().to_hex();
    drop(first_worker);
    drop(first_session);

    let second_session = match leases.open_session("AgentQ") {
        Ok(session) => session,
        Err(error) => panic!("failed to open lease session: {error}"),
    };
    let second_worker =
        match leases.acquire(&second_session, &handle, "run-287", Duration::from_secs(600)) {
            Ok(worker) => worker,
            Err(error) => panic!("failed to acquire second lease: {error}"),
        };

    let result = break_agent_worktree_lease(repo_path.clone(), stale_id.clone()).await;
    let error = match result {
        Err(error) => error,
        Ok(()) => panic!("expected the stale lease id to be refused"),
    };
    let expected =
        ngg::error::IpcError::from(shared_errors::Error::AgentLeaseNotFound { lease_id: stale_id });
    assert_eq!(error, expected);

    match second_worker.checkpoint() {
        Ok(()) => (),
        Err(error) => panic!("second lease must survive a stale break attempt, got {error:?}"),
    }

    drop(second_worker);
    drop(second_session);
}

#[tokio::test]
async fn breaking_a_lease_fences_the_worker_without_freeing_the_reservation() {
    let _guard = serialized().await;
    let (_root, repo_path, canonical, common) = enrolled_repository();
    let leases = owner().leases();
    let session = match leases.open_session("AgentQ") {
        Ok(session) => session,
        Err(error) => panic!("failed to open lease session: {error}"),
    };
    let authority = Arc::new(FixtureAuthority { canonical, common });
    let handle = match leases.register_worktree(authority) {
        Ok(handle) => handle,
        Err(error) => panic!("failed to register worktree: {error}"),
    };
    let worker = match leases.acquire(&session, &handle, "run-288", Duration::from_secs(600)) {
        Ok(worker) => worker,
        Err(error) => panic!("failed to acquire lease: {error}"),
    };
    let lease_id = worker.id().to_hex();

    if let Err(error) = break_agent_worktree_lease(repo_path.clone(), lease_id).await {
        panic!("expected the break to succeed, got {error:?}");
    }

    match worker.checkpoint() {
        Err(LeaseError::Fenced) => (),
        other => panic!("expected the agent's next checkpoint to be fenced, got {other:?}"),
    }
    match worker.cancellation_requested() {
        Ok(true) => (),
        other => panic!("expected cancellation_requested to observe the break, got {other:?}"),
    }

    let listed = match list_agent_worktree_leases(repo_path.clone()).await {
        Ok(listed) => listed,
        Err(error) => panic!("expected a listing, got {error:?}"),
    };
    assert_eq!(listed.len(), 1, "a broken lease still reserves the worktree: {listed:?}");
    assert_eq!(listed[0].status, AgentLeaseStatus::Broken);

    match leases.reserve_repository(&handle) {
        Err(LeaseError::OccupiedByAgent { .. }) => (),
        other => panic!(
            "known limitation: break_lease fences the agent but does not evict its \
             reservation, so the worktree must still refuse new mutations until the \
             agent's own WorkerLease drops; got {other:?}"
        ),
    }

    drop(worker);
    let released = list_agent_worktree_leases(repo_path.clone()).await.unwrap();
    assert!(released.is_empty(), "released lease must leave the listing: {released:?}");
    drop(session);
}
