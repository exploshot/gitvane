use std::collections::BTreeSet;

use shared_errors::{Error, Result};

use crate::engine::{DRAFT_COMMENT_OWNERS, DRAFT_COMMENTS, RecordKey, Snapshot, WriteSet};
use crate::sql::error::list_limit_exceeded;
use crate::sql::limits::{DRAFT_COMMENT_LIST_LIMIT, MAX_DRAFT_COMMENTS_PER_DRAFT};
use crate::sql::records::{DraftCommentRecord, ReviewDraftRecord, StoredDraftComment};
use crate::sql::repositories::review_draft;
use crate::sql::types::{AnchorState, CommitOid, DiffSide, RecordId};

const LIST_OPERATION: &str = "draft_comment_list";
const CEILING_EXCEEDED: &str = "review draft holds more comments than its ceiling allows";
const DUPLICATE_COMMENT: &str = "draft comment id is already in use";
const LIST_LIMIT_UNREPRESENTABLE: &str = "draft comment list limit is unrepresentable as usize";
const CEILING_UNREPRESENTABLE: &str = "draft comment ceiling is unrepresentable as usize";

fn draft_prefix(review_draft_id: &RecordId) -> RecordKey {
    RecordKey::new().text(review_draft_id.as_str())
}

fn comment_key(review_draft_id: &RecordId, comment_id: &RecordId) -> RecordKey {
    draft_prefix(review_draft_id).text(comment_id.as_str())
}

fn owner_key(comment_id: &RecordId) -> RecordKey {
    RecordKey::new().text(comment_id.as_str())
}

fn ceiling() -> Result<usize> {
    usize::try_from(MAX_DRAFT_COMMENTS_PER_DRAFT)
        .map_err(|_| Error::Validation { reason: CEILING_UNREPRESENTABLE.to_string() })
}

fn enforce_ceiling(held: usize) -> Result<()> {
    if held > ceiling()? {
        return Err(Error::Validation {
            reason: format!("{CEILING_EXCEEDED}: {held} exceeds {MAX_DRAFT_COMMENTS_PER_DRAFT}"),
        });
    }
    Ok(())
}

pub(crate) fn stage_put(
    writes: &mut WriteSet,
    stored: &StoredDraftComment,
    indexed: bool,
) -> Result<()> {
    let comment = &stored.comment;
    writes.put(&DRAFT_COMMENTS, &comment_key(&comment.review_draft_id, &comment.id), stored)?;
    if indexed {
        writes.put(&DRAFT_COMMENT_OWNERS, &owner_key(&comment.id), &comment.review_draft_id)?;
    }
    Ok(())
}

fn stage_delete(writes: &mut WriteSet, comment: &DraftCommentRecord) -> Result<()> {
    writes.delete(&DRAFT_COMMENTS, &comment_key(&comment.review_draft_id, &comment.id))?;
    writes.delete(&DRAFT_COMMENT_OWNERS, &owner_key(&comment.id))
}

pub(crate) fn stored_for_draft(
    snapshot: &Snapshot,
    review_draft_id: &RecordId,
) -> Result<Vec<StoredDraftComment>> {
    snapshot.scan_values(&DRAFT_COMMENTS, &draft_prefix(review_draft_id))
}

fn owner_of(snapshot: &Snapshot, comment_id: &RecordId) -> Result<Option<RecordId>> {
    Ok(snapshot.get(&DRAFT_COMMENT_OWNERS, &owner_key(comment_id))?.map(|record| record.value))
}

fn find_owned(snapshot: &Snapshot, comment_id: &RecordId) -> Result<Option<StoredDraftComment>> {
    match owner_of(snapshot, comment_id)? {
        Some(draft_id) => Ok(snapshot
            .get(&DRAFT_COMMENTS, &comment_key(&draft_id, comment_id))?
            .map(|record| record.value)),
        None => Ok(None),
    }
}

fn require_unused(snapshot: &Snapshot, comment_id: &RecordId) -> Result<()> {
    if owner_of(snapshot, comment_id)?.is_some() {
        return Err(Error::Validation { reason: format!("{DUPLICATE_COMMENT}: {comment_id}") });
    }
    Ok(())
}

pub(crate) fn stage_append(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    comment: &DraftCommentRecord,
) -> Result<AnchorState> {
    comment.validated()?;
    review_draft::ensure_content_mutable(snapshot, &comment.review_draft_id)?;
    let draft = review_draft::require_stored(snapshot, &comment.review_draft_id)?;
    require_unused(snapshot, &comment.id)?;
    enforce_ceiling(stored_for_draft(snapshot, &comment.review_draft_id)?.len() + 1)?;
    let anchor_state = comment.derived_anchor_state(&draft.record.head_oid);
    stage_put(writes, &StoredDraftComment { comment: comment.clone(), anchor_state }, true)?;
    Ok(anchor_state)
}

pub(crate) fn stage_delete_for_draft(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    review_draft_id: &RecordId,
) -> Result<usize> {
    let held = stored_for_draft(snapshot, review_draft_id)?;
    for stored in &held {
        stage_delete(writes, &stored.comment)?;
    }
    Ok(held.len())
}

