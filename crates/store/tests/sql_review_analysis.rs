mod sql_support;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_types::provider::ProviderKind;
use shared_types::{
    DiffSide, ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisInventoryFile,
    ReviewAnalysisScope, ReviewAnchor, ReviewChangeKind, ReviewFile, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewLineUnavailableReason, ReviewNodeId, ReviewPriority,
    ReviewSection, ReviewSectionTree, ReviewStack, ReviewStackTree, ReviewTree,
    SetReviewDensityRequest, SetReviewNodeExpandedRequest, REVIEW_ANALYSIS_SCHEMA_VERSION,
};
use store::{
    advance_pull_request_head, apply_pull_request_inbox_page, begin_pull_request_inbox_sweep,
    begin_pull_request_refresh, get_review_analysis, ingest_pull_request_page,
    list_configured_review_teammates, load_review_node_expansions,
    replace_configured_review_teammates, replace_current_review_comparison, review_density,
    save_review_analysis, set_review_density, set_review_node_expanded, ProviderAccountRecord,
    ProviderRepositoryRecord, PullRequestInboxBucket, PullRequestInboxObservation,
    PullRequestObservation, PullRequestPage, PullRequestRecord, PullRequestState,
    PullRequestSyncScope, ReviewComparisonCapture,
};

use crate::sql_support::{
    open_in, provider_account, provider_repository, pull_request, scratch, seed_chain, seeded_oid,
    BASE_TIMESTAMP,
};

const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const STALE_CAPTURE_REASON: &str = "review analysis comparison capture is stale";
const UNKNOWN_OWNERSHIP_REASON: &str = "review analysis scope does not name an owned pull request";
const RETENTION_DAY_SECONDS: i64 = 86_400;
const VALID_RETENTION_DAYS: i64 = 90;

#[derive(Debug, PartialEq, Queryable, Selectable)]
#[diesel(table_name = store::sql_schema::review_analysis)]
struct PersistedReviewAnalysis {
    id: String,
    provider_account_id: String,
    provider_repository_id: String,
    pull_request_id: String,
    effective_base_oid: String,
    head_oid: String,
    schema_version: String,
    is_valid: bool,
    payload: Vec<u8>,
    payload_bytes: i32,
    reconciliation_digest: String,
    candidate_metadata: String,
    saved_at: i64,
    invalidated_at: Option<i64>,
}

#[derive(Debug, PartialEq, Queryable, Selectable)]
#[diesel(table_name = store::sql_schema::pull_request_review_comparison)]
struct PersistedReviewComparison {
    pull_request_id: String,
    provider_account_id: String,
    provider_repository_id: String,
    target_provider_repository_id: String,
    target_ref: String,
    target_tip_oid: String,
    head_oid: String,
    effective_base_oid: String,
    reconciliation_digest: String,
    candidate_metadata: String,
    captured_at: i64,
}

fn scope() -> ReviewAnalysisScope {
    ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: crate::sql_support::seeded_id("c3").as_str().to_string(),
        provider_repository_id: crate::sql_support::seeded_id("d4").as_str().to_string(),
        pull_request_id: crate::sql_support::seeded_id("e5").as_str().to_string(),
        base_oid: seeded_oid("a1").as_str().to_string(),
        head_oid: seeded_oid("b2").as_str().to_string(),
    }
}

fn inventory() -> ReviewAnalysisInventory {
    ReviewAnalysisInventory {
        scope: scope(),
        completeness: ReviewInventoryCompleteness::Complete,
        files: vec![ReviewAnalysisInventoryFile {
            id: "file-unavailable".to_string(),
            path: "src/unavailable.rs".to_string(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::ProviderTooLarge,
            },
        }],
    }
}

fn analysis() -> ReviewAnalysis {
    ReviewAnalysis {
        schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION.to_string(),
        scope: scope(),
        intent: "Review unavailable provider file".to_string(),
        summary: "The complete inventory retains unavailable line evidence.".to_string(),
        confidence: Some(0.5),
        stacks: vec![ReviewStack {
            id: "unavailable-stack".to_string(),
            title: "Unavailable".to_string(),
            explanation: "The provider did not expose line coverage.".to_string(),
            file_ids: vec!["file-unavailable".to_string()],
        }],
        files: vec![ReviewFile {
            id: "file-unavailable".to_string(),
            path: "src/unavailable.rs".to_string(),
            previous_path: None,
            review_priority: ReviewPriority::Skim,
            change_kind: ReviewChangeKind::Runtime,
            explanation: "Keep the file visible without synthetic anchors.".to_string(),
            line_coverage: ReviewFileLineCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::ProviderTooLarge,
            },
            section_tree: None,
        }],
        file_tree: vec![ReviewStackTree {
            stack_id: "unavailable-stack".to_string(),
            tree: ReviewTree { branches: vec![] },
        }],
    }
}

