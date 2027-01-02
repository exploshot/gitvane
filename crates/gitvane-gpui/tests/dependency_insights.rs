use std::rc::Rc;

use gitvane_core::dependency_local::{
    DependencyCompareOutcome, DependencyDetail, DependencyDiffSummary, DependencyFileSummary,
    DependencyReleaseRow, FetchedReleases, MatchedInventory, ReleaseFetch, ReleaseStatus,
};
use gpui::prelude::*;
use gpui::{App, Context, IntoElement, Render, TestAppContext, Window, div, px};

use gitvane_gpui::atoms::{ActionHandler, BadgeTone, FocusRing, IconName};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    DEPENDENCY_CARD_SELECTOR, DEPENDENCY_STATUS_COLUMN_SELECTOR,
    DEPENDENCY_STATUS_NOTE_CHIP_SELECTOR, LABELLED_ROW_LABEL_SELECTOR,
};
use gitvane_gpui::model::{
    AdvisoryVerdict, CardMisfit, DependencyAction, DependencyCardView, DependencyColumn,
    DependencyDetailView, DependencyInsightsModel, DependencyInventoryBody,
    DependencyInventoryRowView, DependencyLineView, DependencyStatus, ExploreData, ExploreView,
    FacetGroup, NodeState, PackageFactsView, PackageId, PolicyField, RefSide, StatusNote,
};
use gitvane_gpui::molecules::{dependency_hovercard, inventory_row, labelled_row};
use gitvane_gpui::organisms::{PolicyHost, PolicyTyped, dependency_detail_pane};
use gitvane_gpui::runtime::{ReleaseSource, RepositoryRuntime};
use gitvane_gpui::theme;

use crate::repository_mount;
use crate::support;

use gitvane_core::dependency_policy::{UpdateKind, UpdateStatus};
use gitvane_gpui::model::{FacetValue, NeedGroup, RiskGroup, StatusFacet};
use shared_types::{
    AdvisoryCorpusStatus, AdvisoryFinding, AdvisoryFreshness, AdvisoryIdentifier, AdvisoryNotice,
    AdvisoryProvenance, AdvisoryRangeKind, AdvisorySeverity, AdvisoryVersionRange, ConstraintKind,
    DeclaredConstraint, DependencyComparison, DependencyDelta, DependencyIdentity,
    DependencyInsight, DependencyInsightStatus, DependencyInventory, DependencyInventoryDiff,
    DependencyInventoryOutcome, DependencyInventoryRead, DependencyNode, DependencyRelation,
    DependencyTreeNode, DependencyTreeView, Ecosystem, PackageSource, PolicyKind,
    ReleaseAvailability, ResolutionState, ResolvedVersion, SourceSpan,
};
use shared_types::{LicenseConcern, PackageLicenseConcern};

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
        license_concerns: Vec::new(),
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
        offline: true,
        changes: Vec::new(),
    }
}

#[test]
fn a_stale_generation_is_discarded() {
    let mut model = scoped();
    let first = model.begin(&[MANIFEST.to_owned()]).expect("load");
    let second = model.begin(&[MANIFEST.to_owned()]).expect("load");
    assert!(!model.apply(first.generation, summary(None)));
    assert!(model.apply(second.generation, summary(Some(DependencyInsightStatus::Clear))));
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
            section: None,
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
fn a_hover_card_dates_the_version_once_releases_are_fetched() {
    let insight = manifest_insight();
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("a manifest was changed");
    let mut loaded = summary(None);
    loaded.insights = vec![insight.clone()];
    model.apply(load.generation, loaded);
    model.focus_tokens(MANIFEST);
    let text = "serde = \"1.0.1\"";
    let tokens = model.line_tokens(MANIFEST, Some(3), text);
    assert_eq!(model.token_card(&tokens[0].key).expect("card").released, None);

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
            release_days: [("1.0.1".to_owned(), 0)].into(),
            license: None,
        }],
        failed: Default::default(),
        first_failure: None,
        no_stable_release: 0,
        unchecked: 0,
        uncached: Vec::new(),
        policy_failure: None,
        license_concerns: Vec::new(),
        today: 0,
        fetched_at_millis: 0,
    }));
    assert!(model.apply_token_releases(releases.generation, fetch).is_none());
    let tokens = model.line_tokens(MANIFEST, Some(3), text);
    assert!(model.token_card(&tokens[0].key).expect("card").released.is_some());
}

fn versioned_insight(version: &str) -> DependencyInsight {
    let mut insight = manifest_insight();
    insight.declared.raw = version.to_owned();
    insight.declared.span = Some(SourceSpan { byte_start: 8, byte_end: 16, line: 3, column: 9 });
    insight.resolved.as_mut().expect("resolved").version = "5.19.3".to_owned();
    insight
}

fn model_for(
    head: DependencyInsight,
    base: Vec<DependencyInsight>,
) -> (DependencyInsightsModel, String) {
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("a manifest was changed");
    let mut loaded = summary(None);
    let text = format!("serde = \"{}\"", head.declared.raw);
    loaded.insights = vec![head];
    let loaded = loaded.compare_with(base).expect("compared");
    assert!(model.apply(load.generation, loaded));
    model.focus_tokens(MANIFEST);
    (model, text)
}

fn shown_card(model: &DependencyInsightsModel, text: &str) -> DependencyCardView {
    let tokens = model.line_tokens(MANIFEST, Some(3), text);
    assert_eq!(tokens.len(), 1);
    model.token_card(&tokens[0].key).expect("card").clone()
}

fn card_for(head: DependencyInsight, base: Vec<DependencyInsight>) -> DependencyCardView {
    let (model, text) = model_for(head, base);
    shown_card(&model, &text)
}

#[test]
fn a_changed_line_keeps_the_known_licence_and_warns_when_the_new_one_does_not_fit() {
    let mut base = versioned_insight("5.19.2");
    base.releases.license = Some("MIT".to_owned());
    let head = versioned_insight("5.19.3");
    let identity = head.identity.clone();
    let (mut model, text) = model_for(head, vec![base]);
    assert_eq!(
        shown_card(&model, &text).licence,
        Some(copy::dependency_card_licence_earlier("MIT".to_owned(), "5.19.2"))
    );
    let releases = model.begin_token_releases().expect("a resolved row needs releases");
    let ReleaseFetch::Fetched(mut answer) =
        evaluated(UpdateStatus::UpToDate, RiskGroup::NoKnownProblem)
    else {
        panic!("releases were fetched");
    };
    answer.rows[0].identity = identity.clone();
    answer.rows[0].resolved_version = "5.19.3".to_owned();
    answer.rows[0].license = Some("Proprietary".to_owned());
    answer.license_concerns = vec![PackageLicenseConcern {
        identity,
        version: "5.19.3".to_owned(),
        concern: LicenseConcern::NotOpenSource,
    }];
    assert!(
        model.apply_token_releases(releases.generation, ReleaseFetch::Fetched(answer)).is_none()
    );
    assert_eq!(
        shown_card(&model, &text).misfit,
        Some(CardMisfit {
            before: Some("MIT".to_owned()),
            after: "Proprietary".to_owned(),
            concern: LicenseConcern::NotOpenSource,
        })
    );
}

#[test]
fn a_changed_line_compares_both_sides_even_when_the_lock_file_already_moved() {
    let card = card_for(versioned_insight("5.19.3"), vec![versioned_insight("5.19.2")]);
    assert_eq!(card.from.as_deref(), Some("5.19.2"));
    assert_eq!(card.version, "5.19.3");
    assert_eq!(card.locked, None);
    assert_eq!(card.step, Some((copy::COMMON_PATCH, BadgeTone::Neutral)));
}

#[test]
fn a_hover_card_tells_clean_affected_and_not_checked_apart() {
    let mut unchecked = versioned_insight("5.19.3");
    unchecked.status = DependencyInsightStatus::Offline;
    assert_eq!(
        card_for(unchecked, Vec::new()).verdict,
        AdvisoryVerdict::Unchecked(copy::DEPENDENCY_CARD_REASON_OFFLINE)
    );
    let mut clean = versioned_insight("5.19.3");
    clean.status = DependencyInsightStatus::Clear;
    clean.provenance.freshness = AdvisoryFreshness::Fresh;
    clean.provenance.fetched_at_millis = Some(0);
    assert!(matches!(card_for(clean.clone(), Vec::new()).verdict, AdvisoryVerdict::Clean { .. }));
    clean.status = DependencyInsightStatus::Vulnerable;
    clean.findings = vec![AdvisoryFinding {
        identifier: AdvisoryIdentifier::canonical("RUSTSEC-0000-0001", Vec::new()),
        affected_ranges: Vec::new(),
        affected_versions: Vec::new(),
        fixed_versions: vec!["5.19.4".to_owned()],
        severity: AdvisorySeverity::Unavailable,
        summary: "affected".to_owned(),
        links: Vec::new(),
        source_licence: String::new(),
        withdrawn: false,
        notice: None,
    }];
    assert!(matches!(card_for(clean, Vec::new()).verdict, AdvisoryVerdict::Affected(_)));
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
            section: None,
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
        provenance: AdvisoryProvenance {
            freshness: AdvisoryFreshness::Fresh,
            ..AdvisoryProvenance::default()
        },
        status,
    }
}