pub(crate) fn stage_replace_for_draft(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    review_draft_id: &RecordId,
    draft_head: &CommitOid,
    base_moved: bool,
    comments: &[DraftCommentRecord],
) -> Result<Vec<StoredDraftComment>> {
    enforce_ceiling(comments.len())?;
    let held = stored_for_draft(snapshot, review_draft_id)?;
    stage_delete_for_draft(snapshot, writes, review_draft_id)?;
    let mut seen = BTreeSet::new();
    let mut staged = Vec::with_capacity(comments.len());
    for comment in comments {
        comment.validated()?;
        if comment.review_draft_id != *review_draft_id {
            return Err(Error::Validation {
                reason: format!("{DUPLICATE_COMMENT}: {}", comment.id),
            });
        }
        if !seen.insert(comment.id.clone()) {
            return Err(Error::Validation {
                reason: format!("{DUPLICATE_COMMENT}: {}", comment.id),
            });
        }
        if owner_of(snapshot, &comment.id)?.is_some_and(|owner| owner != *review_draft_id) {
            return Err(Error::Validation {
                reason: format!("{DUPLICATE_COMMENT}: {}", comment.id),
            });
        }
        let stays_stale = held.iter().any(|held| {
            held.comment.id == comment.id
                && held.comment.anchor_head_oid == comment.anchor_head_oid
                && (held.anchor_state == AnchorState::Stale
                    || base_moved && comment.side == DiffSide::Original)
        });
        let anchor_state = match stays_stale {
            true => AnchorState::Stale,
            false => comment.derived_anchor_state(draft_head),
        };
        let stored = StoredDraftComment { comment: comment.clone(), anchor_state };
        stage_put(writes, &stored, true)?;
        staged.push(stored);
    }
    Ok(staged)
}

pub(crate) fn stage_delete_by_id(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    comment_id: &RecordId,
) -> Result<bool> {
    let Some(stored) = find_owned(snapshot, comment_id)? else {
        return Ok(false);
    };
    review_draft::ensure_content_mutable(snapshot, &stored.comment.review_draft_id)?;
    stage_delete(writes, &stored.comment)?;
    Ok(true)
}

#[derive(Clone, Copy)]
pub(crate) struct CommentPlacement<'a> {
    pub(crate) line_start: i32,
    pub(crate) line_end: i32,
    pub(crate) anchor_head_oid: &'a CommitOid,
    pub(crate) context_hash: &'a str,
    pub(crate) updated_at: i64,
}

fn relocated(stored: StoredDraftComment, placement: CommentPlacement<'_>) -> StoredDraftComment {
    StoredDraftComment {
        comment: DraftCommentRecord {
            line_start: placement.line_start,
            line_end: placement.line_end,
            anchor_head_oid: placement.anchor_head_oid.clone(),
            context_hash: placement.context_hash.to_owned(),
            updated_at: placement.updated_at,
            ..stored.comment
        },
        anchor_state: AnchorState::Fresh,
    }
}

pub(crate) fn stage_relocate_if_current(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    expected_draft: &ReviewDraftRecord,
    expected_comment: &StoredDraftComment,
    placement: CommentPlacement<'_>,
) -> Result<bool> {
    review_draft::ensure_content_mutable(snapshot, &expected_draft.id)?;
    let draft_matches = review_draft::find(snapshot, &expected_draft.id)?
        .is_some_and(|draft| draft == *expected_draft);
    if !draft_matches {
        return Ok(false);
    }
    let comment_matches = find_owned(snapshot, &expected_comment.comment.id)?
        .is_some_and(|comment| comment == *expected_comment);
    if !comment_matches {
        return Ok(false);
    }
    stage_put(writes, &relocated(expected_comment.clone(), placement), false)?;
    Ok(true)
}

pub fn list_for_draft(
    snapshot: &Snapshot,
    review_draft_id: &RecordId,
) -> Result<Vec<StoredDraftComment>> {
    let limit = usize::try_from(DRAFT_COMMENT_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: LIST_LIMIT_UNREPRESENTABLE.to_string() })?;
    let mut held = stored_for_draft(snapshot, review_draft_id)?;
    if held.len() > limit {
        return Err(list_limit_exceeded(
            LIST_OPERATION,
            DRAFT_COMMENTS.name(),
            DRAFT_COMMENT_LIST_LIMIT,
        ));
    }
    held.sort_by(|left, right| {
        left.comment
            .path
            .cmp(&right.comment.path)
            .then_with(|| left.comment.line_start.cmp(&right.comment.line_start))
            .then_with(|| left.comment.id.cmp(&right.comment.id))
    });
    Ok(held)
}

pub fn count_for_draft(snapshot: &Snapshot, review_draft_id: &RecordId) -> Result<i64> {
    i64::try_from(stored_for_draft(snapshot, review_draft_id)?.len())
        .map_err(|_| Error::Validation { reason: CEILING_UNREPRESENTABLE.to_string() })
}
