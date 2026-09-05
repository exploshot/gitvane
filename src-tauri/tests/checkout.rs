use std::{
    future::{poll_fn, Future},
    sync::mpsc,
    task::Poll,
    time::Duration,
};

use ngg::{
    error::IpcErrorCode,
    ipc::{
        checkout_branch,
        dispatch::{run_git_operation, GitOperationKind},
    },
};
use shared_types::CheckoutRequest;
use specta_typescript::{BigIntExportBehavior, Typescript};

const TEST_DEADLINE: Duration = Duration::from_secs(10);
const WORKER_DEADLINE: Duration = Duration::from_secs(20);

#[test]
fn checkout_is_registered_with_typed_request_outcome_and_error() {
    let directory = tempfile::tempdir().expect("temporary export directory");
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .expect("registered commands export");
    let bindings = std::fs::read_to_string(output).expect("exported bindings");
    let commands: Vec<_> = bindings.lines().filter(|line| line.starts_with("async ")).collect();
    assert!(commands.len() > 1);
    let checkout: Vec<_> =
        commands.iter().filter(|line| line.starts_with("async checkoutBranch(")).collect();
    assert_eq!(checkout.len(), 1);
    assert!(checkout[0].contains("repoPath: string"));
    assert!(checkout[0].contains("request: CheckoutRequest"));
    assert!(checkout[0].contains("Promise<Result<CheckoutOutcome, IpcError>>"));
    assert!(bindings.contains("export type CheckoutRequest"));
    assert!(bindings.contains("export type CheckoutOutcome"));
    assert!(bindings.contains("TAURI_INVOKE(\"checkout_branch\", { repoPath, request })"));
}

#[tokio::test(flavor = "current_thread")]
async fn checkout_waits_for_the_mutation_lane_and_returns_a_typed_refusal() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let active = tokio::spawn(run_git_operation(GitOperationKind::Mutation, move || {
        started_tx.send(()).expect("mutation starts");
        release_rx.recv_timeout(WORKER_DEADLINE).expect("release mutation");
        Ok(())
    }));
    tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("mutation worker starts")
        .expect("mutation reports start");
    let mut checkout = Box::pin(checkout_branch(
        String::new(),
        CheckoutRequest { target: "refs/heads/main".into() },
    ));
    poll_fn(|context| {
        assert!(checkout.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    release_tx.send(()).expect("release held mutation");
    active.await.expect("mutation task joins").expect("mutation finishes");
    let error = tokio::time::timeout(TEST_DEADLINE, checkout)
        .await
        .expect("checkout receives the released mutation lane")
        .expect_err("empty repository path must fail");
    assert!(matches!(error.code, IpcErrorCode::Repo));
}

#[tokio::test]
async fn checkout_rejects_a_file_without_discovering_its_parent_repository() {
    let file = tempfile::NamedTempFile::new().expect("temporary file");
    assert!(file.path().is_file());
    let error = checkout_branch(
        file.path().to_str().expect("UTF-8 temporary path").into(),
        CheckoutRequest { target: "refs/heads/main".into() },
    )
    .await
    .expect_err("repository path must identify a directory");
    assert!(matches!(error.code, IpcErrorCode::Validation));
}