fn section_inventory() -> ReviewAnalysisInventory {
    ReviewAnalysisInventory {
        scope: scope(),
        completeness: ReviewInventoryCompleteness::Complete,
        files: vec![ReviewAnalysisInventoryFile {
            id: "file-section".to_string(),
            path: "src/section.rs".to_string(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        }],
    }
}

fn section_analysis() -> ReviewAnalysis {
    ReviewAnalysis {
        schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION.to_string(),
        scope: scope(),
        intent: "Review section expansion".to_string(),
        summary: "The section has a complete anchor.".to_string(),
        confidence: None,
        stacks: vec![ReviewStack {
            id: "section-stack".to_string(),
            title: "Section".to_string(),
            explanation: "One complete file.".to_string(),
            file_ids: vec!["file-section".to_string()],
        }],
        files: vec![ReviewFile {
            id: "file-section".to_string(),
            path: "src/section.rs".to_string(),
            previous_path: None,
            review_priority: ReviewPriority::Primary,
            change_kind: ReviewChangeKind::Runtime,
            explanation: "Complete source evidence.".to_string(),
            line_coverage: ReviewFileLineCoverage::Complete,
            section_tree: Some(ReviewSectionTree {
                sections: vec![ReviewSection {
                    id: "section-main".to_string(),
                    title: "Main".to_string(),
                    review_priority: ReviewPriority::Primary,
                    change_kind: ReviewChangeKind::Runtime,
                    explanation: "Anchor range.".to_string(),
                    changed_line_ranges: vec![ReviewAnchor {
                        file_path: "src/section.rs".to_string(),
                        side: DiffSide::New,
                        line_start: 1,
                        line_end: 1,
                        base_oid: scope().base_oid,
                        head_oid: scope().head_oid,
                        context_hash: DIGEST.to_string(),
                        target_hash: DIGEST.to_string(),
                    }],
                }],
                branches: vec![],
            }),
        }],
        file_tree: vec![ReviewStackTree {
            stack_id: "section-stack".to_string(),
            tree: ReviewTree { branches: vec![] },
        }],
    }
}

fn capture(target_ref: &str) -> ReviewComparisonCapture {
    capture_for(&scope(), target_ref, BASE_TIMESTAMP)
}

fn capture_for(
    scope: &ReviewAnalysisScope,
    target_ref: &str,
    captured_at: i64,
) -> ReviewComparisonCapture {
    ReviewComparisonCapture {
        target_provider_repository_id: scope.provider_repository_id.clone(),
        target_ref: target_ref.to_string(),
        target_tip_oid: seeded_oid("c3").as_str().to_string(),
        head_oid: scope.head_oid.clone(),
        effective_base_oid: scope.base_oid.clone(),
        reconciliation_digest: DIGEST.to_string(),
        candidate_metadata: "{}".to_string(),
        captured_at,
    }
}

fn analysis_for(scope: &ReviewAnalysisScope) -> ReviewAnalysis {
    let mut value = analysis();
    value.scope = scope.clone();
    value
}

fn inventory_for(scope: &ReviewAnalysisScope) -> ReviewAnalysisInventory {
    let mut value = inventory();
    value.scope = scope.clone();
    value
}

#[test]
fn complete_unavailable_inventory_round_trips_and_same_head_retarget_stales_it() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    assert_eq!(pull_request(&head).head_oid, head);

    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("unavailable complete inventory saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("file expansion saved");
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope())
            .expect("current expansion load")
            .expect("current analysis expansion load"),
        vec![ReviewNodeId::File { file_id: "file-unavailable".to_string() }]
    );
    let loaded = get_review_analysis(&mut connection, &scope())
        .expect("analysis decoded")
        .expect("analysis present");
    assert_eq!(loaded.files.len(), 1);
    assert!(matches!(loaded.files[0].line_coverage, ReviewFileLineCoverage::Unavailable { .. }));

    replace_current_review_comparison(&mut connection, &scope(), &capture("release"))
        .expect("same-head retarget projection saved");
    assert!(
        get_review_analysis(&mut connection, &scope()).expect("retarget lookup succeeds").is_none(),
        "same-head target ref changes must not serve the prior analysis"
    );
    assert!(
        load_review_node_expansions(&mut connection, &scope())
            .expect("stale expansion lookup succeeds")
            .is_none(),
        "same-head target ref changes must not serve prior expansion overrides"
    );
}

