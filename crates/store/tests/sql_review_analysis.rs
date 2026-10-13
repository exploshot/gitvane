use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use diesel::connection::{InstrumentationEvent, SimpleConnection};
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_types::provider::ProviderKind;
use shared_types::{
    DiffSide, MAX_REVIEW_ANALYSIS_CHUNK_BYTES, MAX_REVIEW_NODE_EXPANSION_BATCH,
    REVIEW_ANALYSIS_SCHEMA_VERSION, REVIEW_ORDER_RULE_TABLE_VERSION, ReviewAnalysis,
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewAnchor, ReviewBranch, ReviewChangeKind,
    ReviewFile, ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewLineUnavailableReason, ReviewNodeId, ReviewNodeRanking, ReviewOrderRuleTable,
    ReviewPriority, ReviewRelation, ReviewRelationEvidence, ReviewRelationKind, ReviewRole,
    ReviewSection, ReviewSectionTree, ReviewStack, ReviewStackCohesion, ReviewStackTree,
    ReviewTree, SetReviewDensityRequest, SetReviewNodeExpandedRequest,
    SetReviewNodesExpandedRequest,
};
use store::{
    ProviderAccountRecord, ProviderRepositoryRecord, PullRequestInboxBucket,
    PullRequestInboxObservation, PullRequestObservation, PullRequestPage, PullRequestRecord,
    PullRequestState, PullRequestSyncScope, ReviewComparisonCapture, ReviewPublicationSelector,
    advance_pull_request_head, apply_pull_request_inbox_page, begin_pull_request_inbox_sweep,
    begin_pull_request_refresh, begin_review_analysis_publication,
    complete_review_analysis_publication, current_review_analysis_scope,
    find_pull_request_by_provider_repository_and_number, get_review_analysis_file,
    get_review_analysis_manifest, get_review_analysis_order_rule_digest, ingest_pull_request_page,
    list_configured_review_teammates, load_review_node_expansions, publish_review_analysis,
    publish_review_analysis_stack, replace_configured_review_teammates,
    replace_current_review_comparison, review_density, save_review_analysis, set_review_density,
    set_review_node_expanded, set_review_nodes_expanded, snapshot_review_publication,
    upsert_pull_request,
};

fn get_review_analysis(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
) -> Result<Option<ReviewAnalysis>, shared_errors::Error> {
    let Some(manifest) = store::get_review_analysis_manifest(connection, scope)? else {
        return Ok(None);
    };
    let pages = (0..manifest.stack_ids.len())
        .map(|ordinal| {
            let ordinal = u32::try_from(ordinal).expect("page ordinal fits");
            store::get_review_analysis_page(connection, scope, ordinal)?.ok_or_else(|| {
                shared_errors::Error::Validation {
                    reason: "review analysis page is missing".to_owned(),
                }
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    ReviewAnalysis::from_pages(manifest, pages).map(Some)
}

use crate::sql_support::{
    BASE_TIMESTAMP, open_in, provider_account, provider_repository, pull_request, scratch,
    seed_chain, seeded_oid,
};

const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECTION_INDEX_MIGRATION_VERSION: &str = "00000000000046";
const MALFORMED_SECTION_MANIFEST: &[u8] = b"{";
const SECTION_BACKFILL_OPERATION: &str = "review_analysis_section_index_backfill";
const SECTION_BACKFILL_CORRUPTION: &str = "stored review analysis manifest is malformed";
const STALE_CAPTURE_REASON: &str = "review analysis comparison capture is stale";
const UNKNOWN_OWNERSHIP_REASON: &str = "review analysis scope does not name an owned pull request";
const RETENTION_DAY_SECONDS: i64 = 86_400;
const VALID_RETENTION_DAYS: i64 = 90;
const LARGE_FILE_COUNT: usize = 3_145;
const LARGE_STACK_COUNT: usize = 300;
const COMPLETION_SMALL_STACK_COUNT: usize = 64;
const COMPLETION_LARGE_STACK_COUNT: usize = 521;
const COMPLETION_SMALL_BATCH_QUERY_COUNT: usize = 8;
const COMPLETION_LARGE_BATCH_QUERY_COUNT: usize = 66;
const CHUNK_QUERY_TABLE: &str = "review_analysis_chunk";
const CACHE_TEST_PAGE_BYTES: usize = MAX_REVIEW_ANALYSIS_CHUNK_BYTES - 1;
const CACHE_TEST_PAGE_COUNT: i32 = 2;
const CACHE_LRU_PAGE_COUNT: i32 = 3;
const CACHE_LRU_PAGE_BYTES: usize = MAX_REVIEW_ANALYSIS_CHUNK_BYTES / 3;
const MANY_CACHE_STACK_COUNT: usize = 160;
const MANY_CACHE_FILE_COUNT: usize = MANY_CACHE_STACK_COUNT * 2;
const MANY_CACHE_PAGE_BYTES: usize = 128_000;
const TEAMMATE_OVERFLOW: usize = 1;
const RESTORED_INVALID_HEAD_COUNT: i64 = 33_000;
const RETAINED_INVALID_HEAD_COUNT: i64 = 3;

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

#[derive(Debug, PartialEq, Queryable, Selectable)]
#[diesel(table_name = store::sql_schema::review_analysis_node_expansion)]
struct PersistedReviewExpansion {
    id: i32,
    review_analysis_id: String,
    node_kind: String,
    file_id: String,
    section_id: Option<String>,
}

#[derive(Debug, PartialEq, Queryable, Selectable)]
#[diesel(table_name = store::sql_schema::pull_request_review_publication_state)]
struct PersistedPublicationState {
    pull_request_id: String,
    lifetime_epoch: i64,
    publication_generation: i64,
    projection_generation: i64,
}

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

#[test]
fn large_contract_round_trips_through_stack_pages_and_store() {
    use store::sql_schema::review_analysis_chunk;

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
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(&mut connection, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .expect("large analysis saved");
    let persisted_rows: i64 =
        review_analysis_chunk::table.count().get_result(&mut connection).expect("chunk count");
    assert_eq!(persisted_rows, i64::try_from(LARGE_STACK_COUNT).expect("stack count fits"));
    let loaded = get_review_analysis(&mut connection, &scope())
        .expect("large analysis loaded")
        .expect("large analysis exists");
    assert_eq!(loaded, analysis);
    let loaded_manifest = store::get_review_analysis_manifest(&mut connection, &scope())
        .expect("manifest loaded")
        .expect("manifest exists");
    assert_eq!(loaded_manifest.stack_ids.len(), LARGE_STACK_COUNT);
    let page = store::get_review_analysis_page(&mut connection, &scope(), 0)
        .expect("first page loaded")
        .expect("first page exists");
    assert_eq!(page.stack.id, analysis.stacks[0].id);
    assert_eq!(page.next_ordinal, Some(1));
    diesel::update(review_analysis_chunk::table.filter(review_analysis_chunk::ordinal.eq(1)))
        .set((
            review_analysis_chunk::payload.eq(vec![b'{', b'}']),
            review_analysis_chunk::payload_bytes.eq(2),
        ))
        .execute(&mut connection)
        .expect("corrupt a different page");
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), 0)
            .expect("one chunk remains readable")
            .is_some()
    );
    assert!(store::get_review_analysis_page(&mut connection, &scope(), 1).is_err());
    diesel::delete(review_analysis_chunk::table.filter(review_analysis_chunk::ordinal.eq(1)))
        .execute(&mut connection)
        .expect("remove an indexed page");
    assert!(store::get_review_analysis_page(&mut connection, &scope(), 1).is_err());
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), LARGE_STACK_COUNT as u32)
            .expect("out-of-range page lookup succeeds")
            .is_none()
    );
}

#[test]
fn completing_64_stacks_reads_eight_chunk_batches() {
    assert_completion_chunk_batch_queries(
        COMPLETION_SMALL_STACK_COUNT,
        COMPLETION_SMALL_BATCH_QUERY_COUNT,
    );
}

#[test]
fn completing_521_stacks_reads_66_chunk_batches() {
    assert_completion_chunk_batch_queries(
        COMPLETION_LARGE_STACK_COUNT,
        COMPLETION_LARGE_BATCH_QUERY_COUNT,
    );
}

