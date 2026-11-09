use std::collections::HashSet;

use diesel::prelude::*;
use shared_errors::{Error, Result, ReviewRepositoryRejection, SavedPrViewRejection};
use shared_types::{
    PrQuery, ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisPage, ReviewAnalysisScope,
    ReviewDensity, SetReviewDensityRequest, SetReviewNodeExpandedRequest,
    SetReviewNodesExpandedRequest,
};

use crate::durable_engine::DurableEngine;
use crate::engine::{Snapshot, WriteSet};
use crate::sql::error::{SqlTransactionError, unwrap_transaction, write_transaction};
use crate::sql::filter::{SavedPrViewLoad, SavedPrViewRecord};
use crate::sql::limits::SAVED_PR_VIEW_LIST_LIMIT;
use crate::sql::presets;
use crate::sql::pull_request_inbox::{
    self, PullRequestInboxObservation, PullRequestInboxPageOutcome, PullRequestInboxSweep,
};
use crate::sql::pull_request_sync::{
    self, PullRequestPage, PullRequestPageOutcome, PullRequestSyncScope, PullRequestSyncState,
    ReviewAnalysisEffect,
};
use crate::sql::records::{
    DraftCommentRecord, ProviderAccountRecord, ProviderRepositoryListing, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestReviewer, RepositoryProviderLinkOutcome,
    RepositoryProviderLinkRecord, RepositoryRecord, ReviewDraftRecord, StoredDraftComment,
    WorktreeRecord,
};
use crate::sql::repositories::draft_comment::DraftCommentRepository;
use crate::sql::repositories::pr_query::{self, SavedPrViewMatchCount, SavedPrViewMatches};
use crate::sql::repositories::provider_account;
use crate::sql::repositories::provider_repository;
use crate::sql::repositories::pull_request::{self, CacheRevisions, HeadReconciliation};
use crate::sql::repositories::pull_request_reviewer;
use crate::sql::repositories::repository;
use crate::sql::repositories::repository_provider_link;
use crate::sql::repositories::review_analysis::{
    self, ReviewComparisonCapture, ReviewPublicationBaseline, ReviewPublicationSelector,
};
use crate::sql::repositories::review_draft::ReviewDraftRepository;
use crate::sql::repositories::saved_pr_view::SavedPrViewRepository;
use crate::sql::repositories::worktree;
use crate::sql::tables::{
    DRAFT_COMMENT_TABLE, PULL_REQUEST_TABLE, REPOSITORY_PROVIDER_LINK_TABLE,
    REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE, REVIEW_ANALYSIS_NODE_EXPANSION_TABLE,
    REVIEW_ANALYSIS_SETTINGS_TABLE, REVIEW_ANALYSIS_TABLE, REVIEW_DRAFT_TABLE, SAVED_PR_VIEW_TABLE,
};
use crate::sql::types::{
    AnchorState, CommitOid, LocalDirectoryPath, ProviderHost, PullRequestSyncFailure, RecordId,
    ReviewDraftState, StoredProviderKind,
};

const PERSIST_REPOSITORY_PROVIDER_LINK_OPERATION: &str = "store_persist_repository_provider_link";
const RELINK_REPOSITORY_PROVIDER_LINK_OPERATION: &str = "store_relink_repository_provider_link";
const EXPECTED_REPOSITORY_PROVIDER_LINK_CHANGED: &str =
    "repository provider link changed during automatic relink";
const APPLY_REVIEW_EFFECTS_OPERATION: &str = "store_apply_pull_request_review_effects";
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
const AMBIGUOUS_PROVIDER_REPOSITORY_PATH: &str =
    "provider repository path matches multiple rows in one account";

pub fn replace_current_review_comparison(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    capture: &ReviewComparisonCapture,
) -> Result<()> {
    write_transaction(
        connection,
        REPLACE_REVIEW_COMPARISON_OPERATION,
        REVIEW_ANALYSIS_TABLE,
        |connection| {
            review_analysis::replace_current_review_comparison(connection, snapshot, scope, capture)
        },
    )
}

pub fn save_review_analysis(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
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
                connection, snapshot, analysis, inventory, capture, saved_at,
            )
        },
    )
}