#[test]
fn provider_page_close_with_same_head_invalidates_current_analysis_and_retains_override() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("expansion saved");
    let sync_scope = PullRequestSyncScope {
        provider_account_id: crate::sql_support::seeded_id("c3"),
        provider_repository_id: crate::sql_support::seeded_id("d4"),
    };
    let refresh = begin_pull_request_refresh(&mut connection, &sync_scope, BASE_TIMESTAMP + 1)
        .expect("refresh begun");
    ingest_pull_request_page(
        &mut connection,
        &PullRequestPage {
            scope: sync_scope,
            generation: refresh.generation,
            expected_revision: refresh.revision,
            items: vec![PullRequestObservation {
                remote_pull_request_id: "pr-22".to_string(),
                number: 22,
                title: "embedded sql slice".to_string(),
                state: PullRequestState::Closed,
                head_oid: seeded_oid("b2"),
                base_oid: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: None,
                reviewers: None,
            }],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + 2,
        },
    )
    .expect("provider page ingested");
    assert!(get_review_analysis(&mut connection, &scope()).expect("closed lookup").is_none());
    assert!(
        load_review_node_expansions(&mut connection, &scope())
            .expect("closed expansion lookup")
            .is_none(),
        "closed pull request must not serve expansion overrides"
    );
    use store::sql_schema::{review_analysis, review_analysis_node_expansion};
    let invalidated_ids: Vec<String> = review_analysis::table
        .filter(review_analysis::is_valid.eq(false))
        .filter(review_analysis::invalidated_at.eq(Some(BASE_TIMESTAMP + 2)))
        .select(review_analysis::id)
        .load(&mut connection)
        .expect("retained closed analysis ids");
    assert_eq!(invalidated_ids.len(), 1);
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq_any(&invalidated_ids))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("retained closed override count"),
        1
    );
}

#[test]
fn inbox_close_with_same_head_invalidates_current_analysis_and_retains_override() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("expansion saved");
    let account_id = crate::sql_support::seeded_id("c3");
    let sweep = begin_pull_request_inbox_sweep(
        &mut connection,
        &account_id,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + 1,
    )
    .expect("inbox sweep begun");
    apply_pull_request_inbox_page(
        &mut connection,
        &sweep,
        &[PullRequestInboxObservation {
            repository_remote_id: provider_repository().remote_repository_id,
            repository_full_path: provider_repository().full_path,
            is_draft: false,
            pull_request: PullRequestObservation {
                remote_pull_request_id: "pr-22".to_string(),
                number: 22,
                title: "embedded sql slice".to_string(),
                state: PullRequestState::Closed,
                head_oid: seeded_oid("b2"),
                base_oid: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: None,
                reviewers: None,
            },
        }],
        BASE_TIMESTAMP + 2,
    )
    .expect("inbox page applied");
    assert!(get_review_analysis(&mut connection, &scope()).expect("closed lookup").is_none());
    assert!(
        load_review_node_expansions(&mut connection, &scope())
            .expect("closed expansion lookup")
            .is_none(),
        "closed pull request must not serve expansion overrides"
    );
    use store::sql_schema::{review_analysis, review_analysis_node_expansion};
    let invalidated_ids: Vec<String> = review_analysis::table
        .filter(review_analysis::is_valid.eq(false))
        .filter(review_analysis::invalidated_at.eq(Some(BASE_TIMESTAMP + 2)))
        .select(review_analysis::id)
        .load(&mut connection)
        .expect("retained closed analysis ids");
    assert_eq!(invalidated_ids.len(), 1);
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq_any(&invalidated_ids))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("retained closed override count"),
        1
    );
}

