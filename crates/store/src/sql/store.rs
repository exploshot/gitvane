use std::collections::HashSet;

use diesel::prelude::*;
use shared_errors::{Error, Result, ReviewRepositoryRejection, SavedPrViewRejection};
use shared_types::{
    LocalPullRequestId, LocalRepositoryIdentity, PrQuery, ReviewAnalysis, ReviewAnalysisInventory,
    ReviewAnalysisPage, ReviewAnalysisScope, ReviewDensity, SetReviewDensityRequest,
    SetReviewNodeExpandedRequest, SetReviewNodesExpandedRequest,
};

use crate::sql::error::{
    SqlTransactionError, immediate_transaction, unwrap_transaction, write_transaction,
};
use crate::sql::filter::{SavedPrViewLoad, SavedPrViewRecord};
use crate::sql::limits::SAVED_PR_VIEW_LIST_LIMIT;
use crate::sql::presets;
use crate::sql::pull_request_sync::{
    self, PullRequestPage, PullRequestPageOutcome, PullRequestSyncScope, PullRequestSyncState,
};
use crate::sql::records::{
    DraftCommentRecord, LocalPullRequestProjectionRecord, ProviderAccountRecord,
    ProviderRepositoryListing, ProviderRepositoryRecord, PullRequestRecord, PullRequestReviewer,
    RepositoryProviderLinkOutcome, RepositoryProviderLinkRecord, RepositoryRecord,
    ReviewDraftRecord, StoredDraftComment, WorktreeRecord,
};
use crate::sql::repositories::draft_comment::DraftCommentRepository;
use crate::sql::repositories::local_pull_request_projection::LocalPullRequestProjectionRepository;
use crate::sql::repositories::pr_query::{
    PrQueryRepository, SavedPrViewMatchCount, SavedPrViewMatches, StackBranchIndex,
};
use crate::sql::repositories::provider_account::ProviderAccountRepository;
use crate::sql::repositories::provider_repository::ProviderRepositoryRepository;
use crate::sql::repositories::pull_request::{HeadReconciliation, PullRequestRepository};
use crate::sql::repositories::pull_request_reviewer::PullRequestReviewerRepository;
use crate::sql::repositories::repository::RepositoryRepository;
use crate::sql::repositories::repository_provider_link::RepositoryProviderLinkRepository;
use crate::sql::repositories::review_analysis::{
    self, ReviewComparisonCapture, ReviewPublicationBaseline, ReviewPublicationSelector,
};
use crate::sql::repositories::review_draft::ReviewDraftRepository;
use crate::sql::repositories::saved_pr_view::SavedPrViewRepository;
use crate::sql::repositories::worktree::WorktreeRepository;
use crate::sql::tables::PROVIDER_REPOSITORY_TABLE;
#[cfg(feature = "test-fixtures")]
use crate::sql::tables::REPOSITORY_TABLE;
use crate::sql::tables::{
    DRAFT_COMMENT_TABLE, LOCAL_PULL_REQUEST_PROJECTION_TABLE, PROVIDER_ACCOUNT_TABLE,
    PULL_REQUEST_SYNC_STATE_TABLE, PULL_REQUEST_TABLE, REPOSITORY_PROVIDER_LINK_TABLE,
    REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE, REVIEW_ANALYSIS_NODE_EXPANSION_TABLE,
    REVIEW_ANALYSIS_SETTINGS_TABLE, REVIEW_ANALYSIS_TABLE, REVIEW_DRAFT_TABLE, SAVED_PR_VIEW_TABLE,
    WORKTREE_TABLE,
};
use crate::sql::types::{
    AnchorState, CommitOid, LocalDirectoryPath, ProviderHost, PullRequestSyncFailure, RecordId,
    ReviewDraftState, StoredProviderKind,
};

#[cfg(feature = "test-fixtures")]
const UPSERT_REPOSITORY_OPERATION: &str = "store_upsert_repository";
const UPSERT_WORKTREE_OPERATION: &str = "store_upsert_worktree";
const UPSERT_PROVIDER_ACCOUNT_OPERATION: &str = "store_upsert_provider_account";
const CACHE_PROVIDER_REPOSITORY_OPERATION: &str = "store_cache_provider_repository";
#[cfg(feature = "test-fixtures")]
const UPSERT_PROVIDER_REPOSITORY_OPERATION: &str = "store_upsert_provider_repository";
const RENAME_PROVIDER_REPOSITORY_OPERATION: &str = "store_rename_provider_repository";
const SUPERSEDE_PROVIDER_REPOSITORY_OPERATION: &str = "store_supersede_provider_repository";
const PERSIST_REPOSITORY_PROVIDER_LINK_OPERATION: &str = "store_persist_repository_provider_link";
const REMOVE_REPOSITORY_PROVIDER_LINK_OPERATION: &str = "store_remove_repository_provider_link";
const RELINK_REPOSITORY_PROVIDER_LINK_OPERATION: &str = "store_relink_repository_provider_link";
const EXPECTED_REPOSITORY_PROVIDER_LINK_CHANGED: &str =
    "repository provider link changed during automatic relink";
const UPSERT_PULL_REQUEST_OPERATION: &str = "store_upsert_pull_request";
const ADVANCE_HEAD_OPERATION: &str = "store_advance_pull_request_head";
const SAVE_REVIEW_DRAFT_OPERATION: &str = "store_save_review_draft";
const APPEND_DRAFT_COMMENT_OPERATION: &str = "store_append_draft_comment";
const TRANSITION_REVIEW_DRAFT_STATE_OPERATION: &str = "store_transition_review_draft_state";
const DISCARD_REVIEW_DRAFT_OPERATION: &str = "store_discard_review_draft";
const DISCARD_STATE_CONFLICT: &str = "only a drafting or unconfirmed review draft can be discarded";
const BEGIN_REVIEW_DRAFT_SUBMISSION_OPERATION: &str = "store_begin_review_draft_submission";
const SUBMISSION_PULL_REQUEST_CHANGED: &str = "review draft pull request changed during submission";
const RECOVER_INTERRUPTED_REVIEW_DRAFT_SUBMISSIONS_OPERATION: &str =
    "store_recover_interrupted_review_draft_submissions";
const DELETE_DRAFT_COMMENT_OPERATION: &str = "store_delete_draft_comment";
const RELOCATE_DRAFT_COMMENT_OPERATION: &str = "store_relocate_draft_comment";
const RELOCATE_DRAFT_COMMENT_IF_CURRENT_OPERATION: &str = "store_relocate_draft_comment_if_current";
const UPSERT_SAVED_PR_VIEW_OPERATION: &str = "store_upsert_saved_pr_view";
const SEED_DEFAULT_PRESETS_OPERATION: &str = "store_seed_default_presets";
const SEED_DEFAULT_PRESETS_ONCE_OPERATION: &str = "store_seed_default_presets_once";
const SAVED_PR_VIEW_NOT_FOUND: &str = "saved pr view was not found";
const DELETE_SAVED_PR_VIEW_OPERATION: &str = "store_delete_saved_pr_view";
const REORDER_SAVED_PR_VIEWS_OPERATION: &str = "store_reorder_saved_pr_views";
const SAVED_PR_VIEW_LIMIT_UNREPRESENTABLE: &str =
    "saved view account limit is unrepresentable as usize";
