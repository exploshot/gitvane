use shared_types::provider::ProviderKind;
use shared_types::{
    DiffSide, InboxRanking, InboxRankingSignal, InboxScoreComponent, InboxSignalValue,
    NormalizedPullRequest, PrInboxRow, PrQueryState, RankedInboxRow, ReviewAnalysis,
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewBranch, ReviewChangeKind, ReviewDensity,
    ReviewFile, ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewInventoryTruncationReason, ReviewLineUnavailableReason, ReviewNoTextualChangeReason,
    ReviewNodeId, ReviewPriority, ReviewSection, ReviewSectionTree, ReviewStack, ReviewStackTree,
    ReviewTree, SetReviewNodeExpandedRequest, MAX_REVIEW_ANALYSIS_JSON_BYTES,
    MAX_REVIEW_EXPLANATION_BYTES, MAX_REVIEW_PATH_BYTES, REVIEW_ANALYSIS_SCHEMA_VERSION,
};

const BASE_OID: &str = "1111111111111111111111111111111111111111";
const HEAD_OID: &str = "2222222222222222222222222222222222222222";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn assert_wire_matrix<T: serde::Serialize>(cases: &[(T, serde_json::Value)]) {
    for (value, expected) in cases {
        let actual = serde_json::to_value(value).expect("serialize enum variant");
        assert_eq!(&actual, expected);
    }
}

fn scope() -> ReviewAnalysisScope {
    ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: "account-1".to_owned(),
        provider_repository_id: "repository-1".to_owned(),
        pull_request_id: "42".to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    }
}

