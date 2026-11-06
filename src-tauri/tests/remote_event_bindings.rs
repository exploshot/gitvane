use specta_typescript::{BigIntExportBehavior, Typescript};

#[test]
fn remote_event_export_preserves_decimal_counters_and_catalog_identity() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let declarations: Vec<_> =
        bindings.lines().filter(|line| line.starts_with("export type ")).collect();
    assert!(declarations.len() > 10);
    for name in [
        "RemoteRepositoryEvent",
        "RemoteRepositoryEventKind",
        "RemoteConnectionCatalog",
        "CloneProgressFrame",
        "RemoteCloneFailure",
        "RemoteCloneFailureCode",
    ] {
        let matching: Vec<_> = declarations
            .iter()
            .filter(|line| line.starts_with(&format!("export type {name} =")))
            .collect();
        assert_eq!(matching.len(), 1, "{name}");
    }
    let event = declarations
        .iter()
        .find(|line| line.starts_with("export type RemoteRepositoryEvent ="))
        .unwrap();
    assert!(event.contains("sessionId: string"));
    assert!(event.contains("incarnation: string"));
    let kind = declarations
        .iter()
        .find(|line| line.starts_with("export type RemoteRepositoryEventKind ="))
        .unwrap();
    for counter in ["epoch: string", "sequence: string", "generation: string"] {
        assert!(kind.contains(counter));
    }
    assert!(kind.contains("reconnecting"));
    assert!(kind.contains("reconnected"));
    assert!(kind.contains("stagingJobRegistered"));
    assert!(kind.contains("catalog: RemoteConnectionCatalog"));
}
