use std::collections::HashSet;

use shared_errors::{Error, Result, SavedPrViewRejection};
use shared_types::PrQuery;

use crate::durable_engine::DurableEngine;
use crate::engine::{Snapshot, WriteSet};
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
use crate::sql::repositories::draft_comment;
use crate::sql::repositories::pr_query::{self, SavedPrViewMatchCount, SavedPrViewMatches};
use crate::sql::repositories::provider_account;
use crate::sql::repositories::provider_repository;
use crate::sql::repositories::pull_request::{self, HeadReconciliation, StagedPullRequests};
use crate::sql::repositories::pull_request_reviewer;
use crate::sql::repositories::repository;
use crate::sql::repositories::repository_provider_link;
use crate::sql::repositories::review_analysis;
use crate::sql::repositories::review_draft;
use crate::sql::repositories::saved_pr_view;
use crate::sql::repositories::worktree;
use crate::sql::subjects::{PULL_REQUEST_TABLE, REPOSITORY_PROVIDER_LINK_TABLE};
use crate::sql::types::{
    AnchorState, CommitOid, LocalDirectoryPath, OutboxConflictReason, OutboxState, ProviderHost,
    PullRequestSyncFailure, RecordId, StoredProviderKind,
};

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
        review_draft::stage_rebind_for_provider_repository(
            snapshot,
            &mut writes,
            &record.provider_repository_id,
            &record.local_repository_id,
        )?;
        Ok((writes, RepositoryProviderLinkOutcome::Linked(record)))
    })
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
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let reconciliation = pull_request::stage_reconcile_head(
            snapshot,
            &mut writes,
            &mut StagedPullRequests::new(),
            pull_request_id,
            head_oid,
            observed_at,
        )?;
        review_analysis::stage_review_effects(
            snapshot,
            &mut writes,
            &[ReviewAnalysisEffect {
                pull_request_id: pull_request_id.clone(),
                inserted: false,
                invalidates_comparison: reconciliation.head_changed,
            }],
            observed_at,
        )?;
        Ok((writes, reconciliation))
    })
}

pub fn list_pull_requests(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<PullRequestRecord>> {
    pull_request::list_for_provider_repository(snapshot, provider_repository_id)
}

pub fn list_pull_request_identities(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<(RecordId, i32)>> {
    pull_request::identities_for_provider_repository(snapshot, provider_repository_id)
}

pub fn list_open_pull_request_numbers(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<i32>> {
    pull_request::open_numbers_for_provider_repository(snapshot, provider_repository_id)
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

pub(crate) fn save_review_draft(
    engine: &DurableEngine,
    draft: &ReviewDraftRecord,
    comments: &[DraftCommentRecord],
) -> Result<usize> {
    draft.validated()?;
    for comment in comments {
        comment.validated_for(draft)?;
    }
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        review_draft::stage_save_metadata(snapshot, &mut writes, draft)?;
        let written = draft_comment::stage_replace_for_draft(
            snapshot,
            &mut writes,
            &draft.id,
            &draft.head_oid,
            comments,
        )?;
        Ok((writes, written))
    })
}

pub fn find_review_draft(snapshot: &Snapshot, id: &RecordId) -> Result<Option<ReviewDraftRecord>> {
    review_draft::find(snapshot, id)
}

pub fn find_review_draft_submission_started_at(
    snapshot: &Snapshot,
    id: &RecordId,
) -> Result<Option<i64>> {
    review_draft::find_submission_started_at(snapshot, id)
}

pub fn list_review_drafts_for_pull_request(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<Vec<ReviewDraftRecord>> {
    review_draft::list_for_pull_request(snapshot, pull_request_id)
}

pub fn list_review_drafts_by_state(
    snapshot: &Snapshot,
    state: OutboxState,
) -> Result<Vec<ReviewDraftRecord>> {
    review_draft::list_by_state(snapshot, state)
}

pub(crate) fn append_draft_comment(
    engine: &DurableEngine,
    comment: &DraftCommentRecord,
) -> Result<AnchorState> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let anchor_state = draft_comment::stage_append(snapshot, &mut writes, comment)?;
        Ok((writes, anchor_state))
    })
}

pub fn list_draft_comments(
    snapshot: &Snapshot,
    review_draft_id: &RecordId,
) -> Result<Vec<StoredDraftComment>> {
    draft_comment::list_for_draft(snapshot, review_draft_id)
}

pub fn count_draft_comments(snapshot: &Snapshot, review_draft_id: &RecordId) -> Result<i64> {
    draft_comment::count_for_draft(snapshot, review_draft_id)
}

pub(crate) fn stage_review_draft_transition(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    id: &RecordId,
    expected: OutboxState,
    next: OutboxState,
    updated_at: i64,
) -> Result<()> {
    review_draft::stage_transition_state(snapshot, writes, id, expected, next, updated_at)
}

pub(crate) fn transition_review_draft_state(
    engine: &DurableEngine,
    id: &RecordId,
    expected: OutboxState,
    next: OutboxState,
    updated_at: i64,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        review_draft::stage_transition_state(
            snapshot,
            &mut writes,
            id,
            expected,
            next,
            updated_at,
        )?;
        Ok((writes, ()))
    })
}

pub(crate) fn begin_review_draft_submission(
    engine: &DurableEngine,
    id: &RecordId,
    expected_pull_request_id: &RecordId,
    updated_at: i64,
    server_started_at: Option<i64>,
) -> Result<(ReviewDraftRecord, Vec<StoredDraftComment>)> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let started = review_draft::stage_begin_submission(
            snapshot,
            &mut writes,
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
        Ok((writes, (started.record, comments)))
    })
}

