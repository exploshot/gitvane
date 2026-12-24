use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::PrInboxStateScope;
use shared_types::{
    DiffSide, REVIEW_ANALYSIS_SCHEMA_VERSION, REVIEW_ORDER_RULE_TABLE_VERSION, ReviewAnalysis,
    ReviewAnalysisInventory, ReviewAnalysisManifest, ReviewAnalysisPage, ReviewAnalysisScope,
    ReviewAnchor, ReviewBranch, ReviewChangeKind, ReviewFile, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewLineUnavailableReason, ReviewNodeId,
    ReviewNodeRanking, ReviewOrderRuleTable, ReviewPriority, ReviewRelation,
    ReviewRelationEvidence, ReviewRelationKind, ReviewRole, ReviewSection, ReviewSectionTree,
    ReviewStack, ReviewStackCohesion, ReviewStackTree, ReviewTree, SetReviewNodeExpandedRequest,
};
use store::{
    CommitOid, HeadReconciliation, ProviderRepositoryRecord, PullRequestInboxBucket,
    PullRequestInboxObservation, PullRequestInboxPageOutcome, PullRequestInboxSweep,
    PullRequestObservation, PullRequestRecord, PullRequestState, RecordId,
    RepositoryProviderLinkOutcome, RepositoryRecord, ReviewComparisonCapture,
    ReviewPublicationBaseline, ReviewPublicationSelector, SqlStore,
};

use crate::sql_support::{
    BASE_TIMESTAMP, open_store, provider_repository, pull_request, scratch, seed_chain, seeded_oid,
};

type Result<T> = std::result::Result<T, shared_errors::Error>;

async fn get_review_analysis(
    store: &SqlStore,
    scope: &ReviewAnalysisScope,
) -> Result<Option<ReviewAnalysis>> {
    let Some(manifest) = store.get_review_analysis_manifest(scope.clone()).await? else {
        return Ok(None);
    };
    let mut pages = Vec::new();
    for ordinal in 0..manifest.stack_ids.len() {
        let ordinal = u32::try_from(ordinal).expect("page ordinal fits");
        pages.push(store.get_review_analysis_page(scope.clone(), ordinal).await?.ok_or_else(
            || shared_errors::Error::Validation {
                reason: "review analysis page is missing".to_owned(),
            },
        )?);
    }
    let mut validator = shared_types::ReviewAnalysisPageValidator::new(&manifest)?;
    let mut stacks = Vec::with_capacity(pages.len());
    let mut files_by_id = std::collections::BTreeMap::new();
    let mut trees_by_stack = std::collections::BTreeMap::new();
    let mut relations = Vec::new();
    for page in pages {
        validator.accept(&page)?;
        stacks.push(page.stack);
        for file in page.files {
            files_by_id.insert(file.id.clone(), file);
        }
        trees_by_stack.insert(page.file_tree.stack_id.clone(), page.file_tree);
        relations.extend(page.relations);
    }
    validator.finish()?;
    let mut files = Vec::with_capacity(manifest.file_ids.len());
    for file_id in &manifest.file_ids {
        files.push(files_by_id.remove(file_id).ok_or_else(|| {
            shared_errors::Error::Validation {
                reason: "review analysis manifest file order is invalid".to_owned(),
            }
        })?);
    }
    let mut file_tree = Vec::with_capacity(manifest.file_tree_stack_ids.len());
    for stack_id in &manifest.file_tree_stack_ids {
        file_tree.push(trees_by_stack.remove(stack_id).ok_or_else(|| {
            shared_errors::Error::Validation {
                reason: "review analysis manifest tree order is invalid".to_owned(),
            }
        })?);
    }
    relations.sort_by(|left, right| {
        (&left.from_node_id, &left.to_node_id, left.kind).cmp(&(
            &right.from_node_id,
            &right.to_node_id,
            right.kind,
        ))
    });
    Ok(Some(ReviewAnalysis {
        schema_version: manifest.schema_version,
        scope: manifest.scope,
        intent: manifest.intent,
        summary: manifest.summary,
        confidence: manifest.confidence,
        stacks,
        files,
        file_tree,
        order_rule_version: manifest.order_rule_version,
        order_rule_digest: manifest.order_rule_digest,
        relations,
        relations_truncated: manifest.relations_truncated,
    }))
}