fn assert_completion_chunk_batch_queries(stack_count: usize, expected_batch_queries: usize) {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    let (analysis, inventory) = large_analysis_and_inventory_for(stack_count * 2, stack_count);
    assert_eq!(analysis.stacks.len(), stack_count);
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("publication baseline");
    let manifest = begin_review_analysis_publication(
        &mut connection,
        &baseline,
        &analysis,
        &inventory,
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("begin publication");
    let pages = analysis
        .pages(&manifest.generation)
        .collect::<Result<Vec<_>, _>>()
        .expect("validated pages");
    assert_eq!(pages.len(), stack_count);
    for page in &pages {
        publish_review_analysis_stack(&mut connection, &scope(), page).expect("stack committed");
    }

    let chunk_selects = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&chunk_selects);
    connection.set_instrumentation(move |event: InstrumentationEvent<'_>| {
        if let InstrumentationEvent::StartQuery { query, .. } = event {
            let sql = query.to_string();
            if sql.starts_with("SELECT")
                && sql.contains(CHUNK_QUERY_TABLE)
                && sql.contains("payload")
            {
                count.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    complete_review_analysis_publication(
        &mut connection,
        &scope(),
        &manifest.generation,
        &capture("main"),
        None,
    )
    .expect("complete publication");
    assert_eq!(chunk_selects.load(Ordering::SeqCst), expected_batch_queries);
}

#[test]
fn staged_stack_publication_exposes_chunks_only_after_completion() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    let mut closed = pull_request(&seeded_oid("b2"));
    closed.state = PullRequestState::Closed;
    closed.fetched_at = BASE_TIMESTAMP + 1;
    upsert_pull_request(&mut connection, &closed).expect("pull request closed");
    let (analysis, inventory) = large_analysis_and_inventory_for(4, 2);
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("publication baseline");
    let manifest = begin_review_analysis_publication(
        &mut connection,
        &baseline,
        &analysis,
        &inventory,
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("begin publication");
    assert_eq!(manifest.pending_stack_ids.len(), 2);
    assert!(!manifest.complete);
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), 0)
            .expect("unpublished first page")
            .is_none()
    );
    let pages = analysis
        .pages(&manifest.generation)
        .collect::<Result<Vec<_>, _>>()
        .expect("validated pages");
    let first = publish_review_analysis_stack(&mut connection, &scope(), &pages[0])
        .expect("first stack committed");
    assert_eq!(first.pending_stack_ids.len(), 1);
    assert!(!first.complete);
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), 0)
            .expect("first staged page remains hidden")
            .is_none()
    );
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), 1)
            .expect("second stack pending")
            .is_none()
    );
    let mut torn = pages[1].clone();
    torn.files.pop();
    assert!(publish_review_analysis_stack(&mut connection, &scope(), &torn).is_err());
    assert!(
        get_review_analysis_manifest(&mut connection, &scope())
            .expect("staged manifest remains hidden")
            .is_none()
    );
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), 1)
            .expect("refused stack remains pending")
            .is_none()
    );
    let second = publish_review_analysis_stack(&mut connection, &scope(), &pages[1])
        .expect("second stack committed");
    assert!(second.pending_stack_ids.is_empty());
    assert!(!second.complete);
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), 1)
            .expect("second staged page remains hidden")
            .is_none()
    );
    complete_review_analysis_publication(
        &mut connection,
        &scope(),
        &manifest.generation,
        &capture("main"),
        None,
    )
    .expect("complete publication");
    assert_eq!(
        store::get_review_analysis_page(&mut connection, &scope(), 0)
            .expect("page after completion"),
        Some(pages[0].clone())
    );
    assert!(
        get_review_analysis_manifest(&mut connection, &scope())
            .expect("complete manifest readable")
            .expect("complete manifest exists")
            .complete
    );
}

#[test]
fn completion_refuses_a_relinked_repository_after_staging() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    let link = store::persist_repository_provider_link(
        &mut connection,
        &crate::sql_support::repository(),
        &crate::sql_support::provider_repository(),
        BASE_TIMESTAMP,
    )
    .expect("original link stored");
    let store::RepositoryProviderLinkOutcome::Linked(expected_link) = link else {
        panic!("original repository must be linked");
    };
    let analysis = analysis();
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("publication baseline");
    let manifest = begin_review_analysis_publication(
        &mut connection,
        &baseline,
        &analysis,
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("begin publication");
    for page in analysis.pages(&manifest.generation) {
        publish_review_analysis_stack(&mut connection, &scope(), &page.expect("analysis page"))
            .expect("page staged");
    }
    let mut replacement = crate::sql_support::repository();
    replacement.id = store::RecordId::generate().expect("replacement id");
    replacement.canonical_git_dir =
        store::LocalDirectoryPath::parse("/workspace/replacement/.git").expect("replacement path");
    let relinked = store::relink_repository_provider_link(
        &mut connection,
        &replacement,
        &crate::sql_support::provider_repository(),
        BASE_TIMESTAMP + 1,
    )
    .expect("replacement link stored");
    let store::RepositoryProviderLinkOutcome::Linked(current_link) = relinked else {
        panic!("replacement repository must be linked");
    };

    let refused = complete_review_analysis_publication(
        &mut connection,
        &scope(),
        &manifest.generation,
        &capture("main"),
        Some(&expected_link),
    );

    assert!(matches!(
        refused,
        Err(shared_errors::Error::ReviewRepository {
            reason: shared_errors::ReviewRepositoryRejection::IdentityMismatch
        })
    ));
    assert!(
        get_review_analysis_manifest(&mut connection, &scope())
            .expect("unpublished manifest lookup")
            .is_none()
    );
    complete_review_analysis_publication(
        &mut connection,
        &scope(),
        &manifest.generation,
        &capture("main"),
        Some(&current_link),
    )
    .expect("current link completes publication");
    assert!(
        get_review_analysis_manifest(&mut connection, &scope())
            .expect("published manifest lookup")
            .expect("published manifest")
            .complete
    );
}

#[test]
fn failed_staged_publication_keeps_the_last_complete_analysis_visible() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("initial publication baseline");
    publish_review_analysis(
        &mut connection,
        &baseline,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("initial complete analysis");
    let previous_manifest = get_review_analysis_manifest(&mut connection, &scope())
        .expect("previous manifest lookup")
        .expect("previous complete manifest");
    assert!(previous_manifest.complete);
    let previous_page = store::get_review_analysis_page(&mut connection, &scope(), 0)
        .expect("previous page lookup")
        .expect("previous complete page");
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("replacement publication baseline");
    let replacement = analysis();
    let manifest = begin_review_analysis_publication(
        &mut connection,
        &baseline,
        &replacement,
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP + 1,
    )
    .expect("replacement staged");
    connection
        .batch_execute(
            "CREATE TRIGGER review_analysis_stage_failure BEFORE INSERT ON review_analysis_chunk \
             BEGIN SELECT RAISE(ABORT, 'forced staged page failure'); END",
        )
        .expect("page failure trigger installed");
    let page = replacement
        .pages(&manifest.generation)
        .next()
        .expect("replacement page")
        .expect("valid replacement page");
    assert!(publish_review_analysis_stack(&mut connection, &scope(), &page).is_err());
    let current_manifest = get_review_analysis_manifest(&mut connection, &scope())
        .expect("current manifest lookup")
        .expect("previous manifest remains current");
    assert_eq!(current_manifest.generation, previous_manifest.generation);
    assert!(current_manifest.complete);
    assert_eq!(
        store::get_review_analysis_page(&mut connection, &scope(), 0)
            .expect("current page lookup")
            .expect("previous page remains current"),
        previous_page
    );
}

#[test]
fn streamed_section_page_populates_the_section_index() {
    use store::sql_schema::review_analysis_sections;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    let analysis = section_analysis();
    let inventory = section_inventory();
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("publication baseline");
    let manifest = begin_review_analysis_publication(
        &mut connection,
        &baseline,
        &analysis,
        &inventory,
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("begin section publication");
    let before: i64 = review_analysis_sections::table
        .count()
        .get_result(&mut connection)
        .expect("section count before publication");
    assert_eq!(before, 0);
    let page =
        analysis.pages(&manifest.generation).next().expect("section page").expect("valid page");
    publish_review_analysis_stack(&mut connection, &scope(), &page)
        .expect("section page published");
    let after: i64 = review_analysis_sections::table
        .count()
        .get_result(&mut connection)
        .expect("section count after publication");
    assert_eq!(after, 1);
    let node_id = ReviewNodeId::Section {
        file_id: "file-section".to_string(),
        section_id: "section-main".to_string(),
    };
    complete_review_analysis_publication(
        &mut connection,
        &scope(),
        &manifest.generation,
        &capture("main"),
        None,
    )
    .expect("section publication complete");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest { scope: scope(), node_id: node_id.clone(), expanded: true },
    )
    .expect("published section expands");
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope(), 0)
            .expect("section expansion loaded")
            .expect("analysis exists"),
        vec![node_id]
    );
}

#[test]
fn sections_migration_preserves_pending_publication() {
    use store::sql_schema::review_analysis_sections;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    let analysis = section_analysis();
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("publication baseline");
    let manifest = begin_review_analysis_publication(
        &mut connection,
        &baseline,
        &analysis,
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("begin publication");
    crate::sql_support::revert_after(&mut connection, SECTION_INDEX_MIGRATION_VERSION);
    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("revert sections migration");
    assert_eq!(reverted.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    connection.batch_execute("PRAGMA user_version = 0").expect("reset backfill marker");
    drop(connection);
    let mut connection = store::open_migrated(&store::sql_database_path(directory.path()))
        .expect("upgrade pending publication");
    assert!(
        get_review_analysis_manifest(&mut connection, &scope())
            .expect("previous manifest lookup")
            .is_none()
    );
    let page =
        analysis.pages(&manifest.generation).next().expect("section page").expect("valid page");
    publish_review_analysis_stack(&mut connection, &scope(), &page)
        .expect("section page published after upgrade");
    let sections: i64 = review_analysis_sections::table
        .count()
        .get_result(&mut connection)
        .expect("section count after upgrade");
    assert_eq!(sections, 1);
}

#[test]
fn review_node_expansion_batch_persists_atomically_with_a_bound() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    let analysis = section_analysis();
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis,
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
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
        &mut connection,
        &SetReviewNodesExpandedRequest {
            scope: scope(),
            node_ids: node_ids.clone(),
            expanded: true,
        },
    )
    .expect("expansion batch saved");
    let expanded = load_review_node_expansions(&mut connection, &scope(), 0)
        .expect("expansions loaded")
        .expect("analysis exists");
    assert!(expanded.len() >= node_ids.len());
    for node_id in &node_ids {
        assert!(expanded.contains(node_id));
    }
    let oversized = vec![node_ids[0].clone(); MAX_REVIEW_NODE_EXPANSION_BATCH + 1];
    assert!(
        set_review_nodes_expanded(
            &mut connection,
            &SetReviewNodesExpandedRequest { scope: scope(), node_ids: oversized, expanded: false },
        )
        .is_err()
    );
    let mut invalid_node_batch = node_ids.clone();
    invalid_node_batch.push(ReviewNodeId::File { file_id: "missing-file".to_string() });
    assert!(
        set_review_nodes_expanded(
            &mut connection,
            &SetReviewNodesExpandedRequest {
                scope: scope(),
                node_ids: invalid_node_batch,
                expanded: false,
            },
        )
        .is_err()
    );
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope(), 0)
            .expect("expansions remain loadable")
            .expect("analysis remains available"),
        expanded
    );
}

