use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use shared_errors::{Error, Result};

use crate::sql::db_models::DbPullRequest;
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::limits::PULL_REQUEST_LIST_LIMIT;
use crate::sql::records::PullRequestRecord;
use crate::sql::tables::PULL_REQUEST_TABLE;
use crate::sql::types::{AnchorState, CommitOid, PullRequestState, RecordId, ReviewDraftState};

const UPSERT_OPERATION: &str = "pull_request_upsert";
const LIST_OPERATION: &str = "pull_request_list";
const FIND_OPERATION: &str = "pull_request_find";
const FIND_BY_NUMBER_OPERATION: &str = "pull_request_find_by_provider_repository_number";
const RECONCILE_OPERATION: &str = "pull_request_reconcile_head";
const KEY_OWNED_ELSEWHERE: &str =
    "pull request natural key is already recorded against another record";
const UNKNOWN_PULL_REQUEST: &str = "pull request does not exist";
const AMBIGUOUS_PULL_REQUEST_NUMBER: &str =
    "provider repository has multiple pull requests with the requested number";

diesel::define_sql_function! {
    #[sql_name = "coalesce"]
    fn coalesce_text(incoming: Nullable<Text>, stored: Nullable<Text>) -> Nullable<Text>;
}

diesel::define_sql_function! {
    #[sql_name = "coalesce"]
    fn coalesce_bool(incoming: Nullable<Bool>, stored: Nullable<Bool>) -> Nullable<Bool>;
}

