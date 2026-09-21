use std::collections::BTreeMap;

use ngg::dependency_insights_commands::implementation::{require_online, RequestGenerations};
use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{DependencyAnalysisScope, DependencyInsightSettings};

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
        "async fn get_dependency_insight(repo_path: String, scope: DependencyAnalysisScope, selector: DependencyInsightSelector) -> Result<DependencyInsight, IpcError>",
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
    let earlier = requests.begin(&scope("selection", 1)).expect("earlier request");
    let later = requests.begin(&scope("selection", 2)).expect("later request");
    let independent = requests.begin(&scope("other", 1)).expect("independent request");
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

fn scope(selection_id: &str, generation: u32) -> DependencyAnalysisScope {
    DependencyAnalysisScope {
        selection_id: selection_id.to_owned(),
        generation,
        head_revision: "a".repeat(40),
        base_revision: None,
        ecosystems: vec![shared_types::Ecosystem::Npm],
    }
}

#[test]
fn independent_selections_and_same_generation_operations_do_not_supersede_each_other() {
    let requests = RequestGenerations::default();
    let first = requests.begin(&scope("view-a", 1)).expect("first view");
    let second = requests.begin(&scope("view-b", 9)).expect("second view");
    let comparison = requests.begin(&scope("view-a", 1)).expect("same selection comparison");
    requests.checkpoint(&first).expect("analysis survives comparison");
    requests.checkpoint(&second).expect("independent view survives");
    requests.checkpoint(&comparison).expect("comparison survives");
    let newer = requests.begin(&scope("view-a", 2)).expect("new selection generation");
    requests.checkpoint(&first).expect_err("previous generation rejected");
    requests.checkpoint(&comparison).expect_err("comparison belongs to previous selection");
    requests.checkpoint(&second).expect("independent selection remains active");
    drop(newer);
    requests
        .begin(&scope("view-a", 1))
        .expect_err("late older request rejected after newer completed");
}

#[test]
fn request_selection_registry_is_bounded_and_existing_selections_can_advance() {
    use ngg::dependency_insights_commands::implementation::MAX_REQUEST_SELECTIONS;
    let requests = RequestGenerations::default();
    let mut populated = 0;
    for index in 0..MAX_REQUEST_SELECTIONS {
        requests.begin(&scope(&format!("selection-{index}"), 1)).expect("bounded slot");
        populated += 1;
    }
    assert!(populated >= 128);
    requests.begin(&scope("overflow", 1)).expect_err("registry bound");
    requests.begin(&scope("selection-0", 2)).expect("existing selection advances at capacity");
    requests.begin(&scope("invalid/path", 1)).expect_err("invalid identity");
    requests.begin(&scope("selection-0", 0)).expect_err("zero generation");
}

#[test]
fn reports_preserve_mixed_bundle_evidence_and_empty_reports_have_no_provenance() {
    use ngg::dependency_insights_commands::implementation::report;
    use shared_types::*;
    let mut scope = scope("mixed-bundles", 1);
    scope.ecosystems = DEPENDENCY_ECOSYSTEMS.to_vec();
    let mut rows = Vec::new();
    for ecosystem in &scope.ecosystems {
        rows.push(DependencyInsight {
            identity: DependencyIdentity {
                ecosystem: *ecosystem,
                name: "example".to_owned(),
                alias_of: None,
                source: PackageSource::Registry,
                manifest_path: ecosystem.manifest_file_name().to_owned(),
                workspace_root: String::new(),
            },
            declared: DeclaredConstraint {
                raw: "*".to_owned(),
                span: None,
                kind: ConstraintKind::Wildcard,
            },
            resolved: None,
            resolution_state: ResolutionState::Unresolved,
            findings: Vec::new(),
            releases: ReleaseAvailability::default(),
            provenance: match ecosystem {
                Ecosystem::Npm => AdvisoryProvenance {
                    source: AdvisorySourceKind::OsvBulkExport,
                    bundle_revision_sha256: Some("a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
                    fetched_at_millis: Some(1_000),
                    freshness: AdvisoryFreshness::Fresh,
                },
                Ecosystem::CratesIo => AdvisoryProvenance::default(),
            },
            status: DependencyInsightStatus::Unknown,
        });
    }
    let result = report(scope.clone(), rows.clone()).expect("report");
    assert!(result.insights.len() >= 2);
    assert_eq!(result.provenance.len(), 2);
    for row in &rows {
        assert!(result.provenance.contains(&AdvisoryBundleProvenance {
            ecosystem: row.identity.ecosystem,
            provenance: row.provenance.clone(),
        }));
    }
    assert_eq!(result.insights, rows);
    for row in &mut rows {
        row.provenance = AdvisoryProvenance {
            source: AdvisorySourceKind::OsvBulkExport,
            bundle_revision_sha256: Some(
                match row.identity.ecosystem {
                    Ecosystem::Npm => "a",
                    Ecosystem::CratesIo => "b",
                }
                .repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH),
            ),
            fetched_at_millis: Some(1_000),
            freshness: AdvisoryFreshness::Fresh,
        };
    }
    let fresh = report(scope.clone(), rows).expect("distinct fresh bundles");
    assert!(fresh.provenance.len() >= 2);
    assert_ne!(
        fresh.provenance[0].provenance.bundle_revision_sha256,
        fresh.provenance[1].provenance.bundle_revision_sha256
    );
    assert!(fresh
        .provenance
        .iter()
        .all(|bundle| bundle.provenance.freshness == AdvisoryFreshness::Fresh));
    let empty = report(scope, Vec::new()).expect("empty repository");
    assert!(empty.insights.is_empty());
    assert!(empty.provenance.is_empty());
}
