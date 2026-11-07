use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::DbReviewDraft;
use crate::sql::error::{list_limit_exceeded, map_backend_error};
use crate::sql::limits::{LIST_OVERFLOW_PROBE_ROWS, REVIEW_DRAFT_LIST_LIMIT};
use crate::sql::records::ReviewDraftRecord;
use crate::sql::tables::REVIEW_DRAFT_TABLE;
use crate::sql::types::{CommitOid, RecordId, ReviewDraftState};

const SAVE_OPERATION: &str = "review_draft_save";
const LIST_OPERATION: &str = "review_draft_list";
const FIND_OPERATION: &str = "review_draft_find";
const MARK_SUBMISSION_STARTED_OPERATION: &str = "review_draft_mark_submission_started";
const FIND_SUBMISSION_STARTED_OPERATION: &str = "review_draft_find_submission_started";
const SWEEP_OPERATION: &str = "review_draft_sweep_interrupted_submissions";
const PROBE_INTERRUPTED_OPERATION: &str = "review_draft_probe_interrupted_submissions";
const REBIND_OPERATION: &str = "review_draft_rebind_repository";
const HEAD_CONFLICT: &str =
    "review draft head may only advance through the pull request head reconcile path";
const STATE_CONFLICT: &str = "review draft is not in the expected state for this transition";
const CONTENT_SAVE_STATE_CONFLICT: &str =
    "review draft content can only be saved while the draft is drafting";
const REPOSITORY_CONFLICT: &str =
    "review draft repository changed; refresh the linked repository before saving";
const PULL_REQUEST_CONFLICT: &str = "review draft pull request cannot change after creation";

pub(crate) struct ReviewDraftRepository;

impl ReviewDraftRepository {
    pub(crate) fn rebind_for_provider_repository(
        conn: &mut SqliteConnection,
        provider_repository_id: &RecordId,
        local_repository_id: &RecordId,
    ) -> Result<usize> {
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        diesel::update(
            review_draft_dsl::review_draft
                .filter(review_draft_dsl::local_repository_id.ne(local_repository_id))
                .filter(
                    review_draft_dsl::pull_request_id.eq_any(
                        pull_request_dsl::pull_request
                            .filter(
                                pull_request_dsl::provider_repository_id.eq(provider_repository_id),
                            )
                            .select(pull_request_dsl::id),
                    ),
                ),
        )
        .set((
            review_draft_dsl::local_repository_id.eq(local_repository_id),
            review_draft_dsl::worktree_id.eq(None::<RecordId>),
        ))
        .execute(conn)
        .map_err(|error| map_backend_error(REBIND_OPERATION, REVIEW_DRAFT_TABLE, error))
    }