const REPLACE_REVIEW_COMPARISON_OPERATION: &str = "store_replace_review_comparison";
const SAVE_REVIEW_ANALYSIS_OPERATION: &str = "store_save_review_analysis";
const PUBLISH_REVIEW_ANALYSIS_OPERATION: &str = "store_publish_review_analysis";
const SET_REVIEW_DENSITY_OPERATION: &str = "store_set_review_density";
const REPLACE_REVIEW_TEAMMATES_OPERATION: &str = "store_replace_review_teammates";
const SET_REVIEW_NODE_EXPANDED_OPERATION: &str = "store_set_review_node_expanded";
const UPSERT_LOCAL_PULL_REQUEST_PROJECTION_OPERATION: &str =
    "store_upsert_local_pull_request_projection";
const DELETE_LOCAL_PULL_REQUEST_PROJECTION_OPERATION: &str =
    "store_delete_local_pull_request_projection";
const AMBIGUOUS_PROVIDER_REPOSITORY_PATH: &str =
    "provider repository path matches multiple rows in one account";

pub fn upsert_local_pull_request_projection(
    connection: &mut SqliteConnection,
    projection: &LocalPullRequestProjectionRecord,
) -> Result<()> {
    write_transaction(
        connection,
        UPSERT_LOCAL_PULL_REQUEST_PROJECTION_OPERATION,
        LOCAL_PULL_REQUEST_PROJECTION_TABLE,
        |connection| LocalPullRequestProjectionRepository::upsert(connection, projection),
    )
}

pub fn upsert_local_pull_request_projection_if_unchanged(
    connection: &mut SqliteConnection,
    projection: &LocalPullRequestProjectionRecord,
    expected: Option<&LocalPullRequestProjectionRecord>,
) -> Result<bool> {
    write_transaction(
        connection,
        UPSERT_LOCAL_PULL_REQUEST_PROJECTION_OPERATION,
        LOCAL_PULL_REQUEST_PROJECTION_TABLE,
        |connection| {
            LocalPullRequestProjectionRepository::upsert_if_unchanged(
                connection, projection, expected,
            )
        },
    )
}

pub fn get_local_pull_request_projection(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    id: &LocalPullRequestId,
) -> Result<Option<LocalPullRequestProjectionRecord>> {
    LocalPullRequestProjectionRepository::get(connection, repository_identity, id)
}

pub fn list_local_pull_request_projections(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
) -> Result<Vec<LocalPullRequestProjectionRecord>> {
    LocalPullRequestProjectionRepository::list(connection, repository_identity)
}

pub fn delete_local_pull_request_projection(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    id: &LocalPullRequestId,
) -> Result<bool> {
    write_transaction(
        connection,
        DELETE_LOCAL_PULL_REQUEST_PROJECTION_OPERATION,
        LOCAL_PULL_REQUEST_PROJECTION_TABLE,
        |connection| {
            LocalPullRequestProjectionRepository::delete(connection, repository_identity, id)
        },
    )
}

pub fn delete_local_pull_request_projection_if_unchanged(
    connection: &mut SqliteConnection,
    projection: &LocalPullRequestProjectionRecord,
) -> Result<bool> {
    write_transaction(
        connection,
        DELETE_LOCAL_PULL_REQUEST_PROJECTION_OPERATION,
        LOCAL_PULL_REQUEST_PROJECTION_TABLE,
        |connection| {
            LocalPullRequestProjectionRepository::delete_if_unchanged(connection, projection)
        },
    )
}

pub fn replace_current_review_comparison(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    capture: &ReviewComparisonCapture,
) -> Result<()> {
    write_transaction(
        connection,
        REPLACE_REVIEW_COMPARISON_OPERATION,
        REVIEW_ANALYSIS_TABLE,
        |connection| review_analysis::replace_current_review_comparison(connection, scope, capture),
    )
}

