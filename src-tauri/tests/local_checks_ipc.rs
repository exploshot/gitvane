use crate::common;
use agents::ContainedWorkerBackend;
use shared_types::{
    ListLocalCheckDefinitionsRequest, LocalCheckDefinition, LocalCheckRunRefusal,
    LocalCheckVerdict, LocalCommitOid, LocalPullRequestId, LocalRepositoryIdentity,
    PutLocalCheckDefinitionRequest, RemoveLocalCheckDefinitionRequest, RunLocalChecksOutcome,
    RunLocalChecksRequest,
};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tauri::Manager;
use tokio::sync::Notify;
use workspace_runtime::local_checks::LocalCheckGuest;

const REPOSITORY_PATH: &str = "/fixture/repository";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PR_ID: &str = "local-pr";
const CHECK_NAME: &str = "lint";
const CHECK_PROGRAM: &str = "cargo";
const DEFINITION_PROGRAM: &str = "sh";
const UNSUPPORTED_DEFINITION_CASES: usize = 4;
const GUEST_SHELL_PATH: &str = "/bin/sh";
const CHECK_TIMEOUT_SECS: u64 = 60;
const GUEST_WAIT_SECS: u64 = 15;
const COMMAND_WAIT_SECS: u64 = 5;
const SLOT_ISOLATED_TEST: &str =
    "local_checks_ipc::local_check_guest_wait_does_not_hold_repository_mutation_slot";
const CANCELLATION_ISOLATED_TEST: &str =
    "local_checks_ipc::cancelling_local_check_command_stops_before_next_check";
const WORKTREE_GATE_ISOLATED_TEST: &str =
    "local_checks_ipc::local_check_worktree_ref_writes_wait_for_repository_mutations";

struct UnsupportedGuest;

struct ChangingGuest {
    lookups: AtomicUsize,
}

struct BlockingGuest {
    reached: Arc<Notify>,
    release: Arc<(Mutex<bool>, Condvar)>,
    finished: Arc<Notify>,
    lookups: Arc<AtomicUsize>,
}

struct PhasedGuest {
    program_reached: Arc<Notify>,
    backend_reached: Arc<Notify>,
    backend_release: Arc<(Mutex<bool>, Condvar)>,
    backend_finished: Arc<Notify>,
}

impl LocalCheckGuest for PhasedGuest {
    fn program_path(&self, _program: &str) -> Option<PathBuf> {
        self.program_reached.notify_one();
        Some(PathBuf::from(GUEST_SHELL_PATH))
    }

    fn backend(
        &self,
        worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, shared_errors::Error> {
        self.backend_reached.notify_one();
        let (lock, wake) = &*self.backend_release;
        let mut released = lock.lock().expect("backend release lock");
        while !*released {
            let (next, timeout) = wake
                .wait_timeout(released, Duration::from_secs(GUEST_WAIT_SECS))
                .expect("backend release wait");
            if timeout.timed_out() {
                return UnsupportedGuest.backend(worktree_directory);
            }
            released = next;
        }
        self.backend_finished.notify_one();
        UnsupportedGuest.backend(worktree_directory)
    }
}

impl Drop for BlockingGuest {
    fn drop(&mut self) {
        self.finished.notify_one();
    }
}

impl LocalCheckGuest for BlockingGuest {
    fn program_path(&self, _program: &str) -> Option<PathBuf> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        self.reached.notify_one();
        let (lock, wake) = &*self.release;
        let mut released = lock.lock().expect("release lock");
        while !*released {
            let (guard, timeout) = wake
                .wait_timeout(released, Duration::from_secs(GUEST_WAIT_SECS))
                .expect("release wait");
            if timeout.timed_out() {
                return None;
            }
            released = guard;
        }
        None
    }

    fn backend(
        &self,
        worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, shared_errors::Error> {
        UnsupportedGuest.backend(worktree_directory)
    }
}

impl LocalCheckGuest for UnsupportedGuest {
    fn program_path(&self, _program: &str) -> Option<PathBuf> {
        None
    }

    fn backend(
        &self,
        _worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, shared_errors::Error> {
        Ok(Arc::new(agents::microvm::session::MicroVmWorkerBackend::unavailable(
            shared_errors::Error::MicroVmRefused {
                stage: shared_errors::MicroVmStage::Preflight,
                reason: shared_errors::MicroVmRefusal::InsufficientIsolation,
            },
        )))
    }
}

impl LocalCheckGuest for ChangingGuest {
    fn program_path(&self, _program: &str) -> Option<PathBuf> {
        if self.lookups.fetch_add(1, Ordering::SeqCst) == 0 {
            Some(PathBuf::from(GUEST_SHELL_PATH))
        } else {
            None
        }
    }