pub fn snapshot_review_publication(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    selector: &ReviewPublicationSelector,
) -> Result<ReviewPublicationBaseline> {
    review_analysis::snapshot_review_publication(connection, snapshot, selector)
}

pub fn publish_review_analysis(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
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
                connection, snapshot, baseline, analysis, inventory, capture, saved_at,
            )
        },
    )
}

pub fn begin_review_analysis_publication(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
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
                connection, snapshot, baseline, analysis, inventory, capture, saved_at,
            )
        },
    )
}

pub fn publish_review_analysis_stack(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    page: &ReviewAnalysisPage,
) -> Result<shared_types::ReviewAnalysisManifest> {
    write_transaction(
        connection,
        PUBLISH_REVIEW_ANALYSIS_OPERATION,
        REVIEW_ANALYSIS_TABLE,
        |connection| {
            review_analysis::publish_review_analysis_stack(connection, snapshot, scope, page)
        },
    )
}

pub fn complete_review_analysis_publication(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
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
                let current = repository_provider_link::find_by_provider_repository(
                    snapshot,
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
                connection, snapshot, scope, generation, capture,
            )
        },
    )
}

pub fn get_review_analysis_manifest(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<shared_types::ReviewAnalysisManifest>> {
    review_analysis::get_review_analysis_manifest(connection, snapshot, scope)
}

pub fn get_review_analysis_order_rule_digest(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<String>> {
    review_analysis::get_review_analysis_order_rule_digest(connection, snapshot, scope)
}

pub fn get_review_analysis_page(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<shared_types::ReviewAnalysisPage>> {
    review_analysis::get_review_analysis_page(connection, snapshot, scope, ordinal)
}

pub fn get_review_analysis_file(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    file_id: &str,
) -> Result<Option<shared_types::ReviewFile>> {
    review_analysis::get_review_analysis_file(connection, snapshot, scope, file_id)
}

pub fn has_review_analysis(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<bool> {
    review_analysis::has_review_analysis(connection, snapshot, scope)
}

pub fn current_review_analysis_scope(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    selector: &ReviewPublicationSelector,
) -> Result<Option<ReviewAnalysisScope>> {
    review_analysis::current_review_analysis_scope(connection, snapshot, selector)
}

pub fn load_review_node_expansions(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<Vec<shared_types::ReviewNodeId>>> {
    review_analysis::load_review_node_expansions(connection, snapshot, scope, ordinal)
}

pub fn set_review_density(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    request: &SetReviewDensityRequest,
) -> Result<()> {
    write_transaction(
        connection,
        SET_REVIEW_DENSITY_OPERATION,
        REVIEW_ANALYSIS_SETTINGS_TABLE,
        |connection| review_analysis::set_review_density(connection, snapshot, request),
    )
}

pub fn review_density(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    provider_account_id: &str,
) -> Result<Option<ReviewDensity>> {
    review_analysis::review_density(connection, snapshot, provider_account_id)
}

pub fn replace_configured_review_teammates(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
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
                snapshot,
                provider_account_id,
                logins,
            )
        },
    )
}

pub fn list_configured_review_teammates(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    provider_account_id: &str,
) -> Result<Vec<String>> {
    review_analysis::list_configured_review_teammates(connection, snapshot, provider_account_id)
}

pub fn set_review_node_expanded(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    request: &SetReviewNodeExpandedRequest,
) -> Result<()> {
    write_transaction(
        connection,
        SET_REVIEW_NODE_EXPANDED_OPERATION,
        REVIEW_ANALYSIS_NODE_EXPANSION_TABLE,
        |connection| review_analysis::set_review_node_expanded(connection, snapshot, request),
    )
}

pub fn set_review_nodes_expanded(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    request: &SetReviewNodesExpandedRequest,
) -> Result<()> {
    write_transaction(
        connection,
        SET_REVIEW_NODE_EXPANDED_OPERATION,
        REVIEW_ANALYSIS_NODE_EXPANSION_TABLE,
        |connection| review_analysis::set_review_nodes_expanded(connection, snapshot, request),
    )
}

#[cfg(feature = "test-fixtures")]
pub(crate) fn upsert_repository(engine: &DurableEngine, record: &RepositoryRecord) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        repository::stage_upsert(snapshot, &mut writes, record)?;
        Ok((writes, ()))
    })
}