fn inventory() -> ReviewAnalysisInventory {
    ReviewAnalysisInventory {
        scope: scope(),
        completeness: ReviewInventoryCompleteness::Complete,
        files: vec![
            ReviewInventoryFile {
                id: "file-runtime".to_owned(),
                path: "src/runtime.rs".to_owned(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            },
            ReviewInventoryFile {
                id: "file-logo".to_owned(),
                path: "assets/logo.png".to_owned(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::NoTextualChanges {
                    reason: ReviewNoTextualChangeReason::Binary,
                },
            },
        ],
    }
}

fn analysis() -> ReviewAnalysis {
    ReviewAnalysis {
        schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION.to_owned(),
        scope: scope(),
        intent: "Make review ordering deterministic".to_owned(),
        summary: "The runtime change is reviewed before the binary asset.".to_owned(),
        confidence: None,
        stacks: vec![ReviewStack {
            id: "runtime-stack".to_owned(),
            title: "Runtime".to_owned(),
            explanation: "The runtime file owns the behavior.".to_owned(),
            file_ids: vec!["file-runtime".to_owned(), "file-logo".to_owned()],
        }],
        files: vec![
            ReviewFile {
                id: "file-runtime".to_owned(),
                path: "src/runtime.rs".to_owned(),
                previous_path: None,
                review_priority: ReviewPriority::Primary,
                change_kind: ReviewChangeKind::Runtime,
                explanation: "This file changes runtime behavior.".to_owned(),
                line_coverage: ReviewFileLineCoverage::Complete,
                section_tree: Some(ReviewSectionTree {
                    sections: vec![ReviewSection {
                        id: "entrypoint".to_owned(),
                        title: "Entrypoint".to_owned(),
                        review_priority: ReviewPriority::Primary,
                        change_kind: ReviewChangeKind::Runtime,
                        explanation: "This range contains the behavior change.".to_owned(),
                        changed_line_ranges: vec![shared_types::ReviewAnchor {
                            file_path: "src/runtime.rs".to_owned(),
                            side: DiffSide::New,
                            line_start: 10,
                            line_end: 12,
                            base_oid: BASE_OID.to_owned(),
                            head_oid: HEAD_OID.to_owned(),
                            context_hash: DIGEST.to_owned(),
                            target_hash: DIGEST.to_owned(),
                        }],
                    }],
                    branches: vec![],
                }),
            },
            ReviewFile {
                id: "file-logo".to_owned(),
                path: "assets/logo.png".to_owned(),
                previous_path: None,
                review_priority: ReviewPriority::Skim,
                change_kind: ReviewChangeKind::Generated,
                explanation: "This is a binary asset.".to_owned(),
                line_coverage: ReviewFileLineCoverage::NoTextualChanges {
                    reason: ReviewNoTextualChangeReason::Binary,
                },
                section_tree: None,
            },
        ],
        file_tree: vec![ReviewStackTree {
            stack_id: "runtime-stack".to_owned(),
            tree: ReviewTree {
                branches: vec![ReviewBranch {
                    parent_id: "file-runtime".to_owned(),
                    child_id: "file-logo".to_owned(),
                    order: 0,
                    explanation: "The asset follows the behavior that consumes it.".to_owned(),
                }],
            },
        }],
    }
}

#[test]
fn review_analysis_validates_exact_inventory_and_serializes_the_frozen_shape() {
    let analysis = analysis();
    assert_eq!(analysis.files.len(), inventory().files.len());
    assert_eq!(analysis.stacks.len(), 1);
    assert_eq!(analysis.file_tree.len(), 1);
    analysis.validated_against(&inventory()).expect("valid analysis");

    let value = serde_json::to_value(&analysis).expect("serialize analysis");
    assert!(value["stacks"][0].get("tree").is_none());
    assert_eq!(value["fileTree"][0]["stackId"], "runtime-stack");
    assert_eq!(value["confidence"], serde_json::Value::Null);
    assert_eq!(value["files"][1]["lineCoverage"]["kind"], "noTextualChanges");
    assert_eq!(value["files"][1]["lineCoverage"]["reason"], "binary");
}

#[test]
fn density_and_node_wire_names_are_stable() {
    let densities = [ReviewDensity::PointOne, ReviewDensity::One, ReviewDensity::Ten];
    assert_eq!(
        serde_json::to_value(densities).expect("serialize densities"),
        serde_json::json!(["0.1x", "1x", "10x"])
    );
    let request = SetReviewNodeExpandedRequest {
        scope: scope(),
        node_id: ReviewNodeId::Section {
            file_id: "file-runtime".to_owned(),
            section_id: "entrypoint".to_owned(),
        },
        expanded: true,
    };
    let value = serde_json::to_value(request).expect("serialize expansion request");
    assert_eq!(value["nodeId"]["kind"], "section");
    assert_eq!(value["nodeId"]["fileId"], "file-runtime");
    assert_eq!(value["nodeId"]["sectionId"], "entrypoint");
    assert!(value["nodeId"].get("file_id").is_none());
}

#[test]
fn every_review_analysis_enum_variant_has_the_exact_wire_shape() {
    let priorities = [
        (ReviewPriority::Primary, serde_json::json!("primary")),
        (ReviewPriority::Secondary, serde_json::json!("secondary")),
        (ReviewPriority::Skim, serde_json::json!("skim")),
    ];
    assert_eq!(priorities.len(), 3);
    assert_wire_matrix(&priorities);

    let change_kinds = [
        (ReviewChangeKind::Runtime, serde_json::json!("runtime")),
        (ReviewChangeKind::Test, serde_json::json!("test")),
        (ReviewChangeKind::Storybook, serde_json::json!("storybook")),
        (ReviewChangeKind::Snapshot, serde_json::json!("snapshot")),
        (ReviewChangeKind::Type, serde_json::json!("type")),
        (ReviewChangeKind::Docs, serde_json::json!("docs")),
        (ReviewChangeKind::Config, serde_json::json!("config")),
        (ReviewChangeKind::Dependency, serde_json::json!("dependency")),
        (ReviewChangeKind::Generated, serde_json::json!("generated")),
        (ReviewChangeKind::Formatting, serde_json::json!("formatting")),
        (ReviewChangeKind::Imports, serde_json::json!("imports")),
    ];
    assert_eq!(change_kinds.len(), 11);
    assert_wire_matrix(&change_kinds);

    let densities = [
        (ReviewDensity::PointOne, serde_json::json!("0.1x")),
        (ReviewDensity::One, serde_json::json!("1x")),
        (ReviewDensity::Ten, serde_json::json!("10x")),
    ];
    assert_eq!(densities.len(), 3);
    assert_wire_matrix(&densities);

    let no_text_reasons = [
        (ReviewNoTextualChangeReason::Binary, serde_json::json!("binary")),
        (ReviewNoTextualChangeReason::RenameOnly, serde_json::json!("renameOnly")),
        (ReviewNoTextualChangeReason::ModeOnly, serde_json::json!("modeOnly")),
        (ReviewNoTextualChangeReason::Empty, serde_json::json!("empty")),
    ];
    assert_eq!(no_text_reasons.len(), 4);
    assert_wire_matrix(&no_text_reasons);

    let unavailable_reasons = [
        (ReviewLineUnavailableReason::ProviderOmitted, serde_json::json!("providerOmitted")),
        (ReviewLineUnavailableReason::ProviderCollapsed, serde_json::json!("providerCollapsed")),
        (ReviewLineUnavailableReason::ProviderTooLarge, serde_json::json!("providerTooLarge")),
        (ReviewLineUnavailableReason::AggregateBudget, serde_json::json!("aggregateBudget")),
    ];
    assert_eq!(unavailable_reasons.len(), 4);
    assert_wire_matrix(&unavailable_reasons);

    let coverage = [
        (ReviewFileLineCoverage::Complete, serde_json::json!({"kind": "complete"})),
        (
            ReviewFileLineCoverage::NoTextualChanges {
                reason: ReviewNoTextualChangeReason::Binary,
            },
            serde_json::json!({"kind": "noTextualChanges", "reason": "binary"}),
        ),
        (
            ReviewFileLineCoverage::NoTextualChanges {
                reason: ReviewNoTextualChangeReason::RenameOnly,
            },
            serde_json::json!({"kind": "noTextualChanges", "reason": "renameOnly"}),
        ),
        (
            ReviewFileLineCoverage::NoTextualChanges {
                reason: ReviewNoTextualChangeReason::ModeOnly,
            },
            serde_json::json!({"kind": "noTextualChanges", "reason": "modeOnly"}),
        ),
        (
            ReviewFileLineCoverage::NoTextualChanges { reason: ReviewNoTextualChangeReason::Empty },
            serde_json::json!({"kind": "noTextualChanges", "reason": "empty"}),
        ),
        (
            ReviewFileLineCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::ProviderOmitted,
            },
            serde_json::json!({"kind": "unavailable", "reason": "providerOmitted"}),
        ),
        (
            ReviewFileLineCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::ProviderCollapsed,
            },
            serde_json::json!({"kind": "unavailable", "reason": "providerCollapsed"}),
        ),
        (
            ReviewFileLineCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::ProviderTooLarge,
            },
            serde_json::json!({"kind": "unavailable", "reason": "providerTooLarge"}),
        ),
        (
            ReviewFileLineCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::AggregateBudget,
            },
            serde_json::json!({"kind": "unavailable", "reason": "aggregateBudget"}),
        ),
    ];
    assert_eq!(coverage.len(), 9);
    assert_wire_matrix(&coverage);

    let truncation_reasons = [
        (ReviewInventoryTruncationReason::PageCap, serde_json::json!("pageCap")),
        (ReviewInventoryTruncationReason::RepeatedCursor, serde_json::json!("repeatedCursor")),
        (
            ReviewInventoryTruncationReason::ProviderTruncated,
            serde_json::json!("providerTruncated"),
        ),
        (ReviewInventoryTruncationReason::FileLimit, serde_json::json!("fileLimit")),
        (ReviewInventoryTruncationReason::ByteLimit, serde_json::json!("byteLimit")),
    ];
    assert_eq!(truncation_reasons.len(), 5);
    assert_wire_matrix(&truncation_reasons);

    let completeness = [
        (ReviewInventoryCompleteness::Complete, serde_json::json!({"kind": "complete"})),
        (
            ReviewInventoryCompleteness::Truncated {
                reason: ReviewInventoryTruncationReason::PageCap,
            },
            serde_json::json!({"kind": "truncated", "reason": "pageCap"}),
        ),
        (
            ReviewInventoryCompleteness::Truncated {
                reason: ReviewInventoryTruncationReason::RepeatedCursor,
            },
            serde_json::json!({"kind": "truncated", "reason": "repeatedCursor"}),
        ),
        (
            ReviewInventoryCompleteness::Truncated {
                reason: ReviewInventoryTruncationReason::ProviderTruncated,
            },
            serde_json::json!({"kind": "truncated", "reason": "providerTruncated"}),
        ),
        (
            ReviewInventoryCompleteness::Truncated {
                reason: ReviewInventoryTruncationReason::FileLimit,
            },
            serde_json::json!({"kind": "truncated", "reason": "fileLimit"}),
        ),
        (
            ReviewInventoryCompleteness::Truncated {
                reason: ReviewInventoryTruncationReason::ByteLimit,
            },
            serde_json::json!({"kind": "truncated", "reason": "byteLimit"}),
        ),
    ];
    assert_eq!(completeness.len(), 6);
    assert_wire_matrix(&completeness);

    let node_ids = [
        (
            ReviewNodeId::File { file_id: "file-runtime".to_owned() },
            serde_json::json!({"kind": "file", "fileId": "file-runtime"}),
        ),
        (
            ReviewNodeId::Section {
                file_id: "file-runtime".to_owned(),
                section_id: "entrypoint".to_owned(),
            },
            serde_json::json!({
                "kind": "section",
                "fileId": "file-runtime",
                "sectionId": "entrypoint"
            }),
        ),
    ];
    assert_eq!(node_ids.len(), 2);
    assert_wire_matrix(&node_ids);

    let ranking_signals = [
        (InboxRankingSignal::ReviewRequestedFromMe, serde_json::json!("reviewRequestedFromMe")),
        (InboxRankingSignal::MentionedMe, serde_json::json!("mentionedMe")),
        (InboxRankingSignal::CiUrgency, serde_json::json!("ciUrgency")),
        (InboxRankingSignal::Draft, serde_json::json!("draft")),
        (InboxRankingSignal::AgeDays, serde_json::json!("ageDays")),
        (InboxRankingSignal::DiffSizeBucket, serde_json::json!("diffSizeBucket")),
        (
            InboxRankingSignal::ConfiguredTeammateAuthor,
            serde_json::json!("configuredTeammateAuthor"),
        ),
    ];
    assert_eq!(ranking_signals.len(), 7);
    assert_wire_matrix(&ranking_signals);

    let signal_values = [
        (
            InboxSignalValue::Available { raw_value: 7 },
            serde_json::json!({"kind": "available", "rawValue": 7}),
        ),
        (InboxSignalValue::Unavailable, serde_json::json!({"kind": "unavailable"})),
    ];
    assert_eq!(signal_values.len(), 2);
    assert_wire_matrix(&signal_values);
}

