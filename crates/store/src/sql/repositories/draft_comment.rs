use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::DbDraftComment;
use crate::sql::error::map_backend_error;
use crate::sql::limits::{DRAFT_COMMENT_LIST_LIMIT, MAX_DRAFT_COMMENTS_PER_DRAFT};
use crate::sql::records::{DraftCommentRecord, StoredDraftComment};
use crate::sql::repositories::review_draft::ReviewDraftRepository;
use crate::sql::tables::DRAFT_COMMENT_TABLE;
use crate::sql::types::{AnchorState, CommitOid, RecordId};

const INSERT_OPERATION: &str = "draft_comment_insert";
const DELETE_OPERATION: &str = "draft_comment_delete";
const LIST_OPERATION: &str = "draft_comment_list";
const COUNT_OPERATION: &str = "draft_comment_count";
const SAVE_OPERATION: &str = "draft_comment_save";
const FIND_OPERATION: &str = "draft_comment_find";
const CEILING_EXCEEDED: &str = "review draft holds more comments than its ceiling allows";
const MISSING_DRAFT_ANCHOR_STATE: AnchorState = AnchorState::Stale;

pub(crate) struct DraftCommentRepository;

impl DraftCommentRepository {
    pub(crate) fn append(
        conn: &mut SqliteConnection,
        comment: &DraftCommentRecord,
    ) -> Result<AnchorState> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;

