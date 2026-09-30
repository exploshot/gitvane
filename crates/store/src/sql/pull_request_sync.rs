// see NGG-226
use std::collections::HashSet;

use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::{failure_columns, DbPullRequestSyncState};
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::limits::MAX_PULL_REQUEST_PAGE_SIZE;
use crate::sql::records::{
    validate_reviewers, validate_rich_pr_fields, validate_text_field, PullRequestRecord,
    PullRequestReviewer, MAX_TEXT_FIELD_BYTES,
};
use crate::sql::repositories::pull_request::{HeadReconciliation, PullRequestRepository};
use crate::sql::repositories::pull_request_reviewer::{
    PullRequestReviewerRepository, ReviewerReplacement,
};
use crate::sql::repositories::review_analysis;
use crate::sql::tables::{
    PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_SYNC_STATE_TABLE, PULL_REQUEST_TABLE,
};
use crate::sql::types::{
    CommitOid, PullRequestReviewDecision, PullRequestState, PullRequestSyncFailure,
    PullRequestSyncStatus, RecordId, StoredProviderKind,
};

pub const BEGIN_REFRESH_OPERATION: &str = "pull_request_sync_begin";
pub const INGEST_PAGE_OPERATION: &str = "pull_request_sync_ingest_page";
pub const FAIL_REFRESH_OPERATION: &str = "pull_request_sync_fail";
pub const FIND_SYNC_STATE_OPERATION: &str = "pull_request_sync_find";
const ADVANCE_CACHE_REVISION_OPERATION: &str = "pull_request_sync_advance_cache_revision";

const NEGATIVE_TIMESTAMP: &str = "timestamp must not be negative";
const NON_POSITIVE_GENERATION: &str = "generation must be positive";
const NEGATIVE_REVISION: &str = "revision must not be negative";
const PAGE_SIZE_EXCEEDED: &str = "page size exceeds limit";
const NON_POSITIVE_PR_NUMBER: &str = "pull request number must be positive";
const DUPLICATE_PR_IN_PAGE: &str = "duplicate pull request natural key in page";
const GENERATION_OVERFLOW: &str = "generation counter overflow";
const REVISION_OVERFLOW: &str = "revision counter overflow";
const REPOSITORY_NOT_FOUND: &str = "provider repository not found";
const REPOSITORY_OWNERSHIP_MISMATCH: &str = "provider repository not owned by account";
const SYNC_NOT_BEGUN: &str = "pull request sync refresh was not begun";
const GENERATION_MISMATCH: &str = "generation fence mismatch";
const REVISION_MISMATCH: &str = "revision fence mismatch";
const INVALID_STATUS_FOR_OPERATION: &str = "sync state status does not permit this operation";
const RECOMPUTE_STACK_MEMBERSHIP_OPERATION: &str = "pull_request_sync_recompute_stacks";
const RECOMPUTE_STACK_MEMBERSHIP_SQL: &str = "UPDATE pull_request AS child SET is_stacked = CASE WHEN child.base_ref_name IS NULL THEN NULL WHEN EXISTS (SELECT 1 FROM pull_request AS parent WHERE parent.provider_repository_id = child.provider_repository_id AND parent.id <> child.id AND parent.state = ? AND parent.head_ref_name = child.base_ref_name) THEN 1 ELSE 0 END WHERE child.provider_repository_id = ?";

fn recompute_gitlab_stack_membership(
    conn: &mut SqliteConnection,
    provider_repository_id: &RecordId,
) -> Result<()> {
    use crate::sql::schema::provider_account::dsl as account_dsl;
    use crate::sql::schema::provider_repository::dsl as repo_dsl;

    let kind: StoredProviderKind = repo_dsl::provider_repository
        .inner_join(account_dsl::provider_account)
        .filter(repo_dsl::id.eq(provider_repository_id))
        .select(account_dsl::provider_kind)
        .first(conn)
        .map_err(|error| {
            map_backend_error(
                RECOMPUTE_STACK_MEMBERSHIP_OPERATION,
                PROVIDER_REPOSITORY_TABLE,
                error,
            )
        })?;
    if kind == StoredProviderKind::GitLab {
        diesel::sql_query(RECOMPUTE_STACK_MEMBERSHIP_SQL)
            .bind::<diesel::sql_types::Text, _>(PullRequestState::Open.as_str())
            .bind::<diesel::sql_types::Text, _>(provider_repository_id.as_str())
            .execute(conn)
            .map_err(|error| {
                map_backend_error(RECOMPUTE_STACK_MEMBERSHIP_OPERATION, PULL_REQUEST_TABLE, error)
            })?;
    }
    Ok(())
}

