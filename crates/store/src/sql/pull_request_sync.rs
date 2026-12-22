// see NGG-226
use std::collections::HashSet;

use shared_errors::{Error, Result};

use crate::durable_engine::DurableEngine;
use crate::engine::{PULL_REQUEST_SYNC_STATES, RecordKey, Snapshot, WriteSet};
use crate::sql::db_models::StoredPullRequestSyncState;
use crate::sql::error::bounded_value;
use crate::sql::limits::MAX_PULL_REQUEST_PAGE_SIZE;
use crate::sql::records::{
    MAX_TEXT_FIELD_BYTES, PullRequestRecord, PullRequestReviewer, validate_reviewers,
    validate_rich_pr_fields, validate_text_field,
};
use crate::sql::repositories::provider_repository;
use crate::sql::repositories::pull_request::{
    self, HeadReconciliation, StagedPullRequests, stage_page_metadata,
    stage_recompute_stack_membership,
};
use crate::sql::repositories::pull_request_reviewer::{self, ReviewerReplacement};
use crate::sql::repositories::review_analysis::stage_review_effects;
use crate::sql::types::{
    CommitOid, PullRequestReviewDecision, PullRequestState, PullRequestSyncFailure,
    PullRequestSyncStatus, RecordId,
};

const INVALIDATED_SYNC_TIMESTAMP: i64 = 0;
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
const INVALID_STATUS_FOR_OPERATION: &str = "sync state status does not permit this operation";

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
    pub display: shared_types::PullRequestDisplay,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
        crate::sql::records::serialize_pull_request_display(&self.display)?;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReviewAnalysisEffect {
    pub pull_request_id: RecordId,
    pub inserted: bool,
    pub invalidates_comparison: bool,
}

fn sync_key(provider_repository_id: &RecordId) -> RecordKey {
    RecordKey::new().text(provider_repository_id.as_str())
}