    fn backend(
        &self,
        _worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, shared_errors::Error> {
        Ok(Arc::new(agents::microvm::session::MicroVmWorkerBackend::unavailable(
            shared_errors::Error::MicroVmRefused {
                stage: shared_errors::MicroVmStage::Preflight,
                reason: shared_errors::MicroVmRefusal::InsufficientIsolation,
            },
        )))
    }
}

fn commit(repository: &git2::Repository, content: &str) -> git2::Oid {
    let path = repository.workdir().expect("workdir").join("fixture.txt");
    std::fs::write(path, content).expect("write fixture");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("fixture.txt")).expect("stage fixture");
    index.write().expect("write index");
    let tree = repository.find_tree(index.write_tree().expect("write tree")).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let parents = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents = parents.iter().collect::<Vec<_>>();
    repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parents)
        .expect("commit")
}

fn fixture() -> (tempfile::TempDir, Arc<store::SqlStore>, RunLocalChecksRequest) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository_path = directory.path().join("repo");
    std::fs::create_dir(&repository_path).expect("repository directory");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let base = commit(&repository, "base");
    let head = commit(&repository, "head");
    let path = repository_path.to_str().expect("repository path");
    let id = git_engine::LocalPullRequestId::parse(PR_ID).expect("pull request id");
    let created = git_engine::create_local_pull_request(
        path,
        &git_engine::CreateLocalPullRequestRequest {
            id,
            title: "Fixture review".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create pull request");
    assert!(matches!(created, git_engine::CreateLocalPullRequestOutcome::Created(_)));
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let request = RunLocalChecksRequest {
        repository_path: path.to_owned(),
        id: LocalPullRequestId::new(PR_ID),
        expected_head_oid: LocalCommitOid::new(head.to_string()),
    };
    (directory, store, request)
}

fn common_identity(path: &Path) -> LocalRepositoryIdentity {
    let common = git_engine::repository_identity(path.to_str().expect("repository UTF-8"))
        .expect("common Git directory");
    LocalRepositoryIdentity::new(common.to_str().expect("common UTF-8"))
}

async fn latest(
    store: &store::SqlStore,
    request: &RunLocalChecksRequest,
) -> Option<shared_types::LocalCheckRun> {
    store
        .latest_local_check_run(
            LocalRepositoryIdentity::new(&request.repository_path),
            request.id.clone(),
            request.expected_head_oid.clone(),
        )
        .await
        .expect("latest run")
}

async fn run_with_guest(
    request: RunLocalChecksRequest,
    store: Arc<store::SqlStore>,
    guest: Arc<dyn LocalCheckGuest>,
) -> Result<RunLocalChecksOutcome, ngg::error::IpcError> {
    let repo_path = request.repository_path.clone();
    let admitted =
        ngg::ipc::dispatch::run_custom_repository_mutation(repo_path, |path, checkpoint| {
            checkpoint()?;
            Ok(path)
        })
        .await;
    ngg::local_check_commands::run_admitted_local_checks(request, store, Some(guest), admitted)
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_ipc_reports_unavailable_without_vm() {
    let (_directory, store, request) = fixture();
    let store_for_run = Arc::clone(&store);
    let request_for_run = request.clone();
    let result = tokio::task::spawn_blocking(move || {
        ngg::local_check_commands::run_local_checks_impl(
            Path::new(&request_for_run.repository_path),
            store_for_run.as_ref(),
            request_for_run.clone(),
            None,
        )
    })
    .await
    .expect("run task")
    .expect("local check outcome");
    let RunLocalChecksOutcome::Started { run } = result else {
        panic!("expected unavailable check report");
    };
    assert_eq!(run.checks.len(), 4);
    assert!(
        run.checks.iter().all(|check| matches!(
            check.status,
            shared_types::LocalCheckStatus::Unavailable { .. }
        ))
    );
    assert!(matches!(run.verdict, LocalCheckVerdict::Red { .. }));
    assert_eq!(latest(&store, &request).await, Some(run));
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_ipc_records_only_settled_run() {
    let (_directory, store, request) = fixture();
    let identity = LocalRepositoryIdentity::new(&request.repository_path);
    store
        .put_local_check_definition(
            identity.clone(),
            LocalCheckDefinition {
                name: CHECK_NAME.to_owned(),
                program: CHECK_PROGRAM.to_owned(),
                args: Vec::new(),
                timeout_secs: CHECK_TIMEOUT_SECS,
            },
        )
        .await
        .expect("definition");
    let store_for_run = Arc::clone(&store);
    let request_for_run = request.clone();
    let refused = tokio::task::spawn_blocking(move || {
        let guest = UnsupportedGuest;
        ngg::local_check_commands::run_local_checks_impl(
            Path::new(&request_for_run.repository_path),
            store_for_run.as_ref(),
            request_for_run.clone(),
            Some(&guest),
        )
    })
    .await
    .expect("run task")
    .expect("unsupported outcome");
    let RunLocalChecksOutcome::Started { run } = refused else {
        panic!("expected unavailable check report");
    };
    assert_eq!(run.checks.len(), 5);
    assert!(
        run.checks.iter().all(|check| matches!(
            check.status,
            shared_types::LocalCheckStatus::Unavailable { .. }
        ))
    );
    assert_eq!(latest(&store, &request).await, Some(run));
    store
        .remove_local_check_definition(identity, CHECK_NAME.to_owned())
        .await
        .expect("remove definition");
    let store_for_run = Arc::clone(&store);
    let request_for_run = request.clone();
    let started = tokio::task::spawn_blocking(move || {
        let guest = UnsupportedGuest;
        ngg::local_check_commands::run_local_checks_impl(
            Path::new(&request_for_run.repository_path),
            store_for_run.as_ref(),
            request_for_run.clone(),
            Some(&guest),
        )
    })
    .await
    .expect("run task")
    .expect("settled outcome");
    let RunLocalChecksOutcome::Started { run } = started else {
        panic!("expected settled run");
    };
    assert!(matches!(run.verdict, LocalCheckVerdict::Red { .. }));
    assert_eq!(run.checks.len(), 4);
    assert_eq!(latest(&store, &request).await, Some(run));
}
const FILE_NAME: &str = "tracked.txt";
const FILE_CONTENT: &[u8] = b"fixture\n";
const AUTHOR: &str = "GitVane";
const EMAIL: &str = "checks@gitvane.invalid";
const TITLE: &str = "Check fixture";
const TIMEOUT_SECS: u64 = 60;
const ISOLATED_TEST: &str =
    "local_checks_ipc::local_check_ipc_missing_vm_and_repository_report_unavailable";

#[tokio::test]
async fn local_check_ipc_missing_vm_and_repository_report_unavailable() {
    if common::delegated_to_isolated_process(ISOLATED_TEST) {
        return;
    }
    let root = tempfile::tempdir().expect("temporary root");
    let path = root.path().join("repository");
    let repository = git2::Repository::init(&path).expect("repository");
    std::fs::write(path.join(FILE_NAME), FILE_CONTENT).expect("fixture file");
    let mut index = repository.index().expect("index");
    index.add_path(std::path::Path::new(FILE_NAME)).expect("stage");
    index.write().expect("index write");
    let tree_oid = index.write_tree().expect("tree oid");
    let tree = repository.find_tree(tree_oid).expect("tree");
    let signature = git2::Signature::now(AUTHOR, EMAIL).expect("signature");
    let head = repository
        .commit(Some("HEAD"), &signature, &signature, TITLE, &tree, &[])
        .expect("commit")
        .to_string();
    let path = path.canonicalize().expect("canonical repository");
    let path_text = path.to_str().expect("repository UTF-8").to_owned();
    let identity = common_identity(&path);
    let pr_id = git_engine::LocalPullRequestId::parse(PR_ID).expect("PR id");
    git_engine::create_local_pull_request(
        &path_text,
        &git_engine::CreateLocalPullRequestRequest {
            id: pr_id,
            title: TITLE.to_owned(),
            base: head.clone(),
            head: head.clone(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("local PR");
    ngg::ipc::dispatch::grant_repository_to_scope(
        ngg::ipc::dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .expect("repository grant");
    ngg::desktop_workers::initialize().expect("worker authority");
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).expect("store"));
    store
        .put_local_check_definition(
            identity.clone(),
            LocalCheckDefinition {
                name: CHECK_NAME.to_owned(),
                program: "sh".to_owned(),
                args: vec!["-c".to_owned(), "true".to_owned()],
                timeout_secs: TIMEOUT_SECS,
            },
        )
        .await
        .expect("definition");
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&store)));
    let outcome = ngg::local_check_commands::run_local_checks_with_runtime(
        RunLocalChecksRequest {
            repository_path: path_text.clone(),
            id: LocalPullRequestId::new(PR_ID),
            expected_head_oid: LocalCommitOid::new(head.as_str()),
        },
        app.state::<Arc<store::SqlStore>>(),
        app.handle().clone(),
    )
    .await
    .expect("run local checks command");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected unavailable check report");
    };
    assert_eq!(run.checks.len(), 5);
    assert!(
        run.checks.iter().all(|check| matches!(
            check.status,
            shared_types::LocalCheckStatus::Unavailable { .. }
        ))
    );
    assert_eq!(
        store
            .latest_local_check_run(
                identity,
                LocalPullRequestId::new(PR_ID),
                LocalCommitOid::new(head.as_str()),
            )
            .await
            .expect("latest run"),
        Some(run)
    );
    let ungranted = ngg::local_check_commands::run_local_checks_with_runtime(
        RunLocalChecksRequest {
            repository_path: root
                .path()
                .join("ungranted")
                .to_str()
                .expect("ungranted path")
                .to_owned(),
            id: LocalPullRequestId::new(PR_ID),
            expected_head_oid: LocalCommitOid::new(head.as_str()),
        },
        app.state::<Arc<store::SqlStore>>(),
        app.handle().clone(),
    )
    .await
    .expect_err("missing ungranted repository must remain denied");
    assert_eq!(ungranted.code, ngg::error::IpcErrorCode::RepositoryNotInSession);
    drop(tree);
    drop(repository);
    std::fs::remove_dir_all(&path).expect("remove granted repository");
    let unavailable = ngg::local_check_commands::run_local_checks_with_runtime(
        RunLocalChecksRequest {
            repository_path: path_text,
            id: LocalPullRequestId::new(PR_ID),
            expected_head_oid: LocalCommitOid::new(head.as_str()),
        },
        app.state::<Arc<store::SqlStore>>(),
        app.handle().clone(),
    )
    .await
    .expect("missing granted repository report");
    let RunLocalChecksOutcome::Started { run } = unavailable else {
        panic!("expected missing repository report");
    };
    assert_eq!(run.checks.len(), 5);
    assert!(
        run.checks.iter().all(|check| matches!(
            check.status,
            shared_types::LocalCheckStatus::Unavailable { .. }
        ))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_ipc_uses_each_preflight_program_once() {
    let (_directory, store, request) = fixture();
    let identity = LocalRepositoryIdentity::new(&request.repository_path);
    store
        .put_local_check_definition(
            identity,
            LocalCheckDefinition {
                name: CHECK_NAME.to_owned(),
                program: CHECK_PROGRAM.to_owned(),
                args: Vec::new(),
                timeout_secs: CHECK_TIMEOUT_SECS,
            },
        )
        .await
        .expect("definition");
    let guest = Arc::new(ChangingGuest { lookups: AtomicUsize::new(0) });
    let run_guest = Arc::clone(&guest);
    let run_store = Arc::clone(&store);
    let run_request = request.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        ngg::local_check_commands::run_local_checks_impl(
            Path::new(&run_request.repository_path),
            run_store.as_ref(),
            run_request.clone(),
            Some(run_guest.as_ref()),
        )
    })
    .await
    .expect("run task")
    .expect("outcome");
    assert_eq!(guest.lookups.load(Ordering::SeqCst), 1);
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected settled run");
    };
    assert_eq!(run.checks.len(), 5);
    assert!(matches!(run.checks[4].status, shared_types::LocalCheckStatus::LaunchFailed { .. }));
    assert!(latest(&store, &request).await.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn unavailable_report_does_not_read_replacement_repository() {
    let (root, store, mut request) = fixture();
    let path = Path::new(&request.repository_path);
    std::fs::write(path.join("Cargo.toml"), "[package]\nname='replacement'\nversion='1.0.0'\n")
        .expect("replacement manifest");
    let repository = git2::Repository::open(path).expect("repository");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("Cargo.toml")).expect("stage manifest");
    index.write().expect("write index");
    let tree = repository.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let parent = repository.head().expect("head").peel_to_commit().expect("parent");
    let head = repository
        .commit(Some("HEAD"), &signature, &signature, "manifest", &tree, &[&parent])
        .expect("commit manifest");
    request.expected_head_oid = LocalCommitOid::new(head.to_string());
    drop(index);
    drop(tree);
    drop(parent);
    drop(repository);
    let replacement = root.path().join("replacement");
    let cloned = git2::Repository::clone(&request.repository_path, &replacement)
        .expect("replacement repository");
    drop(cloned);
    std::fs::remove_dir_all(path).expect("remove original repository");
    std::fs::rename(&replacement, path).expect("install replacement repository");
    let readable = workspace_runtime::local_checks::run_review_check_suite_contained(
        &request.repository_path,
        PR_ID,
        request.expected_head_oid.as_str(),
        Vec::new(),
        None,
    )
    .await
    .expect("replacement check data");
    let RunLocalChecksOutcome::Started { run: replacement_run } = readable else {
        panic!("expected replacement check data");
    };
    assert!(!replacement_run.checks[2].output_excerpt.is_empty());
    let outcome = ngg::local_check_commands::run_admitted_local_checks(
        request.clone(),
        Arc::clone(&store),
        None,
        Err(ngg::error::IpcError::from(shared_errors::Error::RepositoryPathUnavailable {
            path: path.to_path_buf(),
        })),
    )
    .await
    .expect("unavailable report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected unavailable report");
    };
    assert_eq!(run.checks.len(), 4);
    assert!(run.checks.iter().all(|check| {
        matches!(check.status, shared_types::LocalCheckStatus::Unavailable { .. })
            && check.output_excerpt.is_empty()
    }));
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_guest_wait_does_not_hold_repository_mutation_slot() {
    if common::delegated_to_isolated_process(SLOT_ISOLATED_TEST) {
        return;
    }
    let (_root, store, mut request) = fixture();
    let canonical = Path::new(&request.repository_path).canonicalize().expect("canonical path");
    request.repository_path = canonical.to_str().expect("repository UTF-8").to_owned();
    let path = canonical.as_path();
    ngg::ipc::dispatch::grant_repository_to_scope(
        ngg::ipc::dispatch::repository_identity_from_directory(path).expect("identity"),
        path,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .expect("repository grant");
    ngg::desktop_workers::initialize().expect("worker authority");
    store
        .put_local_check_definition(
            common_identity(path),
            LocalCheckDefinition {
                name: CHECK_NAME.to_owned(),
                program: CHECK_PROGRAM.to_owned(),
                args: Vec::new(),
                timeout_secs: CHECK_TIMEOUT_SECS,
            },
        )
        .await
        .expect("definition");
    let reached = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let finished = Arc::new(Notify::new());
    let lookups = Arc::new(AtomicUsize::new(0));
    let guest: Arc<dyn LocalCheckGuest> = Arc::new(BlockingGuest {
        reached: Arc::clone(&reached),
        release: Arc::clone(&release),
        finished,
        lookups: Arc::clone(&lookups),
    });
    let run_store = Arc::clone(&store);
    let run_request = request.clone();
    let running = tokio::spawn(async move { run_with_guest(run_request, run_store, guest).await });
    tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), reached.notified())
        .await
        .expect("guest check started");
    let mutation = ngg::ipc::dispatch::run_custom_repository_mutation(
        request.repository_path.clone(),
        |_, checkpoint| {
            checkpoint()?;
            Ok(())
        },
    );
    let mutation_result =
        tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), mutation).await;
    {
        let (lock, wake) = &*release;
        *lock.lock().expect("release lock") = true;
        wake.notify_one();
    }
    mutation_result.expect("mutation slot released").expect("mutation completed");
    let outcome = running.await.expect("check task").expect("check report");
    assert!(matches!(outcome, RunLocalChecksOutcome::Started { .. }));
    assert_eq!(lookups.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_worktree_ref_writes_wait_for_repository_mutations() {
    if common::delegated_to_isolated_process(WORKTREE_GATE_ISOLATED_TEST) {
        return;
    }
    let (_root, store, mut request) = fixture();
    let canonical = Path::new(&request.repository_path).canonicalize().expect("canonical path");
    request.repository_path = canonical.to_str().expect("repository UTF-8").to_owned();
    ngg::ipc::dispatch::grant_repository_to_scope(
        ngg::ipc::dispatch::repository_identity_from_directory(&canonical).expect("identity"),
        &canonical,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .expect("repository grant");
    ngg::desktop_workers::initialize().expect("worker authority");
    store
        .put_local_check_definition(
            common_identity(&canonical),
            LocalCheckDefinition {
                name: CHECK_NAME.to_owned(),
                program: CHECK_PROGRAM.to_owned(),
                args: Vec::new(),
                timeout_secs: CHECK_TIMEOUT_SECS,
            },
        )
        .await
        .expect("definition");
    let first_reached = Arc::new(Notify::new());
    let first_release = Arc::new((Mutex::new(false), Condvar::new()));
    let first_reached_for_mutation = Arc::clone(&first_reached);
    let first_release_for_mutation = Arc::clone(&first_release);
    let first_path = request.repository_path.clone();
    let first = tokio::spawn(async move {
        ngg::ipc::dispatch::run_custom_repository_mutation(first_path, move |_, checkpoint| {
            checkpoint()?;
            first_reached_for_mutation.notify_one();
            let (lock, wake) = &*first_release_for_mutation;
            let mut released = lock.lock().expect("first release lock");
            while !*released {
                let (next, timeout) = wake
                    .wait_timeout(released, Duration::from_secs(GUEST_WAIT_SECS))
                    .expect("first release wait");
                if timeout.timed_out() {
                    return Err(shared_errors::Error::ReviewAnalysisCancelled);
                }
                released = next;
            }
            Ok(())
        })
        .await
    });
    tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), first_reached.notified())
        .await
        .expect("first mutation entered");
    let program_reached = Arc::new(Notify::new());
    let backend_reached = Arc::new(Notify::new());
    let backend_release = Arc::new((Mutex::new(false), Condvar::new()));
    let backend_finished = Arc::new(Notify::new());
    let guest: Arc<dyn LocalCheckGuest> = Arc::new(PhasedGuest {
        program_reached: Arc::clone(&program_reached),
        backend_reached: Arc::clone(&backend_reached),
        backend_release: Arc::clone(&backend_release),
        backend_finished: Arc::clone(&backend_finished),
    });
    let run_store = Arc::clone(&store);
    let run_request = request.clone();
    let run_path = canonical.clone();
    let mut running = tokio::spawn(async move {
        ngg::local_check_commands::run_admitted_local_checks(
            run_request,
            run_store,
            Some(guest),
            Ok(run_path),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), program_reached.notified())
        .await
        .expect("guest preflight reached");
    assert_eq!(
        git2::Repository::open(&canonical)
            .expect("repository")
            .worktrees()
            .expect("worktrees")
            .len(),
        0
    );
    {
        let (lock, wake) = &*first_release;
        *lock.lock().expect("first release lock") = true;
        wake.notify_one();
    }
    first.await.expect("first task").expect("first mutation");
    tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), backend_reached.notified())
        .await
        .expect("worktree guest reached");
    assert_eq!(
        git2::Repository::open(&canonical)
            .expect("repository")
            .worktrees()
            .expect("worktrees")
            .len(),
        1
    );
    let second_reached = Arc::new(Notify::new());
    let second_release = Arc::new((Mutex::new(false), Condvar::new()));
    let second_reached_for_mutation = Arc::clone(&second_reached);
    let second_release_for_mutation = Arc::clone(&second_release);
    let second_path = request.repository_path.clone();
    let second = tokio::spawn(async move {
        ngg::ipc::dispatch::run_custom_repository_mutation(second_path, move |_, checkpoint| {
            checkpoint()?;
            second_reached_for_mutation.notify_one();
            let (lock, wake) = &*second_release_for_mutation;
            let mut released = lock.lock().expect("second release lock");
            while !*released {
                let (next, timeout) = wake
                    .wait_timeout(released, Duration::from_secs(GUEST_WAIT_SECS))
                    .expect("second release wait");
                if timeout.timed_out() {
                    return Err(shared_errors::Error::ReviewAnalysisCancelled);
                }
                released = next;
            }
            Ok(())
        })
        .await
    });
    tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), second_reached.notified())
        .await
        .expect("second mutation entered");
    {
        let (lock, wake) = &*backend_release;
        *lock.lock().expect("backend release lock") = true;
        wake.notify_one();
    }
    tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), backend_finished.notified())
        .await
        .expect("guest wait ended");
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut running).await.is_err());
    assert_eq!(
        git2::Repository::open(&canonical)
            .expect("repository")
            .worktrees()
            .expect("worktrees")
            .len(),
        1
    );
    {
        let (lock, wake) = &*second_release;
        *lock.lock().expect("second release lock") = true;
        wake.notify_one();
    }
    second.await.expect("second task").expect("second mutation");
    let outcome = running.await.expect("check task").expect("check report");
    assert!(matches!(outcome, RunLocalChecksOutcome::Started { .. }));
    assert_eq!(
        git2::Repository::open(&canonical)
            .expect("repository")
            .worktrees()
            .expect("worktrees")
            .len(),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_local_check_command_stops_before_next_check() {
    if common::delegated_to_isolated_process(CANCELLATION_ISOLATED_TEST) {
        return;
    }
    let (_root, store, mut request) = fixture();
    let canonical = Path::new(&request.repository_path).canonicalize().expect("canonical path");
    request.repository_path = canonical.to_str().expect("repository UTF-8").to_owned();
    let path = canonical.as_path();
    ngg::ipc::dispatch::grant_repository_to_scope(
        ngg::ipc::dispatch::repository_identity_from_directory(path).expect("identity"),
        path,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .expect("repository grant");
    ngg::desktop_workers::initialize().expect("worker authority");
    for name in ["first", "second"] {
        store
            .put_local_check_definition(
                common_identity(path),
                LocalCheckDefinition {
                    name: name.to_owned(),
                    program: CHECK_PROGRAM.to_owned(),
                    args: Vec::new(),
                    timeout_secs: CHECK_TIMEOUT_SECS,
                },
            )
            .await
            .expect("definition");
    }
    let reached = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let finished = Arc::new(Notify::new());
    let lookups = Arc::new(AtomicUsize::new(0));
    let guest: Arc<dyn LocalCheckGuest> = Arc::new(BlockingGuest {
        reached: Arc::clone(&reached),
        release: Arc::clone(&release),
        finished: Arc::clone(&finished),
        lookups: Arc::clone(&lookups),
    });
    let run_store = Arc::clone(&store);
    let run_request = request.clone();
    let running = tokio::spawn(async move { run_with_guest(run_request, run_store, guest).await });
    tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), reached.notified())
        .await
        .expect("first check started");
    running.abort();
    assert!(running.await.expect_err("cancelled command").is_cancelled());
    {
        let (lock, wake) = &*release;
        *lock.lock().expect("release lock") = true;
        wake.notify_one();
    }
    tokio::time::timeout(Duration::from_secs(COMMAND_WAIT_SECS), finished.notified())
        .await
        .expect("check worker finished");
    assert_eq!(lookups.load(Ordering::SeqCst), 1);
    assert!(latest(&store, &request).await.is_none());
}

