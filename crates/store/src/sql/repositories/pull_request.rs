use diesel::dsl::{case_when, exists};
use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::DbPullRequest;
use crate::sql::error::{bounded_value, list_limit_exceeded, map_backend_error};
use crate::sql::limits::{LIST_OVERFLOW_PROBE_ROWS, PULL_REQUEST_LIST_LIMIT};
use crate::sql::records::PullRequestRecord;
use crate::sql::schema::pull_request;
use crate::sql::tables::PULL_REQUEST_TABLE;
use crate::sql::types::{AnchorState, CommitOid, PullRequestState, RecordId, ReviewDraftState};

const UPSERT_OPERATION: &str = "pull_request_upsert";
const LIST_OPERATION: &str = "pull_request_list";
const FIND_OPERATION: &str = "pull_request_find";
const FIND_BY_NUMBER_OPERATION: &str = "pull_request_find_by_provider_repository_number";
const FIND_BY_REMOTE_ID_OPERATION: &str = "pull_request_find_by_provider_repository_remote_id";
const RECONCILE_OPERATION: &str = "pull_request_reconcile_head";
const RECOMPUTE_STACK_MEMBERSHIP_OPERATION: &str = "pull_request_recompute_stacks";
const KEY_OWNED_ELSEWHERE: &str =
    "pull request natural key is already recorded against another record";
const UNKNOWN_PULL_REQUEST: &str = "pull request does not exist";
const AMBIGUOUS_PULL_REQUEST_NUMBER: &str =
    "provider repository has multiple pull requests with the requested number";
const REVIEW_IDENTITY_NUMBER_MISMATCH: &str =
    "provider pull request identity has a different number";

