pub(crate) use crate::sql::presets::stage_seed_default_presets_once as seed_default_presets_once;
pub(crate) use crate::sql::pull_request_inbox::apply_pull_request_inbox_page;
pub use crate::sql::pull_request_sync::find_state as find_pull_request_sync_state;
pub(crate) use crate::sql::pull_request_sync::{
    fail as fail_pull_request_refresh, ingest_page as ingest_pull_request_page,
};
pub(crate) use crate::sql::repositories::draft_comment::stage_append as append_draft_comment;
pub(crate) use crate::sql::repositories::draft_comment::stage_delete_by_id as delete_draft_comment;
pub use crate::sql::repositories::draft_comment::{
    count_for_draft as count_draft_comments, list_for_draft as list_draft_comments,
};
pub(crate) use crate::sql::repositories::provider_account::stage_upsert as upsert_provider_account;
pub use crate::sql::repositories::provider_account::{
    find as find_provider_account, find_all_by_host as find_provider_accounts_by_host,
    find_by_natural_key as find_provider_account_by_natural_key, list as list_provider_accounts,
};
pub(crate) use crate::sql::repositories::provider_repository::stage_rename as rename_provider_repository;
pub use crate::sql::repositories::provider_repository::{
    find as find_provider_repository,
    find_by_account_and_full_path as find_provider_repository_by_full_path,
    find_by_account_and_remote_repository_id as find_provider_repository_by_remote_id,
    find_by_accounts_and_full_path as find_provider_repositories_by_accounts_and_full_path,
    find_history as find_provider_repository_history,
    list_for_account as list_provider_repositories,
};
pub use crate::sql::repositories::pull_request::{
    find as find_pull_request,
    find_by_provider_repository_and_number as find_pull_request_by_provider_repository_and_number,
    find_by_provider_repository_and_remote_id as find_pull_request_by_provider_repository_and_remote_id,
    identities_for_provider_repository as list_pull_request_identities,
    list_for_provider_repository as list_pull_requests,
    open_numbers_for_provider_repository as list_open_pull_request_numbers,
    updated_since_for_provider_repository as list_pull_requests_updated_since,
};
pub use crate::sql::repositories::repository::{
    find as find_repository, find_by_canonical_git_dir as find_repository_by_canonical_git_dir,
    list as list_repositories,
};
pub(crate) use crate::sql::repositories::repository_provider_link::stage_delete_exact as remove_repository_provider_link;
pub use crate::sql::repositories::repository_provider_link::{
    find_by_local_repository as find_repository_provider_link_by_local_repository,
    find_by_provider_repository as find_repository_provider_link_by_provider_repository,
};
pub(crate) use crate::sql::repositories::review_draft::stage_transition_state as stage_review_draft_transition;
pub use crate::sql::repositories::review_draft::{
    find as find_review_draft,
    find_submission_started_at as find_review_draft_submission_started_at,
    has_interrupted_submissions as has_interrupted_review_draft_submissions,
    list_by_state as list_review_drafts_by_state,
    list_for_pull_request as list_review_drafts_for_pull_request,
};
pub use crate::sql::repositories::saved_pr_view::load_owned as load_saved_pr_views_owned_by_account;
pub(crate) use crate::sql::repositories::saved_pr_view::stage_delete_owned as delete_saved_pr_view;
pub(crate) use crate::sql::repositories::saved_pr_view::stage_reorder_owned as reorder_saved_pr_views;
pub(crate) use crate::sql::repositories::saved_pr_view::stage_upsert as upsert_saved_pr_view;
pub(crate) use crate::sql::repositories::worktree::stage_upsert as upsert_worktree;
pub use crate::sql::repositories::worktree::{
    find as find_worktree, list_for_repository as list_worktrees,
};

use std::collections::HashSet;

use shared_errors::{Error, Result, SavedPrViewRejection};
use shared_types::PrQuery;

