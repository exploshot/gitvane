use gitvane_core::dependency_local::{
    DependencyDetail, DependencyDiffSummary, DependencyFileSummary, DependencyReleaseRow,
    FetchedReleases, MatchedInventory, ReleaseFetch, ReleaseStatus, summarize_file,
};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    DEPENDENCIES_SCAN_MANIFESTS_ID, DEPENDENCIES_SIDEBAR_SELECTOR, DEPENDENCIES_TURN_ON_LOOKUPS_ID,
};
use gitvane_gpui::model::{
    DependencyInsightsModel, DependencyInventoryBody, DependencyLineView, ExploreData, FacetGroup,
    PackageId, RefSide, RepositorySubview, read_notices,
};
use gpui::{Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point};
use shared_types::{
    AdvisoryCorpusStatus, AdvisoryProvenance, AppSettings, ConstraintKind,
    DEPENDENCY_INSIGHT_STATUSES, DeclaredConstraint, DependencyComparison, DependencyIdentity,
    DependencyInsight, DependencyInsightStatus, DependencyInventory, DependencyInventoryOutcome,
    DependencyInventoryRead, DependencyNetworkMode, DependencyNode, DependencyNotice,
    DependencyRelation, DependencyTreeNode, DependencyTreeView, Ecosystem, PackageSource,
    ReleaseAvailability, ResolutionState, ResolvedVersion, SourceSpan,
};
use tokio::runtime::Runtime;

use crate::{click_support, repository_mount, support};

const HEAD: &str = "abc";
const PARENT: &str = "def";
const MANIFEST: &str = "Cargo.toml";

fn scoped() -> DependencyInsightsModel {
    let mut model = DependencyInsightsModel::default();
    model.set_commit(HEAD, &[PARENT.to_owned()]);
    model
}

fn summary(status: Option<DependencyInsightStatus>) -> DependencyDiffSummary {
    DependencyDiffSummary {
        online: false,
        files: vec![DependencyFileSummary {
            path: MANIFEST.to_owned(),
            status,
            freshness: shared_types::AdvisoryFreshness::Fresh,
            dependencies: 3,
            advisories: 0,
        }],
        insights: Vec::new(),
        notices: Vec::new(),
        incomplete: None,
        unavailable: None,
    }
}

#[test]
fn only_manifests_and_lockfiles_start_a_load() {
    let mut model = scoped();
    let changed = vec!["src/main.rs".to_owned(), "web/package.json".to_owned()];
    let load = model.begin(&changed).expect("a manifest was changed");
    assert_eq!(load.paths, vec!["web/package.json".to_owned()]);
    assert_eq!(load.head, HEAD);
    assert!(model.begin(&["src/main.rs".to_owned()]).is_none());
}

#[test]
fn an_unscoped_model_never_loads() {
    let mut model = DependencyInsightsModel::default();
    assert!(model.begin(&[MANIFEST.to_owned()]).is_none());
    assert!(model.changed_rows().is_empty());
}

#[test]
fn a_stale_generation_is_discarded() {
    let mut model = scoped();
    let first = model.begin(&[MANIFEST.to_owned()]).expect("load");
    let second = model.begin(&[MANIFEST.to_owned()]).expect("load");
    assert!(!model.apply(first.generation, summary(None)));
    assert!(model.changed_rows().is_empty());
    assert!(model.apply(second.generation, summary(Some(DependencyInsightStatus::Clear))));
    assert!(!model.changed_rows().is_empty());
}

#[test]
fn clearing_drops_the_rows() {
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("load");
    assert!(model.apply(load.generation, summary(None)));
    model.clear();
    assert!(model.changed_rows().is_empty());
    assert!(!model.apply(load.generation, summary(None)));
}

#[test]
fn a_failed_load_leaves_no_rows() {
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("load");
    assert!(model.fail(load.generation));
    assert!(model.changed_rows().is_empty());
}

