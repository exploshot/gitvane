use std::collections::BTreeSet;

use shared_errors::{Error, ReviewOrderRuleSource, ReviewOrderRulesRejection};
use shared_types::provider::ProviderKind;
use shared_types::{
    DiffSide, InboxRanking, InboxRankingSignal, InboxScoreComponent, InboxSignalValue,
    MAX_REVIEW_ANALYSIS_JSON_BYTES, MAX_REVIEW_EXPLANATION_BYTES, MAX_REVIEW_PATH_BYTES,
    MAX_REVIEW_SIGNAL_WEIGHT_MAGNITUDE, NormalizedPullRequest, PrInboxRow, PrQueryState,
    REVIEW_ANALYSIS_SCHEMA_VERSION, REVIEW_ORDER_RULE_TABLE_VERSION, REVIEW_RELATION_KIND_COUNT,
    REVIEW_RELATION_KINDS, REVIEW_ROLE_COUNT, REVIEW_ROLES, REVIEW_SIGNAL_COUNT, REVIEW_SIGNALS,
    RankedInboxRow, ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisPageValidator,
    ReviewAnalysisScope, ReviewBranch, ReviewChangeKind, ReviewDensity, ReviewDerivationRule,
    ReviewFile, ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewInventoryTruncationReason, ReviewLineUnavailableReason, ReviewNoTextualChangeReason,
    ReviewNodeId, ReviewNodeRanking, ReviewOrderReason, ReviewOrderRuleOverride,
    ReviewOrderRuleTable, ReviewOrderRules, ReviewPriority, ReviewRelation, ReviewRelationEvidence,
    ReviewRelationKind, ReviewRole, ReviewScoreComponent, ReviewSection, ReviewSectionTree,
    ReviewSignal, ReviewSignalValue, ReviewStack, ReviewStackCohesion, ReviewStackSummary,
    ReviewStackTree, ReviewTree, SetReviewNodeExpandedRequest, UNRELATED_STACK_ID,
    compare_ranked_inbox_rows,
};

const BASE_OID: &str = "1111111111111111111111111111111111111111";
const HEAD_OID: &str = "2222222222222222222222222222222222222222";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ABOVE_LEGACY_SECTION_LIMIT: usize = 8_193;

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

fn ranking(order_rank: u32) -> ReviewNodeRanking {
    ReviewNodeRanking::unmeasured(order_rank, &ReviewOrderRuleTable::default())
}

