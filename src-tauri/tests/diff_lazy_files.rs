use specta_typescript::{BigIntExportBehavior, Typescript};

#[test]
fn diff_metadata_and_selected_body_have_separate_typed_commands() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .expect("export bindings");
    let bindings = std::fs::read_to_string(output).expect("read bindings");
    let commands: Vec<_> = bindings.lines().filter(|line| line.starts_with("async ")).collect();
    assert!(commands.len() >= 2);
    let list: Vec<_> =
        commands.iter().filter(|line| line.starts_with("async listDiffFiles(")).collect();
    let detail: Vec<_> =
        commands.iter().filter(|line| line.starts_with("async getDiffFile(")).collect();
    assert_eq!(list.len(), 1);
    assert_eq!(detail.len(), 1);
    let stats: Vec<_> =
        commands.iter().filter(|line| line.starts_with("async getDiffFileStats(")).collect();
    assert_eq!(stats.len(), 1);
    assert!(stats[0].contains("paths: string[]"));
    assert!(stats[0].contains("Promise<Result<DiffFileStats[], IpcError>>"));
    assert!(
        bindings.contains("TAURI_INVOKE(\"get_diff_file_stats\", { repoPath, target, paths })")
    );
    assert!(list[0].contains("Promise<Result<DiffFileSummary[], IpcError>>"));
    assert!(detail[0].contains("path: string"));
    assert!(detail[0].contains("Promise<Result<DiffFile, IpcError>>"));
    assert!(bindings.contains("TAURI_INVOKE(\"list_diff_files\", { repoPath, target, job })"));
    assert!(bindings.contains("TAURI_INVOKE(\"get_diff_file\", { repoPath, target, path, job })"));
}