#[test]
fn partition_manifest_and_first_chunk_exist_before_other_stack_details() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    let (analysis, inventory) = large_analysis_and_inventory_for(4, 2);
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("publication baseline");
    let mut partition = analysis.clone();
    partition.files.clear();
    partition.file_tree.clear();
    let manifest = begin_review_analysis_publication(
        &mut connection,
        &baseline,
        &partition,
        &inventory,
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("partition is published before file detail");
    assert_eq!(manifest.stack_summaries.len(), 2);
    assert_eq!(manifest.stack_summaries[0].file_count, 2);
    assert_eq!(manifest.pending_stack_ids.len(), 2);
    let first_page =
        analysis.pages(&manifest.generation).next().expect("first stack").expect("page");
    let first = publish_review_analysis_stack(&mut connection, &scope(), &first_page)
        .expect("first stack persisted");
    assert_eq!(first.pending_stack_ids.len(), 1);
    assert_eq!(first.pending_stack_ids[0], analysis.stacks[1].id);
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), 0)
            .expect("first staged stack lookup")
            .is_none()
    );
    assert!(
        store::get_review_analysis_page(&mut connection, &scope(), 1)
            .expect("pending stack lookup")
            .is_none()
    );
}

#[derive(diesel::QueryableByName)]
struct QueryPlanDetail {
    #[diesel(sql_type = diesel::sql_types::Text)]
    detail: String,
}

#[test]
fn out_of_range_page_lookup_uses_ordinal_index() {
    use store::sql_schema::review_analysis;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    let analysis = analysis();
    save_review_analysis(
        &mut connection,
        &analysis,
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");
    let analysis_id: String = review_analysis::table
        .select(review_analysis::id)
        .first(&mut connection)
        .expect("analysis ID");
    let absent_ordinal = i32::try_from(analysis.stacks.len()).expect("absent ordinal fits");
    let plan: QueryPlanDetail = diesel::sql_query(
        "EXPLAIN QUERY PLAN SELECT ordinal FROM review_analysis_file_index \
         WHERE review_analysis_id = ?1 AND ordinal = ?2 LIMIT 1",
    )
    .bind::<diesel::sql_types::Text, _>(&analysis_id)
    .bind::<diesel::sql_types::Integer, _>(absent_ordinal)
    .get_result(&mut connection)
    .expect("absent page query plan");
    assert!(plan.detail.contains("review_analysis_file_index_ordinal"), "{}", plan.detail);
    assert!(
        store::get_review_analysis_page(
            &mut connection,
            &scope(),
            u32::try_from(absent_ordinal).expect("absent ordinal fits"),
        )
        .expect("absent page lookup")
        .is_none()
    );
}

#[test]
fn page_lookup_does_not_decode_the_manifest() {
    use store::sql_schema::review_analysis;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");
    diesel::update(review_analysis::table)
        .set((review_analysis::payload.eq(b"{}".to_vec()), review_analysis::payload_bytes.eq(2)))
        .execute(&mut connection)
        .expect("manifest corrupted");
    assert!(store::get_review_analysis_manifest(&mut connection, &scope()).is_err());
    let page = store::get_review_analysis_page(&mut connection, &scope(), 0)
        .expect("page read succeeds")
        .expect("page exists");
    assert_eq!(page.stack.id, analysis().stacks[0].id);
}

#[test]
fn last_stack_file_lookup_decodes_only_its_chunk() {
    use store::sql_schema::review_analysis_chunk;

    let (analysis, inventory) = large_analysis_and_inventory();
    assert_eq!(analysis.stacks.len(), LARGE_STACK_COUNT);
    let last_file = analysis.files.last().expect("last file exists").clone();
    assert_eq!(
        analysis.stacks.last().expect("last stack exists").file_ids.last(),
        Some(&last_file.id)
    );
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(&mut connection, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .expect("large analysis saved");

    let last_ordinal = i32::try_from(LARGE_STACK_COUNT - 1).expect("last ordinal fits");
    let corrupted = diesel::update(
        review_analysis_chunk::table.filter(review_analysis_chunk::ordinal.ne(last_ordinal)),
    )
    .set((
        review_analysis_chunk::payload.eq(vec![b'{', b'}']),
        review_analysis_chunk::payload_bytes.eq(2),
    ))
    .execute(&mut connection)
    .expect("corrupt preceding chunks");
    assert_eq!(corrupted, LARGE_STACK_COUNT - 1);
    store::take_review_analysis_page_decode_count();
    assert_eq!(
        get_review_analysis_file(&mut connection, &scope(), &last_file.id)
            .expect("last file read without decoding preceding chunks"),
        Some(last_file)
    );
    assert_eq!(store::take_review_analysis_page_decode_count(), 1);
}

#[test]
fn missing_file_index_row_means_file_is_absent() {
    use store::sql_schema::review_analysis_file_index;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");
    let removed = diesel::delete(
        review_analysis_file_index::table
            .filter(review_analysis_file_index::file_id.eq("file-unavailable")),
    )
    .execute(&mut connection)
    .expect("remove file index row");
    assert_eq!(removed, 1);
    assert_eq!(
        get_review_analysis_file(&mut connection, &scope(), "file-unavailable")
            .expect("index absence is file absence"),
        None,
    );
}

#[tokio::test]
async fn decoded_file_page_is_reused_and_new_generation_replaces_it() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("first analysis saved");
    let store = store::open_app_sql_store(directory.path()).expect("worker store opened");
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
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP + 1,
    )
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
async fn failed_file_page_decode_does_not_poison_cache() {
    use store::sql_schema::review_analysis_chunk;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved");
    let original: (Vec<u8>, i32) = review_analysis_chunk::table
        .select((review_analysis_chunk::payload, review_analysis_chunk::payload_bytes))
        .first(&mut connection)
        .expect("original page");
    diesel::update(review_analysis_chunk::table)
        .set((
            review_analysis_chunk::payload.eq(vec![b'{', b'}']),
            review_analysis_chunk::payload_bytes.eq(2),
        ))
        .execute(&mut connection)
        .expect("page corrupted");
    let store = store::open_app_sql_store(directory.path()).expect("worker store opened");
    let file_id = analysis().files[0].id.clone();
    assert!(store.get_review_analysis_file(scope(), file_id.clone()).await.is_err());
    diesel::update(review_analysis_chunk::table)
        .set((
            review_analysis_chunk::payload.eq(original.0),
            review_analysis_chunk::payload_bytes.eq(original.1),
        ))
        .execute(&mut connection)
        .expect("page repaired");
    assert!(
        store.get_review_analysis_file(scope(), file_id).await.expect("repaired page").is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 2);
}

fn pad_review_page(connection: &mut SqliteConnection, ordinal: i32, target_bytes: usize) {
    use store::sql_schema::review_analysis_chunk;

    let mut payload: Vec<u8> = review_analysis_chunk::table
        .filter(review_analysis_chunk::ordinal.eq(ordinal))
        .select(review_analysis_chunk::payload)
        .first(connection)
        .expect("stored page");
    assert!(payload.len() < target_bytes);
    payload.resize(target_bytes, b' ');
    let updated = diesel::update(
        review_analysis_chunk::table.filter(review_analysis_chunk::ordinal.eq(ordinal)),
    )
    .set((
        review_analysis_chunk::payload.eq(payload),
        review_analysis_chunk::payload_bytes
            .eq(i32::try_from(target_bytes).expect("page byte count")),
    ))
    .execute(connection)
    .expect("pad stored page");
    assert_eq!(updated, 1);
}

#[tokio::test]
async fn near_maximum_decoded_page_is_reused_and_byte_budget_evicts() {
    let (analysis, inventory) = large_analysis_and_inventory();
    assert_eq!(analysis.stacks.len(), LARGE_STACK_COUNT);
    let first_file_id = analysis.stacks[0].file_ids[0].clone();
    let second_file_id = analysis.stacks[1].file_ids[0].clone();
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(&mut connection, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .expect("analysis saved");
    for ordinal in 0..CACHE_TEST_PAGE_COUNT {
        pad_review_page(&mut connection, ordinal, CACHE_TEST_PAGE_BYTES);
    }
    let store = store::open_app_sql_store(directory.path()).expect("worker store opened");
    assert!(
        store
            .get_review_analysis_file(scope(), first_file_id.clone())
            .await
            .expect("first file lookup")
            .is_some()
    );
    assert!(
        store
            .get_review_analysis_file(scope(), first_file_id.clone())
            .await
            .expect("repeated file lookup")
            .is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 1);
    assert!(store.review_analysis_page_cache_bytes().expect("cache bytes") > 0);
    assert!(
        store
            .get_review_analysis_file(scope(), second_file_id)
            .await
            .expect("second file lookup")
            .is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 2);
    assert!(
        store.review_analysis_page_cache_bytes().expect("cache bytes")
            <= store.review_analysis_page_cache_budget_bytes()
    );
    assert!(
        store
            .get_review_analysis_file(scope(), first_file_id)
            .await
            .expect("evicted file lookup")
            .is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 3);
    assert!(
        store.review_analysis_page_cache_bytes().expect("cache bytes")
            <= store.review_analysis_page_cache_budget_bytes()
    );
}

#[tokio::test]
async fn decoded_page_cache_evicts_least_recently_used_page() {
    let (analysis, inventory) = large_analysis_and_inventory();
    let file_ids: Vec<_> = analysis
        .stacks
        .iter()
        .take(usize::try_from(CACHE_LRU_PAGE_COUNT).expect("page count"))
        .map(|stack| stack.file_ids[0].clone())
        .collect();
    assert_eq!(file_ids.len(), usize::try_from(CACHE_LRU_PAGE_COUNT).expect("page count"));
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(&mut connection, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .expect("analysis saved");
    for ordinal in 0..CACHE_LRU_PAGE_COUNT {
        pad_review_page(&mut connection, ordinal, CACHE_LRU_PAGE_BYTES);
    }
    let store = store::open_app_sql_store(directory.path()).expect("worker store opened");
    for file_id in &file_ids[..2] {
        assert!(
            store
                .get_review_analysis_file(scope(), file_id.clone())
                .await
                .expect("initial file lookup")
                .is_some()
        );
    }
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 2);
    assert!(
        store
            .get_review_analysis_file(scope(), file_ids[0].clone())
            .await
            .expect("refresh first page")
            .is_some()
    );
    assert!(
        store
            .get_review_analysis_file(scope(), file_ids[2].clone())
            .await
            .expect("third page lookup")
            .is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 3);
    assert!(
        store
            .get_review_analysis_file(scope(), file_ids[0].clone())
            .await
            .expect("recent page lookup")
            .is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 3);
    assert!(
        store
            .get_review_analysis_file(scope(), file_ids[1].clone())
            .await
            .expect("evicted page lookup")
            .is_some()
    );
    assert_eq!(store.review_analysis_page_decode_count().expect("decode count"), 4);
    assert!(
        store.review_analysis_page_cache_bytes().expect("cache bytes")
            <= store.review_analysis_page_cache_budget_bytes()
    );
}

#[tokio::test]
async fn many_small_cached_pages_preserve_hits_eviction_and_generation() {
    let (analysis, inventory) =
        large_analysis_and_inventory_for(MANY_CACHE_FILE_COUNT, MANY_CACHE_STACK_COUNT);
    assert_eq!(analysis.stacks.len(), MANY_CACHE_STACK_COUNT);
    let first_id = analysis.stacks[0].file_ids[0].clone();
    let last_id = analysis.stacks[MANY_CACHE_STACK_COUNT - 1].file_ids[0].clone();
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(&mut connection, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .expect("analysis saved");
    for ordinal in 0..MANY_CACHE_STACK_COUNT {
        pad_review_page(
            &mut connection,
            i32::try_from(ordinal).expect("ordinal fits"),
            MANY_CACHE_PAGE_BYTES,
        );
    }
    let store = store::open_app_sql_store(directory.path()).expect("worker store opened");
    assert!(
        store
            .get_review_analysis_file(scope(), first_id.clone())
            .await
            .expect("first page loaded")
            .is_some()
    );
    let one_page_bytes = store.review_analysis_page_cache_bytes().expect("first page bytes");
    assert!(one_page_bytes > 0);
    for stack in analysis.stacks.iter().skip(1) {
        assert!(
            store
                .get_review_analysis_file(scope(), stack.file_ids[0].clone())
                .await
                .expect("page loaded")
                .is_some()
        );
    }
    assert_eq!(
        store.review_analysis_page_decode_count().expect("decode count"),
        MANY_CACHE_STACK_COUNT
    );
    assert!(
        store.review_analysis_page_cache_bytes().expect("cache bytes")
            <= store.review_analysis_page_cache_budget_bytes()
    );
    assert!(
        store
            .get_review_analysis_file(scope(), last_id.clone())
            .await
            .expect("recent page hit")
            .is_some()
    );
    assert_eq!(
        store.review_analysis_page_decode_count().expect("decode count"),
        MANY_CACHE_STACK_COUNT
    );
    assert!(
        store
            .get_review_analysis_file(scope(), first_id.clone())
            .await
            .expect("evicted page loaded")
            .is_some()
    );
    assert_eq!(
        store.review_analysis_page_decode_count().expect("decode count"),
        MANY_CACHE_STACK_COUNT + 1
    );
    save_review_analysis(
        &mut connection,
        &analysis,
        &inventory,
        &capture("main"),
        BASE_TIMESTAMP + 1,
    )
    .expect("next generation saved");
    assert!(
        store
            .get_review_analysis_file(scope(), first_id)
            .await
            .expect("new generation page loaded")
            .is_some()
    );
    assert_eq!(
        store.review_analysis_page_decode_count().expect("decode count"),
        MANY_CACHE_STACK_COUNT + 2
    );
    let resident_bytes = store.review_analysis_page_cache_bytes().expect("cache bytes");
    assert!(resident_bytes > 0);
    assert!(resident_bytes < one_page_bytes);
}

#[test]
fn replacing_analysis_generation_replaces_file_index_rows() {
    use store::sql_schema::review_analysis_file_index;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    let (first, first_inventory) = large_analysis_and_inventory();
    save_review_analysis(
        &mut connection,
        &first,
        &first_inventory,
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("first generation saved");
    let first_generation = store::get_review_analysis_manifest(&mut connection, &scope())
        .expect("first manifest read")
        .expect("first manifest exists")
        .generation;
    let indexed: i64 = review_analysis_file_index::table
        .count()
        .get_result(&mut connection)
        .expect("first index count");
    assert_eq!(indexed, i64::try_from(LARGE_FILE_COUNT).expect("file count fits"));

    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP + 1,
    )
    .expect("second generation saved");
    let second_generation = store::get_review_analysis_manifest(&mut connection, &scope())
        .expect("second manifest read")
        .expect("second manifest exists")
        .generation;
    assert_ne!(first_generation, second_generation);
    let indexed_files: Vec<String> = review_analysis_file_index::table
        .select(review_analysis_file_index::file_id)
        .load(&mut connection)
        .expect("second index rows");
    assert_eq!(indexed_files, vec!["file-unavailable".to_string()]);
    assert_eq!(
        get_review_analysis_file(&mut connection, &scope(), "file-unavailable")
            .expect("new file read"),
        Some(analysis().files[0].clone())
    );
    assert!(
        get_review_analysis_file(&mut connection, &scope(), "file-0000")
            .expect("retired file lookup")
            .is_none()
    );
}

#[test]
fn node_expansions_skip_unrelated_analysis_pages() {
    use store::sql_schema::review_analysis_chunk;

    let (analysis, inventory) = large_analysis_and_inventory();
    assert_eq!(analysis.files.len(), LARGE_FILE_COUNT);
    assert_eq!(analysis.stacks.len(), LARGE_STACK_COUNT);
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(&mut connection, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .expect("large analysis saved");
    let node_id = ReviewNodeId::File { file_id: analysis.files[0].id.clone() };
    diesel::update(review_analysis_chunk::table.filter(review_analysis_chunk::ordinal.eq(1)))
        .set((
            review_analysis_chunk::payload.eq(vec![b'{', b'}']),
            review_analysis_chunk::payload_bytes.eq(2),
        ))
        .execute(&mut connection)
        .expect("unrelated page corrupted");
    assert!(get_review_analysis(&mut connection, &scope()).is_err());
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest { scope: scope(), node_id: node_id.clone(), expanded: true },
    )
    .expect("file expansion does not read unrelated page");
    let other_node = ReviewNodeId::File {
        file_id: analysis.files.last().expect("large analysis has files").id.clone(),
    };
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: other_node.clone(),
            expanded: true,
        },
    )
    .expect("other page file expansion saved");
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope(), 0)
            .expect("expansions load without pages")
            .expect("analysis exists"),
        vec![node_id]
    );
    let last_ordinal = u32::try_from(analysis.stacks.len() - 1).expect("stack ordinal fits");
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope(), last_ordinal)
            .expect("last page expansions load")
            .expect("analysis exists"),
        vec![other_node]
    );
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