fn clear_inventory() -> MatchedInventory {
    let identity = root_identity();
    MatchedInventory {
        outcome: DependencyInventoryOutcome::Ready(Box::new(DependencyInventoryRead {
            license_concerns: Vec::new(),
            inventory: DependencyInventory {
                packages: Default::default(),
                revision_oid: HEAD.to_owned(),
                ecosystems: vec![Ecosystem::CratesIo],
                manifests: vec![MANIFEST.to_owned()],
                nodes: vec![DependencyNode {
                    identity: identity.clone(),
                    resolved_version: "2.0.0".to_owned(),
                    requires: Vec::new(),
                    used_by: 0,
                    used_in: vec![0],
                    relation: DependencyRelation::Direct,
                    manifest: MANIFEST.to_owned(),
                    lockfile: Some("Cargo.lock".to_owned()),
                    span: None,
                    license: None,
                }],
                truncated: false,
            },
            direct: vec![matched_insight(
                identity.clone(),
                "2.0.0",
                DependencyInsightStatus::Clear,
            )],
            incomplete: None,
            notices: Vec::new(),
        })),
        transitive: vec![matched_insight(
            child_identity(),
            "1.4.2",
            DependencyInsightStatus::Clear,
        )],
    }
}

fn fetched(rows: Vec<DependencyReleaseRow>) -> ReleaseFetch {
    ReleaseFetch::Fetched(Box::new(FetchedReleases {
        rows,
        failed: Default::default(),
        first_failure: None,
        no_stable_release: 0,
        unchecked: 0,
        uncached: Vec::new(),
        policy_failure: None,
        license_concerns: Vec::new(),
        today: 0,
        fetched_at_millis: 0,
    }))
}

fn evaluated(status: UpdateStatus, risk: RiskGroup) -> ReleaseFetch {
    fetched(vec![DependencyReleaseRow {
        identity: root_identity(),
        resolved_version: "2.0.0".to_owned(),
        latest: "2.1.0".to_owned(),
        wanted: Some("2.1.0".to_owned()),
        update: None,
        status: ReleaseStatus::Evaluated { status, risk },
        latest_release_day: None,
        release_days: Default::default(),
        license: None,
    }])
}

#[test]
fn a_licence_that_came_with_the_releases_reaches_the_package_and_is_judged() {
    let mut model = scoped();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, clear_inventory());
    let mut fetch = evaluated(UpdateStatus::UpToDate, RiskGroup::UpToDate);
    let ReleaseFetch::Fetched(fetched) = &mut fetch else {
        panic!("releases were fetched");
    };
    fetched.rows[0].license = Some("Proprietary".to_owned());
    fetched.license_concerns = vec![PackageLicenseConcern {
        identity: root_identity(),
        version: "2.0.0".to_owned(),
        concern: LicenseConcern::NotOpenSource,
    }];
    let _ = model.apply_releases(load.generation, fetch);
    let view = model.inventory_view(|total| 0..total);
    let DependencyInventoryBody::Rows { lines, .. } = view.body else {
        panic!("expected a populated inventory");
    };
    let why = lines.iter().find_map(|line| match line {
        DependencyLineView::Row(row) => row.why.as_ref(),
        _ => None,
    });
    assert!(why.is_some_and(|why| why.contains("Proprietary")), "{lines:?}");
}

fn check_single(model: &DependencyInsightsModel, risk: RiskGroup, facet: StatusFacet, label: &str) {
    let view = model.inventory_view(|total| 0..total);
    assert_eq!(view.packages, 1);
    let DependencyInventoryBody::Rows { lines, shown, .. } = view.body else {
        panic!("expected a populated inventory");
    };
    assert_eq!(shown, 1);
    assert_eq!(lines.len(), 2);
    let DependencyLineView::Group(group) = &lines[0] else {
        panic!("expected a risk group");
    };
    assert_eq!((group.group, group.count), (NeedGroup::of(risk), 1));
    let risk: Vec<_> = view.risk.iter().map(|&(label, count, _)| (label, count)).collect();
    assert_eq!(risk, [(group.label, 1)]);
    let DependencyLineView::Row(row) = &lines[1] else {
        panic!("expected a package row");
    };
    assert_eq!(row.status.text, label);
    let statuses =
        view.facets.iter().find(|group| group.group == FacetGroup::Status).expect("status filters");
    assert_eq!(statuses.rows.iter().filter_map(|row| row.count).sum::<usize>(), view.packages);
    assert_eq!(
        statuses
            .rows
            .iter()
            .find(|row| row.value == FacetValue::Status(facet))
            .expect("status filter")
            .count,
        Some(1)
    );
}

fn status_count(model: &DependencyInsightsModel, facet: StatusFacet) -> Option<usize> {
    let view = model.inventory_view(|total| 0..total);
    let statuses =
        view.facets.iter().find(|group| group.group == FacetGroup::Status).expect("status filters");
    statuses
        .rows
        .iter()
        .find(|row| row.value == FacetValue::Status(facet))
        .expect("status filter")
        .count
}

#[test]
fn a_clear_package_offline_has_no_known_problem_and_unknown_counts_stay_unknown() {
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, clear_inventory());
    let _ = model.apply_releases(load.generation, ReleaseFetch::Offline);
    model.finish_releases(load.generation);
    assert_eq!(status_count(&model, StatusFacet::NoKnownProblem), Some(1));
    assert_eq!(status_count(&model, StatusFacet::Unassessed), Some(0));
    assert_eq!(status_count(&model, StatusFacet::Outdated), None);
    let _ = model.apply_releases(load.generation, fetched(Vec::new()));
    let reload = model.begin_inventory();
    let _ = model.apply_inventory(reload.generation, clear_inventory());
    let _ = model.apply_releases(reload.generation, fetched(Vec::new()));
    assert_eq!(status_count(&model, StatusFacet::Outdated), Some(0));
}

#[test]
fn problems_that_were_not_looked_up_are_not_counted_as_zero() {
    let mut inventory = clear_inventory();
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("a matched inventory is ready");
    };
    read.direct[0].status = DependencyInsightStatus::Offline;
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, inventory);
    assert_eq!(status_count(&model, StatusFacet::Vulnerable), None);
    assert_eq!(status_count(&model, StatusFacet::Unmaintained), None);
}

#[test]
fn missing_advisory_data_reads_as_checking_until_loaded_and_then_as_not_downloaded() {
    let mut inventory = clear_inventory();
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("a matched inventory is ready");
    };
    read.direct[0].status = DependencyInsightStatus::Offline;
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, inventory);
    let check = |model: &DependencyInsightsModel, label| {
        check_single(model, RiskGroup::Unassessed, StatusFacet::Unassessed, label);
    };
    check(&model, copy::COMMON_CHECKING.as_str());
    model.finish_releases(load.generation);
    check(&model, copy::DEPENDENCY_STATUS_NOT_CHECKED.as_str());
}

fn reevaluating_model() -> (DependencyInsightsModel, u64) {
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, clear_inventory());
    let _ = model
        .apply_releases(load.generation, evaluated(UpdateStatus::UpToDate, RiskGroup::UpToDate));
    let (generation, _) = model.begin_reevaluation().expect("a policy change reads again");
    (model, generation)
}

#[test]
fn a_policy_change_takes_up_to_date_back_while_versions_are_read_again() {
    let (model, _) = reevaluating_model();
    check_single(
        &model,
        RiskGroup::NoKnownProblem,
        StatusFacet::NoKnownProblem,
        copy::DEPENDENCY_STATUS_CLEAR.as_str(),
    );
}

#[test]
fn a_policy_change_without_new_versions_does_not_keep_up_to_date() {
    let (mut offline, generation) = reevaluating_model();
    let _ = offline.apply_releases(generation, ReleaseFetch::Offline);
    let (mut failed, generation) = reevaluating_model();
    let _ = failed.fail_releases(generation);
    for model in [offline, failed] {
        check_single(
            &model,
            RiskGroup::NoKnownProblem,
            StatusFacet::NoKnownProblem,
            copy::DEPENDENCY_STATUS_CLEAR.as_str(),
        );
    }
}

#[test]
fn advisory_clear_packages_need_release_answers_before_being_up_to_date() {
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, clear_inventory());
    check_single(
        &model,
        RiskGroup::NoKnownProblem,
        StatusFacet::NoKnownProblem,
        copy::DEPENDENCY_STATUS_CLEAR.as_str(),
    );
    let _ = model.apply_releases(load.generation, fetched(Vec::new()));
    model.toggle_facet(FacetValue::Status(StatusFacet::NoKnownProblem));
    check_single(
        &model,
        RiskGroup::NoKnownProblem,
        StatusFacet::NoKnownProblem,
        copy::DEPENDENCY_STATUS_CLEAR.as_str(),
    );
    let _ = model
        .apply_releases(load.generation, evaluated(UpdateStatus::UpToDate, RiskGroup::UpToDate));
    assert_eq!(model.inventory_view(|total| 0..total).body, DependencyInventoryBody::NoMatches);
    model.toggle_facet(FacetValue::Status(StatusFacet::NoKnownProblem));
    check_single(
        &model,
        RiskGroup::UpToDate,
        StatusFacet::UpToDate,
        copy::COMMON_UP_TO_DATE.as_str(),
    );
    let reload = model.begin_inventory();
    let _ = model.apply_inventory(reload.generation, clear_inventory());
    check_single(
        &model,
        RiskGroup::NoKnownProblem,
        StatusFacet::NoKnownProblem,
        copy::DEPENDENCY_STATUS_CLEAR.as_str(),
    );
    let _ = model.apply_releases(
        reload.generation,
        evaluated(UpdateStatus::Outdated { lapsed: None }, RiskGroup::MinorBehind),
    );
    check_single(
        &model,
        RiskGroup::MinorBehind,
        StatusFacet::Outdated,
        copy::COMMON_OUTDATED.as_str(),
    );
    let (generation, rows) = model.begin_reevaluation().expect("a policy change reads again");
    assert_eq!(rows.len(), 2, "direct and transitive packages are read again");
    let _ = model
        .apply_releases(reload.generation, evaluated(UpdateStatus::UpToDate, RiskGroup::UpToDate));
    check_single(
        &model,
        RiskGroup::NoKnownProblem,
        StatusFacet::NoKnownProblem,
        copy::DEPENDENCY_STATUS_CLEAR.as_str(),
    );
    let _ = model.apply_releases(
        generation,
        evaluated(UpdateStatus::Cooling { days_left: Some(4) }, RiskGroup::Cooling),
    );
    check_single(
        &model,
        RiskGroup::Cooling,
        StatusFacet::Cooling,
        copy::DEPENDENCY_STATUS_COOLING.as_str(),
    );
    model.begin_inventory();
    assert!(model.begin_reevaluation().is_none(), "the running read already uses the new policy");
}

