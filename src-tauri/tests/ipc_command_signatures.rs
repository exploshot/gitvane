mod ipc_registration {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/ipc_registration.rs"));
}

const MINIMUM_COMMAND_POPULATION: usize = 300;
const LOCAL_CHECK_DEFINITION_SIGNATURES: [&str; 3] = [
    "async putLocalCheckDefinition(request: PutLocalCheckDefinitionRequest) : Promise<Result<null, IpcError>> {",
    "async listLocalCheckDefinitions(request: ListLocalCheckDefinitionsRequest) : Promise<Result<LocalCheckDefinition[], IpcError>> {",
    "async removeLocalCheckDefinition(request: RemoveLocalCheckDefinitionRequest) : Promise<Result<boolean, IpcError>> {",
];
const REPOSITORY_SETTINGS_SIGNATURES: [&str; 3] = [
    "async getRepositorySettings(repoPath: string) : Promise<Result<RepositorySettings, IpcError>> {",
    "async setRepositorySettings(repoPath: string, structuralMergeEnabled: boolean) : Promise<Result<RepositorySettings, IpcError>> {",
    "async setOsSandboxAgentsEnabled(repoPath: string, enabled: boolean) : Promise<Result<RepositorySettings, IpcError>> {",
];
const EXPECTED_SET_PREVIEW_VIEWPORT_SIGNATURE_COUNT: usize = 1;
const SET_PREVIEW_VIEWPORT_SIGNATURE: &str = "async setPreviewViewport(sessionId: string, bounds: PreviewBounds | null, owner: number) : Promise<Result<null, IpcError>> {";
const REPOSITORY_PR_INSIGHTS_SIGNATURE: &str = "async getRepositoryPrInsights(repoPath: string) : Promise<Result<RepositoryPrInsightsState, IpcError>> {";
const CI_INSIGHTS_SIGNATURE: &str = "async getCiInsights(repository: ProviderRepository, number: number) : Promise<Result<CiInsights, IpcError>> {";
const FLOW_EXECUTION_SIGNATURES: [&str; 7] = [
    "async listFlowExecutions(flowId: string, repoPath: string | null) : Promise<Result<FlowExecution[], IpcError>> {",
    "async getFlowExecution(id: string, repoPath: string | null) : Promise<Result<FlowExecution, IpcError>> {",
    "async getFlowExecutionForRun(runId: string, repoPath: string | null) : Promise<Result<FlowExecution | null, IpcError>> {",
    "async startFlowExecution(flowId: string, version: number, flowPackage: FlowPackage) : Promise<Result<FlowExecution, IpcError>> {",
    "async approveFlowExecution(id: string, expectedRevision: number, repoPath: string | null) : Promise<Result<FlowExecution, IpcError>> {",
    "async rejectFlowExecution(id: string, expectedRevision: number, repoPath: string | null) : Promise<Result<FlowExecution, IpcError>> {",
    "async stopFlowExecution(id: string, expectedRevision: number, repoPath: string | null) : Promise<Result<FlowExecution, IpcError>> {",
];
const CHANGELOG_SIGNATURE: &str = "async getChangelog(repoPath: string, fromRef: string, toRef: string) : Promise<Result<ChangelogReport, IpcError>> {";
const USER_LAYER_SIGNATURES: [&str; 4] = [
    "async getUserLayerStatus() : Promise<Result<UserLayerStatus[], IpcError>> {",
    "async buildUserLayer(request: UserLayerBuildRequest) : Promise<Result<UserLayerStatus, IpcError>> {",
    "async activateUserLayer(name: string) : Promise<Result<UserLayerStatus, IpcError>> {",
    "async removeUserLayer(name: string) : Promise<Result<null, IpcError>> {",
];
const EXPECTED_LIST_BUS_INBOX_SIGNATURE_COUNT: usize = 1;
const LIST_BUS_INBOX_SIGNATURE: &str = "async listBusInbox(request: BusPageRequest) : Promise<Result<BusConversationPage, IpcError>> {";
const EXPECTED_REVIEW_NODE_EXPANSION_SIGNATURE_COUNT: usize = 3;
const COMMAND_SIGNATURE_PREFIX: &str = "async ";
const ADDED_COMMAND_SIGNATURES: [&str; 7] = [
    "async getGuestLayerStatus(job: JobId) : Promise<Result<GuestLayerStatus[], IpcError>> {",
    "async fetchGuestLayer(name: string, job: JobId) : Promise<Result<GuestLayerStatus, IpcError>> {",
    "async removeGuestLayer(name: string | null, job: JobId) : Promise<Result<number, IpcError>> {",
    "async pruneGuestLayers(job: JobId) : Promise<Result<number, IpcError>> {",
    "async getCancellableIssueTrackerPreview(repoPath: string, connectionId: string, issueId: string, requestId: string, refresh: boolean | null) : Promise<Result<TrackerIssueOutcome, IpcError>> {",
    "async warmIssueTrackerPreviews(repoPath: string, connectionId: string, issueIds: string[], requestId: string) : Promise<Result<TrackerIssueOutcome[], IpcError>> {",
    "async cancelIssueTrackerPreview(requestId: string) : Promise<Result<null, IpcError>> {",
];
const GRAPH_INSIGHT_SIGNATURES: [&str; 3] = [
    "async getGraphDateMap(repoPath: string, snapshot: string, job: JobId) : Promise<Result<GraphDateMapOutcome, IpcError>> {",
    "async getGraphDateSelection(repoPath: string, request: GraphDateSelectionRequest, job: JobId) : Promise<Result<GraphDateSelectionOutcome, IpcError>> {",
    "async getGraphHeatRange(repoPath: string, request: GraphHeatRangeRequest, job: JobId) : Promise<Result<GraphHeatRangeOutcome, IpcError>> {",
];
const GUEST_LAYER_COMMAND_NAMES: [&str; 4] =
    ["get_guest_layer_status", "fetch_guest_layer", "remove_guest_layer", "prune_guest_layers"];
