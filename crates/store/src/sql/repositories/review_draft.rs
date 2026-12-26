use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

use crate::engine::{REVIEW_DRAFTS, REVIEW_DRAFTS_BY_PULL_REQUEST, RecordKey, Snapshot, WriteSet};
use crate::error::store_err;
use crate::sql::db_models::StoredReviewDraft;
use crate::sql::error::list_limit_exceeded;
use crate::sql::limits::REVIEW_DRAFT_LIST_LIMIT;
use crate::sql::records::{ReviewDraftRecord, StoredDraftComment};
use crate::sql::repositories::draft_comment;
use crate::sql::repositories::pull_request as pull_request_store;
use crate::sql::types::{AnchorState, CommitOid, DiffSide, OutboxState, RecordId};

const LIST_OPERATION: &str = "review_draft_list";
const HEAD_CONFLICT: &str =
    "review draft head may only advance through the pull request head reconcile path";
const STATE_CONFLICT: &str = "review draft is not in the expected state for this transition";
const CONTENT_SAVE_STATE_CONFLICT: &str =
    "review draft content can only be saved while the draft is drafting";
const REPOSITORY_CONFLICT: &str =
    "review draft repository changed; refresh the linked repository before saving";
const PULL_REQUEST_CONFLICT: &str = "review draft pull request cannot change after creation";
pub const REVIEW_DRAFT_REVISION_CONFLICT: &str =
    "the review draft or its comments changed since they were read; reload it before saving";
const LIVE_DRAFT_CONFLICT: &str =
    "the pull request already has an open review draft; reload it before saving";
const REVISION_OPERATION: &str = "revision";
const LIST_LIMIT_UNREPRESENTABLE: &str = "review draft list limit is unrepresentable as usize";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DraftReconciliation {
    pub advanced_drafts: usize,
    pub staled_comments: usize,
}

pub(crate) fn draft_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

fn pull_request_prefix(pull_request_id: &RecordId) -> RecordKey {
    RecordKey::new().text(pull_request_id.as_str())
}

fn by_pull_request_key(pull_request_id: &RecordId, id: &RecordId) -> RecordKey {
    pull_request_prefix(pull_request_id).text(id.as_str())
}

pub fn review_draft_revision(
    draft: &ReviewDraftRecord,
    comments: &[StoredDraftComment],
) -> Result<String> {
    let mut ordered: Vec<_> = comments.iter().collect();
    ordered.sort_by(|left, right| left.comment.id.cmp(&right.comment.id));
    let content = postcard::to_allocvec(&(draft, ordered))
        .map_err(store_err(REVISION_OPERATION, REVIEW_DRAFTS.name()))?;
    Ok(format!("{:x}", Sha256::digest(content)))
}

pub(crate) fn require_revision(
    snapshot: &Snapshot,
    draft: &ReviewDraftRecord,
    expected: Option<&str>,
) -> Result<()> {
    let id = &draft.id;
    let current = match find(snapshot, id)? {
        Some(stored) => {
            Some(review_draft_revision(&stored, &draft_comment::stored_for_draft(snapshot, id)?)?)
        }
        None => {
            require_no_live_draft(snapshot, &draft.pull_request_id)?;
            None
        }
    };
    if current.as_deref() != expected {
        return Err(Error::Validation {
            reason: format!("{REVIEW_DRAFT_REVISION_CONFLICT}: {id}"),
        });
    }
    Ok(())
}

fn require_no_live_draft(snapshot: &Snapshot, pull_request_id: &RecordId) -> Result<()> {
    match stored_for_pull_request(snapshot, pull_request_id)?.iter().find(|stored| {
        matches!(
            stored.record.state,
            OutboxState::Queued | OutboxState::Sending | OutboxState::Uncertain
        )
    }) {
        Some(live) => {
            Err(Error::Validation { reason: format!("{LIVE_DRAFT_CONFLICT}: {}", live.record.id) })
        }
        None => Ok(()),
    }
}

pub(crate) fn find_stored(snapshot: &Snapshot, id: &RecordId) -> Result<Option<StoredReviewDraft>> {
    Ok(snapshot.get(&REVIEW_DRAFTS, &draft_key(id))?.map(|record| record.value))
}

pub(crate) fn require_stored(snapshot: &Snapshot, id: &RecordId) -> Result<StoredReviewDraft> {
    find_stored(snapshot, id)?.ok_or_else(|| Error::RecordNotFound {
        table: REVIEW_DRAFTS.name(),
        detail: format!("review draft {id} not found"),
    })
}

pub fn find(snapshot: &Snapshot, id: &RecordId) -> Result<Option<ReviewDraftRecord>> {
    Ok(find_stored(snapshot, id)?.map(|stored| stored.record))
}