#[test]
fn validation_rejects_incomplete_inventory_and_duplicate_file_membership() {
    let mut incomplete = inventory();
    incomplete.completeness =
        ReviewInventoryCompleteness::Truncated { reason: ReviewInventoryTruncationReason::PageCap };
    assert!(analysis().validated_against(&incomplete).is_err());

    let mut duplicate = analysis();
    duplicate.stacks.push(ReviewStack {
        id: "second-stack".to_owned(),
        title: "Second".to_owned(),
        explanation: "This invalid stack repeats a file.".to_owned(),
        file_ids: vec!["file-runtime".to_owned()],
    });
    duplicate.file_tree.push(ReviewStackTree {
        stack_id: "second-stack".to_owned(),
        tree: ReviewTree { branches: vec![] },
    });
    assert!(duplicate.validated_against(&inventory()).is_err());
}

#[test]
fn validation_rejects_untrusted_anchor_scope_and_false_line_coverage() {
    let mut wrong_head = analysis();
    let section_tree = wrong_head.files[0].section_tree.as_mut().expect("section tree fixture");
    section_tree.sections[0].changed_line_ranges[0].head_oid = BASE_OID.to_owned();
    assert!(wrong_head.validated_against(&inventory()).is_err());

    let mut false_coverage = analysis();
    false_coverage.files[1].section_tree = false_coverage.files[0].section_tree.clone();
    assert!(false_coverage.validated_against(&inventory()).is_err());
}

