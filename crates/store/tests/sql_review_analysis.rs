use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::PrInboxStateScope;
use shared_types::{
    DiffSide, MAX_REVIEW_NODE_EXPANSION_BATCH, REVIEW_ANALYSIS_SCHEMA_VERSION,
    REVIEW_ORDER_RULE_TABLE_VERSION, ReviewAnalysis, ReviewAnalysisInventory,
    ReviewAnalysisManifest, ReviewAnalysisPage, ReviewAnalysisScope, ReviewAnchor, ReviewBranch,
    ReviewChangeKind, ReviewDensity, ReviewFile, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewLineUnavailableReason, ReviewNodeId,
    ReviewNodeRanking, ReviewOrderRuleTable, ReviewPriority, ReviewRelation,
    ReviewRelationEvidence, ReviewRelationKind, ReviewRole, ReviewSection, ReviewSectionTree,
    ReviewStack, ReviewStackCohesion, ReviewStackTree, ReviewTree, SetReviewDensityRequest,
    SetReviewNodeExpandedRequest, SetReviewNodesExpandedRequest,
};
use store::{
    CommitOid, HeadReconciliation, ProviderAccountRecord, ProviderRepositoryRecord,
    PullRequestInboxBucket, PullRequestInboxObservation, PullRequestInboxPageOutcome,
    PullRequestInboxSweep, PullRequestObservation, PullRequestPage, PullRequestPageOutcome,
    PullRequestRecord, PullRequestState, PullRequestSyncScope, PullRequestSyncState, RecordId,
    RepositoryProviderLinkOutcome, RepositoryRecord, ReviewComparisonCapture,
    ReviewPublicationBaseline, ReviewPublicationSelector, SqlStore,
};