fn publication_selector() -> ReviewPublicationSelector {
    ReviewPublicationSelector {
        provider_account_id: scope().provider_account_id,
        provider_repository_id: scope().provider_repository_id,
        pull_request_id: scope().pull_request_id,
    }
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
        load_review_node_expansions(&mut connection, &scope(), 0)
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
        load_review_node_expansions(&mut connection, &scope(), 0)
            .expect("stale expansion lookup succeeds")
            .is_none(),
        "same-head target ref changes must not serve prior expansion overrides"
    );
}

#[test]
fn same_head_republication_changes_page_generation_and_manifest_read_skips_pages() {
    use store::sql_schema::review_analysis_chunk;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    let value = analysis();
    let files = inventory();
    save_review_analysis(&mut connection, &value, &files, &capture("main"), BASE_TIMESTAMP)
        .expect("first generation saved");
    let first_manifest = store::get_review_analysis_manifest(&mut connection, &scope())
        .expect("first manifest read")
        .expect("first manifest exists");
    let first_page = store::get_review_analysis_page(&mut connection, &scope(), 0)
        .expect("first page read")
        .expect("first page exists");
    assert_eq!(first_page.generation, first_manifest.generation);
    save_review_analysis(&mut connection, &value, &files, &capture("main"), BASE_TIMESTAMP + 1)
        .expect("second generation saved");
    let second_manifest = store::get_review_analysis_manifest(&mut connection, &scope())
        .expect("second manifest read")
        .expect("second manifest exists");
    let second_page = store::get_review_analysis_page(&mut connection, &scope(), 0)
        .expect("second page read")
        .expect("second page exists");
    assert_ne!(first_manifest.generation, second_manifest.generation);
    assert_eq!(second_manifest.generation, second_page.generation);
    assert!(ReviewAnalysis::from_pages(second_manifest.clone(), vec![first_page]).is_err());
    diesel::update(review_analysis_chunk::table.filter(review_analysis_chunk::ordinal.eq(0)))
        .set((
            review_analysis_chunk::payload.eq(vec![b'{', b'}']),
            review_analysis_chunk::payload_bytes.eq(2),
        ))
        .execute(&mut connection)
        .expect("corrupt only the page");
    let still_readable = store::get_review_analysis_manifest(&mut connection, &scope())
        .expect("manifest remains readable")
        .expect("manifest remains present");
    assert_eq!(still_readable.generation, second_manifest.generation);
    assert!(store::get_review_analysis_page(&mut connection, &scope(), 0).is_err());
}

#[test]
fn publication_competing_empty_baselines_accepts_one_same_head_retarget() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let first = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("first empty baseline");
    let second = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("second empty baseline");
    let mut winner = analysis();
    winner.summary = "winner".to_string();
    publish_review_analysis(
        &mut connection,
        &second,
        &winner,
        &inventory(),
        &capture("release"),
        BASE_TIMESTAMP + 1,
    )
    .expect("second empty baseline publishes");
    let mut loser = analysis();
    loser.summary = "loser".to_string();
    let error = publish_review_analysis(
        &mut connection,
        &first,
        &loser,
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP + 2,
    )
    .expect_err("first empty baseline must be stale");
    assert!(matches!(
        error,
        shared_errors::Error::Validation { reason } if reason == STALE_CAPTURE_REASON
    ));
    assert_eq!(
        get_review_analysis(&mut connection, &scope())
            .expect("winner lookup")
            .expect("winner analysis")
            .summary,
        "winner"
    );
}