fn inbox_row(account: &str, remote_pull_request_id: &str) -> PrInboxRow {
    PrInboxRow {
        pull_request: NormalizedPullRequest {
            id: format!("row-{remote_pull_request_id}"),
            provider_repository_id: "repository-1".to_owned(),
            remote_pull_request_id: remote_pull_request_id.to_owned(),
            number: 42,
            title: "Review me".to_owned(),
            state: PrQueryState::Open,
            head_oid: HEAD_OID.to_owned(),
            fetched_at: 10,
            base_oid: Some(BASE_OID.to_owned()),
            author: Some("author".to_owned()),
            labels: None,
            review_decision: None,
            provider_updated_at: Some(20),
        },
        is_draft: false,
        connection_id: "connection-1".to_owned(),
        provider_account_id: account.to_owned(),
        repository_remote_id: "remote-1".to_owned(),
        repository_full_path: "owner/repository".to_owned(),
    }
}

fn unknown_breakdown() -> Vec<InboxScoreComponent> {
    [
        (InboxRankingSignal::ReviewRequestedFromMe, 10),
        (InboxRankingSignal::MentionedMe, 6),
        (InboxRankingSignal::CiUrgency, 4),
        (InboxRankingSignal::Draft, -10),
        (InboxRankingSignal::AgeDays, 1),
        (InboxRankingSignal::DiffSizeBucket, -1),
        (InboxRankingSignal::ConfiguredTeammateAuthor, 7),
    ]
    .into_iter()
    .map(|(signal, weight)| InboxScoreComponent {
        signal,
        value: InboxSignalValue::Unavailable,
        weight,
        contribution: 0,
    })
    .collect()
}