diesel::define_sql_function! {
    #[sql_name = "coalesce"]
    fn coalesce_bigint(incoming: Nullable<BigInt>, stored: Nullable<BigInt>) -> Nullable<BigInt>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadReconciliation {
    pub advanced_drafts: usize,
    pub staled_comments: usize,
    pub head_changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PullRequestMetadataChange {
    pub inserted: bool,
    pub closed_changed: bool,
    pub base_changed: bool,
}

pub(crate) struct PullRequestRepository;

impl PullRequestRepository {
    pub(crate) fn upsert_metadata(
        conn: &mut SqliteConnection,
        record: &PullRequestRecord,
        advance_cache_revision: bool,
    ) -> Result<PullRequestMetadataChange> {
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
        let assignees_json = record
            .facts
            .assignees
            .as_ref()
            .map(|names| crate::sql::records::serialize_labels(names))
            .transpose()?;

        let previous: Option<DbPullRequest> = pull_request_dsl::pull_request
            .find(&record.id)
            .select(DbPullRequest::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PULL_REQUEST_TABLE, error))?;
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
                pull_request_dsl::assignees_json
                    .eq(coalesce_text(&assignees_json, pull_request_dsl::assignees_json)),
                pull_request_dsl::ci_status
                    .eq(coalesce_text(&record.facts.ci_status, pull_request_dsl::ci_status)),
                pull_request_dsl::has_conflict
                    .eq(coalesce_bool(record.facts.has_conflict, pull_request_dsl::has_conflict)),
                pull_request_dsl::is_stacked
                    .eq(coalesce_bool(record.facts.is_stacked, pull_request_dsl::is_stacked)),
                pull_request_dsl::additions
                    .eq(coalesce_bigint(record.facts.additions, pull_request_dsl::additions)),
                pull_request_dsl::deletions
                    .eq(coalesce_bigint(record.facts.deletions, pull_request_dsl::deletions)),
                pull_request_dsl::changes_count.eq(coalesce_bigint(
                    record.facts.changes_count,
                    pull_request_dsl::changes_count,
                )),
                pull_request_dsl::facts_refreshed_at.eq(coalesce_bigint(
                    record.facts.has_refresh_evidence().then_some(record.fetched_at),
                    pull_request_dsl::facts_refreshed_at,
                )),
                pull_request_dsl::head_ref_name.eq(coalesce_text(
                    &record.facts.head_ref_name,
                    pull_request_dsl::head_ref_name,
                )),
                pull_request_dsl::base_ref_name.eq(coalesce_text(
                    &record.facts.base_ref_name,
                    pull_request_dsl::base_ref_name,
                )),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PULL_REQUEST_TABLE, error))?;
        if updated == 0 {
            diesel::insert_into(pull_request_dsl::pull_request)
                .values(DbPullRequest::from_record(record)?)
                .execute(conn)
                .map_err(|error| map_backend_error(UPSERT_OPERATION, PULL_REQUEST_TABLE, error))?;
        }
        if advance_cache_revision
            && previous.as_ref().is_none_or(|stored| {
                stored.provider_updated_at != record.provider_updated_at
                    || stored.provider_repository_id != record.provider_repository_id
                    || assignees_json
                        .as_ref()
                        .is_some_and(|value| stored.assignees_json.as_ref() != Some(value))
                    || record
                        .facts
                        .ci_status
                        .as_ref()
                        .is_some_and(|value| stored.ci_status.as_ref() != Some(value))
                    || record
                        .facts
                        .has_conflict
                        .is_some_and(|value| stored.has_conflict != Some(value))
                    || record.facts.is_stacked.is_some_and(|value| stored.is_stacked != Some(value))
                    || record.facts.additions.is_some_and(|value| stored.additions != Some(value))
                    || record.facts.deletions.is_some_and(|value| stored.deletions != Some(value))
                    || record
                        .facts
                        .changes_count
                        .is_some_and(|value| stored.changes_count != Some(value))
                    || record
                        .facts
                        .head_ref_name
                        .as_ref()
                        .is_some_and(|value| stored.head_ref_name.as_ref() != Some(value))
                    || record
                        .facts
                        .base_ref_name
                        .as_ref()
                        .is_some_and(|value| stored.base_ref_name.as_ref() != Some(value))
            })
        {
            crate::sql::pull_request_sync::advance_cache_revision(
                conn,
                &record.provider_repository_id,
            )?;
            if let Some(stored) = &previous {
                if stored.provider_repository_id != record.provider_repository_id {
                    crate::sql::pull_request_sync::advance_cache_revision(
                        conn,
                        &stored.provider_repository_id,
                    )?;
                }
            }
        }
        Ok(PullRequestMetadataChange {
            inserted: previous.is_none(),
            closed_changed: previous
                .as_ref()
                .is_some_and(|stored| stored.state == PullRequestState::Open)
                && record.state != PullRequestState::Open,
            base_changed: previous
                .as_ref()
                .is_some_and(|stored| stored.base_oid.as_ref() != record.base_oid.as_ref()),
        })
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

        let previous_head: Option<CommitOid> = pull_request_dsl::pull_request
            .find(pull_request_id)
            .select(pull_request_dsl::head_oid)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(RECONCILE_OPERATION, PULL_REQUEST_TABLE, error))?;
        let previous_head = previous_head.ok_or_else(|| Error::Validation {
            reason: format!("{UNKNOWN_PULL_REQUEST}: {pull_request_id}"),
        })?;
        let head_changed = previous_head != *head_oid;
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

        Ok(HeadReconciliation { advanced_drafts, staled_comments, head_changed })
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

    pub(crate) fn find_by_provider_repository_and_number(
        conn: &mut SqliteConnection,
        provider_repository_id: &RecordId,
        number: i32,
    ) -> Result<Option<PullRequestRecord>> {
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;

        let mut rows: Vec<DbPullRequest> = pull_request_dsl::pull_request
            .filter(pull_request_dsl::provider_repository_id.eq(provider_repository_id))
            .filter(pull_request_dsl::number.eq(number))
            .select(DbPullRequest::as_select())
            .load(conn)
            .map_err(|error| {
                map_backend_error(FIND_BY_NUMBER_OPERATION, PULL_REQUEST_TABLE, error)
            })?;
        if rows.len() > 1 {
            return Err(Error::Validation {
                reason: format!("{AMBIGUOUS_PULL_REQUEST_NUMBER}: {number}"),
            });
        }
        match rows.pop() {
            Some(row) => Ok(Some(row.into_record()?)),
            None => Ok(None),
        }
    }
}