pub(crate) fn advance_cache_revision(
    conn: &mut SqliteConnection,
    provider_repository_id: &RecordId,
) -> Result<()> {
    use crate::sql::schema::pull_request_sync_state::dsl as sync_dsl;

    let revision: Option<i64> = sync_dsl::pull_request_sync_state
        .find(provider_repository_id)
        .select(sync_dsl::revision)
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(
                ADVANCE_CACHE_REVISION_OPERATION,
                PULL_REQUEST_SYNC_STATE_TABLE,
                error,
            )
        })?;
    if let Some(revision) = revision {
        let next_revision = revision
            .checked_add(1)
            .ok_or_else(|| Error::Validation { reason: REVISION_OVERFLOW.to_string() })?;
        diesel::update(sync_dsl::pull_request_sync_state.find(provider_repository_id))
            .set(sync_dsl::revision.eq(next_revision))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(
                    ADVANCE_CACHE_REVISION_OPERATION,
                    PULL_REQUEST_SYNC_STATE_TABLE,
                    error,
                )
            })?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestObservation {
    pub remote_pull_request_id: String,
    pub number: i32,
    pub title: String,
    pub state: PullRequestState,
    pub head_oid: CommitOid,
    pub base_oid: Option<CommitOid>,
    pub author: Option<String>,
    pub labels: Option<Vec<String>>,
    pub review_decision: Option<PullRequestReviewDecision>,
    pub provider_updated_at: Option<i64>,
    pub reviewers: Option<Vec<PullRequestReviewer>>,
    pub facts: crate::sql::records::PullRequestFacts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestSyncScope {
    pub provider_account_id: RecordId,
    pub provider_repository_id: RecordId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestPage {
    pub scope: PullRequestSyncScope,
    pub generation: i64,
    pub expected_revision: i64,
    pub items: Vec<PullRequestObservation>,
    pub next_cursor: Option<String>,
    pub observed_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestPageOutcome {
    pub inserted: usize,
    pub updated: usize,
    pub reconciliation: HeadReconciliation,
    pub reviewer_replacement: ReviewerReplacement,
    pub state: PullRequestSyncState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestSyncState {
    pub provider_repository_id: RecordId,
    pub generation: i64,
    pub revision: i64,
    pub status: PullRequestSyncStatus,
    pub next_cursor: Option<String>,
    pub last_attempt_at: i64,
    pub last_page_at: Option<i64>,
    pub last_complete_at: Option<i64>,
    pub failure: Option<PullRequestSyncFailure>,
}

impl PullRequestObservation {
    pub fn validated(&self) -> Result<()> {
        if self.number <= 0 {
            return Err(Error::Validation {
                reason: format!("{NON_POSITIVE_PR_NUMBER}: {}", self.number),
            });
        }
        validate_text_field(&self.remote_pull_request_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.title, MAX_TEXT_FIELD_BYTES)?;
        if let Some(reviewers) = &self.reviewers {
            validate_reviewers(reviewers)?;
        }
        self.facts.validated()?;
        validate_rich_pr_fields(&self.author, &self.labels, self.provider_updated_at)
    }
}

impl PullRequestPage {
    pub fn validated(&self) -> Result<()> {
        if self.observed_at < 0 {
            return Err(Error::Validation {
                reason: format!("{NEGATIVE_TIMESTAMP}: {}", self.observed_at),
            });
        }
        if self.generation <= 0 {
            return Err(Error::Validation {
                reason: format!("{NON_POSITIVE_GENERATION}: {}", self.generation),
            });
        }
        if self.expected_revision < 0 {
            return Err(Error::Validation {
                reason: format!("{NEGATIVE_REVISION}: {}", self.expected_revision),
            });
        }
        if self.items.len() > MAX_PULL_REQUEST_PAGE_SIZE {
            return Err(Error::Validation {
                reason: format!(
                    "{PAGE_SIZE_EXCEEDED}: {} exceeds {MAX_PULL_REQUEST_PAGE_SIZE}",
                    self.items.len()
                ),
            });
        }
        if let Some(ref cursor) = self.next_cursor {
            validate_text_field(cursor, MAX_TEXT_FIELD_BYTES)?;
        }
        let mut seen = HashSet::with_capacity(self.items.len());
        for item in &self.items {
            item.validated()?;
            if !seen.insert(&item.remote_pull_request_id) {
                return Err(Error::Validation {
                    reason: format!(
                        "{DUPLICATE_PR_IN_PAGE}: {}",
                        bounded_value(&item.remote_pull_request_id)
                    ),
                });
            }
        }
        Ok(())
    }
}

pub(crate) fn verify_ownership(
    conn: &mut SqliteConnection,
    operation: &'static str,
    scope: &PullRequestSyncScope,
) -> Result<()> {
    use crate::sql::schema::provider_repository::dsl as repo_dsl;

    let account_id: Option<RecordId> = repo_dsl::provider_repository
        .filter(repo_dsl::id.eq(&scope.provider_repository_id))
        .select(repo_dsl::provider_account_id)
        .first(conn)
        .optional()
        .map_err(|error| map_backend_error(operation, PROVIDER_REPOSITORY_TABLE, error))?;

    match account_id {
        Some(found) if found == scope.provider_account_id => Ok(()),
        Some(_) => Err(Error::Validation {
            reason: format!(
                "{REPOSITORY_OWNERSHIP_MISMATCH}: repo {} account {}",
                scope.provider_repository_id, scope.provider_account_id
            ),
        }),
        None => Err(Error::Validation {
            reason: format!("{REPOSITORY_NOT_FOUND}: {}", scope.provider_repository_id),
        }),
    }
}

pub(crate) fn begin(
    conn: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
    started_at: i64,
    full_refresh: bool,
) -> Result<PullRequestSyncState> {
    use crate::sql::schema::pull_request_sync_state::dsl as sync_dsl;

    if started_at < 0 {
        return Err(Error::Validation { reason: format!("{NEGATIVE_TIMESTAMP}: {started_at}") });
    }

    verify_ownership(conn, BEGIN_REFRESH_OPERATION, scope)?;

    let existing: Option<DbPullRequestSyncState> = sync_dsl::pull_request_sync_state
        .filter(sync_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .select(DbPullRequestSyncState::as_select())
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(BEGIN_REFRESH_OPERATION, PULL_REQUEST_SYNC_STATE_TABLE, error)
        })?;

    let (new_generation, next_cursor, last_page_at, last_complete_at) = match existing.as_ref() {
        Some(current) => {
            let next_gen = current
                .generation
                .checked_add(1)
                .ok_or_else(|| Error::Validation { reason: GENERATION_OVERFLOW.to_string() })?;
            let cursor = if full_refresh || current.fact_refresh_pending {
                None
            } else {
                match current.status {
                    PullRequestSyncStatus::Partial => current.next_cursor.clone(),
                    PullRequestSyncStatus::Failed => match current.failure.as_ref() {
                        Some(failure) if failure.is_resumable() => current.next_cursor.clone(),
                        Some(_) | None => None,
                    },
                    PullRequestSyncStatus::Complete => None,
                }
            };
            (next_gen, cursor, current.last_page_at, current.last_complete_at)
        }
        None => (1i64, None, None, None),
    };

    let new_state = PullRequestSyncState {
        provider_repository_id: scope.provider_repository_id.clone(),
        generation: new_generation,
        revision: 0,
        status: PullRequestSyncStatus::Partial,
        next_cursor,
        last_attempt_at: started_at,
        last_page_at,
        last_complete_at,
        failure: None,
    };
    let (failure_code, failure_status, failure_message) = failure_columns(&new_state.failure);

    if existing.is_some() {
        diesel::update(sync_dsl::pull_request_sync_state.find(&scope.provider_repository_id))
            .set((
                sync_dsl::generation.eq(new_state.generation),
                sync_dsl::revision.eq(new_state.revision),
                sync_dsl::status.eq(new_state.status),
                sync_dsl::next_cursor.eq(&new_state.next_cursor),
                sync_dsl::last_attempt_at.eq(new_state.last_attempt_at),
                sync_dsl::last_page_at.eq(new_state.last_page_at),
                sync_dsl::last_complete_at.eq(new_state.last_complete_at),
                sync_dsl::failure.eq(new_state.failure.clone()),
                sync_dsl::failure_code.eq(failure_code),
                sync_dsl::failure_status.eq(failure_status),
                sync_dsl::failure_message.eq(failure_message),
                sync_dsl::fact_refresh_pending
                    .eq(full_refresh
                        || existing.as_ref().is_some_and(|row| row.fact_refresh_pending)),
            ))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(BEGIN_REFRESH_OPERATION, PULL_REQUEST_SYNC_STATE_TABLE, error)
            })?;
    } else {
        let mut db_state = DbPullRequestSyncState::from_record(&new_state);
        db_state.fact_refresh_pending = full_refresh;
        diesel::insert_into(sync_dsl::pull_request_sync_state)
            .values(db_state)
            .execute(conn)
            .map_err(|error| {
                map_backend_error(BEGIN_REFRESH_OPERATION, PULL_REQUEST_SYNC_STATE_TABLE, error)
            })?;
    }

    Ok(new_state)
}

pub(crate) fn ingest_page(
    conn: &mut SqliteConnection,
    page: &PullRequestPage,
) -> Result<PullRequestPageOutcome> {
    use crate::sql::schema::pull_request::dsl as pull_request_dsl;
    use crate::sql::schema::pull_request_sync_state::dsl as sync_dsl;

    page.validated()?;
    verify_ownership(conn, INGEST_PAGE_OPERATION, &page.scope)?;

    let current: DbPullRequestSyncState = sync_dsl::pull_request_sync_state
        .filter(sync_dsl::provider_repository_id.eq(&page.scope.provider_repository_id))
        .select(DbPullRequestSyncState::as_select())
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(INGEST_PAGE_OPERATION, PULL_REQUEST_SYNC_STATE_TABLE, error)
        })?
        .ok_or_else(|| Error::Validation { reason: SYNC_NOT_BEGUN.to_string() })?;

    if current.generation != page.generation {
        return Err(Error::Validation {
            reason: format!(
                "{GENERATION_MISMATCH}: current {}, expected {}",
                current.generation, page.generation
            ),
        });
    }

    if current.revision != page.expected_revision {
        return Err(Error::Validation {
            reason: format!(
                "{REVISION_MISMATCH}: current {}, expected {}",
                current.revision, page.expected_revision
            ),
        });
    }

    if current.status != PullRequestSyncStatus::Partial {
        return Err(Error::Validation {
            reason: format!("{INVALID_STATUS_FOR_OPERATION}: {}", current.status.as_str()),
        });
    }

    let mut inserted = 0usize;
    let mut updated = 0usize;
    let mut total_reconciliation =
        HeadReconciliation { advanced_drafts: 0, staled_comments: 0, head_changed: false };
    let mut total_reviewers = ReviewerReplacement { removed: 0, inserted: 0 };

    for item in &page.items {
        let existing_id: Option<RecordId> = pull_request_dsl::pull_request
            .filter(pull_request_dsl::provider_repository_id.eq(&page.scope.provider_repository_id))
            .filter(pull_request_dsl::remote_pull_request_id.eq(&item.remote_pull_request_id))
            .select(pull_request_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(INGEST_PAGE_OPERATION, PULL_REQUEST_TABLE, error))?;

        let (record_id, was_inserted) = match existing_id {
            Some(id) => (id, false),
            None => (RecordId::generate()?, true),
        };

        let record = PullRequestRecord {
            id: record_id,
            provider_repository_id: page.scope.provider_repository_id.clone(),
            remote_pull_request_id: item.remote_pull_request_id.clone(),
            number: item.number,
            title: item.title.clone(),
            state: item.state,
            head_oid: item.head_oid.clone(),
            fetched_at: page.observed_at,
            base_oid: item.base_oid.clone(),
            author: item.author.clone(),
            labels: item.labels.clone(),
            review_decision: item.review_decision,
            provider_updated_at: item.provider_updated_at,
            facts: item.facts.clone(),
        };

        let metadata_change = PullRequestRepository::upsert_metadata(conn, &record, false)?;
        diesel::update(pull_request_dsl::pull_request.find(&record.id))
            .set(pull_request_dsl::facts_refreshed_at.eq(page.observed_at))
            .execute(conn)
            .map_err(|error| map_backend_error(INGEST_PAGE_OPERATION, PULL_REQUEST_TABLE, error))?;
        review_analysis::register_review_publication_for_pull_request(
            conn,
            &record.id,
            metadata_change.inserted,
        )?;
        let reconciliation = PullRequestRepository::reconcile_head(
            conn,
            &record.id,
            &record.head_oid,
            page.observed_at,
        )?;
        review_analysis::invalidate_review_comparison_for_head_change(
            conn,
            &record.id,
            reconciliation.head_changed || metadata_change.base_changed,
            page.observed_at,
        )?;
        review_analysis::invalidate_review_comparison_for_closed_pull_request(
            conn,
            &record.id,
            metadata_change.closed_changed,
            page.observed_at,
        )?;

        if let Some(reviewers) = &item.reviewers {
            let replacement = PullRequestReviewerRepository::replace_for_pull_request(
                conn, &record.id, reviewers,
            )?;
            total_reviewers.removed += replacement.removed;
            total_reviewers.inserted += replacement.inserted;
        }

        if was_inserted {
            inserted += 1;
        } else {
            updated += 1;
        }
        total_reconciliation.advanced_drafts += reconciliation.advanced_drafts;
        total_reconciliation.staled_comments += reconciliation.staled_comments;
        total_reconciliation.head_changed |= reconciliation.head_changed;
    }

    let next_revision = page
        .expected_revision
        .checked_add(1)
        .ok_or_else(|| Error::Validation { reason: REVISION_OVERFLOW.to_string() })?;

    let (next_status, next_cursor, next_complete_at) = match page.next_cursor {
        Some(ref cursor) => {
            (PullRequestSyncStatus::Partial, Some(cursor.clone()), current.last_complete_at)
        }
        None => (PullRequestSyncStatus::Complete, None, Some(page.observed_at)),
    };

    if page.next_cursor.is_none() {
        recompute_gitlab_stack_membership(conn, &page.scope.provider_repository_id)?;
    }

    let new_state = PullRequestSyncState {
        provider_repository_id: page.scope.provider_repository_id.clone(),
        generation: page.generation,
        revision: next_revision,
        status: next_status,
        next_cursor,
        last_attempt_at: page.observed_at,
        last_page_at: Some(page.observed_at),
        last_complete_at: next_complete_at,
        failure: None,
    };
    let (failure_code, failure_status, failure_message) = failure_columns(&new_state.failure);

    diesel::update(sync_dsl::pull_request_sync_state.find(&page.scope.provider_repository_id))
        .set((
            sync_dsl::generation.eq(new_state.generation),
            sync_dsl::revision.eq(new_state.revision),
            sync_dsl::status.eq(new_state.status),
            sync_dsl::next_cursor.eq(&new_state.next_cursor),
            sync_dsl::last_attempt_at.eq(new_state.last_attempt_at),
            sync_dsl::last_page_at.eq(new_state.last_page_at),
            sync_dsl::last_complete_at.eq(new_state.last_complete_at),
            sync_dsl::failure.eq(new_state.failure.clone()),
            sync_dsl::failure_code.eq(failure_code),
            sync_dsl::failure_status.eq(failure_status),
            sync_dsl::failure_message.eq(failure_message),
            sync_dsl::fact_refresh_pending
                .eq(current.fact_refresh_pending && page.next_cursor.is_some()),
        ))
        .execute(conn)
        .map_err(|error| {
            map_backend_error(INGEST_PAGE_OPERATION, PULL_REQUEST_SYNC_STATE_TABLE, error)
        })?;

    Ok(PullRequestPageOutcome {
        inserted,
        updated,
        reconciliation: total_reconciliation,
        reviewer_replacement: total_reviewers,
        state: new_state,
    })
}