#[test]
fn every_status_has_its_own_headline() {
    let statuses: Vec<Option<DependencyInsightStatus>> =
        DEPENDENCY_INSIGHT_STATUSES.into_iter().map(Some).chain([None]).collect();
    let mut expected = vec![
        copy::DEPENDENCY_STATUS_CLEAR,
        copy::DEPENDENCY_STATUS_VULNERABLE,
        copy::DEPENDENCY_STATUS_UNKNOWN,
        copy::DEPENDENCY_STATUS_UNSUPPORTED,
        copy::DEPENDENCY_STATUS_STALE,
        copy::DEPENDENCY_STATUS_OFFLINE,
        copy::DEPENDENCY_FAILED,
        copy::DEPENDENCY_STATUS_ABSENT,
    ];
    expected.sort_unstable();
    let count = statuses.len();
    assert_eq!(count, expected.len());
    let mut headlines = Vec::new();
    for status in statuses {
        let mut model = scoped();
        let load = model.begin(&[MANIFEST.to_owned()]).expect("load");
        assert!(model.apply(load.generation, summary(status)));
        let rows = model.changed_rows();
        assert_eq!(rows.len(), 1);
        headlines.push(rows[0].status.text);
    }
    assert_eq!(headlines.len(), count);
    headlines.sort_unstable();
    let mut distinct = headlines.clone();
    distinct.dedup();
    assert_eq!(distinct.len(), count);
    assert_eq!(headlines, expected);
}

#[test]
fn rescoping_to_another_commit_discards_a_pending_summary() {
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("load");
    model.set_commit("other", &[PARENT.to_owned()]);
    assert!(!model.apply(load.generation, summary(None)));
    assert!(model.changed_rows().is_empty());
}

#[test]
fn summary_line_pluralises_and_flags_clear() {
    assert_eq!(copy::dependency_summary_line(1, 0, false), "1 dependency");
    assert_eq!(copy::dependency_summary_line(2, 1, false), "2 dependencies · 1 advisory");
    assert_eq!(copy::dependency_summary_line(2, 3, false), "2 dependencies · 3 advisories");
    assert_eq!(
        copy::dependency_summary_line(2, 0, true),
        format!("2 dependencies · {}", copy::DEPENDENCY_NO_ADVISORIES)
    );
}

#[test]
fn a_file_without_insights_summarises_empty() {
    let file = summarize_file(MANIFEST, &[]);
    assert_eq!(file.status, None);
    assert_eq!(file.dependencies, 0);
    assert_eq!(file.advisories, 0);
}

#[test]
fn unreadable_manifests_get_their_own_notice_group() {
    let read = DependencyInventoryRead {
        inventory: DependencyInventory {
            revision_oid: HEAD.to_owned(),
            ecosystems: Vec::new(),
            nodes: Vec::new(),
            truncated: false,
        },
        direct: Vec::new(),
        incomplete: None,
        notices: vec![
            DependencyNotice::UnreadableManifest {
                manifest: MANIFEST.to_owned(),
                detail: "bad".to_owned(),
            },
            DependencyNotice::UnreadableLockfile {
                manifest: MANIFEST.to_owned(),
                lockfile: "Cargo.lock".to_owned(),
                detail: "bad".to_owned(),
            },
        ],
    };
    let groups = read_notices(&read);
    assert_eq!(groups.len(), 2);
    let lockfile = groups.iter().find(|group| group.summary == copy::DEPENDENCY_LOCKFILE_NOTICE);
    let manifest = groups.iter().find(|group| group.summary == copy::DEPENDENCY_MANIFEST_NOTICE);
    assert_eq!(lockfile.map(|group| group.detail.len()), Some(1));
    assert_eq!(manifest.map(|group| group.detail.len()), Some(1));
}

fn manifest_insight() -> DependencyInsight {
    DependencyInsight {
        identity: DependencyIdentity {
            ecosystem: Ecosystem::CratesIo,
            name: "serde".to_owned(),
            alias_of: None,
            source: PackageSource::Registry,
            version: None,
            manifest_path: MANIFEST.to_owned(),
            workspace_root: String::new(),
        },
        declared: DeclaredConstraint {
            raw: "1.0.1".to_owned(),
            span: Some(SourceSpan { byte_start: 8, byte_end: 15, line: 3, column: 9 }),
            kind: ConstraintKind::Exact,
        },
        resolved: Some(ResolvedVersion {
            version: "1.0.1".to_owned(),
            span: None,
            lockfile_path: "Cargo.lock".to_owned(),
        }),
        resolution_state: ResolutionState::Resolved,
        unsupported_reason: None,
        failure_reason: None,
        findings: Vec::new(),
        releases: ReleaseAvailability::default(),
        provenance: AdvisoryProvenance::default(),
        status: DependencyInsightStatus::Unknown,
    }
}

