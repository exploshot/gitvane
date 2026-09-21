use std::collections::BTreeMap;

use ngg::dependency_insights_commands::implementation::{require_online, RequestGenerations};
use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::DependencyInsightSettings;

const EXPECTED_COMMANDS: usize = 6;
const REGISTERED_COMMAND_FLOOR: usize = 200;

#[test]
fn command_signatures_match_the_ipc_bindings_baseline() {
    let baseline: serde_json::Value =
        serde_json::from_str(include_str!("../../tools/ci/contracts/ipc-bindings-v1.json"))
            .expect("bindings baseline");
    let registered = baseline["commands"].as_array().expect("command inventory");
    assert!(registered.len() >= REGISTERED_COMMAND_FLOOR);
    let source = syn::parse_file(include_str!("../src/dependency_insights_commands.rs"))
        .expect("commands parse");
    let functions: BTreeMap<_, _> = source
        .items
        .into_iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
            _ => None,
        })
        .collect();
    assert_eq!(functions.len(), EXPECTED_COMMANDS);
    let signatures = [
        "async fn analyze_dependencies(repo_path: String, scope: DependencyAnalysisScope) -> Result<DependencyInsightReport, IpcError>",
        "async fn get_dependency_insight(repo_path: String, scope: DependencyAnalysisScope, ecosystem: Ecosystem, name: String) -> Result<DependencyInsight, IpcError>",
        "async fn compare_dependencies(repo_path: String, scope: DependencyAnalysisScope) -> Result<DependencyComparison, IpcError>",
        "async fn get_advisory_corpus_status() -> Result<AdvisoryCorpusStatus, IpcError>",
        "async fn sync_advisory_corpus(request: SyncAdvisoryCorpusRequest) -> Result<AdvisoryCorpusStatus, IpcError>",
        "async fn scan_dependencies_online(repo_path: String, scope: DependencyAnalysisScope) -> Result<DependencyInsightReport, IpcError>",
    ];
    for text in signatures {
        let expected: syn::Signature = syn::parse_str(text).expect("frozen signature");
        let name = expected.ident.to_string();
        assert!(registered.iter().any(|command| command.as_str() == Some(&name)));
        let function = functions.get(&name).expect("command definition");
        assert_eq!(
            function.sig.inputs.iter().collect::<Vec<_>>(),
            expected.inputs.iter().collect::<Vec<_>>()
        );
        assert_eq!(function.sig.output, expected.output);
        assert_eq!(function.sig.asyncness, expected.asyncness);
        let Some(syn::Stmt::Expr(syn::Expr::Await(awaited), None)) = function.block.stmts.last()
        else {
            panic!("awaited implementation tail required")
        };
        let syn::Expr::Call(call) = awaited.base.as_ref() else {
            panic!("direct implementation call required")
        };
        let syn::Expr::Path(path) = call.func.as_ref() else {
            panic!("named implementation required")
        };
        assert_eq!(
            path.path.segments.last().expect("implementation name").ident,
            format!("{name}_impl")
        );
    }
}

#[tokio::test]
async fn superseded_request_generation_never_writes_a_later_selection() {
    let requests = RequestGenerations::default();
    let earlier = requests.begin("repo:insight".to_owned()).expect("earlier request");
    let later = requests.begin("repo:insight".to_owned()).expect("later request");
    let independent = requests.begin("other:insight".to_owned()).expect("independent request");
    let (sender, receiver) = tokio::sync::oneshot::channel();
    sender.send("old selection").expect("delayed response");
    let response = receiver.await.expect("delayed response arrives");
    let mut selection = "new selection";
    let refusal = requests.checkpoint(&earlier).expect_err("old generation must be refused");
    if requests.checkpoint(&earlier).is_ok() {
        selection = response;
    }
    assert_eq!(selection, "new selection");
    assert!(matches!(
        refusal,
        Error::DependencyInsights { reason: DependencyInsightsRejection::RequestSuperseded { .. } }
    ));
    requests.checkpoint(&later).expect("later request remains current");
    requests.checkpoint(&independent).expect("independent repository remains current");
    drop(later);
    assert!(
        requests.checkpoint(&earlier).is_err(),
        "dropping newer request must not resurrect old work"
    );
}

#[test]
fn disabled_online_scan_refuses_with_typed_refusal() {
    let settings = DependencyInsightSettings::default();
    let error = require_online(&settings).expect_err("offline default must refuse");
    assert!(matches!(
        error,
        Error::DependencyInsights { reason: DependencyInsightsRejection::OnlineScanDisabled }
    ));
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::DependencyInsightsRejected);
    assert!(ipc.refusal.is_some());
    let enabled_but_offline = DependencyInsightSettings { online_scan_enabled: true, ..settings };
    assert!(matches!(
        require_online(&enabled_but_offline).expect_err("offline takes precedence"),
        Error::DependencyInsights { reason: DependencyInsightsRejection::OnlineScanDisabled }
    ));
}