pub fn list_repositories(snapshot: &Snapshot) -> Result<Vec<RepositoryRecord>> {
    repository::list(snapshot)
}

pub fn find_repository(snapshot: &Snapshot, id: &RecordId) -> Result<Option<RepositoryRecord>> {
    repository::find(snapshot, id)
}

pub fn find_repository_by_canonical_git_dir(
    snapshot: &Snapshot,
    canonical_git_dir: &LocalDirectoryPath,
) -> Result<Option<RepositoryRecord>> {
    repository::find_by_canonical_git_dir(snapshot, canonical_git_dir)
}

pub(crate) fn upsert_worktree(engine: &DurableEngine, record: &WorktreeRecord) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        worktree::stage_upsert(snapshot, &mut writes, record)?;
        Ok((writes, ()))
    })
}

pub fn list_worktrees(
    snapshot: &Snapshot,
    repository_id: &RecordId,
) -> Result<Vec<WorktreeRecord>> {
    worktree::list_for_repository(snapshot, repository_id)
}

pub fn find_worktree(snapshot: &Snapshot, id: &RecordId) -> Result<Option<WorktreeRecord>> {
    worktree::find(snapshot, id)
}

pub(crate) fn upsert_provider_account(
    engine: &DurableEngine,
    record: &ProviderAccountRecord,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        provider_account::stage_upsert(snapshot, &mut writes, record)?;
        Ok((writes, ()))
    })
}

pub fn list_provider_accounts(snapshot: &Snapshot) -> Result<Vec<ProviderAccountRecord>> {
    provider_account::list(snapshot)
}

pub fn find_provider_account(
    snapshot: &Snapshot,
    id: &RecordId,
) -> Result<Option<ProviderAccountRecord>> {
    provider_account::find(snapshot, id)
}

pub fn find_provider_account_by_natural_key(
    snapshot: &Snapshot,
    provider_kind: StoredProviderKind,
    host: &ProviderHost,
    origin: &str,
    remote_account_id: &str,
) -> Result<Option<ProviderAccountRecord>> {
    provider_account::find_by_natural_key(snapshot, provider_kind, host, origin, remote_account_id)
}

#[cfg(feature = "test-fixtures")]
pub(crate) fn upsert_provider_repository(
    engine: &DurableEngine,
    record: &ProviderRepositoryRecord,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        provider_repository::stage_upsert(snapshot, &mut writes, record, None)?;
        Ok((writes, ()))
    })
}

pub(crate) fn cache_provider_repository(
    engine: &DurableEngine,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if let Some(cached) = provider_repository::find_by_account_and_remote_repository_id(
            snapshot,
            provider_account_id,
            remote_repository_id,
        )? {
            if cached.full_path == full_path {
                return Ok((writes, cached));
            }
            let renamed = provider_repository::stage_rename(
                snapshot,
                &mut writes,
                provider_account_id,
                remote_repository_id,
                full_path,
            )?;
            return Ok((writes, renamed));
        }
        let record = ProviderRepositoryRecord {
            id: RecordId::generate()?,
            provider_account_id: provider_account_id.clone(),
            remote_repository_id: remote_repository_id.to_owned(),
            display_name: full_path.to_owned(),
            full_path: full_path.to_owned(),
        };
        provider_repository::stage_upsert(snapshot, &mut writes, &record, None)?;
        Ok((writes, record))
    })
}

pub(crate) fn rename_provider_repository(
    engine: &DurableEngine,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let renamed = provider_repository::stage_rename(
            snapshot,
            &mut writes,
            provider_account_id,
            remote_repository_id,
            full_path,
        )?;
        Ok((writes, renamed))
    })
}