#[test]
fn a_hover_card_names_the_latest_release_once_releases_are_fetched() {
    let insight = manifest_insight();
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("a manifest was changed");
    let mut loaded = summary(None);
    loaded.insights = vec![insight.clone()];
    model.apply(load.generation, loaded);
    model.focus_tokens(MANIFEST);
    let text = "serde = \"1.0.1\"";
    let tokens = model.line_tokens(MANIFEST, Some(3), text);
    let before = &model.token_card(&tokens[0].key).expect("card").row.release;
    assert!(!before.contains("1.0.9"));

    let releases = model.begin_token_releases().expect("a resolved row needs releases");
    let fetch = ReleaseFetch::Fetched(Box::new(FetchedReleases {
        rows: vec![DependencyReleaseRow {
            identity: insight.identity,
            resolved_version: "1.0.1".to_owned(),
            latest: "1.0.9".to_owned(),
            wanted: None,
            update: None,
            status: ReleaseStatus::PolicyEvaluationFailed,
            latest_release_day: None,
            release_days: Default::default(),
        }],
        failed: Default::default(),
        first_failure: None,
        no_stable_release: 0,
        unchecked: 0,
        uncached: Vec::new(),
        policy_failure: None,
        today: 0,
        fetched_at_millis: 0,
    }));
    assert!(model.apply_token_releases(releases.generation, fetch).is_none());
    let tokens = model.line_tokens(MANIFEST, Some(3), text);
    let after = &model.token_card(&tokens[0].key).expect("card").row.release;
    assert!(after.contains("1.0.9"));
}

fn offline_dependency_repository() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[("Cargo.toml".to_owned(), "[package]\nname = \"a\"\n".to_owned())],
        "manifest",
    );
    {
        let seeding =
            store::open_app_sql_store(&root.path().join(repository_mount::STATE_DIRECTORY))
                .expect("store");
        let mut settings = AppSettings::default();
        settings.dependency_insights.network_mode = DependencyNetworkMode::Offline;
        store::put_app_settings(&seeding, &settings).expect("offline settings");
    }
    root
}

#[test]
fn turning_lookups_on_from_the_dependencies_tab_queues_the_advisory_sync() {
    let root = offline_dependency_repository();
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    view.update(window, |view, cx| view.show_subview(RepositorySubview::Dependencies, cx));
    repository_mount::wait_until(window, "dependency loads never settled", |window| {
        dashboard.read_with(&*window, |dashboard, cx| dashboard.jobs().read(cx).active_count()) == 0
            && support::bounds(window, DEPENDENCIES_TURN_ON_LOOKUPS_ID.to_owned()).is_some()
    });
    let sidebar =
        support::bounds(window, DEPENDENCIES_SIDEBAR_SELECTOR.to_owned()).expect("sidebar bounds");
    let turn_on =
        support::bounds(window, DEPENDENCIES_TURN_ON_LOOKUPS_ID.to_owned()).expect("button bounds");
    window.simulate_event(ScrollEvent {
        position: sidebar.center(),
        delta: ScrollDelta::Pixels(point(Pixels::ZERO, -turn_on.bottom())),
        ..ScrollEvent::default()
    });
    repository_mount::wait_until(window, "turn on button never scrolled into view", |window| {
        support::bounds(window, DEPENDENCIES_TURN_ON_LOOKUPS_ID.to_owned())
            .is_some_and(|button| sidebar.contains(&button.center()))
    });
    let shown =
        support::bounds(window, DEPENDENCIES_TURN_ON_LOOKUPS_ID.to_owned()).expect("button bounds");
    assert_eq!(sidebar.intersect(&shown), shown, "turn on button overflows the sidebar");
    let started = |window: &mut VisualTestContext| {
        dashboard.read_with(&*window, |dashboard, cx| dashboard.jobs().read(cx).started_count())
    };
    let before = started(window);
    click_support::click(window, DEPENDENCIES_TURN_ON_LOOKUPS_ID.to_owned());
    assert!(started(window) > before, "the click started no job");
    let queued = dashboard.read_with(&*window, |dashboard, cx| {
        let jobs = dashboard.jobs().read(cx);
        jobs.running()
            .chain(jobs.queued())
            .map(|job| job.label.to_string())
            .chain(jobs.finished().iter().map(|job| job.label.to_string()))
            .filter(|label| label == copy::JOB_SYNCING_ADVISORY_CORPUS)
            .count()
    });
    assert_eq!(queued, 1, "a job started but not the advisory sync");
}