#[test]
fn publication_and_reads_allow_closed_and_merged_pull_requests_until_head_changes() {
    for state in [PullRequestState::Closed, PullRequestState::Merged] {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        let head = seeded_oid("b2");
        seed_chain(&mut connection, &head);
        let before_close = snapshot_review_publication(&mut connection, &publication_selector())
            .expect("open pull request baseline");
        let mut closed = pull_request(&head);
        closed.state = state;
        closed.fetched_at = BASE_TIMESTAMP + 1;
        upsert_pull_request(&mut connection, &closed).expect("pull request closed");
        snapshot_review_publication(&mut connection, &publication_selector())
            .expect("closed pull request baseline");
        publish_review_analysis(
            &mut connection,
            &before_close,
            &analysis(),
            &inventory(),
            &capture("main"),
            BASE_TIMESTAMP + 2,
        )
        .expect("publication after close");
        assert_eq!(
            get_review_analysis(&mut connection, &scope()).expect("closed pull request lookup"),
            Some(analysis())
        );
        assert_eq!(
            current_review_analysis_scope(&mut connection, &publication_selector())
                .expect("closed current scope"),
            Some(scope())
        );
        let stale = snapshot_review_publication(&mut connection, &publication_selector())
            .expect("baseline before head change");
        advance_pull_request_head(
            &mut connection,
            &crate::sql_support::seeded_id("e5"),
            &seeded_oid("c3"),
            BASE_TIMESTAMP + 3,
        )
        .expect("head advanced");
        let mut changed_analysis = analysis();
        changed_analysis.scope.head_oid = seeded_oid("c3").as_str().to_string();
        let mut changed_inventory = inventory();
        changed_inventory.scope = changed_analysis.scope.clone();
        let mut changed_capture = capture("main");
        changed_capture.head_oid = changed_analysis.scope.head_oid.clone();
        let error = publish_review_analysis(
            &mut connection,
            &stale,
            &changed_analysis,
            &changed_inventory,
            &changed_capture,
            BASE_TIMESTAMP + 4,
        )
        .expect_err("head change stales publication baseline");
        assert!(matches!(
            error,
            shared_errors::Error::Validation { reason } if reason == STALE_CAPTURE_REASON
        ));
        assert!(get_review_analysis(&mut connection, &scope()).is_err());
    }
}

#[test]
fn pull_request_number_lookup_is_exact_absent_and_rejects_ambiguity() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let repository_id = crate::sql_support::seeded_id("d4");
    let found =
        find_pull_request_by_provider_repository_and_number(&mut connection, &repository_id, 22)
            .expect("exact natural key lookup")
            .expect("exact natural key result");
    assert_eq!(found.id, crate::sql_support::seeded_id("e5"));
    assert!(
        find_pull_request_by_provider_repository_and_number(&mut connection, &repository_id, 23,)
            .expect("absent natural key lookup")
            .is_none()
    );
    let mut duplicate = pull_request(&head);
    duplicate.id = crate::sql_support::seeded_id("07");
    duplicate.remote_pull_request_id = "pr-23".to_string();
    upsert_pull_request(&mut connection, &duplicate).expect("duplicate number fixture");
    assert!(
        find_pull_request_by_provider_repository_and_number(&mut connection, &repository_id, 22,)
            .is_err()
    );
}

#[test]
fn reopened_store_reads_untouched_review_preferences() {
    let directory = scratch();
    let path = store::sql_database_path(directory.path());
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    assert_eq!(
        review_density(&mut connection, &scope().provider_account_id)
            .expect("fresh density lookup"),
        None
    );
    assert!(
        load_review_node_expansions(&mut connection, &scope(), 0)
            .expect("fresh expansion lookup")
            .is_none()
    );
    drop(connection);
    let mut reopened = store::open_migrated(&path).expect("fresh store reopened");
    assert_eq!(
        review_density(&mut reopened, &scope().provider_account_id)
            .expect("reopened density lookup"),
        None
    );
    assert!(
        load_review_node_expansions(&mut reopened, &scope(), 0)
            .expect("reopened expansion lookup")
            .is_none()
    );
}

#[test]
fn publication_aba_and_reinsert_lifetime_refuse_old_baselines() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let original = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("original baseline");
    let middle = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("middle baseline");
    publish_review_analysis(
        &mut connection,
        &middle,
        &analysis(),
        &inventory(),
        &capture("release"),
        BASE_TIMESTAMP + 1,
    )
    .expect("middle comparison publishes");
    let restored = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("restored baseline");
    publish_review_analysis(
        &mut connection,
        &restored,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP + 2,
    )
    .expect("restored comparison publishes");
    assert!(
        publish_review_analysis(
            &mut connection,
            &original,
            &analysis(),
            &inventory(),
            &capture("main"),
            BASE_TIMESTAMP + 3,
        )
        .is_err()
    );
    let before_reinsert = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("pre-reinsert baseline");
    let record = pull_request(&head);
    diesel::delete(store::sql_schema::pull_request::table.find(&record.id))
        .execute(&mut connection)
        .expect("pull request deleted");
    upsert_pull_request(&mut connection, &record).expect("pull request reinserted");
    assert!(
        publish_review_analysis(
            &mut connection,
            &before_reinsert,
            &analysis(),
            &inventory(),
            &capture("main"),
            BASE_TIMESTAMP + 4,
        )
        .is_err()
    );
}

#[test]
fn publication_rejects_stale_target_ref_tip_and_effective_base() {
    for field in ["ref", "tip", "base"] {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        let head = seeded_oid("b2");
        seed_chain(&mut connection, &head);
        let stale = snapshot_review_publication(&mut connection, &publication_selector())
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
        let winner = snapshot_review_publication(&mut connection, &publication_selector())
            .expect("winner baseline");
        publish_review_analysis(
            &mut connection,
            &winner,
            &analysis_for(&winner_scope),
            &inventory_for(&winner_scope),
            &winner_capture,
            BASE_TIMESTAMP + 1,
        )
        .expect("winner capture publishes");
        assert!(
            publish_review_analysis(
                &mut connection,
                &stale,
                &analysis(),
                &inventory(),
                &capture("main"),
                BASE_TIMESTAMP + 2,
            )
            .is_err()
        );
    }
}

#[test]
fn publication_comparison_reinsert_and_head_move_refuse_old_baselines() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let initial = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("initial baseline");
    publish_review_analysis(
        &mut connection,
        &initial,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("initial publication");
    let old_projection = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("pre-delete baseline");
    diesel::delete(store::sql_schema::pull_request_review_comparison::table)
        .execute(&mut connection)
        .expect("comparison deleted");
    let recreated = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("expected absence baseline");
    publish_review_analysis(
        &mut connection,
        &recreated,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP + 1,
    )
    .expect("comparison recreated");
    assert!(
        publish_review_analysis(
            &mut connection,
            &old_projection,
            &analysis(),
            &inventory(),
            &capture("main"),
            BASE_TIMESTAMP + 2,
        )
        .is_err()
    );
    let old_head = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("pre-head-move baseline");
    advance_pull_request_head(
        &mut connection,
        &crate::sql_support::seeded_id("e5"),
        &seeded_oid("c3"),
        BASE_TIMESTAMP + 3,
    )
    .expect("head moved");
    assert!(
        publish_review_analysis(
            &mut connection,
            &old_head,
            &analysis(),
            &inventory(),
            &capture("main"),
            BASE_TIMESTAMP + 4,
        )
        .is_err()
    );
}

