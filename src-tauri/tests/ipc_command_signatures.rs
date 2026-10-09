const EXPECTED_COMMAND_COUNT: usize = 336;
const REPOSITORY_PR_INSIGHTS_SIGNATURE: &str =
    "async getRepositoryPrInsights(repoPath: string) : Promise<RepositoryPrInsightsState> {";
const CI_INSIGHTS_SIGNATURE: &str = "async getCiInsights(repository: ProviderRepository, number: number) : Promise<Result<CiInsights, IpcError>> {";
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
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), EXPECTED_COMMAND_COUNT);
    let inbox: Vec<&str> =
        signatures.into_iter().filter(|line| line.starts_with("async listBusInbox(")).collect();
    assert_eq!(inbox.len(), EXPECTED_LIST_BUS_INBOX_SIGNATURE_COUNT);
    assert_eq!(inbox, [LIST_BUS_INBOX_SIGNATURE]);
}

#[test]
fn repository_pr_insights_command_has_a_scoped_typed_signature() {
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), EXPECTED_COMMAND_COUNT);
    let insights: Vec<&str> = signatures
        .into_iter()
        .filter(|line| line.starts_with("async getRepositoryPrInsights("))
        .collect();
    assert_eq!(insights, [REPOSITORY_PR_INSIGHTS_SIGNATURE]);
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
    let expected: Vec<&str> = include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(expected.len(), EXPECTED_COMMAND_COUNT);
    assert_eq!(
        expected.iter().filter(|line| **line == REPOSITORY_PR_INSIGHTS_SIGNATURE).count(),
        1
    );
    assert_eq!(expected.iter().filter(|line| **line == CI_INSIGHTS_SIGNATURE).count(), 1);
    let expansion_signatures: Vec<&str> =
        expected.iter().copied().filter(|line| line.contains("ReviewNode")).collect();
    assert_eq!(expansion_signatures.len(), EXPECTED_REVIEW_NODE_EXPANSION_SIGNATURE_COUNT);
    assert_eq!(expansion_signatures, REVIEW_NODE_EXPANSION_SIGNATURES);

    let exported = ngg::specta_builder()
        .export_str(ngg::specta_typescript_config())
        .expect("registered command export");
    let actual: Vec<&str> =
        exported.lines().filter(|line| line.starts_with(COMMAND_SIGNATURE_PREFIX)).collect();
    assert_eq!(actual.len(), EXPECTED_COMMAND_COUNT);

    for (index, (expected, actual)) in expected.iter().zip(&actual).enumerate() {
        assert_eq!(actual, expected, "registered command signature {index}");
    }
}