    pub(crate) fn save_metadata(
        conn: &mut SqliteConnection,
        record: &ReviewDraftRecord,
    ) -> Result<()> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        record.validated()?;
        let stored = Self::find_save_identity(conn, &record.id)?;
        if let Some((head, state, local_repository_id, pull_request_id)) = stored {
            if head != record.head_oid {
                return Err(Error::Validation {
                    reason: format!("{HEAD_CONFLICT}: {}", record.id),
                });
            }
            if state != ReviewDraftState::Drafting {
                return Err(Error::Validation {
                    reason: format!("{CONTENT_SAVE_STATE_CONFLICT}: {}", record.id),
                });
            }
            if local_repository_id != record.local_repository_id {
                return Err(Error::Validation {
                    reason: format!("{REPOSITORY_CONFLICT}: {}", record.id),
                });
            }
            if pull_request_id != record.pull_request_id {
                return Err(Error::Validation {
                    reason: format!("{PULL_REQUEST_CONFLICT}: {}", record.id),
                });
            }
            // NGG-343: state is lifecycle-owned; a content save never writes
            // it, so a stale client-cached state cannot reopen a transition.
            diesel::update(review_draft_dsl::review_draft.find(&record.id))
                .set((
                    review_draft_dsl::local_repository_id.eq(&record.local_repository_id),
                    review_draft_dsl::worktree_id.eq(&record.worktree_id),
                    review_draft_dsl::base_oid.eq(&record.base_oid),
                    review_draft_dsl::verdict.eq(record.verdict),
                    review_draft_dsl::body.eq(&record.body),
                    review_draft_dsl::updated_at.eq(record.updated_at),
                ))
                .execute(conn)
                .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_DRAFT_TABLE, error))?;
            return Ok(());
        }

        // NGG-343: a created draft always starts Drafting; the client
        // cannot name the initial state of a row it is creating either.
        let mut new_row = DbReviewDraft::from_record(record);
        new_row.state = ReviewDraftState::Drafting;
        diesel::insert_into(review_draft_dsl::review_draft)
            .values(new_row)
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

    pub(crate) fn mark_submission_started(
        conn: &mut SqliteConnection,
        id: &RecordId,
        server_started_at: Option<i64>,
    ) -> Result<()> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        diesel::update(review_draft_dsl::review_draft.find(id))
            .set(review_draft_dsl::submission_started_at.eq(server_started_at))
            .execute(conn)
            .map(|_| ())
            .map_err(|error| {
                map_backend_error(MARK_SUBMISSION_STARTED_OPERATION, REVIEW_DRAFT_TABLE, error)
            })
    }

    pub(crate) fn find_submission_started_at(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<i64>> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        review_draft_dsl::review_draft
            .find(id)
            .select(review_draft_dsl::submission_started_at)
            .first::<Option<i64>>(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(FIND_SUBMISSION_STARTED_OPERATION, REVIEW_DRAFT_TABLE, error)
            })?
            .ok_or_else(|| Error::RecordNotFound {
                table: REVIEW_DRAFT_TABLE,
                detail: format!("review draft {id} not found"),
            })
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

    fn find_save_identity(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<(CommitOid, ReviewDraftState, RecordId, RecordId)>> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        review_draft_dsl::review_draft
            .find(id)
            .select((
                review_draft_dsl::head_oid,
                review_draft_dsl::state,
                review_draft_dsl::local_repository_id,
                review_draft_dsl::pull_request_id,
            ))
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, REVIEW_DRAFT_TABLE, error))
    }

    pub(crate) fn ensure_content_mutable(conn: &mut SqliteConnection, id: &RecordId) -> Result<()> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        let state: Option<ReviewDraftState> = review_draft_dsl::review_draft
            .find(id)
            .select(review_draft_dsl::state)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, REVIEW_DRAFT_TABLE, error))?;
        match state {
            Some(ReviewDraftState::Drafting) | None => Ok(()),
            Some(_) => {
                Err(Error::Validation { reason: format!("{CONTENT_SAVE_STATE_CONFLICT}: {id}") })
            }
        }
    }

    pub(crate) fn has_interrupted_submissions(conn: &mut SqliteConnection) -> Result<bool> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        diesel::select(diesel::dsl::exists(
            review_draft_dsl::review_draft
                .filter(review_draft_dsl::state.eq(ReviewDraftState::Submitting)),
        ))
        .get_result(conn)
        .map_err(|error| map_backend_error(PROBE_INTERRUPTED_OPERATION, REVIEW_DRAFT_TABLE, error))
    }

    pub(crate) fn sweep_interrupted_submissions(
        conn: &mut SqliteConnection,
        swept_at: i64,
    ) -> Result<usize> {
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        diesel::update(
            review_draft_dsl::review_draft
                .filter(review_draft_dsl::state.eq(ReviewDraftState::Submitting)),
        )
        .set((
            review_draft_dsl::state.eq(ReviewDraftState::Unconfirmed),
            review_draft_dsl::updated_at.eq(swept_at),
        ))
        .execute(conn)
        .map_err(|error| map_backend_error(SWEEP_OPERATION, REVIEW_DRAFT_TABLE, error))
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
            .limit(REVIEW_DRAFT_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, REVIEW_DRAFT_TABLE, error))?;
        if rows.len() > REVIEW_DRAFT_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(
                LIST_OPERATION,
                REVIEW_DRAFT_TABLE,
                REVIEW_DRAFT_LIST_LIMIT,
            ));
        }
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
            .limit(REVIEW_DRAFT_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, REVIEW_DRAFT_TABLE, error))?;
        if rows.len() > REVIEW_DRAFT_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(
                LIST_OPERATION,
                REVIEW_DRAFT_TABLE,
                REVIEW_DRAFT_LIST_LIMIT,
            ));
        }
        Ok(rows.into_iter().map(DbReviewDraft::into_record).collect())
    }
}
