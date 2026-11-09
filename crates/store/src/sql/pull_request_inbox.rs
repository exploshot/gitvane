// see NGG-329
use std::collections::{BTreeMap, BTreeSet, HashSet};

use diesel::dsl::count;
use diesel::prelude::*;
use diesel::sql_types::{Integer, Nullable, Text};
use shared_errors::{Error, Result};
use shared_types::{MIN_PR_INBOX_LIST_LIMIT, PR_INBOX_LIST_LIMIT, PrInboxBucket, PrInboxFilter};

use crate::sql::db_models::{
    DbNewPullRequestInboxEntry, DbPullRequest, DbPullRequestInboxState, failure_columns,
    failure_from_columns,
};
use crate::sql::error::{
    SqlTransactionError, bounded_value, immediate_transaction, map_backend_error,
    unwrap_transaction,
};
use crate::sql::limits::{MAX_PR_INBOX_ACCOUNTS, MAX_PULL_REQUEST_PAGE_SIZE};
use crate::sql::pull_request_cache::register_account_repository;
use crate::sql::pull_request_sync::PullRequestObservation;
use crate::sql::records::{MAX_TEXT_FIELD_BYTES, PullRequestRecord, validate_text_field};
use crate::sql::repositories::pr_query::{FilterPredicate, StackBranchIndex, translate};
use crate::sql::repositories::pull_request::PullRequestRepository;
use crate::sql::repositories::pull_request_reviewer::PullRequestReviewerRepository;
use crate::sql::repositories::review_analysis;
use crate::sql::schema::provider_account::dsl as account_dsl;
use crate::sql::schema::provider_repository::dsl as repository_dsl;
use crate::sql::schema::pull_request::dsl as pull_request_dsl;
use crate::sql::schema::pull_request_inbox_entry::dsl as entry_dsl;
use crate::sql::schema::pull_request_inbox_state::dsl as state_dsl;
use crate::sql::tables::{
    PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_INBOX_ENTRY_TABLE,
    PULL_REQUEST_INBOX_STATE_TABLE, PULL_REQUEST_TABLE,
};
use crate::sql::types::{
    ProviderHost, PullRequestInboxBucket, PullRequestInboxStatus, PullRequestState,
    PullRequestSyncFailure, RecordId, StoredProviderKind,
};

pub const BEGIN_INBOX_SWEEP_OPERATION: &str = "pull_request_inbox_begin_sweep";
pub const APPLY_INBOX_PAGE_OPERATION: &str = "pull_request_inbox_apply_page";
pub const FINISH_INBOX_SWEEP_OPERATION: &str = "pull_request_inbox_finish_sweep";
pub const LIST_INBOX_OPERATION: &str = "pull_request_inbox_list";
pub const FIRST_INBOX_SWEEP_GENERATION: i64 = 1;

const NEGATIVE_TIMESTAMP: &str = "inbox timestamp must not be negative";
const NON_POSITIVE_GENERATION: &str = "inbox sweep generation must be positive";
const GENERATION_OVERFLOW: &str = "inbox sweep generation counter overflow";
const PAGE_SIZE_EXCEEDED: &str = "inbox page size exceeds limit";
const DUPLICATE_IN_PAGE: &str = "duplicate pull request natural key in inbox page";
const SWEEP_NOT_BEGUN: &str = "inbox sweep was not begun";
const GENERATION_MISMATCH: &str = "inbox sweep generation fence mismatch";
const SWEEP_NOT_PARTIAL: &str = "inbox sweep is no longer accepting pages";
const LIMIT_OUT_OF_RANGE: &str = "inbox list limit is out of range";
const TOO_MANY_ACCOUNTS: &str = "inbox account scope exceeds limit";
const ENTRY_MISSING: &str = "inbox row has no membership entry for its account";
const ACCOUNT_MISSING: &str = "inbox row has no provider account";
const COUNT_UNREPRESENTABLE: &str = "inbox count is unrepresentable as u32";
const LIMIT_UNREPRESENTABLE: &str = "inbox list limit is unrepresentable as usize";
diesel::define_sql_function! {
    fn lower(value: Text) -> Text;
}

diesel::define_sql_function! {
    fn json_array(
        provider_kind: Nullable<Text>,
        host: Nullable<Text>,
        remote_repository_id: Text,
        full_path: Text,
        number: Integer,
    ) -> Text;
}

impl From<PrInboxBucket> for PullRequestInboxBucket {
    fn from(bucket: PrInboxBucket) -> Self {
        match bucket {
            PrInboxBucket::Authored => Self::Authored,
            PrInboxBucket::ReviewRequested => Self::ReviewRequested,
        }
    }
}

