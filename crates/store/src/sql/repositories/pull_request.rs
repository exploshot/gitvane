use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::{DbNewPullRequest, DbPullRequest};
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::limits::PULL_REQUEST_LIST_LIMIT;
use crate::sql::records::PullRequestRecord;
use crate::sql::tables::PULL_REQUEST_TABLE;
use crate::sql::types::{AnchorState, CommitOid, RecordId, ReviewDraftState};

const UPSERT_OPERATION: &str = "pull_request_upsert";
const LIST_OPERATION: &str = "pull_request_list";
const FIND_OPERATION: &str = "pull_request_find";
const RECONCILE_OPERATION: &str = "pull_request_reconcile_head";
const KEY_OWNED_ELSEWHERE: &str =
    "pull request natural key is already recorded against another record";
const UNKNOWN_PULL_REQUEST: &str = "pull request does not exist";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadReconciliation {
    pub advanced_drafts: usize,
    pub staled_comments: usize,
}

pub(crate) struct PullRequestRepository;

impl PullRequestRepository {
    pub(crate) fn upsert_metadata(
        conn: &mut SqliteConnection,
        record: &PullRequestRecord,
    ) -> Result<()> {
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;

        record.validated()?;
        let owner: Option<RecordId> = pull_request_dsl::pull_request
            .filter(pull_request_dsl::provider_repository_id.eq(&record.provider_repository_id))
            .filter(pull_request_dsl::remote_pull_request_id.eq(&record.remote_pull_request_id))
            .select(pull_request_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PULL_REQUEST_TABLE, error))?;
        if owner.is_some_and(|existing| existing != record.id) {
            return Err(Error::Validation {
                reason: format!(
                    "{KEY_OWNED_ELSEWHERE}: {}",
                    bounded_value(&record.remote_pull_request_id)
                ),
            });
        }

        let labels_json = match &record.labels {
            Some(labels) => Some(crate::sql::records::serialize_labels(labels)?),
            None => None,
        };

        let updated = diesel::update(pull_request_dsl::pull_request.find(&record.id))
            .set((
                pull_request_dsl::provider_repository_id.eq(&record.provider_repository_id),
                pull_request_dsl::remote_pull_request_id.eq(&record.remote_pull_request_id),
                pull_request_dsl::number.eq(record.number),
                pull_request_dsl::title.eq(&record.title),
                pull_request_dsl::state.eq(record.state),
                pull_request_dsl::fetched_at.eq(record.fetched_at),
                pull_request_dsl::base_oid.eq(&record.base_oid),
                pull_request_dsl::author.eq(&record.author),
                pull_request_dsl::labels_json.eq(&labels_json),
                pull_request_dsl::review_decision.eq(record.review_decision),
                pull_request_dsl::provider_updated_at.eq(record.provider_updated_at),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PULL_REQUEST_TABLE, error))?;
        if updated == 0 {
            diesel::insert_into(pull_request_dsl::pull_request)
                .values(DbNewPullRequest::from_record(record)?)
                .execute(conn)
                .map_err(|error| map_backend_error(UPSERT_OPERATION, PULL_REQUEST_TABLE, error))?;
        }
        Ok(())
    }

    pub(crate) fn reconcile_head(
        conn: &mut SqliteConnection,
        pull_request_id: &RecordId,
        head_oid: &CommitOid,
        observed_at: i64,
    ) -> Result<HeadReconciliation> {
        use crate::sql::schema::draft_comment::dsl as draft_comment_dsl;
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;
        use crate::sql::schema::review_draft::dsl as review_draft_dsl;

        let touched = diesel::update(pull_request_dsl::pull_request.find(pull_request_id))
            .set((
                pull_request_dsl::head_oid.eq(head_oid),
                pull_request_dsl::fetched_at.eq(observed_at),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(RECONCILE_OPERATION, PULL_REQUEST_TABLE, error))?;
        if touched == 0 {
            return Err(Error::Validation {
                reason: format!("{UNKNOWN_PULL_REQUEST}: {pull_request_id}"),
            });
        }

        let staled_comments = diesel::update(
            draft_comment_dsl::draft_comment
                .filter(
                    draft_comment_dsl::review_draft_id.eq_any(
                        review_draft_dsl::review_draft
                            .filter(review_draft_dsl::pull_request_id.eq(pull_request_id))
                            .filter(review_draft_dsl::state.eq(ReviewDraftState::Drafting))
                            .select(review_draft_dsl::id),
                    ),
                )
                .filter(draft_comment_dsl::anchor_head_oid.ne(head_oid))
                .filter(draft_comment_dsl::anchor_state.eq(AnchorState::Fresh)),
        )
        .set((
            draft_comment_dsl::anchor_state.eq(AnchorState::Stale),
            draft_comment_dsl::updated_at.eq(observed_at),
        ))
        .execute(conn)
        .map_err(|error| map_backend_error(RECONCILE_OPERATION, PULL_REQUEST_TABLE, error))?;

        let advanced_drafts = diesel::update(
            review_draft_dsl::review_draft
                .filter(review_draft_dsl::pull_request_id.eq(pull_request_id))
                .filter(review_draft_dsl::state.eq(ReviewDraftState::Drafting))
                .filter(review_draft_dsl::head_oid.ne(head_oid)),
        )
        .set((
            review_draft_dsl::head_oid.eq(head_oid),
            review_draft_dsl::updated_at.eq(observed_at),
        ))
        .execute(conn)
        .map_err(|error| map_backend_error(RECONCILE_OPERATION, PULL_REQUEST_TABLE, error))?;

        Ok(HeadReconciliation { advanced_drafts, staled_comments })
    }

    pub(crate) fn list_for_provider_repository(
        conn: &mut SqliteConnection,
        provider_repository_id: &RecordId,
    ) -> Result<Vec<PullRequestRecord>> {
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;

        let rows: Vec<DbPullRequest> = pull_request_dsl::pull_request
            .filter(pull_request_dsl::provider_repository_id.eq(provider_repository_id))
            .select(DbPullRequest::as_select())
            .order(pull_request_dsl::number.desc())
            .limit(PULL_REQUEST_LIST_LIMIT)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, PULL_REQUEST_TABLE, error))?;
        rows.into_iter().map(DbPullRequest::into_record).collect()
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<PullRequestRecord>> {
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;

        let row: Option<DbPullRequest> = pull_request_dsl::pull_request
            .find(id)
            .select(DbPullRequest::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, PULL_REQUEST_TABLE, error))?;
        row.map(DbPullRequest::into_record).transpose()
    }
}