pub(crate) fn supersede_provider_repository_path(
    engine: &DurableEngine,
    cached: &ProviderRepositoryRecord,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    engine.commit_optimistic(|snapshot| {
        let current = provider_repository::find(snapshot, &cached.id)?;
        if current.as_ref() != Some(cached)
            || cached.remote_repository_id == remote_repository_id
            || !cached.full_path.eq_ignore_ascii_case(full_path)
        {
            return Err(Error::ProviderRepositoryIdentityChanged {
                full_path: full_path.to_owned(),
            });
        }
        let mut writes = WriteSet::new();
        provider_repository::stage_supersede(snapshot, &mut writes, &cached.id)?;
        let registered = provider_repository::stage_register(
            snapshot,
            &mut writes,
            &cached.provider_account_id,
            remote_repository_id,
            full_path,
            full_path,
            Some(&cached.id),
        )?;
        Ok((writes, registered))
    })
}

pub fn list_provider_repositories(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
) -> Result<ProviderRepositoryListing> {
    provider_repository::list_for_account(snapshot, provider_account_id)
}

pub fn find_provider_repository_by_full_path(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
    full_path: &str,
) -> Result<Option<ProviderRepositoryRecord>> {
    provider_repository::find_by_account_and_full_path(snapshot, provider_account_id, full_path)
}

pub fn find_provider_repositories_by_accounts_and_full_path(
    snapshot: &Snapshot,
    provider_account_ids: &[RecordId],
    full_path: &str,
) -> Result<Vec<ProviderRepositoryRecord>> {
    provider_repository::find_by_accounts_and_full_path(snapshot, provider_account_ids, full_path)
}

pub fn find_linked_repositories_by_accounts_and_full_path(
    snapshot: &Snapshot,
    provider_account_ids: &[RecordId],
    full_path: &str,
) -> Result<Vec<(ProviderRepositoryRecord, RepositoryProviderLinkRecord, Option<RepositoryRecord>)>>
{
    let provider_repositories = find_provider_repositories_by_accounts_and_full_path(
        snapshot,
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
            snapshot,
            &provider_repository.id,
        )?
        else {
            continue;
        };
        let local_repository = find_repository(snapshot, &link.local_repository_id)?;
        linked.push((provider_repository, link, local_repository));
    }
    Ok(linked)
}

pub fn find_provider_repository_by_remote_id(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
) -> Result<Option<ProviderRepositoryRecord>> {
    provider_repository::find_by_account_and_remote_repository_id(
        snapshot,
        provider_account_id,
        remote_repository_id,
    )
}

pub fn find_provider_repository(
    snapshot: &Snapshot,
    id: &RecordId,
) -> Result<Option<ProviderRepositoryRecord>> {
    provider_repository::find(snapshot, id)
}

pub fn find_provider_repository_history(
    snapshot: &Snapshot,
    id: &RecordId,
) -> Result<Option<crate::sql::records::ProviderRepositoryHistoryRecord>> {
    provider_repository::find_history(snapshot, id)
}

pub fn find_provider_accounts_by_host(
    snapshot: &Snapshot,
    host: &ProviderHost,
) -> Result<Vec<ProviderAccountRecord>> {
    provider_account::find_all_by_host(snapshot, host)
}

pub fn find_repository_provider_link_by_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Option<RepositoryProviderLinkRecord>> {
    repository_provider_link::find_by_provider_repository(snapshot, provider_repository_id)
}

pub fn find_repository_provider_link_by_local_repository(
    snapshot: &Snapshot,
    local_repository_id: &RecordId,
) -> Result<Option<RepositoryProviderLinkRecord>> {
    repository_provider_link::find_by_local_repository(snapshot, local_repository_id)
}

pub(crate) fn persist_repository_provider_link(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        engine,
        connection,
        repository,
        provider_repository,
        updated_at,
        LinkWriteMode::Persist,
    )
}

pub(crate) fn relink_repository_provider_link(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        engine,
        connection,
        repository,
        provider_repository,
        updated_at,
        LinkWriteMode::Relink,
    )
}

pub(crate) fn relink_repository_provider_link_if_current(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
    expected_link: &RepositoryProviderLinkRecord,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        engine,
        connection,
        repository,
        provider_repository,
        updated_at,
        LinkWriteMode::RelinkIfCurrent(expected_link),
    )
}

#[derive(Clone, Copy)]
enum LinkWriteMode<'a> {
    Persist,
    Relink,
    RelinkIfCurrent(&'a RepositoryProviderLinkRecord),
}