pub fn save_review_analysis(
    connection: &mut SqliteConnection,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<()> {
    write_transaction(
        connection,
        SAVE_REVIEW_ANALYSIS_OPERATION,
        REVIEW_ANALYSIS_TABLE,
        |connection| {
            review_analysis::save_review_analysis(
                connection, analysis, inventory, capture, saved_at,
            )
        },
    )
}

pub fn snapshot_review_publication(
    connection: &mut SqliteConnection,
    selector: &ReviewPublicationSelector,
) -> Result<ReviewPublicationBaseline> {
    review_analysis::snapshot_review_publication(connection, selector)
}

pub fn publish_review_analysis(
    connection: &mut SqliteConnection,
    baseline: &ReviewPublicationBaseline,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<()> {
    write_transaction(
        connection,
        PUBLISH_REVIEW_ANALYSIS_OPERATION,
        REVIEW_ANALYSIS_TABLE,
        |connection| {
            review_analysis::publish_review_analysis(
                connection, baseline, analysis, inventory, capture, saved_at,
            )
        },
    )
}

pub fn begin_review_analysis_publication(
    connection: &mut SqliteConnection,
    baseline: &ReviewPublicationBaseline,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<shared_types::ReviewAnalysisManifest> {
    write_transaction(
        connection,
        PUBLISH_REVIEW_ANALYSIS_OPERATION,
        REVIEW_ANALYSIS_TABLE,
        |connection| {
            review_analysis::begin_review_analysis_publication(
                connection, baseline, analysis, inventory, capture, saved_at,
            )
        },
    )
}

pub fn publish_review_analysis_stack(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    page: &ReviewAnalysisPage,
) -> Result<shared_types::ReviewAnalysisManifest> {
    write_transaction(
        connection,
        PUBLISH_REVIEW_ANALYSIS_OPERATION,
        REVIEW_ANALYSIS_TABLE,
        |connection| review_analysis::publish_review_analysis_stack(connection, scope, page),
    )
}

pub fn complete_review_analysis_publication(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    generation: &str,
    capture: &ReviewComparisonCapture,
    expected_link: Option<&RepositoryProviderLinkRecord>,
) -> Result<()> {
    write_transaction(
        connection,
        PUBLISH_REVIEW_ANALYSIS_OPERATION,
        REVIEW_ANALYSIS_TABLE,
        |connection| {
            if let Some(expected_link) = expected_link {
                let current = RepositoryProviderLinkRepository::find_by_provider_repository(
                    connection,
                    &expected_link.provider_repository_id,
                )?;
                if expected_link.provider_repository_id.as_str()
                    != scope.provider_repository_id.as_str()
                    || current.as_ref() != Some(expected_link)
                {
                    return Err(Error::ReviewRepository {
                        reason: ReviewRepositoryRejection::IdentityMismatch,
                    });
                }
            }
            review_analysis::complete_review_analysis_publication(
                connection, scope, generation, capture,
            )
        },
    )
}

pub fn get_review_analysis_manifest(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
) -> Result<Option<shared_types::ReviewAnalysisManifest>> {
    review_analysis::get_review_analysis_manifest(connection, scope)
}

pub fn get_review_analysis_order_rule_digest(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
) -> Result<Option<String>> {
    review_analysis::get_review_analysis_order_rule_digest(connection, scope)
}

pub fn get_review_analysis_page(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<shared_types::ReviewAnalysisPage>> {
    review_analysis::get_review_analysis_page(connection, scope, ordinal)
}

pub fn get_review_analysis_file(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    file_id: &str,
) -> Result<Option<shared_types::ReviewFile>> {
    review_analysis::get_review_analysis_file(connection, scope, file_id)
}

pub fn has_review_analysis(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
) -> Result<bool> {
    review_analysis::has_review_analysis(connection, scope)
}

pub fn current_review_analysis_scope(
    connection: &mut SqliteConnection,
    selector: &ReviewPublicationSelector,
) -> Result<Option<ReviewAnalysisScope>> {
    review_analysis::current_review_analysis_scope(connection, selector)
}

pub fn load_review_node_expansions(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<Vec<shared_types::ReviewNodeId>>> {
    review_analysis::load_review_node_expansions(connection, scope, ordinal)
}

pub fn set_review_density(
    connection: &mut SqliteConnection,
    request: &SetReviewDensityRequest,
) -> Result<()> {
    write_transaction(
        connection,
        SET_REVIEW_DENSITY_OPERATION,
        REVIEW_ANALYSIS_SETTINGS_TABLE,
        |connection| review_analysis::set_review_density(connection, request),
    )
}

pub fn review_density(
    connection: &mut SqliteConnection,
    provider_account_id: &str,
) -> Result<Option<ReviewDensity>> {
    review_analysis::review_density(connection, provider_account_id)
}

pub fn replace_configured_review_teammates(
    connection: &mut SqliteConnection,
    provider_account_id: &str,
    logins: &[String],
) -> Result<()> {
    write_transaction(
        connection,
        REPLACE_REVIEW_TEAMMATES_OPERATION,
        REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE,
        |connection| {
            review_analysis::replace_configured_review_teammates(
                connection,
                provider_account_id,
                logins,
            )
        },
    )
}

pub fn list_configured_review_teammates(
    connection: &mut SqliteConnection,
    provider_account_id: &str,
) -> Result<Vec<String>> {
    review_analysis::list_configured_review_teammates(connection, provider_account_id)
}

pub fn set_review_node_expanded(
    connection: &mut SqliteConnection,
    request: &SetReviewNodeExpandedRequest,
) -> Result<()> {
    write_transaction(
        connection,
        SET_REVIEW_NODE_EXPANDED_OPERATION,
        REVIEW_ANALYSIS_NODE_EXPANSION_TABLE,
        |connection| review_analysis::set_review_node_expanded(connection, request),
    )
}

pub fn set_review_nodes_expanded(
    connection: &mut SqliteConnection,
    request: &SetReviewNodesExpandedRequest,
) -> Result<()> {
    write_transaction(
        connection,
        SET_REVIEW_NODE_EXPANDED_OPERATION,
        REVIEW_ANALYSIS_NODE_EXPANSION_TABLE,
        |connection| review_analysis::set_review_nodes_expanded(connection, request),
    )
}

#[cfg(feature = "test-fixtures")]
pub fn upsert_repository(
    connection: &mut SqliteConnection,
    record: &RepositoryRecord,
) -> Result<()> {
    unwrap_transaction(
        UPSERT_REPOSITORY_OPERATION,
        REPOSITORY_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            RepositoryRepository::upsert(connection, record)?;
            Ok(())
        }),
    )
}

pub fn list_repositories(connection: &mut SqliteConnection) -> Result<Vec<RepositoryRecord>> {
    RepositoryRepository::list(connection)
}

pub fn find_repository(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<RepositoryRecord>> {
    RepositoryRepository::find(connection, id)
}

pub fn find_repository_by_canonical_git_dir(
    connection: &mut SqliteConnection,
    canonical_git_dir: &LocalDirectoryPath,
) -> Result<Option<RepositoryRecord>> {
    RepositoryRepository::find_by_canonical_git_dir(connection, canonical_git_dir)
}

pub fn upsert_worktree(connection: &mut SqliteConnection, record: &WorktreeRecord) -> Result<()> {
    unwrap_transaction(
        UPSERT_WORKTREE_OPERATION,
        WORKTREE_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            WorktreeRepository::upsert(connection, record)?;
            Ok(())
        }),
    )
}

pub fn list_worktrees(
    connection: &mut SqliteConnection,
    repository_id: &RecordId,
) -> Result<Vec<WorktreeRecord>> {
    WorktreeRepository::list_for_repository(connection, repository_id)
}

pub fn find_worktree(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<WorktreeRecord>> {
    WorktreeRepository::find(connection, id)
}

pub fn upsert_provider_account(
    connection: &mut SqliteConnection,
    record: &ProviderAccountRecord,
) -> Result<()> {
    write_transaction(
        connection,
        UPSERT_PROVIDER_ACCOUNT_OPERATION,
        PROVIDER_ACCOUNT_TABLE,
        |connection| ProviderAccountRepository::upsert(connection, record),
    )
}

pub fn list_provider_accounts(
    connection: &mut SqliteConnection,
) -> Result<Vec<ProviderAccountRecord>> {
    ProviderAccountRepository::list(connection)
}

pub fn find_provider_account(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<ProviderAccountRecord>> {
    ProviderAccountRepository::find(connection, id)
}

pub fn find_provider_account_by_natural_key(
    connection: &mut SqliteConnection,
    provider_kind: StoredProviderKind,
    host: &ProviderHost,
    origin: &str,
    remote_account_id: &str,
) -> Result<Option<ProviderAccountRecord>> {
    ProviderAccountRepository::find_by_natural_key(
        connection,
        provider_kind,
        host,
        origin,
        remote_account_id,
    )
}

#[cfg(feature = "test-fixtures")]
pub fn upsert_provider_repository(
    connection: &mut SqliteConnection,
    record: &ProviderRepositoryRecord,
) -> Result<()> {
    unwrap_transaction(
        UPSERT_PROVIDER_REPOSITORY_OPERATION,
        PROVIDER_REPOSITORY_TABLE,
        immediate_transaction::<(), SqlTransactionError, _>(connection, |connection| {
            ProviderRepositoryRepository::upsert(connection, record)?;
            Ok(())
        }),
    )
}

pub fn cache_provider_repository(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    unwrap_transaction(
        CACHE_PROVIDER_REPOSITORY_OPERATION,
        PROVIDER_REPOSITORY_TABLE,
        immediate_transaction::<ProviderRepositoryRecord, SqlTransactionError, _>(
            connection,
            |connection| {
                if let Some(cached) =
                    ProviderRepositoryRepository::find_by_account_and_remote_repository_id(
                        connection,
                        provider_account_id,
                        remote_repository_id,
                    )?
                {
                    if cached.full_path == full_path {
                        return Ok(cached);
                    }
                    return Ok(ProviderRepositoryRepository::rename(
                        connection,
                        provider_account_id,
                        remote_repository_id,
                        full_path,
                    )?);
                }
                let record = ProviderRepositoryRecord {
                    id: RecordId::generate()?,
                    provider_account_id: provider_account_id.clone(),
                    remote_repository_id: remote_repository_id.to_owned(),
                    display_name: full_path.to_owned(),
                    full_path: full_path.to_owned(),
                };
                ProviderRepositoryRepository::upsert(connection, &record)?;
                Ok(record)
            },
        ),
    )
}

pub fn rename_provider_repository(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    unwrap_transaction(
        RENAME_PROVIDER_REPOSITORY_OPERATION,
        PROVIDER_REPOSITORY_TABLE,
        immediate_transaction::<ProviderRepositoryRecord, SqlTransactionError, _>(
            connection,
            |connection| {
                Ok(ProviderRepositoryRepository::rename(
                    connection,
                    provider_account_id,
                    remote_repository_id,
                    full_path,
                )?)
            },
        ),
    )
}

pub fn supersede_provider_repository_path(
    connection: &mut SqliteConnection,
    cached: &ProviderRepositoryRecord,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    unwrap_transaction(
        SUPERSEDE_PROVIDER_REPOSITORY_OPERATION,
        PROVIDER_REPOSITORY_TABLE,
        immediate_transaction::<ProviderRepositoryRecord, SqlTransactionError, _>(
            connection,
            |connection| {
                let current = ProviderRepositoryRepository::find(connection, &cached.id)?;
                if current.as_ref() != Some(cached)
                    || cached.remote_repository_id == remote_repository_id
                    || !cached.full_path.eq_ignore_ascii_case(full_path)
                {
                    return Err(Error::ProviderRepositoryIdentityChanged {
                        full_path: full_path.to_owned(),
                    }
                    .into());
                }
                ProviderRepositoryRepository::supersede(connection, &cached.id)?;
                crate::sql::pull_request_cache::register_account_repository(
                    connection,
                    &cached.provider_account_id,
                    remote_repository_id,
                    full_path,
                    full_path,
                )
            },
        ),
    )
}

pub fn list_provider_repositories(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
) -> Result<ProviderRepositoryListing> {
    ProviderRepositoryRepository::list_for_account(connection, provider_account_id)
}

pub fn find_provider_repository_by_full_path(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
    full_path: &str,
) -> Result<Option<ProviderRepositoryRecord>> {
    ProviderRepositoryRepository::find_by_account_and_full_path(
        connection,
        provider_account_id,
        full_path,
    )
}

pub fn find_provider_repositories_by_accounts_and_full_path(
    connection: &mut SqliteConnection,
    provider_account_ids: &[RecordId],
    full_path: &str,
) -> Result<Vec<ProviderRepositoryRecord>> {
    ProviderRepositoryRepository::find_by_accounts_and_full_path(
        connection,
        provider_account_ids,
        full_path,
    )
}

pub fn find_linked_repositories_by_accounts_and_full_path(
    connection: &mut SqliteConnection,
    provider_account_ids: &[RecordId],
    full_path: &str,
) -> Result<Vec<(ProviderRepositoryRecord, RepositoryProviderLinkRecord, Option<RepositoryRecord>)>>
{
    let provider_repositories = find_provider_repositories_by_accounts_and_full_path(
        connection,
        provider_account_ids,
        full_path,
    )?;
    let mut matched_accounts = HashSet::new();
    for provider_repository in &provider_repositories {
        if !matched_accounts.insert(&provider_repository.provider_account_id) {
            return Err(Error::Validation {
                reason: AMBIGUOUS_PROVIDER_REPOSITORY_PATH.to_string(),
            });
        }
    }
    let mut linked = Vec::new();
    for provider_repository in provider_repositories {
        let Some(link) = find_repository_provider_link_by_provider_repository(
            connection,
            &provider_repository.id,
        )?
        else {
            continue;
        };
        let local_repository = find_repository(connection, &link.local_repository_id)?;
        linked.push((provider_repository, link, local_repository));
    }
    Ok(linked)
}

pub fn find_provider_repository_by_remote_id(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
) -> Result<Option<ProviderRepositoryRecord>> {
    ProviderRepositoryRepository::find_by_account_and_remote_repository_id(
        connection,
        provider_account_id,
        remote_repository_id,
    )
}

pub fn find_provider_repository(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<ProviderRepositoryRecord>> {
    ProviderRepositoryRepository::find(connection, id)
}

pub fn find_provider_repository_history(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<crate::sql::records::ProviderRepositoryHistoryRecord>> {
    ProviderRepositoryRepository::find_history(connection, id)
}

pub fn find_provider_accounts_by_host(
    connection: &mut SqliteConnection,
    host: &ProviderHost,
) -> Result<Vec<ProviderAccountRecord>> {
    ProviderAccountRepository::find_all_by_host(connection, host)
}

pub fn find_repository_provider_link_by_provider_repository(
    connection: &mut SqliteConnection,
    provider_repository_id: &RecordId,
) -> Result<Option<RepositoryProviderLinkRecord>> {
    RepositoryProviderLinkRepository::find_by_provider_repository(
        connection,
        provider_repository_id,
    )
}

pub fn find_repository_provider_link_by_local_repository(
    connection: &mut SqliteConnection,
    local_repository_id: &RecordId,
) -> Result<Option<RepositoryProviderLinkRecord>> {
    RepositoryProviderLinkRepository::find_by_local_repository(connection, local_repository_id)
}

pub fn persist_repository_provider_link(
    connection: &mut SqliteConnection,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        connection,
        repository,
        provider_repository,
        updated_at,
        false,
        false,
        None,
    )
}

pub fn relink_repository_provider_link(
    connection: &mut SqliteConnection,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        connection,
        repository,
        provider_repository,
        updated_at,
        true,
        true,
        None,
    )
}

pub fn relink_repository_provider_link_if_current(
    connection: &mut SqliteConnection,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
    expected_link: &RepositoryProviderLinkRecord,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        connection,
        repository,
        provider_repository,
        updated_at,
        true,
        false,
        Some(expected_link),
    )
}

fn write_repository_provider_link(
    connection: &mut SqliteConnection,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
    replace_existing: bool,
    replace_local: bool,
    expected_link: Option<&RepositoryProviderLinkRecord>,
) -> Result<RepositoryProviderLinkOutcome> {
    let operation = if replace_existing {
        RELINK_REPOSITORY_PROVIDER_LINK_OPERATION
    } else {
        PERSIST_REPOSITORY_PROVIDER_LINK_OPERATION
    };
    unwrap_transaction(
        operation,
        REPOSITORY_PROVIDER_LINK_TABLE,
        immediate_transaction::<RepositoryProviderLinkOutcome, SqlTransactionError, _>(
            connection,
            |connection| {
                if let Some(expected) = expected_link {
                    let current = RepositoryProviderLinkRepository::find_by_provider_repository(
                        connection,
                        &provider_repository.id,
                    )?;
                    if !current.is_some_and(|link| {
                        link.id == expected.id
                            && link.local_repository_id == expected.local_repository_id
                    }) {
                        return Err(Error::Store {
                            operation,
                            table: REPOSITORY_PROVIDER_LINK_TABLE.to_string(),
                            detail: EXPECTED_REPOSITORY_PROVIDER_LINK_CHANGED.to_string(),
                        }
                        .into());
                    }
                }
                let mut repository = repository.clone();
                if let Some(existing) = RepositoryRepository::find_by_canonical_git_dir(
                    connection,
                    &repository.canonical_git_dir,
                )? {
                    repository.id = existing.id;
                    repository.canonical_git_dir = existing.canonical_git_dir;
                    repository.last_opened_at = existing.last_opened_at;
                    repository.pinned_rank = existing.pinned_rank;
                }
                // see NGG-344: ownership is decided before any row is written,
                // so a refused link leaves no repository behind.
                let existing_link = RepositoryProviderLinkRepository::find_by_local_repository(
                    connection,
                    &repository.id,
                )?;
                let reused_link_id = match existing_link {
                    Some(existing)
                        if existing.provider_repository_id != provider_repository.id
                            && !replace_local =>
                    {
                        return Ok(RepositoryProviderLinkOutcome::AlreadyLinkedElsewhere(existing));
                    }
                    Some(existing) => {
                        let provider_owner =
                            RepositoryProviderLinkRepository::find_by_provider_repository(
                                connection,
                                &provider_repository.id,
                            )?;
                        if let Some(owner) = provider_owner
                            && owner.id != existing.id
                        {
                            return Ok(
                                RepositoryProviderLinkOutcome::ProviderRepositoryAlreadyLinked(
                                    owner,
                                ),
                            );
                        }
                        Some(existing.id)
                    }
                    None => {
                        let provider_owner =
                            RepositoryProviderLinkRepository::find_by_provider_repository(
                                connection,
                                &provider_repository.id,
                            )?;
                        match provider_owner {
                            Some(owner) if replace_existing => Some(owner.id),
                            Some(owner) => {
                                return Ok(
                                    RepositoryProviderLinkOutcome::ProviderRepositoryAlreadyLinked(
                                        owner,
                                    ),
                                );
                            }
                            None => None,
                        }
                    }
                };

                RepositoryRepository::insert_if_absent(connection, &repository)?;
                RepositoryRepository::upsert(connection, &repository)?;
                ProviderRepositoryRepository::upsert(connection, provider_repository)?;
                let id = match reused_link_id {
                    Some(existing_id) => existing_id,
                    None => RecordId::generate()?,
                };
                let record = RepositoryProviderLinkRecord {
                    id,
                    local_repository_id: repository.id.clone(),
                    provider_repository_id: provider_repository.id.clone(),
                    updated_at,
                };
                RepositoryProviderLinkRepository::upsert(connection, &record)?;
                ReviewDraftRepository::rebind_for_provider_repository(
                    connection,
                    &provider_repository.id,
                    &repository.id,
                )?;
                Ok(RepositoryProviderLinkOutcome::Linked(record))
            },
        ),
    )
}

pub fn remove_repository_provider_link(
    connection: &mut SqliteConnection,
    provider_repository_id: &RecordId,
    link_id: &RecordId,
    local_repository_id: &RecordId,
) -> Result<usize> {
    write_transaction(
        connection,
        REMOVE_REPOSITORY_PROVIDER_LINK_OPERATION,
        REPOSITORY_PROVIDER_LINK_TABLE,
        |connection| {
            RepositoryProviderLinkRepository::delete_by_provider_repository(
                connection,
                provider_repository_id,
                link_id,
                local_repository_id,
            )
        },
    )
}

#[cfg(feature = "test-support")]
pub fn test_delete_repository_provider_link(
    connection: &mut SqliteConnection,
    local_repository_id: &RecordId,
) -> Result<usize> {
    RepositoryProviderLinkRepository::delete_by_local_repository(connection, local_repository_id)
}

pub fn upsert_pull_request(
    connection: &mut SqliteConnection,
    record: &PullRequestRecord,
) -> Result<HeadReconciliation> {
    unwrap_transaction(
        UPSERT_PULL_REQUEST_OPERATION,
        PULL_REQUEST_TABLE,
        connection.transaction::<HeadReconciliation, SqlTransactionError, _>(|connection| {
            let metadata_change = PullRequestRepository::upsert_metadata(connection, record, true)?;
            review_analysis::register_review_publication_for_pull_request(
                connection,
                &record.id,
                metadata_change.inserted,
            )?;
            let reconciliation = PullRequestRepository::reconcile_head(
                connection,
                &record.id,
                &record.head_oid,
                record.fetched_at,
            )?;
            review_analysis::invalidate_review_comparison_for_head_change(
                connection,
                &record.id,
                reconciliation.head_changed || metadata_change.base_changed,
                record.fetched_at,
            )?;
            PullRequestRepository::recompute_stack_membership(
                connection,
                &record.provider_repository_id,
            )?;
            if let Some(previous_repository_id) = metadata_change.previous_repository_id {
                PullRequestRepository::recompute_stack_membership(
                    connection,
                    &previous_repository_id,
                )?;
            }
            Ok(reconciliation)
        }),
    )
}

pub fn insert_review_pull_request_if_missing(
    connection: &mut SqliteConnection,
    record: &PullRequestRecord,
) -> Result<RecordId> {
    unwrap_transaction(
        UPSERT_PULL_REQUEST_OPERATION,
        PULL_REQUEST_TABLE,
        immediate_transaction::<RecordId, SqlTransactionError, _>(connection, |connection| {
            if let Some(existing) = PullRequestRepository::find_by_provider_repository_and_number(
                connection,
                &record.provider_repository_id,
                record.number,
            )? {
                return Ok(existing.id);
            }
            let id = PullRequestRepository::insert_for_review_identity(connection, record)?;
            if id == record.id {
                review_analysis::register_review_publication_for_pull_request(
                    connection, &id, true,
                )?;
                PullRequestRepository::reconcile_head(
                    connection,
                    &id,
                    &record.head_oid,
                    record.fetched_at,
                )?;
            }
            Ok(id)
        }),
    )
}

pub fn advance_pull_request_head(
    connection: &mut SqliteConnection,
    pull_request_id: &RecordId,
    head_oid: &CommitOid,
    observed_at: i64,
) -> Result<HeadReconciliation> {
    unwrap_transaction(
        ADVANCE_HEAD_OPERATION,
        PULL_REQUEST_TABLE,
        connection.transaction::<HeadReconciliation, SqlTransactionError, _>(|connection| {
            let reconciliation = PullRequestRepository::reconcile_head(
                connection,
                pull_request_id,
                head_oid,
                observed_at,
            )?;
            review_analysis::invalidate_review_comparison_for_head_change(
                connection,
                pull_request_id,
                reconciliation.head_changed,
                observed_at,
            )?;
            Ok(reconciliation)
        }),
    )
}

pub fn list_pull_requests(
    connection: &mut SqliteConnection,
    provider_repository_id: &RecordId,
) -> Result<Vec<PullRequestRecord>> {
    PullRequestRepository::list_for_provider_repository(connection, provider_repository_id)
}

pub fn list_pull_request_reviewers(
    connection: &mut SqliteConnection,
    pull_request_id: &RecordId,
) -> Result<Vec<PullRequestReviewer>> {
    PullRequestReviewerRepository::list_for_pull_request(connection, pull_request_id)
}

pub fn list_pull_requests_matching_filter(
    connection: &mut SqliteConnection,
    filter: &PrQuery,
    stacks: &StackBranchIndex,
) -> Result<SavedPrViewMatches> {
    PrQueryRepository::list_matching_scoped(connection, None, filter, stacks)
}

pub fn list_pull_requests_matching_filter_for_accounts(
    connection: &mut SqliteConnection,
    account_ids: &[RecordId],
    filter: &PrQuery,
    stacks: &StackBranchIndex,
) -> Result<SavedPrViewMatches> {
    PrQueryRepository::list_matching_scoped(connection, Some(account_ids), filter, stacks)
}

pub fn find_pull_request(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<PullRequestRecord>> {
    PullRequestRepository::find(connection, id)
}

pub fn find_pull_request_by_provider_repository_and_remote_id(
    connection: &mut SqliteConnection,
    provider_repository_id: &RecordId,
    remote_pull_request_id: &str,
) -> Result<Option<PullRequestRecord>> {
    PullRequestRepository::find_by_provider_repository_and_remote_id(
        connection,
        provider_repository_id,
        remote_pull_request_id,
    )
}

pub fn find_pull_request_by_provider_repository_and_number(
    connection: &mut SqliteConnection,
    provider_repository_id: &RecordId,
    number: i32,
) -> Result<Option<PullRequestRecord>> {
    PullRequestRepository::find_by_provider_repository_and_number(
        connection,
        provider_repository_id,
        number,
    )
}

pub fn save_review_draft(
    connection: &mut SqliteConnection,
    draft: &ReviewDraftRecord,
    comments: &[DraftCommentRecord],
) -> Result<usize> {
    unwrap_transaction(
        SAVE_REVIEW_DRAFT_OPERATION,
        REVIEW_DRAFT_TABLE,
        connection.transaction::<usize, SqlTransactionError, _>(|connection| {
            draft.validated()?;
            for comment in comments {
                comment.validated_for(draft)?;
            }
            ReviewDraftRepository::save_metadata(connection, draft)?;
            let written = DraftCommentRepository::replace_for_draft(
                connection,
                &draft.id,
                &draft.head_oid,
                comments,
            )?;
            Ok(written)
        }),
    )
}

pub fn find_review_draft(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<ReviewDraftRecord>> {
    ReviewDraftRepository::find(connection, id)
}

pub fn find_review_draft_submission_started_at(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<i64>> {
    ReviewDraftRepository::find_submission_started_at(connection, id)
}

pub fn list_review_drafts_for_pull_request(
    connection: &mut SqliteConnection,
    pull_request_id: &RecordId,
) -> Result<Vec<ReviewDraftRecord>> {
    ReviewDraftRepository::list_for_pull_request(connection, pull_request_id)
}

pub fn list_review_drafts_by_state(
    connection: &mut SqliteConnection,
    state: ReviewDraftState,
) -> Result<Vec<ReviewDraftRecord>> {
    ReviewDraftRepository::list_by_state(connection, state)
}

pub fn append_draft_comment(
    connection: &mut SqliteConnection,
    comment: &DraftCommentRecord,
) -> Result<AnchorState> {
    unwrap_transaction(
        APPEND_DRAFT_COMMENT_OPERATION,
        DRAFT_COMMENT_TABLE,
        connection.transaction::<AnchorState, SqlTransactionError, _>(|connection| {
            let anchor_state = DraftCommentRepository::append(connection, comment)?;
            Ok(anchor_state)
        }),
    )
}

pub fn list_draft_comments(
    connection: &mut SqliteConnection,
    review_draft_id: &RecordId,
) -> Result<Vec<StoredDraftComment>> {
    DraftCommentRepository::list_for_draft(connection, review_draft_id)
}

pub fn count_draft_comments(
    connection: &mut SqliteConnection,
    review_draft_id: &RecordId,
) -> Result<i64> {
    DraftCommentRepository::count_for_draft(connection, review_draft_id)
}

pub fn transition_review_draft_state(
    connection: &mut SqliteConnection,
    id: &RecordId,
    expected: ReviewDraftState,
    next: ReviewDraftState,
    updated_at: i64,
) -> Result<()> {
    unwrap_transaction(
        TRANSITION_REVIEW_DRAFT_STATE_OPERATION,
        REVIEW_DRAFT_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            ReviewDraftRepository::transition_state(connection, id, expected, next, updated_at)?;
            Ok(())
        }),
    )
}

pub fn begin_review_draft_submission(
    connection: &mut SqliteConnection,
    id: &RecordId,
    expected_pull_request_id: &RecordId,
    updated_at: i64,
    server_started_at: Option<i64>,
) -> Result<(ReviewDraftRecord, Vec<StoredDraftComment>)> {
    unwrap_transaction(
        BEGIN_REVIEW_DRAFT_SUBMISSION_OPERATION,
        REVIEW_DRAFT_TABLE,
        connection.transaction::<_, SqlTransactionError, _>(|connection| {
            ReviewDraftRepository::transition_state(
                connection,
                id,
                ReviewDraftState::Drafting,
                ReviewDraftState::Submitting,
                updated_at,
            )?;
            ReviewDraftRepository::mark_submission_started(connection, id, server_started_at)?;
            let draft = ReviewDraftRepository::find(connection, id)?.ok_or_else(|| {
                Error::RecordNotFound {
                    table: REVIEW_DRAFT_TABLE,
                    detail: format!("review draft {id} not found after transition"),
                }
            })?;
            if draft.pull_request_id != *expected_pull_request_id {
                return Err(Error::Validation {
                    reason: format!("{SUBMISSION_PULL_REQUEST_CHANGED}: {id}"),
                }
                .into());
            }
            let comments = DraftCommentRepository::list_for_draft(connection, id)?;
            Ok((draft, comments))
        }),
    )
}

// NGG-2256
pub fn has_interrupted_review_draft_submissions(connection: &mut SqliteConnection) -> Result<bool> {
    ReviewDraftRepository::has_interrupted_submissions(connection)
}

// NGG-343: a stuck Submitting draft is swept to Unconfirmed and left to
// the same deliberate confirm/reopen exits a provider uncertainty uses.
pub fn recover_interrupted_review_draft_submissions(
    connection: &mut SqliteConnection,
    swept_at: i64,
) -> Result<usize> {
    unwrap_transaction(
        RECOVER_INTERRUPTED_REVIEW_DRAFT_SUBMISSIONS_OPERATION,
        REVIEW_DRAFT_TABLE,
        connection.transaction::<usize, SqlTransactionError, _>(|connection| {
            Ok(ReviewDraftRepository::sweep_interrupted_submissions(connection, swept_at)?)
        }),
    )
}

pub fn discard_review_draft(
    connection: &mut SqliteConnection,
    id: &RecordId,
    discarded_at: i64,
) -> Result<()> {
    unwrap_transaction(
        DISCARD_REVIEW_DRAFT_OPERATION,
        REVIEW_DRAFT_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            let draft = ReviewDraftRepository::find(connection, id)?.ok_or_else(|| {
                Error::RecordNotFound {
                    table: REVIEW_DRAFT_TABLE,
                    detail: format!("review draft {id} not found"),
                }
            })?;
            if !matches!(draft.state, ReviewDraftState::Drafting | ReviewDraftState::Unconfirmed) {
                return Err(Error::Validation {
                    reason: format!("{DISCARD_STATE_CONFLICT}: {id}"),
                }
                .into());
            }
            ReviewDraftRepository::transition_state(
                connection,
                id,
                draft.state,
                ReviewDraftState::Discarded,
                discarded_at,
            )?;
            Ok(())
        }),
    )
}

// NGG-343: the only deliberate, user-driven exits from Unconfirmed.
pub fn confirm_review_draft_submission(
    connection: &mut SqliteConnection,
    id: &RecordId,
    confirmed_at: i64,
) -> Result<()> {
    transition_review_draft_state(
        connection,
        id,
        ReviewDraftState::Unconfirmed,
        ReviewDraftState::Submitted,
        confirmed_at,
    )
}

pub fn reopen_unconfirmed_review_draft(
    connection: &mut SqliteConnection,
    id: &RecordId,
    reopened_at: i64,
) -> Result<()> {
    transition_review_draft_state(
        connection,
        id,
        ReviewDraftState::Unconfirmed,
        ReviewDraftState::Drafting,
        reopened_at,
    )
}

pub fn delete_draft_comment(
    connection: &mut SqliteConnection,
    comment_id: &RecordId,
) -> Result<bool> {
    unwrap_transaction(
        DELETE_DRAFT_COMMENT_OPERATION,
        DRAFT_COMMENT_TABLE,
        connection.transaction::<bool, SqlTransactionError, _>(|connection| {
            Ok(DraftCommentRepository::delete_by_id(connection, comment_id)?)
        }),
    )
}

pub fn relocate_draft_comment(
    connection: &mut SqliteConnection,
    comment_id: &RecordId,
    line_start: i32,
    line_end: i32,
    anchor_head_oid: &CommitOid,
    relocated_at: i64,
) -> Result<bool> {
    unwrap_transaction(
        RELOCATE_DRAFT_COMMENT_OPERATION,
        DRAFT_COMMENT_TABLE,
        connection.transaction::<bool, SqlTransactionError, _>(|connection| {
            Ok(DraftCommentRepository::relocate(
                connection,
                comment_id,
                line_start,
                line_end,
                anchor_head_oid,
                relocated_at,
            )?)
        }),
    )
}

pub fn relocate_draft_comment_if_current(
    connection: &mut SqliteConnection,
    expected_draft: &ReviewDraftRecord,
    expected_comment: &StoredDraftComment,
    line_start: i32,
    line_end: i32,
    anchor_head_oid: &CommitOid,
    relocated_at: i64,
) -> Result<bool> {
    unwrap_transaction(
        RELOCATE_DRAFT_COMMENT_IF_CURRENT_OPERATION,
        DRAFT_COMMENT_TABLE,
        connection.transaction::<bool, SqlTransactionError, _>(|connection| {
            Ok(DraftCommentRepository::relocate_if_current(
                connection,
                expected_draft,
                expected_comment,
                line_start,
                line_end,
                anchor_head_oid,
                relocated_at,
            )?)
        }),
    )
}

pub fn upsert_saved_pr_view(
    connection: &mut SqliteConnection,
    record: &SavedPrViewRecord,
) -> Result<()> {
    unwrap_transaction(
        UPSERT_SAVED_PR_VIEW_OPERATION,
        SAVED_PR_VIEW_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            SavedPrViewRepository::upsert(connection, record)?;
            Ok(())
        }),
    )
}