fn populated_breakdown() -> Vec<InboxScoreComponent> {
    [
        (InboxRankingSignal::ReviewRequestedFromMe, 1, 10, 10),
        (InboxRankingSignal::MentionedMe, 1, 6, 6),
        (InboxRankingSignal::CiUrgency, 2, 4, 8),
        (InboxRankingSignal::Draft, 1, -10, -10),
        (InboxRankingSignal::AgeDays, 5, 1, 5),
        (InboxRankingSignal::DiffSizeBucket, 3, -1, -3),
        (InboxRankingSignal::ConfiguredTeammateAuthor, 1, 7, 7),
    ]
    .into_iter()
    .map(|(signal, raw_value, weight, contribution)| InboxScoreComponent {
        signal,
        value: InboxSignalValue::Available { raw_value },
        weight,
        contribution,
    })
    .collect()
}

fn populated_ranked_row(
    account: &str,
    repository: &str,
    pull_request: &str,
    updated_at: Option<i64>,
) -> RankedInboxRow {
    let mut row = inbox_row(account, pull_request);
    row.repository_remote_id = repository.to_owned();
    row.pull_request.provider_updated_at = updated_at;
    RankedInboxRow { row, rank_score: 23, score_breakdown: populated_breakdown() }
}

#[test]
fn ranking_requires_unknown_signals_to_score_zero_and_ties_to_be_stable() {
    let ranking = InboxRanking {
        policy_version: 1,
        evaluated_at: 100,
        rows: vec![
            RankedInboxRow {
                row: inbox_row("account-a", "42"),
                rank_score: 0,
                score_breakdown: unknown_breakdown(),
            },
            RankedInboxRow {
                row: inbox_row("account-b", "41"),
                rank_score: 0,
                score_breakdown: unknown_breakdown(),
            },
        ],
        accounts: vec![],
        truncated: false,
    };
    assert_eq!(ranking.rows.len(), 2);
    assert_eq!(ranking.rows[0].score_breakdown.len(), 7);
    ranking.validated().expect("stable ranking");

    let value = serde_json::to_value(&ranking.rows[0].score_breakdown[0])
        .expect("serialize score component");
    assert_eq!(value["value"]["kind"], "unavailable");
    assert!(value["value"].get("raw_value").is_none());

    let available = InboxSignalValue::Available { raw_value: 1 };
    let available_value = serde_json::to_value(available).expect("serialize available signal");
    assert_eq!(available_value["kind"], "available");
    assert_eq!(available_value["rawValue"], 1);
    assert!(available_value.get("raw_value").is_none());

    let mut unstable = ranking.clone();
    unstable.rows.swap(0, 1);
    assert!(unstable.validated().is_err());
}

#[test]
fn ranking_validates_products_totals_null_last_and_every_stable_tie_key() {
    let rows = vec![
        populated_ranked_row("account-a", "repository-a", "1", Some(20)),
        populated_ranked_row("account-a", "repository-a", "2", Some(20)),
        populated_ranked_row("account-a", "repository-b", "1", Some(20)),
        populated_ranked_row("account-b", "repository-a", "1", Some(20)),
        populated_ranked_row("account-a", "repository-a", "0", None),
    ];
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].score_breakdown.len(), 7);
    let ranking = InboxRanking {
        policy_version: 1,
        evaluated_at: 100,
        rows,
        accounts: vec![],
        truncated: false,
    };
    ranking.validated().expect("populated ranking");

    let mut bad_contribution = ranking.clone();
    bad_contribution.rows[0].score_breakdown[0].contribution = 9;
    assert!(bad_contribution.validated().is_err());

    let mut bad_total = ranking.clone();
    bad_total.rows[0].rank_score = 22;
    assert!(bad_total.validated().is_err());

    let adjacent_tie_keys = [0usize, 1, 2, 3];
    assert_eq!(adjacent_tie_keys.len(), 4);
    for index in adjacent_tie_keys {
        let mut unstable = ranking.clone();
        unstable.rows.swap(index, index + 1);
        assert!(unstable.validated().is_err());
    }
}