#[test]
fn reopening_dependencies_defers_tree_child_status_until_matching_finishes() {
    let root = root_identity();
    let child = child_identity();
    let root_node = DependencyNode {
        identity: root.clone(),
        resolved_version: "2.0.0".to_owned(),
        requires: Vec::new(),
        used_by: 0,
        used_in: vec![0],
        relation: DependencyRelation::Direct,
        manifest: MANIFEST.to_owned(),
        lockfile: Some("Cargo.lock".to_owned()),
        span: None,
        license: None,
    };
    let child_node = DependencyNode {
        identity: child.clone(),
        resolved_version: "1.4.2".to_owned(),
        requires: Vec::new(),
        used_by: 0,
        used_in: vec![0],
        relation: DependencyRelation::Transitive { depth: 1 },
        manifest: MANIFEST.to_owned(),
        lockfile: Some("Cargo.lock".to_owned()),
        span: None,
        license: None,
    };

    let mut model = DependencyInsightsModel::default();
    model.toggle_group_by_risk();
    let first = model.begin_inventory();
    let matched = |child_status| MatchedInventory {
        outcome: DependencyInventoryOutcome::Ready(Box::new(DependencyInventoryRead {
            license_concerns: Vec::new(),
            inventory: DependencyInventory {
                packages: Default::default(),
                revision_oid: HEAD.to_owned(),
                ecosystems: vec![Ecosystem::CratesIo],
                manifests: vec![MANIFEST.to_owned()],
                nodes: vec![root_node.clone(), child_node.clone()],
                truncated: false,
            },
            direct: vec![matched_insight(root.clone(), "2.0.0", DependencyInsightStatus::Clear)],
            incomplete: None,
            notices: Vec::new(),
        })),
        transitive: vec![matched_insight(child.clone(), "1.4.2", child_status)],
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
        assert_eq!(row.status.text, copy::COMMON_CHECKING.as_str());
        assert!(row.status_unreported);
        assert_eq!(row.status_note, gitvane_gpui::model::StatusNote::None);
    }

    assert!(!view.facets.is_empty());
    assert!(view.facets.iter().all(|group| group.group != FacetGroup::Status));
    assert!(view.summary.is_none());
    assert_eq!(view.advisories_status.as_deref(), Some(copy::DEPENDENCY_DATA_SYNCING.as_str()));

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
    let _ = model.apply_explore(explore_generation, ExploreData::Tree(tree.clone().into()));
    assert!(model.explore().view(true).tree.is_empty());
    let _ = model.apply_inventory(second.generation, matched(DependencyInsightStatus::Vulnerable));
    let rows = model.explore().view(true).tree;
    let child_row = rows.iter().find(|row| row.name == "arbitrary").expect("child row");
    assert_eq!(
        child_row.status.text,
        copy::DEPENDENCY_FILTER_VULNERABLE.as_str(),
        "a tree child should resolve its status from the matched inventory row"
    );

    assert_eq!(rows.len(), 2);
    let selected = model.select_row(PackageId::of(&root)).expect("root selected");
    let _ =
        model.apply_explore(selected.explore_generation, ExploreData::Tree(tree.clone().into()));
    let _ = model.explore_mut().toggle(0);
    let collapsed = model.explore().view(true).tree;
    assert_eq!(collapsed.len(), 1);
    let _ = model.apply_releases(
        second.generation,
        ReleaseFetch::Fetched(Box::new(FetchedReleases {
            rows: vec![DependencyReleaseRow {
                identity: root.clone(),
                resolved_version: "2.0.0".to_owned(),
                latest: "2.1.0".to_owned(),
                wanted: Some("2.1.0".to_owned()),
                update: None,
                status: ReleaseStatus::Evaluated {
                    status: gitvane_core::dependency_policy::UpdateStatus::Deferred {
                        days_left: Some(3),
                    },
                    risk: gitvane_core::dependency_policy::RiskGroup::DeferredOrSkipped,
                },
                latest_release_day: None,
                release_days: Default::default(),
                license: None,
            }],
            failed: Default::default(),
            first_failure: None,
            no_stable_release: 0,
            uncached: Vec::new(),
            policy_failure: None,
            license_concerns: Vec::new(),
            unchecked: 0,
            fetched_at_millis: 0,
            today: 0,
        })),
    );
    let refreshed = model.explore().view(true).tree;
    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0].status.text, copy::DEPENDENCY_STATUS_DEFERRED.as_str());
    assert!(!refreshed[0].expanded);
    assert_eq!(model.selected_identity(), Some(&root));
    let _ = model.explore_mut().toggle(0);
    assert_eq!(model.explore().view(true).tree.len(), 2);

    let mut missing = tree;
    missing.nodes[1].identity.name = "not-in-inventory".to_owned();
    let missing_generation = model.explore_mut().begin(root.clone());
    let failures = model
        .apply_explore(missing_generation, ExploreData::Tree(missing.into()))
        .expect("a missing identity is reported");
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("not-in-inventory"));
    assert!(model.explore().view(true).tree.is_empty());

    assert!(model.config_refusal().is_none());
    let mut listed = matched(DependencyInsightStatus::Unknown);
    let DependencyInventoryOutcome::Ready(read) = &mut listed.outcome else {
        panic!("a listed inventory is ready");
    };
    read.direct[0].status = DependencyInsightStatus::Unknown;
    let mut added = child_node.clone();
    added.identity.name = "added".to_owned();
    read.inventory.nodes.push(added);
    let _ = model.begin_inventory();
    model.list_inventory(listed);
    assert_eq!(model.inventory_view(|total| 0..total).packages, 2);
    assert!(model.fail_matching().is_none());
    let unchecked = model.inventory_view(|total| 0..total);
    assert_eq!(unchecked.packages, 3);
    assert_eq!(
        unchecked.advisories_status.as_deref(),
        Some(copy::COMMON_NOT_CHECKED_NICHT_GEPRUEFT.as_str())
    );
    let DependencyInventoryBody::Rows { lines, .. } = &unchecked.body else {
        panic!("a failed advisory check keeps the listed packages");
    };
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|line| matches!(line, DependencyLineView::Row(row)
        if row.status.label == copy::COMMON_NOT_CHECKED.as_str())));
    assert_eq!(model.config_refusal(), Some(copy::DEPENDENCY_CONFIG_UNCHECKED.as_str()));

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
    let card = model.token_card(&tokens[0].key).expect("card");
    assert_eq!(card.manifest.as_deref(), Some("nested/Cargo.toml"));
}

#[test]
fn a_manifest_filter_lists_what_the_manifest_uses_under_another_manifest() {
    let other = "crates/other/Cargo.toml";
    let node = |name: &str, manifest: &str, used_in: &[u32]| DependencyNode {
        identity: DependencyIdentity {
            name: name.to_owned(),
            version: Some("1.0.0".to_owned()),
            manifest_path: manifest.to_owned(),
            ..root_identity()
        },
        resolved_version: "1.0.0".to_owned(),
        requires: Vec::new(),
        used_by: 0,
        used_in: used_in.to_vec(),
        relation: DependencyRelation::Direct,
        manifest: manifest.to_owned(),
        lockfile: Some("Cargo.lock".to_owned()),
        span: None,
        license: None,
    };
    let nodes = vec![
        node("first", MANIFEST, &[0]),
        node("second", other, &[1]),
        node("shared", other, &[0, 1]),
    ];
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(
        load.generation,
        MatchedInventory {
            outcome: DependencyInventoryOutcome::Ready(Box::new(DependencyInventoryRead {
                license_concerns: Vec::new(),
                inventory: DependencyInventory {
                    packages: Default::default(),
                    revision_oid: HEAD.to_owned(),
                    ecosystems: vec![Ecosystem::CratesIo],
                    manifests: vec![MANIFEST.to_owned(), other.to_owned()],
                    nodes,
                    truncated: false,
                },
                direct: Vec::new(),
                incomplete: None,
                notices: Vec::new(),
            })),
            transitive: Vec::new(),
        },
    );
    model.toggle_facet(FacetValue::Manifest(0));
    let DependencyInventoryBody::Rows { lines, .. } = model.inventory_view(|total| 0..total).body
    else {
        panic!("inventory rows");
    };
    let mut names: Vec<_> = lines
        .iter()
        .filter_map(|line| match line {
            DependencyLineView::Row(row) => Some(row.name.as_str()),
            _ => None,
        })
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["first", "shared"]);
}

