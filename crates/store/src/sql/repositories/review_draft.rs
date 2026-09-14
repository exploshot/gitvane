use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::{DbNewReviewDraft, DbReviewDraft};
use crate::sql::error::map_backend_error;
use crate::sql::limits::REVIEW_DRAFT_LIST_LIMIT;
use crate::sql::records::ReviewDraftRecord;
use crate::sql::tables::REVIEW_DRAFT_TABLE;
use crate::sql::types::{CommitOid, RecordId, ReviewDraftState};

const SAVE_OPERATION: &str = "review_draft_save";
const LIST_OPERATION: &str = "review_draft_list";
const FIND_OPERATION: &str = "review_draft_find";
const HEAD_CONFLICT: &str =
    "review draft head may only advance through the pull request head reconcile path";
const STATE_CONFLICT: &str = "review draft is not in the expected state for this transition";

pub(crate) struct ReviewDraftRepository;

impl ReviewDraftRepository {
    pub(crate) fn save_metadata(
        conn: &mut SqliteConnection,
        record: &ReviewDraftRecord,
    ) -> Result<()> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        record.validated()?;
        let stored_head = Self::find_head(conn, &record.id)?;
        if let Some(head) = stored_head {
            if head != record.head_oid {
                return Err(Error::Validation {
                    reason: format!("{HEAD_CONFLICT}: {}", record.id),
                });
            }
            diesel::update(review_draft_dsl::review_draft.find(&record.id))
                .set((
                    review_draft_dsl::pull_request_id.eq(&record.pull_request_id),
                    review_draft_dsl::local_repository_id.eq(&record.local_repository_id),
                    review_draft_dsl::worktree_id.eq(&record.worktree_id),
                    review_draft_dsl::base_oid.eq(&record.base_oid),
                    review_draft_dsl::state.eq(record.state),
                    review_draft_dsl::verdict.eq(record.verdict),
                    review_draft_dsl::body.eq(&record.body),
                    review_draft_dsl::updated_at.eq(record.updated_at),
                ))
                .execute(conn)
                .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_DRAFT_TABLE, error))?;
            return Ok(());
        }

        diesel::insert_into(review_draft_dsl::review_draft)
            .values(DbNewReviewDraft::from_record(record))
            .execute(conn)
            .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_DRAFT_TABLE, error))?;
        Ok(())
    }

    pub(crate) fn transition_state(
        conn: &mut SqliteConnection,
        id: &RecordId,
        expected: ReviewDraftState,
        next: ReviewDraftState,
        updated_at: i64,
    ) -> Result<()> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        let updated = diesel::update(
            review_draft_dsl::review_draft
                .filter(review_draft_dsl::id.eq(id))
                .filter(review_draft_dsl::state.eq(expected)),
        )
        .set((review_draft_dsl::state.eq(next), review_draft_dsl::updated_at.eq(updated_at)))
        .execute(conn)
        .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_DRAFT_TABLE, error))?;
        if updated == 0 {
            return Err(Error::Validation { reason: format!("{STATE_CONFLICT}: {id}") });
        }
        Ok(())
    }

    pub(crate) fn find_head(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<CommitOid>> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        review_draft_dsl::review_draft
            .find(id)
            .select(review_draft_dsl::head_oid)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, REVIEW_DRAFT_TABLE, error))
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<ReviewDraftRecord>> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        let row: Option<DbReviewDraft> = review_draft_dsl::review_draft
            .find(id)
            .select(DbReviewDraft::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, REVIEW_DRAFT_TABLE, error))?;
        Ok(row.map(DbReviewDraft::into_record))
    }

    pub(crate) fn list_for_pull_request(
        conn: &mut SqliteConnection,
        pull_request_id: &RecordId,
    ) -> Result<Vec<ReviewDraftRecord>> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        let rows: Vec<DbReviewDraft> = review_draft_dsl::review_draft
            .filter(review_draft_dsl::pull_request_id.eq(pull_request_id))
            .select(DbReviewDraft::as_select())
            .order(review_draft_dsl::updated_at.desc())
            .limit(REVIEW_DRAFT_LIST_LIMIT)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, REVIEW_DRAFT_TABLE, error))?;
        Ok(rows.into_iter().map(DbReviewDraft::into_record).collect())
    }

    pub(crate) fn list_by_state(
        conn: &mut SqliteConnection,
        state: ReviewDraftState,
    ) -> Result<Vec<ReviewDraftRecord>> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        let rows: Vec<DbReviewDraft> = review_draft_dsl::review_draft
            .filter(review_draft_dsl::state.eq(state))
            .select(DbReviewDraft::as_select())
            .order(review_draft_dsl::updated_at.desc())
            .limit(REVIEW_DRAFT_LIST_LIMIT)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, REVIEW_DRAFT_TABLE, error))?;
        Ok(rows.into_iter().map(DbReviewDraft::into_record).collect())
    }
}