pub(crate) fn stage_put(
    writes: &mut WriteSet,
    stored: &StoredReviewDraft,
    indexed: bool,
) -> Result<()> {
    writes.put(&REVIEW_DRAFTS, &draft_key(&stored.record.id), stored)?;
    if indexed {
        writes.put(
            &REVIEW_DRAFTS_BY_PULL_REQUEST,
            &by_pull_request_key(&stored.record.pull_request_id, &stored.record.id),
            &stored.record.id,
        )?;
    }
    Ok(())
}

pub(crate) fn stage_follow_base(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    id: &RecordId,
    base_oid: &CommitOid,
    stale_old_side: bool,
    updated_at: i64,
) -> Result<()> {
    let Some(stored) = find_stored(snapshot, id)? else {
        return Ok(());
    };
    if stored.record.state != OutboxState::Queued || stored.record.base_oid == *base_oid {
        return Ok(());
    }
    for mut comment in draft_comment::stored_for_draft(snapshot, id)? {
        if stale_old_side
            && comment.comment.side == DiffSide::Original
            && comment.anchor_state == AnchorState::Fresh
        {
            comment.anchor_state = AnchorState::Stale;
            comment.comment.updated_at = updated_at;
            draft_comment::stage_put(writes, &comment, false)?;
        }
    }
    let record = ReviewDraftRecord { base_oid: base_oid.clone(), updated_at, ..stored.record };
    let followed =
        StoredReviewDraft { record, submission_started_at: stored.submission_started_at };
    stage_put(writes, &followed, false)
}

pub(crate) fn stage_save_metadata(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &ReviewDraftRecord,
) -> Result<ReviewDraftRecord> {
    record.validated()?;
    match find_stored(snapshot, &record.id)? {
        Some(stored) => {
            let current = &stored.record;
            if current.head_oid != record.head_oid {
                return Err(Error::Validation {
                    reason: format!("{HEAD_CONFLICT}: {}", record.id),
                });
            }
            if current.state != OutboxState::Queued {
                return Err(Error::Validation {
                    reason: format!("{CONTENT_SAVE_STATE_CONFLICT}: {}", record.id),
                });
            }
            if current.local_repository_id != record.local_repository_id {
                return Err(Error::Validation {
                    reason: format!("{REPOSITORY_CONFLICT}: {}", record.id),
                });
            }
            if current.pull_request_id != record.pull_request_id {
                return Err(Error::Validation {
                    reason: format!("{PULL_REQUEST_CONFLICT}: {}", record.id),
                });
            }
            let next = StoredReviewDraft {
                record: ReviewDraftRecord {
                    worktree_id: record.worktree_id.clone(),
                    base_oid: record.base_oid.clone(),
                    verdict: record.verdict,
                    body: record.body.clone(),
                    updated_at: record.updated_at,
                    ..stored.record.clone()
                },
                submission_started_at: stored.submission_started_at,
            };
            stage_put(writes, &next, false)?;
            Ok(next.record)
        }
        None => {
            let created = StoredReviewDraft {
                record: ReviewDraftRecord { state: OutboxState::Queued, ..record.clone() },
                submission_started_at: None,
            };
            stage_put(writes, &created, true)?;
            Ok(created.record)
        }
    }
}

pub(crate) fn stage_transition_state(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    id: &RecordId,
    expected: OutboxState,
    next: OutboxState,
    updated_at: i64,
) -> Result<()> {
    let stored = match find_stored(snapshot, id)? {
        Some(stored) if stored.record.state == expected => stored,
        Some(_) | None => {
            return Err(Error::Validation { reason: format!("{STATE_CONFLICT}: {id}") });
        }
    };
    let transitioned = StoredReviewDraft {
        record: ReviewDraftRecord { state: next, updated_at, ..stored.record },
        submission_started_at: stored.submission_started_at,
    };
    stage_put(writes, &transitioned, false)
}

pub(crate) fn stage_begin_submission(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    id: &RecordId,
    updated_at: i64,
    server_started_at: Option<i64>,
) -> Result<StoredReviewDraft> {
    let stored = match find_stored(snapshot, id)? {
        Some(stored) if stored.record.state == OutboxState::Queued => stored,
        Some(_) | None => {
            return Err(Error::Validation { reason: format!("{STATE_CONFLICT}: {id}") });
        }
    };
    let started = StoredReviewDraft {
        record: ReviewDraftRecord { state: OutboxState::Sending, updated_at, ..stored.record },
        submission_started_at: server_started_at,
    };
    stage_put(writes, &started, false)?;
    Ok(started)
}

pub fn find_submission_started_at(snapshot: &Snapshot, id: &RecordId) -> Result<Option<i64>> {
    Ok(require_stored(snapshot, id)?.submission_started_at)
}