use crate::durable_engine::DurableEngine;
use crate::engine::{Snapshot, WriteSet};
use crate::sql::filter::{SavedPrViewLoad, SavedPrViewRecord};
use crate::sql::limits::SAVED_PR_VIEW_LIST_LIMIT;
use crate::sql::pull_request_sync::{
    self, PullRequestSyncScope, PullRequestSyncState, ReviewAnalysisEffect,
};
use crate::sql::records::{
    DraftCommentRecord, ProviderRepositoryRecord, PullRequestRecord, RepositoryProviderLinkOutcome,
    RepositoryProviderLinkRecord, RepositoryRecord, ReviewDraftRecord, StoredDraftComment,
};
use crate::sql::repositories::draft_comment;
use crate::sql::repositories::pr_query::{self, SavedPrViewMatchCount, SavedPrViewMatches};
use crate::sql::repositories::provider_repository;
use crate::sql::repositories::pull_request::{self, HeadReconciliation, StagedPullRequests};
use crate::sql::repositories::repository;
use crate::sql::repositories::repository_provider_link;
use crate::sql::repositories::review_analysis;
use crate::sql::repositories::review_draft;
use crate::sql::repositories::saved_pr_view;
use crate::sql::subjects::{PULL_REQUEST_TABLE, REPOSITORY_PROVIDER_LINK_TABLE};
use crate::sql::types::{CommitOid, OutboxConflictReason, OutboxState, RecordId};

const PERSIST_REPOSITORY_PROVIDER_LINK_OPERATION: &str = "store_persist_repository_provider_link";
const RELINK_REPOSITORY_PROVIDER_LINK_OPERATION: &str = "store_relink_repository_provider_link";
const EXPECTED_REPOSITORY_PROVIDER_LINK_CHANGED: &str =
    "repository provider link changed during automatic relink";
const DISCARD_STATE_CONFLICT: &str = "only a drafting or unconfirmed review draft can be discarded";
const SUBMISSION_PULL_REQUEST_CHANGED: &str = "review draft pull request changed during submission";
const SAVED_PR_VIEW_NOT_FOUND: &str = "saved pr view was not found";
const SAVED_PR_VIEW_LIMIT_UNREPRESENTABLE: &str =
    "saved view account limit is unrepresentable as usize";
const AMBIGUOUS_PROVIDER_REPOSITORY_PATH: &str =
    "provider repository path matches multiple rows in one account";

pub(crate) fn cache_provider_repository(
    engine: &DurableEngine,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    engine.update(|snapshot, writes| {
        if let Some(cached) = provider_repository::find_by_account_and_remote_repository_id(
            snapshot,
            provider_account_id,
            remote_repository_id,
        )? {
            if cached.full_path == full_path {
                return Ok(cached);
            }
            let renamed = provider_repository::stage_rename(
                snapshot,
                writes,
                provider_account_id,
                remote_repository_id,
                full_path,
            )?;
            return Ok(renamed);
        }
        let record = ProviderRepositoryRecord {
            id: RecordId::generate()?,
            provider_account_id: provider_account_id.clone(),
            remote_repository_id: remote_repository_id.to_owned(),
            display_name: full_path.to_owned(),
            full_path: full_path.to_owned(),
        };
        provider_repository::stage_upsert(snapshot, writes, &record, None)?;
        Ok(record)
    })
}

pub(crate) fn supersede_provider_repository_path(
    engine: &DurableEngine,
    cached: &ProviderRepositoryRecord,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    engine.update(|snapshot, writes| {
        let current = provider_repository::find(snapshot, &cached.id)?;
        if current.as_ref() != Some(cached)
            || cached.remote_repository_id == remote_repository_id
            || !cached.full_path.eq_ignore_ascii_case(full_path)
        {
            return Err(Error::ProviderRepositoryIdentityChanged {
                full_path: full_path.to_owned(),
            });
        }
        provider_repository::stage_supersede(snapshot, writes, &cached.id)?;
        provider_repository::stage_register(
            snapshot,
            writes,
            &cached.provider_account_id,
            remote_repository_id,
            full_path,
            full_path,
            Some(&cached.id),
        )
    })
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

pub(crate) fn persist_repository_provider_link(
    engine: &DurableEngine,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        engine,
        repository,
        provider_repository,
        updated_at,
        LinkWriteMode::Persist,
    )
}

pub(crate) fn relink_repository_provider_link(
    engine: &DurableEngine,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        engine,
        repository,
        provider_repository,
        updated_at,
        LinkWriteMode::Relink,
    )
}