fn merged_fact<T>(fetched: bool, incoming: Option<T>, stored: Option<T>) -> Option<T> {
    if fetched || incoming.is_some() { incoming } else { stored }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadReconciliation {
    pub advanced_drafts: usize,
    pub staled_comments: usize,
    pub head_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PullRequestMetadataChange {
    pub inserted: bool,
    pub base_changed: bool,
    pub previous_repository_id: Option<RecordId>,
}

pub(crate) struct PullRequestRepository;

impl PullRequestRepository {
    pub(crate) fn insert_for_review_identity(
        conn: &mut SqliteConnection,
        record: &PullRequestRecord,
    ) -> Result<RecordId> {
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;

        record.validated()?;
        let (id, number): (RecordId, i32) = diesel::insert_into(pull_request_dsl::pull_request)
            .values(DbPullRequest::from_record(record)?)
            .on_conflict((
                pull_request_dsl::provider_repository_id,
                pull_request_dsl::remote_pull_request_id,
            ))
            .do_update()
            .set(pull_request_dsl::id.eq(pull_request_dsl::id))
            .returning((pull_request_dsl::id, pull_request_dsl::number))
            .get_result(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PULL_REQUEST_TABLE, error))?;
        if number != record.number {
            return Err(Error::Validation { reason: REVIEW_IDENTITY_NUMBER_MISMATCH.to_string() });
        }
        Ok(id)
    }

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

        let previous: Option<DbPullRequest> = pull_request_dsl::pull_request
            .find(&record.id)
            .select(DbPullRequest::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PULL_REQUEST_TABLE, error))?;
        Self::write_metadata(conn, record, advance_cache_revision, previous)
            .map(|(change, _)| change)
    }

    pub(crate) fn upsert_page_metadata(
        conn: &mut SqliteConnection,
        record: &PullRequestRecord,
        previous: Option<DbPullRequest>,
    ) -> Result<(PullRequestMetadataChange, Option<CommitOid>)> {
        record.validated()?;
        Self::write_metadata(conn, record, false, previous)
    }

    fn write_metadata(
        conn: &mut SqliteConnection,
        record: &PullRequestRecord,
        advance_cache_revision: bool,
        previous: Option<DbPullRequest>,
    ) -> Result<(PullRequestMetadataChange, Option<CommitOid>)> {
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;

        let labels_json = match &record.labels {
            Some(labels) => Some(crate::sql::records::serialize_labels(labels)?),
            None => None,
        };
        let display_json = crate::sql::records::serialize_pull_request_display(&record.display)?;
        let assignees_json = record
            .facts
            .assignees
            .as_ref()
            .map(|names| crate::sql::records::serialize_labels(names))
            .transpose()?;
        let presence = record.facts.presence;
        let assignees_json = merged_fact(
            presence.assignees,
            assignees_json,
            previous.as_ref().and_then(|stored| stored.assignees_json.clone()),
        );
        let ci_status = merged_fact(
            presence.ci_status,
            record.facts.ci_status.clone(),
            previous.as_ref().and_then(|stored| stored.ci_status.clone()),
        );
        let head_ref_name = merged_fact(
            presence.head_ref_name,
            record.facts.head_ref_name.clone(),
            previous.as_ref().and_then(|stored| stored.head_ref_name.clone()),
        );
        let base_ref_name = merged_fact(
            presence.base_ref_name,
            record.facts.base_ref_name.clone(),
            previous.as_ref().and_then(|stored| stored.base_ref_name.clone()),
        );
        let conflict_target_changed = previous.as_ref().is_some_and(|stored| {
            stored.head_oid != record.head_oid
                || stored.base_oid != record.base_oid
                || stored.base_ref_name != base_ref_name
                || stored.provider_repository_id != record.provider_repository_id
                || ((presence.has_conflict || record.facts.conflict_target_oid.is_some())
                    && stored.conflict_target_oid != record.facts.conflict_target_oid)
        });
        let conflict_target_oid = merged_fact(
            presence.has_conflict || conflict_target_changed,
            record.facts.conflict_target_oid.clone(),
            previous.as_ref().and_then(|stored| stored.conflict_target_oid.clone()),
        );
        let has_conflict = merged_fact(
            presence.has_conflict || conflict_target_changed,
            record.facts.has_conflict,
            previous.as_ref().and_then(|stored| stored.has_conflict),
        );
        let provider_is_stacked = if presence.is_stacked || previous.is_none() {
            record.facts.is_stacked
        } else {
            previous.as_ref().and_then(|stored| stored.provider_is_stacked)
        };
        let repository_changed = previous
            .as_ref()
            .is_some_and(|stored| stored.provider_repository_id != record.provider_repository_id);
        let conflict_attempt_head_oid = if conflict_target_changed {
            record.facts.conflict_attempt_head_oid.clone()
        } else {
            record.facts.conflict_attempt_head_oid.clone().or_else(|| {
                previous.as_ref().and_then(|stored| stored.conflict_attempt_head_oid.clone())
            })
        };
        let conflict_retry_after = if conflict_target_changed
            || record.facts.conflict_attempt_head_oid.is_some()
            || (presence.has_conflict && record.facts.has_conflict.is_some())
        {
            record.facts.conflict_retry_after
        } else {
            previous.as_ref().and_then(|stored| stored.conflict_retry_after)
        };
        let change_size_fetched = record.facts.change_size_status.is_some();
        let change_size_head_oid = if repository_changed || change_size_fetched {
            record.facts.change_size_head_oid.clone()
        } else {
            record.facts.change_size_head_oid.clone().or_else(|| {
                previous.as_ref().and_then(|stored| stored.change_size_head_oid.clone())
            })
        };
        let change_size_base_oid = if repository_changed || change_size_fetched {
            record.facts.change_size_base_oid.clone()
        } else {
            record.facts.change_size_base_oid.clone().or_else(|| {
                previous.as_ref().and_then(|stored| stored.change_size_base_oid.clone())
            })
        };
        let change_size_key_changed = previous.as_ref().is_some_and(|stored| {
            stored.head_oid != record.head_oid || stored.base_oid != record.base_oid
        });
        let change_size_status =
            if repository_changed || change_size_key_changed || change_size_fetched {
                record.facts.change_size_status.map(|status| status.as_str().to_owned())
            } else {
                previous.as_ref().and_then(|stored| stored.change_size_status.clone())
            };
        let change_size_changed = change_size_fetched
            || record.facts.change_size_head_oid.is_some()
            || record.facts.change_size_base_oid.is_some()
            || record.facts.change_size_status.is_some()
            || previous.as_ref().is_some_and(|stored| stored.head_oid != record.head_oid)
            || previous.as_ref().is_some_and(|stored| stored.base_oid != record.base_oid)
            || repository_changed;
        let additions = merged_fact(
            presence.additions || change_size_changed,
            record.facts.additions,
            previous.as_ref().and_then(|stored| stored.additions),
        );
        let deletions = merged_fact(
            presence.deletions || change_size_changed,
            record.facts.deletions,
            previous.as_ref().and_then(|stored| stored.deletions),
        );
        let changes_count = merged_fact(
            presence.changes_count,
            record.facts.changes_count,
            previous.as_ref().and_then(|stored| stored.changes_count),
        );
        let pending_conflict = record.facts.has_pending_conflict();
        let facts_refreshed_at =
            if pending_conflict && conflict_attempt_head_oid.as_ref() == Some(&record.head_oid) {
                Some(record.fetched_at)
            } else {
                record.facts.refresh_marker_at(record.fetched_at, &record.head_oid)
            };
        let facts_refreshed_at = merged_fact(
            pending_conflict || facts_refreshed_at.is_some(),
            facts_refreshed_at,
            previous.as_ref().and_then(|stored| stored.facts_refreshed_at),
        );
        let created_at =
            record.facts.created_at.or(previous.as_ref().and_then(|row| row.created_at));
        let closed_at = if record.state == PullRequestState::Open {
            None
        } else {
            record.facts.closed_at.or(previous.as_ref().and_then(|row| row.closed_at))
        };
        let first_review_at =
            record.facts.first_review_at.or(previous.as_ref().and_then(|row| row.first_review_at));
        let review_rounds =
            record.facts.review_rounds.or(previous.as_ref().and_then(|row| row.review_rounds));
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
                pull_request_dsl::assignees_json.eq(&assignees_json),
                pull_request_dsl::ci_status.eq(&ci_status),
                pull_request_dsl::has_conflict.eq(has_conflict),
                pull_request_dsl::conflict_target_oid.eq(&conflict_target_oid),
                pull_request_dsl::conflict_attempt_head_oid.eq(&conflict_attempt_head_oid),
                pull_request_dsl::conflict_retry_after.eq(conflict_retry_after),
                pull_request_dsl::is_stacked.eq(provider_is_stacked),
                pull_request_dsl::provider_is_stacked.eq(provider_is_stacked),
                pull_request_dsl::additions.eq(additions),
                pull_request_dsl::deletions.eq(deletions),
                pull_request_dsl::change_size_head_oid.eq(&change_size_head_oid),
                pull_request_dsl::change_size_base_oid.eq(&change_size_base_oid),
                pull_request_dsl::change_size_status.eq(&change_size_status),
                pull_request_dsl::changes_count.eq(changes_count),
                pull_request_dsl::facts_refreshed_at.eq(facts_refreshed_at),
                pull_request_dsl::head_ref_name.eq(&head_ref_name),
                pull_request_dsl::base_ref_name.eq(&base_ref_name),
                pull_request_dsl::created_at.eq(created_at),
                pull_request_dsl::closed_at.eq(closed_at),
                pull_request_dsl::first_review_at.eq(first_review_at),
                pull_request_dsl::review_rounds.eq(review_rounds),
                pull_request_dsl::display_json.eq(&display_json),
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
                    || stored.state != record.state
                    || stored.fetched_at != record.fetched_at
                    || stored.provider_repository_id != record.provider_repository_id
                    || stored.assignees_json != assignees_json
                    || stored.ci_status != ci_status
                    || stored.has_conflict != has_conflict
                    || stored.conflict_target_oid != conflict_target_oid
                    || stored.conflict_attempt_head_oid != conflict_attempt_head_oid
                    || stored.conflict_retry_after != conflict_retry_after
                    || stored.provider_is_stacked != provider_is_stacked
                    || stored.additions != additions
                    || stored.deletions != deletions
                    || stored.change_size_head_oid != change_size_head_oid
                    || stored.change_size_base_oid != change_size_base_oid
                    || stored.change_size_status != change_size_status
                    || stored.changes_count != changes_count
                    || stored.head_ref_name != head_ref_name
                    || stored.base_ref_name != base_ref_name
                    || stored.created_at != created_at
                    || stored.closed_at != closed_at
                    || stored.first_review_at != first_review_at
                    || stored.review_rounds != review_rounds
            })
        {
            crate::sql::pull_request_sync::advance_cache_revision(
                conn,
                &record.provider_repository_id,
            )?;
            if let Some(stored) = &previous
                && stored.provider_repository_id != record.provider_repository_id
            {
                crate::sql::pull_request_sync::advance_cache_revision(
                    conn,
                    &stored.provider_repository_id,
                )?;
            }
        }
        let change = PullRequestMetadataChange {
            inserted: previous.is_none(),
            base_changed: previous
                .as_ref()
                .is_some_and(|stored| stored.base_oid.as_ref() != record.base_oid.as_ref()),
            previous_repository_id: previous.as_ref().and_then(|stored| {
                (stored.provider_repository_id != record.provider_repository_id)
                    .then(|| stored.provider_repository_id.clone())
            }),
        };
        Ok((change, conflict_attempt_head_oid))
    }

    pub(crate) fn recompute_stack_membership(
        conn: &mut SqliteConnection,
        provider_repository_id: &RecordId,
    ) -> Result<()> {
        let parent = diesel::alias!(crate::sql::schema::pull_request as parent);
        let parent_match = parent
            .filter(
                parent
                    .field(pull_request::provider_repository_id)
                    .eq(pull_request::provider_repository_id),
            )
            .filter(parent.field(pull_request::id).ne(pull_request::id))
            .filter(parent.field(pull_request::state).eq(PullRequestState::Open.as_str()))
            .filter(parent.field(pull_request::head_ref_name).eq(pull_request::base_ref_name));
        let stacked = case_when(pull_request::provider_is_stacked.eq(Some(true)), Some(true))
            .when(pull_request::base_ref_name.is_null(), pull_request::provider_is_stacked)
            .otherwise(exists(parent_match).nullable());
        diesel::update(
            pull_request::table
                .filter(pull_request::provider_repository_id.eq(provider_repository_id))
                .filter(
                    pull_request::provider_is_stacked
                        .is_not_null()
                        .or(pull_request::base_ref_name.is_not_null())
                        .or(pull_request::is_stacked.is_not_null()),
                ),
        )
        .set(pull_request::is_stacked.eq(stacked))
        .execute(conn)
        .map_err(|error| {
            map_backend_error(RECOMPUTE_STACK_MEMBERSHIP_OPERATION, PULL_REQUEST_TABLE, error)
        })?;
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
            .limit(PULL_REQUEST_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, PULL_REQUEST_TABLE, error))?;
        if rows.len() > PULL_REQUEST_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(
                LIST_OPERATION,
                PULL_REQUEST_TABLE,
                PULL_REQUEST_LIST_LIMIT,
            ));
        }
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

    pub(crate) fn find_by_provider_repository_and_remote_id(
        conn: &mut SqliteConnection,
        provider_repository_id: &RecordId,
        remote_pull_request_id: &str,
    ) -> Result<Option<PullRequestRecord>> {
        use crate::sql::schema::pull_request::dsl as pull_request_dsl;

        let row: Option<DbPullRequest> = pull_request_dsl::pull_request
            .filter(pull_request_dsl::provider_repository_id.eq(provider_repository_id))
            .filter(pull_request_dsl::remote_pull_request_id.eq(remote_pull_request_id))
            .select(DbPullRequest::as_select())
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(FIND_BY_REMOTE_ID_OPERATION, PULL_REQUEST_TABLE, error)
            })?;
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