#[test]
fn local_check_request_wire_shapes_are_stable() {
    let put = PutLocalCheckDefinitionRequest {
        repository_path: REPOSITORY_PATH.to_owned(),
        definition: LocalCheckDefinition {
            name: "lint".to_owned(),
            program: "cargo".to_owned(),
            args: vec!["clippy".to_owned()],
            timeout_secs: 60,
        },
    };
    let run = RunLocalChecksRequest {
        repository_path: REPOSITORY_PATH.to_owned(),
        id: LocalPullRequestId::new("local-pr"),
        expected_head_oid: LocalCommitOid::new(HEAD),
    };

    let put_value = serde_json::to_value(put).expect("put wire value");
    let run_value = serde_json::to_value(run).expect("run wire value");
    assert_eq!(put_value.as_object().expect("put object").len(), 2);
    assert_eq!(run_value.as_object().expect("run object").len(), 3);
    assert_eq!(put_value["definition"]["timeout_secs"], 60);
    assert_eq!(run_value["expected_head_oid"], HEAD);
}

#[test]
fn moved_head_refusal_is_typed_on_the_wire() {
    let outcome = RunLocalChecksOutcome::Refused {
        reason: LocalCheckRunRefusal::HeadMoved { observed_head_oid: LocalCommitOid::new(HEAD) },
    };
    let value = serde_json::to_value(outcome).expect("refusal wire value");
    assert_eq!(value["kind"], "Refused");
    assert_eq!(value["data"]["reason"]["kind"], "HeadMoved");
    assert_eq!(value["data"]["reason"]["data"]["observedHeadOid"], HEAD);
}