#[test]
fn bounded_decode_rejects_input_before_json_parsing() {
    let oversized = vec![b' '; MAX_REVIEW_ANALYSIS_JSON_BYTES + 1];
    assert!(oversized.len() > MAX_REVIEW_ANALYSIS_JSON_BYTES);
    assert!(ReviewAnalysis::decode_json_slice(&oversized).is_err());
}

fn set_runtime_path(
    analysis: &mut ReviewAnalysis,
    inventory: &mut ReviewAnalysisInventory,
    path: String,
) {
    analysis.files[0].path = path.clone();
    inventory.files[0].path = path.clone();
    let section_tree = analysis.files[0].section_tree.as_mut().expect("section tree fixture");
    section_tree.sections[0].changed_line_ranges[0].file_path = path;
}

#[test]
fn repository_paths_reject_unsafe_classes_and_honor_the_byte_boundary() {
    let unsafe_paths = [
        "",
        "/tmp/file",
        "C:/file",
        "src\\file",
        ".",
        "..",
        "src//file",
        "src/../file",
        "src/./file",
        ".git/config",
        "src/.GIT/config",
        "src/",
    ];
    assert!(unsafe_paths.len() >= 12);
    for unsafe_path in unsafe_paths {
        let mut candidate = analysis();
        let mut expected = inventory();
        set_runtime_path(&mut candidate, &mut expected, unsafe_path.to_owned());
        assert!(candidate.validated_against(&expected).is_err());
    }

    let mut unsafe_previous = analysis();
    let mut unsafe_previous_inventory = inventory();
    unsafe_previous.files[0].previous_path = Some("../outside".to_owned());
    unsafe_previous_inventory.files[0].previous_path = Some("../outside".to_owned());
    assert!(unsafe_previous.validated_against(&unsafe_previous_inventory).is_err());

    let boundary_path = format!("{}xy", "a/".repeat((MAX_REVIEW_PATH_BYTES - 2) / 2));
    assert_eq!(boundary_path.len(), MAX_REVIEW_PATH_BYTES);
    let mut boundary = analysis();
    let mut boundary_inventory = inventory();
    set_runtime_path(&mut boundary, &mut boundary_inventory, boundary_path.clone());
    boundary.validated_against(&boundary_inventory).expect("path at byte limit");

    let mut oversized = boundary;
    let mut oversized_inventory = boundary_inventory;
    set_runtime_path(&mut oversized, &mut oversized_inventory, format!("{boundary_path}z"));
    assert!(oversized.validated_against(&oversized_inventory).is_err());
}

#[test]
fn unavailable_line_reasons_never_require_invented_sections() {
    let reasons = [
        ReviewLineUnavailableReason::ProviderOmitted,
        ReviewLineUnavailableReason::ProviderCollapsed,
        ReviewLineUnavailableReason::ProviderTooLarge,
        ReviewLineUnavailableReason::AggregateBudget,
    ];
    assert_eq!(reasons.len(), 4);
    for reason in reasons {
        let mut candidate = analysis();
        let mut expected = inventory();
        let coverage = ReviewFileLineCoverage::Unavailable { reason };
        candidate.files[1].line_coverage = coverage;
        candidate.files[1].section_tree = None;
        expected.files[1].line_coverage = coverage;
        candidate.validated_against(&expected).expect("unavailable coverage without sections");
    }

    let no_text_reasons = [
        ReviewNoTextualChangeReason::Binary,
        ReviewNoTextualChangeReason::RenameOnly,
        ReviewNoTextualChangeReason::ModeOnly,
        ReviewNoTextualChangeReason::Empty,
    ];
    assert_eq!(no_text_reasons.len(), 4);
    for reason in no_text_reasons {
        let mut candidate = analysis();
        let mut expected = inventory();
        let coverage = ReviewFileLineCoverage::NoTextualChanges { reason };
        candidate.files[1].line_coverage = coverage;
        candidate.files[1].section_tree = None;
        expected.files[1].line_coverage = coverage;
        candidate.validated_against(&expected).expect("no-text coverage without sections");
    }
}