#[test]
fn stale_capture_fields_refuse_save_without_replacing_current_analysis() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");

    let mut target_repository = provider_repository();
    target_repository.id = crate::sql_support::seeded_id("f6");
    target_repository.remote_repository_id = "99002".to_string();
    target_repository.display_name = "exploshot/ngg-target".to_string();
    target_repository.full_path = "exploshot/ngg-target".to_string();
    store::upsert_provider_repository(&mut connection, &target_repository)
        .expect("owned target repository saved");

    let mut stale_repository = capture("main");
    stale_repository.target_provider_repository_id = target_repository.id.as_str().to_string();
    let stale_ref = capture("release");
    let mut stale_tip = capture("main");
    stale_tip.target_tip_oid = seeded_oid("d4").as_str().to_string();
    let mut stale_head = capture("main");
    stale_head.head_oid = seeded_oid("c3").as_str().to_string();
    let mut stale_base = capture("main");
    stale_base.effective_base_oid = seeded_oid("d4").as_str().to_string();
    use store::sql_schema::{pull_request_review_comparison, review_analysis};
    let stored_analysis = review_analysis::table
        .select(PersistedReviewAnalysis::as_select())
        .first(&mut connection)
        .expect("persisted analysis before stale saves");
    let stored_comparison = pull_request_review_comparison::table
        .select(PersistedReviewComparison::as_select())
        .first(&mut connection)
        .expect("persisted comparison before stale saves");
    for (index, stale) in
        [stale_repository, stale_ref, stale_tip, stale_head, stale_base].into_iter().enumerate()
    {
        let mut attempted = analysis();
        attempted.summary = format!("distinguishable stale attempt {index}");
        let error = save_review_analysis(
            &mut connection,
            &attempted,
            &inventory(),
            &stale,
            BASE_TIMESTAMP + i64::try_from(index).expect("stale attempt index") + 1,
        )
        .expect_err("changed capture tuple field must refuse the in-flight save");
        assert!(matches!(
            error,
            shared_errors::Error::Validation { reason } if reason == STALE_CAPTURE_REASON
        ));
        assert_eq!(
            review_analysis::table
                .select(PersistedReviewAnalysis::as_select())
                .first(&mut connection)
                .expect("persisted analysis after stale save"),
            stored_analysis
        );
        assert_eq!(
            pull_request_review_comparison::table
                .select(PersistedReviewComparison::as_select())
                .first(&mut connection)
                .expect("persisted comparison after stale save"),
            stored_comparison
        );
    }
}

#[test]
fn corrupt_payload_and_provenance_are_typed_errors_not_cache_misses() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");
    connection
        .batch_execute("UPDATE review_analysis SET payload = X'7b', payload_bytes = 1")
        .expect("corrupt payload installed");
    assert!(get_review_analysis(&mut connection, &scope()).is_err());
    connection
        .batch_execute("PRAGMA ignore_check_constraints = ON; UPDATE review_analysis SET payload_bytes = 16777217; PRAGMA ignore_check_constraints = OFF")
        .expect("oversize metadata installed");
    assert!(get_review_analysis(&mut connection, &scope()).is_err());
}

#[test]
fn unsupported_version_and_structurally_invalid_payload_are_errors() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");
    connection
        .batch_execute("UPDATE review_analysis SET schema_version = 'unsupported'")
        .expect("unsupported version installed");
    assert!(get_review_analysis(&mut connection, &scope()).is_err());
    connection
        .batch_execute("UPDATE review_analysis SET schema_version = 'pr-review-analysis/v1', payload = X'7b7d', payload_bytes = 2")
        .expect("structurally invalid JSON installed");
    assert!(get_review_analysis(&mut connection, &scope()).is_err());
}