const MINIMUM_GUEST_LAYER_COMMAND_POPULATION: usize = 3;
const SHARED_GUEST_DATA_DIR_RESOLVER: &str = "workspace_runtime::data_dir::app_data_dir()";
const REVIEW_NODE_EXPANSION_SIGNATURES: [&str; EXPECTED_REVIEW_NODE_EXPANSION_SIGNATURE_COUNT] = [
    "async setReviewNodeExpanded(request: SetReviewNodeExpandedRequest) : Promise<Result<ReviewNodeExpansion, IpcError>> {",
    "async setReviewNodesExpanded(request: SetReviewNodesExpandedRequest) : Promise<Result<ReviewNodeExpansion[], IpcError>> {",
    "async getReviewNodeExpansions(scope: ReviewAnalysisScope, ordinal: number) : Promise<Result<ReviewNodeId[] | null, IpcError>> {",
];

fn assert_registered_signature_counts(registered: &[String], fixture: &[&str], exported: &[&str]) {
    assert_eq!(fixture.len(), registered.len());
    assert_eq!(exported.len(), registered.len());
}

fn assert_guest_layer_command_population(commands: &[String]) {
    assert!(commands.len() >= MINIMUM_GUEST_LAYER_COMMAND_POPULATION);
    assert_eq!(commands.len(), GUEST_LAYER_COMMAND_NAMES.len());
}

#[test]
fn local_check_definition_commands_have_typed_registered_signatures() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let exported = ngg::specta_builder()
        .export_str(ngg::specta_typescript_config())
        .expect("registered command export");
    let commands: Vec<_> =
        exported.lines().filter(|line| line.starts_with(COMMAND_SIGNATURE_PREFIX)).collect();
    assert!(commands.len() >= MINIMUM_COMMAND_POPULATION);
    let definitions: Vec<_> = commands
        .into_iter()
        .filter(|line| LOCAL_CHECK_DEFINITION_SIGNATURES.contains(line))
        .collect();
    assert!(definitions.len() >= 3);
    assert_eq!(definitions, LOCAL_CHECK_DEFINITION_SIGNATURES);
}

#[test]
fn guest_layer_command_population_rejects_empty_sets() {
    assert!(std::panic::catch_unwind(|| assert_guest_layer_command_population(&[])).is_err());
}

#[test]
fn added_command_signatures_follow_registration_order() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let fixture: Vec<&str> = include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(fixture.len(), registered.len());
    let actual: Vec<_> = fixture
        .iter()
        .copied()
        .filter(|signature| ADDED_COMMAND_SIGNATURES.contains(signature))
        .collect();
    assert!(actual.len() >= 4);
    assert_eq!(actual, ADDED_COMMAND_SIGNATURES);
}

#[test]
fn guest_layer_commands_use_the_shared_data_directory() {
    let source = include_str!("../src/guest_layer_commands.rs");
    let file = syn::parse_file(source).expect("guest layer commands parse");
    let commands: Vec<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some(function.sig.ident.to_string()),
            _ => None,
        })
        .collect();
    assert_guest_layer_command_population(&commands);
    let names: Vec<_> = commands.iter().map(String::as_str).collect();
    assert_eq!(names, GUEST_LAYER_COMMAND_NAMES);
    assert_eq!(source.matches(SHARED_GUEST_DATA_DIR_RESOLVER).count(), commands.len());
    assert!(!source.contains(".app_data_dir()"));
}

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
fn repository_settings_commands_have_scoped_typed_signatures() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), registered.len());
    let settings: Vec<&str> = signatures
        .into_iter()
        .filter(|line| REPOSITORY_SETTINGS_SIGNATURES.contains(line))
        .collect();
    assert_eq!(settings.len(), REPOSITORY_SETTINGS_SIGNATURES.len());
    assert_eq!(settings, REPOSITORY_SETTINGS_SIGNATURES);
}

#[test]
fn preview_viewport_fixture_accepts_hidden_webviews() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), registered.len());
    let viewport: Vec<&str> = signatures
        .into_iter()
        .filter(|line| line.starts_with("async setPreviewViewport("))
        .collect();
    assert_eq!(viewport.len(), EXPECTED_SET_PREVIEW_VIEWPORT_SIGNATURE_COUNT);
    assert_eq!(viewport, [SET_PREVIEW_VIEWPORT_SIGNATURE]);
}