fn second_anchor() -> shared_types::ReviewAnchor {
    shared_types::ReviewAnchor {
        file_path: "src/runtime.rs".to_owned(),
        side: DiffSide::New,
        line_start: 20,
        line_end: 22,
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
        context_hash: DIGEST.to_owned(),
        target_hash: DIGEST.to_owned(),
    }
}

#[test]
fn anchors_reject_invalid_bounds_scope_side_overlap_and_order() {
    let mut valid = analysis();
    valid.files[0].section_tree.as_mut().expect("section tree fixture").sections[0]
        .changed_line_ranges
        .push(second_anchor());
    assert_eq!(
        valid.files[0].section_tree.as_ref().expect("section tree fixture").sections[0]
            .changed_line_ranges
            .len(),
        2
    );
    valid.validated_against(&inventory()).expect("ordered anchors");

    let mutations: [fn(&mut shared_types::ReviewAnchor); 6] = [
        |anchor| anchor.line_start = 0,
        |anchor| {
            anchor.line_start = 14;
            anchor.line_end = 13;
        },
        |anchor| anchor.base_oid = HEAD_OID.to_owned(),
        |anchor| anchor.head_oid = BASE_OID.to_owned(),
        |anchor| anchor.line_start = 11,
        |anchor| anchor.line_start = 9,
    ];
    assert_eq!(mutations.len(), 6);
    for mutation in mutations {
        let mut candidate = valid.clone();
        let anchor =
            &mut candidate.files[0].section_tree.as_mut().expect("section tree fixture").sections
                [0]
            .changed_line_ranges[1];
        mutation(anchor);
        assert!(candidate.validated_against(&inventory()).is_err());
    }

    let mut duplicate = valid.clone();
    let first = duplicate.files[0].section_tree.as_ref().expect("section tree fixture").sections[0]
        .changed_line_ranges[0]
        .clone();
    duplicate.files[0].section_tree.as_mut().expect("section tree fixture").sections[0]
        .changed_line_ranges[1] = first;
    assert!(duplicate.validated_against(&inventory()).is_err());

    let mut wrong_side = analysis();
    wrong_side.files[0].previous_path = Some("src/old-runtime.rs".to_owned());
    wrong_side.files[0].section_tree.as_mut().expect("section tree fixture").sections[0]
        .changed_line_ranges[0]
        .side = DiffSide::Old;
    let mut renamed_inventory = inventory();
    renamed_inventory.files[0].previous_path = Some("src/old-runtime.rs".to_owned());
    assert!(wrong_side.validated_against(&renamed_inventory).is_err());
}

fn three_file_tree() -> (ReviewAnalysis, ReviewAnalysisInventory) {
    let mut candidate = analysis();
    let mut expected = inventory();
    let third_id = "file-docs".to_owned();
    let third_path = "docs/review.md".to_owned();
    candidate.files.push(ReviewFile {
        id: third_id.clone(),
        path: third_path.clone(),
        previous_path: None,
        review_priority: ReviewPriority::Secondary,
        change_kind: ReviewChangeKind::Docs,
        explanation: "This file documents the review flow.".to_owned(),
        line_coverage: ReviewFileLineCoverage::NoTextualChanges {
            reason: ReviewNoTextualChangeReason::Empty,
        },
        section_tree: None,
    });
    expected.files.push(ReviewInventoryFile {
        id: third_id.clone(),
        path: third_path,
        previous_path: None,
        line_coverage: ReviewFileLineCoverage::NoTextualChanges {
            reason: ReviewNoTextualChangeReason::Empty,
        },
    });
    candidate.stacks[0].file_ids.push(third_id.clone());
    candidate.file_tree[0].tree.branches.push(ReviewBranch {
        parent_id: "file-runtime".to_owned(),
        child_id: third_id,
        order: 1,
        explanation: "Documentation follows the runtime change.".to_owned(),
    });
    (candidate, expected)
}