impl LinkWriteMode<'_> {
    fn replaces_existing(self) -> bool {
        !matches!(self, Self::Persist)
    }

    fn replaces_local(self) -> bool {
        matches!(self, Self::Relink)
    }

    fn expected_link(self) -> Option<&'static RepositoryProviderLinkRecord> {
        None
    }
}

fn write_repository_provider_link(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
    mode: LinkWriteMode,
) -> Result<RepositoryProviderLinkOutcome> {
    let replace_existing = mode.replaces_existing();
    let replace_local = mode.replaces_local();
    let operation = if replace_existing {
        RELINK_REPOSITORY_PROVIDER_LINK_OPERATION
    } else {
        PERSIST_REPOSITORY_PROVIDER_LINK_OPERATION
    };
    let outcome = engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if let Some(expected) = mode.expected_link() {
            let current = repository_provider_link::find_by_provider_repository(
                snapshot,
                &provider_repository.id,
            )?;
            if !current.is_some_and(|link| {
                link.id == expected.id && link.local_repository_id == expected.local_repository_id
            }) {
                return Err(Error::Store {
                    operation,
                    table: REPOSITORY_PROVIDER_LINK_TABLE.to_string(),
                    detail: EXPECTED_REPOSITORY_PROVIDER_LINK_CHANGED.to_string(),
                });
            }
        }
        let mut repository = repository.clone();
        if let Some(existing) =
            repository::find_by_canonical_git_dir(snapshot, &repository.canonical_git_dir)?
        {
            repository.id = existing.id;
            repository.canonical_git_dir = existing.canonical_git_dir;
            repository.last_opened_at = existing.last_opened_at;
            repository.pinned_rank = existing.pinned_rank;
        }
        // see NGG-344: ownership is decided before any row is written,
        // so a refused link leaves no repository behind.
        let existing_link =
            repository_provider_link::find_by_local_repository(snapshot, &repository.id)?;
        let provider_owner = repository_provider_link::find_by_provider_repository(
            snapshot,
            &provider_repository.id,
        )?;
        let reused_link_id = match existing_link {
            Some(existing)
                if existing.provider_repository_id != provider_repository.id && !replace_local =>
            {
                return Ok((
                    writes,
                    RepositoryProviderLinkOutcome::AlreadyLinkedElsewhere(existing),
                ));
            }
            Some(existing) => {
                if let Some(owner) = provider_owner
                    && owner.id != existing.id
                {
                    return Ok((
                        writes,
                        RepositoryProviderLinkOutcome::ProviderRepositoryAlreadyLinked(owner),
                    ));
                }
                Some(existing.id)
            }
            None => match provider_owner {
                Some(owner) if replace_existing => Some(owner.id),
                Some(owner) => {
                    return Ok((
                        writes,
                        RepositoryProviderLinkOutcome::ProviderRepositoryAlreadyLinked(owner),
                    ));
                }
                None => None,
            },
        };
        repository::stage_upsert(snapshot, &mut writes, &repository)?;
        provider_repository::stage_upsert(snapshot, &mut writes, provider_repository, None)?;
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
        repository_provider_link::stage_upsert(snapshot, &mut writes, &record)?;
        Ok((writes, RepositoryProviderLinkOutcome::Linked(record)))
    })?;
    if let RepositoryProviderLinkOutcome::Linked(link) = &outcome {
        write_transaction(connection, operation, REVIEW_DRAFT_TABLE, |connection| {
            ReviewDraftRepository::rebind_for_provider_repository(
                connection,
                &link.provider_repository_id,
                &link.local_repository_id,
            )
            .map(|_| ())
        })?;
    }
    Ok(outcome)
}

pub(crate) fn remove_repository_provider_link(
    engine: &DurableEngine,
    provider_repository_id: &RecordId,
    link_id: &RecordId,
    local_repository_id: &RecordId,
) -> Result<usize> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let removed = repository_provider_link::stage_delete_exact(
            snapshot,
            &mut writes,
            provider_repository_id,
            link_id,
            local_repository_id,
        )?;
        Ok((writes, removed))
    })
}