#[test]
fn publication_existing_projection_delete_refuses_old_baseline_without_mutation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let review_scope = scope();
    let initial = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("initial baseline");
    publish_review_analysis(
        &mut connection,
        &initial,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("initial publication");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: review_scope.clone(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("initial override");
    let stale = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("existing projection baseline");
    let state_before_delete = store::sql_schema::pull_request_review_publication_state::table
        .find(&review_scope.pull_request_id)
        .select(PersistedPublicationState::as_select())
        .first(&mut connection)
        .expect("publication state before deletion");
    diesel::delete(
        store::sql_schema::pull_request_review_comparison::table
            .find(&review_scope.pull_request_id),
    )
    .execute(&mut connection)
    .expect("comparison deleted");
    let comparison_after_delete: Option<PersistedReviewComparison> =
        store::sql_schema::pull_request_review_comparison::table
            .find(&review_scope.pull_request_id)
            .select(PersistedReviewComparison::as_select())
            .first(&mut connection)
            .optional()
            .expect("comparison after deletion");
    let analysis_after_delete = store::sql_schema::review_analysis::table
        .select(PersistedReviewAnalysis::as_select())
        .first(&mut connection)
        .expect("analysis after deletion");
    let expansions_after_delete = store::sql_schema::review_analysis_node_expansion::table
        .order(store::sql_schema::review_analysis_node_expansion::id.asc())
        .select(PersistedReviewExpansion::as_select())
        .load(&mut connection)
        .expect("overrides after deletion");
    let state_after_delete = store::sql_schema::pull_request_review_publication_state::table
        .find(&review_scope.pull_request_id)
        .select(PersistedPublicationState::as_select())
        .first(&mut connection)
        .expect("publication state after deletion");
    assert_eq!(
        state_after_delete.projection_generation,
        state_before_delete.projection_generation + 1
    );
    let error = publish_review_analysis(
        &mut connection,
        &stale,
        &analysis(),
        &inventory(),
        &capture("release"),
        BASE_TIMESTAMP + 1,
    )
    .expect_err("deleted projection must stale the existing baseline");
    assert!(matches!(
        error,
        shared_errors::Error::Validation { reason } if reason == STALE_CAPTURE_REASON
    ));
    assert_eq!(
        store::sql_schema::pull_request_review_comparison::table
            .find(&review_scope.pull_request_id)
            .select(PersistedReviewComparison::as_select())
            .first(&mut connection)
            .optional()
            .expect("comparison after stale publication"),
        comparison_after_delete
    );
    assert_eq!(
        store::sql_schema::review_analysis::table
            .select(PersistedReviewAnalysis::as_select())
            .first(&mut connection)
            .expect("analysis after stale publication"),
        analysis_after_delete
    );
    assert_eq!(
        store::sql_schema::review_analysis_node_expansion::table
            .order(store::sql_schema::review_analysis_node_expansion::id.asc())
            .select(PersistedReviewExpansion::as_select())
            .load(&mut connection)
            .expect("overrides after stale publication"),
        expansions_after_delete
    );
    assert_eq!(
        store::sql_schema::pull_request_review_publication_state::table
            .find(&review_scope.pull_request_id)
            .select(PersistedPublicationState::as_select())
            .first(&mut connection)
            .expect("publication state after stale publication"),
        state_after_delete
    );
}

#[test]
fn publication_standalone_projection_replacement_refuses_old_baseline() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let initial = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("initial baseline");
    publish_review_analysis(
        &mut connection,
        &initial,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("initial publication");
    let stale = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("pre-replacement baseline");
    replace_current_review_comparison(&mut connection, &scope(), &capture("release"))
        .expect("standalone projection replacement");
    let comparison_after_replacement = store::sql_schema::pull_request_review_comparison::table
        .select(PersistedReviewComparison::as_select())
        .first(&mut connection)
        .expect("comparison after standalone replacement");
    let state_after_replacement = store::sql_schema::pull_request_review_publication_state::table
        .find(scope().pull_request_id)
        .select(PersistedPublicationState::as_select())
        .first(&mut connection)
        .expect("publication state after standalone replacement");
    let error = publish_review_analysis(
        &mut connection,
        &stale,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP + 1,
    )
    .expect_err("standalone projection replacement must stale the baseline");
    assert!(matches!(
        error,
        shared_errors::Error::Validation { reason } if reason == STALE_CAPTURE_REASON
    ));
    assert_eq!(
        store::sql_schema::pull_request_review_comparison::table
            .select(PersistedReviewComparison::as_select())
            .first(&mut connection)
            .expect("comparison after stale publication"),
        comparison_after_replacement
    );
    assert_eq!(
        store::sql_schema::pull_request_review_publication_state::table
            .find(scope().pull_request_id)
            .select(PersistedPublicationState::as_select())
            .first(&mut connection)
            .expect("publication state after stale publication"),
        state_after_replacement
    );
}

#[test]
fn publication_absence_recreate_aba_refuses_old_baseline() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let review_scope = scope();
    let absent = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("absent projection baseline");
    replace_current_review_comparison(&mut connection, &review_scope, &capture("main"))
        .expect("projection recreated");
    let state_before_delete = store::sql_schema::pull_request_review_publication_state::table
        .find(&review_scope.pull_request_id)
        .select(PersistedPublicationState::as_select())
        .first(&mut connection)
        .expect("publication state before recreated deletion");
    diesel::delete(
        store::sql_schema::pull_request_review_comparison::table
            .find(&review_scope.pull_request_id),
    )
    .execute(&mut connection)
    .expect("recreated projection deleted");
    let state_after_delete = store::sql_schema::pull_request_review_publication_state::table
        .find(&review_scope.pull_request_id)
        .select(PersistedPublicationState::as_select())
        .first(&mut connection)
        .expect("publication state after recreated deletion");
    assert_eq!(
        state_after_delete.projection_generation,
        state_before_delete.projection_generation + 1
    );
    let error = publish_review_analysis(
        &mut connection,
        &absent,
        &analysis(),
        &inventory(),
        &capture("release"),
        BASE_TIMESTAMP,
    )
    .expect_err("absence ABA must stale the original baseline");
    assert!(matches!(
        error,
        shared_errors::Error::Validation { reason } if reason == STALE_CAPTURE_REASON
    ));
    assert!(
        store::sql_schema::pull_request_review_comparison::table
            .find(&review_scope.pull_request_id)
            .select(PersistedReviewComparison::as_select())
            .first(&mut connection)
            .optional()
            .expect("comparison after absence ABA refusal")
            .is_none()
    );
    assert_eq!(
        store::sql_schema::pull_request_review_publication_state::table
            .find(&review_scope.pull_request_id)
            .select(PersistedPublicationState::as_select())
            .first(&mut connection)
            .expect("publication state after absence ABA refusal"),
        state_after_delete
    );
}

#[test]
fn current_review_analysis_scope_requires_a_current_owned_projection() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let selector = publication_selector();
    assert!(
        current_review_analysis_scope(&mut connection, &selector)
            .expect("absent projection scope lookup")
            .is_none()
    );
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("current projection saved");
    assert_eq!(
        current_review_analysis_scope(&mut connection, &selector)
            .expect("current projection scope lookup"),
        Some(scope())
    );
    let mut closed = pull_request(&head);
    closed.state = PullRequestState::Closed;
    closed.fetched_at = BASE_TIMESTAMP + 1;
    upsert_pull_request(&mut connection, &closed).expect("pull request closed");
    assert_eq!(
        current_review_analysis_scope(&mut connection, &selector)
            .expect("closed projection scope lookup"),
        Some(scope())
    );
    advance_pull_request_head(
        &mut connection,
        &crate::sql_support::seeded_id("e5"),
        &seeded_oid("c3"),
        BASE_TIMESTAMP,
    )
    .expect("head advanced");
    assert!(
        current_review_analysis_scope(&mut connection, &selector)
            .expect("stale projection scope lookup")
            .is_none()
    );
    let mut moved_account = provider_account();
    moved_account.id = crate::sql_support::seeded_id("f6");
    moved_account.remote_account_id = "4712".to_string();
    moved_account.login = Some("octocat-moved".to_string());
    store::upsert_provider_account(&mut connection, &moved_account)
        .expect("moved account registered");
    diesel::update(
        store::sql_schema::provider_repository::table.find(crate::sql_support::seeded_id("d4")),
    )
    .set(store::sql_schema::provider_repository::provider_account_id.eq(&moved_account.id))
    .execute(&mut connection)
    .expect("repository ownership moved");
    assert!(current_review_analysis_scope(&mut connection, &selector).is_err());
}

#[test]
fn publication_post_replacement_failure_leaves_rows_and_overrides_unchanged() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let initial = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("initial baseline");
    publish_review_analysis(
        &mut connection,
        &initial,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("initial publication");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::File { file_id: "file-unavailable".to_string() },
            expanded: true,
        },
    )
    .expect("initial override");
    let before_comparison = store::sql_schema::pull_request_review_comparison::table
        .select(PersistedReviewComparison::as_select())
        .first(&mut connection)
        .expect("comparison before failed publication");
    let before_analysis = store::sql_schema::review_analysis::table
        .select(PersistedReviewAnalysis::as_select())
        .first(&mut connection)
        .expect("analysis before failed publication");
    let before_state = store::sql_schema::pull_request_review_publication_state::table
        .find(scope().pull_request_id)
        .select(PersistedPublicationState::as_select())
        .first(&mut connection)
        .expect("publication state before failed publication");
    let before_failure = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("failure baseline");
    connection
        .batch_execute(
            "CREATE TRIGGER review_analysis_publish_failure BEFORE INSERT ON review_analysis \
             BEGIN SELECT RAISE(ABORT, 'forced publication failure'); END",
        )
        .expect("failure trigger installed");
    assert!(
        publish_review_analysis(
            &mut connection,
            &before_failure,
            &analysis(),
            &inventory(),
            &capture("release"),
            BASE_TIMESTAMP + 1,
        )
        .is_err()
    );
    assert_eq!(
        store::sql_schema::pull_request_review_comparison::table
            .select(PersistedReviewComparison::as_select())
            .first(&mut connection)
            .expect("comparison after failed publication"),
        before_comparison
    );
    assert_eq!(
        store::sql_schema::review_analysis::table
            .select(PersistedReviewAnalysis::as_select())
            .first(&mut connection)
            .expect("analysis after failed publication"),
        before_analysis
    );
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope(), 0)
            .expect("overrides after failed publication")
            .expect("current overrides after failed publication"),
        vec![ReviewNodeId::File { file_id: "file-unavailable".to_string() }]
    );
    assert_eq!(
        store::sql_schema::pull_request_review_publication_state::table
            .find(scope().pull_request_id)
            .select(PersistedPublicationState::as_select())
            .first(&mut connection)
            .expect("publication state after failed publication"),
        before_state
    );
}

#[test]
fn publication_ownership_move_refuses_the_pre_acquisition_baseline() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let baseline = snapshot_review_publication(&mut connection, &publication_selector())
        .expect("ownership baseline");
    let mut moved_account = provider_account();
    moved_account.id = crate::sql_support::seeded_id("f6");
    moved_account.remote_account_id = "4712".to_string();
    moved_account.login = Some("octocat-moved".to_string());
    store::upsert_provider_account(&mut connection, &moved_account)
        .expect("moved account registered");
    diesel::update(
        store::sql_schema::provider_repository::table.find(crate::sql_support::seeded_id("d4")),
    )
    .set(store::sql_schema::provider_repository::provider_account_id.eq(&moved_account.id))
    .execute(&mut connection)
    .expect("repository ownership moved");
    assert!(
        publish_review_analysis(
            &mut connection,
            &baseline,
            &analysis(),
            &inventory(),
            &capture("main"),
            BASE_TIMESTAMP + 1,
        )
        .is_err()
    );
}

#[test]
fn provider_page_close_with_same_head_keeps_current_analysis_and_override() {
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
                facts: Default::default(),

                display: Default::default(),
            }],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + 2,
        },
    )
    .expect("provider page ingested");
    assert_eq!(
        get_review_analysis(&mut connection, &scope()).expect("closed lookup"),
        Some(analysis())
    );
    assert_eq!(
        current_review_analysis_scope(&mut connection, &publication_selector())
            .expect("closed scope lookup"),
        Some(scope())
    );
    let expanded = load_review_node_expansions(&mut connection, &scope(), 0)
        .expect("closed expansion lookup")
        .expect("closed analysis exists");
    assert_eq!(expanded.len(), 1);
    assert!(expanded.contains(&ReviewNodeId::File { file_id: "file-unavailable".to_string() }));
    use store::sql_schema::{review_analysis, review_analysis_node_expansion};
    let valid_ids: Vec<String> = review_analysis::table
        .filter(review_analysis::is_valid.eq(true))
        .select(review_analysis::id)
        .load(&mut connection)
        .expect("retained closed analysis ids");
    assert_eq!(valid_ids.len(), 1);
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq_any(&valid_ids))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("retained closed override count"),
        1
    );
}