fn fixes_shown(installed: &str, findings: Vec<AdvisoryFinding>) -> Vec<Option<String>> {
    let identity = root_identity();
    let mut vulnerable =
        matched_insight(identity.clone(), installed, DependencyInsightStatus::Vulnerable);
    vulnerable.findings = findings;
    let node = DependencyNode {
        identity: identity.clone(),
        resolved_version: installed.to_owned(),
        requires: Vec::new(),
        used_by: 0,
        used_in: vec![0],
        relation: DependencyRelation::Direct,
        manifest: identity.manifest_path.clone(),
        lockfile: None,
        span: None,
        license: None,
    };
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(
        load.generation,
        MatchedInventory {
            outcome: DependencyInventoryOutcome::Ready(Box::new(DependencyInventoryRead {
                license_concerns: Vec::new(),
                inventory: DependencyInventory {
                    packages: Default::default(),
                    revision_oid: HEAD.to_owned(),
                    ecosystems: vec![Ecosystem::CratesIo],
                    manifests: vec![MANIFEST.to_owned()],
                    nodes: vec![node],
                    truncated: false,
                },
                direct: vec![vulnerable],
                incomplete: None,
                notices: Vec::new(),
            })),
            transitive: Vec::new(),
        },
    );
    let DependencyInventoryBody::Rows { lines, .. } = model.inventory_view(|total| 0..total).body
    else {
        panic!("inventory rows");
    };
    lines
        .iter()
        .filter_map(|line| match line {
            DependencyLineView::Row(row) => Some(row.fixed_from.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_fixed_version_is_the_lowest_one_that_clears_every_advisory() {
    let advisory = |id: &str, ranges: [(&str, &str); 2]| AdvisoryFinding {
        identifier: AdvisoryIdentifier::canonical(id, Vec::new()),
        affected_ranges: ranges
            .into_iter()
            .map(|(introduced, fixed)| AdvisoryVersionRange {
                kind: AdvisoryRangeKind::Semver,
                introduced: introduced.to_owned(),
                fixed: Some(fixed.to_owned()),
                last_affected: None,
                limit: None,
            })
            .collect(),
        affected_versions: Vec::new(),
        fixed_versions: ranges.into_iter().map(|(_, fixed)| fixed.to_owned()).collect(),
        severity: AdvisorySeverity::Unavailable,
        summary: String::new(),
        links: Vec::new(),
        source_licence: String::new(),
        withdrawn: false,
        notice: None,
    };
    let findings = vec![
        advisory("RUSTSEC-1", [("0", "5.19.3"), ("6.0.0", "6.12.0")]),
        advisory("RUSTSEC-2", [("0", "5.19.1"), ("6.0.0", "6.9.0")]),
        advisory("RUSTSEC-3", [("0", "5.19.2"), ("6.0.0", "6.10.0")]),
        AdvisoryFinding {
            affected_ranges: vec![AdvisoryVersionRange {
                kind: AdvisoryRangeKind::Semver,
                introduced: "0".to_owned(),
                fixed: None,
                last_affected: None,
                limit: None,
            }],
            fixed_versions: Vec::new(),
            notice: Some(AdvisoryNotice::Unmaintained),
            ..advisory("RUSTSEC-4", [("0", "9.0.0"), ("10.0.0", "10.1.0")])
        },
    ];
    assert_eq!(fixes_shown("4.4.0", findings), [Some("5.19.3".to_owned())]);
}

#[test]
fn a_fix_in_one_range_is_offered_although_a_later_range_is_open() {
    let range = |introduced: &str, fixed: Option<&str>| AdvisoryVersionRange {
        kind: AdvisoryRangeKind::Semver,
        introduced: introduced.to_owned(),
        fixed: fixed.map(str::to_owned),
        last_affected: None,
        limit: None,
    };
    let finding = AdvisoryFinding {
        identifier: AdvisoryIdentifier::canonical("RUSTSEC-1", Vec::new()),
        affected_ranges: vec![range("0", Some("1.0.0")), range("2.0.0", None)],
        affected_versions: Vec::new(),
        fixed_versions: vec!["1.0.0".to_owned()],
        severity: AdvisorySeverity::Unavailable,
        summary: String::new(),
        links: Vec::new(),
        source_licence: String::new(),
        withdrawn: false,
        notice: None,
    };
    assert_eq!(fixes_shown("0.5.0", vec![finding]), [Some("1.0.0".to_owned())]);
}

#[test]
fn a_shared_package_names_every_manifest_and_offers_only_a_secure_advisory_link() {
    let identity = root_identity();
    let mut other = identity.clone();
    other.manifest_path = "crates/other/Cargo.toml".to_owned();
    let node = |identity: &DependencyIdentity| DependencyNode {
        identity: identity.clone(),
        resolved_version: "2.0.0".to_owned(),
        requires: Vec::new(),
        used_by: 0,
        used_in: vec![0, 1],
        relation: DependencyRelation::Direct,
        manifest: identity.manifest_path.clone(),
        lockfile: None,
        span: None,
        license: None,
    };
    let mut vulnerable =
        matched_insight(identity.clone(), "2.0.0", DependencyInsightStatus::Vulnerable);
    vulnerable.findings = vec![AdvisoryFinding {
        identifier: AdvisoryIdentifier::canonical("RUSTSEC-1", Vec::new()),
        affected_ranges: Vec::new(),
        affected_versions: Vec::new(),
        fixed_versions: vec!["2.1.0".to_owned(), "3.0.0".to_owned(), "2.1.0".to_owned()],
        severity: AdvisorySeverity::Unavailable,
        summary: "unsafe\u{202e} advisory\0".to_owned(),
        links: vec![
            "http://example.com/RUSTSEC-1".to_owned(),
            "https://RUSTSEC-1@evil.example/x".to_owned(),
            "https://example.com/RUSTSEC-1".to_owned(),
        ],
        source_licence: String::new(),
        withdrawn: false,
        notice: None,
    }];
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(
        load.generation,
        MatchedInventory {
            outcome: DependencyInventoryOutcome::Ready(Box::new(DependencyInventoryRead {
                license_concerns: Vec::new(),
                inventory: DependencyInventory {
                    packages: Default::default(),
                    revision_oid: HEAD.to_owned(),
                    ecosystems: vec![Ecosystem::CratesIo],
                    manifests: vec![MANIFEST.to_owned(), "crates/other/Cargo.toml".to_owned()],
                    nodes: vec![node(&identity), node(&other)],
                    truncated: false,
                },
                direct: vec![vulnerable],
                incomplete: None,
                notices: Vec::new(),
            })),
            transitive: Vec::new(),
        },
    );
    let selection = model.select_row(PackageId::of(&identity)).expect("row");
    model.apply_selection_detail(
        selection.generation,
        false,
        DependencyDetail {
            license_concerns: Vec::new(),
            license_failure: None,
            path: identity.manifest_path.clone(),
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
    let facts = model.selection_view().and_then(|view| view.facts).expect("facts");
    assert_eq!(facts.explore.fix.versions, ["2.1.0", "3.0.0"]);
    model.explore_mut().open_fix(facts.explore.fix.versions.clone());
    assert!(model.fix_view().expect("fix").open);
    model.explore_mut().dismiss_plan();
    assert!(!model.fix_view().expect("fix").open);
    assert_eq!(facts.advisories.len(), 1);
    assert_eq!(facts.advisories[0].summary, "unsafe advisory");
    assert_eq!(facts.manifests, [MANIFEST, "crates/other/Cargo.toml"]);
    assert_eq!(model.advisory_link(0).as_deref(), Some("https://example.com/RUSTSEC-1"));
}

#[test]
fn branch_totals_count_shared_descendants_once_and_reject_invalid_edges() {
    let identity = root_identity();
    let mut model = DependencyInsightsModel::default();
    let state = model.explore_mut();
    let generation = state.begin(identity.clone());
    let status = gitvane_gpui::model::DependencyStatus {
        text: copy::DEPENDENCY_STATUS_CLEAR,
        label: copy::DEPENDENCY_STATUS_CLEAR,
        tone: gitvane_gpui::atoms::BadgeTone::Neutral,
        icon: gitvane_gpui::atoms::IconName::CircleDot,
    };
    let mut nodes: Vec<_> = (0..4)
        .map(|index| DependencyTreeNode {
            identity: DependencyIdentity { name: format!("package-{index}"), ..identity.clone() },
            version: "2.0.0".to_owned(),
            depth: index,
            children: Vec::new(),
            status: DependencyInsightStatus::Clear,
            advisory_count: 0,
            license: (index != 2).then(|| "MIT".to_owned()),
        })
        .collect();
    assert_eq!(nodes.len(), 4);
    nodes[0].identity = identity;
    nodes[0].children = vec![1, 2];
    nodes[1].children = vec![3];
    nodes[2].children = vec![3];
    let mut tree = DependencyTreeView {
        manifest: MANIFEST.to_owned(),
        nodes,
        roots: vec![0],
        truncated: false,
    };
    let resolved: Vec<_> = (0..4)
        .map(|advisories| NodeState {
            status,
            advisories,
            troubled: advisories > 0,
            licence_gap: None,
            license: None,
        })
        .collect();
    assert!(
        state.apply(generation, ExploreData::Tree(tree.clone().into()), resolved.clone()).is_none()
    );
    let rows = state.view(true).tree;
    assert_eq!(rows.len(), 3);
    assert_eq!((rows[0].inside, rows[0].members), (3, 3));
    assert_eq!((rows[1].inside, rows[1].members), (1, 1));
    assert!(state.toggle(1).is_none());
    assert!(state.toggle(3).is_none());
    let expanded = state.view(true).tree;
    assert_eq!(expanded.len(), 5);
    assert_eq!(expanded[2].name, expanded[4].name);
    assert!(!expanded[2].reference && expanded[4].reference);
    tree.nodes[3].children.push(99);
    assert_eq!(
        state
            .apply(generation, ExploreData::Tree(tree.into()), resolved)
            .expect("invalid edge")
            .len(),
        1
    );
    assert!(state.view(true).tree.is_empty());
}

fn forest_model(edges: &[&[u32]], roots: Vec<u32>) -> DependencyInsightsModel {
    judged_forest_model(edges, roots, &[])
}

fn judged_forest_model(
    edges: &[&[u32]],
    roots: Vec<u32>,
    misfits: &[usize],
) -> DependencyInsightsModel {
    let identities: Vec<_> = (0..edges.len())
        .map(|index| DependencyIdentity {
            name: format!("package-{index}"),
            version: Some("1.0.0".to_owned()),
            ..root_identity()
        })
        .collect();
    let tree = DependencyTreeView {
        manifest: MANIFEST.to_owned(),
        nodes: identities
            .into_iter()
            .enumerate()
            .map(|(index, identity)| DependencyTreeNode {
                identity,
                version: "1.0.0".to_owned(),
                depth: 0,
                children: edges[index].to_vec(),
                status: DependencyInsightStatus::Unknown,
                advisory_count: 0,
                license: Some(if index == 0 { "MIT" } else { "Apache-2.0" }.to_owned()),
            })
            .collect(),
        roots,
        truncated: false,
    };
    let mut model = scoped();
    let load = model.begin_inventory();
    let mut inventory = forest_inventory(&tree);
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("a matched inventory is ready");
    };
    read.license_concerns = misfits
        .iter()
        .map(|&index| PackageLicenseConcern {
            identity: tree.nodes[index].identity.clone(),
            version: tree.nodes[index].version.clone(),
            concern: LicenseConcern::NotOpenSource,
        })
        .collect();
    let _ = model.apply_inventory(load.generation, inventory);
    assert!(!model.tree_mode());
    model.set_tree_mode(true);
    let loads = model.begin_forest();
    assert_eq!(loads.len(), 1);
    let (_, _, _, prepare) = loads.into_iter().next().expect("manifest");
    model.apply_forest(load.generation, MANIFEST.to_owned(), prepare(tree));
    project_forest(&mut model);
    model
}

fn forest_inventory(tree: &DependencyTreeView) -> MatchedInventory {
    let nodes: Vec<_> = tree
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| DependencyNode {
            identity: node.identity.clone(),
            resolved_version: node.version.clone(),
            requires: Vec::new(),
            used_by: 0,
            used_in: vec![0],
            relation: if tree.roots.contains(&(index as u32)) {
                DependencyRelation::Direct
            } else {
                DependencyRelation::Transitive { depth: 1 }
            },
            manifest: tree.manifest.clone(),
            lockfile: Some("Cargo.lock".to_owned()),
            span: None,
            license: node.license.clone(),
        })
        .collect();
    let direct = nodes
        .iter()
        .map(|node| {
            matched_insight(
                node.identity.clone(),
                &node.resolved_version,
                DependencyInsightStatus::Clear,
            )
        })
        .collect();
    MatchedInventory {
        outcome: DependencyInventoryOutcome::Ready(Box::new(DependencyInventoryRead {
            license_concerns: Vec::new(),
            inventory: DependencyInventory {
                packages: Default::default(),
                revision_oid: HEAD.to_owned(),
                ecosystems: vec![Ecosystem::CratesIo],
                manifests: vec![tree.manifest.clone()],
                nodes,
                truncated: false,
            },
            direct,
            incomplete: None,
            notices: Vec::new(),
        })),
        transitive: Vec::new(),
    }
}

fn project_forest(model: &mut DependencyInsightsModel) {
    let jobs = model.begin_forest_projection();
    assert!(!jobs.is_empty());
    for (manifest, generation, _, project) in jobs {
        model.apply_forest_projection(manifest, generation, project());
    }
}

fn forest_rows(model: &DependencyInsightsModel) -> Vec<(usize, gitvane_gpui::model::TreeRowView)> {
    let DependencyInventoryBody::Rows { lines, .. } = model.inventory_view(|total| 0..total).body
    else {
        panic!("tree rows");
    };
    lines
        .into_iter()
        .filter_map(|line| match line {
            DependencyLineView::Tree { position, tree, .. } => Some((position, *tree)),
            _ => None,
        })
        .collect()
}

#[test]
fn inventory_tree_folds_and_filters_keep_matching_ancestors() {
    use gitvane_gpui::model::{FacetValue, RelationFacet};
    let mut model = forest_model(&[&[1], &[], &[]], vec![0, 2]);
    let folded = forest_rows(&model);
    assert_eq!(folded.len(), 2);
    model.toggle_inventory_tree(folded[0].0);
    model.toggle_inventory_tree(folded[0].0);
    assert_eq!(forest_rows(&model), folded);
    model.select_inventory_tree(folded[0].0).expect("root selection");
    assert!(model.tree_horizontal(true).is_none());
    assert!(model.tree_horizontal(false).is_none());
    assert_eq!(forest_rows(&model), folded);
    assert!(model.tree_horizontal(true).is_none());
    let (_, child) =
        model.step_selection(gitvane_gpui::model::DependencyStep::Next).expect("first child");
    assert_eq!(child.identity.name, "package-1");
    model.toggle_inventory_tree(folded[0].0);
    model.toggle_inventory_tree(folded[0].0);
    project_forest(&mut model);
    let expanded = forest_rows(&model);
    assert_eq!(expanded.len(), folded.len() + 1);
    assert_eq!(expanded[1].1.depth, expanded[0].1.depth + 1);
    model.toggle_inventory_tree(expanded[0].0);
    project_forest(&mut model);
    assert_eq!(forest_rows(&model).len(), folded.len());
    model.set_query("package-1".to_owned());
    model.toggle_facet(FacetValue::Relation(RelationFacet::Transitive));
    project_forest(&mut model);
    let filtered = forest_rows(&model);
    assert_eq!(filtered.len(), 2);
    assert_eq!(filtered[0].1.name, "package-0");
    assert_eq!(filtered[1].1.name, "package-1");
    assert!(filtered[0].1.expanded);
    let selected = model.select_inventory_tree(filtered[1].0).expect("selection");
    assert_eq!(selected.identity.name, filtered[1].1.name);
    model.toggle_inventory_tree(filtered[0].0);
    project_forest(&mut model);
    assert_eq!(forest_rows(&model).len(), filtered.len() - 1);
    model.clear_filters();
    let pending = model.begin_forest_projection();
    assert_eq!(pending.len(), 1);
    model.toggle_inventory_tree(filtered[0].0);
    for (manifest, generation, _, project) in pending {
        model.apply_forest_projection(manifest, generation, project());
    }
    project_forest(&mut model);
    assert_eq!(forest_rows(&model).len(), expanded.len());
    model.set_tree_mode(false);
    assert!(!model.tree_mode());
    model.set_tree_mode(true);
    assert!(model.tree_mode());
    model.set_query("no-such-package".to_owned());
    project_forest(&mut model);
    assert_eq!(model.inventory_view(|total| 0..total).body, DependencyInventoryBody::NoMatches);
}

#[test]
fn inventory_tree_shared_nodes_are_terminal_references() {
    use gitvane_gpui::model::FacetValue;
    let mut model = forest_model(&[&[2], &[2], &[]], vec![0, 1]);
    model.toggle_facet(FacetValue::Ecosystem(Ecosystem::CratesIo));
    project_forest(&mut model);
    let rows = forest_rows(&model);
    assert_eq!(rows.len(), 4);
    let references: Vec<_> = rows.iter().filter(|(_, row)| row.reference).collect();
    assert_eq!(references.len(), 1);
    assert!(references.iter().all(|(_, row)| !row.expandable && !row.expanded));
    for (position, _) in references {
        model.toggle_inventory_tree(*position);
    }
    assert!(model.begin_forest_projection().is_empty());
    let DependencyInventoryBody::Rows { lines, total, first, .. } =
        model.inventory_view(|total| total - 1..total).body
    else {
        panic!("windowed tree");
    };
    assert_eq!(total, rows.len() + 1);
    assert_eq!(first, total - 1);
    assert_eq!(lines.len(), 1);
    let mut tree = (*model.shared_forest_tree(MANIFEST).expect("shared tree")).clone();
    tree.nodes[2].children.push(99);
    let mut invalid = scoped();
    let load = invalid.begin_inventory();
    invalid.apply_inventory(load.generation, forest_inventory(&tree));
    invalid.set_tree_mode(true);
    let loads = invalid.begin_forest();
    assert_eq!(loads.len(), 1);
    let (_, _, _, prepare) = loads.into_iter().next().expect("tree preparer");
    assert!(
        matches!(prepare(tree), Err(error) if error.to_string().contains(copy::DEPENDENCY_TREE_INVALID.as_str()))
    );
}

#[test]
fn inventory_tree_keeps_a_shared_package_on_its_shortest_way() {
    let mut model = forest_model(&[&[1, 2], &[2], &[3], &[]], vec![0]);
    model.toggle_inventory_tree(forest_rows(&model)[0].0);
    let rows = forest_rows(&model);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].1.name, "package-2");
    assert!(!rows[2].1.reference);
    assert!(rows[2].1.expandable);
    model.toggle_inventory_tree(rows[1].0);
    let rows = forest_rows(&model);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[2].1.name, "package-2");
    assert!(rows[2].1.reference);
    assert!(!rows[3].1.reference);
}

#[test]
fn inventory_tree_reference_target_stays_fixed_when_an_earlier_branch_opens() {
    let mut model = forest_model(&[&[2], &[2], &[3], &[]], vec![0, 1]);
    let folded = forest_rows(&model);
    assert_eq!(folded.len(), 2);
    model.toggle_inventory_tree(folded[1].0);
    assert_eq!(forest_rows(&model).len(), folded.len() + 1);
    project_forest(&mut model);
    let later = forest_rows(&model);
    assert_eq!(later.len(), 3);
    assert!(later[2].1.reference);
    assert!(!later[2].1.expandable);
    model.select_inventory_tree(later[2].0).expect("reference selection");
    project_forest(&mut model);
    let revealed = forest_rows(&model);
    assert_eq!(revealed.len(), 4);
    assert!(!revealed[1].1.reference);
    assert!(revealed[3].1.reference);
    assert_eq!(model.take_forest_reveal(), Some(revealed[1].0));
    model.toggle_inventory_tree(revealed[1].0);
    project_forest(&mut model);
    let expanded = forest_rows(&model);
    assert_eq!(expanded.len(), 5);
    assert_eq!(expanded[2].1.name, "package-3");
    model.toggle_inventory_tree(expanded[3].0);
    project_forest(&mut model);
    let closed = forest_rows(&model);
    assert_eq!(closed.len(), 4);
    assert_eq!(closed[2].1.name, "package-3");
    let tree = model.shared_forest_tree(MANIFEST).expect("cached tree");
    let reload = model.begin_inventory();
    assert_eq!(forest_rows(&model), closed);
    assert!(model.begin_forest().is_empty());
    let mut inventory = forest_inventory(&tree);
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("inventory")
    };
    read.inventory.nodes.reverse();
    model.apply_inventory(reload.generation, inventory);
    assert_eq!(forest_rows(&model), closed);
    assert!(model.begin_forest().is_empty());
    let DependencyInventoryBody::Rows { lines, .. } = model.inventory_view(|total| 0..total).body
    else {
        panic!("retained rows")
    };
    let names: Vec<_> = lines
        .iter()
        .filter_map(|line| match line {
            DependencyLineView::Tree { row, tree, .. } => Some((&row.name, &tree.name)),
            _ => None,
        })
        .collect();
    assert_eq!(names.len(), closed.len());
    assert!(names.iter().all(|(name, tree)| name == tree));
    project_forest(&mut model);
    assert_eq!(forest_rows(&model), closed);
    let mut shifted = (*tree).clone();
    for node in &mut shifted.nodes {
        for child in &mut node.children {
            *child += 1;
        }
    }
    for root in &mut shifted.roots {
        *root += 1;
    }
    let mut root = shifted.nodes[0].clone();
    root.identity.name = "new-root".to_owned();
    root.children.clear();
    shifted.nodes.insert(0, root);
    shifted.roots.insert(0, 0);
    let reload = model.begin_inventory();
    let mut inventory = forest_inventory(&shifted);
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("inventory")
    };
    read.inventory.revision_oid = PARENT.to_owned();
    model.apply_inventory(reload.generation, inventory);
    assert_eq!(forest_rows(&model), closed);
    let loads = model.begin_forest();
    assert_eq!(loads.len(), 1);
    let (generation, _, manifest, prepare) = loads.into_iter().next().expect("replacement tree");
    model.apply_forest(generation, manifest, prepare(shifted));
    assert_eq!(forest_rows(&model), closed);
    project_forest(&mut model);
    let shifted = forest_rows(&model);
    assert_eq!(shifted.len(), closed.len() + 1);
    assert_eq!(shifted[0].1.name, "new-root");
    assert!(shifted[1].1.expanded);
    assert!(shifted[2].1.expanded);
    assert_eq!(shifted[3].1.name, "package-3");
    let reload = model.begin_inventory();
    let mut inventory = forest_inventory(&tree);
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("inventory")
    };
    read.inventory.nodes.clear();
    read.direct.clear();
    model.apply_inventory(reload.generation, inventory);
    assert_eq!(model.inventory_view(|total| 0..total).body, DependencyInventoryBody::NoManifests);
}