#[test]
fn account_scopes_with_identical_remote_values_keep_every_a_review_artifact_unchanged() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("account A comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("account A analysis saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("account A expansion saved");
    set_review_density(
        &mut connection,
        &SetReviewDensityRequest {
            provider_account_id: scope().provider_account_id.clone(),
            density: shared_types::ReviewDensity::Ten,
        },
    )
    .expect("account A density saved");
    replace_configured_review_teammates(
        &mut connection,
        &scope().provider_account_id,
        &["A-one".to_string(), "A-two".to_string()],
    )
    .expect("account A teammates saved");
    let a_analysis = get_review_analysis(&mut connection, &scope())
        .expect("account A analysis read")
        .expect("account A analysis current");
    let a_expansions = load_review_node_expansions(&mut connection, &scope())
        .expect("account A expansion read")
        .expect("account A expansions current");
    let a_density = review_density(&mut connection, &scope().provider_account_id)
        .expect("account A density read");
    let a_teammates =
        list_configured_review_teammates(&mut connection, &scope().provider_account_id)
            .expect("account A teammates read");
    use store::sql_schema::{pull_request_review_comparison, review_analysis};
    let a_persisted_analysis = review_analysis::table
        .filter(review_analysis::pull_request_id.eq(&scope().pull_request_id))
        .select(PersistedReviewAnalysis::as_select())
        .first(&mut connection)
        .expect("account A persisted analysis");
    let a_comparison = pull_request_review_comparison::table
        .filter(pull_request_review_comparison::pull_request_id.eq(&scope().pull_request_id))
        .select(PersistedReviewComparison::as_select())
        .first(&mut connection)
        .expect("account A persisted comparison");

    let mut account_b: ProviderAccountRecord = provider_account();
    account_b.id = crate::sql_support::seeded_id("f6");
    account_b.remote_account_id = "4712".to_string();
    account_b.login = Some("octocat-b".to_string());
    account_b.credential_reference = store::CredentialReference::parse("keychain:github.com/ngg-b")
        .expect("account B credential reference");
    store::upsert_provider_account(&mut connection, &account_b).expect("account B saved");
    let mut repository_b: ProviderRepositoryRecord = provider_repository();
    repository_b.id = crate::sql_support::seeded_id("07");
    repository_b.provider_account_id = account_b.id.clone();
    store::upsert_provider_repository(&mut connection, &repository_b).expect("repository B saved");
    let mut pull_request_b: PullRequestRecord = pull_request(&head);
    pull_request_b.id = crate::sql_support::seeded_id("18");
    pull_request_b.provider_repository_id = repository_b.id.clone();
    store::upsert_pull_request(&mut connection, &pull_request_b).expect("pull request B saved");
    let mut scope_b = scope();
    scope_b.provider_account_id = account_b.id.as_str().to_string();
    scope_b.provider_repository_id = repository_b.id.as_str().to_string();
    scope_b.pull_request_id = pull_request_b.id.as_str().to_string();
    let capture_b = capture_for(&scope_b, "main", BASE_TIMESTAMP + 1);
    replace_current_review_comparison(&mut connection, &scope_b, &capture_b)
        .expect("account B comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis_for(&scope_b),
        &inventory_for(&scope_b),
        &capture_b,
        BASE_TIMESTAMP + 1,
    )
    .expect("account B analysis saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: scope_b.clone(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("account B expansion saved");
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope_b)
            .expect("account B expansion load")
            .expect("account B current expansions"),
        vec![ReviewNodeId::File { file_id: "file-unavailable".to_string() }]
    );

    replace_current_review_comparison(
        &mut connection,
        &scope_b,
        &capture_for(&scope_b, "release", BASE_TIMESTAMP + 2),
    )
    .expect("account B retargeted");
    assert!(
        get_review_analysis(&mut connection, &scope_b)
            .expect("account B retarget lookup")
            .is_none(),
        "account B retarget invalidates only account B's current analysis"
    );
    let b_invalid_ids: Vec<String> = review_analysis::table
        .filter(review_analysis::pull_request_id.eq(&scope_b.pull_request_id))
        .filter(review_analysis::is_valid.eq(false))
        .select(review_analysis::id)
        .load(&mut connection)
        .expect("account B invalidated analysis ids");
    assert_eq!(b_invalid_ids.len(), 1);
    use store::sql_schema::review_analysis_node_expansion;
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq_any(&b_invalid_ids))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("account B retained invalid override count"),
        1
    );
    set_review_density(
        &mut connection,
        &SetReviewDensityRequest {
            provider_account_id: scope_b.provider_account_id.clone(),
            density: shared_types::ReviewDensity::One,
        },
    )
    .expect("account B density saved");
    replace_configured_review_teammates(
        &mut connection,
        &scope_b.provider_account_id,
        &["B-one".to_string()],
    )
    .expect("account B teammates saved");

    let mut mixed_scope = scope_b.clone();
    mixed_scope.provider_account_id = scope().provider_account_id;
    let error = save_review_analysis(
        &mut connection,
        &analysis_for(&mixed_scope),
        &inventory_for(&mixed_scope),
        &capture_for(&scope_b, "release", BASE_TIMESTAMP + 3),
        BASE_TIMESTAMP + 3,
    )
    .expect_err("mixed account and repository ids must be rejected");
    assert!(matches!(
        error,
        shared_errors::Error::Validation { reason } if reason == UNKNOWN_OWNERSHIP_REASON
    ));

    assert_eq!(
        get_review_analysis(&mut connection, &scope())
            .expect("account A analysis after B mutations")
            .expect("account A analysis remains current"),
        a_analysis
    );
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope())
            .expect("account A expansions after B mutations")
            .expect("account A expansions remain current"),
        a_expansions
    );
    assert_eq!(
        review_density(&mut connection, &scope().provider_account_id)
            .expect("account A density after B mutations"),
        a_density
    );
    assert_eq!(
        list_configured_review_teammates(&mut connection, &scope().provider_account_id)
            .expect("account A teammates after B mutations"),
        a_teammates
    );
    assert_eq!(
        review_analysis::table
            .filter(review_analysis::pull_request_id.eq(&scope().pull_request_id))
            .select(PersistedReviewAnalysis::as_select())
            .first(&mut connection)
            .expect("account A persisted analysis after B mutations"),
        a_persisted_analysis
    );
    assert_eq!(
        pull_request_review_comparison::table
            .filter(pull_request_review_comparison::pull_request_id.eq(&scope().pull_request_id))
            .select(PersistedReviewComparison::as_select())
            .first(&mut connection)
            .expect("account A persisted comparison after B mutations"),
        a_comparison
    );
}

