use std::sync::Arc;

use gitvane_core::provider_service::ProviderService;
use gitvane_core::review_analysis::{
    get_review_analysis_manifest, get_review_analysis_page, get_review_precompute_progress,
    project_review_file, rank_pull_request_inbox, resolve_review_pull_request_id,
};
use shared_errors::Error;
use shared_types::{
    ReviewAnalysisScope, ReviewChangeKind, ReviewFile, ReviewFileLineCoverage,
    ReviewLineUnavailableReason, ReviewNodeRanking, ReviewOrderRuleTable, ReviewPriority,
    WorkspaceReview, provider::ProviderKind,
};
use workspace_runtime::review_precompute::ReviewPrecomputeQueue;

const STORE_DIRECTORY: &str = "app";
const MISSING_CHECKOUT: &str = "/unavailable/review-checkout";
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn review(number: u64) -> WorkspaceReview {
    WorkspaceReview {
        connection_id: "missing-connection".to_owned(),
        remote_id: "missing-remote".to_owned(),
        full_path: "missing/repository".to_owned(),
        number,
    }
}

#[tokio::test]
async fn resolve_review_id_rejects_out_of_range_number_before_provider_access() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store)).expect("provider service");
    let result = resolve_review_pull_request_id(&review(0), &store, &provider).await;
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn cached_analysis_reads_and_progress_reject_out_of_range_review() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store)).expect("provider service");
    let review = review(0);
    let manifest = get_review_analysis_manifest(&review, &store, &provider).await;
    let page = get_review_analysis_page(&review, 0, &store, &provider).await;
    let progress = get_review_precompute_progress(
        &review,
        HEAD_OID,
        &store,
        &provider,
        &ReviewPrecomputeQueue::default(),
    )
    .await;
    assert!(matches!(manifest, Err(Error::Validation { .. })));
    assert!(matches!(page, Err(Error::Validation { .. })));
    assert!(matches!(progress, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn rank_inbox_with_no_connected_accounts_returns_empty_ranking() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store)).expect("provider service");
    let ranking = rank_pull_request_inbox(&store, &provider).await.expect("inbox ranking");
    assert!(ranking.rows.is_empty());
    assert!(ranking.accounts.is_empty());
}

#[test]
fn unavailable_review_file_projection_does_not_open_missing_checkout() {
    let scope = ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: "account".to_owned(),
        provider_repository_id: "repository".to_owned(),
        pull_request_id: "request".to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    let file = ReviewFile {
        id: "file".to_owned(),
        path: "src/file.rs".to_owned(),
        previous_path: None,
        review_priority: ReviewPriority::Primary,
        change_kind: ReviewChangeKind::Runtime,
        explanation: String::new(),
        line_coverage: ReviewFileLineCoverage::Unavailable {
            reason: ReviewLineUnavailableReason::ProviderOmitted,
        },
        section_tree: None,
        ranking: ReviewNodeRanking::unmeasured(0, &ReviewOrderRuleTable::default()),
    };
    let diff = project_review_file(MISSING_CHECKOUT, &scope, &file, &|| Ok(()))
        .expect("unavailable diff projection");
    assert!(diff.is_none());
}