pub fn upsert_saved_pr_view_for_account(
    connection: &mut SqliteConnection,
    account_id: &RecordId,
    record: &SavedPrViewRecord,
) -> Result<()> {
    unwrap_transaction(
        UPSERT_SAVED_PR_VIEW_OPERATION,
        SAVED_PR_VIEW_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            if record.provider_account_id.as_ref() != Some(account_id)
                || SavedPrViewRepository::owned_elsewhere(connection, account_id, &record.id)?
            {
                return Err(SqlTransactionError::Domain(Error::SavedPrView {
                    reason: SavedPrViewRejection::NotOwnedByAccount {
                        view_id: record.id.as_str().to_string(),
                    },
                }));
            }
            if !SavedPrViewRepository::exists_owned(connection, account_id, &record.id)? {
                let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT).map_err(|_| {
                    SqlTransactionError::Domain(Error::Validation {
                        reason: SAVED_PR_VIEW_LIMIT_UNREPRESENTABLE.to_string(),
                    })
                })?;
                if SavedPrViewRepository::count_owned(connection, account_id)? >= limit {
                    return Err(SqlTransactionError::Domain(Error::SavedPrView {
                        reason: SavedPrViewRejection::AccountLimitReached { limit },
                    }));
                }
            }
            SavedPrViewRepository::upsert(connection, record)?;
            Ok(())
        }),
    )
}