#[test]
fn file_and_section_expansions_reopen_delete_and_reject_stale_scope() {
    let directory = scratch();
    let path = store::sql_database_path(directory.path());
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    save_review_analysis(
        &mut connection,
        &section_analysis(),
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("section analysis saved");
    for node_id in [
        ReviewNodeId::File { file_id: "file-section".to_string() },
        ReviewNodeId::Section {
            file_id: "file-section".to_string(),
            section_id: "section-main".to_string(),
        },
    ] {
        set_review_node_expanded(
            &mut connection,
            &SetReviewNodeExpandedRequest { scope: scope(), node_id, expanded: true },
        )
        .expect("expansion saved");
    }
    drop(connection);
    let mut reopened = store::open_migrated(&path).expect("store reopened");
    assert_eq!(
        load_review_node_expansions(&mut reopened, &scope())
            .expect("reopened expansion load")
            .expect("reopened current expansions")
            .len(),
        2
    );
    set_review_node_expanded(
        &mut reopened,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-section".to_string() },
            expanded: false,
        },
    )
    .expect("file expansion removed");
    assert_eq!(
        load_review_node_expansions(&mut reopened, &scope())
            .expect("expansion load after removal")
            .expect("current section expansion")
            .len(),
        1
    );
    advance_pull_request_head(
        &mut reopened,
        &crate::sql_support::seeded_id("e5"),
        &seeded_oid("c3"),
        BASE_TIMESTAMP + 1,
    )
    .expect("head advanced");
    assert!(load_review_node_expansions(&mut reopened, &scope()).is_err());
}