fn root_identity() -> DependencyIdentity {
    DependencyIdentity {
        ecosystem: Ecosystem::CratesIo,
        name: "root-pkg".to_owned(),
        alias_of: None,
        source: PackageSource::Registry,
        version: None,
        manifest_path: MANIFEST.to_owned(),
        workspace_root: String::new(),
    }
}

fn child_identity() -> DependencyIdentity {
    DependencyIdentity {
        ecosystem: Ecosystem::CratesIo,
        name: "arbitrary".to_owned(),
        alias_of: None,
        source: PackageSource::Registry,
        version: Some("1.4.2".to_owned()),
        manifest_path: MANIFEST.to_owned(),
        workspace_root: String::new(),
    }
}

fn matched_insight(
    identity: DependencyIdentity,
    version: &str,
    status: DependencyInsightStatus,
) -> DependencyInsight {
    DependencyInsight {
        identity,
        declared: DeclaredConstraint {
            raw: version.to_owned(),
            span: None,
            kind: ConstraintKind::Exact,
        },
        resolved: Some(ResolvedVersion {
            version: version.to_owned(),
            span: None,
            lockfile_path: "Cargo.lock".to_owned(),
        }),
        resolution_state: ResolutionState::Resolved,
        unsupported_reason: None,
        failure_reason: None,
        findings: Vec::new(),
        releases: ReleaseAvailability::default(),
        provenance: AdvisoryProvenance::default(),
        status,
    }
}

