use crate::common;
use ngg::error::IpcError;
use ngg::ipc::dispatch::{
    GrantSource, grant_repository_to_scope, repository_identity_from_directory, repository_scope,
    run_repository_review_commit_fetch, run_repository_transport,
};
use shared_errors::Error;
use shared_types::{FetchRequest, PullPolicy, PullRequest, PullStatus, PushRequest};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use workspace_runtime::transport::TransportOperation;

const TTL: Duration = Duration::from_secs(60);
const ISOLATED_TEST: &str = "desktop_transport::desktop_transports_require_owner_and_real_worker_permit_drain_before_effects";
const REVIEW_FETCH_TEST: &str =
    "desktop_transport::missing_review_commits_fetch_through_transport_mutation";
const REVIEW_HEAD_REF: &str = "refs/pull/7/head";
const MISSING_REVIEW_COMMIT_COUNT: usize = 1;
#[derive(Default)]
struct Credentials(AtomicUsize);
impl git_engine::CredentialSource for Credentials {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::GitCredential, Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::MissingCredential {
            host: request.remote().host().to_owned(),
            username: request.username_from_url().map(str::to_owned),
        })
    }
}
struct Repositories(Arc<Credentials>);
impl git_engine::RepositoryCredentials for Repositories {
    fn for_repository(&self, _repository: &Path) -> Arc<dyn git_engine::CredentialSource> {
        self.0.clone()
    }
}
fn git(path: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
fn commit(path: &Path, body: &str) -> String {
    std::fs::write(path.join("file.txt"), body).unwrap();
    git(path, &["add", "file.txt"]);
    git(
        path,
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
    git(path, &["rev-parse", "HEAD"])
}
fn fetch() -> TransportOperation {
    TransportOperation::Fetch {
        request: FetchRequest {
            remote_name: "origin".into(),
            refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".into()],
            prune: false,
            download_tags: false,
        },
    }
}
fn pull() -> TransportOperation {
    TransportOperation::Pull { request: PullRequest { policy: PullPolicy::FastForwardOnly } }
}
fn push(branch_name: &str) -> TransportOperation {
    TransportOperation::Push {
        request: PushRequest {
            remote_name: "origin".into(),
            branch_name: branch_name.into(),
            force: false,
        },
    }
}
fn unchanged(local: &Path, remote: &Path, initial: &str, advanced: &str) {
    assert_eq!(git(local, &["rev-parse", "HEAD"]), initial);
    assert_eq!(git(local, &["rev-parse", "refs/remotes/origin/main"]), initial);
    assert_eq!(git(remote, &["rev-parse", "refs/heads/main"]), advanced);
    assert_eq!(std::fs::read(local.join("file.txt")).unwrap(), b"initial\n");
    assert_eq!(git(local, &["status", "--porcelain"]), "");
    assert_eq!(git(remote, &["for-each-ref", "refs/heads/feature"]), "");
}

#[tokio::test]
async fn missing_review_commits_fetch_through_transport_mutation() {
    if common::delegated_to_isolated_process(REVIEW_FETCH_TEST) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed");
    let remote = root.path().join("remote.git");
    let local = root.path().join("local");
    git(root.path(), &["init", "-b", "main", seed.to_str().unwrap()]);
    let base = commit(&seed, "base\n");
    git(root.path(), &["clone", "--bare", seed.to_str().unwrap(), remote.to_str().unwrap()]);
    git(root.path(), &["clone", remote.to_str().unwrap(), local.to_str().unwrap()]);
    let head = commit(&seed, "review\n");
    git(&seed, &["push", remote.to_str().unwrap(), &format!("HEAD:{REVIEW_HEAD_REF}")]);
    let local = local.canonicalize().unwrap();
    let path = local.to_str().unwrap().to_owned();
    let commits = vec![base, head.clone()];
    let missing = git_engine::missing_review_commits(&path, &commits).unwrap();
    assert_eq!(missing.len(), MISSING_REVIEW_COMMIT_COUNT);
    assert_eq!(missing, vec![head.clone()]);
    grant_repository_to_scope(
        repository_identity_from_directory(&local).unwrap(),
        &local,
        GrantSource::UserDialog,
    )
    .unwrap();
    ngg::desktop_workers::initialize().unwrap();
    let credentials: Arc<dyn git_engine::RepositoryCredentials> =
        Arc::new(Repositories(Arc::new(Credentials::default())));
    let outstanding = run_repository_review_commit_fetch(
        path.clone(),
        git_engine::ReviewCommitFetch {
            remote_name: "origin".to_owned(),
            source_ref: REVIEW_HEAD_REF.to_owned(),
            commit_oids: commits.clone(),
        },
        credentials,
    )
    .await
    .unwrap();
    assert!(outstanding.is_empty());
    assert!(git_engine::missing_review_commits(&path, &commits).unwrap().is_empty());
    assert!(git2::Repository::open(&local).unwrap().find_reference(REVIEW_HEAD_REF).is_err());
}

#[tokio::test]
async fn desktop_transports_require_owner_and_real_worker_permit_drain_before_effects() {
    if common::delegated_to_isolated_process(ISOLATED_TEST) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed");
    let remote = root.path().join("remote.git");
    let local = root.path().join("local");
    git(root.path(), &["init", "-b", "main", seed.to_str().unwrap()]);
    let initial = commit(&seed, "initial\n");
    git(root.path(), &["clone", "--bare", seed.to_str().unwrap(), remote.to_str().unwrap()]);
    git(root.path(), &["clone", remote.to_str().unwrap(), local.to_str().unwrap()]);
    let local = local.canonicalize().unwrap();
    assert_eq!(git(&local, &["remote"]), "origin");
    let advanced = commit(&seed, "advanced\n");
    git(&seed, &["push", remote.to_str().unwrap(), "main"]);
    grant_repository_to_scope(
        repository_identity_from_directory(&local).unwrap(),
        &local,
        GrantSource::UserDialog,
    )
    .unwrap();
    let credentials = Arc::new(Credentials::default());
    let repositories: Arc<dyn git_engine::RepositoryCredentials> =
        Arc::new(Repositories(credentials.clone()));
    let path = local.to_str().unwrap().to_owned();
    let mut missing = Vec::new();
    for operation in [fetch(), pull(), push("main")] {
        missing.push(
            run_repository_transport(None, path.clone(), operation, repositories.clone(), None)
                .await
                .unwrap_err(),
        );
        unchanged(&local, &remote, &initial, &advanced);
    }
    assert_eq!(missing.len(), 3);
    for error in missing {
        assert_eq!(
            error,
            IpcError::from(Error::Validation {
                reason: "desktop worker authority is not initialized".into()
            })
        );
    }
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
    let owner = ngg::desktop_workers::initialize().unwrap();
    let leases = owner.leases();
    let worktree =
        owner.gate().admit_worktree(Arc::new(repository_scope().admit(&local).unwrap())).unwrap();
    let session = leases.open_session("transport-worker").unwrap();
    let worker = leases.acquire(&session, &worktree, "transport-task", TTL).unwrap();
    let permit = worker.begin_mutation().unwrap();
    let feature_tip = git(
        &local,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit-tree",
            "-m",
            "fixture",
            "-p",
            &initial,
            &format!("{initial}^{{tree}}"),
        ],
    );
    git(&local, &["branch", "feature", &feature_tip]);
    let mut failures = Vec::new();
    for operation in [fetch(), pull(), push("feature")] {
        failures.push(
            run_repository_transport(None, path.clone(), operation, repositories.clone(), None)
                .await
                .unwrap_err(),
        );
        unchanged(&local, &remote, &initial, &advanced);
    }
    leases.break_lease(worker.id()).unwrap();
    drop(worker);
    for operation in [fetch(), pull(), push("feature")] {
        failures.push(
            run_repository_transport(None, path.clone(), operation, repositories.clone(), None)
                .await
                .unwrap_err(),
        );
        unchanged(&local, &remote, &initial, &advanced);
    }
    assert_eq!(failures.len(), 6);
    for error in failures {
        assert_eq!(
            error,
            IpcError::from(Error::WorktreeOccupiedByAgent {
                worktree_path: path.clone(),
                owner: "transport-worker".into(),
                task_id: "transport-task".into(),
            })
        );
    }
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
    drop(permit);
    let fetched = run_repository_transport(None, path.clone(), fetch(), repositories.clone(), None)
        .await
        .unwrap()
        .into_fetch_remote()
        .unwrap();
    assert_eq!(fetched.updates.len(), 1);
    assert_eq!(git(&local, &["rev-parse", "refs/remotes/origin/main"]), advanced);
    let pulled = run_repository_transport(None, path.clone(), pull(), repositories.clone(), None)
        .await
        .unwrap()
        .into_pull_branch()
        .unwrap();
    assert_eq!(pulled.status, PullStatus::FastForwarded);
    assert_eq!(git(&local, &["rev-parse", "HEAD"]), advanced);
    assert_eq!(std::fs::read(local.join("file.txt")).unwrap(), b"advanced\n");
    let pushed = commit(&local, "pushed\n");
    run_repository_transport(None, path, push("main"), repositories.clone(), None).await.unwrap();
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/main"]), pushed);
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
}