// NGG-2256
pub fn has_interrupted_review_draft_submissions(snapshot: &Snapshot) -> Result<bool> {
    review_draft::has_interrupted_submissions(snapshot)
}

// NGG-343: a stuck Submitting draft is swept to Unconfirmed and left to
// the same deliberate confirm/reopen exits a provider uncertainty uses.
pub fn recover_interrupted_review_draft_submissions(
    engine: &DurableEngine,
    swept_at: i64,
) -> Result<usize> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let swept =
            review_draft::stage_sweep_interrupted_submissions(snapshot, &mut writes, swept_at)?;
        Ok((writes, swept))
    })
}

pub(crate) fn discard_review_draft(
    engine: &DurableEngine,
    id: &RecordId,
    discarded_at: i64,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let draft = review_draft::require_stored(snapshot, id)?.record;
        if !matches!(draft.state, OutboxState::Queued | OutboxState::Uncertain) {
            return Err(Error::Validation { reason: format!("{DISCARD_STATE_CONFLICT}: {id}") });
        }
        let mut writes = WriteSet::new();
        review_draft::stage_transition_state(
            snapshot,
            &mut writes,
            id,
            draft.state,
            OutboxState::Conflict(OutboxConflictReason::Discarded),
            discarded_at,
        )?;
        Ok((writes, ()))
    })
}

// NGG-343: the only deliberate, user-driven exits from Unconfirmed.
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

pub(crate) fn delete_draft_comment(engine: &DurableEngine, comment_id: &RecordId) -> Result<bool> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let deleted = draft_comment::stage_delete_by_id(snapshot, &mut writes, comment_id)?;
        Ok((writes, deleted))
    })
}

pub(crate) fn relocate_draft_comment(
    engine: &DurableEngine,
    comment_id: &RecordId,
    line_start: i32,
    line_end: i32,
    anchor_head_oid: &CommitOid,
    relocated_at: i64,
) -> Result<bool> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let relocated = draft_comment::stage_relocate(
            snapshot,
            &mut writes,
            comment_id,
            draft_comment::CommentPlacement {
                line_start,
                line_end,
                anchor_head_oid,
                updated_at: relocated_at,
            },
        )?;
        Ok((writes, relocated))
    })
}

pub(crate) fn relocate_draft_comment_if_current(
    engine: &DurableEngine,
    expected_draft: &ReviewDraftRecord,
    expected_comment: &StoredDraftComment,
    line_start: i32,
    line_end: i32,
    anchor_head_oid: &CommitOid,
    relocated_at: i64,
) -> Result<bool> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let relocated = draft_comment::stage_relocate_if_current(
            snapshot,
            &mut writes,
            expected_draft,
            expected_comment,
            draft_comment::CommentPlacement {
                line_start,
                line_end,
                anchor_head_oid,
                updated_at: relocated_at,
            },
        )?;
        Ok((writes, relocated))
    })
}

pub(crate) fn upsert_saved_pr_view(
    engine: &DurableEngine,
    record: &SavedPrViewRecord,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        saved_pr_view::stage_upsert(snapshot, &mut writes, record)?;
        Ok((writes, ()))
    })
}

pub(crate) fn upsert_saved_pr_view_for_account(
    engine: &DurableEngine,
    account_id: &RecordId,
    record: &SavedPrViewRecord,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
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
        let mut writes = WriteSet::new();
        saved_pr_view::stage_upsert(snapshot, &mut writes, record)?;
        Ok((writes, ()))
    })
}

pub(crate) fn delete_saved_pr_view(
    engine: &DurableEngine,
    account_id: &RecordId,
    id: &RecordId,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        saved_pr_view::stage_delete_owned(snapshot, &mut writes, account_id, id)?;
        Ok((writes, ()))
    })
}

pub(crate) fn reorder_saved_pr_views(
    engine: &DurableEngine,
    account_id: &RecordId,
    ordered_ids: &[RecordId],
    updated_at: i64,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        saved_pr_view::stage_reorder_owned(
            snapshot,
            &mut writes,
            account_id,
            ordered_ids,
            updated_at,
        )?;
        Ok((writes, ()))
    })
}

pub fn load_saved_pr_views_owned_by_account(
    snapshot: &Snapshot,
    account_id: &RecordId,
) -> Result<SavedPrViewLoad> {
    saved_pr_view::load_owned(snapshot, account_id)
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

pub(crate) fn seed_default_presets_once(
    engine: &DurableEngine,
    account: &ProviderAccountRecord,
    seeded_at: i64,
) -> Result<presets::PresetSeedOutcome> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let outcome =
            presets::stage_seed_default_presets_once(snapshot, &mut writes, account, seeded_at)?;
        Ok((writes, outcome))
    })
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
    page: &PullRequestPage,
) -> Result<PullRequestPageOutcome> {
    pull_request_sync::ingest_page(engine, page)
}

pub(crate) fn apply_pull_request_inbox_page(
    engine: &DurableEngine,
    sweep: &PullRequestInboxSweep,
    items: &[PullRequestInboxObservation],
    observed_at: i64,
) -> Result<PullRequestInboxPageOutcome> {
    pull_request_inbox::apply_pull_request_inbox_page(engine, sweep, items, observed_at)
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