#[test]
fn reopening_dependencies_defers_tree_child_status_until_matching_finishes() {
    let root = root_identity();
    let child = child_identity();
    let root_node = DependencyNode {
        identity: root.clone(),
        resolved_version: "2.0.0".to_owned(),
        relation: DependencyRelation::Direct,
        manifest: MANIFEST.to_owned(),
        lockfile: Some("Cargo.lock".to_owned()),
        span: None,
        license: None,
    };
    let child_node = DependencyNode {
        identity: child.clone(),
        resolved_version: "1.4.2".to_owned(),
        relation: DependencyRelation::Transitive { depth: 1, parents: vec![root.clone()] },
        manifest: MANIFEST.to_owned(),
        lockfile: Some("Cargo.lock".to_owned()),
        span: None,
        license: None,
    };

    let mut model = DependencyInsightsModel::default();
    model.toggle_group_by_risk();
    let first = model.begin_inventory();
    let matched = |child_status| MatchedInventory {
        outcome: DependencyInventoryOutcome::Ready(DependencyInventoryRead {
            inventory: DependencyInventory {
                revision_oid: HEAD.to_owned(),
                ecosystems: vec![Ecosystem::CratesIo],
                nodes: vec![root_node.clone(), child_node.clone()],
                truncated: false,
            },
            direct: vec![matched_insight(root.clone(), "2.0.0", DependencyInsightStatus::Clear)],
            incomplete: None,
            notices: Vec::new(),
        }),
        transitive: vec![matched_insight(child.clone(), "1.4.2", child_status)],
        online: false,
    };
    let _ = model.apply_inventory(first.generation, matched(DependencyInsightStatus::Clear));

    let second = model.begin_inventory();
    assert!(model.inventory_admits(second.generation));
    let view = model.inventory_view(|total| 0..total);
    let DependencyInventoryBody::Rows { lines, .. } = &view.body else {
        panic!("a reload should retain rows while matching");
    };
    let rows: Vec<_> = lines
        .iter()
        .filter_map(|line| match line {
            DependencyLineView::Row(row) => Some(row),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row.status.text, copy::DEPENDENCY_FACET_SYNCING);
        assert!(row.status_unreported);
        assert_eq!(row.status_note, gitvane_gpui::model::StatusNote::None);
    }

    assert!(!view.facets.is_empty());
    assert!(view.facets.iter().all(|group| group.group != FacetGroup::Status));
    assert!(view.summary.is_none());
    assert_eq!(view.advisories_status.as_deref(), Some(copy::DEPENDENCY_DATA_SYNCING));

    let explore_generation = model.explore_mut().begin(root.clone());
    let tree = DependencyTreeView {
        manifest: MANIFEST.to_owned(),
        nodes: vec![
            DependencyTreeNode {
                identity: root.clone(),
                version: "2.0.0".to_owned(),
                depth: 0,
                children: vec![1],
                status: DependencyInsightStatus::Unknown,
                advisory_count: 0,
                license: None,
            },
            DependencyTreeNode {
                identity: child.clone(),
                version: "1.4.2".to_owned(),
                depth: 1,
                children: Vec::new(),
                status: DependencyInsightStatus::Unknown,
                advisory_count: 0,
                license: None,
            },
        ],
        roots: vec![0],
        truncated: false,
    };
    let _ = model.apply_explore(explore_generation, ExploreData::Tree(tree.clone()));
    assert!(model.explore().view(true).tree.is_empty());
    let _ = model.apply_inventory(second.generation, matched(DependencyInsightStatus::Vulnerable));
    let rows = model.explore().view(true).tree;
    let child_row = rows.iter().find(|row| row.name == "arbitrary").expect("child row");
    assert_eq!(
        child_row.status.text,
        copy::DEPENDENCY_FILTER_VULNERABLE,
        "a tree child should resolve its status from the matched inventory row"
    );

    let mut missing = tree;
    missing.nodes[1].identity.name = "not-in-inventory".to_owned();
    let missing_generation = model.explore_mut().begin(root.clone());
    let failures = model
        .apply_explore(missing_generation, ExploreData::Tree(missing))
        .expect("a missing identity is reported");
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("not-in-inventory"));
    assert!(model.explore().view(true).tree.is_empty());

    model.set_ref_menu(Some((RefSide::Head, vec!["another-ref".to_owned()])));
    assert_eq!(model.pick_ref(0), Some(RefSide::Head));
    let picked = model.begin_inventory();
    assert!(matches!(
        model.inventory_view(|total| 0..total).body,
        DependencyInventoryBody::Loading
    ));
    let _ = model.apply_inventory(picked.generation, matched(DependencyInsightStatus::Vulnerable));
    let _ = model.toggle_compare();
    model.set_ref_menu(Some((RefSide::Base, vec!["base-ref".to_owned()])));
    assert_eq!(model.pick_ref(0), Some(RefSide::Base));
    assert!(model.swap_refs());
    let _ = model.begin_inventory();
    assert!(matches!(
        model.inventory_view(|total| 0..total).body,
        DependencyInventoryBody::Loading
    ));
    let _ = model.toggle_compare();
    assert!(matches!(
        model.inventory_view(|total| 0..total).body,
        DependencyInventoryBody::Loading
    ));
}

fn node(identity: DependencyIdentity, relation: DependencyRelation) -> DependencyNode {
    DependencyNode {
        identity,
        resolved_version: "1.4.2".to_owned(),
        relation,
        manifest: MANIFEST.to_owned(),
        lockfile: Some("Cargo.lock".to_owned()),
        span: None,
        license: None,
    }
}