#[test]
fn inbox_close_with_same_head_keeps_current_analysis_and_override() {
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
                facts: Default::default(),

                display: Default::default(),
            },
        }],
        BASE_TIMESTAMP + 2,
    )
    .expect("inbox page applied");
    assert_eq!(
        get_review_analysis(&mut connection, &scope()).expect("closed lookup"),
        Some(analysis())
    );
    assert_eq!(
        current_review_analysis_scope(&mut connection, &publication_selector())
            .expect("closed scope lookup"),
        Some(scope())
    );
    let expanded = load_review_node_expansions(&mut connection, &scope(), 0)
        .expect("closed expansion lookup")
        .expect("closed analysis exists");
    assert_eq!(expanded.len(), 1);
    assert!(expanded.contains(&ReviewNodeId::File { file_id: "file-unavailable".to_string() }));
    use store::sql_schema::{review_analysis, review_analysis_node_expansion};
    let valid_ids: Vec<String> = review_analysis::table
        .filter(review_analysis::is_valid.eq(true))
        .select(review_analysis::id)
        .load(&mut connection)
        .expect("retained closed analysis ids");
    assert_eq!(valid_ids.len(), 1);
    assert_eq!(
        review_analysis_node_expansion::table
            .filter(review_analysis_node_expansion::review_analysis_id.eq_any(&valid_ids))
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
    let a_expansions = load_review_node_expansions(&mut connection, &scope(), 0)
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
        load_review_node_expansions(&mut connection, &scope_b, 0)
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
        load_review_node_expansions(&mut connection, &scope(), 0)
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
        load_review_node_expansions(&mut reopened, &scope(), 0)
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
        load_review_node_expansions(&mut reopened, &scope(), 0)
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
    assert!(load_review_node_expansions(&mut reopened, &scope(), 0).is_err());
}

#[test]
fn last_stack_section_expansion_uses_index_without_decoding_any_page() {
    use store::sql_schema::review_analysis_chunk;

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
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(&mut connection, &analysis, &inventory, &capture("main"), BASE_TIMESTAMP)
        .expect("analysis saved");
    let last_ordinal = i32::try_from(STACK_COUNT - 1).expect("last ordinal fits");
    let corrupted = diesel::update(review_analysis_chunk::table)
        .set((
            review_analysis_chunk::payload.eq(vec![b'{', b'}']),
            review_analysis_chunk::payload_bytes.eq(2),
        ))
        .execute(&mut connection)
        .expect("corrupt all chunks");
    assert_eq!(corrupted, STACK_COUNT);
    store::take_review_analysis_page_decode_count();
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest { scope: scope(), node_id: node_id.clone(), expanded: true },
    )
    .expect("last stack section expanded");
    assert_eq!(store::take_review_analysis_page_decode_count(), 0);
    assert_eq!(
        load_review_node_expansions(
            &mut connection,
            &scope(),
            u32::try_from(last_ordinal).expect("ordinal fits")
        )
        .expect("expansions read")
        .expect("analysis exists"),
        vec![node_id]
    );
    assert_eq!(store::take_review_analysis_page_decode_count(), 0);
}

#[test]
fn section_toggle_validates_by_index_with_an_unreadable_page() {
    use store::sql_schema::review_analysis_chunk;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &section_analysis(),
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("section analysis saved");
    let corrupted = diesel::update(review_analysis_chunk::table)
        .set((
            review_analysis_chunk::payload.eq(vec![b'{', b'}']),
            review_analysis_chunk::payload_bytes.eq(2),
        ))
        .execute(&mut connection)
        .expect("corrupt indexed page");
    assert_eq!(corrupted, 1);
    store::take_review_analysis_page_decode_count();
    let valid = ReviewNodeId::Section {
        file_id: "file-section".to_string(),
        section_id: "section-main".to_string(),
    };
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest { scope: scope(), node_id: valid.clone(), expanded: true },
    )
    .expect("indexed section toggle succeeds");
    let unknown = ReviewNodeId::Section {
        file_id: "file-section".to_string(),
        section_id: "section-unknown".to_string(),
    };
    assert!(
        set_review_node_expanded(
            &mut connection,
            &SetReviewNodeExpandedRequest { scope: scope(), node_id: unknown, expanded: true },
        )
        .is_err()
    );
    assert_eq!(store::take_review_analysis_page_decode_count(), 0);
    assert_eq!(
        load_review_node_expansions(&mut connection, &scope(), 0)
            .expect("indexed expansions read")
            .expect("current analysis exists"),
        vec![valid]
    );
}