pub fn delete_saved_pr_view(
    connection: &mut SqliteConnection,
    account_id: &RecordId,
    id: &RecordId,
) -> Result<()> {
    unwrap_transaction(
        DELETE_SAVED_PR_VIEW_OPERATION,
        SAVED_PR_VIEW_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            SavedPrViewRepository::delete_owned(connection, account_id, id)?;
            Ok(())
        }),
    )
}

pub fn reorder_saved_pr_views(
    connection: &mut SqliteConnection,
    account_id: &RecordId,
    ordered_ids: &[RecordId],
    updated_at: i64,
) -> Result<()> {
    unwrap_transaction(
        REORDER_SAVED_PR_VIEWS_OPERATION,
        SAVED_PR_VIEW_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            SavedPrViewRepository::reorder_owned(connection, account_id, ordered_ids, updated_at)?;
            Ok(())
        }),
    )
}

pub fn load_saved_pr_views_owned_by_account(
    connection: &mut SqliteConnection,
    account_id: &RecordId,
) -> Result<SavedPrViewLoad> {
    SavedPrViewRepository::load_owned(connection, account_id)
}

pub fn count_pull_requests_matching_filter_for_accounts(
    connection: &mut SqliteConnection,
    account_ids: &[RecordId],
    filter: &PrQuery,
    stacks: &StackBranchIndex,
) -> Result<SavedPrViewMatchCount> {
    PrQueryRepository::count_matching_scoped(connection, Some(account_ids), filter, stacks)
}