pub(crate) fn fail(
    conn: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
    generation: i64,
    expected_revision: i64,
    failure: PullRequestSyncFailure,
    failed_at: i64,
) -> Result<PullRequestSyncState> {
    use crate::sql::schema::pull_request_sync_state::dsl as sync_dsl;

    if failed_at < 0 {
        return Err(Error::Validation { reason: format!("{NEGATIVE_TIMESTAMP}: {failed_at}") });
    }
    if generation <= 0 {
        return Err(Error::Validation {
            reason: format!("{NON_POSITIVE_GENERATION}: {generation}"),
        });
    }
    if expected_revision < 0 {
        return Err(Error::Validation {
            reason: format!("{NEGATIVE_REVISION}: {expected_revision}"),
        });
    }

    verify_ownership(conn, FAIL_REFRESH_OPERATION, scope)?;

    let current: DbPullRequestSyncState = sync_dsl::pull_request_sync_state
        .filter(sync_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .select(DbPullRequestSyncState::as_select())
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(FAIL_REFRESH_OPERATION, PULL_REQUEST_SYNC_STATE_TABLE, error)
        })?
        .ok_or_else(|| Error::Validation { reason: SYNC_NOT_BEGUN.to_string() })?;

    if current.generation != generation {
        return Err(Error::Validation {
            reason: format!(
                "{GENERATION_MISMATCH}: current {}, expected {}",
                current.generation, generation
            ),
        });
    }

    if current.revision != expected_revision {
        return Err(Error::Validation {
            reason: format!(
                "{REVISION_MISMATCH}: current {}, expected {}",
                current.revision, expected_revision
            ),
        });
    }

    if current.status != PullRequestSyncStatus::Partial {
        return Err(Error::Validation {
            reason: format!("{INVALID_STATUS_FOR_OPERATION}: {}", current.status.as_str()),
        });
    }

    let new_state = PullRequestSyncState {
        provider_repository_id: scope.provider_repository_id.clone(),
        generation: current.generation,
        revision: current.revision,
        status: PullRequestSyncStatus::Failed,
        next_cursor: current.next_cursor,
        last_attempt_at: failed_at,
        last_page_at: current.last_page_at,
        last_complete_at: current.last_complete_at,
        failure: Some(failure),
    };
    let (failure_code, failure_status, failure_message) = failure_columns(&new_state.failure);

    diesel::update(sync_dsl::pull_request_sync_state.find(&scope.provider_repository_id))
        .set((
            sync_dsl::status.eq(new_state.status),
            sync_dsl::last_attempt_at.eq(new_state.last_attempt_at),
            sync_dsl::failure.eq(new_state.failure.clone()),
            sync_dsl::failure_code.eq(failure_code),
            sync_dsl::failure_status.eq(failure_status),
            sync_dsl::failure_message.eq(failure_message),
        ))
        .execute(conn)
        .map_err(|error| {
            map_backend_error(FAIL_REFRESH_OPERATION, PULL_REQUEST_SYNC_STATE_TABLE, error)
        })?;

    Ok(new_state)
}

pub(crate) fn find_state(
    conn: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
) -> Result<Option<PullRequestSyncState>> {
    use crate::sql::schema::pull_request_sync_state::dsl as sync_dsl;

    verify_ownership(conn, FIND_SYNC_STATE_OPERATION, scope)?;

    let state: Option<DbPullRequestSyncState> = sync_dsl::pull_request_sync_state
        .filter(sync_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .select(DbPullRequestSyncState::as_select())
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(FIND_SYNC_STATE_OPERATION, PULL_REQUEST_SYNC_STATE_TABLE, error)
        })?;

    state.map(DbPullRequestSyncState::into_record).transpose()
}