#[test]
fn sections_migration_preserves_analysis_and_expansion_choices() {
    use store::sql_schema::{review_analysis, review_analysis_chunk, review_analysis_sections};

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &section_analysis(),
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("section analysis saved");
    let indexed: i64 = review_analysis_sections::table
        .count()
        .get_result(&mut connection)
        .expect("section index count");
    assert_eq!(indexed, 1);
    let expansions = [
        ReviewNodeId::File { file_id: "file-section".to_string() },
        ReviewNodeId::Section {
            file_id: "file-section".to_string(),
            section_id: "section-main".to_string(),
        },
    ];
    for node_id in &expansions {
        set_review_node_expanded(
            &mut connection,
            &SetReviewNodeExpandedRequest {
                scope: scope(),
                node_id: node_id.clone(),
                expanded: true,
            },
        )
        .expect("expansion saved before upgrade");
    }
    crate::sql_support::revert_after(&mut connection, SECTION_INDEX_MIGRATION_VERSION);
    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("revert sections migration");
    assert_eq!(reverted.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    let prior: i64 =
        review_analysis::table.count().get_result(&mut connection).expect("prior analysis count");
    assert_eq!(prior, 1);
    drop(connection);
    let mut connection = store::open_migrated(&store::sql_database_path(directory.path()))
        .expect("upgrade backfills sections");
    let remaining: i64 = review_analysis::table
        .count()
        .get_result(&mut connection)
        .expect("remaining analysis count");
    let chunks: i64 = review_analysis_chunk::table
        .count()
        .get_result(&mut connection)
        .expect("remaining chunk count");
    let sections: i64 = review_analysis_sections::table
        .count()
        .get_result(&mut connection)
        .expect("remaining section count");
    assert_eq!((remaining, chunks, sections), (1, 1, 1));
    let loaded = load_review_node_expansions(&mut connection, &scope(), 0)
        .expect("expansions load after upgrade")
        .expect("analysis preserved after upgrade");
    assert_eq!(loaded.len(), expansions.len());
    for node_id in &expansions {
        assert!(loaded.contains(node_id));
    }
}

#[test]
fn sections_migration_removes_analysis_with_unreadable_page() {
    use store::sql_schema::{
        review_analysis, review_analysis_chunk, review_analysis_node_expansion,
    };

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &section_analysis(),
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("section analysis saved");
    set_review_node_expanded(
        &mut connection,
        &SetReviewNodeExpandedRequest {
            scope: scope(),
            node_id: ReviewNodeId::Section {
                file_id: "file-section".to_string(),
                section_id: "section-main".to_string(),
            },
            expanded: true,
        },
    )
    .expect("section expanded");
    crate::sql_support::revert_after(&mut connection, SECTION_INDEX_MIGRATION_VERSION);
    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("revert sections migration");
    assert_eq!(reverted.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    let changed = diesel::update(review_analysis_chunk::table)
        .set((
            review_analysis_chunk::payload.eq(vec![b'{', b'}']),
            review_analysis_chunk::payload_bytes.eq(2),
        ))
        .execute(&mut connection)
        .expect("corrupt stored page");
    assert_eq!(changed, 1);
    drop(connection);
    let mut connection = store::open_migrated(&store::sql_database_path(directory.path()))
        .expect("upgrade removes corrupt analysis");
    let analyses: i64 =
        review_analysis::table.count().get_result(&mut connection).expect("analyses");
    let expansions: i64 = review_analysis_node_expansion::table
        .count()
        .get_result(&mut connection)
        .expect("expansions");
    assert_eq!((analyses, expansions), (0, 0));
}

#[test]
fn sections_backfill_preserves_analysis_with_malformed_manifest() {
    use store::sql_schema::{review_analysis, review_analysis_chunk};

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &section_analysis(),
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("section analysis saved");
    crate::sql_support::revert_after(&mut connection, SECTION_INDEX_MIGRATION_VERSION);
    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("revert sections migration");
    assert_eq!(reverted.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    let applied =
        connection.run_next_migration(store::MIGRATIONS).expect("apply sections migration");
    assert_eq!(applied.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    let analysis_id: String = review_analysis::table
        .select(review_analysis::id)
        .first(&mut connection)
        .expect("saved analysis id");
    let changed = diesel::update(review_analysis::table)
        .set((
            review_analysis::payload.eq(MALFORMED_SECTION_MANIFEST.to_vec()),
            review_analysis::payload_bytes
                .eq(i32::try_from(MALFORMED_SECTION_MANIFEST.len()).expect("manifest size fits")),
        ))
        .execute(&mut connection)
        .expect("corrupt stored manifest");
    assert_eq!(changed, 1);

    let error = store::backfill_review_analysis_sections(&mut connection)
        .expect_err("malformed manifest must stop the backfill");
    assert!(matches!(
        error,
        shared_errors::Error::Store { operation, table, detail }
            if operation == SECTION_BACKFILL_OPERATION
                && table == "review_analysis"
                && detail.contains(SECTION_BACKFILL_CORRUPTION)
                && detail.contains(&analysis_id)
    ));
    let analyses: i64 =
        review_analysis::table.count().get_result(&mut connection).expect("analysis count");
    let chunks: i64 =
        review_analysis_chunk::table.count().get_result(&mut connection).expect("chunk count");
    let payload: Vec<u8> = review_analysis::table
        .select(review_analysis::payload)
        .first(&mut connection)
        .expect("preserved manifest");
    assert_eq!((analyses, chunks), (1, 1));
    assert_eq!(payload.as_slice(), MALFORMED_SECTION_MANIFEST);
}

#[test]
fn sections_backfill_is_idempotent_after_interruption() {
    use store::sql_schema::review_analysis_sections;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &section_analysis(),
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("section analysis saved");
    crate::sql_support::revert_after(&mut connection, SECTION_INDEX_MIGRATION_VERSION);
    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("revert sections migration");
    assert_eq!(reverted.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    let applied =
        connection.run_next_migration(store::MIGRATIONS).expect("apply sections migration");
    assert_eq!(applied.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    store::backfill_review_analysis_sections(&mut connection).expect("first backfill");
    connection.batch_execute("PRAGMA user_version = 0").expect("simulate interrupted marker");
    store::backfill_review_analysis_sections(&mut connection).expect("repeated backfill");
    let sections: i64 =
        review_analysis_sections::table.count().get_result(&mut connection).expect("section count");
    assert_eq!(sections, 1);
}

#[test]
fn sections_backfill_does_not_rescan_analysis_without_sections() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis without sections saved");
    crate::sql_support::revert_after(&mut connection, SECTION_INDEX_MIGRATION_VERSION);
    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("revert sections migration");
    assert_eq!(reverted.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    let applied =
        connection.run_next_migration(store::MIGRATIONS).expect("apply sections migration");
    assert_eq!(applied.to_string(), SECTION_INDEX_MIGRATION_VERSION);
    store::take_review_analysis_page_decode_count();
    store::backfill_review_analysis_sections(&mut connection).expect("first backfill");
    assert_eq!(store::take_review_analysis_page_decode_count(), 1);
    store::backfill_review_analysis_sections(&mut connection).expect("completed backfill");
    assert_eq!(store::take_review_analysis_page_decode_count(), 0);
}

#[test]
fn restored_large_invalid_head_backlog_prunes_in_bounded_batches() {
    use diesel::sql_types::{BigInt, Text};
    use store::sql_schema::review_analysis;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let review_scope = scope();
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(
        &mut connection,
        &review_scope,
        &capture_for(&review_scope, "main", BASE_TIMESTAMP),
    )
    .expect("initial comparison saved");

    let insert = format!(
        "WITH RECURSIVE sequence(value) AS (\
             SELECT 1 UNION ALL SELECT value + 1 FROM sequence \
             WHERE value < {RESTORED_INVALID_HEAD_COUNT}\
         ) \
         INSERT INTO review_analysis (\
             id, provider_account_id, provider_repository_id, pull_request_id, \
             effective_base_oid, head_oid, schema_version, is_valid, payload, \
             payload_bytes, reconciliation_digest, candidate_metadata, saved_at, \
             invalidated_at, generation, order_rule_digest\
         ) \
         SELECT printf('%032x', value), ?, ?, ?, ?, printf('%040x', value), \
             ?, 0, x'7b7d', 2, ?, '{{}}', ?, ? + value, \
             printf('%032x', value), '' \
         FROM sequence"
    );
    diesel::sql_query(insert)
        .bind::<Text, _>(&review_scope.provider_account_id)
        .bind::<Text, _>(&review_scope.provider_repository_id)
        .bind::<Text, _>(&review_scope.pull_request_id)
        .bind::<Text, _>(&review_scope.base_oid)
        .bind::<Text, _>(REVIEW_ANALYSIS_SCHEMA_VERSION)
        .bind::<Text, _>(DIGEST)
        .bind::<BigInt, _>(BASE_TIMESTAMP)
        .bind::<BigInt, _>(BASE_TIMESTAMP)
        .execute(&mut connection)
        .expect("restored invalid analyses inserted");
    let seeded: i64 = review_analysis::table
        .filter(review_analysis::pull_request_id.eq(&review_scope.pull_request_id))
        .filter(review_analysis::is_valid.eq(false))
        .count()
        .get_result(&mut connection)
        .expect("seeded invalid analysis count");
    assert_eq!(seeded, RESTORED_INVALID_HEAD_COUNT);
    drop(connection);

    let mut connection = open_in(directory.path());
    let restored: i64 = review_analysis::table
        .filter(review_analysis::pull_request_id.eq(&review_scope.pull_request_id))
        .filter(review_analysis::is_valid.eq(false))
        .count()
        .get_result(&mut connection)
        .expect("restored invalid analysis count");
    assert_eq!(restored, RESTORED_INVALID_HEAD_COUNT);
    replace_current_review_comparison(
        &mut connection,
        &review_scope,
        &capture_for(&review_scope, "main", BASE_TIMESTAMP + RESTORED_INVALID_HEAD_COUNT + 1),
    )
    .expect("restored invalid analyses pruned");

    let retained_heads: Vec<String> = review_analysis::table
        .filter(review_analysis::pull_request_id.eq(&review_scope.pull_request_id))
        .filter(review_analysis::is_valid.eq(false))
        .order(review_analysis::invalidated_at.desc())
        .select(review_analysis::head_oid)
        .load(&mut connection)
        .expect("retained invalid heads");
    assert_eq!(
        i64::try_from(retained_heads.len()).expect("retained head count fits"),
        RETAINED_INVALID_HEAD_COUNT
    );
    assert_eq!(
        retained_heads,
        (RESTORED_INVALID_HEAD_COUNT - RETAINED_INVALID_HEAD_COUNT + 1
            ..=RESTORED_INVALID_HEAD_COUNT)
            .rev()
            .map(|value| format!("{value:040x}"))
            .collect::<Vec<_>>()
    );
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
        load_review_node_expansions(&mut connection, &review_scope, 0)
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
        load_review_node_expansions(&mut connection, &review_scope, 0)
            .expect("post-boundary valid-retention expansion lookup")
            .is_none(),
        "the unchanged open scope must lose expansions only after the row cascade"
    );
}

#[test]
fn configured_review_teammates_are_bounded_on_write_and_read() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    store::upsert_provider_account(&mut connection, &account).expect("account saved");
    let oversized: Vec<String> = (0..=store::MAX_CONFIGURED_REVIEW_TEAMMATES)
        .map(|index| format!("teammate-{index:03}"))
        .collect();
    assert!(oversized.len() >= store::MAX_CONFIGURED_REVIEW_TEAMMATES + TEAMMATE_OVERFLOW);
    assert!(
        replace_configured_review_teammates(&mut connection, account.id.as_str(), &oversized,)
            .is_err()
    );

    let allowed = &oversized[..store::MAX_CONFIGURED_REVIEW_TEAMMATES];
    replace_configured_review_teammates(&mut connection, account.id.as_str(), allowed)
        .expect("bounded teammate set saved");
    use store::sql_schema::review_analysis_configured_teammate;
    diesel::insert_into(review_analysis_configured_teammate::table)
        .values((
            review_analysis_configured_teammate::provider_account_id.eq(account.id.as_str()),
            review_analysis_configured_teammate::login.eq("zz-overflow"),
        ))
        .execute(&mut connection)
        .expect("legacy overflow row inserted");

    let persisted_count: i64 = review_analysis_configured_teammate::table
        .filter(review_analysis_configured_teammate::provider_account_id.eq(account.id.as_str()))
        .count()
        .get_result(&mut connection)
        .expect("persisted teammate count");
    assert!(persisted_count > store::MAX_CONFIGURED_REVIEW_TEAMMATES as i64);
    assert!(matches!(
        list_configured_review_teammates(&mut connection, account.id.as_str()),
        Err(shared_errors::Error::Store { .. })
    ));
}

#[test]
fn v2_analysis_round_trips_relations_cohesion_ranking_and_order_rule_digest() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    let saved = related_analysis();
    assert!(!saved.relations.is_empty(), "fixture must exercise a non-empty relation list");
    assert_eq!(saved.files[0].ranking.role, ReviewRole::Isolated);
    assert_eq!(
        saved.files[0].section_tree.as_ref().expect("section tree present").sections[0]
            .ranking
            .role,
        ReviewRole::Isolated
    );
    save_review_analysis(
        &mut connection,
        &saved,
        &section_inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("v2 analysis saved");
    let loaded = get_review_analysis(&mut connection, &scope())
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

#[test]
fn rule_table_lookup_separates_a_stale_digest_from_a_cache_miss() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison projection saved");
    let effective_table = ReviewOrderRuleTable::default();
    assert!(
        get_review_analysis_manifest(&mut connection, &scope())
            .expect("empty manifest lookup")
            .is_none()
    );
    assert!(
        get_review_analysis_order_rule_digest(&mut connection, &scope())
            .expect("empty digest lookup")
            .is_none()
    );

    assert!(
        !analysis().files.is_empty(),
        "the stored fixture must carry files so the hit below is not vacuous"
    );
    save_review_analysis(
        &mut connection,
        &analysis(),
        &inventory(),
        &capture("main"),
        BASE_TIMESTAMP,
    )
    .expect("analysis saved under the default order rule table");

    let manifest = get_review_analysis_manifest(&mut connection, &scope())
        .expect("matching manifest lookup")
        .expect("matching manifest exists");
    assert_eq!(manifest.order_rule_digest, effective_table.digest());
    assert_eq!(
        get_review_analysis(&mut connection, &scope()).expect("page lookup"),
        Some(analysis())
    );

    let stale_table = mutated_order_rule_table();
    assert_ne!(
        stale_table.digest(),
        effective_table.digest(),
        "the fixture must actually change the digest to exercise staleness"
    );
    assert_ne!(
        get_review_analysis_order_rule_digest(&mut connection, &scope())
            .expect("stale digest lookup")
            .expect("stored digest exists"),
        stale_table.digest()
    );
}
