use specta_typescript::{BigIntExportBehavior, Typescript};

#[test]
fn commit_identity_is_registered_as_a_nullable_read_contract() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let commands: Vec<_> = bindings.lines().filter(|line| line.starts_with("async ")).collect();
    assert!(commands.len() > 1);
    let identity: Vec<_> =
        commands.iter().filter(|line| line.starts_with("async getCommitIdentity(")).collect();
    assert_eq!(identity.len(), 1);
    assert!(identity[0].contains("repoPath: string"));
    assert!(identity[0].contains("CommitIdentity | null"));
    assert!(bindings.contains("TAURI_INVOKE(\"get_commit_identity\", { repoPath })"));
}