#[test]
fn file_trees_reject_cycles_multiple_parents_foreign_nodes_and_order_gaps() {
    let (valid, expected) = three_file_tree();
    assert_eq!(valid.files.len(), 3);
    assert_eq!(valid.file_tree[0].tree.branches.len(), 2);
    valid.validated_against(&expected).expect("valid three-file tree");

    let invalid_branches = [
        vec![
            ReviewBranch {
                parent_id: "file-runtime".to_owned(),
                child_id: "file-logo".to_owned(),
                order: 0,
                explanation: "Cycle edge one.".to_owned(),
            },
            ReviewBranch {
                parent_id: "file-logo".to_owned(),
                child_id: "file-runtime".to_owned(),
                order: 0,
                explanation: "Cycle edge two.".to_owned(),
            },
        ],
        vec![
            ReviewBranch {
                parent_id: "file-runtime".to_owned(),
                child_id: "file-docs".to_owned(),
                order: 0,
                explanation: "First parent.".to_owned(),
            },
            ReviewBranch {
                parent_id: "file-logo".to_owned(),
                child_id: "file-docs".to_owned(),
                order: 0,
                explanation: "Second parent.".to_owned(),
            },
        ],
        vec![
            ReviewBranch {
                parent_id: "foreign-file".to_owned(),
                child_id: "file-logo".to_owned(),
                order: 0,
                explanation: "Foreign endpoint.".to_owned(),
            },
            valid.file_tree[0].tree.branches[1].clone(),
        ],
        vec![
            valid.file_tree[0].tree.branches[0].clone(),
            ReviewBranch { order: 2, ..valid.file_tree[0].tree.branches[1].clone() },
        ],
    ];
    assert_eq!(invalid_branches.len(), 4);
    for branches in invalid_branches {
        let mut candidate = valid.clone();
        candidate.file_tree[0].tree.branches = branches;
        assert!(candidate.validated_against(&expected).is_err());
    }
}

fn analysis_above_json_limit() -> (ReviewAnalysis, ReviewAnalysisInventory) {
    let mut candidate = analysis();
    let section_count = 1_024usize;
    let mut sections = Vec::with_capacity(section_count);
    let mut branches = Vec::with_capacity(section_count - 1);
    for index in 0..section_count {
        let section_id = format!("section-{index}");
        sections.push(ReviewSection {
            id: section_id.clone(),
            title: "Section".to_owned(),
            review_priority: ReviewPriority::Primary,
            change_kind: ReviewChangeKind::Runtime,
            explanation: "x".repeat(MAX_REVIEW_EXPLANATION_BYTES),
            changed_line_ranges: vec![shared_types::ReviewAnchor {
                file_path: "src/runtime.rs".to_owned(),
                side: DiffSide::New,
                line_start: index as u32 + 1,
                line_end: index as u32 + 1,
                base_oid: BASE_OID.to_owned(),
                head_oid: HEAD_OID.to_owned(),
                context_hash: DIGEST.to_owned(),
                target_hash: DIGEST.to_owned(),
            }],
        });
        if index > 0 {
            branches.push(ReviewBranch {
                parent_id: "section-0".to_owned(),
                child_id: section_id,
                order: index as u32 - 1,
                explanation: "x".repeat(MAX_REVIEW_EXPLANATION_BYTES),
            });
        }
    }
    candidate.files[0].section_tree = Some(ReviewSectionTree { sections, branches });
    (candidate, inventory())
}

#[test]
fn validated_json_accepts_the_limit_and_rejects_limit_plus_one() {
    let (mut candidate, expected) = analysis_above_json_limit();
    let initial_length = serde_json::to_vec(&candidate).expect("serialize oversized fixture").len();
    assert!(initial_length > MAX_REVIEW_ANALYSIS_JSON_BYTES);
    assert!(candidate.to_validated_json(&expected).is_err());

    let mut remaining = initial_length - MAX_REVIEW_ANALYSIS_JSON_BYTES;
    let section_tree = candidate.files[0].section_tree.as_mut().expect("section tree fixture");
    for explanation in section_tree
        .sections
        .iter_mut()
        .map(|section| &mut section.explanation)
        .chain(section_tree.branches.iter_mut().map(|branch| &mut branch.explanation))
    {
        if remaining == 0 {
            break;
        }
        let removable = explanation.len().saturating_sub(1).min(remaining);
        explanation.truncate(explanation.len() - removable);
        remaining -= removable;
    }
    assert_eq!(remaining, 0);
    let bounded = candidate.to_validated_json(&expected).expect("serialize at byte limit");
    assert_eq!(bounded.len(), MAX_REVIEW_ANALYSIS_JSON_BYTES);

    candidate.intent.push('x');
    assert!(candidate.to_validated_json(&expected).is_err());
}