const INVENTORY_ROW_HOST_WIDTH_PX: f32 = 1280.0;

fn vulnerable_cooldown_bypassed_row() -> DependencyInventoryRowView {
    DependencyInventoryRowView {
        key: PackageId::of(&root_identity()),
        name: "demo-package".to_owned(),
        version: "1.0.0".to_owned(),
        ecosystem: Ecosystem::CratesIo.name(),
        manifest: MANIFEST.to_owned(),
        direct: true,
        wanted: None,
        latest: None,
        age_days: None,
        update: None,
        advisories: 0,
        severity: None,
        stay_allowed: true,
        policy_actions: Vec::new(),
        status: DependencyStatus {
            text: copy::DEPENDENCY_FILTER_VULNERABLE,
            label: copy::DEPENDENCY_FILTER_VULNERABLE,
            tone: BadgeTone::Critical,
            icon: IconName::TriangleAlert,
        },
        advisories_unchecked: false,
        status_unreported: false,
        ecosystem_tone: BadgeTone::Neutral,
        status_note: StatusNote::Marker(
            copy::DEPENDENCY_STATUS_COOLDOWN_BYPASSED.to_owned(),
            BadgeTone::Warning,
        ),
        selected: false,
        menu_open: false,
        places: None,
        places_open: false,
        why: None,
        fixed_from: None,
        versions: false,
    }
}