#[test]
fn corrupt_local_pull_request_refusal_is_preserved_as_an_error() {
    let result = ngg::local_check_commands::local_check_refusal(
        git_engine::LocalPullRequestReadRefusal::Corrupt(
            git_engine::LocalPullRequestCorruption::InvalidManifest,
        ),
    );

    assert!(
        matches!(result, Err(shared_errors::Error::Validation { reason }) if reason.contains("corrupt"))
    );
}

fn definition_fixture(granted: bool) -> (tempfile::TempDir, Arc<store::SqlStore>, String) {
    common::initialize_desktop_workers();
    let root = tempfile::tempdir().expect("definition root");
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).expect("definition repository");
    let repository_path = repository_path.canonicalize().expect("canonical definition path");
    if granted {
        ngg::ipc::dispatch::grant_repository_to_scope(
            ngg::ipc::dispatch::repository_identity_from_directory(&repository_path)
                .expect("definition identity"),
            &repository_path,
            ngg::ipc::dispatch::GrantSource::UserDialog,
        )
        .expect("definition repository grant");
    }
    let store = Arc::new(store::open_app_sql_store(&root.path().join("state")).expect("store"));
    let path = repository_path.to_str().expect("definition path UTF-8").to_owned();
    (root, store, path)
}

fn check_definition() -> LocalCheckDefinition {
    LocalCheckDefinition {
        name: CHECK_NAME.to_owned(),
        program: DEFINITION_PROGRAM.to_owned(),
        args: vec!["test".to_owned()],
        timeout_secs: CHECK_TIMEOUT_SECS,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_definition_ipc_upserts_lists_and_removes_in_repository_identity() {
    let (_root, store, path) = definition_fixture(true);
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&store)));
    let mut definition = check_definition();
    ngg::local_check_commands::put_local_check_definition(
        PutLocalCheckDefinitionRequest {
            repository_path: path.clone(),
            definition: definition.clone(),
        },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect("set check definition");
    definition.args = vec!["fmt".to_owned()];
    ngg::local_check_commands::put_local_check_definition(
        PutLocalCheckDefinitionRequest {
            repository_path: path.clone(),
            definition: definition.clone(),
        },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect("replace named check definition");
    let listed = ngg::local_check_commands::list_local_check_definitions(
        ListLocalCheckDefinitionsRequest { repository_path: path.clone() },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect("list check definitions");
    assert!(!listed.is_empty());
    assert_eq!(listed, vec![definition]);
    let persisted = store
        .list_local_check_definitions(common_identity(Path::new(&path)))
        .await
        .expect("canonical definitions");
    assert!(!persisted.is_empty());
    assert_eq!(persisted, listed);
    let remove = RemoveLocalCheckDefinitionRequest {
        repository_path: path.clone(),
        name: CHECK_NAME.to_owned(),
    };
    assert!(
        ngg::local_check_commands::remove_local_check_definition(
            remove.clone(),
            app.state::<Arc<store::SqlStore>>(),
        )
        .await
        .expect("remove check definition")
    );
    assert!(
        !ngg::local_check_commands::remove_local_check_definition(
            remove,
            app.state::<Arc<store::SqlStore>>(),
        )
        .await
        .expect("remove missing check definition")
    );
    let remaining = ngg::local_check_commands::list_local_check_definitions(
        ListLocalCheckDefinitionsRequest { repository_path: path },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect("remaining definitions");
    assert!(!persisted.is_empty());
    assert!(remaining.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_definition_ipc_rejects_invalid_input_without_overwriting() {
    let (_root, store, path) = definition_fixture(true);
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&store)));
    let definition = check_definition();
    ngg::local_check_commands::put_local_check_definition(
        PutLocalCheckDefinitionRequest {
            repository_path: path.clone(),
            definition: definition.clone(),
        },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect("seed valid check");
    let mut invalid_name = definition.clone();
    invalid_name.name.clear();
    let mut invalid_program = definition.clone();
    invalid_program.program.clear();
    let mut invalid_argument = definition.clone();
    invalid_argument.args = vec![String::from(char::from(0))];
    let mut rejected = Vec::new();
    for definition in [invalid_name, invalid_program, invalid_argument] {
        let error = ngg::local_check_commands::put_local_check_definition(
            PutLocalCheckDefinitionRequest { repository_path: path.clone(), definition },
            app.state::<Arc<store::SqlStore>>(),
        )
        .await
        .expect_err("invalid definition refused");
        rejected.push(error.code);
    }
    assert!(rejected.len() >= 3);
    assert!(rejected.iter().all(|code| *code == ngg::error::IpcErrorCode::Validation));
    let listed = ngg::local_check_commands::list_local_check_definitions(
        ListLocalCheckDefinitionsRequest { repository_path: path },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect("valid definitions preserved");
    assert!(!listed.is_empty());
    assert_eq!(listed, vec![definition]);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_definition_ipc_refuses_unsupported_guest_programs_without_overwriting() {
    let (_root, store, path) = definition_fixture(true);
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&store)));
    let definition = check_definition();
    ngg::local_check_commands::put_local_check_definition(
        PutLocalCheckDefinitionRequest {
            repository_path: path.clone(),
            definition: definition.clone(),
        },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect("seed supported check");
    let mut rejected = 0;
    for name in [CHECK_NAME, "new-check"] {
        for program in ["cargo", "other"] {
            let error = ngg::local_check_commands::put_local_check_definition(
                PutLocalCheckDefinitionRequest {
                    repository_path: path.clone(),
                    definition: LocalCheckDefinition {
                        name: name.to_owned(),
                        program: program.to_owned(),
                        ..definition.clone()
                    },
                },
                app.state::<Arc<store::SqlStore>>(),
            )
            .await
            .expect_err("unsupported guest program refused");
            assert_eq!(error.code, ngg::error::IpcErrorCode::Validation);
            assert!(error.message.contains(&format!("{name:?}")));
            assert!(error.message.contains(&format!("{program:?}")));
            assert!(error.message.contains("use \"sh\" instead"));
            rejected += 1;
        }
    }
    assert!(rejected >= UNSUPPORTED_DEFINITION_CASES);
    let listed = ngg::local_check_commands::list_local_check_definitions(
        ListLocalCheckDefinitionsRequest { repository_path: path },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect("supported definition preserved");
    assert!(!listed.is_empty());
    assert_eq!(listed, vec![definition]);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_check_definition_ipc_refuses_ungranted_repositories() {
    let (_root, store, path) = definition_fixture(false);
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&store)));
    let put = ngg::local_check_commands::put_local_check_definition(
        PutLocalCheckDefinitionRequest {
            repository_path: path.clone(),
            definition: check_definition(),
        },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect_err("ungranted set refused");
    let list = ngg::local_check_commands::list_local_check_definitions(
        ListLocalCheckDefinitionsRequest { repository_path: path.clone() },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect_err("ungranted list refused");
    let remove = ngg::local_check_commands::remove_local_check_definition(
        RemoveLocalCheckDefinitionRequest { repository_path: path, name: CHECK_NAME.to_owned() },
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect_err("ungranted remove refused");
    assert_eq!(put.code, ngg::error::IpcErrorCode::RepositoryNotInSession);
    assert_eq!(list.code, ngg::error::IpcErrorCode::RepositoryNotInSession);
    assert_eq!(remove.code, ngg::error::IpcErrorCode::RepositoryNotInSession);
}