#[test]
fn repository_pr_insights_command_has_a_scoped_typed_signature() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), registered.len());
    let insights: Vec<&str> = signatures
        .into_iter()
        .filter(|line| line.starts_with("async getRepositoryPrInsights("))
        .collect();
    assert_eq!(insights, [REPOSITORY_PR_INSIGHTS_SIGNATURE]);
}

#[test]
fn flow_execution_commands_have_pinned_signatures() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), registered.len());
    let execution: Vec<&str> =
        signatures.into_iter().filter(|line| FLOW_EXECUTION_SIGNATURES.contains(line)).collect();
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
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let expected: Vec<&str> = include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(expected.len(), registered.len());
    assert_eq!(
        expected.iter().filter(|line| **line == REPOSITORY_PR_INSIGHTS_SIGNATURE).count(),
        1
    );
    assert_eq!(expected.iter().filter(|line| **line == CI_INSIGHTS_SIGNATURE).count(), 1);
    assert_eq!(expected.iter().filter(|signature| **signature == CHANGELOG_SIGNATURE).count(), 1);
    let expansion_signatures: Vec<&str> =
        expected.iter().copied().filter(|line| line.contains("ReviewNode")).collect();
    assert_eq!(expansion_signatures.len(), EXPECTED_REVIEW_NODE_EXPANSION_SIGNATURE_COUNT);
    assert_eq!(expansion_signatures, REVIEW_NODE_EXPANSION_SIGNATURES);

    let exported = ngg::specta_builder()
        .export_str(ngg::specta_typescript_config())
        .expect("registered command export");
    let actual: Vec<&str> =
        exported.lines().filter(|line| line.starts_with(COMMAND_SIGNATURE_PREFIX)).collect();
    assert_registered_signature_counts(&registered, &expected, &actual);

    for (index, (expected, actual)) in expected.iter().zip(&actual).enumerate() {
        assert_eq!(actual, expected, "registered command signature {index}");
    }
}

#[test]
fn user_layer_signatures_match_the_registered_order() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), registered.len());
    let user_layers: Vec<&str> =
        signatures.into_iter().filter(|line| USER_LAYER_SIGNATURES.contains(line)).collect();
    assert_eq!(user_layers.len(), USER_LAYER_SIGNATURES.len());
    assert_eq!(user_layers, USER_LAYER_SIGNATURES);
}
#[test]
fn graph_insight_signatures_are_pinned_in_the_registered_order() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    let signatures: Vec<&str> =
        include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(signatures.len(), registered.len());
    let insights = signatures
        .iter()
        .copied()
        .filter(|line| {
            line.starts_with("async getGraphDate") || line.starts_with("async getGraphHeat")
        })
        .collect::<Vec<_>>();
    assert_eq!(insights.len(), GRAPH_INSIGHT_SIGNATURES.len());
    assert_eq!(insights, GRAPH_INSIGHT_SIGNATURES);
}

#[test]
fn registered_command_signature_counts_follow_the_registration_population() {
    let command_population = ipc_registration::registered_source_commands().len();
    assert!(command_population >= MINIMUM_COMMAND_POPULATION);
    let command_names: Vec<String> =
        (0..command_population).map(|index| format!("command_{index:03}")).collect();
    let source = format!(
        "fn fixture() {{ let _ = tauri_specta::collect_commands![{},]; }}",
        command_names.join(",")
    );
    let registered = ipc_registration::registered_commands(&source);
    let signatures: Vec<String> =
        command_names.iter().map(|name| format!("async {name}() : Promise<void> {{")).collect();
    let fixture: Vec<&str> = signatures.iter().map(String::as_str).collect();
    assert_eq!(registered.len(), command_population);
    assert_registered_signature_counts(&registered, &fixture, &fixture);
    assert!(
        std::panic::catch_unwind(|| {
            assert_registered_signature_counts(
                &registered,
                &fixture,
                &fixture[..command_population - 1],
            );
        })
        .is_err()
    );
}

#[test]
fn registered_command_signature_counts_follow_a_synthetic_union() {
    let count = ipc_registration::registered_source_commands().len();
    assert!(count >= MINIMUM_COMMAND_POPULATION);
    let names: Vec<String> = (0..count).map(|index| format!("command_{index:03}")).collect();
    let source = format!(
        "fn fixture() {{ let _ = tauri_specta::collect_commands![{},]; }}",
        names.join(",")
    );
    let registered = ipc_registration::registered_commands(&source);
    let signatures: Vec<String> =
        names.iter().map(|name| format!("async {name}() : Promise<void> {{")).collect();
    let fixture: Vec<&str> = signatures.iter().map(String::as_str).collect();
    assert_eq!(registered.len(), count);
    assert_registered_signature_counts(&registered, &fixture, &fixture);
    assert!(
        std::panic::catch_unwind(|| {
            assert_registered_signature_counts(&registered, &fixture, &fixture[..count - 1]);
        })
        .is_err()
    );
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
