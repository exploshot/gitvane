const EXPECTED_COMMAND_COUNT: usize = 361;
const EXPECTED_SET_PREVIEW_VIEWPORT_SIGNATURE_COUNT: usize = 1;
const SET_PREVIEW_VIEWPORT_SIGNATURE: &str = "async setPreviewViewport(sessionId: string, bounds: PreviewBounds | null, owner: number) : Promise<Result<null, IpcError>> {";
const FLOW_EXECUTION_SIGNATURES: [&str; 7] = [
    "async listFlowExecutions(flowId: string) : Promise<Result<FlowExecution[], IpcError>> {",
    "async getFlowExecution(id: string) : Promise<Result<FlowExecution, IpcError>> {",
    "async getFlowExecutionForRun(runId: string) : Promise<Result<FlowExecution | null, IpcError>> {",
    "async startFlowExecution(flowId: string, version: number, package: FlowPackage) : Promise<Result<FlowExecution, IpcError>> {",
    "async approveFlowExecution(id: string, expectedRevision: number) : Promise<Result<FlowExecution, IpcError>> {",
    "async rejectFlowExecution(id: string, expectedRevision: number) : Promise<Result<FlowExecution, IpcError>> {",
    "async stopFlowExecution(id: string, expectedRevision: number) : Promise<Result<FlowExecution, IpcError>> {",
];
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
fn preview_viewport_fixture_accepts_hidden_webviews() {
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), EXPECTED_COMMAND_COUNT);
    let viewport: Vec<&str> = signatures
        .into_iter()
        .filter(|line| line.starts_with("async setPreviewViewport("))
        .collect();
    assert_eq!(viewport.len(), EXPECTED_SET_PREVIEW_VIEWPORT_SIGNATURE_COUNT);
    assert_eq!(viewport, [SET_PREVIEW_VIEWPORT_SIGNATURE]);
}

#[test]
fn flow_execution_commands_have_pinned_signatures() {
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), EXPECTED_COMMAND_COUNT);
    let execution: Vec<&str> = signatures
        .into_iter()
        .filter(|line| FLOW_EXECUTION_SIGNATURES.iter().any(|signature| line == *signature))
        .collect();
    assert_eq!(execution.len(), FLOW_EXECUTION_SIGNATURES.len());
    assert_eq!(execution, FLOW_EXECUTION_SIGNATURES);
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
