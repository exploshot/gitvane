use std::collections::BTreeSet;

use shared_errors::{Error, ReviewOrderRuleSource, ReviewOrderRulesRejection};
use shared_types::provider::ProviderKind;
use shared_types::{
    DiffSide, MAX_REVIEW_PATH_BYTES, MAX_REVIEW_SIGNAL_WEIGHT_MAGNITUDE,
    REVIEW_ANALYSIS_SCHEMA_VERSION, REVIEW_ORDER_RULE_TABLE_VERSION, REVIEW_RELATION_KIND_COUNT,
    REVIEW_SIGNAL_COUNT, ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisPageValidator,
    ReviewAnalysisScope, ReviewBranch, ReviewChangeKind, ReviewDerivationRule, ReviewFile,
    ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewInventoryTruncationReason, ReviewNoTextualChangeReason, ReviewNodeId, ReviewNodeRanking,
    ReviewOrderReason, ReviewOrderRuleOverride, ReviewOrderRuleTable, ReviewOrderRules,
    ReviewPriority, ReviewRelation, ReviewRelationEvidence, ReviewRelationKind, ReviewRole,
    ReviewSection, ReviewSectionTree, ReviewSignal, ReviewStack, ReviewStackCohesion,
    ReviewStackTree, ReviewTree,
};

const BASE_OID: &str = "1111111111111111111111111111111111111111";
const HEAD_OID: &str = "2222222222222222222222222222222222222222";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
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
    shared_types::review_order::ReviewNodeRanking {
        role: shared_types::review_order::ReviewRole::Isolated,
        order_rank,
        order_reason: shared_types::review_order::ReviewOrderReason::NoRelationEvidence,
        score: 0,
        score_breakdown: shared_types::review_order::ReviewOrderRuleTable::default()
            .signal_weights
            .iter()
            .map(|entry| shared_types::review_order::ReviewScoreComponent {
                signal: entry.signal,
                value: shared_types::review_order::ReviewSignalValue::Unavailable,
                weight: entry.weight,
                contribution: 0,
            })
            .collect(),
    }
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
    let manifest = value.manifest(&inventory(), "test-generation").expect("two-stack manifest");
    let pages = value
        .pages("test-generation")
        .collect::<shared_errors::Result<Vec<_>>>()
        .expect("two-stack pages");
    assert_eq!(pages.len(), 2);
    let mut validator = ReviewAnalysisPageValidator::new(&manifest).expect("manifest validates");
    validator.accept(&pages[0]).expect("first page accepts forward relation");
    validator.accept(&pages[1]).expect("second page resolves target");
    validator.finish().expect("complete inventory resolves relation");

    let mut duplicate_path = pages.clone();
    duplicate_path[1].files[0].path = duplicate_path[0].files[0].path.clone();
    let mut validator = ReviewAnalysisPageValidator::new(&manifest).expect("manifest validates");
    validator.accept(&duplicate_path[0]).expect("first page accepts");
    assert!(validator.accept(&duplicate_path[1]).is_err());

    let mut unknown_target = pages;
    unknown_target[0].relations[0].to_node_id =
        ReviewNodeId::File { file_id: "file-absent".to_owned() };
    let mut validator = ReviewAnalysisPageValidator::new(&manifest).expect("manifest validates");
    for page in &unknown_target {
        validator.accept(page).expect("page shape accepts deferred target");
    }
    assert!(validator.finish().is_err());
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
fn validation_rejects_untrusted_anchor_scope_and_false_line_coverage() {
    let mut wrong_head = analysis();
    let section_tree = wrong_head.files[0].section_tree.as_mut().expect("section tree fixture");
    section_tree.sections[0].changed_line_ranges[0].head_oid = BASE_OID.to_owned();
    assert!(wrong_head.validated_against(&inventory()).is_err());

    let mut false_coverage = analysis();
    false_coverage.files[1].section_tree = false_coverage.files[0].section_tree.clone();
    assert!(false_coverage.validated_against(&inventory()).is_err());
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