fn analysis() -> ReviewAnalysis {
    ReviewAnalysis {
        schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION.to_owned(),
        order_rule_version: REVIEW_ORDER_RULE_TABLE_VERSION,
        order_rule_digest: ReviewOrderRuleTable::default().digest(),
        scope: scope(),
        intent: "Make review ordering deterministic".to_owned(),
        summary: "The runtime change is reviewed before the binary asset.".to_owned(),
        confidence: None,
        relations: Vec::new(),
        relations_truncated: false,
        stacks: vec![ReviewStack {
            id: "runtime-stack".to_owned(),
            title: "Runtime".to_owned(),
            explanation: "The runtime file owns the behavior.".to_owned(),
            cohesion: ReviewStackCohesion::PathAffinity { shared_prefix: String::new() },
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
                ranking: ranking(0),
                line_coverage: ReviewFileLineCoverage::Complete,
                section_tree: Some(ReviewSectionTree {
                    sections: vec![ReviewSection {
                        content_anchor: "a".repeat(64),
                        id: "entrypoint".to_owned(),
                        title: "Entrypoint".to_owned(),
                        review_priority: ReviewPriority::Primary,
                        change_kind: ReviewChangeKind::Runtime,
                        explanation: "This range contains the behavior change.".to_owned(),
                        ranking: ranking(0),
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
                ranking: ranking(1),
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
fn streaming_pages_validate_cross_page_identity_and_deferred_relations() {
    let mut value = analysis();
    value.stacks[0].file_ids = vec!["file-runtime".to_owned()];
    value.stacks.push(ReviewStack {
        id: "asset-stack".to_owned(),
        title: "Asset".to_owned(),
        explanation: "The asset is reviewed separately.".to_owned(),
        cohesion: ReviewStackCohesion::PathAffinity { shared_prefix: String::new() },
        file_ids: vec!["file-logo".to_owned()],
    });
    value.file_tree[0].tree.branches.clear();
    value.file_tree.push(ReviewStackTree {
        stack_id: "asset-stack".to_owned(),
        tree: ReviewTree { branches: Vec::new() },
    });
    value.files[1].ranking.order_rank = 0;
    value.relations.push(ReviewRelation {
        from_node_id: ReviewNodeId::File { file_id: "file-runtime".to_owned() },
        to_node_id: ReviewNodeId::File { file_id: "file-logo".to_owned() },
        kind: ReviewRelationKind::SiblingPath,
        weight: ReviewRelationKind::SiblingPath.default_weight(),
        evidence: ReviewRelationEvidence::PathAffinity { shared_prefix: String::new() },
    });
    value.validated_against(&inventory()).expect("two-stack analysis validates");
    let (manifest, pages) =
        value.manifest_and_pages(&inventory(), "test-generation").expect("two-stack pages");
    assert_eq!(pages.len(), 2);
    let mut validator = ReviewAnalysisPageValidator::new(&manifest).expect("manifest validates");
    validator.accept(&pages[0]).expect("first page accepts forward relation");
    validator.accept(&pages[1]).expect("second page resolves target");
    validator.finish().expect("complete inventory resolves relation");
    assert_eq!(
        ReviewAnalysis::from_pages(manifest.clone(), pages.clone()).expect("reassembly"),
        value
    );

    let mut duplicate_path = pages.clone();
    duplicate_path[1].files[0].path = duplicate_path[0].files[0].path.clone();
    let mut validator = ReviewAnalysisPageValidator::new(&manifest).expect("manifest validates");
    validator.accept(&duplicate_path[0]).expect("first page accepts");
    assert!(validator.accept(&duplicate_path[1]).is_err());
    assert!(ReviewAnalysis::from_pages(manifest.clone(), duplicate_path).is_err());

    let mut unknown_target = pages;
    unknown_target[0].relations[0].to_node_id =
        ReviewNodeId::File { file_id: "file-absent".to_owned() };
    let mut validator = ReviewAnalysisPageValidator::new(&manifest).expect("manifest validates");
    for page in &unknown_target {
        validator.accept(page).expect("page shape accepts deferred target");
    }
    assert!(validator.finish().is_err());
    assert!(ReviewAnalysis::from_pages(manifest, unknown_target).is_err());
}

#[test]
fn section_inventory_above_legacy_count_validates_within_byte_budget() {
    let mut value = analysis();
    let tree = value.files[0].section_tree.as_mut().expect("complete file has sections");
    let template = tree.sections[0].clone();
    tree.sections = (0..ABOVE_LEGACY_SECTION_LIMIT)
        .map(|index| {
            let mut section = template.clone();
            section.id = format!("section-{index}");
            section.ranking = ranking(u32::try_from(index).expect("section rank fits"));
            let line = u32::try_from(index + 1).expect("anchor line fits");
            section.changed_line_ranges[0].line_start = line;
            section.changed_line_ranges[0].line_end = line;
            section
        })
        .collect();
    tree.branches = (1..ABOVE_LEGACY_SECTION_LIMIT)
        .map(|index| ReviewBranch {
            parent_id: "section-0".to_owned(),
            child_id: format!("section-{index}"),
            order: u32::try_from(index - 1).expect("branch order fits"),
            explanation: "The section follows the first section.".to_owned(),
        })
        .collect();
    assert_eq!(tree.sections.len(), ABOVE_LEGACY_SECTION_LIMIT);
    value.validated_against(&inventory()).expect("section count is not a rejection");
    let json = value.to_validated_json(&inventory()).expect("section payload fits byte budget");
    assert!(json.len() < MAX_REVIEW_ANALYSIS_JSON_BYTES);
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
    assert_eq!(value["orderRuleVersion"], REVIEW_ORDER_RULE_TABLE_VERSION);
    assert_eq!(value["relations"], serde_json::json!([]));
    assert_eq!(value["stacks"][0]["cohesion"]["kind"], "pathAffinity");
    assert_eq!(value["stacks"][0]["cohesion"]["sharedPrefix"], "");
    assert_eq!(value["files"][0]["ranking"]["role"], "isolated");
    assert_eq!(value["files"][0]["ranking"]["orderRank"], 0);
    assert_eq!(value["files"][0]["ranking"]["orderReason"]["kind"], "noRelationEvidence");
    assert_eq!(value["files"][1]["ranking"]["orderRank"], 1);
    let breakdown = value["files"][0]["ranking"]["scoreBreakdown"]
        .as_array()
        .expect("score breakdown is an array");
    assert_eq!(breakdown.len(), REVIEW_SIGNAL_COUNT);
    assert_eq!(breakdown[0]["signal"], "definesChangedSymbol");
    assert_eq!(breakdown[0]["value"]["kind"], "unavailable");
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
        (ReviewInventoryTruncationReason::ByteLimit, serde_json::json!("byteLimit")),
    ];
    assert_eq!(truncation_reasons.len(), 4);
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
                reason: ReviewInventoryTruncationReason::ByteLimit,
            },
            serde_json::json!({"kind": "truncated", "reason": "byteLimit"}),
        ),
    ];
    assert_eq!(completeness.len(), 5);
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
        cohesion: ReviewStackCohesion::PathAffinity { shared_prefix: String::new() },
        file_ids: vec!["file-runtime".to_owned()],
    });
    duplicate.file_tree.push(ReviewStackTree {
        stack_id: "second-stack".to_owned(),
        tree: ReviewTree { branches: vec![] },
    });
    assert!(duplicate.validated_against(&inventory()).is_err());
}

#[test]
fn review_stack_summary_uses_checked_file_count() {
    let stack = ReviewStack {
        id: "stack-1".to_owned(),
        title: "Runtime".to_owned(),
        explanation: "Runtime changes".to_owned(),
        file_ids: vec!["file-1".to_owned(), "file-2".to_owned()],
        cohesion: ReviewStackCohesion::PathAffinity { shared_prefix: "src".to_owned() },
    };

    let summary = stack.summary().expect("valid stack summary");

    assert_eq!(
        summary,
        ReviewStackSummary { id: "stack-1".to_owned(), title: "Runtime".to_owned(), file_count: 2 }
    );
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
        ci_status: None,
        additions: None,
        deletions: None,
        changes_count: None,
        change_size_too_large: false,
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

            display: Default::default(),
        },
        is_draft: false,
        connection_id: "connection-1".to_owned(),
        provider_account_id: account.to_owned(),
        provider_kind: ProviderKind::GitHub,
        provider_host: "github.com".to_owned(),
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
fn ranked_inbox_comparator_orders_timestamps_and_identity_ties() {
    let cases = [
        (
            Some(21),
            Some(20),
            "account-a",
            "repository-a",
            "1",
            "account-a",
            "repository-a",
            "1",
            std::cmp::Ordering::Less,
        ),
        (
            Some(20),
            None,
            "account-a",
            "repository-a",
            "1",
            "account-a",
            "repository-a",
            "1",
            std::cmp::Ordering::Less,
        ),
        (
            None,
            Some(20),
            "account-a",
            "repository-a",
            "1",
            "account-a",
            "repository-a",
            "1",
            std::cmp::Ordering::Greater,
        ),
        (
            None,
            None,
            "account-a",
            "repository-a",
            "1",
            "account-b",
            "repository-a",
            "1",
            std::cmp::Ordering::Less,
        ),
        (
            Some(20),
            Some(20),
            "account-a",
            "repository-a",
            "1",
            "account-b",
            "repository-a",
            "1",
            std::cmp::Ordering::Less,
        ),
        (
            Some(20),
            Some(20),
            "account-a",
            "repository-a",
            "1",
            "account-a",
            "repository-b",
            "1",
            std::cmp::Ordering::Less,
        ),
        (
            Some(20),
            Some(20),
            "account-a",
            "repository-a",
            "1",
            "account-a",
            "repository-a",
            "2",
            std::cmp::Ordering::Less,
        ),
    ];
    assert!(!cases.is_empty());

    for (
        left_time,
        right_time,
        left_account,
        left_repo,
        left_pr,
        right_account,
        right_repo,
        right_pr,
        expected,
    ) in cases
    {
        let left = populated_ranked_row(left_account, left_repo, left_pr, left_time);
        let right = populated_ranked_row(right_account, right_repo, right_pr, right_time);
        assert_eq!(compare_ranked_inbox_rows(&left, &right), expected);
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
        ranking: ranking(2),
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
            content_anchor: "a".repeat(64),
            id: section_id.clone(),
            title: "Section".to_owned(),
            review_priority: ReviewPriority::Primary,
            change_kind: ReviewChangeKind::Runtime,
            explanation: "x".repeat(MAX_REVIEW_EXPLANATION_BYTES),
            ranking: ranking(u32::try_from(index).expect("section index fits a rank")),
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

const RELATED_FILE_COUNT: usize = 30;
const RELATED_STACK_ID: &str = "related-stack";
const RELATED_KINDS: [ReviewRelationKind; 4] = [
    ReviewRelationKind::SymbolDefUse,
    ReviewRelationKind::ModuleImport,
    ReviewRelationKind::TestSubject,
    ReviewRelationKind::SiblingPath,
];

fn related_file_id(index: usize) -> String {
    format!("file-{index:02}")
}

fn related_node(index: usize) -> ReviewNodeId {
    ReviewNodeId::File { file_id: related_file_id(index) }
}

fn related_evidence(kind: ReviewRelationKind) -> ReviewRelationEvidence {
    match kind {
        ReviewRelationKind::SymbolDefUse => {
            ReviewRelationEvidence::SharedSymbol { symbol: "render_graph".to_owned() }
        }
        ReviewRelationKind::ModuleImport => {
            ReviewRelationEvidence::ImportSpecifier { specifier: "src/module-00.rs".to_owned() }
        }
        ReviewRelationKind::TestSubject | ReviewRelationKind::SiblingPath => {
            ReviewRelationEvidence::PathAffinity { shared_prefix: "src".to_owned() }
        }
        ReviewRelationKind::GeneratedFrom | ReviewRelationKind::ConfigConsumer => {
            ReviewRelationEvidence::DerivationRule {
                source_glob: "src/*.rs".to_owned(),
                derived_glob: "generated/*.rs".to_owned(),
            }
        }
    }
}

fn related_ranking(order_rank: u32) -> ReviewNodeRanking {
    ReviewNodeRanking {
        role: ReviewRole::Core,
        order_reason: ReviewOrderReason::RoleRank { role: ReviewRole::Core },
        ..ranking(order_rank)
    }
}

fn related_relations() -> Vec<ReviewRelation> {
    let mut relations = Vec::new();
    for index in 0..RELATED_FILE_COUNT {
        for step in 1..=2usize {
            let Some(target) = index.checked_add(step).filter(|to| *to < RELATED_FILE_COUNT) else {
                continue;
            };
            let kind = RELATED_KINDS[(index + step) % RELATED_KINDS.len()];
            relations.push(ReviewRelation {
                from_node_id: related_node(index),
                to_node_id: related_node(target),
                kind,
                weight: kind.default_weight(),
                evidence: related_evidence(kind),
            });
        }
    }
    relations
}

fn related_analysis() -> (ReviewAnalysis, ReviewAnalysisInventory) {
    let mut candidate = analysis();
    let mut expected = inventory();
    candidate.files.clear();
    expected.files.clear();
    let mut file_ids = Vec::with_capacity(RELATED_FILE_COUNT);
    for index in 0..RELATED_FILE_COUNT {
        let id = related_file_id(index);
        let path = format!("src/module-{index:02}.rs");
        let line_coverage =
            ReviewFileLineCoverage::NoTextualChanges { reason: ReviewNoTextualChangeReason::Empty };
        candidate.files.push(ReviewFile {
            id: id.clone(),
            path: path.clone(),
            previous_path: None,
            review_priority: ReviewPriority::Primary,
            change_kind: ReviewChangeKind::Runtime,
            explanation: "This file participates in the relation graph.".to_owned(),
            ranking: related_ranking(u32::try_from(index).expect("file index fits an order rank")),
            line_coverage,
            section_tree: None,
        });
        expected.files.push(ReviewInventoryFile {
            id: id.clone(),
            path,
            previous_path: None,
            line_coverage,
        });
        file_ids.push(id);
    }
    candidate.relations = related_relations();
    let relation_count =
        u32::try_from(candidate.relations.len()).expect("relation count fits a cohesion count");
    candidate.stacks = vec![ReviewStack {
        id: RELATED_STACK_ID.to_owned(),
        title: "Related".to_owned(),
        explanation: "Every file is connected by relation evidence.".to_owned(),
        cohesion: ReviewStackCohesion::RelationComponent { relation_count },
        file_ids: file_ids.clone(),
    }];
    let branches = file_ids
        .iter()
        .skip(1)
        .enumerate()
        .map(|(order, child_id)| ReviewBranch {
            parent_id: related_file_id(0),
            child_id: child_id.clone(),
            order: u32::try_from(order).expect("branch order fits"),
            explanation: "This file follows the first changed module.".to_owned(),
        })
        .collect();
    candidate.file_tree = vec![ReviewStackTree {
        stack_id: RELATED_STACK_ID.to_owned(),
        tree: ReviewTree { branches },
    }];
    (candidate, expected)
}

#[test]
fn truncated_relations_validate_with_fewer_distinct_relations_than_candidate_limit() {
    let (mut candidate, expected) = related_analysis();
    assert!(!candidate.relations.is_empty());
    assert!(!candidate.relations.is_empty());
    candidate.relations_truncated = true;
    candidate.validated_against(&expected).expect("truncated relation candidate budget");
}

#[test]
fn relation_graph_requires_known_endpoints_canonical_order_and_matching_roles() {
    let (valid, expected) = related_analysis();
    assert_eq!(valid.files.len(), RELATED_FILE_COUNT);
    assert!(valid.relations.len() >= 50);
    let observed_kinds =
        valid.relations.iter().map(|relation| relation.kind).collect::<BTreeSet<_>>();
    assert!(observed_kinds.len() >= 4);
    valid.validated_against(&expected).expect("valid relation graph");

    let mut unknown_endpoint = valid.clone();
    unknown_endpoint.relations.push(ReviewRelation {
        from_node_id: related_node(RELATED_FILE_COUNT - 1),
        to_node_id: ReviewNodeId::File { file_id: "file-absent".to_owned() },
        kind: ReviewRelationKind::SymbolDefUse,
        weight: ReviewRelationKind::SymbolDefUse.default_weight(),
        evidence: related_evidence(ReviewRelationKind::SymbolDefUse),
    });
    assert!(unknown_endpoint.validated_against(&expected).is_err());

    let mut self_relation = valid.clone();
    self_relation.relations.push(ReviewRelation {
        from_node_id: related_node(RELATED_FILE_COUNT - 1),
        to_node_id: related_node(RELATED_FILE_COUNT - 1),
        kind: ReviewRelationKind::SiblingPath,
        weight: ReviewRelationKind::SiblingPath.default_weight(),
        evidence: related_evidence(ReviewRelationKind::SiblingPath),
    });
    assert!(self_relation.validated_against(&expected).is_err());

    let mut reordered = valid.clone();
    reordered.relations.swap(0, 1);
    assert!(reordered.validated_against(&expected).is_err());

    let mut mismatched_evidence = valid.clone();
    mismatched_evidence.relations[0].evidence =
        ReviewRelationEvidence::PathAffinity { shared_prefix: "src".to_owned() };
    assert!(mismatched_evidence.validated_against(&expected).is_err());

    let mut unweighted = valid.clone();
    unweighted.relations[0].weight = 0;
    assert!(unweighted.validated_against(&expected).is_err());

    let mut isolated_role = valid.clone();
    isolated_role.files[0].ranking.role = ReviewRole::Isolated;
    isolated_role.files[0].ranking.order_reason =
        ReviewOrderReason::RoleRank { role: ReviewRole::Isolated };
    assert!(isolated_role.validated_against(&expected).is_err());

    let mut connected_isolate = analysis();
    connected_isolate.relations.push(ReviewRelation {
        from_node_id: ReviewNodeId::File { file_id: "file-logo".to_owned() },
        to_node_id: ReviewNodeId::File { file_id: "file-runtime".to_owned() },
        kind: ReviewRelationKind::SiblingPath,
        weight: ReviewRelationKind::SiblingPath.default_weight(),
        evidence: ReviewRelationEvidence::PathAffinity { shared_prefix: String::new() },
    });
    connected_isolate
        .validated_against(&inventory())
        .expect("sibling relation keeps isolated role");

    let mut sibling_ranked_core = connected_isolate.clone();
    sibling_ranked_core.files[0].ranking.role = ReviewRole::Core;
    sibling_ranked_core.files[0].ranking.order_reason =
        ReviewOrderReason::RoleRank { role: ReviewRole::Core };
    assert!(sibling_ranked_core.validated_against(&inventory()).is_err());

    connected_isolate.relations[0].kind = ReviewRelationKind::SymbolDefUse;
    connected_isolate.relations[0].weight = ReviewRelationKind::SymbolDefUse.default_weight();
    connected_isolate.relations[0].evidence = related_evidence(ReviewRelationKind::SymbolDefUse);
    assert!(connected_isolate.validated_against(&inventory()).is_err());
}

#[test]
fn rankings_must_sum_their_breakdown_and_cover_contiguous_order_ranks() {
    let baseline = analysis();
    assert_eq!(baseline.files[0].ranking.score_breakdown.len(), REVIEW_SIGNAL_COUNT);
    assert_eq!(baseline.files.len(), 2);

    let mut wrong_total = analysis();
    wrong_total.files[0].ranking.score = 1;
    assert!(wrong_total.validated_against(&inventory()).is_err());

    let mut wrong_contribution = analysis();
    wrong_contribution.files[0].ranking.score_breakdown[0] = ReviewScoreComponent {
        signal: ReviewSignal::DefinesChangedSymbol,
        value: ReviewSignalValue::Available { raw_value: 1 },
        weight: ReviewSignal::DefinesChangedSymbol.default_weight(),
        contribution: 0,
    };
    assert!(wrong_contribution.validated_against(&inventory()).is_err());

    let mut out_of_range = analysis();
    out_of_range.files[0].ranking.score_breakdown[0].value = ReviewSignalValue::Available {
        raw_value: ReviewSignal::DefinesChangedSymbol.maximum_raw_value() + 1,
    };
    assert!(out_of_range.validated_against(&inventory()).is_err());

    let mut reversed_sign = analysis();
    reversed_sign.files[0].ranking.score_breakdown[REVIEW_SIGNAL_COUNT - 1].weight = 1;
    assert!(reversed_sign.validated_against(&inventory()).is_err());

    let mut non_canonical = analysis();
    non_canonical.files[0].ranking.score_breakdown.swap(0, 1);
    assert!(non_canonical.validated_against(&inventory()).is_err());

    let mut repeated_rank = analysis();
    repeated_rank.files[1].ranking.order_rank = 0;
    assert!(repeated_rank.validated_against(&inventory()).is_err());

    let mut gapped_rank = analysis();
    gapped_rank.files[1].ranking.order_rank = 2;
    assert!(gapped_rank.validated_against(&inventory()).is_err());

    let mut unknown_reason = analysis();
    unknown_reason.files[0].ranking.order_reason = ReviewOrderReason::FollowsDependency {
        relation_kind: ReviewRelationKind::SymbolDefUse,
        node_id: ReviewNodeId::File { file_id: "file-absent".to_owned() },
    };
    assert!(unknown_reason.validated_against(&inventory()).is_err());

    let mut dependentless_symbol = analysis();
    dependentless_symbol.files[0].ranking.order_reason = ReviewOrderReason::DefinesSharedSymbol {
        symbol: "render_graph".to_owned(),
        dependent_count: 0,
    };
    assert!(dependentless_symbol.validated_against(&inventory()).is_err());
}

#[test]
fn unrelated_stack_marker_is_reserved_for_the_unrelated_stack_id() {
    let mut marked = analysis();
    marked.stacks[0].id = UNRELATED_STACK_ID.to_owned();
    marked.stacks[0].cohesion = ReviewStackCohesion::Unrelated;
    marked.file_tree[0].stack_id = UNRELATED_STACK_ID.to_owned();
    marked.validated_against(&inventory()).expect("the unrelated stack is accepted");

    let mut unmarked = analysis();
    unmarked.stacks[0].id = UNRELATED_STACK_ID.to_owned();
    unmarked.file_tree[0].stack_id = UNRELATED_STACK_ID.to_owned();
    assert!(unmarked.validated_against(&inventory()).is_err());

    let mut misapplied = analysis();
    misapplied.stacks[0].cohesion = ReviewStackCohesion::Unrelated;
    assert!(misapplied.validated_against(&inventory()).is_err());

    let mut unsafe_prefix = analysis();
    unsafe_prefix.stacks[0].cohesion =
        ReviewStackCohesion::PathAffinity { shared_prefix: "../escape".to_owned() };
    assert!(unsafe_prefix.validated_against(&inventory()).is_err());
}

#[test]
fn every_review_order_enum_variant_has_the_exact_wire_shape() {
    let relation_kinds = [
        (ReviewRelationKind::SymbolDefUse, serde_json::json!("symbolDefUse")),
        (ReviewRelationKind::ModuleImport, serde_json::json!("moduleImport")),
        (ReviewRelationKind::TestSubject, serde_json::json!("testSubject")),
        (ReviewRelationKind::GeneratedFrom, serde_json::json!("generatedFrom")),
        (ReviewRelationKind::ConfigConsumer, serde_json::json!("configConsumer")),
        (ReviewRelationKind::SiblingPath, serde_json::json!("siblingPath")),
    ];
    assert_eq!(relation_kinds.len(), REVIEW_RELATION_KIND_COUNT);
    assert_eq!(REVIEW_RELATION_KINDS.len(), REVIEW_RELATION_KIND_COUNT);
    assert_wire_matrix(&relation_kinds);

    let roles = [
        (ReviewRole::Contract, serde_json::json!("contract")),
        (ReviewRole::Core, serde_json::json!("core")),
        (ReviewRole::Caller, serde_json::json!("caller")),
        (ReviewRole::Test, serde_json::json!("test")),
        (ReviewRole::Derived, serde_json::json!("derived")),
        (ReviewRole::Isolated, serde_json::json!("isolated")),
    ];
    assert_eq!(roles.len(), REVIEW_ROLE_COUNT);
    assert_eq!(REVIEW_ROLES.len(), REVIEW_ROLE_COUNT);
    assert_wire_matrix(&roles);

    let signals = [
        (ReviewSignal::DefinesChangedSymbol, serde_json::json!("definesChangedSymbol")),
        (ReviewSignal::PublicSurface, serde_json::json!("publicSurface")),
        (ReviewSignal::FanOut, serde_json::json!("fanOut")),
        (ReviewSignal::ChangeKindRank, serde_json::json!("changeKindRank")),
        (ReviewSignal::ChangedLineBucket, serde_json::json!("changedLineBucket")),
        (ReviewSignal::IsolatedNode, serde_json::json!("isolatedNode")),
        (ReviewSignal::TestOnly, serde_json::json!("testOnly")),
        (ReviewSignal::FormattingOnly, serde_json::json!("formattingOnly")),
        (ReviewSignal::GeneratedOrLockfile, serde_json::json!("generatedOrLockfile")),
    ];
    assert_eq!(signals.len(), REVIEW_SIGNAL_COUNT);
    assert_eq!(REVIEW_SIGNALS.len(), REVIEW_SIGNAL_COUNT);
    assert_wire_matrix(&signals);

    let evidence = [
        (
            ReviewRelationEvidence::SharedSymbol { symbol: "render_graph".to_owned() },
            serde_json::json!({ "kind": "sharedSymbol", "symbol": "render_graph" }),
        ),
        (
            ReviewRelationEvidence::ImportSpecifier { specifier: "src/runtime.rs".to_owned() },
            serde_json::json!({ "kind": "importSpecifier", "specifier": "src/runtime.rs" }),
        ),
        (
            ReviewRelationEvidence::PathAffinity { shared_prefix: "src".to_owned() },
            serde_json::json!({ "kind": "pathAffinity", "sharedPrefix": "src" }),
        ),
        (
            ReviewRelationEvidence::DerivationRule {
                source_glob: "src/*.rs".to_owned(),
                derived_glob: "generated/*.rs".to_owned(),
            },
            serde_json::json!({
                "kind": "derivationRule",
                "sourceGlob": "src/*.rs",
                "derivedGlob": "generated/*.rs",
            }),
        ),
    ];
    assert_eq!(evidence.len(), 4);
    assert_wire_matrix(&evidence);

    let reasons = [
        (
            ReviewOrderReason::NoRelationEvidence,
            serde_json::json!({ "kind": "noRelationEvidence" }),
        ),
        (
            ReviewOrderReason::RoleRank { role: ReviewRole::Core },
            serde_json::json!({ "kind": "roleRank", "role": "core" }),
        ),
        (
            ReviewOrderReason::DefinesSharedSymbol {
                symbol: "render_graph".to_owned(),
                dependent_count: 3,
            },
            serde_json::json!({
                "kind": "definesSharedSymbol",
                "symbol": "render_graph",
                "dependentCount": 3,
            }),
        ),
        (
            ReviewOrderReason::FollowsDependency {
                relation_kind: ReviewRelationKind::SymbolDefUse,
                node_id: ReviewNodeId::File { file_id: "file-runtime".to_owned() },
            },
            serde_json::json!({
                "kind": "followsDependency",
                "relationKind": "symbolDefUse",
                "nodeId": { "kind": "file", "fileId": "file-runtime" },
            }),
        ),
        (
            ReviewOrderReason::CycleBroken {
                relation_kind: ReviewRelationKind::ModuleImport,
                node_id: ReviewNodeId::File { file_id: "file-logo".to_owned() },
            },
            serde_json::json!({
                "kind": "cycleBroken",
                "relationKind": "moduleImport",
                "nodeId": { "kind": "file", "fileId": "file-logo" },
            }),
        ),
    ];
    assert_eq!(reasons.len(), 5);
    assert_wire_matrix(&reasons);

    let cohesions = [
        (
            ReviewStackCohesion::RelationComponent { relation_count: 7 },
            serde_json::json!({ "kind": "relationComponent", "relationCount": 7 }),
        ),
        (
            ReviewStackCohesion::PathAffinity { shared_prefix: "src".to_owned() },
            serde_json::json!({ "kind": "pathAffinity", "sharedPrefix": "src" }),
        ),
        (ReviewStackCohesion::Unrelated, serde_json::json!({ "kind": "unrelated" })),
    ];
    assert_eq!(cohesions.len(), 3);
    assert_wire_matrix(&cohesions);

    let signal_values = [
        (
            ReviewSignalValue::Available { raw_value: 4 },
            serde_json::json!({ "kind": "available", "rawValue": 4 }),
        ),
        (ReviewSignalValue::Unavailable, serde_json::json!({ "kind": "unavailable" })),
    ];
    assert_eq!(signal_values.len(), 2);
    assert_wire_matrix(&signal_values);
}

#[test]
fn review_order_rules_round_trip_and_reject_every_broken_table() {
    let defaults = ReviewOrderRules::default();
    assert_eq!(defaults.version, REVIEW_ORDER_RULE_TABLE_VERSION);
    assert_eq!(defaults.global.relation_weights.len(), REVIEW_RELATION_KIND_COUNT);
    assert_eq!(defaults.global.signal_weights.len(), REVIEW_SIGNAL_COUNT);
    defaults.validated().expect("default review order rules are valid");

    let encoded = serde_json::to_value(&defaults).expect("serialize review order rules");
    assert_eq!(encoded["version"], REVIEW_ORDER_RULE_TABLE_VERSION);
    assert_eq!(encoded["global"]["relationWeights"][0]["kind"], "symbolDefUse");
    assert_eq!(encoded["global"]["signalWeights"][0]["signal"], "definesChangedSymbol");
    assert_eq!(encoded["global"]["primaryScoreFloor"], defaults.global.primary_score_floor);
    assert_eq!(encoded["overrides"], serde_json::json!([]));
    let decoded =
        serde_json::from_value::<ReviewOrderRules>(encoded).expect("decode review order rules");
    assert_eq!(decoded, defaults);

    let mut overridden = ReviewOrderRules::default();
    overridden.overrides.push(ReviewOrderRuleOverride {
        repository_remote_id: "github:owner/repo".to_owned(),
        table: ReviewOrderRuleTable { primary_score_floor: 40, ..ReviewOrderRuleTable::default() },
    });
    overridden.validated().expect("an override table replaces the global table");
    assert_eq!(overridden.resolve("github:owner/repo").0.primary_score_floor, 40);
    assert_eq!(overridden.resolve("github:owner/other").0, &overridden.global);

    let wrong_version = ReviewOrderRules {
        version: REVIEW_ORDER_RULE_TABLE_VERSION + 1,
        ..ReviewOrderRules::default()
    };
    let mut reversed_relations = ReviewOrderRules::default();
    reversed_relations.global.relation_weights.reverse();
    let mut unbounded_relation = ReviewOrderRules::default();
    unbounded_relation.global.relation_weights[0].weight = 0;
    let mut reversed_signals = ReviewOrderRules::default();
    reversed_signals.global.signal_weights.reverse();
    let mut reversed_sign = ReviewOrderRules::default();
    reversed_sign.global.signal_weights[REVIEW_SIGNAL_COUNT - 1].weight = 5;
    let mut unordered_floors = ReviewOrderRules::default();
    unordered_floors.global.primary_score_floor = unordered_floors.global.secondary_score_floor;
    let mut inverted_stack_bounds = ReviewOrderRules::default();
    inverted_stack_bounds.global.minimum_stack_files =
        inverted_stack_bounds.global.maximum_stack_files + 1;
    let mut no_fanout = ReviewOrderRules::default();
    no_fanout.global.maximum_symbol_fanout = 0;
    let mut escaping_glob = ReviewOrderRules::default();
    escaping_glob.global.derivations.push(ReviewDerivationRule {
        kind: ReviewRelationKind::GeneratedFrom,
        source_glob: "../escape/*.rs".to_owned(),
        derived_glob: "generated/*.rs".to_owned(),
    });
    let repeated_override = ReviewOrderRules {
        overrides: vec![
            ReviewOrderRuleOverride {
                repository_remote_id: "github:owner/repo".to_owned(),
                table: ReviewOrderRuleTable::default(),
            },
            ReviewOrderRuleOverride {
                repository_remote_id: "github:owner/repo".to_owned(),
                table: ReviewOrderRuleTable::default(),
            },
        ],
        ..ReviewOrderRules::default()
    };
    let mut nameless_override = ReviewOrderRules::default();
    nameless_override.overrides.push(ReviewOrderRuleOverride {
        repository_remote_id: String::new(),
        table: ReviewOrderRuleTable::default(),
    });
    let mut broken_override_table = ReviewOrderRules::default();
    broken_override_table.overrides.push(ReviewOrderRuleOverride {
        repository_remote_id: "github:owner/repo".to_owned(),
        table: ReviewOrderRuleTable { maximum_symbol_fanout: 0, ..ReviewOrderRuleTable::default() },
    });

    let broken = [
        wrong_version,
        reversed_relations,
        unbounded_relation,
        reversed_signals,
        reversed_sign,
        unordered_floors,
        inverted_stack_bounds,
        no_fanout,
        escaping_glob,
        repeated_override,
        nameless_override,
        broken_override_table,
    ];
    const MINIMUM_BROKEN_RULE_TABLES: usize = 12;
    assert!(
        broken.len() >= MINIMUM_BROKEN_RULE_TABLES,
        "rule table regression fixture unexpectedly small: {}",
        broken.len()
    );
    let rejections: BTreeSet<String> = broken
        .iter()
        .map(|rules| rules.validated().expect_err("a broken rule table is rejected").to_string())
        .collect();
    assert_eq!(
        rejections.len(),
        broken.len(),
        "each broken rule table must produce its own source-scoped rejection message"
    );
}

#[test]
fn review_order_rejects_minimum_signed_penalty_weight_without_panicking() {
    let mut rules = ReviewOrderRules::default();
    let penalty = rules
        .global
        .signal_weights
        .iter_mut()
        .find(|entry| entry.signal == ReviewSignal::GeneratedOrLockfile)
        .expect("default table includes generated-file penalty");
    assert!(penalty.signal.accepts_weight(-MAX_REVIEW_SIGNAL_WEIGHT_MAGNITUDE));
    assert!(!penalty.signal.accepts_weight(i64::MIN));
    penalty.weight = i64::MIN;

    let error = rules.validated().expect_err("minimum signed penalty weight is out of range");
    assert!(matches!(
        error,
        Error::ReviewOrderRules {
            table_source: ReviewOrderRuleSource::Global,
            reason: ReviewOrderRulesRejection::SignalWeightOutOfRange { signal, weight },
        } if signal == ReviewSignal::GeneratedOrLockfile.name() && weight == i64::MIN
    ));
}
