use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::run_repository_read;
use shared_types::{DiffContext, DiffContextRequest, DiffLine, DiffTarget};
use workspace_runtime::reads::{ReadOperation, ReadServices};

async fn get_diff_context(
    repo_path: String,
    request: DiffContextRequest,
) -> Result<Vec<DiffLine>, IpcError> {
    let operation = ReadOperation::DiffContext { request };
    let read = run_repository_read(None, repo_path, operation, ReadServices::default(), None);
    Ok(read.await?.into_diff_context()?)
}
use specta_typescript::{BigIntExportBehavior, Typescript};

#[test]
fn context_command_exports_snapshot_request_lines_and_typed_error() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let commands: Vec<_> = bindings.lines().filter(|line| line.starts_with("async ")).collect();
    assert!(!commands.is_empty());
    let context: Vec<_> =
        commands.iter().filter(|line| line.starts_with("async getDiffContext(")).collect();
    assert_eq!(context.len(), 1);
    assert!(context[0].contains("request: DiffContextRequest"));
    assert!(context[0].contains("Promise<Result<DiffLine[], IpcError>>"));
    assert!(bindings.contains("export type DiffContext"));
    assert!(bindings.contains("TAURI_INVOKE(\"get_diff_context\", { repoPath, request, job })"));
}

#[tokio::test]
async fn context_command_rejects_a_file_instead_of_discovering_its_parent_repository() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let request = DiffContextRequest {
        context: DiffContext {
            id: "0".repeat(40),
            target: DiffTarget::WorkdirToIndex,
            old_path_bytes: None,
            new_path_bytes: None,
            old_line_count: 0,
            new_line_count: 0,
        },
        old_start: 1,
        new_start: 1,
        count: 1,
    };
    let error =
        get_diff_context(file.path().to_str().unwrap().to_string(), request).await.unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::RepositoryNotInSession));
}