pub(crate) fn ensure_content_mutable(snapshot: &Snapshot, id: &RecordId) -> Result<()> {
    match find_stored(snapshot, id)? {
        Some(stored) if stored.record.state != OutboxState::Queued => {
            Err(Error::Validation { reason: format!("{CONTENT_SAVE_STATE_CONFLICT}: {id}") })
        }
        Some(_) | None => Ok(()),
    }
}

fn all_stored(snapshot: &Snapshot) -> Result<Vec<StoredReviewDraft>> {
    snapshot.scan_values(&REVIEW_DRAFTS, &RecordKey::new())
}

pub fn has_interrupted_submissions(snapshot: &Snapshot) -> Result<bool> {
    Ok(all_stored(snapshot)?.iter().any(|stored| stored.record.state == OutboxState::Sending))
}

pub(crate) fn stage_sweep_interrupted_submissions(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    swept_at: i64,
) -> Result<usize> {
    let mut swept = 0usize;
    for stored in all_stored(snapshot)? {
        if stored.record.state != OutboxState::Sending {
            continue;
        }
        let recovered = StoredReviewDraft {
            record: ReviewDraftRecord {
                state: OutboxState::Uncertain,
                updated_at: swept_at,
                ..stored.record
            },
            submission_started_at: stored.submission_started_at,
        };
        stage_put(writes, &recovered, false)?;
        swept += 1;
    }
    Ok(swept)
}

fn bounded_newest_first(mut drafts: Vec<StoredReviewDraft>) -> Result<Vec<ReviewDraftRecord>> {
    let limit = usize::try_from(REVIEW_DRAFT_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: LIST_LIMIT_UNREPRESENTABLE.to_string() })?;
    if drafts.len() > limit {
        return Err(list_limit_exceeded(
            LIST_OPERATION,
            REVIEW_DRAFTS.name(),
            REVIEW_DRAFT_LIST_LIMIT,
        ));
    }
    drafts.sort_by(|left, right| {
        right
            .record
            .updated_at
            .cmp(&left.record.updated_at)
            .then_with(|| right.record.id.cmp(&left.record.id))
    });
    Ok(drafts.into_iter().map(|stored| stored.record).collect())
}

fn stored_for_pull_request(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<Vec<StoredReviewDraft>> {
    snapshot
        .scan_values(&REVIEW_DRAFTS_BY_PULL_REQUEST, &pull_request_prefix(pull_request_id))?
        .iter()
        .map(|id| require_stored(snapshot, id))
        .collect()
}

pub fn list_for_pull_request(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<Vec<ReviewDraftRecord>> {
    bounded_newest_first(stored_for_pull_request(snapshot, pull_request_id)?)
}

pub fn list_by_state(snapshot: &Snapshot, state: OutboxState) -> Result<Vec<ReviewDraftRecord>> {
    bounded_newest_first(
        all_stored(snapshot)?.into_iter().filter(|stored| stored.record.state == state).collect(),
    )
}

pub(crate) fn stage_rebind_for_provider_repository(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    provider_repository_id: &RecordId,
    local_repository_id: &RecordId,
) -> Result<usize> {
    let mut rebound = 0usize;
    for pull_request in
        pull_request_store::filter_views_for_provider_repository(snapshot, provider_repository_id)?
    {
        for stored in stored_for_pull_request(snapshot, &pull_request.id)? {
            if stored.record.local_repository_id == *local_repository_id {
                continue;
            }
            let moved = StoredReviewDraft {
                record: ReviewDraftRecord {
                    local_repository_id: local_repository_id.clone(),
                    worktree_id: None,
                    ..stored.record
                },
                submission_started_at: stored.submission_started_at,
            };
            stage_put(writes, &moved, false)?;
            rebound += 1;
        }
    }
    Ok(rebound)
}

pub(crate) fn stage_reconcile_head(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    pull_request_id: &RecordId,
    head_oid: &CommitOid,
    observed_at: i64,
) -> Result<DraftReconciliation> {
    let mut reconciliation = DraftReconciliation::default();
    for stored in stored_for_pull_request(snapshot, pull_request_id)? {
        if stored.record.state != OutboxState::Queued {
            continue;
        }
        for mut comment in draft_comment::stored_for_draft(snapshot, &stored.record.id)? {
            if comment.comment.anchor_head_oid != *head_oid
                && comment.anchor_state == AnchorState::Fresh
            {
                comment.anchor_state = AnchorState::Stale;
                comment.comment.updated_at = observed_at;
                draft_comment::stage_put(writes, &comment, false)?;
                reconciliation.staled_comments += 1;
            }
        }
        if stored.record.head_oid != *head_oid {
            let advanced = StoredReviewDraft {
                record: ReviewDraftRecord {
                    head_oid: head_oid.clone(),
                    updated_at: observed_at,
                    ..stored.record
                },
                submission_started_at: stored.submission_started_at,
            };
            stage_put(writes, &advanced, false)?;
            reconciliation.advanced_drafts += 1;
        }
    }
    Ok(reconciliation)
}