impl From<PullRequestInboxBucket> for PrInboxBucket {
    fn from(bucket: PullRequestInboxBucket) -> Self {
        match bucket {
            PullRequestInboxBucket::Authored => Self::Authored,
            PullRequestInboxBucket::ReviewRequested => Self::ReviewRequested,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInboxSweep {
    pub provider_account_id: RecordId,
    pub bucket: PullRequestInboxBucket,
    pub generation: i64,
    pub previous_status: Option<PullRequestInboxStatus>,
    pub previous_failure: Option<PullRequestSyncFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInboxObservation {
    pub repository_remote_id: String,
    pub repository_full_path: String,
    pub is_draft: bool,
    pub pull_request: PullRequestObservation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInboxPageOutcome {
    pub applied: usize,
    pub skipped_stale: usize,
    pub skipped_path_conflict: usize,
    pub changed_remote_ids: Vec<String>,
}

enum ItemDisposition {
    Applied(RecordId, bool),
    SkippedStale(bool),
    SkippedPathConflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestInboxSweepOutcome {
    Complete,
    Truncated,
    Failed(PullRequestSyncFailure),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PullRequestInboxState {
    pub provider_account_id: RecordId,
    pub bucket: PullRequestInboxBucket,
    pub sweep_generation: i64,
    pub status: PullRequestInboxStatus,
    pub failure: Option<PullRequestSyncFailure>,
    pub last_attempt_at: i64,
    pub last_complete_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInboxSweepFinish {
    pub state: PullRequestInboxState,
    pub evicted: usize,
    pub changed_remote_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInboxRow {
    pub provider_account_id: RecordId,
    pub provider_kind: StoredProviderKind,
    pub provider_host: ProviderHost,
    pub bucket: PullRequestInboxBucket,
    pub is_draft: bool,
    pub repository_remote_id: String,
    pub repository_full_path: String,
    pub pull_request: PullRequestRecord,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInboxListing {
    pub rows: Vec<PullRequestInboxRow>,
    pub authored_count: u32,
    pub review_requested_count: u32,
    pub all_count: u32,
    pub truncated: bool,
    pub states: Vec<PullRequestInboxState>,
}

impl PullRequestInboxObservation {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.repository_remote_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.repository_full_path, MAX_TEXT_FIELD_BYTES)?;
        self.pull_request.validated()
    }
}

impl DbPullRequestInboxState {
    fn into_record(self) -> Result<PullRequestInboxState> {
        let failure = failure_from_columns(
            self.failure,
            self.failure_code,
            self.failure_status,
            self.failure_message,
        )?;
        Ok(PullRequestInboxState {
            provider_account_id: self.provider_account_id,
            bucket: self.bucket,
            sweep_generation: self.sweep_generation,
            status: self.status,
            failure,
            last_attempt_at: self.last_attempt_at,
            last_complete_at: self.last_complete_at,
        })
    }

    fn from_record(state: &PullRequestInboxState) -> Self {
        let (failure_code, failure_status, failure_message) = failure_columns(&state.failure);
        Self {
            provider_account_id: state.provider_account_id.clone(),
            bucket: state.bucket,
            sweep_generation: state.sweep_generation,
            status: state.status,
            failure: state.failure.clone(),
            failure_code,
            failure_status,
            failure_message,
            last_attempt_at: state.last_attempt_at,
            last_complete_at: state.last_complete_at,
        }
    }
}

pub fn begin_pull_request_inbox_sweep(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
    bucket: PullRequestInboxBucket,
    started_at: i64,
) -> Result<PullRequestInboxSweep> {
    require_non_negative(started_at)?;
    unwrap_transaction(
        BEGIN_INBOX_SWEEP_OPERATION,
        PULL_REQUEST_INBOX_STATE_TABLE,
        connection.transaction::<PullRequestInboxSweep, SqlTransactionError, _>(|conn| {
            let sweep = begin_sweep(conn, provider_account_id, bucket, started_at)?;
            Ok(sweep)
        }),
    )
}

pub fn apply_pull_request_inbox_page(
    connection: &mut SqliteConnection,
    sweep: &PullRequestInboxSweep,
    items: &[PullRequestInboxObservation],
    observed_at: i64,
) -> Result<PullRequestInboxPageOutcome> {
    require_non_negative(observed_at)?;
    require_positive_generation(sweep.generation)?;
    validate_page(items)?;
    unwrap_transaction(
        APPLY_INBOX_PAGE_OPERATION,
        PULL_REQUEST_INBOX_ENTRY_TABLE,
        immediate_transaction::<PullRequestInboxPageOutcome, SqlTransactionError, _>(
            connection,
            |conn| {
                fence(conn, APPLY_INBOX_PAGE_OPERATION, sweep)?;
                let mut outcome = PullRequestInboxPageOutcome {
                    applied: 0,
                    skipped_stale: 0,
                    skipped_path_conflict: 0,
                    changed_remote_ids: Vec::new(),
                };
                let mut changed_repositories = BTreeSet::new();
                let mut changed_remote_ids = BTreeSet::new();
                for item in items {
                    match apply_item(conn, sweep, item, observed_at)? {
                        ItemDisposition::Applied(repository_id, changed) => {
                            outcome.applied += 1;
                            changed_repositories.insert(repository_id);
                            if changed {
                                changed_remote_ids.insert(item.repository_remote_id.clone());
                            }
                        }
                        ItemDisposition::SkippedStale(changed) => {
                            outcome.skipped_stale += 1;
                            if changed {
                                changed_remote_ids.insert(item.repository_remote_id.clone());
                            }
                        }
                        ItemDisposition::SkippedPathConflict => outcome.skipped_path_conflict += 1,
                    }
                }
                for repository_id in changed_repositories {
                    PullRequestRepository::recompute_stack_membership(conn, &repository_id)?;
                }
                outcome.changed_remote_ids = changed_remote_ids.into_iter().collect();
                Ok(outcome)
            },
        ),
    )
}

pub fn finish_pull_request_inbox_sweep(
    connection: &mut SqliteConnection,
    sweep: &PullRequestInboxSweep,
    outcome: PullRequestInboxSweepOutcome,
    finished_at: i64,
) -> Result<PullRequestInboxSweepFinish> {
    require_non_negative(finished_at)?;
    require_positive_generation(sweep.generation)?;
    unwrap_transaction(
        FINISH_INBOX_SWEEP_OPERATION,
        PULL_REQUEST_INBOX_STATE_TABLE,
        connection.transaction::<PullRequestInboxSweepFinish, SqlTransactionError, _>(|conn| {
            let finished = finish_sweep(conn, sweep, outcome, finished_at)?;
            Ok(finished)
        }),
    )
}

pub fn list_pull_request_inbox(
    connection: &mut SqliteConnection,
    provider_account_ids: &[RecordId],
    bucket: PullRequestInboxBucket,
    filter: &PrInboxFilter,
    limit: u32,
    stacks: &StackBranchIndex,
) -> Result<PullRequestInboxListing> {
    if !(MIN_PR_INBOX_LIST_LIMIT..=PR_INBOX_LIST_LIMIT).contains(&limit) {
        return Err(Error::Validation { reason: format!("{LIMIT_OUT_OF_RANGE}: {limit}") });
    }
    let accounts: Vec<String> = provider_account_ids
        .iter()
        .map(|account| account.as_str().to_string())
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect();
    if accounts.len() > MAX_PR_INBOX_ACCOUNTS {
        return Err(Error::Validation {
            reason: format!(
                "{TOO_MANY_ACCOUNTS}: {} exceeds {MAX_PR_INBOX_ACCOUNTS}",
                accounts.len()
            ),
        });
    }
    if let Some(query) = &filter.query {
        query.validated()?;
    }
    if accounts.is_empty() {
        return Ok(PullRequestInboxListing {
            rows: Vec::new(),
            authored_count: 0,
            review_requested_count: 0,
            all_count: 0,
            truncated: false,
            states: Vec::new(),
        });
    }
    unwrap_transaction(
        LIST_INBOX_OPERATION,
        PULL_REQUEST_INBOX_ENTRY_TABLE,
        connection.transaction::<PullRequestInboxListing, SqlTransactionError, _>(|conn| {
            let listing = list_inbox(conn, &accounts, bucket, filter, limit, stacks)?;
            Ok(listing)
        }),
    )
}

fn require_non_negative(timestamp: i64) -> Result<()> {
    if timestamp < 0 {
        return Err(Error::Validation { reason: format!("{NEGATIVE_TIMESTAMP}: {timestamp}") });
    }
    Ok(())
}

fn require_positive_generation(generation: i64) -> Result<()> {
    if generation < FIRST_INBOX_SWEEP_GENERATION {
        return Err(Error::Validation {
            reason: format!("{NON_POSITIVE_GENERATION}: {generation}"),
        });
    }
    Ok(())
}

fn validate_page(items: &[PullRequestInboxObservation]) -> Result<()> {
    if items.len() > MAX_PULL_REQUEST_PAGE_SIZE {
        return Err(Error::Validation {
            reason: format!(
                "{PAGE_SIZE_EXCEEDED}: {} exceeds {MAX_PULL_REQUEST_PAGE_SIZE}",
                items.len()
            ),
        });
    }
    let mut seen = HashSet::with_capacity(items.len());
    for item in items {
        item.validated()?;
        let key =
            (item.repository_remote_id.as_str(), item.pull_request.remote_pull_request_id.as_str());
        if !seen.insert(key) {
            return Err(Error::Validation {
                reason: format!(
                    "{DUPLICATE_IN_PAGE}: {}",
                    bounded_value(&item.pull_request.remote_pull_request_id)
                ),
            });
        }
    }
    Ok(())
}

fn find_state(
    conn: &mut SqliteConnection,
    operation: &'static str,
    provider_account_id: &RecordId,
    bucket: PullRequestInboxBucket,
) -> Result<Option<DbPullRequestInboxState>> {
    state_dsl::pull_request_inbox_state
        .filter(state_dsl::provider_account_id.eq(provider_account_id))
        .filter(state_dsl::bucket.eq(bucket))
        .select(DbPullRequestInboxState::as_select())
        .first(conn)
        .optional()
        .map_err(|error| map_backend_error(operation, PULL_REQUEST_INBOX_STATE_TABLE, error))
}

fn write_state(
    conn: &mut SqliteConnection,
    operation: &'static str,
    state: &PullRequestInboxState,
) -> Result<()> {
    let (failure_code, failure_status, failure_message) = failure_columns(&state.failure);
    let updated = diesel::update(
        state_dsl::pull_request_inbox_state
            .filter(state_dsl::provider_account_id.eq(&state.provider_account_id))
            .filter(state_dsl::bucket.eq(state.bucket)),
    )
    .set((
        state_dsl::sweep_generation.eq(state.sweep_generation),
        state_dsl::status.eq(state.status),
        state_dsl::failure.eq(state.failure.clone()),
        state_dsl::failure_code.eq(failure_code),
        state_dsl::failure_status.eq(failure_status),
        state_dsl::failure_message.eq(failure_message),
        state_dsl::last_attempt_at.eq(state.last_attempt_at),
        state_dsl::last_complete_at.eq(state.last_complete_at),
    ))
    .execute(conn)
    .map_err(|error| map_backend_error(operation, PULL_REQUEST_INBOX_STATE_TABLE, error))?;
    if updated == 0 {
        diesel::insert_into(state_dsl::pull_request_inbox_state)
            .values(DbPullRequestInboxState::from_record(state))
            .execute(conn)
            .map_err(|error| map_backend_error(operation, PULL_REQUEST_INBOX_STATE_TABLE, error))?;
    }
    Ok(())
}

fn begin_sweep(
    conn: &mut SqliteConnection,
    provider_account_id: &RecordId,
    bucket: PullRequestInboxBucket,
    started_at: i64,
) -> Result<PullRequestInboxSweep> {
    let existing = find_state(conn, BEGIN_INBOX_SWEEP_OPERATION, provider_account_id, bucket)?;
    let (generation, last_complete_at, previous_status, previous_failure) = match existing {
        Some(current) => (
            current
                .sweep_generation
                .checked_add(1)
                .ok_or_else(|| Error::Validation { reason: GENERATION_OVERFLOW.to_string() })?,
            current.last_complete_at,
            Some(current.status),
            failure_from_columns(
                current.failure,
                current.failure_code,
                current.failure_status,
                current.failure_message,
            )?,
        ),
        None => (FIRST_INBOX_SWEEP_GENERATION, None, None, None),
    };
    let state = PullRequestInboxState {
        provider_account_id: provider_account_id.clone(),
        bucket,
        sweep_generation: generation,
        status: PullRequestInboxStatus::Partial,
        failure: None,
        last_attempt_at: started_at,
        last_complete_at,
    };
    write_state(conn, BEGIN_INBOX_SWEEP_OPERATION, &state)?;
    Ok(PullRequestInboxSweep {
        provider_account_id: provider_account_id.clone(),
        bucket,
        generation,
        previous_status,
        previous_failure,
    })
}

fn fence(
    conn: &mut SqliteConnection,
    operation: &'static str,
    sweep: &PullRequestInboxSweep,
) -> Result<DbPullRequestInboxState> {
    let current = find_state(conn, operation, &sweep.provider_account_id, sweep.bucket)?
        .ok_or_else(|| Error::Validation { reason: SWEEP_NOT_BEGUN.to_string() })?;
    if current.sweep_generation != sweep.generation {
        return Err(Error::Validation {
            reason: format!(
                "{GENERATION_MISMATCH}: current {}, expected {}",
                current.sweep_generation, sweep.generation
            ),
        });
    }
    if current.status != PullRequestInboxStatus::Partial {
        return Err(Error::Validation {
            reason: format!("{SWEEP_NOT_PARTIAL}: {}", current.status.as_str()),
        });
    }
    Ok(current)
}

fn path_owned_by_other_remote(
    conn: &mut SqliteConnection,
    provider_account_id: &RecordId,
    item: &PullRequestInboxObservation,
) -> std::result::Result<bool, SqlTransactionError> {
    let owners: i64 = repository_dsl::provider_repository
        .filter(repository_dsl::provider_account_id.eq(provider_account_id))
        .filter(lower(repository_dsl::full_path).eq(lower(&item.repository_full_path)))
        .filter(repository_dsl::remote_repository_id.ne(&item.repository_remote_id))
        .count()
        .get_result(conn)
        .map_err(|error| {
            map_backend_error(APPLY_INBOX_PAGE_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
        })?;
    Ok(owners > 0)
}

fn inbox_repository_id(
    conn: &mut SqliteConnection,
    provider_account_id: &RecordId,
    item: &PullRequestInboxObservation,
) -> std::result::Result<RecordId, SqlTransactionError> {
    let recorded_display_name: Option<String> = repository_dsl::provider_repository
        .filter(repository_dsl::provider_account_id.eq(provider_account_id))
        .filter(repository_dsl::remote_repository_id.eq(&item.repository_remote_id))
        .select(repository_dsl::display_name)
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(APPLY_INBOX_PAGE_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
        })?;
    let display_name = match recorded_display_name {
        Some(recorded) => recorded,
        None => item.repository_full_path.clone(),
    };
    let repository = register_account_repository(
        conn,
        provider_account_id,
        &item.repository_remote_id,
        &display_name,
        &item.repository_full_path,
    )?;
    Ok(repository.id)
}

fn is_not_older(recorded: Option<i64>, incoming: Option<i64>) -> bool {
    match (recorded, incoming) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(recorded_at), Some(incoming_at)) => incoming_at >= recorded_at,
    }
}

fn apply_item(
    conn: &mut SqliteConnection,
    sweep: &PullRequestInboxSweep,
    item: &PullRequestInboxObservation,
    observed_at: i64,
) -> std::result::Result<ItemDisposition, SqlTransactionError> {
    if path_owned_by_other_remote(conn, &sweep.provider_account_id, item)? {
        return Ok(ItemDisposition::SkippedPathConflict);
    }
    let repository_id = inbox_repository_id(conn, &sweep.provider_account_id, item)?;
    let observation = &item.pull_request;
    let stored: Option<DbPullRequest> = pull_request_dsl::pull_request
        .filter(pull_request_dsl::provider_repository_id.eq(&repository_id))
        .filter(pull_request_dsl::remote_pull_request_id.eq(&observation.remote_pull_request_id))
        .select(DbPullRequest::as_select())
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(APPLY_INBOX_PAGE_OPERATION, PULL_REQUEST_TABLE, error)
        })?;

    let (pull_request_id, fresh) = match &stored {
        Some(record) => (
            record.id.clone(),
            is_not_older(record.provider_updated_at, observation.provider_updated_at),
        ),
        None => (RecordId::generate()?, true),
    };

    let previous_reviewers = if fresh && stored.is_some() && observation.reviewers.is_some() {
        Some(PullRequestReviewerRepository::list_for_pull_request(conn, &pull_request_id)?)
    } else {
        None
    };
    let mut data_changed = stored.is_none() && fresh;
    if fresh {
        let record = PullRequestRecord {
            id: pull_request_id.clone(),
            provider_repository_id: repository_id.clone(),
            remote_pull_request_id: observation.remote_pull_request_id.clone(),
            number: observation.number,
            title: observation.title.clone(),
            state: observation.state,
            head_oid: observation.head_oid.clone(),
            fetched_at: observed_at,
            base_oid: observation.base_oid.clone(),
            author: observation.author.clone(),
            labels: observation.labels.clone(),
            review_decision: observation.review_decision,
            provider_updated_at: observation.provider_updated_at,
            facts: observation.facts.clone(),
            display: observation.display.clone(),
        };
        let metadata_change = PullRequestRepository::upsert_metadata(conn, &record, true)?;
        review_analysis::register_review_publication_for_pull_request(
            conn,
            &record.id,
            metadata_change.inserted,
        )?;
        let reconciliation =
            PullRequestRepository::reconcile_head(conn, &record.id, &record.head_oid, observed_at)?;
        review_analysis::invalidate_review_comparison_for_head_change(
            conn,
            &record.id,
            reconciliation.head_changed || metadata_change.base_changed,
            observed_at,
        )?;
        if let Some(reviewers) = &observation.reviewers {
            PullRequestReviewerRepository::replace_for_pull_request(conn, &record.id, reviewers)?;
        }
        if let Some(mut previous) = stored {
            let current: DbPullRequest = pull_request_dsl::pull_request
                .find(&pull_request_id)
                .select(DbPullRequest::as_select())
                .first(conn)
                .map_err(|error| {
                    map_backend_error(APPLY_INBOX_PAGE_OPERATION, PULL_REQUEST_TABLE, error)
                })?;
            previous.fetched_at = current.fetched_at;
            previous.facts_refreshed_at = current.facts_refreshed_at;
            previous.is_stacked = current.is_stacked;
            data_changed = previous != current;
        }
        if let Some(previous) = previous_reviewers {
            data_changed |= previous
                != PullRequestReviewerRepository::list_for_pull_request(conn, &pull_request_id)?;
        }
    }

    let membership_changed = record_entry(conn, sweep, &pull_request_id, item.is_draft, fresh)?;
    if fresh {
        Ok(ItemDisposition::Applied(repository_id, data_changed || membership_changed))
    } else {
        Ok(ItemDisposition::SkippedStale(membership_changed))
    }
}

fn record_entry(
    conn: &mut SqliteConnection,
    sweep: &PullRequestInboxSweep,
    pull_request_id: &RecordId,
    is_draft: bool,
    refresh_draft: bool,
) -> Result<bool> {
    let previous_draft: Option<bool> = entry_dsl::pull_request_inbox_entry
        .filter(entry_dsl::provider_account_id.eq(&sweep.provider_account_id))
        .filter(entry_dsl::bucket.eq(sweep.bucket))
        .filter(entry_dsl::pull_request_id.eq(pull_request_id))
        .select(entry_dsl::is_draft)
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(APPLY_INBOX_PAGE_OPERATION, PULL_REQUEST_INBOX_ENTRY_TABLE, error)
        })?;
    let changed = previous_draft.is_none_or(|draft| refresh_draft && draft != is_draft);
    let target = entry_dsl::pull_request_inbox_entry
        .filter(entry_dsl::provider_account_id.eq(&sweep.provider_account_id))
        .filter(entry_dsl::bucket.eq(sweep.bucket))
        .filter(entry_dsl::pull_request_id.eq(pull_request_id));
    let written: QueryResult<usize> = if refresh_draft {
        diesel::update(target)
            .set((
                entry_dsl::sweep_generation.eq(sweep.generation),
                entry_dsl::is_draft.eq(is_draft),
            ))
            .execute(conn)
    } else {
        diesel::update(target).set(entry_dsl::sweep_generation.eq(sweep.generation)).execute(conn)
    };
    let updated = written.map_err(|error| {
        map_backend_error(APPLY_INBOX_PAGE_OPERATION, PULL_REQUEST_INBOX_ENTRY_TABLE, error)
    })?;
    if updated == 0 {
        diesel::insert_into(entry_dsl::pull_request_inbox_entry)
            .values(DbNewPullRequestInboxEntry {
                provider_account_id: sweep.provider_account_id.clone(),
                bucket: sweep.bucket,
                pull_request_id: pull_request_id.clone(),
                is_draft,
                sweep_generation: sweep.generation,
            })
            .execute(conn)
            .map_err(|error| {
                map_backend_error(APPLY_INBOX_PAGE_OPERATION, PULL_REQUEST_INBOX_ENTRY_TABLE, error)
            })?;
    }
    Ok(changed)
}

fn finish_sweep(
    conn: &mut SqliteConnection,
    sweep: &PullRequestInboxSweep,
    outcome: PullRequestInboxSweepOutcome,
    finished_at: i64,
) -> Result<PullRequestInboxSweepFinish> {
    let current = fence(conn, FINISH_INBOX_SWEEP_OPERATION, sweep)?;
    let (status, failure, last_complete_at) = match &outcome {
        PullRequestInboxSweepOutcome::Complete => {
            (PullRequestInboxStatus::Complete, None, Some(finished_at))
        }
        PullRequestInboxSweepOutcome::Truncated => {
            (PullRequestInboxStatus::Truncated, None, current.last_complete_at)
        }
        PullRequestInboxSweepOutcome::Failed(reason) => {
            (PullRequestInboxStatus::Failed, Some(reason.clone()), current.last_complete_at)
        }
    };

    let stale_entries = entry_dsl::pull_request_inbox_entry
        .filter(entry_dsl::provider_account_id.eq(&sweep.provider_account_id))
        .filter(entry_dsl::bucket.eq(sweep.bucket))
        .filter(entry_dsl::sweep_generation.lt(sweep.generation));
    let changed_remote_ids = if matches!(&outcome, PullRequestInboxSweepOutcome::Complete) {
        pull_request_dsl::pull_request
            .inner_join(repository_dsl::provider_repository)
            .filter(crate::sql::repositories::provider_repository::active_provider_repository())
            .filter(
                pull_request_dsl::id
                    .eq_any(stale_entries.select(entry_dsl::pull_request_id).into_boxed()),
            )
            .select(repository_dsl::remote_repository_id)
            .distinct()
            .load(conn)
            .map_err(|error| {
                map_backend_error(FINISH_INBOX_SWEEP_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?
    } else {
        Vec::new()
    };
    let evicted = match outcome {
        PullRequestInboxSweepOutcome::Complete => diesel::delete(
            entry_dsl::pull_request_inbox_entry
                .filter(entry_dsl::provider_account_id.eq(&sweep.provider_account_id))
                .filter(entry_dsl::bucket.eq(sweep.bucket))
                .filter(entry_dsl::sweep_generation.lt(sweep.generation)),
        )
        .execute(conn)
        .map_err(|error| {
            map_backend_error(FINISH_INBOX_SWEEP_OPERATION, PULL_REQUEST_INBOX_ENTRY_TABLE, error)
        })?,
        PullRequestInboxSweepOutcome::Truncated | PullRequestInboxSweepOutcome::Failed(_) => 0,
    };

    let state = PullRequestInboxState {
        provider_account_id: sweep.provider_account_id.clone(),
        bucket: sweep.bucket,
        sweep_generation: sweep.generation,
        status,
        failure,
        last_attempt_at: finished_at,
        last_complete_at,
    };
    write_state(conn, FINISH_INBOX_SWEEP_OPERATION, &state)?;
    Ok(PullRequestInboxSweepFinish { state, evicted, changed_remote_ids })
}

fn inbox_predicate(
    accounts: &[String],
    bucket: Option<PullRequestInboxBucket>,
    filter: &PrInboxFilter,
    stacks: &StackBranchIndex,
) -> Result<FilterPredicate> {
    let buckets = match bucket {
        Some(bucket) => vec![bucket],
        None => vec![PullRequestInboxBucket::Authored, PullRequestInboxBucket::ReviewRequested],
    };
    let members = entry_dsl::pull_request_inbox_entry
        .filter(entry_dsl::provider_account_id.eq_any(accounts.to_vec()))
        .filter(entry_dsl::bucket.eq_any(buckets))
        .filter(entry_dsl::is_draft.eq(false).or(entry_dsl::is_draft.eq(filter.include_drafts)))
        .select(entry_dsl::pull_request_id);
    let scoped = pull_request_dsl::state
        .eq(PullRequestState::Open)
        .and(crate::sql::repositories::provider_repository::active_provider_repository())
        .and(repository_dsl::provider_account_id.eq_any(accounts.to_vec()))
        .and(pull_request_dsl::id.eq_any(members));
    match &filter.query {
        Some(query) => Ok(Box::new(translate(query, stacks)?.and(scoped))),
        None => Ok(Box::new(scoped)),
    }
}

type AccountIdentities = BTreeMap<RecordId, (StoredProviderKind, ProviderHost)>;

fn load_account_identities(
    conn: &mut SqliteConnection,
    accounts: &[String],
) -> Result<AccountIdentities> {
    let rows: Vec<(RecordId, StoredProviderKind, ProviderHost)> = account_dsl::provider_account
        .filter(account_dsl::id.eq_any(accounts.to_vec()))
        .select((account_dsl::id, account_dsl::provider_kind, account_dsl::host))
        .load(conn)
        .map_err(|error| map_backend_error(LIST_INBOX_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
    Ok(rows.into_iter().map(|(id, kind, host)| (id, (kind, host))).collect())
}

fn count_bucket_identities(
    conn: &mut SqliteConnection,
    accounts: &[String],
    bucket: Option<PullRequestInboxBucket>,
    filter: &PrInboxFilter,
    stacks: &StackBranchIndex,
) -> Result<u32> {
    let predicate = inbox_predicate(accounts, bucket, filter, stacks)?;
    let count: i64 = pull_request_dsl::pull_request
        .inner_join(repository_dsl::provider_repository)
        .filter(predicate)
        .select(
            count(json_array(
                account_dsl::provider_account
                    .filter(account_dsl::id.eq(repository_dsl::provider_account_id))
                    .select(account_dsl::provider_kind)
                    .single_value(),
                account_dsl::provider_account
                    .filter(account_dsl::id.eq(repository_dsl::provider_account_id))
                    .select(account_dsl::host)
                    .single_value(),
                repository_dsl::remote_repository_id,
                repository_dsl::full_path,
                pull_request_dsl::number,
            ))
            .aggregate_distinct(),
        )
        .first(conn)
        .map_err(|error| map_backend_error(LIST_INBOX_OPERATION, PULL_REQUEST_TABLE, error))?;
    u32::try_from(count)
        .map_err(|_| Error::Validation { reason: COUNT_UNREPRESENTABLE.to_string() })
}

fn list_inbox(
    conn: &mut SqliteConnection,
    accounts: &[String],
    bucket: PullRequestInboxBucket,
    filter: &PrInboxFilter,
    limit: u32,
    stacks: &StackBranchIndex,
) -> Result<PullRequestInboxListing> {
    let page = usize::try_from(limit)
        .map_err(|_| Error::Validation { reason: LIMIT_UNREPRESENTABLE.to_string() })?;
    let account_identities = load_account_identities(conn, accounts)?;
    let predicate = inbox_predicate(accounts, Some(bucket), filter, stacks)?;
    let mut matched: Vec<(DbPullRequest, RecordId, String, String)> =
        pull_request_dsl::pull_request
            .inner_join(repository_dsl::provider_repository)
            .filter(predicate)
            .select((
                DbPullRequest::as_select(),
                repository_dsl::provider_account_id,
                repository_dsl::remote_repository_id,
                repository_dsl::full_path,
            ))
            .order(pull_request_dsl::provider_updated_at.desc())
            .then_order_by(pull_request_dsl::id.desc())
            .limit(i64::from(limit) + 1)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_INBOX_OPERATION, PULL_REQUEST_TABLE, error))?;

    let truncated = matched.len() > page;
    if truncated {
        matched.truncate(page);
    }

    let pull_request_ids: Vec<String> =
        matched.iter().map(|(row, _, _, _)| row.id.as_str().to_string()).collect();
    let entries: Vec<(RecordId, RecordId, bool)> = entry_dsl::pull_request_inbox_entry
        .filter(entry_dsl::pull_request_id.eq_any(pull_request_ids))
        .filter(entry_dsl::bucket.eq(bucket))
        .filter(entry_dsl::provider_account_id.eq_any(accounts.to_vec()))
        .select((entry_dsl::pull_request_id, entry_dsl::provider_account_id, entry_dsl::is_draft))
        .load(conn)
        .map_err(|error| {
            map_backend_error(LIST_INBOX_OPERATION, PULL_REQUEST_INBOX_ENTRY_TABLE, error)
        })?;
    let drafts: BTreeMap<(RecordId, RecordId), bool> = entries
        .into_iter()
        .map(|(pull_request_id, account_id, is_draft)| ((pull_request_id, account_id), is_draft))
        .collect();

    let mut rows = Vec::with_capacity(matched.len());
    for (row, provider_account_id, repository_remote_id, repository_full_path) in matched {
        let (provider_kind, provider_host) =
            account_identities.get(&provider_account_id).ok_or_else(|| Error::Validation {
                reason: format!("{ACCOUNT_MISSING}: {provider_account_id}"),
            })?;
        let key = (row.id.clone(), provider_account_id.clone());
        let is_draft = *drafts
            .get(&key)
            .ok_or_else(|| Error::Validation { reason: format!("{ENTRY_MISSING}: {}", row.id) })?;
        rows.push(PullRequestInboxRow {
            provider_account_id,
            provider_kind: *provider_kind,
            provider_host: provider_host.clone(),
            bucket,
            is_draft,
            repository_remote_id,
            repository_full_path,
            pull_request: row.into_record()?,
        });
    }

    let authored_count = count_bucket_identities(
        conn,
        accounts,
        Some(PullRequestInboxBucket::Authored),
        filter,
        stacks,
    )?;
    let review_requested_count = count_bucket_identities(
        conn,
        accounts,
        Some(PullRequestInboxBucket::ReviewRequested),
        filter,
        stacks,
    )?;
    let all_count = count_bucket_identities(conn, accounts, None, filter, stacks)?;

    let states: Vec<DbPullRequestInboxState> = state_dsl::pull_request_inbox_state
        .filter(state_dsl::provider_account_id.eq_any(accounts.to_vec()))
        .select(DbPullRequestInboxState::as_select())
        .order(state_dsl::provider_account_id.asc())
        .then_order_by(state_dsl::bucket.asc())
        .load(conn)
        .map_err(|error| {
            map_backend_error(LIST_INBOX_OPERATION, PULL_REQUEST_INBOX_STATE_TABLE, error)
        })?;

    Ok(PullRequestInboxListing {
        rows,
        authored_count,
        review_requested_count,
        all_count,
        truncated,
        states: states
            .into_iter()
            .map(DbPullRequestInboxState::into_record)
            .collect::<Result<Vec<_>>>()?,
    })
}