struct InventoryRowHost {
    row: DependencyInventoryRowView,
}

impl Render for InventoryRowHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let on_action: ActionHandler<DependencyAction> = Rc::new(|_, _| {});
        div().w(px(INVENTORY_ROW_HOST_WIDTH_PX)).child(inventory_row(&self.row, None, &on_action))
    }
}

#[test]
fn the_cooldown_bypassed_chip_fits_inside_the_status_column() {
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let row = vulnerable_cooldown_bypassed_row();
    let (_, window) = cx.add_window_view(move |_, _| InventoryRowHost { row });
    support::redraw(window);

    let column = support::bounds(window, DEPENDENCY_STATUS_COLUMN_SELECTOR.to_owned())
        .expect("status column never rendered");
    let chip = support::bounds(window, DEPENDENCY_STATUS_NOTE_CHIP_SELECTOR.to_owned())
        .expect("cooldown bypassed chip never rendered");
    assert!(
        chip.origin.x >= column.origin.x && chip.right() <= column.right(),
        "cooldown bypassed chip {chip:?} escapes the status column {column:?}"
    );
}

const NARROW_COLUMN_WIDTH_PX: f32 = 200.0;
const WIDE_VALUE_WIDTH_PX: f32 = 120.0;
const WIDE_VALUE_SELECTOR: &str = "labelled-row-value";

struct NarrowRowHost;

impl Render for NarrowRowHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let value = div()
            .flex_none()
            .w(px(WIDE_VALUE_WIDTH_PX))
            .debug_selector(|| WIDE_VALUE_SELECTOR.to_owned())
            .child(WIDE_VALUE_SELECTOR);
        div()
            .w(px(NARROW_COLUMN_WIDTH_PX))
            .child(labelled_row(copy::DEPENDENCY_COOLDOWN_HOLD.as_str().repeat(2), value))
    }
}

#[test]
fn a_long_label_and_its_value_never_lie_on_each_other() {
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| NarrowRowHost);
    support::redraw(window);

    let label = support::bounds(window, LABELLED_ROW_LABEL_SELECTOR.to_owned()).expect("label");
    let value = support::bounds(window, WIDE_VALUE_SELECTOR.to_owned()).expect("value");
    assert!(
        value.left() >= label.right() || value.top() >= label.bottom(),
        "value {value:?} lies on label {label:?}"
    );
}

struct CardHost {
    view: DependencyCardView,
}

impl Render for CardHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(theme::COMMIT_CARD_WIDTH_PX)).child(dependency_hovercard(
            &self.view,
            false,
            |_, _, _| {},
            None,
        ))
    }
}

fn card_height(fixes: usize) -> gpui::Pixels {
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let view = DependencyCardView {
        name: "demo-package".to_owned(),
        ecosystem: copy::ecosystem_label(Ecosystem::CratesIo),
        manifest: None,
        from: None,
        version: "1.0.0".to_owned(),
        step: None,
        locked: None,
        fixes: vec!["DEMO-1".to_owned(); fixes],
        verdict: AdvisoryVerdict::Clean { since: None },
        licence: None,
        misfit: None,
        released: None,
    };
    let (_, window) = cx.add_window_view(move |_, _| CardHost { view });
    support::redraw(window);
    support::bounds(window, DEPENDENCY_CARD_SELECTOR.to_owned()).expect("card").size.height
}

#[test]
fn a_dependency_card_is_as_high_as_its_content() {
    assert!(card_height(0) < card_height(3));
}

const PACKAGE_FACTS_HOST_FOCUS_ID: &str = "package-facts-host-focus";

fn minimal_package_facts(why: Vec<String>) -> PackageFactsView {
    PackageFactsView {
        license: None,
        licence_problem: None,
        licence_note: None,
        help: Vec::new(),
        manifests: Vec::new(),
        hidden_manifests: 0,
        versions: Vec::new(),
        advisories: Vec::new(),
        why,
        chain: Vec::new(),
        cards: Vec::new(),
        timeline: Vec::new(),
        changelog: Vec::new(),
        changelog_incomplete: false,
        actions: Vec::new(),
        stay_enabled: false,
        form: None,
        explore: ExploreView::default(),
    }
}