use crate::sql_support::{
    BASE_TIMESTAMP, open_store, provider_account, provider_repository, pull_request, scratch,
    seed_chain, seeded_oid,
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
    ReviewAnalysis::from_pages(manifest, pages).map(Some)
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
async fn get_review_analysis_order_rule_digest(
    store: &SqlStore,
    scope: &ReviewAnalysisScope,
) -> Result<Option<String>> {
    store.get_review_analysis_order_rule_digest(scope.clone()).await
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
async fn set_review_density(store: &SqlStore, request: &SetReviewDensityRequest) -> Result<()> {
    store.set_review_density(request.clone()).await
}
async fn review_density(store: &SqlStore, account_id: &str) -> Result<Option<ReviewDensity>> {
    store.review_density(account_id.to_owned()).await
}
async fn replace_configured_review_teammates(
    store: &SqlStore,
    account_id: &str,
    logins: &[String],
) -> Result<()> {
    store.replace_configured_review_teammates(account_id.to_owned(), logins.to_vec()).await
}
async fn list_configured_review_teammates(
    store: &SqlStore,
    account_id: &str,
) -> Result<Vec<String>> {
    store.list_configured_review_teammates(account_id.to_owned()).await
}
async fn set_review_node_expanded(
    store: &SqlStore,
    request: &SetReviewNodeExpandedRequest,
) -> Result<()> {
    store.set_review_node_expanded(request.clone()).await
}
async fn set_review_nodes_expanded(
    store: &SqlStore,
    request: &SetReviewNodesExpandedRequest,
) -> Result<()> {
    store.set_review_nodes_expanded(request.clone()).await
}
async fn upsert_provider_account(store: &SqlStore, record: &ProviderAccountRecord) -> Result<()> {
    store.upsert_provider_account(record.clone()).await
}
async fn upsert_provider_repository(
    store: &SqlStore,
    record: &ProviderRepositoryRecord,
) -> Result<()> {
    store.upsert_provider_repository(record.clone()).await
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
async fn find_pull_request_by_provider_repository_and_number(
    store: &SqlStore,
    id: &RecordId,
    number: i32,
) -> Result<Option<PullRequestRecord>> {
    store.find_pull_request_by_provider_repository_and_number(id.clone(), number).await
}
async fn begin_pull_request_refresh(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    started_at: i64,
) -> Result<PullRequestSyncState> {
    store.begin_pull_request_refresh(scope.clone(), started_at).await
}
async fn ingest_pull_request_page(
    store: &SqlStore,
    page: &PullRequestPage,
) -> Result<PullRequestPageOutcome> {
    store.ingest_pull_request_page(page.clone()).await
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
const STALE_CAPTURE_REASON: &str = "review analysis comparison capture is stale";
const UNKNOWN_OWNERSHIP_REASON: &str = "review analysis scope does not name an owned pull request";
const LARGE_FILE_COUNT: usize = 3_145;
const LARGE_STACK_COUNT: usize = 300;
const TEAMMATE_OVERFLOW: usize = 1;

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
    ReviewNodeRanking::unmeasured(order_rank, &ReviewOrderRuleTable::default())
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

fn large_analysis_and_inventory() -> (ReviewAnalysis, ReviewAnalysisInventory) {
    large_analysis_and_inventory_for(LARGE_FILE_COUNT, LARGE_STACK_COUNT)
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

fn mutated_order_rule_table() -> ReviewOrderRuleTable {
    ReviewOrderRuleTable {
        maximum_symbol_fanout: ReviewOrderRuleTable::default().maximum_symbol_fanout + 1,
        ..ReviewOrderRuleTable::default()
    }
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
async fn large_contract_round_trips_through_stack_pages_and_store() {
    let (analysis, inventory) = large_analysis_and_inventory();
    assert!(analysis.files.len() > 3_000);
    assert!(analysis.stacks.len() > 256);
    assert_eq!(analysis.files.len(), LARGE_FILE_COUNT);
    assert_eq!(analysis.stacks.len(), LARGE_STACK_COUNT);
    analysis.validated_against(&inventory).expect("large contract validates");
    let (manifest, pages) = analysis
        .manifest_and_pages(&inventory, "test-generation")
        .expect("large contract paginates");
    assert_eq!(pages.len(), analysis.stacks.len());
    assert_eq!(ReviewAnalysis::from_pages(manifest, pages).expect("pages reassemble"), analysis);

    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    save_review_analysis(&store, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("large analysis saved");
    let loaded = get_review_analysis(&store, &scope())
        .await
        .expect("large analysis loaded")
        .expect("large analysis exists");
    assert_eq!(loaded, analysis);
    let loaded_manifest = get_review_analysis_manifest(&store, &scope())
        .await
        .expect("manifest loaded")
        .expect("manifest exists");
    assert_eq!(loaded_manifest.stack_ids.len(), LARGE_STACK_COUNT);
    let page = get_review_analysis_page(&store, &scope(), 0)
        .await
        .expect("first page loaded")
        .expect("first page exists");
    assert_eq!(page.stack.id, analysis.stacks[0].id);
    assert_eq!(page.next_ordinal, Some(1));
    assert!(
        get_review_analysis_page(&store, &scope(), LARGE_STACK_COUNT as u32)
            .await
            .expect("out-of-range page lookup succeeds")
            .is_none()
    );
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
async fn streamed_section_page_populates_the_section_index() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    let analysis = section_analysis();
    let inventory = section_inventory();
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
    .expect("begin section publication");
    let page =
        analysis.pages(&manifest.generation).next().expect("section page").expect("valid page");
    publish_review_analysis_stack(&store, &scope(), &page).await.expect("section page published");
    let node_id = ReviewNodeId::Section {
        file_id: "file-section".to_string(),
        section_id: "section-main".to_string(),
    };
    complete_review_analysis_publication(
        &store,
        &scope(),
        &manifest.generation,
        &capture("main"),
        None,
    )
    .await
    .expect("section publication complete");
    set_review_node_expanded(
        &store,
        &SetReviewNodeExpandedRequest { scope: scope(), node_id: node_id.clone(), expanded: true },
    )
    .await
    .expect("published section expands");
    assert_eq!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("section expansion loaded")
            .expect("analysis exists"),
        vec![node_id]
    );
}

#[tokio::test]
async fn review_node_expansion_batch_persists_atomically_with_a_bound() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    let analysis = section_analysis();
    save_review_analysis(&store, &analysis, &section_inventory(), &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("section analysis saved");
    let node_ids = vec![
        ReviewNodeId::File { file_id: "file-section".to_string() },
        ReviewNodeId::Section {
            file_id: "file-section".to_string(),
            section_id: "section-main".to_string(),
        },
    ];
    assert!(!node_ids.is_empty());
    set_review_nodes_expanded(
        &store,
        &SetReviewNodesExpandedRequest {
            scope: scope(),
            node_ids: node_ids.clone(),
            expanded: true,
        },
    )
    .await
    .expect("expansion batch saved");
    let expanded = load_review_node_expansions(&store, &scope(), 0)
        .await
        .expect("expansions loaded")
        .expect("analysis exists");
    assert!(expanded.len() >= node_ids.len());
    for node_id in &node_ids {
        assert!(expanded.contains(node_id));
    }
    let oversized = vec![node_ids[0].clone(); MAX_REVIEW_NODE_EXPANSION_BATCH + 1];
    assert!(
        set_review_nodes_expanded(
            &store,
            &SetReviewNodesExpandedRequest { scope: scope(), node_ids: oversized, expanded: false },
        )
        .await
        .is_err()
    );
    let mut invalid_node_batch = node_ids.clone();
    invalid_node_batch.push(ReviewNodeId::File { file_id: "missing-file".to_string() });
    assert!(
        set_review_nodes_expanded(
            &store,
            &SetReviewNodesExpandedRequest {
                scope: scope(),
                node_ids: invalid_node_batch,
                expanded: false,
            },
        )
        .await
        .is_err()
    );
    assert_eq!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("expansions remain loadable")
            .expect("analysis remains available"),
        expanded
    );
}

#[tokio::test]
async fn partition_manifest_and_first_chunk_exist_before_other_stack_details() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    let (analysis, inventory) = large_analysis_and_inventory_for(4, 2);
    let baseline = snapshot_review_publication(&store, &publication_selector())
        .await
        .expect("publication baseline");
    let mut partition = analysis.clone();
    partition.files.clear();
    partition.file_tree.clear();
    let manifest = begin_review_analysis_publication(
        &store,
        &baseline,
        &partition,
        &inventory,
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .await
    .expect("partition is published before file detail");
    assert_eq!(manifest.stack_summaries.len(), 2);
    assert_eq!(manifest.stack_summaries[0].file_count, 2);
    assert_eq!(manifest.pending_stack_ids.len(), 2);
    let first_page =
        analysis.pages(&manifest.generation).next().expect("first stack").expect("page");
    let first = publish_review_analysis_stack(&store, &scope(), &first_page)
        .await
        .expect("first stack persisted");
    assert_eq!(first.pending_stack_ids.len(), 1);
    assert_eq!(first.pending_stack_ids[0], analysis.stacks[1].id);
    assert!(
        get_review_analysis_page(&store, &scope(), 0)
            .await
            .expect("first staged stack lookup")
            .is_none()
    );
    assert!(
        get_review_analysis_page(&store, &scope(), 1)
            .await
            .expect("pending stack lookup")
            .is_none()
    );
}

#[tokio::test]
async fn decoded_file_page_is_reused_and_new_generation_replaces_it() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    save_review_analysis(&store, &analysis(), &inventory(), &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("first analysis saved");
    let file_id = analysis().files[0].id.clone();
    assert!(
        store
            .get_review_analysis_file(scope(), file_id.clone())
            .await
            .expect("first lookup")
            .is_some()
    );
    assert!(
        store
            .get_review_analysis_file(scope(), file_id.clone())
            .await
            .expect("second lookup")
            .is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 1);
    let first_generation = store
        .get_review_analysis_manifest(scope())
        .await
        .expect("manifest read")
        .expect("manifest exists")
        .generation;
    save_review_analysis(&store, &analysis(), &inventory(), &capture("main"), BASE_TIMESTAMP + 1)
        .await
        .expect("second analysis saved");
    let second_generation = store
        .get_review_analysis_manifest(scope())
        .await
        .expect("manifest read")
        .expect("manifest exists")
        .generation;
    assert_ne!(first_generation, second_generation);
    assert!(
        store
            .get_review_analysis_file(scope(), file_id)
            .await
            .expect("new generation lookup")
            .is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 2);
}

#[tokio::test]
async fn complete_unavailable_inventory_round_trips() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    assert_eq!(pull_request(&head).head_oid, head);

    save_review_analysis(&store, &analysis(), &inventory(), &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("unavailable complete inventory saved");
    set_review_node_expanded(
        &store,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .await
    .expect("file expansion saved");
    assert_eq!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("current expansion load")
            .expect("current analysis expansion load"),
        vec![ReviewNodeId::File { file_id: "file-unavailable".to_string() }]
    );
    let loaded = get_review_analysis(&store, &scope())
        .await
        .expect("analysis decoded")
        .expect("analysis present");
    assert_eq!(loaded.files.len(), 1);
    assert!(matches!(loaded.files[0].line_coverage, ReviewFileLineCoverage::Unavailable { .. }));
}

#[tokio::test]
async fn same_head_republication_changes_page_generation_and_manifest_read_skips_pages() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    let value = analysis();
    let files = inventory();
    save_review_analysis(&store, &value, &files, &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("first generation saved");
    let first_manifest = get_review_analysis_manifest(&store, &scope())
        .await
        .expect("first manifest read")
        .expect("first manifest exists");
    let first_page = get_review_analysis_page(&store, &scope(), 0)
        .await
        .expect("first page read")
        .expect("first page exists");
    assert_eq!(first_page.generation, first_manifest.generation);
    save_review_analysis(&store, &value, &files, &capture("main"), BASE_TIMESTAMP + 1)
        .await
        .expect("second generation saved");
    let second_manifest = get_review_analysis_manifest(&store, &scope())
        .await
        .expect("second manifest read")
        .expect("second manifest exists");
    let second_page = get_review_analysis_page(&store, &scope(), 0)
        .await
        .expect("second page read")
        .expect("second page exists");
    assert_ne!(first_manifest.generation, second_manifest.generation);
    assert_eq!(second_manifest.generation, second_page.generation);
    assert!(ReviewAnalysis::from_pages(second_manifest.clone(), vec![first_page]).is_err());
}

#[tokio::test]
async fn publication_competing_empty_baselines_accepts_one_same_head_retarget() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    let first = snapshot_review_publication(&store, &publication_selector())
        .await
        .expect("first empty baseline");
    let second = snapshot_review_publication(&store, &publication_selector())
        .await
        .expect("second empty baseline");
    let mut winner = analysis();
    winner.summary = "winner".to_string();
    publish_review_analysis(
        &store,
        &second,
        &winner,
        &inventory(),
        &capture("release"),
        BASE_TIMESTAMP + 1,
    )
    .await
    .expect("second empty baseline publishes");
    let mut loser = analysis();
    loser.summary = "loser".to_string();
    let error = publish_review_analysis(
        &store,
        &first,
        &loser,
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP + 2,
    )
    .await
    .expect_err("first empty baseline must be stale");
    assert!(matches!(
        error,
        shared_errors::Error::Validation { reason } if reason == STALE_CAPTURE_REASON
    ));
    assert_eq!(
        get_review_analysis(&store, &scope())
            .await
            .expect("winner lookup")
            .expect("winner analysis")
            .summary,
        "winner"
    );
}

#[tokio::test]
async fn publication_and_reads_allow_closed_and_merged_pull_requests_until_head_changes() {
    for state in [PullRequestState::Closed, PullRequestState::Merged] {
        let directory = scratch();
        let store = open_store(directory.path());
        let head = seeded_oid("b2");
        seed_chain(&store, &head).await;
        let before_close = snapshot_review_publication(&store, &publication_selector())
            .await
            .expect("open pull request baseline");
        let mut closed = pull_request(&head);
        closed.state = state;
        closed.fetched_at = BASE_TIMESTAMP + 1;
        upsert_pull_request(&store, &closed).await.expect("pull request closed");
        snapshot_review_publication(&store, &publication_selector())
            .await
            .expect("closed pull request baseline");
        publish_review_analysis(
            &store,
            &before_close,
            &analysis(),
            &inventory(),
            &capture("main"),
            BASE_TIMESTAMP + 2,
        )
        .await
        .expect("publication after close");
        assert_eq!(
            get_review_analysis(&store, &scope()).await.expect("closed pull request lookup"),
            Some(analysis())
        );
        assert_eq!(
            current_review_analysis_scope(&store, &publication_selector())
                .await
                .expect("closed current scope"),
            Some(scope())
        );
        let stale = snapshot_review_publication(&store, &publication_selector())
            .await
            .expect("baseline before head change");
        advance_pull_request_head(
            &store,
            &crate::sql_support::seeded_id("e5"),
            &seeded_oid("c3"),
            BASE_TIMESTAMP + 3,
        )
        .await
        .expect("head advanced");
        let mut changed_analysis = analysis();
        changed_analysis.scope.head_oid = seeded_oid("c3").as_str().to_string();
        let mut changed_inventory = inventory();
        changed_inventory.scope = changed_analysis.scope.clone();
        let mut changed_capture = capture("main");
        changed_capture.head_oid = changed_analysis.scope.head_oid.clone();
        let error = publish_review_analysis(
            &store,
            &stale,
            &changed_analysis,
            &changed_inventory,
            &changed_capture,
            BASE_TIMESTAMP + 4,
        )
        .await
        .expect_err("head change stales publication baseline");
        assert!(matches!(
            error,
            shared_errors::Error::Validation { reason } if reason == STALE_CAPTURE_REASON
        ));
        assert!(get_review_analysis(&store, &scope()).await.is_err());
    }
}

#[tokio::test]
async fn pull_request_number_lookup_is_exact_absent_and_rejects_ambiguity() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    let repository_id = crate::sql_support::seeded_id("d4");
    let found = find_pull_request_by_provider_repository_and_number(&store, &repository_id, 22)
        .await
        .expect("exact natural key lookup")
        .expect("exact natural key result");
    assert_eq!(found.id, crate::sql_support::seeded_id("e5"));
    assert!(
        find_pull_request_by_provider_repository_and_number(&store, &repository_id, 23,)
            .await
            .expect("absent natural key lookup")
            .is_none()
    );
    let mut duplicate = pull_request(&head);
    duplicate.id = crate::sql_support::seeded_id("07");
    duplicate.remote_pull_request_id = "pr-23".to_string();
    upsert_pull_request(&store, &duplicate).await.expect("duplicate number fixture");
    assert!(
        find_pull_request_by_provider_repository_and_number(&store, &repository_id, 22,)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn reopened_store_reads_untouched_review_preferences() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    assert_eq!(
        review_density(&store, &scope().provider_account_id).await.expect("fresh density lookup"),
        None
    );
    assert!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("fresh expansion lookup")
            .is_none()
    );
    store.close().await.expect("store closed");
    let store = open_store(directory.path());
    assert_eq!(
        review_density(&store, &scope().provider_account_id)
            .await
            .expect("reopened density lookup"),
        None
    );
    assert!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("reopened expansion lookup")
            .is_none()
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
async fn publication_ownership_move_refuses_the_pre_acquisition_baseline() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    let baseline = snapshot_review_publication(&store, &publication_selector())
        .await
        .expect("ownership baseline");
    let mut moved_account = provider_account();
    moved_account.id = crate::sql_support::seeded_id("f6");
    moved_account.remote_account_id = "4712".to_string();
    moved_account.login = Some("octocat-moved".to_string());
    upsert_provider_account(&store, &moved_account).await.expect("moved account registered");
    let mut moved_repository = provider_repository();
    moved_repository.provider_account_id = moved_account.id.clone();
    upsert_provider_repository(&store, &moved_repository)
        .await
        .expect("repository ownership moved");
    assert!(
        publish_review_analysis(
            &store,
            &baseline,
            &analysis(),
            &inventory(),
            &capture("main"),
            BASE_TIMESTAMP + 1,
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn provider_page_close_with_same_head_keeps_current_analysis_and_override() {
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
    let sync_scope = PullRequestSyncScope {
        provider_account_id: crate::sql_support::seeded_id("c3"),
        provider_repository_id: crate::sql_support::seeded_id("d4"),
    };
    let refresh = begin_pull_request_refresh(&store, &sync_scope, BASE_TIMESTAMP + 1)
        .await
        .expect("refresh begun");
    ingest_pull_request_page(
        &store,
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
                facts: Default::default(),

                display: Default::default(),
            }],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + 2,
        },
    )
    .await
    .expect("provider page ingested");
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
async fn account_scopes_with_identical_remote_values_keep_every_a_review_artifact_unchanged() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    save_review_analysis(&store, &analysis(), &inventory(), &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("account A analysis saved");
    set_review_node_expanded(
        &store,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .await
    .expect("account A expansion saved");
    set_review_density(
        &store,
        &SetReviewDensityRequest {
            provider_account_id: scope().provider_account_id.clone(),
            density: shared_types::ReviewDensity::Ten,
        },
    )
    .await
    .expect("account A density saved");
    replace_configured_review_teammates(
        &store,
        &scope().provider_account_id,
        &["A-one".to_string(), "A-two".to_string()],
    )
    .await
    .expect("account A teammates saved");
    let a_analysis = get_review_analysis(&store, &scope())
        .await
        .expect("account A analysis read")
        .expect("account A analysis current");
    let a_expansions = load_review_node_expansions(&store, &scope(), 0)
        .await
        .expect("account A expansion read")
        .expect("account A expansions current");
    let a_density =
        review_density(&store, &scope().provider_account_id).await.expect("account A density read");
    let a_teammates = list_configured_review_teammates(&store, &scope().provider_account_id)
        .await
        .expect("account A teammates read");

    let mut account_b: ProviderAccountRecord = provider_account();
    account_b.id = crate::sql_support::seeded_id("f6");
    account_b.remote_account_id = "4712".to_string();
    account_b.login = Some("octocat-b".to_string());
    account_b.credential_reference = store::CredentialReference::parse("keychain:github.com/ngg-b")
        .expect("account B credential reference");
    upsert_provider_account(&store, &account_b).await.expect("account B saved");
    let mut repository_b: ProviderRepositoryRecord = provider_repository();
    repository_b.id = crate::sql_support::seeded_id("07");
    repository_b.provider_account_id = account_b.id.clone();
    upsert_provider_repository(&store, &repository_b).await.expect("repository B saved");
    let mut pull_request_b: PullRequestRecord = pull_request(&head);
    pull_request_b.id = crate::sql_support::seeded_id("18");
    pull_request_b.provider_repository_id = repository_b.id.clone();
    upsert_pull_request(&store, &pull_request_b).await.expect("pull request B saved");
    let mut scope_b = scope();
    scope_b.provider_account_id = account_b.id.as_str().to_string();
    scope_b.provider_repository_id = repository_b.id.as_str().to_string();
    scope_b.pull_request_id = pull_request_b.id.as_str().to_string();
    let capture_b = capture_for(&scope_b, "main", BASE_TIMESTAMP + 1);
    save_review_analysis(
        &store,
        &analysis_for(&scope_b),
        &inventory_for(&scope_b),
        &capture_b,
        BASE_TIMESTAMP + 1,
    )
    .await
    .expect("account B analysis saved");
    set_review_node_expanded(
        &store,
        &SetReviewNodeExpandedRequest {
            scope: scope_b.clone(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .await
    .expect("account B expansion saved");
    assert_eq!(
        load_review_node_expansions(&store, &scope_b, 0)
            .await
            .expect("account B expansion load")
            .expect("account B current expansions"),
        vec![ReviewNodeId::File { file_id: "file-unavailable".to_string() }]
    );

    set_review_density(
        &store,
        &SetReviewDensityRequest {
            provider_account_id: scope_b.provider_account_id.clone(),
            density: shared_types::ReviewDensity::One,
        },
    )
    .await
    .expect("account B density saved");
    replace_configured_review_teammates(
        &store,
        &scope_b.provider_account_id,
        &["B-one".to_string()],
    )
    .await
    .expect("account B teammates saved");

    let mut mixed_scope = scope_b.clone();
    mixed_scope.provider_account_id = scope().provider_account_id;
    let error = save_review_analysis(
        &store,
        &analysis_for(&mixed_scope),
        &inventory_for(&mixed_scope),
        &capture_for(&scope_b, "release", BASE_TIMESTAMP + 3),
        BASE_TIMESTAMP + 3,
    )
    .await
    .expect_err("mixed account and repository ids must be rejected");
    assert!(matches!(
        error,
        shared_errors::Error::Validation { reason } if reason == UNKNOWN_OWNERSHIP_REASON
    ));

    assert_eq!(
        get_review_analysis(&store, &scope())
            .await
            .expect("account A analysis after B mutations")
            .expect("account A analysis remains current"),
        a_analysis
    );
    assert_eq!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("account A expansions after B mutations")
            .expect("account A expansions remain current"),
        a_expansions
    );
    assert_eq!(
        review_density(&store, &scope().provider_account_id)
            .await
            .expect("account A density after B mutations"),
        a_density
    );
    assert_eq!(
        list_configured_review_teammates(&store, &scope().provider_account_id)
            .await
            .expect("account A teammates after B mutations"),
        a_teammates
    );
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
async fn last_stack_section_expansion_uses_index_without_decoding_any_page() {
    const FILE_COUNT: usize = 6;
    const STACK_COUNT: usize = 3;
    let (mut analysis, mut inventory) = large_analysis_and_inventory_for(FILE_COUNT, STACK_COUNT);
    assert_eq!(analysis.files.len(), FILE_COUNT);
    assert_eq!(analysis.stacks.len(), STACK_COUNT);
    let last_file = analysis.files.last_mut().expect("last file exists");
    last_file.line_coverage = ReviewFileLineCoverage::Complete;
    let mut section_tree =
        section_analysis().files[0].section_tree.clone().expect("section tree exists");
    section_tree.sections[0].changed_line_ranges[0].file_path = last_file.path.clone();
    last_file.section_tree = Some(section_tree);
    inventory.files.last_mut().expect("last inventory file exists").line_coverage =
        ReviewFileLineCoverage::Complete;
    let node_id = ReviewNodeId::Section {
        file_id: last_file.id.clone(),
        section_id: "section-main".to_string(),
    };
    assert_eq!(
        analysis.stacks.last().expect("last stack exists").file_ids.last(),
        Some(&last_file.id)
    );
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    save_review_analysis(&store, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("analysis saved");
    let last_ordinal = i32::try_from(STACK_COUNT - 1).expect("last ordinal fits");
    let decoded_before = store.review_analysis_page_decode_count().expect("decode count");
    set_review_node_expanded(
        &store,
        &SetReviewNodeExpandedRequest { scope: scope(), node_id: node_id.clone(), expanded: true },
    )
    .await
    .expect("last stack section expanded");
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), decoded_before);
    assert_eq!(
        load_review_node_expansions(
            &store,
            &scope(),
            u32::try_from(last_ordinal).expect("ordinal fits")
        )
        .await
        .expect("expansions read")
        .expect("analysis exists"),
        vec![node_id]
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), decoded_before);
}

#[tokio::test]
async fn section_toggle_validates_by_index_with_an_unreadable_page() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("b2")).await;
    save_review_analysis(
        &store,
        &section_analysis(),
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .await
    .expect("section analysis saved");
    let decoded_before = store.review_analysis_page_decode_count().expect("decode count");
    let valid = ReviewNodeId::Section {
        file_id: "file-section".to_string(),
        section_id: "section-main".to_string(),
    };
    set_review_node_expanded(
        &store,
        &SetReviewNodeExpandedRequest { scope: scope(), node_id: valid.clone(), expanded: true },
    )
    .await
    .expect("indexed section toggle succeeds");
    let unknown = ReviewNodeId::Section {
        file_id: "file-section".to_string(),
        section_id: "section-unknown".to_string(),
    };
    assert!(
        set_review_node_expanded(
            &store,
            &SetReviewNodeExpandedRequest { scope: scope(), node_id: unknown, expanded: true },
        )
        .await
        .is_err()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), decoded_before);
    assert_eq!(
        load_review_node_expansions(&store, &scope(), 0)
            .await
            .expect("indexed expansions read")
            .expect("current analysis exists"),
        vec![valid]
    );
}

#[tokio::test]
async fn configured_review_teammates_are_bounded_on_write_and_read() {
    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    upsert_provider_account(&store, &account).await.expect("account saved");
    let oversized: Vec<String> = (0..=store::MAX_CONFIGURED_REVIEW_TEAMMATES)
        .map(|index| format!("teammate-{index:03}"))
        .collect();
    assert!(oversized.len() >= store::MAX_CONFIGURED_REVIEW_TEAMMATES + TEAMMATE_OVERFLOW);
    assert!(
        replace_configured_review_teammates(&store, account.id.as_str(), &oversized,)
            .await
            .is_err()
    );

    let allowed = &oversized[..store::MAX_CONFIGURED_REVIEW_TEAMMATES];
    replace_configured_review_teammates(&store, account.id.as_str(), allowed)
        .await
        .expect("bounded teammate set saved");
    assert_eq!(
        list_configured_review_teammates(&store, account.id.as_str())
            .await
            .expect("bounded teammates read"),
        allowed
    );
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
async fn rule_table_lookup_separates_a_stale_digest_from_a_cache_miss() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&store, &head).await;
    let effective_table = ReviewOrderRuleTable::default();
    assert!(
        get_review_analysis_manifest(&store, &scope())
            .await
            .expect("empty manifest lookup")
            .is_none()
    );
    assert!(
        get_review_analysis_order_rule_digest(&store, &scope())
            .await
            .expect("empty digest lookup")
            .is_none()
    );

    assert!(
        !analysis().files.is_empty(),
        "the stored fixture must carry files so the hit below is not vacuous"
    );
    save_review_analysis(&store, &analysis(), &inventory(), &capture("main"), BASE_TIMESTAMP)
        .await
        .expect("analysis saved under the default order rule table");

    let manifest = get_review_analysis_manifest(&store, &scope())
        .await
        .expect("matching manifest lookup")
        .expect("matching manifest exists");
    assert_eq!(manifest.order_rule_digest, effective_table.digest());
    assert_eq!(get_review_analysis(&store, &scope()).await.expect("page lookup"), Some(analysis()));

    let stale_table = mutated_order_rule_table();
    assert_ne!(
        stale_table.digest(),
        effective_table.digest(),
        "the fixture must actually change the digest to exercise staleness"
    );
    assert_ne!(
        get_review_analysis_order_rule_digest(&store, &scope())
            .await
            .expect("stale digest lookup")
            .expect("stored digest exists"),
        stale_table.digest()
    );
}
