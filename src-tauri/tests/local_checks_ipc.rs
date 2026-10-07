use crate::common;
use agents::ContainedWorkerBackend;
use shared_types::{
    LocalCheckDefinition, LocalCheckRunRefusal, LocalCheckVerdict, LocalCommitOid,
    LocalPullRequestId, LocalRepositoryIdentity, PutLocalCheckDefinitionRequest,
    RunLocalChecksOutcome, RunLocalChecksRequest,
};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::Manager;
use workspace_runtime::local_checks::LocalCheckGuest;

const REPOSITORY_PATH: &str = "/fixture/repository";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PR_ID: &str = "local-pr";
const CHECK_NAME: &str = "lint";
const CHECK_PROGRAM: &str = "cargo";
const GUEST_SHELL_PATH: &str = "/bin/sh";
const CHECK_TIMEOUT_SECS: u64 = 60;

struct UnsupportedGuest;

struct ChangingGuest {
    lookups: AtomicUsize,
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
            LocalRepositoryIdentity::new(path_text.as_str()),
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
    assert!(app.manage(ngg::local_check_commands::LocalCheckVmCapability::from_runner(None)));
    let outcome = ngg::local_check_commands::run_local_checks_with_runtime(
        RunLocalChecksRequest {
            repository_path: path_text.clone(),
            id: LocalPullRequestId::new(PR_ID),
            expected_head_oid: LocalCommitOid::new(head.as_str()),
        },
        app.state::<Arc<store::SqlStore>>(),
        app.state::<ngg::local_check_commands::LocalCheckVmCapability>(),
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
                LocalRepositoryIdentity::new(path_text.as_str()),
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
        app.state::<ngg::local_check_commands::LocalCheckVmCapability>(),
        app.handle().clone(),
    )
    .await
    .expect_err("missing ungranted repository must remain denied");
    assert_eq!(ungranted.code, ngg::error::IpcErrorCode::RepositoryNotInSession);
    drop(repository);
    std::fs::remove_dir_all(&path).expect("remove granted repository");
    let unavailable = ngg::local_check_commands::run_local_checks_with_runtime(
        RunLocalChecksRequest {
            repository_path: path_text,
            id: LocalPullRequestId::new(PR_ID),
            expected_head_oid: LocalCommitOid::new(head.as_str()),
        },
        app.state::<Arc<store::SqlStore>>(),
        app.state::<ngg::local_check_commands::LocalCheckVmCapability>(),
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