fn detail_view_with_facts(facts: PackageFactsView) -> DependencyDetailView {
    DependencyDetailView {
        name: "demo-package".to_owned(),
        row: None,
        origin: None,
        status: DependencyStatus {
            text: copy::DEPENDENCY_FILTER_VULNERABLE,
            label: copy::DEPENDENCY_FILTER_VULNERABLE,
            tone: BadgeTone::Critical,
            icon: IconName::TriangleAlert,
        },
        rows: Vec::new(),
        comparison: Vec::new(),
        evidence: Vec::new(),
        corpus: Vec::new(),
        facts: Some(facts),
    }
}

struct PackageFactsHost {
    view: DependencyDetailView,
    focus: FocusRing,
}

impl Render for PackageFactsHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app: &App = cx;
        let typed: PolicyTyped = Rc::new(|_, _, _, _| {});
        let host = PolicyHost {
            element: div().id(PACKAGE_FACTS_HOST_FOCUS_ID),
            focus: (&self.focus, app),
            typed,
        };
        let on_action: ActionHandler<DependencyAction> = Rc::new(|_, _| {});
        div().w(px(theme::DEPENDENCY_DETAIL_WIDTH_PX)).child(dependency_detail_pane(
            &self.view,
            Some(host),
            &on_action,
        ))
    }
}

#[test]
fn the_package_detail_draws_the_why_and_update_policy_sections() {
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let mut facts = minimal_package_facts(vec![copy::dependency_why_direct(MANIFEST)]);
    facts.actions = vec![(PolicyKind::Skip, "Skip 2.0.0".to_owned())];
    let view = detail_view_with_facts(facts);
    let (_, window) =
        cx.add_window_view(move |_, _| PackageFactsHost { view, focus: FocusRing::default() });
    support::redraw(window);

    assert!(
        support::bounds(window, copy::DEPENDENCY_WHY_TITLE.to_owned()).is_some(),
        "the Why it is here section never drew"
    );
    assert!(
        support::bounds(window, copy::DEPENDENCY_POLICY_CARDS_TITLE.to_owned()).is_some(),
        "the Update policy section never drew"
    );
}

fn compared(changed: Vec<DependencyDelta>) -> DependencyInsightsModel {
    let mut model = DependencyInsightsModel::default();
    compare(&mut model, changed);
    model
}

fn compare(model: &mut DependencyInsightsModel, changed: Vec<DependencyDelta>) {
    let _ = model.toggle_compare();
    model.set_ref_menu(Some((RefSide::Base, vec!["main".to_owned()])));
    model.pick_ref(0).expect("base ref");
    let load = model.begin_compare().expect("compare load");
    model.apply_compare(
        load.generation,
        DependencyCompareOutcome::Ready(Box::new(DependencyInventoryDiff {
            licenses_not_judged: Vec::new(),
            licenses_unread: None,
            deny_toml_changed: false,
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
            changed,
        })),
    );
}

fn compared_over_releases(from: &str) -> DependencyInsightsModel {
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, clear_inventory());
    let ReleaseFetch::Fetched(mut releases) =
        evaluated(UpdateStatus::Outdated { lapsed: None }, RiskGroup::MinorBehind)
    else {
        panic!("fetched releases");
    };
    releases.rows[0].update = Some(UpdateKind::Minor);
    releases.rows[0].release_days =
        ["1.0.0", "1.5.0", "2.0.0", "2.1.0"].map(|version| (version.to_owned(), 0)).into();
    let _ = model.apply_releases(load.generation, ReleaseFetch::Fetched(releases));
    compare(
        &mut model,
        vec![DependencyDelta {
            identity: root_identity(),
            section: None,
            from: Some(from.to_owned()),
            to: Some("2.0.0".to_owned()),
            introduced: Vec::new(),
            fixed: Vec::new(),
            license: None,
        }],
    );
    model
}

#[test]
fn the_compare_changelog_lists_each_release_between_the_two_versions() {
    for (from, expected) in [
        ("1.0.0-rc.1", &["1.0.0-rc.1", "1.0.0", "1.5.0", "2.0.0"][..]),
        ("1.0.0", &["1.0.0", "1.5.0", "2.0.0"][..]),
        ("2.1.0", &["2.1.0", "2.1.0"][..]),
    ] {
        let detail = compared_over_releases(from).delta_detail_view().expect("detail");
        let facts = detail.facts.expect("head facts");
        assert_eq!(facts.changelog_incomplete, from == "1.0.0-rc.1");
        let starts: Vec<_> =
            facts.changelog.iter().filter_map(|line| line.text.split_whitespace().next()).collect();
        assert_eq!(starts, expected);
    }
}

#[test]
fn a_policy_from_the_compare_detail_targets_the_head_package_and_version() {
    let mut model = compared_over_releases("1.0.0");
    model.open_policy_form(PolicyKind::Skip).expect("policy form");
    model.write_policy_field(PolicyField::Reason, "waiting".to_owned());
    let draft = model.policy_draft("reviewer", 0).expect("draft");
    assert_eq!((draft.package.as_str(), draft.version.as_str()), ("root-pkg", "2.1.0"));
}

#[test]
fn each_locked_version_of_a_package_has_its_own_compare_row() {
    let delta = |from: &str, to: &str| DependencyDelta {
        identity: root_identity(),
        section: None,
        from: Some(from.to_owned()),
        to: Some(to.to_owned()),
        introduced: Vec::new(),
        fixed: Vec::new(),
        license: None,
    };
    let mut model = compared(vec![delta("0.8.5", "0.8.6"), delta("0.9.9", "0.10.0")]);
    let view = model.inventory_view(|total| 0..total);
    let DependencyInventoryBody::Delta { lines, .. } = view.body else {
        panic!("compare rows");
    };
    let rows: Vec<_> = lines
        .into_iter()
        .filter_map(|line| match line {
            DependencyLineView::Delta(row) => Some(row),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].key, rows[1].key);
    let _ = model.select_row(rows[1].key);
    let detail = model.delta_detail_view().expect("detail");
    assert_eq!(detail.version, rows[1].to);
}

#[test]
fn the_stored_list_is_shown_while_the_fresh_read_is_pending() {
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    assert!(model.show_stored(load.generation, clear_inventory()).is_some());
    let release = evaluated(UpdateStatus::Outdated { lapsed: None }, RiskGroup::MinorBehind);
    assert!(model.apply_stored_releases(load.generation, release).is_none());
    check_single(
        &model,
        RiskGroup::MinorBehind,
        StatusFacet::Outdated,
        copy::COMMON_OUTDATED.as_str(),
    );
}

#[test]
fn policy_actions_name_the_versions_and_skip_current_packages() {
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, clear_inventory());
    let actions = |model: &DependencyInsightsModel| {
        let DependencyInventoryBody::Rows { lines, .. } =
            model.inventory_view(|total| 0..total).body
        else {
            panic!("a populated inventory");
        };
        let rows: Vec<_> = lines
            .into_iter()
            .filter_map(|line| match line {
                DependencyLineView::Row(row) => Some(row.policy_actions),
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 1);
        rows
    };
    let _ = model
        .apply_releases(load.generation, evaluated(UpdateStatus::UpToDate, RiskGroup::MinorBehind));
    assert!(actions(&model)[0].is_empty());
    let ReleaseFetch::Fetched(mut newer) =
        evaluated(UpdateStatus::Outdated { lapsed: None }, RiskGroup::MinorBehind)
    else {
        panic!("fetched releases");
    };
    newer.rows[0].update = Some(UpdateKind::Minor);
    let _ = model.apply_releases(load.generation, ReleaseFetch::Fetched(newer));
    let labels: Vec<_> = actions(&model).concat().into_iter().map(|(_, label)| label).collect();
    assert_eq!(labels, ["Defer 2.1.0 for…", "Skip 2.1.0", "Stay on 2.x"]);
}

#[test]
fn compare_draws_each_risk_group_once_before_releases_arrive() {
    let delta = |name: &str| DependencyDelta {
        identity: DependencyIdentity { name: name.to_owned(), ..root_identity() },
        section: None,
        from: Some("1.0.0".to_owned()),
        to: Some("2.0.0".to_owned()),
        introduced: Vec::new(),
        fixed: Vec::new(),
        license: None,
    };
    let changed = vec![delta("a-gone"), delta(&root_identity().name), delta("z-gone")];
    let mut model = compared(changed);
    let mut inventory = clear_inventory();
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("a listed inventory is ready");
    };
    read.direct[0].status = DependencyInsightStatus::Vulnerable;
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, inventory);
    let DependencyInventoryBody::Delta { lines, .. } = model.inventory_view(|total| 0..total).body
    else {
        panic!("compare rows");
    };
    let groups: Vec<_> = lines
        .iter()
        .filter_map(|line| match line {
            DependencyLineView::Group(group) => Some(group.group),
            _ => None,
        })
        .collect();
    assert_eq!(groups, [NeedGroup::Problem, NeedGroup::NotChecked]);
    assert_eq!(lines.len(), groups.len() + 3);
}