pub fn load_saved_pr_views(connection: &mut SqliteConnection) -> Result<SavedPrViewLoad> {
    SavedPrViewRepository::load(connection, None)
}

pub fn load_saved_pr_views_for_account(
    connection: &mut SqliteConnection,
    account_id: &RecordId,
) -> Result<SavedPrViewLoad> {
    SavedPrViewRepository::load(connection, Some(account_id))
}

pub fn find_saved_pr_view(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<Option<SavedPrViewRecord>> {
    SavedPrViewRepository::find(connection, None, id)
}

pub fn find_saved_pr_view_for_account(
    connection: &mut SqliteConnection,
    account_id: &RecordId,
    id: &RecordId,
) -> Result<Option<SavedPrViewRecord>> {
    SavedPrViewRepository::find(connection, Some(account_id), id)
}

pub fn list_pull_requests_matching_saved_view(
    connection: &mut SqliteConnection,
    scope: &RecordId,
    saved_view_id: &RecordId,
    stacks: &StackBranchIndex,
) -> Result<SavedPrViewMatches> {
    let view =
        find_saved_pr_view_for_account(connection, scope, saved_view_id)?.ok_or_else(|| {
            Error::Validation {
                reason: format!("{SAVED_PR_VIEW_NOT_FOUND}: {}", saved_view_id.as_str()),
            }
        })?;
    PrQueryRepository::list_matching_scoped(
        connection,
        Some(std::slice::from_ref(scope)),
        &view.filter,
        stacks,
    )
}

pub fn seed_default_presets_once(
    connection: &mut SqliteConnection,
    account: &ProviderAccountRecord,
    seeded_at: i64,
) -> Result<presets::PresetSeedOutcome> {
    unwrap_transaction(
        SEED_DEFAULT_PRESETS_ONCE_OPERATION,
        SAVED_PR_VIEW_TABLE,
        connection.transaction::<presets::PresetSeedOutcome, SqlTransactionError, _>(
            |connection| {
                let outcome = presets::seed_default_presets_once(connection, account, seeded_at)?;
                Ok(outcome)
            },
        ),
    )
}

pub fn seed_default_presets(
    connection: &mut SqliteConnection,
    account: &ProviderAccountRecord,
) -> Result<presets::DefaultPresetSeed> {
    unwrap_transaction(
        SEED_DEFAULT_PRESETS_OPERATION,
        SAVED_PR_VIEW_TABLE,
        connection.transaction::<presets::DefaultPresetSeed, SqlTransactionError, _>(
            |connection| {
                let seed = presets::seed_default_presets(connection, account)?;
                Ok(seed)
            },
        ),
    )
}

pub fn begin_pull_request_refresh(
    connection: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
    started_at: i64,
) -> Result<PullRequestSyncState> {
    unwrap_transaction(
        pull_request_sync::BEGIN_REFRESH_OPERATION,
        PULL_REQUEST_SYNC_STATE_TABLE,
        connection.transaction::<PullRequestSyncState, SqlTransactionError, _>(|connection| {
            let state = pull_request_sync::begin(connection, scope, started_at, false)?;
            Ok(state)
        }),
    )
}

pub fn begin_pull_request_full_refresh(
    connection: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
    started_at: i64,
) -> Result<PullRequestSyncState> {
    unwrap_transaction(
        pull_request_sync::BEGIN_REFRESH_OPERATION,
        PULL_REQUEST_SYNC_STATE_TABLE,
        connection.transaction::<PullRequestSyncState, SqlTransactionError, _>(|connection| {
            let state = pull_request_sync::begin(connection, scope, started_at, true)?;
            Ok(state)
        }),
    )
}

pub fn ingest_pull_request_page(
    connection: &mut SqliteConnection,
    page: &PullRequestPage,
) -> Result<PullRequestPageOutcome> {
    unwrap_transaction(
        pull_request_sync::INGEST_PAGE_OPERATION,
        PULL_REQUEST_SYNC_STATE_TABLE,
        connection.transaction::<PullRequestPageOutcome, SqlTransactionError, _>(|connection| {
            let outcome = pull_request_sync::ingest_page(connection, page)?;
            Ok(outcome)
        }),
    )
}

pub fn fail_pull_request_refresh(
    connection: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
    generation: i64,
    expected_revision: i64,
    failure: PullRequestSyncFailure,
    failed_at: i64,
) -> Result<PullRequestSyncState> {
    unwrap_transaction(
        pull_request_sync::FAIL_REFRESH_OPERATION,
        PULL_REQUEST_SYNC_STATE_TABLE,
        connection.transaction::<PullRequestSyncState, SqlTransactionError, _>(|connection| {
            let state = pull_request_sync::fail(
                connection,
                scope,
                generation,
                expected_revision,
                failure,
                failed_at,
            )?;
            Ok(state)
        }),
    )
}

pub fn find_pull_request_sync_state(
    connection: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
) -> Result<Option<PullRequestSyncState>> {
    pull_request_sync::find_state(connection, scope)
}