#[test]
fn retention_keeps_three_newest_invalid_heads_and_expires_after_seven_days() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial_head = seeded_oid("b2");
    seed_chain(&mut connection, &initial_head);
    set_review_density(
        &mut connection,
        &SetReviewDensityRequest {
            provider_account_id: scope().provider_account_id,
            density: shared_types::ReviewDensity::Ten,
        },
    )
    .expect("density saved");
    replace_configured_review_teammates(
        &mut connection,
        &scope().provider_account_id,
        &["Teammate".to_string()],
    )
    .expect("teammates saved");
    let mut current_scope = scope();
    replace_current_review_comparison(
        &mut connection,
        &current_scope,
        &capture_for(&current_scope, "main", BASE_TIMESTAMP),
    )
    .expect("initial comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture_for(&current_scope, "main", BASE_TIMESTAMP),
        BASE_TIMESTAMP,
    )
    .expect("initial analysis saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: current_scope.clone(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("initial expansion saved");
    for (index, seed) in ["c3", "d4", "e5", "f6"].iter().enumerate() {
        let observed_at = BASE_TIMESTAMP
            + (i64::try_from(index).expect("fixture index") + 1) * RETENTION_DAY_SECONDS;
        let next_head = seeded_oid(seed);
        advance_pull_request_head(
            &mut connection,
            &crate::sql_support::seeded_id("e5"),
            &next_head,
            observed_at,
        )
        .expect("head advanced");
        current_scope.head_oid = next_head.as_str().to_string();
        let mut next_analysis = analysis();
        next_analysis.scope = current_scope.clone();
        let mut next_inventory = inventory();
        next_inventory.scope = current_scope.clone();
        let next_capture = capture_for(&current_scope, "main", observed_at);
        replace_current_review_comparison(&mut connection, &current_scope, &next_capture)
            .expect("next comparison saved");
        save_review_analysis(
            &mut connection,
            &next_analysis,
            &next_inventory,
            &next_capture,
            observed_at,
        )
        .expect("next analysis saved");
        set_review_node_expanded(
            &mut connection,
            &SetReviewNodeExpandedRequest {
                scope: current_scope.clone(),
                node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
                expanded: true,
            },
        )
        .expect("next expansion saved");
    }
    use store::sql_schema::{review_analysis, review_analysis_node_expansion};
    let retained_invalid_heads: Vec<String> = review_analysis::table
        .filter(review_analysis::is_valid.eq(false))
        .order(review_analysis::invalidated_at.asc())
        .select(review_analysis::head_oid)
        .load(&mut connection)
        .expect("retained invalid heads");
    assert_eq!(
        retained_invalid_heads,
        vec![
            seeded_oid("c3").as_str().to_string(),
            seeded_oid("d4").as_str().to_string(),
            seeded_oid("e5").as_str().to_string(),
        ]
    );
    let retained_invalid_ids: Vec<String> = review_analysis::table
        .filter(review_analysis::is_valid.eq(false))
        .select(review_analysis::id)
        .load(&mut connection)
        .expect("retained invalid ids");
    assert_eq!(retained_invalid_ids.len(), 3);
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(
                review_analysis_node_expansion::review_analysis_id.eq_any(&retained_invalid_ids)
            )
            .count()
            .get_result::<i64>(&mut connection)
            .expect("retained invalid override count"),
        3
    );

    let mut boundary_pull_request = pull_request(&initial_head);
    boundary_pull_request.id = crate::sql_support::seeded_id("07");
    boundary_pull_request.remote_pull_request_id = "pr-23".to_string();
    boundary_pull_request.number = 23;
    store::upsert_pull_request(&mut connection, &boundary_pull_request)
        .expect("boundary pull request saved");
    let mut boundary_scope = scope();
    boundary_scope.pull_request_id = boundary_pull_request.id.as_str().to_string();
    let invalidated_at = BASE_TIMESTAMP + 10 * RETENTION_DAY_SECONDS;
    let boundary_capture = capture_for(&boundary_scope, "main", invalidated_at);
    replace_current_review_comparison(&mut connection, &boundary_scope, &boundary_capture)
        .expect("boundary comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis_for(&boundary_scope),
        &inventory_for(&boundary_scope),
        &boundary_capture,
        invalidated_at,
    )
    .expect("boundary analysis saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: boundary_scope.clone(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("boundary expansion saved");
    let boundary_next_head = seeded_oid("c3");
    advance_pull_request_head(
        &mut connection,
        &boundary_pull_request.id,
        &boundary_next_head,
        invalidated_at,
    )
    .expect("boundary head advanced");
    boundary_scope.head_oid = boundary_next_head.as_str().to_string();
    let boundary_current_capture = capture_for(&boundary_scope, "main", invalidated_at);
    replace_current_review_comparison(&mut connection, &boundary_scope, &boundary_current_capture)
        .expect("boundary current comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis_for(&boundary_scope),
        &inventory_for(&boundary_scope),
        &boundary_current_capture,
        invalidated_at,
    )
    .expect("boundary current analysis saved");
    let boundary_invalid_id: String = review_analysis::table
        .filter(review_analysis::pull_request_id.eq(&boundary_pull_request.id))
        .filter(review_analysis::head_oid.eq(seeded_oid("b2")))
        .select(review_analysis::id)
        .first(&mut connection)
        .expect("boundary invalid analysis id");
    let exact_boundary = invalidated_at + 7 * RETENTION_DAY_SECONDS;
    replace_current_review_comparison(
        &mut connection,
        &boundary_scope,
        &capture_for(&boundary_scope, "main", exact_boundary),
    )
    .expect("exact retention-boundary comparison saved");
    assert_eq!(
        review_analysis::table
            .filter(review_analysis::id.eq(&boundary_invalid_id))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("exact-boundary retained analysis count"),
        1
    );
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq(&boundary_invalid_id))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("exact-boundary retained override count"),
        1
    );
    replace_current_review_comparison(
        &mut connection,
        &boundary_scope,
        &capture_for(&boundary_scope, "main", exact_boundary + 1),
    )
    .expect("post-boundary comparison saved");
    assert_eq!(
        review_analysis::table
            .filter(review_analysis::id.eq(&boundary_invalid_id))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("expired analysis removal count"),
        0
    );
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq(&boundary_invalid_id))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("expired override cascade count"),
        0
    );
    assert_eq!(
        review_density(&mut connection, &scope().provider_account_id).expect("density read"),
        Some(shared_types::ReviewDensity::Ten)
    );
    assert_eq!(
        list_configured_review_teammates(&mut connection, &scope().provider_account_id)
            .expect("teammates read"),
        vec!["teammate".to_string()]
    );
}