pub(crate) fn find_stored_state(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Option<StoredPullRequestSyncState>> {
    Ok(snapshot
        .get(&PULL_REQUEST_SYNC_STATES, &sync_key(provider_repository_id))?
        .map(|record| record.value))
}

fn stage_state(
    writes: &mut WriteSet,
    state: &PullRequestSyncState,
    fact_refresh_pending: bool,
) -> Result<()> {
    writes.put(
        &PULL_REQUEST_SYNC_STATES,
        &sync_key(&state.provider_repository_id),
        &StoredPullRequestSyncState { record: state.clone(), fact_refresh_pending },
    )?;
    Ok(())
}

pub(crate) fn verify_ownership(snapshot: &Snapshot, scope: &PullRequestSyncScope) -> Result<()> {
    match provider_repository::find(snapshot, &scope.provider_repository_id)? {
        Some(repository) if repository.provider_account_id == scope.provider_account_id => Ok(()),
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

fn fenced_state(
    snapshot: &Snapshot,
    scope: &PullRequestSyncScope,
    generation: i64,
    expected_revision: i64,
) -> Result<StoredPullRequestSyncState> {
    verify_ownership(snapshot, scope)?;
    let current = find_stored_state(snapshot, &scope.provider_repository_id)?
        .ok_or_else(|| Error::Validation { reason: SYNC_NOT_BEGUN.to_owned() })?;
    if current.record.generation != generation {
        return Err(Error::PullRequestSyncSuperseded {
            current: current.record.generation,
            expected: generation,
        });
    }
    if current.record.revision != expected_revision {
        return Err(Error::PullRequestSyncRevisionFenced {
            current: current.record.revision,
            expected: expected_revision,
        });
    }
    if current.record.status != PullRequestSyncStatus::Partial {
        return Err(Error::Validation {
            reason: format!("{INVALID_STATUS_FOR_OPERATION}: {}", current.record.status.as_str()),
        });
    }
    Ok(current)
}

pub(crate) fn begin(
    engine: &DurableEngine,
    scope: &PullRequestSyncScope,
    started_at: i64,
    full_refresh: bool,
) -> Result<PullRequestSyncState> {
    if started_at < 0 {
        return Err(Error::Validation { reason: format!("{NEGATIVE_TIMESTAMP}: {started_at}") });
    }
    engine.commit_optimistic(|snapshot| {
        verify_ownership(snapshot, scope)?;
        let existing = find_stored_state(snapshot, &scope.provider_repository_id)?;
        let (generation, next_cursor, last_page_at, last_complete_at) = match existing.as_ref() {
            Some(current) => {
                let recorded = &current.record;
                let next_generation = recorded
                    .generation
                    .checked_add(1)
                    .ok_or_else(|| Error::Validation { reason: GENERATION_OVERFLOW.to_owned() })?;
                let cursor = if full_refresh || current.fact_refresh_pending {
                    None
                } else {
                    match recorded.status {
                        PullRequestSyncStatus::Partial => recorded.next_cursor.clone(),
                        PullRequestSyncStatus::Failed => match recorded.failure.as_ref() {
                            Some(failure) if failure.is_resumable() => recorded.next_cursor.clone(),
                            Some(_) | None => None,
                        },
                        PullRequestSyncStatus::Complete => None,
                    }
                };
                (next_generation, cursor, recorded.last_page_at, recorded.last_complete_at)
            }
            None => (1, None, None, None),
        };
        let state = PullRequestSyncState {
            provider_repository_id: scope.provider_repository_id.clone(),
            generation,
            revision: 0,
            status: PullRequestSyncStatus::Partial,
            next_cursor,
            last_attempt_at: started_at,
            last_page_at,
            last_complete_at,
            failure: None,
        };
        let mut writes = WriteSet::new();
        stage_state(
            &mut writes,
            &state,
            full_refresh || existing.is_some_and(|row| row.fact_refresh_pending),
        )?;
        Ok((writes, state))
    })
}

struct StagedPage {
    inserted: usize,
    updated: usize,
    head_changed: bool,
    advanced_drafts: usize,
    staled_comments: usize,
    reviewer_replacement: ReviewerReplacement,
    effects: Vec<ReviewAnalysisEffect>,
}

fn stage_page(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    page: &PullRequestPage,
) -> Result<StagedPage> {
    fenced_state(snapshot, &page.scope, page.generation, page.expected_revision)?;
    let mut reviewer_replacements = Vec::new();
    let mut staged = StagedPage {
        inserted: 0,
        updated: 0,
        head_changed: false,
        advanced_drafts: 0,
        staled_comments: 0,
        reviewer_replacement: ReviewerReplacement { removed: 0, inserted: 0 },
        effects: Vec::with_capacity(page.items.len()),
    };
    for item in &page.items {
        let previous = pull_request::find_stored_by_remote_id(
            snapshot,
            &page.scope.provider_repository_id,
            &item.remote_pull_request_id,
        )?;
        let id = match previous.as_ref() {
            Some(row) => row.id.clone(),
            None => RecordId::generate()?,
        };
        let record = PullRequestRecord {
            id,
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
            display: item.display.clone(),
        };
        let change = stage_page_metadata(snapshot, writes, revisions, &record, previous)?;
        staged.effects.push(ReviewAnalysisEffect {
            pull_request_id: record.id.clone(),
            inserted: change.inserted,
            invalidates_comparison: change.head_changed || change.base_changed,
        });
        if let Some(reviewers) = &item.reviewers {
            reviewer_replacements.push((record.id.clone(), reviewers.as_slice()));
        }
        if change.inserted {
            staged.inserted += 1;
        } else {
            staged.updated += 1;
        }
        staged.head_changed |= change.head_changed;
        staged.advanced_drafts += change.drafts.advanced_drafts;
        staged.staled_comments += change.drafts.staled_comments;
    }
    staged.reviewer_replacement =
        pull_request_reviewer::stage_replace_for_page(snapshot, writes, &reviewer_replacements)?;
    Ok(staged)
}

fn stage_page_completion(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    page: &PullRequestPage,
) -> Result<PullRequestSyncState> {
    let current = fenced_state(snapshot, &page.scope, page.generation, page.expected_revision)?;
    let next_revision = page
        .expected_revision
        .checked_add(1)
        .ok_or_else(|| Error::Validation { reason: REVISION_OVERFLOW.to_owned() })?;
    let (status, next_cursor, last_complete_at) = match page.next_cursor {
        Some(ref cursor) => {
            (PullRequestSyncStatus::Partial, Some(cursor.clone()), current.record.last_complete_at)
        }
        None => (PullRequestSyncStatus::Complete, None, Some(page.observed_at)),
    };
    if !page.items.is_empty() {
        stage_recompute_stack_membership(
            snapshot,
            writes,
            revisions,
            &page.scope.provider_repository_id,
        )?;
    }
    let state = PullRequestSyncState {
        provider_repository_id: page.scope.provider_repository_id.clone(),
        generation: page.generation,
        revision: next_revision,
        status,
        next_cursor,
        last_attempt_at: page.observed_at,
        last_page_at: Some(page.observed_at),
        last_complete_at,
        failure: None,
    };
    stage_state(writes, &state, current.fact_refresh_pending && page.next_cursor.is_some())?;
    Ok(state)
}

pub(crate) fn ingest_page(
    engine: &DurableEngine,
    page: &PullRequestPage,
) -> Result<PullRequestPageOutcome> {
    page.validated()?;
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let mut revisions = StagedPullRequests::new();
        let staged = stage_page(snapshot, &mut writes, &mut revisions, page)?;
        let state = stage_page_completion(snapshot, &mut writes, &mut revisions, page)?;
        stage_review_effects(snapshot, &mut writes, &staged.effects, page.observed_at)?;
        let outcome = PullRequestPageOutcome {
            inserted: staged.inserted,
            updated: staged.updated,
            reconciliation: HeadReconciliation {
                advanced_drafts: staged.advanced_drafts,
                staled_comments: staged.staled_comments,
                head_changed: staged.head_changed,
            },
            reviewer_replacement: staged.reviewer_replacement,
            state,
        };
        Ok((writes, outcome))
    })
}

pub(crate) fn fail(
    engine: &DurableEngine,
    scope: &PullRequestSyncScope,
    generation: i64,
    expected_revision: i64,
    failure: PullRequestSyncFailure,
    failed_at: i64,
) -> Result<PullRequestSyncState> {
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
    engine.commit_optimistic(|snapshot| {
        let current = fenced_state(snapshot, scope, generation, expected_revision)?;
        let state = PullRequestSyncState {
            status: PullRequestSyncStatus::Failed,
            last_attempt_at: failed_at,
            failure: Some(failure.clone()),
            ..current.record
        };
        let mut writes = WriteSet::new();
        stage_state(&mut writes, &state, current.fact_refresh_pending && state.revision > 0)?;
        Ok((writes, state))
    })
}

pub(crate) fn stage_revision_advance(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    provider_repository_id: &RecordId,
) -> Result<()> {
    if let Some(current) = find_stored_state(snapshot, provider_repository_id)? {
        let revision = current
            .record
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::Validation { reason: REVISION_OVERFLOW.to_owned() })?;
        let state = PullRequestSyncState { revision, ..current.record };
        stage_state(writes, &state, current.fact_refresh_pending)?;
    }
    Ok(())
}

pub(crate) fn find_state(
    snapshot: &Snapshot,
    scope: &PullRequestSyncScope,
) -> Result<Option<PullRequestSyncState>> {
    verify_ownership(snapshot, scope)?;
    Ok(find_stored_state(snapshot, &scope.provider_repository_id)?.map(|stored| stored.record))
}

pub(crate) fn invalidate_lists(engine: &DurableEngine) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        for (_, entry) in snapshot.scan_prefix(&PULL_REQUEST_SYNC_STATES, &RecordKey::new())? {
            let mut current = entry.value;
            if current.record.status == PullRequestSyncStatus::Complete {
                current.record.last_complete_at = Some(INVALIDATED_SYNC_TIMESTAMP);
                stage_state(&mut writes, &current.record, current.fact_refresh_pending)?;
            }
        }
        Ok((writes, ()))
    })
}