        comment.validated()?;
        ReviewDraftRepository::ensure_content_mutable(conn, &comment.review_draft_id)?;
        let draft_head = ReviewDraftRepository::find_head(conn, &comment.review_draft_id)?;
        let anchor_state = match &draft_head {
            Some(head) => comment.derived_anchor_state(head),
            None => MISSING_DRAFT_ANCHOR_STATE,
        };
        diesel::insert_into(draft_comment_dsl::draft_comment)
            .values(DbDraftComment::from_record(comment, anchor_state))
            .execute(conn)
            .map_err(|error| map_backend_error(INSERT_OPERATION, DRAFT_COMMENT_TABLE, error))?;
        Self::enforce_ceiling(conn, &comment.review_draft_id)?;
        Ok(anchor_state)
    }

    pub(crate) fn replace_for_draft(
        conn: &mut SqliteConnection,
        review_draft_id: &RecordId,
        draft_head: &CommitOid,
        comments: &[DraftCommentRecord],
    ) -> Result<usize> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;

        Self::delete_for_draft(conn, review_draft_id)?;
        let mut written = 0usize;
        for comment in comments {
            comment.validated()?;
            let anchor_state = comment.derived_anchor_state(draft_head);
            written += diesel::insert_into(draft_comment_dsl::draft_comment)
                .values(DbDraftComment::from_record(comment, anchor_state))
                .execute(conn)
                .map_err(|error| map_backend_error(INSERT_OPERATION, DRAFT_COMMENT_TABLE, error))?;
        }
        Self::enforce_ceiling(conn, review_draft_id)?;
        Ok(written)
    }

    pub(crate) fn delete_for_draft(
        conn: &mut SqliteConnection,
        review_draft_id: &RecordId,
    ) -> Result<usize> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;

        diesel::delete(
            draft_comment_dsl::draft_comment
                .filter(draft_comment_dsl::review_draft_id.eq(review_draft_id)),
        )
        .execute(conn)
        .map_err(|error| map_backend_error(DELETE_OPERATION, DRAFT_COMMENT_TABLE, error))
    }

    pub(crate) fn delete_by_id(conn: &mut SqliteConnection, comment_id: &RecordId) -> Result<bool> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;

        if let Some(review_draft_id) = Self::review_draft_id_for(conn, comment_id)? {
            ReviewDraftRepository::ensure_content_mutable(conn, &review_draft_id)?;
        }
        let deleted = diesel::delete(
            draft_comment_dsl::draft_comment.filter(draft_comment_dsl::id.eq(comment_id)),
        )
        .execute(conn)
        .map_err(|error| map_backend_error(DELETE_OPERATION, DRAFT_COMMENT_TABLE, error))?;
        Ok(deleted > 0)
    }

    pub(crate) fn relocate(
        conn: &mut SqliteConnection,
        comment_id: &RecordId,
        line_start: i32,
        line_end: i32,
        anchor_head_oid: &CommitOid,
        updated_at: i64,
    ) -> Result<bool> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;

        if let Some(review_draft_id) = Self::review_draft_id_for(conn, comment_id)? {
            ReviewDraftRepository::ensure_content_mutable(conn, &review_draft_id)?;
        }
        let updated = diesel::update(
            draft_comment_dsl::draft_comment.filter(draft_comment_dsl::id.eq(comment_id)),
        )
        .set((
            draft_comment_dsl::line_start.eq(line_start),
            draft_comment_dsl::line_end.eq(line_end),
            draft_comment_dsl::anchor_head_oid.eq(anchor_head_oid),
            draft_comment_dsl::anchor_state.eq(AnchorState::Fresh),
            draft_comment_dsl::updated_at.eq(updated_at),
        ))
        .execute(conn)
        .map_err(|error| map_backend_error(SAVE_OPERATION, DRAFT_COMMENT_TABLE, error))?;
        Ok(updated > 0)
    }

    pub(crate) fn relocate_if_current(
        conn: &mut SqliteConnection,
        expected_draft: &crate::sql::records::ReviewDraftRecord,
        expected_comment: &StoredDraftComment,
        line_start: i32,
        line_end: i32,
        anchor_head_oid: &CommitOid,
        updated_at: i64,
    ) -> Result<bool> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        ReviewDraftRepository::ensure_content_mutable(conn, &expected_draft.id)?;
        let matching_draft = review_draft_dsl::review_draft
            .filter(review_draft_dsl::id.eq(&expected_draft.id))
            .filter(review_draft_dsl::pull_request_id.eq(&expected_draft.pull_request_id))
            .filter(review_draft_dsl::local_repository_id.eq(&expected_draft.local_repository_id))
            .filter(review_draft_dsl::base_oid.eq(&expected_draft.base_oid))
            .filter(review_draft_dsl::head_oid.eq(&expected_draft.head_oid))
            .filter(review_draft_dsl::state.eq(expected_draft.state))
            .filter(review_draft_dsl::verdict.eq(expected_draft.verdict))
            .filter(review_draft_dsl::body.eq(&expected_draft.body))
            .filter(review_draft_dsl::updated_at.eq(expected_draft.updated_at))
            .into_boxed();
        let matching_draft = match &expected_draft.worktree_id {
            Some(worktree_id) => {
                matching_draft.filter(review_draft_dsl::worktree_id.eq(worktree_id))
            }
            None => matching_draft.filter(review_draft_dsl::worktree_id.is_null()),
        }
        .select(review_draft_dsl::id);
        let expected = &expected_comment.comment;
        let updated = diesel::update(
            draft_comment_dsl::draft_comment
                .filter(draft_comment_dsl::id.eq(&expected.id))
                .filter(draft_comment_dsl::review_draft_id.eq(&expected.review_draft_id))
                .filter(draft_comment_dsl::path.eq(&expected.path))
                .filter(draft_comment_dsl::side.eq(expected.side))
                .filter(draft_comment_dsl::line_start.eq(expected.line_start))
                .filter(draft_comment_dsl::line_end.eq(expected.line_end))
                .filter(draft_comment_dsl::context_hash.eq(&expected.context_hash))
                .filter(draft_comment_dsl::body.eq(&expected.body))
                .filter(draft_comment_dsl::anchor_head_oid.eq(&expected.anchor_head_oid))
                .filter(draft_comment_dsl::anchor_state.eq(expected_comment.anchor_state))
                .filter(draft_comment_dsl::updated_at.eq(expected.updated_at))
                .filter(diesel::dsl::exists(matching_draft)),
        )
        .set((
            draft_comment_dsl::line_start.eq(line_start),
            draft_comment_dsl::line_end.eq(line_end),
            draft_comment_dsl::anchor_head_oid.eq(anchor_head_oid),
            draft_comment_dsl::anchor_state.eq(AnchorState::Fresh),
            draft_comment_dsl::updated_at.eq(updated_at),
        ))
        .execute(conn)
        .map_err(|error| map_backend_error(SAVE_OPERATION, DRAFT_COMMENT_TABLE, error))?;
        Ok(updated > 0)
    }

    fn review_draft_id_for(
        conn: &mut SqliteConnection,
        comment_id: &RecordId,
    ) -> Result<Option<RecordId>> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;

        draft_comment_dsl::draft_comment
            .find(comment_id)
            .select(draft_comment_dsl::review_draft_id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, DRAFT_COMMENT_TABLE, error))
    }

    pub(crate) fn list_for_draft(
        conn: &mut SqliteConnection,
        review_draft_id: &RecordId,
    ) -> Result<Vec<StoredDraftComment>> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;

        let rows: Vec<DbDraftComment> = draft_comment_dsl::draft_comment
            .filter(draft_comment_dsl::review_draft_id.eq(review_draft_id))
            .select(DbDraftComment::as_select())
            .order((draft_comment_dsl::path.asc(), draft_comment_dsl::line_start.asc()))
            .limit(DRAFT_COMMENT_LIST_LIMIT)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, DRAFT_COMMENT_TABLE, error))?;
        Ok(rows.into_iter().map(DbDraftComment::into_record).collect())
    }

    pub(crate) fn count_for_draft(
        conn: &mut SqliteConnection,
        review_draft_id: &RecordId,
    ) -> Result<i64> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;

        draft_comment_dsl::draft_comment
            .filter(draft_comment_dsl::review_draft_id.eq(review_draft_id))
            .count()
            .get_result(conn)
            .map_err(|error| map_backend_error(COUNT_OPERATION, DRAFT_COMMENT_TABLE, error))
    }

    fn enforce_ceiling(conn: &mut SqliteConnection, review_draft_id: &RecordId) -> Result<()> {
        let held = Self::count_for_draft(conn, review_draft_id)?;
        if held > MAX_DRAFT_COMMENTS_PER_DRAFT {
            return Err(Error::Validation {
                reason: format!(
                    "{CEILING_EXCEEDED}: {held} exceeds {MAX_DRAFT_COMMENTS_PER_DRAFT}"
                ),
            });
        }
        Ok(())
    }
}