#[test]
fn compare_rows_follow_the_chosen_column() {
    let delta = |name: &str, to: &str| DependencyDelta {
        identity: DependencyIdentity { name: name.to_owned(), ..root_identity() },
        section: None,
        from: Some("1.0.0".to_owned()),
        to: Some(to.to_owned()),
        introduced: Vec::new(),
        fixed: Vec::new(),
        license: None,
    };
    let mut model = compared(vec![delta("a", "3.0.0"), delta("b", "2.0.0")]);
    let names = |model: &DependencyInsightsModel| {
        let DependencyInventoryBody::Delta { lines, .. } =
            model.inventory_view(|total| 0..total).body
        else {
            panic!("compare rows");
        };
        let names: Vec<_> = lines
            .into_iter()
            .filter_map(|line| match line {
                DependencyLineView::Delta(row) => Some(row.name),
                _ => None,
            })
            .collect();
        assert_eq!(names.len(), 2);
        names
    };
    assert_eq!(names(&model), ["a", "b"]);
    model.sort_by(DependencyColumn::Current);
    assert_eq!(names(&model), ["b", "a"]);
    model.sort_by(DependencyColumn::Current);
    assert_eq!(names(&model), ["a", "b"]);
}

#[test]
fn a_comparison_builds_only_the_rows_the_list_asks_for() {
    let delta = |name: &str| DependencyDelta {
        identity: DependencyIdentity { name: name.to_owned(), ..root_identity() },
        section: None,
        from: Some("1.0.0".to_owned()),
        to: Some("2.0.0".to_owned()),
        introduced: Vec::new(),
        fixed: Vec::new(),
        license: None,
    };
    let model = compared(vec![delta("a"), delta("b")]);
    let DependencyInventoryBody::Delta { lines, total, .. } = model.inventory_view(|_| 0..0).body
    else {
        panic!("compare rows");
    };
    assert!(lines.is_empty() && total >= 2);
    let DependencyInventoryBody::Delta { lines, .. } = model.inventory_view(|total| 0..total).body
    else {
        panic!("compare rows");
    };
    let source = model.line_source();
    let asked: Vec<_> = (0..total).filter_map(|index| source(&model, index)).collect();
    assert_eq!(asked, lines);
}

#[test]
fn a_custom_expiry_date_keeps_the_limits_of_the_policy_form() {
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, clear_inventory());
    let release = evaluated(UpdateStatus::Outdated { lapsed: None }, RiskGroup::MinorBehind);
    let _ = model.apply_releases(load.generation, release);
    assert!(model.settle_selection().is_some());
    model.open_policy_form(PolicyKind::Defer).expect("policy form");
    model.write_policy_field(PolicyField::Reason, "waiting".to_owned());
    let until = |model: &mut DependencyInsightsModel, date: &str| {
        model.write_policy_field(PolicyField::Date, date.to_owned());
        model.policy_draft("reviewer", 0).ok().and_then(|draft| draft.until_day)
    };
    assert_eq!(until(&mut model, "1970-01-02"), Some(1));
    for refused in ["soon", "1970-01-01", "1980-01-01"] {
        assert_eq!(until(&mut model, refused), None, "{refused} was accepted");
    }
    model.set_policy_days(7);
    let draft = model.policy_draft("reviewer", 0).expect("a preset replaces the date");
    assert_eq!(draft.until_day, Some(7));
}

#[test]
fn a_package_declared_by_two_manifests_is_one_row_with_two_places() {
    let identity = root_identity();
    let other =
        DependencyIdentity { manifest_path: "nested/Cargo.toml".to_owned(), ..identity.clone() };
    let node = |identity: &DependencyIdentity| DependencyNode {
        identity: identity.clone(),
        resolved_version: "2.0.0".to_owned(),
        requires: Vec::new(),
        used_by: 0,
        used_in: vec![0, 1],
        relation: DependencyRelation::Direct,
        manifest: identity.manifest_path.clone(),
        lockfile: None,
        span: None,
        license: None,
    };
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(
        load.generation,
        MatchedInventory {
            outcome: DependencyInventoryOutcome::Ready(Box::new(DependencyInventoryRead {
                license_concerns: Vec::new(),
                inventory: DependencyInventory {
                    packages: Default::default(),
                    revision_oid: HEAD.to_owned(),
                    ecosystems: vec![Ecosystem::CratesIo],
                    manifests: vec![MANIFEST.to_owned(), "crates/other/Cargo.toml".to_owned()],
                    nodes: vec![node(&identity), node(&other)],
                    truncated: false,
                },
                direct: Vec::new(),
                incomplete: None,
                notices: Vec::new(),
            })),
            transitive: Vec::new(),
        },
    );
    let view = model.inventory_view(|total| 0..total);
    assert_eq!(view.packages, 1);
    let DependencyInventoryBody::Rows { lines, .. } = view.body else {
        panic!("expected a populated inventory");
    };
    let places: Vec<_> = lines
        .iter()
        .filter_map(|line| match line {
            DependencyLineView::Row(row) => row.places.as_ref().map(Vec::len),
            _ => None,
        })
        .collect();
    assert_eq!(places, [2]);
}

fn unread_root_licence(inventory: &mut MatchedInventory) {
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("a matched inventory is ready");
    };
    read.license_concerns = vec![PackageLicenseConcern {
        identity: root_identity(),
        version: "2.0.0".to_owned(),
        concern: LicenseConcern::Unknown,
    }];
}

#[test]
fn only_a_package_that_was_looked_up_is_fine() {
    let mut offline = clear_inventory();
    let DependencyInventoryOutcome::Ready(read) = &mut offline.outcome else {
        panic!("a matched inventory is ready");
    };
    read.direct[0].status = DependencyInsightStatus::Offline;
    let mut unread = clear_inventory();
    unread_root_licence(&mut unread);
    for (inventory, risk, facet, label) in [
        (
            offline,
            RiskGroup::Unassessed,
            StatusFacet::Unassessed,
            copy::DEPENDENCY_STATUS_NOT_CHECKED,
        ),
        (unread, RiskGroup::UpToDate, StatusFacet::UpToDate, copy::COMMON_UP_TO_DATE),
    ] {
        let mut model = DependencyInsightsModel::default();
        let load = model.begin_inventory();
        let _ = model.apply_inventory(load.generation, inventory);
        let _ = model.apply_releases(
            load.generation,
            evaluated(UpdateStatus::UpToDate, RiskGroup::UpToDate),
        );
        model.finish_releases(load.generation);
        check_single(&model, risk, facet, label.as_str());
    }
}

#[test]
fn the_tree_names_a_licence_problem_deep_inside() {
    let mut model = judged_forest_model(&[&[1], &[2], &[], &[]], vec![0, 3], &[2]);
    let rows = forest_rows(&model);
    let names: Vec<_> = rows.iter().map(|(_, row)| row.name.as_str()).collect();
    assert_eq!(names, ["package-0", "package-1", "package-2"]);
    assert_eq!(rows[0].1.inside, 1);
    assert!(rows[2].1.troubled);
    assert_eq!(rows[2].1.status.text, copy::COMMON_LICENCE.as_str());
    model.toggle_only_problems();
    project_forest(&mut model);
    assert_eq!(forest_rows(&model).len(), 4);
}

#[test]
fn a_licence_text_which_is_not_recognised_is_said() {
    let mut inventory = clear_inventory();
    let DependencyInventoryOutcome::Ready(read) = &mut inventory.outcome else {
        panic!("a matched inventory is ready");
    };
    read.inventory.nodes[0].license = Some("Proprietary".to_owned());
    read.license_concerns = vec![PackageLicenseConcern {
        identity: root_identity(),
        version: "2.0.0".to_owned(),
        concern: LicenseConcern::Unknown,
    }];
    let mut model = DependencyInsightsModel::default();
    let load = model.begin_inventory();
    let _ = model.apply_inventory(load.generation, inventory);
    let _ = model
        .apply_releases(load.generation, evaluated(UpdateStatus::UpToDate, RiskGroup::UpToDate));
    model.finish_releases(load.generation);
    let DependencyInventoryBody::Rows { lines, .. } = model.inventory_view(|total| 0..total).body
    else {
        panic!("expected a populated inventory");
    };
    let why = lines.iter().find_map(|line| match line {
        DependencyLineView::Row(row) => row.why.as_deref(),
        _ => None,
    });
    assert!(why.is_some_and(|why| why.ends_with("Proprietary")), "{why:?}");
}

#[test]
fn cached_releases_without_a_provider_setup_read_as_offline() {
    let root = tempfile::tempdir().expect("root");
    repository_mount::init_repository(root.path());
    let tokio = tokio::runtime::Runtime::new().expect("tokio runtime");
    let (database, session, canonical) = repository_mount::open_store_session(&tokio, root.path());
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session)
        .with_dependency_insights(database, root.path().to_path_buf());

    let fetch = tokio.block_on(runtime.dependency_releases(
        &canonical,
        Vec::new(),
        Default::default(),
        0,
        ReleaseSource::Cache,
        None,
    ));

    assert!(matches!(fetch, Ok(ReleaseFetch::Offline)), "{fetch:?}");
}

#[test]
fn a_removed_package_is_not_counted_as_unchecked() {
    let delta = |name: &str, to: Option<&str>| DependencyDelta {
        identity: DependencyIdentity { name: name.to_owned(), ..root_identity() },
        section: None,
        from: Some("1.0.0".to_owned()),
        to: to.map(str::to_owned),
        introduced: Vec::new(),
        fixed: Vec::new(),
        license: None,
    };
    let model = compared(vec![delta("gone", None), delta("kept", Some("2.0.0"))]);
    let view = model.inventory_view(|total| 0..total);
    assert_eq!(view.summary.expect("summary").unchecked, 1);
}