pub(crate) fn relink_repository_provider_link_if_current(
    engine: &DurableEngine,
    repository: &RepositoryRecord,
    provider_repository: &ProviderRepositoryRecord,
    updated_at: i64,
    expected_link: &RepositoryProviderLinkRecord,
) -> Result<RepositoryProviderLinkOutcome> {
    write_repository_provider_link(
        engine,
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

impl<'a> LinkWriteMode<'a> {
    fn replaces_existing(self) -> bool {
        !matches!(self, Self::Persist)
    }

    fn replaces_local(self) -> bool {
        matches!(self, Self::Relink)
    }

    fn expected_link(self) -> Option<&'a RepositoryProviderLinkRecord> {
        match self {
            Self::RelinkIfCurrent(link) => Some(link),
            Self::Persist | Self::Relink => None,
        }
    }
}

fn write_repository_provider_link(
    engine: &DurableEngine,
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
    engine.commit_optimistic(|snapshot| {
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
        // Ownership is decided before any row is written,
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
        review_draft::stage_rebind_for_provider_repository(
            snapshot,
            &mut writes,
            &record.provider_repository_id,
            &record.local_repository_id,
        )?;
        Ok((writes, RepositoryProviderLinkOutcome::Linked(record)))
    })
}

pub(crate) fn upsert_pull_request(
    engine: &DurableEngine,
    record: &PullRequestRecord,
) -> Result<HeadReconciliation> {
    engine.commit_optimistic(|snapshot| stage_pull_request_upsert(snapshot, record))
}

pub(crate) fn align_pull_request_observation(
    engine: &DurableEngine,
    provider_repository_id: &RecordId,
    number: i32,
    head_oid: &CommitOid,
    base_oid: Option<&CommitOid>,
    observed_at: i64,
) -> Result<HeadReconciliation> {
    engine.commit_optimistic(|snapshot| {
        let mut record = pull_request::find_by_provider_repository_and_number(
            snapshot,
            provider_repository_id,
            number,
        )?
        .ok_or_else(|| Error::RecordNotFound {
            table: PULL_REQUEST_TABLE,
            detail: format!("{provider_repository_id}#{number}"),
        })?;
        record.head_oid = head_oid.clone();
        record.base_oid = base_oid.cloned();
        record.fetched_at = observed_at;
        stage_pull_request_upsert(snapshot, &record)
    })
}

fn stage_pull_request_upsert(
    snapshot: &Snapshot,
    record: &PullRequestRecord,
) -> Result<(WriteSet, HeadReconciliation)> {
    let mut writes = WriteSet::new();
    let mut staged = StagedPullRequests::new();
    let change = pull_request::stage_upsert_metadata(snapshot, &mut writes, &mut staged, record)?;
    pull_request::stage_recompute_stack_membership(
        snapshot,
        &mut writes,
        &mut staged,
        &record.provider_repository_id,
    )?;
    if let Some(previous_repository_id) = &change.previous_repository_id {
        pull_request::stage_recompute_stack_membership(
            snapshot,
            &mut writes,
            &mut staged,
            previous_repository_id,
        )?;
    }
    if change.observation_changed {
        pull_request_sync::stage_revision_advance(
            snapshot,
            &mut writes,
            &record.provider_repository_id,
        )?;
        if let Some(previous_repository_id) = &change.previous_repository_id {
            pull_request_sync::stage_revision_advance(
                snapshot,
                &mut writes,
                previous_repository_id,
            )?;
        }
    }
    review_analysis::stage_review_effects(
        snapshot,
        &mut writes,
        &[ReviewAnalysisEffect {
            pull_request_id: record.id.clone(),
            inserted: change.inserted,
            invalidates_comparison: change.head_changed || change.base_changed,
        }],
        record.fetched_at,
    )?;
    let reconciliation = HeadReconciliation {
        advanced_drafts: change.drafts.advanced_drafts,
        staled_comments: change.drafts.staled_comments,
        head_changed: change.head_changed,
    };
    Ok((writes, reconciliation))
}

pub(crate) fn insert_review_pull_request_if_missing(
    engine: &DurableEngine,
    record: &PullRequestRecord,
) -> Result<RecordId> {
    engine.commit_optimistic(|snapshot| {
        if let Some(existing) = pull_request::find_by_provider_repository_and_number(
            snapshot,
            &record.provider_repository_id,
            record.number,
        )? {
            return Ok((WriteSet::new(), existing.id));
        }
        let mut writes = WriteSet::new();
        let id = pull_request::stage_insert_for_review_identity(
            snapshot,
            &mut writes,
            &mut StagedPullRequests::new(),
            record,
        )?;
        if id == record.id {
            review_analysis::stage_review_effects(
                snapshot,
                &mut writes,
                &[ReviewAnalysisEffect {
                    pull_request_id: id.clone(),
                    inserted: true,
                    invalidates_comparison: false,
                }],
                record.fetched_at,
            )?;
        }
        Ok((writes, id))
    })
}

pub(crate) fn advance_pull_request_head(
    engine: &DurableEngine,
    pull_request_id: &RecordId,
    head_oid: &CommitOid,
    observed_at: i64,
) -> Result<HeadReconciliation> {
    engine.update(|snapshot, writes| {
        let reconciliation = pull_request::stage_reconcile_head(
            snapshot,
            writes,
            &mut StagedPullRequests::new(),
            pull_request_id,
            head_oid,
            observed_at,
        )?;
        review_analysis::stage_review_effects(
            snapshot,
            writes,
            &[ReviewAnalysisEffect {
                pull_request_id: pull_request_id.clone(),
                inserted: false,
                invalidates_comparison: reconciliation.head_changed,
            }],
            observed_at,
        )?;
        Ok(reconciliation)
    })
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

pub(crate) fn save_review_draft(
    engine: &DurableEngine,
    draft: &ReviewDraftRecord,
    comments: &[DraftCommentRecord],
    expected_revision: Option<&str>,
) -> Result<(usize, String)> {
    draft.validated()?;
    for comment in comments {
        comment.validated_for(draft)?;
    }
    engine.update(|snapshot, writes| {
        let base_moved = review_draft::find(snapshot, &draft.id)?
            .is_some_and(|stored| stored.base_oid != draft.base_oid);
        let saved = review_draft::stage_save_metadata(snapshot, writes, draft)?;
        review_draft::require_revision(snapshot, draft, expected_revision)?;
        let held = draft_comment::stage_replace_for_draft(
            snapshot,
            writes,
            &draft.id,
            &draft.head_oid,
            base_moved,
            comments,
        )?;
        Ok((held.len(), review_draft::review_draft_revision(&saved, &held)?))
    })
}

pub(crate) fn transition_review_draft_state(
    engine: &DurableEngine,
    id: &RecordId,
    expected: OutboxState,
    next: OutboxState,
    updated_at: i64,
) -> Result<()> {
    engine.update(|snapshot, writes| {
        review_draft::stage_transition_state(snapshot, writes, id, expected, next, updated_at)
    })
}

pub(crate) fn begin_review_draft_submission(
    engine: &DurableEngine,
    id: &RecordId,
    expected_pull_request_id: &RecordId,
    updated_at: i64,
    server_started_at: Option<i64>,
    expected_revision: Option<&str>,
) -> Result<(ReviewDraftRecord, Vec<StoredDraftComment>)> {
    engine.update(|snapshot, writes| {
        if let Some(expected) = expected_revision {
            let held = review_draft::require_stored(snapshot, id)?.record;
            review_draft::require_revision(snapshot, &held, Some(expected))?;
        }
        let started = review_draft::stage_begin_submission(
            snapshot,
            writes,
            id,
            updated_at,
            server_started_at,
        )?;
        if started.record.pull_request_id != *expected_pull_request_id {
            return Err(Error::Validation {
                reason: format!("{SUBMISSION_PULL_REQUEST_CHANGED}: {id}"),
            });
        }
        let comments = draft_comment::list_for_draft(snapshot, id)?;
        Ok((started.record, comments))
    })
}

// A stuck Submitting draft is swept to Unconfirmed and left to
// the same deliberate confirm/reopen exits a provider uncertainty uses.
pub fn recover_interrupted_review_draft_submissions(
    engine: &DurableEngine,
    swept_at: i64,
) -> Result<usize> {
    engine.update(|snapshot, writes| {
        let swept = review_draft::stage_sweep_interrupted_submissions(snapshot, writes, swept_at)?;
        Ok(swept)
    })
}

pub(crate) fn discard_review_draft(
    engine: &DurableEngine,
    id: &RecordId,
    discarded_at: i64,
) -> Result<()> {
    engine.update(|snapshot, writes| {
        let draft = review_draft::require_stored(snapshot, id)?.record;
        if !matches!(draft.state, OutboxState::Queued | OutboxState::Uncertain) {
            return Err(Error::Validation { reason: format!("{DISCARD_STATE_CONFLICT}: {id}") });
        }
        review_draft::stage_transition_state(
            snapshot,
            writes,
            id,
            draft.state,
            OutboxState::Conflict(OutboxConflictReason::Discarded),
            discarded_at,
        )
    })
}

// The only deliberate, user-driven exits from Unconfirmed.
pub(crate) fn confirm_review_draft_submission(
    engine: &DurableEngine,
    id: &RecordId,
    confirmed_at: i64,
) -> Result<()> {
    transition_review_draft_state(
        engine,
        id,
        OutboxState::Uncertain,
        OutboxState::Sent,
        confirmed_at,
    )
}

pub(crate) fn reopen_unconfirmed_review_draft(
    engine: &DurableEngine,
    id: &RecordId,
    reopened_at: i64,
) -> Result<()> {
    transition_review_draft_state(
        engine,
        id,
        OutboxState::Uncertain,
        OutboxState::Queued,
        reopened_at,
    )
}

pub(crate) fn follow_review_draft_base(
    engine: &DurableEngine,
    id: &RecordId,
    base_oid: &CommitOid,
    updated_at: i64,
) -> Result<()> {
    engine.update(|snapshot, writes| {
        review_draft::stage_follow_base(snapshot, writes, id, base_oid, updated_at)
    })
}

pub(crate) fn relocate_draft_comment_if_current(
    engine: &DurableEngine,
    expected_draft: &ReviewDraftRecord,
    expected_comment: &StoredDraftComment,
    line_start: i32,
    line_end: i32,
    anchor_head_oid: &CommitOid,
    context_hash: &str,
    relocated_at: i64,
) -> Result<bool> {
    engine.update(|snapshot, writes| {
        draft_comment::stage_relocate_if_current(
            snapshot,
            writes,
            expected_draft,
            expected_comment,
            draft_comment::CommentPlacement {
                line_start,
                line_end,
                anchor_head_oid,
                context_hash,
                updated_at: relocated_at,
            },
        )
    })
}

pub(crate) fn upsert_saved_pr_view_for_account(
    engine: &DurableEngine,
    account_id: &RecordId,
    record: &SavedPrViewRecord,
) -> Result<()> {
    engine.update(|snapshot, writes| {
        if record.provider_account_id.as_ref() != Some(account_id)
            || saved_pr_view::owned_elsewhere(snapshot, account_id, &record.id)?
        {
            return Err(Error::SavedPrView {
                reason: SavedPrViewRejection::NotOwnedByAccount {
                    view_id: record.id.as_str().to_string(),
                },
            });
        }
        if !saved_pr_view::exists_owned(snapshot, account_id, &record.id)? {
            let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT).map_err(|_| {
                Error::Validation { reason: SAVED_PR_VIEW_LIMIT_UNREPRESENTABLE.to_string() }
            })?;
            if saved_pr_view::count_owned(snapshot, account_id)? >= limit {
                return Err(Error::SavedPrView {
                    reason: SavedPrViewRejection::AccountLimitReached { limit },
                });
            }
        }
        saved_pr_view::stage_upsert(snapshot, writes, record)
    })
}

pub fn count_pull_requests_matching_filter_for_accounts(
    snapshot: &Snapshot,
    account_ids: &[RecordId],
    filter: &PrQuery,
) -> Result<SavedPrViewMatchCount> {
    pr_query::count_matching_scoped(snapshot, Some(account_ids), filter)
}

pub fn load_saved_pr_views(snapshot: &Snapshot) -> Result<SavedPrViewLoad> {
    saved_pr_view::load(snapshot, None)
}

pub fn load_saved_pr_views_for_account(
    snapshot: &Snapshot,
    account_id: &RecordId,
) -> Result<SavedPrViewLoad> {
    saved_pr_view::load(snapshot, Some(account_id))
}

pub fn find_saved_pr_view(snapshot: &Snapshot, id: &RecordId) -> Result<Option<SavedPrViewRecord>> {
    saved_pr_view::find(snapshot, None, id)
}

pub fn find_saved_pr_view_for_account(
    snapshot: &Snapshot,
    account_id: &RecordId,
    id: &RecordId,
) -> Result<Option<SavedPrViewRecord>> {
    saved_pr_view::find(snapshot, Some(account_id), id)
}

pub fn list_pull_requests_matching_saved_view(
    snapshot: &Snapshot,
    scope: &RecordId,
    saved_view_id: &RecordId,
) -> Result<SavedPrViewMatches> {
    let view =
        find_saved_pr_view_for_account(snapshot, scope, saved_view_id)?.ok_or_else(|| {
            Error::Validation {
                reason: format!("{SAVED_PR_VIEW_NOT_FOUND}: {}", saved_view_id.as_str()),
            }
        })?;
    pr_query::list_matching_scoped(snapshot, Some(std::slice::from_ref(scope)), &view.filter)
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
