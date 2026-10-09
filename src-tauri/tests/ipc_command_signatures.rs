mod ipc_registration {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/ipc_registration.rs"));
}

const MINIMUM_COMMAND_POPULATION: usize = 300;
const EXPECTED_LIST_BUS_INBOX_SIGNATURE_COUNT: usize = 1;
const LIST_BUS_INBOX_SIGNATURE: &str = "async listBusInbox(request: BusPageRequest) : Promise<Result<BusConversationPage, IpcError>> {";
const EXPECTED_REVIEW_NODE_EXPANSION_SIGNATURE_COUNT: usize = 3;
const COMMAND_SIGNATURE_PREFIX: &str = "async ";
const REVIEW_NODE_EXPANSION_SIGNATURES: [&str; EXPECTED_REVIEW_NODE_EXPANSION_SIGNATURE_COUNT] = [
    "async setReviewNodeExpanded(request: SetReviewNodeExpandedRequest) : Promise<Result<ReviewNodeExpansion, IpcError>> {",
    "async setReviewNodesExpanded(request: SetReviewNodesExpandedRequest) : Promise<Result<ReviewNodeExpansion[], IpcError>> {",
    "async getReviewNodeExpansions(scope: ReviewAnalysisScope, ordinal: number) : Promise<Result<ReviewNodeId[] | null, IpcError>> {",
];

#[test]
fn list_bus_inbox_fixture_uses_conversation_page() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), registered.len());
    let inbox: Vec<&str> =
        signatures.into_iter().filter(|line| line.starts_with("async listBusInbox(")).collect();
    assert_eq!(inbox.len(), EXPECTED_LIST_BUS_INBOX_SIGNATURE_COUNT);
    assert_eq!(inbox, [LIST_BUS_INBOX_SIGNATURE]);
}

#[test]
fn unused_ipc_regression_is_in_the_integration_target() {
    let entrypoint = syn::parse_file(include_str!("ngg/main.rs"))
        .expect("integration test entrypoint must parse");
    let modules: Vec<_> = entrypoint
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Mod(module) => Some(module.ident.to_string()),
            _ => None,
        })
        .collect();
    assert!(modules.len() >= 40, "integration test population changed");
    assert!(modules.iter().any(|name| name == "unused_ipc_commands"));
}

#[test]
fn registered_command_signatures_match_the_specta_export() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let expected: Vec<&str> = include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(expected.len(), registered.len());
    let expansion_signatures: Vec<&str> =
        expected.iter().copied().filter(|line| line.contains("ReviewNode")).collect();
    assert_eq!(expansion_signatures.len(), EXPECTED_REVIEW_NODE_EXPANSION_SIGNATURE_COUNT);
    assert_eq!(expansion_signatures, REVIEW_NODE_EXPANSION_SIGNATURES);

    let exported = ngg::specta_builder()
        .export_str(ngg::specta_typescript_config())
        .expect("registered command export");
    let actual: Vec<&str> =
        exported.lines().filter(|line| line.starts_with(COMMAND_SIGNATURE_PREFIX)).collect();
    assert_eq!(actual.len(), registered.len());

    for (index, (expected, actual)) in expected.iter().zip(&actual).enumerate() {
        assert_eq!(actual, expected, "registered command signature {index}");
    }
}

#[test]
fn registered_command_parser_accepts_paths_and_rejects_invalid_populations() {
    let source =
        "fn fixture() { let _ = tauri_specta::collect_commands![::ipc::r#type, nested::second,]; }";
    assert_eq!(
        ipc_registration::registered_commands(source),
        vec!["type".to_owned(), "second".to_owned()]
    );

    let invalid = [
        "fn fixture() { let _ = tauri_specta::collect_commands![]; }",
        "fn fixture() { let _ = tauri_specta::collect_commands![one::same, two::same]; }",
        "fn fixture() { let _ = tauri_specta::collect_commands![one::r#same, two::same]; }",
        "fn fixture() { let _ = tauri_specta::collect_commands![one::first; }",
    ];
    assert!(invalid.len() >= 3);
    for source in invalid {
        assert!(
            std::panic::catch_unwind(|| ipc_registration::registered_commands(source)).is_err()
        );
    }
}
