use std::collections::{BTreeMap, HashMap};

use ngg::dependency_insights_commands::implementation::{RequestGenerations, require_online};
use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::{
    GrantSource, grant_repository_to_scope, remove_repository_grant,
    repository_identity_from_directory,
};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{DependencyAnalysisScope, DependencyInsightSettings};
use std::fs;

const EXPECTED_COMMANDS: usize = 7;
const REGISTERED_COMMAND_FLOOR: usize = 200;
const ABBREVIATED_OID_LENGTH: usize = 8;
const MIN_OID_PREFIX_LENGTH: usize = 4;
const OID_HEX_LENGTH: usize = 40;
const COLLISION_CANDIDATES: usize = 5_000;

#[tokio::test]
async fn dependency_revision_reader_uses_the_worktree_instead_of_the_common_git_directory() {
    let directory = tempfile::tempdir().expect("temporary repository");
    let worktree = directory.path().canonicalize().expect("canonical worktree");
    let repository = git2::Repository::init(&worktree).expect("repository initialized");
    let identity = repository_identity_from_directory(&worktree).expect("repository identity");
    let identity_text = identity.as_str().to_owned();
    grant_repository_to_scope(identity, &worktree, GrantSource::UserDialog)
        .expect("repository admitted");
    fs::write(
        directory.path().join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nunicode-width='0.2'\n",
    )
    .expect("manifest written");
    let mut index = repository.index().expect("index opened");
    index.add_path(std::path::Path::new("Cargo.toml")).expect("manifest added");
    let tree_oid = index.write_tree().expect("tree written");
    let tree = repository.find_tree(tree_oid).expect("tree found");
    let signature = git2::Signature::now("Dependency Test", "dependency@example.test")
        .expect("signature created");
    let oid = repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .expect("commit created");
    let scope = DependencyAnalysisScope {
        selection_id: "worktree-reader".to_owned(),
        generation: 1,
        head_revision: oid.to_string(),
        base_revision: None,
        ecosystems: vec![shared_types::Ecosystem::CratesIo],
    };
    let (_, rows) = ngg::ipc::dispatch::dependency_insights::read_local(
        worktree.to_string_lossy().into_owned(),
        scope.clone(),
    )
    .await
    .expect("worktree revision read");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].identity.name, "unicode-width");
    fs::write(
        directory.path().join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nunicode-width='0.3'\n",
    )
    .expect("updated manifest written");
    index.add_path(std::path::Path::new("Cargo.toml")).expect("updated manifest added");
    let updated_tree_oid = index.write_tree().expect("updated tree written");
    let updated_tree = repository.find_tree(updated_tree_oid).expect("updated tree found");
    let parent = repository.find_commit(oid).expect("base commit found");
    let updated_oid = repository
        .commit(Some("HEAD"), &signature, &signature, "update", &updated_tree, &[&parent])
        .expect("updated commit created");
    let abbreviated = oid.to_string()[..ABBREVIATED_OID_LENGTH].to_owned();
    let mut abbreviated_scope = scope.clone();
    abbreviated_scope.head_revision = updated_oid.to_string()[..ABBREVIATED_OID_LENGTH].to_owned();
    abbreviated_scope.base_revision = Some(abbreviated);
    let (base, head) = ngg::ipc::dispatch::dependency_insights::read_local(
        worktree.to_string_lossy().into_owned(),
        abbreviated_scope,
    )
    .await
    .expect("abbreviated commit revisions resolve to the selected tree");
    assert_eq!(base, rows);
    assert_eq!(head.len(), rows.len());
    assert_eq!(head[0].declared.raw, "0.3");
    let mut seen = HashMap::new();
    let mut collision = None;
    for number in 0..COLLISION_CANDIDATES {
        let candidate = repository
            .commit(
                None,
                &signature,
                &signature,
                &format!("collision {number}"),
                &updated_tree,
                &[&parent],
            )
            .expect("collision candidate created");
        let prefix = candidate.to_string()[..MIN_OID_PREFIX_LENGTH].to_owned();
        if let Some(previous) = seen.insert(prefix.clone(), candidate)
            && previous != candidate
        {
            collision = Some((prefix, previous));
            break;
        }
    }
    assert!(!seen.is_empty());
    let (ambiguous_prefix, branch_oid) = collision.expect("fixture contains an ambiguous prefix");
    let branch_commit = repository.find_commit(branch_oid).expect("branch commit found");
    repository.branch(&ambiguous_prefix, &branch_commit, false).expect("colliding branch created");
    let mut ambiguous_scope = scope.clone();
    ambiguous_scope.head_revision = ambiguous_prefix.clone();
    let ambiguous_error = ngg::ipc::dispatch::dependency_insights::read_local(
        worktree.to_string_lossy().into_owned(),
        ambiguous_scope,
    )
    .await
    .expect_err("ambiguous prefix rejected despite same-named branch");
    assert_eq!(ambiguous_error.code, IpcErrorCode::Validation);
    assert_eq!(
        ambiguous_error.message,
        Error::RevisionAmbiguous { revision: ambiguous_prefix }.to_string()
    );
    for (head_revision, base_revision) in [
        (oid.to_string()[..MIN_OID_PREFIX_LENGTH - 1].to_owned(), None),
        ("g".repeat(OID_HEX_LENGTH), None),
    ] {
        let mut invalid_scope = scope.clone();
        invalid_scope.head_revision = head_revision;
        invalid_scope.base_revision = base_revision;
        let error = ngg::ipc::dispatch::dependency_insights::read_local(
            worktree.to_string_lossy().into_owned(),
            invalid_scope,
        )
        .await
        .expect_err("invalid dependency revision rejected");
        assert_eq!(
            serde_json::to_value(error.code).expect("error code serialized"),
            "revision_invalid"
        );
        assert!(!error.message.contains("manifest"));
    }
    ngg::ipc::dispatch::dependency_insights::read_local(
        repository.path().to_string_lossy().into_owned(),
        scope,
    )
    .await
    .expect_err("common Git directory is not a working-directory input");
    assert!(remove_repository_grant(&identity_text).expect("repository grant removed"));
}