#[test]
fn two_parent_versions_give_one_reason_why_a_dependency_is_here() {
    let parents: Vec<_> = ["1.0.0", "2.0.0"]
        .into_iter()
        .map(|version| DependencyIdentity { version: Some(version.to_owned()), ..root_identity() })
        .collect();
    let child = child_identity();
    let mut nodes: Vec<_> =
        parents.iter().map(|parent| node(parent.clone(), DependencyRelation::Direct)).collect();
    let direct = parents
        .iter()
        .map(|parent| matched_insight(parent.clone(), "1.4.2", DependencyInsightStatus::Clear))
        .collect();
    nodes.push(node(child.clone(), DependencyRelation::Transitive { depth: 1, parents }));
    let mut model = DependencyInsightsModel::default();
    let inventory = model.begin_inventory();
    let _ = model.apply_inventory(
        inventory.generation,
        MatchedInventory {
            outcome: DependencyInventoryOutcome::Ready(DependencyInventoryRead {
                inventory: DependencyInventory {
                    revision_oid: HEAD.to_owned(),
                    ecosystems: vec![Ecosystem::CratesIo],
                    nodes,
                    truncated: false,
                },
                direct,
                incomplete: None,
                notices: Vec::new(),
            }),
            transitive: vec![matched_insight(
                child.clone(),
                "1.4.2",
                DependencyInsightStatus::Clear,
            )],
            online: false,
        },
    );
    let selection = model.select_row(PackageId::of(&child)).expect("the child row");
    let _ = model.apply_selection_detail(
        selection.generation,
        false,
        DependencyDetail {
            path: MANIFEST.to_owned(),
            online: false,
            insights: Vec::new(),
            comparison: DependencyComparison {
                base_provenance: Vec::new(),
                head_provenance: Vec::new(),
                introduced: Vec::new(),
                fixed: Vec::new(),
                unchanged: Vec::new(),
                added: Vec::new(),
                removed: Vec::new(),
                incomparable: Vec::new(),
                incomplete: None,
            },
            corpus: AdvisoryCorpusStatus {
                provenance: AdvisoryProvenance::default(),
                record_count: 0,
                occupied_bytes: 0,
                budget_bytes: 0,
                counts_by_ecosystem: Vec::new(),
            },
        },
    );

    let view = model.selection_view().expect("a selected dependency");
    let why = view.facts.expect("package facts").why;
    let reason = copy::dependency_why_transitive("root-pkg", MANIFEST);

    assert_eq!(why.iter().filter(|line| **line == reason).count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn gui_dashboard_session_persists_inventory_and_reports_cache_open_failure() {
    use gitvane_gpui::runtime::dashboard_startup::open_dashboard_session;
    use shared_types::recent_repositories::RecentRepositoryProfile;
    use shared_types::{DEPENDENCY_ECOSYSTEMS, DependencyRevision};
    use std::sync::Arc;
    use workspace_runtime::dashboard_session::UnsupportedRemoteReopener;
    use workspace_runtime::reads::ReadOperation;
    use workspace_runtime::recent_repositories::{LiveLocations, RemoteSessions};

    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[
            (MANIFEST.to_owned(), "[package]\nname = \"app\"\nversion = \"1.0.0\"\n[dependencies]\nserde = \"1\"\n".to_owned()),
            ("Cargo.lock".to_owned(), "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\"serde\"]\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.100\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n".to_owned()),
        ],
        "manifest",
    );
    let state = root.path().join("session-state");
    let cache_dir = root.path().join("inventory-cache");
    let store = Arc::new(store::open_app_sql_store(&state).expect("store"));
    let cache = Arc::new(store::open_in_memory().expect("cache"));
    let open = |directory: &std::path::Path| {
        open_dashboard_session(
            Arc::clone(&store),
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
            Arc::new(|| Ok((RemoteSessions::process_without_sessions(), LiveLocations::new()))),
            Arc::clone(&cache),
            directory,
        )
        .expect("GUI dashboard session")
    };
    let (session, failure) = open(&cache_dir);
    assert!(failure.is_none());
    let canonical = session.open_repository(repository).await.expect("open repository");
    let read = session
        .read(
            canonical.clone(),
            ReadOperation::DependencyInventory {
                revision: DependencyRevision::try_new("HEAD".to_owned()).expect("revision"),
                ecosystems: DEPENDENCY_ECOSYSTEMS.to_vec(),
            },
        )
        .await
        .expect("inventory")
        .into_dependency_inventory()
        .expect("inventory result");
    let DependencyInventoryOutcome::Ready(expected) = read else { panic!("inventory unavailable") };
    assert_eq!(expected.inventory.nodes.len(), 1);
    drop(session);
    let commit = crate::git_fixture::git(&canonical, &["rev-parse", "HEAD"]);
    let tree = crate::git_fixture::git(&canonical, &["rev-parse", "HEAD^{tree}"]);
    let identity =
        git_engine::repository_identity(canonical.to_str().expect("path")).expect("identity");
    let engine = store::open_cache_engine(&cache_dir).expect("reopen cache");
    assert_eq!(
        store::get_dependency_inventory(
            &engine,
            identity.to_str().expect("identity path"),
            tree.trim(),
            commit.trim(),
            &DEPENDENCY_ECOSYSTEMS,
        )
        .expect("persisted inventory"),
        Some(expected)
    );
    engine.close().expect("close cache");

    let blocked = root.path().join("cache-is-a-file");
    std::fs::write(&blocked, "blocked").expect("block cache directory");
    let (session, failure) = open(&blocked);
    assert!(matches!(failure, Some(shared_errors::Error::Store { .. })));
    session.open_repository(canonical).await.expect("session works without cache");
}

#[test]
fn sidebar_refresh_clears_the_scrollbar_and_stays_inside_the_bordered_parent() {
    let root = offline_dependency_repository();
    let tokio = Runtime::new().expect("runtime");
    let mut cx = TestAppContext::single();
    let (shell, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view =
        shell.read_with(&*window, |shell, _| shell.repository_view().cloned()).expect("view");
    view.update(window, |view, cx| view.show_subview(RepositorySubview::Dependencies, cx));
    let started = |window: &mut VisualTestContext| {
        dashboard.read_with(&*window, |dashboard, cx| dashboard.jobs().read(cx).started_count())
    };
    repository_mount::wait_until(window, "dependency loads never settled", |window| {
        dashboard.read_with(&*window, |dashboard, cx| dashboard.jobs().read(cx).active_count()) == 0
            && support::bounds(window, DEPENDENCIES_SCAN_MANIFESTS_ID.to_owned()).is_some()
    });
    let sidebar =
        support::bounds(window, DEPENDENCIES_SIDEBAR_SELECTOR.to_owned()).expect("sidebar");
    let refresh =
        support::bounds(window, DEPENDENCIES_SCAN_MANIFESTS_ID.to_owned()).expect("refresh");
    window.simulate_event(ScrollEvent {
        position: sidebar.center(),
        delta: ScrollDelta::Pixels(point(Pixels::ZERO, -refresh.bottom())),
        ..ScrollEvent::default()
    });
    repository_mount::wait_until(window, "refresh never scrolled into view", |window| {
        support::bounds(window, DEPENDENCIES_SCAN_MANIFESTS_ID.to_owned())
            .is_some_and(|button| sidebar.contains(&button.center()))
    });
    let refresh =
        support::bounds(window, DEPENDENCIES_SCAN_MANIFESTS_ID.to_owned()).expect("refresh");
    let content_right = sidebar.right() - gpui::px(1.0);
    assert!(refresh.left() >= sidebar.left());
    assert!(refresh.right() <= content_right, "refresh overflows the bordered parent");
    assert_eq!(sidebar.intersect(&refresh), refresh);
    assert!(
        refresh.right() <= content_right - gpui_base::Scrollbar::width(),
        "refresh overlaps the scrollbar track"
    );
    let before = started(window);
    window.simulate_click(
        point(refresh.right() - gpui::px(1.0), refresh.center().y),
        gpui::Modifiers::none(),
    );
    assert!(started(window) > before, "trailing-edge click started no scan");
}

#[test]
fn skeleton_width_tokens_have_no_duplicate_fraction() {
    let declarations: Vec<_> = include_str!("../src/theme.rs")
        .lines()
        .filter_map(|line| line.strip_prefix("pub const "))
        .filter_map(|declaration| declaration.split_once(": f32 = "))
        .filter(|(name, _)| name.ends_with("SKELETON_WIDTH"))
        .map(|(name, value)| {
            (
                name,
                value
                    .strip_suffix(';')
                    .expect("constant terminator")
                    .parse::<f32>()
                    .expect("width fraction"),
            )
        })
        .collect();
    assert!(!declarations.is_empty());
    assert!(declarations.iter().any(|(name, _)| *name == "INSIGHTS_STAT_SKELETON_WIDTH"));
    for (index, (name, width)) in declarations.iter().enumerate() {
        assert!(
            !declarations[..index].iter().any(|(_, earlier)| earlier == width),
            "duplicate skeleton width: {name}"
        );
    }
}

#[test]
fn origin_loading_cannot_carry_an_openable_commit() {
    use gitvane_core::dependency_local::DependencyDetail;
    use gitvane_gpui::model::DependencyOriginView;
    use shared_types::{DependencyOrigin, DependencyOriginOutcome};

    let insight = manifest_insight();
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(
        load.generation,
        MatchedInventory {
            outcome: DependencyInventoryOutcome::Ready(DependencyInventoryRead {
                inventory: DependencyInventory {
                    revision_oid: HEAD.to_owned(),
                    ecosystems: vec![Ecosystem::CratesIo],
                    nodes: vec![DependencyNode {
                        identity: insight.identity.clone(),
                        resolved_version: "1.0.1".to_owned(),
                        relation: DependencyRelation::Direct,
                        manifest: MANIFEST.to_owned(),
                        lockfile: Some("Cargo.lock".to_owned()),
                        span: None,
                        license: None,
                    }],
                    truncated: false,
                },
                direct: vec![insight.clone()],
                incomplete: None,
                notices: Vec::new(),
            }),
            transitive: Vec::new(),
            online: false,
        },
    );
    let DependencyInventoryBody::Rows { lines, .. } = model.inventory_view(|total| 0..total).body
    else {
        panic!("inventory rows");
    };
    let rows: Vec<_> = lines
        .into_iter()
        .filter_map(|line| match line {
            DependencyLineView::Row(row) => Some(row),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 1);
    let selection = model.select_row(rows[0].key).expect("selection");
    let _ = model.apply_selection_detail(
        selection.generation,
        false,
        DependencyDetail {
            path: MANIFEST.to_owned(),
            online: false,
            insights: vec![insight.clone()],
            comparison: shared_types::DependencyComparison {
                base_provenance: Vec::new(),
                head_provenance: Vec::new(),
                introduced: Vec::new(),
                fixed: Vec::new(),
                unchanged: Vec::new(),
                added: Vec::new(),
                removed: Vec::new(),
                incomparable: Vec::new(),
                incomplete: None,
            },
            corpus: shared_types::AdvisoryCorpusStatus {
                provenance: AdvisoryProvenance::default(),
                record_count: 0,
                occupied_bytes: 0,
                budget_bytes: 0,
                counts_by_ecosystem: Vec::new(),
            },
        },
    );
    assert_eq!(model.selection_view().expect("detail").origin, Some(DependencyOriginView::Loading));
    assert!(model.origin_commit().is_none());
    model.apply_origin(
        selection.origin_generation,
        DependencyOriginOutcome::Found(DependencyOrigin {
            identity: insight.identity,
            commit_oid: HEAD.to_owned(),
            summary: "introduce serde".to_owned(),
            author_time: 0,
            truncated: false,
        }),
    );
    assert!(matches!(
        model.selection_view().expect("detail").origin,
        Some(DependencyOriginView::Openable(_))
    ));
    assert_eq!(model.origin_commit(), Some(HEAD));
    let next = model.select_row(rows[0].key).expect("select again");
    assert_eq!(
        model.selection_view().expect("retained detail").origin,
        Some(DependencyOriginView::Loading)
    );
    assert!(model.origin_commit().is_none());
    model.apply_origin(next.origin_generation, DependencyOriginOutcome::Absent);
    assert_eq!(
        model.selection_view().expect("detail").origin,
        Some(DependencyOriginView::Unavailable(copy::DEPENDENCY_ORIGIN_ABSENT.to_owned()))
    );
}

#[test]
fn lockfile_hover_cards_retain_the_originating_manifest() {
    let mut insight = manifest_insight();
    insight.identity.manifest_path = "nested/Cargo.toml".into();
    insight.resolved.as_mut().expect("resolved").span = insight.declared.span;
    let mut model = scoped();
    let load = model.begin(&["Cargo.lock".into()]).expect("lockfile load");
    let mut loaded = summary(None);
    loaded.insights.push(insight);
    assert!(model.apply(load.generation, loaded));
    model.focus_tokens("Cargo.lock");
    let tokens = model.line_tokens("Cargo.lock", Some(3), "serde = \"1.0.1\"");
    assert_eq!(tokens.len(), 1);
    assert_eq!(model.token_card(&tokens[0].key).expect("card").manifest, "nested/Cargo.toml");
}
