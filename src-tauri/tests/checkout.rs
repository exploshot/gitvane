use crate::common;
use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::run_repository_mutation;
use shared_types::{CheckoutOutcome, CheckoutRequest};
use workspace_runtime::mutations::MutationOperation;

async fn checkout_branch(
    repo_path: String,
    request: CheckoutRequest,
) -> Result<CheckoutOutcome, IpcError> {
    let operation = MutationOperation::Checkout { request };
    let checked = run_repository_mutation(None, repo_path, operation, None).await?;
    Ok(checked.into_checkout_branch()?)
}
use specta_typescript::{BigIntExportBehavior, Typescript};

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

#[tokio::test]
async fn checkout_rejects_a_file_without_discovering_its_parent_repository() {
    common::initialize_desktop_workers();
    let file = tempfile::NamedTempFile::new().expect("temporary file");
    assert!(file.path().is_file());
    let error = checkout_branch(
        file.path().to_str().expect("UTF-8 temporary path").into(),
        CheckoutRequest { target: "refs/heads/main".into() },
    )
    .await
    .expect_err("repository path must identify a directory");
    assert!(matches!(error.code, IpcErrorCode::RepositoryNotInSession));
}