#[cfg(feature = "test-support")]
pub fn test_delete_repository_provider_link(
    engine: &DurableEngine,
    local_repository_id: &RecordId,
) -> Result<usize> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let removed = match repository_provider_link::find_by_local_repository(
            snapshot,
            local_repository_id,
        )? {
            Some(link) => repository_provider_link::stage_delete_exact(
                snapshot,
                &mut writes,
                &link.provider_repository_id,
                &link.id,
                &link.local_repository_id,
            )?,
            None => 0,
        };
        Ok((writes, removed))
    })
}

fn apply_review_effects(
    connection: &mut SqliteConnection,
    effects: &[ReviewAnalysisEffect],
    observed_at: i64,
) -> Result<()> {
    unwrap_transaction(
        APPLY_REVIEW_EFFECTS_OPERATION,
        PULL_REQUEST_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|connection| {
            for effect in effects {
                review_analysis::register_review_publication_for_pull_request(
                    connection,
                    &effect.pull_request_id,
                    effect.inserted,
                )?;
                review_analysis::invalidate_review_comparison_for_head_change(
                    connection,
                    &effect.pull_request_id,
                    effect.invalidates_comparison,
                    observed_at,
                )?;
            }
            Ok(())
        }),
    )
}

pub(crate) fn upsert_pull_request(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    record: &PullRequestRecord,
) -> Result<HeadReconciliation> {
    let change = engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let change = pull_request::stage_upsert_metadata(
            snapshot,
            &mut writes,
            &mut CacheRevisions::new(),
            record,
        )?;
        Ok((writes, change))
    })?;
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let mut revisions = CacheRevisions::new();
        pull_request::stage_recompute_stack_membership(
            snapshot,
            &mut writes,
            &mut revisions,
            &record.provider_repository_id,
        )?;
        if let Some(previous_repository_id) = &change.previous_repository_id {
            pull_request::stage_recompute_stack_membership(
                snapshot,
                &mut writes,
                &mut revisions,
                previous_repository_id,
            )?;
        }
        Ok((writes, ()))
    })?;
    apply_review_effects(
        connection,
        &[ReviewAnalysisEffect {
            pull_request_id: record.id.clone(),
            inserted: change.inserted,
            invalidates_comparison: change.head_changed || change.base_changed,
        }],
        record.fetched_at,
    )?;
    Ok(HeadReconciliation {
        advanced_drafts: 0,
        staled_comments: 0,
        head_changed: change.head_changed,
    })
}

pub(crate) fn insert_review_pull_request_if_missing(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    record: &PullRequestRecord,
) -> Result<RecordId> {
    let (id, created) = engine.commit_optimistic(|snapshot| {
        if let Some(existing) = pull_request::find_by_provider_repository_and_number(
            snapshot,
            &record.provider_repository_id,
            record.number,
        )? {
            return Ok((WriteSet::new(), (existing.id, false)));
        }
        let mut writes = WriteSet::new();
        let id = pull_request::stage_insert_for_review_identity(
            snapshot,
            &mut writes,
            &mut CacheRevisions::new(),
            record,
        )?;
        let created = id == record.id;
        Ok((writes, (id, created)))
    })?;
    if created {
        apply_review_effects(
            connection,
            &[ReviewAnalysisEffect {
                pull_request_id: id.clone(),
                inserted: true,
                invalidates_comparison: false,
            }],
            record.fetched_at,
        )?;
    }
    Ok(id)
}

pub(crate) fn advance_pull_request_head(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    pull_request_id: &RecordId,
    head_oid: &CommitOid,
    observed_at: i64,
) -> Result<HeadReconciliation> {
    let head_changed = engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let head_changed = pull_request::stage_reconcile_head(
            snapshot,
            &mut writes,
            &mut CacheRevisions::new(),
            pull_request_id,
            head_oid,
            observed_at,
        )?;
        Ok((writes, head_changed))
    })?;
    apply_review_effects(
        connection,
        &[ReviewAnalysisEffect {
            pull_request_id: pull_request_id.clone(),
            inserted: false,
            invalidates_comparison: head_changed,
        }],
        observed_at,
    )?;
    Ok(HeadReconciliation { advanced_drafts: 0, staled_comments: 0, head_changed })
}

