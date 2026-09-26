use sha2::{Digest, Sha256};

#[test]
fn commit_outcome_bindings_match_the_recorded_contract() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(ngg::specta_typescript_config(), &output)
        .expect("bindings generated");
    let bindings = std::fs::read(&output).expect("bindings read");
    let text = std::str::from_utf8(&bindings).expect("UTF-8 bindings");
    let outcomes: Vec<_> =
        text.lines().filter(|line| line.starts_with("export type CommitOutcome =")).collect();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(
        outcomes[0],
        "export type CommitOutcome = { commitOid: string; stdout?: string | null; stderr?: string | null }"
    );

    let contract: serde_json::Value =
        serde_json::from_str(include_str!("../../tools/ci/contracts/ipc-bindings-v1.json"))
            .expect("IPC binding contract");
    let byte_length = contract["byteLength"].as_u64().expect("recorded byte length");
    let digest = contract["sha256"].as_str().expect("recorded SHA-256");
    assert_eq!(bindings.len() as u64, byte_length);
    assert_eq!(format!("{:x}", Sha256::digest(&bindings)), digest);
}