async fn save_review_analysis(
    store: &SqlStore,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<()> {
    let baseline =
        store.snapshot_review_publication(publication_selector_for(&analysis.scope)).await?;
    store
        .publish_review_analysis(
            baseline,
            analysis.clone(),
            inventory.clone(),
            capture.clone(),
            saved_at,
        )
        .await
}

async fn snapshot_review_publication(
    store: &SqlStore,
    selector: &ReviewPublicationSelector,
) -> Result<ReviewPublicationBaseline> {
    store.snapshot_review_publication(selector.clone()).await
}
async fn publish_review_analysis(
    store: &SqlStore,
    baseline: &ReviewPublicationBaseline,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<()> {
    store
        .publish_review_analysis(
            baseline.clone(),
            analysis.clone(),
            inventory.clone(),
            capture.clone(),
            saved_at,
        )
        .await
}
async fn begin_review_analysis_publication(
    store: &SqlStore,
    baseline: &ReviewPublicationBaseline,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<ReviewAnalysisManifest> {
    store
        .begin_review_analysis_publication(
            baseline.clone(),
            analysis.clone(),
            inventory.clone(),
            capture.clone(),
            saved_at,
        )
        .await
}
async fn publish_review_analysis_stack(
    store: &SqlStore,
    scope: &ReviewAnalysisScope,
    page: &ReviewAnalysisPage,
) -> Result<ReviewAnalysisManifest> {
    store.publish_review_analysis_stacks(scope.clone(), vec![page.clone()]).await
}
async fn complete_review_analysis_publication(
    store: &SqlStore,
    scope: &ReviewAnalysisScope,
    generation: &str,
    capture: &ReviewComparisonCapture,
    expected_link: Option<&store::RepositoryProviderLinkRecord>,
) -> Result<()> {
    store
        .complete_review_analysis_publication(
            scope.clone(),
            generation.to_owned(),
            capture.clone(),
            expected_link.cloned(),
        )
        .await
}
async fn get_review_analysis_manifest(
    store: &SqlStore,
    scope: &ReviewAnalysisScope,
) -> Result<Option<ReviewAnalysisManifest>> {
    store.get_review_analysis_manifest(scope.clone()).await
}
async fn get_review_analysis_page(
    store: &SqlStore,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<ReviewAnalysisPage>> {
    store.get_review_analysis_page(scope.clone(), ordinal).await
}
async fn current_review_analysis_scope(
    store: &SqlStore,
    selector: &ReviewPublicationSelector,
) -> Result<Option<ReviewAnalysisScope>> {
    store.current_review_analysis_scope(selector.clone()).await
}
async fn load_review_node_expansions(
    store: &SqlStore,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<Vec<ReviewNodeId>>> {
    store.load_review_node_expansions(scope.clone(), ordinal).await
}
async fn set_review_node_expanded(
    store: &SqlStore,
    request: &SetReviewNodeExpandedRequest,
) -> Result<()> {
    store.set_review_node_expanded(request.clone()).await
}
async fn upsert_pull_request(
    store: &SqlStore,
    record: &PullRequestRecord,
) -> Result<HeadReconciliation> {
    store.upsert_pull_request(record.clone()).await
}
async fn advance_pull_request_head(
    store: &SqlStore,
    id: &RecordId,
    head: &CommitOid,
    observed_at: i64,
) -> Result<HeadReconciliation> {
    store.advance_pull_request_head(id.clone(), head.clone(), observed_at).await
}
async fn begin_pull_request_inbox_sweep(
    store: &SqlStore,
    account_id: &RecordId,
    bucket: PullRequestInboxBucket,
    started_at: i64,
) -> Result<PullRequestInboxSweep> {
    store
        .begin_pull_request_inbox_sweep(
            account_id.clone(),
            bucket,
            PrInboxStateScope::Open,
            started_at,
        )
        .await
}
async fn apply_pull_request_inbox_page(
    store: &SqlStore,
    sweep: &PullRequestInboxSweep,
    items: &[PullRequestInboxObservation],
    observed_at: i64,
) -> Result<PullRequestInboxPageOutcome> {
    store.apply_pull_request_inbox_page(sweep.clone(), items.to_vec(), observed_at).await
}
async fn persist_repository_provider_link(
    store: &SqlStore,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
) -> Result<RepositoryProviderLinkOutcome> {
    store
        .persist_repository_provider_link(
            repository.clone(),
            provider_repository.clone(),
            updated_at,
        )
        .await
}
async fn relink_repository_provider_link(
    store: &SqlStore,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
) -> Result<RepositoryProviderLinkOutcome> {
    store
        .relink_repository_provider_link(
            repository.clone(),
            provider_repository.clone(),
            updated_at,
        )
        .await
}

const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

pub(super) fn scope() -> ReviewAnalysisScope {
    ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: crate::sql_support::seeded_id("c3").as_str().to_string(),
        provider_repository_id: crate::sql_support::seeded_id("d4").as_str().to_string(),
        pull_request_id: crate::sql_support::seeded_id("e5").as_str().to_string(),
        base_oid: seeded_oid("a1").as_str().to_string(),
        head_oid: seeded_oid("b2").as_str().to_string(),
    }
}

pub(super) fn inventory() -> ReviewAnalysisInventory {
    ReviewAnalysisInventory {
        scope: scope(),
        completeness: ReviewInventoryCompleteness::Complete,
        files: vec![ReviewInventoryFile {
            id: "file-unavailable".to_string(),
            path: "src/unavailable.rs".to_string(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::ProviderTooLarge,
            },
        }],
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

pub(super) fn analysis() -> ReviewAnalysis {
    ReviewAnalysis {
        schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION.to_string(),
        order_rule_version: REVIEW_ORDER_RULE_TABLE_VERSION,
        order_rule_digest: ReviewOrderRuleTable::default().digest(),
        scope: scope(),
        intent: "Review unavailable provider file".to_string(),
        summary: "The complete inventory retains unavailable line evidence.".to_string(),
        confidence: Some(0.5),
        relations: Vec::new(),
        relations_truncated: false,
        stacks: vec![ReviewStack {
            id: "unavailable-stack".to_string(),
            title: "Unavailable".to_string(),
            explanation: "The provider did not expose line coverage.".to_string(),
            cohesion: ReviewStackCohesion::PathAffinity { shared_prefix: "src".to_string() },
            file_ids: vec!["file-unavailable".to_string()],
        }],
        files: vec![ReviewFile {
            id: "file-unavailable".to_string(),
            path: "src/unavailable.rs".to_string(),
            previous_path: None,
            review_priority: ReviewPriority::Skim,
            change_kind: ReviewChangeKind::Runtime,
            explanation: "Keep the file visible without synthetic anchors.".to_string(),
            ranking: ranking(0),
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

pub(super) fn large_analysis_and_inventory_for(
    file_count: usize,
    stack_count: usize,
) -> (ReviewAnalysis, ReviewAnalysisInventory) {
    let template = analysis();
    let file_template = template.files[0].clone();
    let stack_template = template.stacks[0].clone();
    let mut analysis = template;
    analysis.files.clear();
    analysis.stacks.clear();
    analysis.file_tree.clear();
    let mut inventory = inventory();
    inventory.files.clear();
    for stack_index in 0..stack_count {
        let stack_id = format!("stack-{stack_index:04}");
        let mut stack = stack_template.clone();
        stack.id = stack_id.clone();
        stack.file_ids.clear();
        let start = stack_index * file_count / stack_count;
        let end = (stack_index + 1) * file_count / stack_count;
        for file_index in start..end {
            let id = format!("file-{file_index:04}");
            let path = format!("src/file-{file_index:04}.rs");
            let mut file = file_template.clone();
            file.id = id.clone();
            file.path = path.clone();
            file.ranking = ranking(u32::try_from(file_index - start).expect("rank fits"));
            stack.file_ids.push(id.clone());
            inventory.files.push(ReviewInventoryFile {
                id,
                path,
                previous_path: None,
                line_coverage: file.line_coverage,
            });
            analysis.files.push(file);
        }
        assert!(stack.file_ids.len() > 1);
        let root = stack.file_ids[0].clone();
        let branches = stack
            .file_ids
            .iter()
            .skip(1)
            .enumerate()
            .map(|(order, child_id)| ReviewBranch {
                parent_id: root.clone(),
                child_id: child_id.clone(),
                order: u32::try_from(order).expect("branch order fits"),
                explanation: "Related change".to_owned(),
            })
            .collect();
        analysis.file_tree.push(ReviewStackTree { stack_id, tree: ReviewTree { branches } });
        analysis.stacks.push(stack);
    }
    (analysis, inventory)
}

fn section_inventory() -> ReviewAnalysisInventory {
    ReviewAnalysisInventory {
        scope: scope(),
        completeness: ReviewInventoryCompleteness::Complete,
        files: vec![ReviewInventoryFile {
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
        order_rule_version: REVIEW_ORDER_RULE_TABLE_VERSION,
        order_rule_digest: ReviewOrderRuleTable::default().digest(),
        scope: scope(),
        intent: "Review section expansion".to_string(),
        summary: "The section has a complete anchor.".to_string(),
        confidence: None,
        relations: Vec::new(),
        relations_truncated: false,
        stacks: vec![ReviewStack {
            id: "section-stack".to_string(),
            title: "Section".to_string(),
            explanation: "One complete file.".to_string(),
            cohesion: ReviewStackCohesion::PathAffinity { shared_prefix: "src".to_string() },
            file_ids: vec!["file-section".to_string()],
        }],
        files: vec![ReviewFile {
            id: "file-section".to_string(),
            path: "src/section.rs".to_string(),
            previous_path: None,
            review_priority: ReviewPriority::Primary,
            change_kind: ReviewChangeKind::Runtime,
            explanation: "Complete source evidence.".to_string(),
            ranking: ranking(0),
            line_coverage: ReviewFileLineCoverage::Complete,
            section_tree: Some(ReviewSectionTree {
                sections: vec![ReviewSection {
                    content_anchor: "a".repeat(64),
                    id: "section-main".to_string(),
                    title: "Main".to_string(),
                    review_priority: ReviewPriority::Primary,
                    change_kind: ReviewChangeKind::Runtime,
                    explanation: "Anchor range.".to_string(),
                    ranking: ranking(0),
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

fn related_analysis() -> ReviewAnalysis {
    let mut value = section_analysis();
    value.relations = vec![ReviewRelation {
        from_node_id: ReviewNodeId::File { file_id: "file-section".to_string() },
        to_node_id: ReviewNodeId::Section {
            file_id: "file-section".to_string(),
            section_id: "section-main".to_string(),
        },
        kind: ReviewRelationKind::SiblingPath,
        weight: 3,
        evidence: ReviewRelationEvidence::PathAffinity { shared_prefix: "src".to_string() },
    }];
    value
}

pub(super) fn capture(target_ref: &str) -> ReviewComparisonCapture {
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

fn publication_selector_for(scope: &ReviewAnalysisScope) -> ReviewPublicationSelector {
    ReviewPublicationSelector {
        provider_account_id: scope.provider_account_id.clone(),
        provider_repository_id: scope.provider_repository_id.clone(),
        pull_request_id: scope.pull_request_id.clone(),
    }
}

fn publication_selector() -> ReviewPublicationSelector {
    publication_selector_for(&scope())
}

#[tokio::test]
async fn staged_stack_publication_exposes_chunks_only_after_completion() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    let mut closed = pull_request(&seeded_oid("b2"));
    closed.state = PullRequestState::Closed;
    closed.fetched_at = BASE_TIMESTAMP + 1;
    upsert_pull_request(&store, &closed).await.expect("pull request closed");
    let (analysis, inventory) = large_analysis_and_inventory_for(4, 2);
    let baseline = snapshot_review_publication(&store, &publication_selector())
        .await
        .expect("publication baseline");
    let manifest = begin_review_analysis_publication(
        &store,
        &baseline,
        &analysis,
        &inventory,
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .await
    .expect("begin publication");
    assert_eq!(manifest.pending_stack_ids.len(), 2);
    assert!(!manifest.complete);
    assert!(
        get_review_analysis_page(&store, &scope(), 0)
            .await
            .expect("unpublished first page")
            .is_none()
    );
    let pages = analysis
        .pages(&manifest.generation)
        .collect::<std::result::Result<Vec<_>, _>>()
        .expect("validated pages");
    let first = publish_review_analysis_stack(&store, &scope(), &pages[0])
        .await
        .expect("first stack committed");
    assert_eq!(first.pending_stack_ids.len(), 1);
    assert!(!first.complete);
    assert!(
        get_review_analysis_page(&store, &scope(), 0)
            .await
            .expect("first staged page remains hidden")
            .is_none()
    );
    assert!(
        get_review_analysis_page(&store, &scope(), 1)
            .await
            .expect("second stack pending")
            .is_none()
    );
    let mut torn = pages[1].clone();
    torn.files.pop();
    assert!(publish_review_analysis_stack(&store, &scope(), &torn).await.is_err());
    assert!(
        get_review_analysis_manifest(&store, &scope())
            .await
            .expect("staged manifest remains hidden")
            .is_none()
    );
    assert!(
        get_review_analysis_page(&store, &scope(), 1)
            .await
            .expect("refused stack remains pending")
            .is_none()
    );
    let second = publish_review_analysis_stack(&store, &scope(), &pages[1])
        .await
        .expect("second stack committed");
    assert!(second.pending_stack_ids.is_empty());
    assert!(!second.complete);
    assert!(
        get_review_analysis_page(&store, &scope(), 1)
            .await
            .expect("second staged page remains hidden")
            .is_none()
    );
    complete_review_analysis_publication(
        &store,
        &scope(),
        &manifest.generation,
        &capture("main"),
        None,
    )
    .await
    .expect("complete publication");
    assert_eq!(
        get_review_analysis_page(&store, &scope(), 0).await.expect("page after completion"),
        Some(pages[0].clone())
    );
    assert!(
        get_review_analysis_manifest(&store, &scope())
            .await
            .expect("complete manifest readable")
            .expect("complete manifest exists")
            .complete
    );
}

#[tokio::test]
async fn multi_page_stack_batches_refuse_duplicates_and_roll_back_whole() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    let (analysis, inventory) = large_analysis_and_inventory_for(6, 3);
    let baseline = snapshot_review_publication(&store, &publication_selector())
        .await
        .expect("publication baseline");
    let manifest = begin_review_analysis_publication(
        &store,
        &baseline,
        &analysis,
        &inventory,
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .await
    .expect("begin publication");
    let pages = analysis
        .pages(&manifest.generation)
        .collect::<std::result::Result<Vec<_>, _>>()
        .expect("validated pages");
    assert_eq!(pages.len(), manifest.pending_stack_ids.len());
    assert_eq!(manifest.pending_stack_ids.len(), 3);
    let mut torn = pages[1].clone();
    torn.files.pop();
    store
        .publish_review_analysis_stacks(scope(), vec![pages[0].clone(), torn])
        .await
        .expect_err("a torn page refuses the whole batch");
    let both = store
        .publish_review_analysis_stacks(scope(), vec![pages[0].clone(), pages[1].clone()])
        .await
        .expect("first two pages commit after the rolled back batch");
    assert_eq!(both.pending_stack_ids, vec![pages[2].stack.id.clone()]);
    store
        .publish_review_analysis_stacks(scope(), vec![pages[0].clone()])
        .await
        .expect_err("a committed page is not accepted twice");
    store
        .publish_review_analysis_stacks(scope(), vec![pages[2].clone(), pages[2].clone()])
        .await
        .expect_err("a duplicate inside one batch refuses the whole batch");
    let last = store
        .publish_review_analysis_stacks(scope(), vec![pages[2].clone()])
        .await
        .expect("last page commits after the rolled back duplicate batch");
    assert!(last.pending_stack_ids.is_empty());
    complete_review_analysis_publication(
        &store,
        &scope(),
        &manifest.generation,
        &capture("main"),
        None,
    )
    .await
    .expect("complete publication");
    for (ordinal, page) in pages.iter().enumerate() {
        let ordinal = u32::try_from(ordinal).expect("ordinal fits");
        assert_eq!(
            get_review_analysis_page(&store, &scope(), ordinal).await.expect("page readable"),
            Some(page.clone())
        );
    }
}

#[tokio::test]
async fn completion_refuses_a_relinked_repository_after_staging() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    let link = persist_repository_provider_link(
        &store,
        &crate::sql_support::repository(),
        &crate::sql_support::provider_repository(),
        BASE_TIMESTAMP,
    )
    .await
    .expect("original link stored");
    let store::RepositoryProviderLinkOutcome::Linked(expected_link) = link else {
        panic!("original repository must be linked");
    };
    let analysis = analysis();
    let baseline = snapshot_review_publication(&store, &publication_selector())
        .await
        .expect("publication baseline");
    let manifest = begin_review_analysis_publication(
        &store,
        &baseline,
        &analysis,
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .await
    .expect("begin publication");
    for page in analysis.pages(&manifest.generation) {
        publish_review_analysis_stack(&store, &scope(), &page.expect("analysis page"))
            .await
            .expect("page staged");
    }
    let mut replacement = crate::sql_support::repository();
    replacement.id = store::RecordId::generate().expect("replacement id");
    replacement.canonical_git_dir =
        store::LocalDirectoryPath::parse("/workspace/replacement/.git").expect("replacement path");
    let relinked = relink_repository_provider_link(
        &store,
        &replacement,
        &crate::sql_support::provider_repository(),
        BASE_TIMESTAMP + 1,
    )
    .await
    .expect("replacement link stored");
    let store::RepositoryProviderLinkOutcome::Linked(current_link) = relinked else {
        panic!("replacement repository must be linked");
    };

    let refused = complete_review_analysis_publication(
        &store,
        &scope(),
        &manifest.generation,
        &capture("main"),
        Some(&expected_link),
    )
    .await;

    assert!(matches!(
        refused,
        Err(shared_errors::Error::ReviewRepository {
            reason: shared_errors::ReviewRepositoryRejection::IdentityMismatch
        })
    ));
    assert!(
        get_review_analysis_manifest(&store, &scope())
            .await
            .expect("unpublished manifest lookup")
            .is_none()
    );
    complete_review_analysis_publication(
        &store,
        &scope(),
        &manifest.generation,
        &capture("main"),
        Some(&current_link),
    )
    .await
    .expect("current link completes publication");
    assert!(
        get_review_analysis_manifest(&store, &scope())
            .await
            .expect("published manifest lookup")
            .expect("published manifest")
            .complete
    );
}

#[tokio::test]
async fn publication_rejects_stale_target_ref_tip_and_effective_base() {
    for field in ["ref", "tip", "base"] {
        let directory = scratch();
        let store = open_store(directory.path());
        let head = seeded_oid("b2");
        seed_chain(&store, &head).await;
        let stale = snapshot_review_publication(&store, &publication_selector())
            .await
            .expect("stale baseline");
        let mut winner_scope = scope();
        let mut winner_capture = capture("main");
        match field {
            "ref" => winner_capture.target_ref = "release".to_string(),
            "tip" => winner_capture.target_tip_oid = seeded_oid("d4").as_str().to_string(),
            "base" => {
                winner_scope.base_oid = seeded_oid("d4").as_str().to_string();
                winner_capture.effective_base_oid = winner_scope.base_oid.clone();
                winner_capture.target_tip_oid = seeded_oid("d4").as_str().to_string();
                winner_capture.head_oid = winner_scope.head_oid.clone();
            }
            _ => unreachable!(),
        }
        let winner = snapshot_review_publication(&store, &publication_selector())
            .await
            .expect("winner baseline");
        publish_review_analysis(
            &store,
            &winner,
            &analysis_for(&winner_scope),
            &inventory_for(&winner_scope),
            &winner_capture,
            BASE_TIMESTAMP + 1,
        )
        .await
        .expect("winner capture publishes");
        assert!(
            publish_review_analysis(
                &store,
                &stale,
                &analysis(),
                &inventory(),
                &capture("main"),
                BASE_TIMESTAMP + 2,
            )
            .await
            .is_err()
        );
    }
}

#[tokio::test]
async fn inbox_close_with_same_head_keeps_current_analysis_and_override() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    save_review_analysis(&store, &analysis(), &inventory(), &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("analysis saved");
    set_review_node_expanded(
        &store,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .await
    .expect("expansion saved");
    let account_id = crate::sql_support::seeded_id("c3");
    let sweep = begin_pull_request_inbox_sweep(
        &store,
        &account_id,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + 1,
    )
    .await
    .expect("inbox sweep begun");
    apply_pull_request_inbox_page(
        &store,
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
                facts: Default::default(),

                display: Default::default(),
            },
        }],
        BASE_TIMESTAMP + 2,
    )
    .await
    .expect("inbox page applied");
    assert_eq!(
        get_review_analysis(&store, &scope()).await.expect("closed lookup"),
        Some(analysis())
    );
    assert_eq!(
        current_review_analysis_scope(&store, &publication_selector())
            .await
            .expect("closed scope lookup"),
        Some(scope())
    );
    let expanded = load_review_node_expansions(&store, &scope(), 0)
        .await
        .expect("closed expansion lookup")
        .expect("closed analysis exists");
    assert_eq!(expanded.len(), 1);
    assert!(expanded.contains(&ReviewNodeId::File { file_id: "file-unavailable".to_string() }));
}

#[tokio::test]
async fn file_and_section_expansions_reopen_delete_and_reject_stale_scope() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    save_review_analysis(
        &store,
        &section_analysis(),
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .await
    .expect("section analysis saved");
    for node_id in [
        ReviewNodeId::File { file_id: "file-section".to_string() },
        ReviewNodeId::Section {
            file_id: "file-section".to_string(),
            section_id: "section-main".to_string(),
        },
    ] {
        set_review_node_expanded(
            &store,
            &SetReviewNodeExpandedRequest { scope: scope(), node_id, expanded: true },
        )
        .await
        .expect("expansion saved");
    }
    store.close().await.expect("store closed");
    let store = open_store(directory.path());
    assert_eq!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("reopened expansion load")
            .expect("reopened current expansions")
            .len(),
        2
    );
    set_review_node_expanded(
        &store,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-section".to_string() },
            expanded: false,
        },
    )
    .await
    .expect("file expansion removed");
    assert_eq!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("expansion load after removal")
            .expect("current section expansion")
            .len(),
        1
    );
    advance_pull_request_head(
        &store,
        &crate::sql_support::seeded_id("e5"),
        &seeded_oid("c3"),
        BASE_TIMESTAMP + 1,
    )
    .await
    .expect("head advanced");
    assert!(load_review_node_expansions(&store, &scope(), 0).await.is_err());
}

#[tokio::test]
async fn v2_analysis_round_trips_relations_cohesion_ranking_and_order_rule_digest() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    let saved = related_analysis();
    assert!(!saved.relations.is_empty(), "fixture must exercise a non-empty relation list");
    assert_eq!(saved.files[0].ranking.role, ReviewRole::Isolated);
    assert_eq!(
        saved.files[0].section_tree.as_ref().expect("section tree present").sections[0]
            .ranking
            .role,
        ReviewRole::Isolated
    );
    save_review_analysis(&store, &saved, &section_inventory(), &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("v2 analysis saved");
    let loaded = get_review_analysis(&store, &scope())
        .await
        .expect("v2 analysis decoded")
        .expect("v2 analysis present");
    assert_eq!(loaded, saved, "every v2 field must round-trip through the SQL store unchanged");
    assert_eq!(loaded.order_rule_digest, ReviewOrderRuleTable::default().digest());
    assert_eq!(loaded.relations, saved.relations);
    assert_eq!(
        loaded.stacks[0].cohesion,
        ReviewStackCohesion::PathAffinity { shared_prefix: "src".to_string() }
    );
    assert_eq!(loaded.files[0].ranking, saved.files[0].ranking);
    assert_eq!(
        loaded.files[0].section_tree.as_ref().expect("section tree present").sections[0].ranking,
        ranking(0)
    );
}

#[tokio::test]
async fn v5_analysis_is_absent_and_rebuilt_in_the_same_row() {
    use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, REVIEW_ANALYSES, RecordKey, WriteSet};

    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    let current = analysis();
    save_review_analysis(&store, &current, &inventory(), &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("save current analysis");
    assert!(get_review_analysis(&store, &scope()).await.expect("read current").is_some());
    let engine = Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS).expect("open engine");
    let snapshot = engine.snapshot().expect("snapshot");
    let rows = snapshot.scan_prefix(&REVIEW_ANALYSES, &RecordKey::new()).expect("analysis rows");
    assert_eq!(rows.len(), 1);
    let (key, row) = &rows[0];
    let mut value = serde_json::to_value(&row.value).expect("encode row");
    value["schema_version"] = serde_json::json!("pr-review-analysis/v5");
    let legacy = serde_json::from_value(value).expect("decode legacy row");
    let mut writes = WriteSet::new();
    writes.put(&REVIEW_ANALYSES, key, &legacy).expect("stage legacy row");
    engine.submit(writes).expect("submit legacy row").wait().expect("write legacy row");
    drop(snapshot);
    assert!(get_review_analysis(&store, &scope()).await.expect("read legacy analysis").is_none());
    save_review_analysis(&store, &current, &inventory(), &capture("main"), BASE_TIMESTAMP + 1)
        .await
        .expect("rebuild analysis");
    assert_eq!(get_review_analysis(&store, &scope()).await.expect("read rebuilt"), Some(current));
    let rebuilt = engine
        .snapshot()
        .expect("rebuilt snapshot")
        .scan_prefix(&REVIEW_ANALYSES, &RecordKey::new())
        .expect("rebuilt rows");
    assert_eq!(rebuilt.len(), rows.len());
    assert_eq!(&rebuilt[0].0, key);
    engine.close().expect("close engine");
}