pub fn list_pull_requests(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<PullRequestRecord>> {
    pull_request::list_for_provider_repository(snapshot, provider_repository_id)
}

pub fn list_pull_request_reviewers(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<Vec<PullRequestReviewer>> {
    pull_request_reviewer::list_for_pull_request(snapshot, pull_request_id)
}

pub fn list_pull_requests_matching_filter(
    snapshot: &Snapshot,
    filter: &PrQuery,
) -> Result<SavedPrViewMatches> {
    pr_query::list_matching_scoped(snapshot, None, filter)
}

pub fn list_pull_requests_matching_filter_for_accounts(
    snapshot: &Snapshot,
    account_ids: &[RecordId],
    filter: &PrQuery,
) -> Result<SavedPrViewMatches> {
    pr_query::list_matching_scoped(snapshot, Some(account_ids), filter)
}

pub fn find_pull_request(snapshot: &Snapshot, id: &RecordId) -> Result<Option<PullRequestRecord>> {
    pull_request::find(snapshot, id)
}

pub fn find_pull_request_by_provider_repository_and_remote_id(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
    remote_pull_request_id: &str,
) -> Result<Option<PullRequestRecord>> {
    pull_request::find_by_provider_repository_and_remote_id(
        snapshot,
        provider_repository_id,
        remote_pull_request_id,
    )
}

pub fn find_pull_request_by_provider_repository_and_number(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
    number: i32,
) -> Result<Option<PullRequestRecord>> {
    pull_request::find_by_provider_repository_and_number(snapshot, provider_repository_id, number)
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
    snapshot: &Snapshot,
    account_ids: &[RecordId],
    filter: &PrQuery,
) -> Result<SavedPrViewMatchCount> {
    pr_query::count_matching_scoped(snapshot, Some(account_ids), filter)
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
    snapshot: &Snapshot,
) -> Result<SavedPrViewMatches> {
    let view =
        find_saved_pr_view_for_account(connection, scope, saved_view_id)?.ok_or_else(|| {
            Error::Validation {
                reason: format!("{SAVED_PR_VIEW_NOT_FOUND}: {}", saved_view_id.as_str()),
            }
        })?;
    pr_query::list_matching_scoped(snapshot, Some(std::slice::from_ref(scope)), &view.filter)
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

pub(crate) fn begin_pull_request_refresh(
    engine: &DurableEngine,
    scope: &PullRequestSyncScope,
    started_at: i64,
) -> Result<PullRequestSyncState> {
    pull_request_sync::begin(engine, scope, started_at, false)
}

pub(crate) fn begin_pull_request_full_refresh(
    engine: &DurableEngine,
    scope: &PullRequestSyncScope,
    started_at: i64,
) -> Result<PullRequestSyncState> {
    pull_request_sync::begin(engine, scope, started_at, true)
}

pub(crate) fn ingest_pull_request_page(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    page: &PullRequestPage,
) -> Result<PullRequestPageOutcome> {
    let (outcome, effects) = pull_request_sync::ingest_page(engine, page)?;
    apply_review_effects(connection, &effects, page.observed_at)?;
    Ok(outcome)
}

pub(crate) fn apply_pull_request_inbox_page(
    engine: &DurableEngine,
    connection: &mut SqliteConnection,
    sweep: &PullRequestInboxSweep,
    items: &[PullRequestInboxObservation],
    observed_at: i64,
) -> Result<PullRequestInboxPageOutcome> {
    let (outcome, effects) =
        pull_request_inbox::apply_pull_request_inbox_page(engine, sweep, items, observed_at)?;
    apply_review_effects(connection, &effects, observed_at)?;
    Ok(outcome)
}

pub(crate) fn fail_pull_request_refresh(
    engine: &DurableEngine,
    scope: &PullRequestSyncScope,
    generation: i64,
    expected_revision: i64,
    failure: PullRequestSyncFailure,
    failed_at: i64,
) -> Result<PullRequestSyncState> {
    pull_request_sync::fail(engine, scope, generation, expected_revision, failure, failed_at)
}

pub fn find_pull_request_sync_state(
    snapshot: &Snapshot,
    scope: &PullRequestSyncScope,
) -> Result<Option<PullRequestSyncState>> {
    pull_request_sync::find_state(snapshot, scope)
}
