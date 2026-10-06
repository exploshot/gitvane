use crate::common;
use shared_types::{
    LocalCheckDefinition, LocalCheckRunRefusal, LocalCheckStatus, LocalCommitOid,
    LocalPullRequestId, LocalRepositoryIdentity, PutLocalCheckDefinitionRequest,
    RunLocalChecksOutcome, RunLocalChecksRequest,
};
use std::sync::Arc;
use tauri::Manager;

const REPOSITORY_PATH: &str = "/fixture/repository";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHECK_NAME: &str = "lint";
const PR_ID: &str = "local-pr";
const FILE_NAME: &str = "tracked.txt";
const FILE_CONTENT: &[u8] = b"fixture\n";
const AUTHOR: &str = "GitVane";
const EMAIL: &str = "checks@gitvane.invalid";
const TITLE: &str = "Check fixture";
const TIMEOUT_SECS: u64 = 60;
const ISOLATED_TEST: &str = "local_checks_ipc::local_check_ipc_missing_vm_does_not_record_run";

#[tokio::test]
async fn local_check_ipc_missing_vm_does_not_record_run() {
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
        panic!("expected attempted local checks");
    };
    assert_eq!(run.checks.len(), 1);
    assert!(matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert!(
        store
            .latest_local_check_run(
                LocalRepositoryIdentity::new(path_text.as_str()),
                LocalPullRequestId::new(PR_ID),
                LocalCommitOid::new(head.as_str()),
            )
            .await
            .expect("latest run")
            .is_none()
    );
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