#[test]
fn review_dependency_read_keys_the_complete_analysis_scope() {
    let source = include_str!("../src/ipc/dependency_insights.rs");
    let (_, analysis) = source.split_once("async fn analyze_pair(").expect("analysis entry point");
    let (analysis, _) = analysis.split_once("pub fn report(").expect("analysis boundary");
    assert!(analysis.contains(".run(&scope, move |path|"));
}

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
            syn::Item::Fn(function)
                if function.attrs.iter().any(|attribute| {
                    attribute
                        .path()
                        .segments
                        .iter()
                        .map(|segment| segment.ident.to_string())
                        .eq(["tauri", "command"].map(str::to_owned))
                }) =>
            {
                Some((function.sig.ident.to_string(), function))
            }
            _ => None,
        })
        .collect();
    assert_eq!(functions.len(), EXPECTED_COMMANDS);
    let signatures = [
        "async fn analyze_dependencies(target: DependencyRepositoryTarget, scope: DependencyAnalysisScope, store: State<'_, Arc<store::SqlStore>>, provider: State<'_, Arc<ProviderService>>, service: State<'_, Arc<ReviewRepositoryService>>) -> Result<DependencyInsightReport, IpcError>",
        "async fn get_dependency_insight(target: DependencyRepositoryTarget, scope: DependencyAnalysisScope, selector: DependencyInsightSelector, store: State<'_, Arc<store::SqlStore>>, provider: State<'_, Arc<ProviderService>>, service: State<'_, Arc<ReviewRepositoryService>>) -> Result<DependencyInsight, IpcError>",
        "async fn compare_dependencies(target: DependencyRepositoryTarget, scope: DependencyAnalysisScope, store: State<'_, Arc<store::SqlStore>>, provider: State<'_, Arc<ProviderService>>, service: State<'_, Arc<ReviewRepositoryService>>) -> Result<DependencyComparison, IpcError>",
        "async fn get_advisory_corpus_status() -> Result<AdvisoryCorpusStatus, IpcError>",
        "async fn sync_advisory_corpus(request: SyncAdvisoryCorpusRequest) -> Result<AdvisoryCorpusSyncOutcome, IpcError>",
        "async fn scan_dependencies_online(target: DependencyRepositoryTarget, scope: DependencyAnalysisScope, visible: Vec<DependencyInsightSelector>, store: State<'_, Arc<store::SqlStore>>, provider: State<'_, Arc<ProviderService>>, service: State<'_, Arc<ReviewRepositoryService>>) -> Result<DependencyInsightReport, IpcError>",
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
        let implementation = format!("{name}_impl");
        let assigned_implementation = function.block.stmts.iter().any(|statement| {
            let syn::Stmt::Local(local) = statement else { return false };
            let Some(initializer) = &local.init else { return false };
            let syn::Expr::Try(result) = initializer.expr.as_ref() else { return false };
            let syn::Expr::Await(awaited) = result.expr.as_ref() else { return false };
            let syn::Expr::Call(call) = awaited.base.as_ref() else { return false };
            let syn::Expr::Path(path) = call.func.as_ref() else { return false };
            path.path.segments.last().is_some_and(|segment| segment.ident == implementation)
        });
        let tail_implementation = function.block.stmts.last().is_some_and(|statement| {
            let syn::Stmt::Expr(syn::Expr::Await(awaited), None) = statement else { return false };
            let syn::Expr::Call(call) = awaited.base.as_ref() else { return false };
            let syn::Expr::Path(path) = call.func.as_ref() else { return false };
            path.path.segments.last().is_some_and(|segment| segment.ident == implementation)
        });
        assert!(
            assigned_implementation || tail_implementation,
            "{name} must await {implementation}"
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
fn duplicate_online_scans_for_an_active_generation_are_refused() {
    let requests = RequestGenerations::default();
    let active = requests.begin_online_scan(&scope("online-scan", 1)).expect("first scan");
    let duplicate = requests
        .begin_online_scan(&scope("online-scan", 1))
        .expect_err("duplicate active scan must be refused");
    assert!(matches!(
        duplicate,
        Error::DependencyInsights { reason: DependencyInsightsRejection::RequestSuperseded { .. } }
    ));
    requests.checkpoint(&active).expect("duplicate leaves the first scan current");
    let next_generation = requests
        .begin_online_scan(&scope("online-scan", 2))
        .expect_err("newer generation cannot bypass an active scan");
    assert!(matches!(
        next_generation,
        Error::DependencyInsights { reason: DependencyInsightsRejection::RequestSuperseded { .. } }
    ));
    let other_operation =
        requests.begin(&scope("online-scan", 2)).expect("non-scan operation remains independent");
    requests.checkpoint(&other_operation).expect("other operation remains current");
    drop(active);
    let retried = requests.begin_online_scan(&scope("online-scan", 2)).expect("released scan slot");
    requests.checkpoint(&retried).expect("retried scan remains current");
}

#[test]
fn rejected_newer_online_scan_preserves_active_scan_generation() {
    let requests = RequestGenerations::default();
    let active = requests.begin_online_scan(&scope("online-scan", 1)).expect("first scan");
    let rejected = requests
        .begin_online_scan(&scope("online-scan", 2))
        .expect_err("newer scan cannot replace active scan");
    assert!(matches!(
        rejected,
        Error::DependencyInsights { reason: DependencyInsightsRejection::RequestSuperseded { .. } }
    ));
    requests.checkpoint(&active).expect("rejected scan leaves active generation current");
}

#[test]
fn request_selection_registry_is_bounded_and_existing_selections_can_advance() {
    use ngg::dependency_insights_commands::implementation::MAX_REQUEST_SELECTIONS;
    let requests = RequestGenerations::default();
    let mut active = Vec::new();
    for index in 0..MAX_REQUEST_SELECTIONS {
        active
            .push(requests.begin(&scope(&format!("selection-{index}"), 1)).expect("bounded slot"));
    }
    assert!(active.len() >= 128);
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
                version: None,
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
            unsupported_reason: None,
            failure_reason: None,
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
    assert!(
        fresh
            .provenance
            .iter()
            .all(|bundle| bundle.provenance.freshness == AdvisoryFreshness::Fresh)
    );
    let empty = report(scope, Vec::new()).expect("empty repository");
    assert!(empty.insights.is_empty());
    assert!(empty.provenance.is_empty());
}

#[tokio::test]
async fn configured_private_names_never_reach_release_transport_and_report_stays_unsupported() {
    use providers::release::{ReleaseFuture, ReleaseRequest, ReleaseTransport, lookup_release};
    use shared_types::{DependencyInsightStatus, Ecosystem, PackageSource, ReleaseAvailability};
    use std::sync::Mutex;

    struct Transport(Mutex<Vec<String>>);
    impl ReleaseTransport for Transport {
        fn lookup(&self, request: ReleaseRequest) -> ReleaseFuture<'_> {
            self.0.lock().expect("request log").push(request.package().as_str().to_owned());
            Box::pin(async { Ok(ReleaseAvailability::default()) })
        }
    }

    let documents = BTreeMap::from([
        ("package.json".to_owned(), br#"{"dependencies":{"public":"1","@company/private":"1","local":"file:../local","gitdep":"git+https://example.test/repo.git"}}"#.to_vec()),
        (".npmrc".to_owned(), b"registry=https://registry.npmjs.org/\n@company:registry=https://private.example/\n//private.example/:_authToken=SECRET_CG6\n".to_vec()),
        ("Cargo.toml".to_owned(), b"[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nprivate_crate='1'\n".to_vec()),
        (".cargo/config.toml".to_owned(), b"[source.crates-io]\nreplace-with='private'\n[registries.private]\nindex='https://private.example/'\ntoken='SECRET_CG6'\n".to_vec()),
    ]);
    let (rows, _) =
        dependency_insights::revision::analyze(&documents, &[Ecosystem::Npm, Ecosystem::CratesIo])
            .expect("configured analysis");
    assert!(rows.len() >= 5);
    let settings = DependencyInsightSettings {
        online_scan_enabled: true,
        offline_only: false,
        ..DependencyInsightSettings::default()
    };
    let transport = Transport(Mutex::new(Vec::new()));
    let mut rejected = 0;
    for row in &rows {
        let result = lookup_release(
            &settings,
            &row.identity,
            &row.declared.raw,
            row.resolved.as_ref().map(|resolved| resolved.version.as_str()),
            &transport,
        )
        .await;
        if row.identity.source == PackageSource::Registry {
            result.expect("public lookup");
        } else {
            assert!(matches!(
                result.expect_err("private lookup refused"),
                Error::DependencyInsights {
                    reason: DependencyInsightsRejection::PrivateSourceNotTransmittable { .. }
                }
            ));
            assert_eq!(row.status, DependencyInsightStatus::Unsupported);
            rejected += 1;
        }
    }
    assert!(rejected >= 4);
    assert!(transport.0.lock().expect("request log").is_empty());
    let mut selection = scope("registry-config", 1);
    selection.ecosystems = vec![Ecosystem::Npm, Ecosystem::CratesIo];
    let report =
        ngg::dependency_insights_commands::implementation::report(selection, rows).expect("report");
    assert!(report.insights.len() >= 5);
    assert!(!serde_json::to_string(&report).expect("wire payload").contains("SECRET_CG6"));
}

#[test]
fn release_result_cache_is_keyed_by_constraint_and_installed_version() {
    use gitvane_core::dependency_local::release_cache_key;
    use shared_types::{Ecosystem, ResolvedVersion};
    let documents = BTreeMap::from([(
        "package.json".to_owned(),
        br#"{"dependencies":{"example":"^1"}}"#.to_vec(),
    )]);
    let (rows, _) =
        dependency_insights::revision::analyze(&documents, &[Ecosystem::Npm]).expect("parsed row");
    assert!(!rows.is_empty());
    let mut row = rows.into_iter().next().expect("public row");
    row.resolved = Some(ResolvedVersion {
        version: "1.0.0".to_owned(),
        span: None,
        lockfile_path: "pnpm-lock.yaml".to_owned(),
    });
    let initial = release_cache_key(&row);
    let mut cache = BTreeMap::new();
    cache.insert(initial.clone(), "original result");
    row.declared.raw = "^2".to_owned();
    let constraint = release_cache_key(&row);
    assert!(!cache.contains_key(&constraint));
    cache.insert(constraint, "different constraint");
    row.declared.raw = "^1".to_owned();
    row.resolved.as_mut().expect("installed").version = "2.0.0".to_owned();
    let installed = release_cache_key(&row);
    assert!(!cache.contains_key(&installed));
    cache.insert(installed, "different installed version");
    row.resolved = None;
    assert!(!cache.contains_key(&release_cache_key(&row)));
    row.resolved = Some(ResolvedVersion {
        version: "1.0.0".to_owned(),
        span: None,
        lockfile_path: "pnpm-lock.yaml".to_owned(),
    });
    row.identity.manifest_path = "packages/app/package.json".to_owned();
    assert_eq!(cache.get(&release_cache_key(&row)), Some(&"original result"));
    assert_eq!(release_cache_key(&row), initial);
    assert!(cache.len() >= 3);
}

#[test]
fn completed_request_selections_are_reclaimed_without_resurrecting_active_old_work() {
    use ngg::dependency_insights_commands::implementation::MAX_REQUEST_SELECTIONS;
    const MIN_COMPLETED_REQUESTS: usize = 128;
    const REGISTRY_CHURN_CYCLES: usize = 3;
    let requests = RequestGenerations::default();
    let older = requests.begin(&scope("active", 1)).expect("old request");
    let newer = requests.begin(&scope("active", 2)).expect("new request");
    drop(newer);
    let mut completed = 0;
    for index in 0..MAX_REQUEST_SELECTIONS * REGISTRY_CHURN_CYCLES {
        let token =
            requests.begin(&scope(&format!("completed-{index}"), 1)).expect("slot reclaimed");
        requests.checkpoint(&token).expect("current request");
        drop(token);
        completed += 1;
    }
    assert!(completed >= MIN_COMPLETED_REQUESTS);
    requests.checkpoint(&older).expect_err("old work stays superseded through reclamation");
    requests.begin(&scope("active", 1)).expect_err("old generation stays refused while in flight");
    let current = requests.begin(&scope("active", 2)).expect("same generation resumes");
    let sibling = requests.begin(&scope("active", 2)).expect("same generation sibling");
    drop(current);
    requests.checkpoint(&sibling).expect("sibling retains its lease");
}

const REVISION_MANIFEST_PATH: &str = "Cargo.toml";
const REVISION_MANIFEST: &str =
    "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nunicode-width='0.2'\n";
const REVISION_BLOB_MODE: i32 = 0o100644;
const MINIMUM_REVISION_INSIGHTS: usize = 1;

fn dependency_fixture_commit(repository: &git2::Repository) -> git2::Oid {
    let blob = repository.blob(REVISION_MANIFEST.as_bytes()).expect("manifest blob");
    let mut builder = repository.treebuilder(None).expect("tree builder");
    builder.insert(REVISION_MANIFEST_PATH, blob, REVISION_BLOB_MODE).expect("manifest entry");
    let tree_oid = builder.write().expect("tree written");
    let tree = repository.find_tree(tree_oid).expect("tree found");
    let signature = git2::Signature::now("Dependency Test", "dependency@example.test")
        .expect("signature created");
    repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .expect("fixture commit")
}

async fn assert_admitted_dependency_revision(path: &std::path::Path, oid: git2::Oid) {
    let identity = repository_identity_from_directory(path).expect("repository identity");
    let identity_text = identity.as_str().to_owned();
    grant_repository_to_scope(identity, path, GrantSource::UserDialog)
        .expect("repository admitted");
    let admission = ngg::ipc::dispatch::repository_scope().admit(path).expect("read admission");
    assert_eq!(admission.local(), path);
    let selection = DependencyAnalysisScope {
        selection_id: "admitted-revision".to_owned(),
        generation: 1,
        head_revision: oid.to_string(),
        base_revision: Some(oid.to_string()),
        ecosystems: vec![shared_types::Ecosystem::CratesIo],
    };
    let (base, head) = ngg::ipc::dispatch::dependency_insights::read_local(
        admission.local().to_str().expect("UTF-8 path").to_owned(),
        selection,
    )
    .await
    .expect("admitted revision read");
    assert!(base.len() >= MINIMUM_REVISION_INSIGHTS);
    assert!(head.len() >= MINIMUM_REVISION_INSIGHTS);
    assert_eq!(base, head);
    let row =
        head.iter().find(|row| row.identity.name == "unicode-width").expect("committed dependency");
    assert_eq!(row.identity.manifest_path, REVISION_MANIFEST_PATH);
    assert_eq!(row.declared.raw, "0.2");
    assert_eq!(row.status, shared_types::DependencyInsightStatus::Unknown);
    assert!(remove_repository_grant(&identity_text).expect("grant removed"));
}

#[tokio::test]
async fn dependency_revision_read_uses_linked_worktree_admission_and_committed_content() {
    let directory = tempfile::tempdir().expect("temporary repository");
    let repository =
        git2::Repository::init(directory.path().join("main")).expect("main repository");
    let oid = dependency_fixture_commit(&repository);
    let path = directory.path().join("linked");
    repository.worktree("linked", &path, None).expect("linked worktree");
    let path = path.canonicalize().expect("canonical linked worktree");
    fs::write(path.join(REVISION_MANIFEST_PATH), "invalid working copy").expect("dirty manifest");
    assert_admitted_dependency_revision(&path, oid).await;
}

#[tokio::test]
async fn dependency_revision_read_accepts_bare_repository_without_a_working_directory() {
    let directory = tempfile::tempdir().expect("temporary repository");
    let path = directory.path().canonicalize().expect("canonical bare directory");
    let repository = git2::Repository::init_bare(&path).expect("bare repository");
    let oid = dependency_fixture_commit(&repository);
    assert!(repository.is_bare());
    assert!(repository.workdir().is_none());
    assert_admitted_dependency_revision(&path, oid).await;
}