#[test]
fn valid_open_analysis_retains_exactly_ninety_days_then_cascades_after_boundary() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let review_scope = scope();
    let saved_capture = capture_for(&review_scope, "main", BASE_TIMESTAMP);
    replace_current_review_comparison(&mut connection, &review_scope, &saved_capture)
        .expect("current comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis_for(&review_scope),
        &inventory_for(&review_scope),
        &saved_capture,
        BASE_TIMESTAMP,
    )
    .expect("current open analysis saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: review_scope.clone(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("current open expansion saved");
    use store::sql_schema::{review_analysis, review_analysis_node_expansion};
    let analysis_id: String = review_analysis::table
        .filter(review_analysis::pull_request_id.eq(&review_scope.pull_request_id))
        .select(review_analysis::id)
        .first(&mut connection)
        .expect("current open analysis id");
    let exact_boundary = BASE_TIMESTAMP + VALID_RETENTION_DAYS * RETENTION_DAY_SECONDS;
    replace_current_review_comparison(
        &mut connection,
        &review_scope,
        &capture_for(&review_scope, "main", exact_boundary),
    )
    .expect("exact valid-retention boundary collected");
    assert!(
        get_review_analysis(&mut connection, &review_scope)
            .expect("exact valid-retention lookup")
            .is_some(),
        "the unchanged open scope must still serve at the exact ninety-day boundary"
    );
    assert_eq!(
        load_review_node_expansions(&mut connection, &review_scope)
            .expect("exact valid-retention expansion lookup")
            .expect("exact valid-retention expansions"),
        vec![ReviewNodeId::File { file_id: "file-unavailable".to_string() }]
    );
    assert_eq!(
        review_analysis::table
            .filter(review_analysis::id.eq(&analysis_id))
            .filter(review_analysis::is_valid.eq(true))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("exact valid-retention analysis count"),
        1
    );
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq(&analysis_id))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("exact valid-retention override count"),
        1
    );
    replace_current_review_comparison(
        &mut connection,
        &review_scope,
        &capture_for(&review_scope, "main", exact_boundary + 1),
    )
    .expect("post-boundary valid-retention collection");
    assert_eq!(
        review_analysis::table
            .filter(review_analysis::id.eq(&analysis_id))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("expired valid analysis removal count"),
        0
    );
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq(&analysis_id))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("expired valid override cascade count"),
        0
    );
    assert!(
        get_review_analysis(&mut connection, &review_scope)
            .expect("post-boundary valid-retention lookup")
            .is_none(),
        "the unchanged open scope must stop serving only after valid-row collection"
    );
    assert!(
        load_review_node_expansions(&mut connection, &review_scope)
            .expect("post-boundary valid-retention expansion lookup")
            .is_none(),
        "the unchanged open scope must lose expansions only after the row cascade"
    );
}
