use ngg::{error::IpcErrorCode, ipc::get_diff_context};
use shared_types::{DiffContext, DiffContextRequest, DiffTarget};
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
    assert!(bindings.contains("TAURI_INVOKE(\"get_diff_context\", { repoPath, request })"));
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
    assert!(matches!(error.code, IpcErrorCode::Validation));
}
