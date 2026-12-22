// see NGG-329
use std::collections::{BTreeMap, BTreeSet, HashSet};

use shared_errors::{Error, Result};
use shared_types::{
    MIN_PR_INBOX_LIST_LIMIT, PR_INBOX_LIST_LIMIT, PR_INBOX_STATE_SCOPES, PrInboxBucket,
    PrInboxFilter, PrInboxStateCounts, PrInboxStateScope, PrQueryState,
};

use crate::durable_engine::DurableEngine;
use crate::engine::{
    PULL_REQUEST_INBOX_ENTRIES, PULL_REQUEST_INBOX_STATES, RecordKey, Snapshot, WriteSet,
};
use crate::sql::db_models::{PullRequestFilterView, StoredPullRequestInboxEntry};
use crate::sql::error::bounded_value;
use crate::sql::filter::stored_pull_request_state;
use crate::sql::limits::{MAX_PR_INBOX_ACCOUNTS, MAX_PULL_REQUEST_PAGE_SIZE};
use crate::sql::pull_request_sync::{PullRequestObservation, ReviewAnalysisEffect};
use crate::sql::records::{
    MAX_TEXT_FIELD_BYTES, ProviderRepositoryRecord, PullRequestRecord, PullRequestReviewer,
    validate_text_field,
};
use crate::sql::repositories::pr_query::QueryEvaluator;
use crate::sql::repositories::pull_request::{
    self, StagedPullRequests, stage_page_metadata, stage_recompute_stack_membership,
};
use crate::sql::repositories::review_analysis::stage_review_effects;
use crate::sql::repositories::{provider_account, provider_repository, pull_request_reviewer};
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
const LIMIT_UNREPRESENTABLE: &str = "inbox list limit is unrepresentable as usize";
const RECENT_SCOPE_KEY_SUFFIX: &str = "/recent";
const BUCKETS: [PullRequestInboxBucket; 2] =
    [PullRequestInboxBucket::Authored, PullRequestInboxBucket::ReviewRequested];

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
    pub scope: PrInboxStateScope,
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
    pub authored_count: usize,
    pub review_requested_count: usize,
    pub all_count: usize,
    pub state_counts: PrInboxStateCounts,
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

fn scope_of(state: PullRequestState) -> PrInboxStateScope {
    match state {
        PullRequestState::Open => PrInboxStateScope::Open,
        PullRequestState::Merged | PullRequestState::Closed | PullRequestState::Locked => {
            PrInboxStateScope::Recent
        }
    }
}

fn state_key(
    provider_account_id: &RecordId,
    bucket: PullRequestInboxBucket,
    scope: PrInboxStateScope,
) -> RecordKey {
    let segment = match scope {
        PrInboxStateScope::Open => bucket.as_str().to_owned(),
        PrInboxStateScope::Recent => format!("{}{RECENT_SCOPE_KEY_SUFFIX}", bucket.as_str()),
    };
    RecordKey::new().text(provider_account_id.as_str()).text(&segment)
}

fn entry_key(
    provider_account_id: &RecordId,
    bucket: PullRequestInboxBucket,
    scope: PrInboxStateScope,
    pull_request_id: &RecordId,
) -> RecordKey {
    state_key(provider_account_id, bucket, scope).text(pull_request_id.as_str())
}

pub(crate) fn find_state(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
    bucket: PullRequestInboxBucket,
    scope: PrInboxStateScope,
) -> Result<Option<PullRequestInboxState>> {
    Ok(snapshot
        .get(&PULL_REQUEST_INBOX_STATES, &state_key(provider_account_id, bucket, scope))?
        .map(|record| record.value))
}

pub(crate) fn scope_states(
    snapshot: &Snapshot,
    provider_account_ids: &[RecordId],
    scope: PrInboxStateScope,
) -> Result<Vec<PullRequestInboxState>> {
    let mut states = Vec::new();
    for account in provider_account_ids {
        for bucket in BUCKETS {
            states.extend(find_state(snapshot, account, bucket, scope)?);
        }
    }
    Ok(states)
}

const SEVERITY_SETTLED: u8 = 0;
const SEVERITY_PARTIAL: u8 = 1;
const SEVERITY_FAILED: u8 = 2;

fn status_severity(status: PullRequestInboxStatus) -> u8 {
    match status {
        PullRequestInboxStatus::Complete | PullRequestInboxStatus::Truncated => SEVERITY_SETTLED,
        PullRequestInboxStatus::Partial => SEVERITY_PARTIAL,
        PullRequestInboxStatus::Failed => SEVERITY_FAILED,
    }
}

fn worse_state(
    open: Option<PullRequestInboxState>,
    recent: Option<PullRequestInboxState>,
) -> Option<PullRequestInboxState> {
    let Some(open) = open else {
        return recent;
    };
    let recent = match recent {
        Some(recent) => recent,
        None => PullRequestInboxState {
            status: PullRequestInboxStatus::Partial,
            failure: None,
            last_complete_at: None,
            ..open.clone()
        },
    };
    if status_severity(recent.status) > status_severity(open.status) {
        Some(recent)
    } else {
        Some(open)
    }
}

fn stage_state(
    writes: &mut WriteSet,
    state: &PullRequestInboxState,
    scope: PrInboxStateScope,
) -> Result<()> {
    writes.put(
        &PULL_REQUEST_INBOX_STATES,
        &state_key(&state.provider_account_id, state.bucket, scope),
        state,
    )?;
    Ok(())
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

fn fence(snapshot: &Snapshot, sweep: &PullRequestInboxSweep) -> Result<PullRequestInboxState> {
    let current = find_state(snapshot, &sweep.provider_account_id, sweep.bucket, sweep.scope)?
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

fn is_not_older(recorded: Option<i64>, incoming: Option<i64>) -> bool {
    match (recorded, incoming) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(recorded_at), Some(incoming_at)) => incoming_at >= recorded_at,
    }
}

pub(crate) fn begin_pull_request_inbox_sweep(
    engine: &DurableEngine,
    provider_account_id: &RecordId,
    bucket: PullRequestInboxBucket,
    scope: PrInboxStateScope,
    started_at: i64,
) -> Result<PullRequestInboxSweep> {
    require_non_negative(started_at)?;
    engine.commit_optimistic(|snapshot| {
        let existing = find_state(snapshot, provider_account_id, bucket, scope)?;
        let (generation, last_complete_at, previous_status, previous_failure) = match existing {
            Some(current) => (
                current
                    .sweep_generation
                    .checked_add(1)
                    .ok_or_else(|| Error::Validation { reason: GENERATION_OVERFLOW.to_string() })?,
                current.last_complete_at,
                Some(current.status),
                current.failure,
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
        let mut writes = WriteSet::new();
        stage_state(&mut writes, &state, scope)?;
        Ok((
            writes,
            PullRequestInboxSweep {
                provider_account_id: provider_account_id.clone(),
                bucket,
                scope,
                generation,
                previous_status,
                previous_failure,
            },
        ))
    })
}

struct StagedInboxPage {
    outcome: PullRequestInboxPageOutcome,
    changed_repositories: BTreeSet<RecordId>,
}

struct PageRepositories {
    by_remote_id: BTreeMap<String, RecordId>,
    claimed_paths: BTreeMap<String, String>,
}

fn path_owned_by_other_remote(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
    claims: &PageRepositories,
    item: &PullRequestInboxObservation,
) -> Result<bool> {
    if let Some(owner) = claims.claimed_paths.get(&item.repository_full_path.to_ascii_lowercase()) {
        return Ok(*owner != item.repository_remote_id);
    }
    Ok(provider_repository::find_by_account_and_full_path(
        snapshot,
        provider_account_id,
        &item.repository_full_path,
    )?
    .is_some_and(|owner| owner.remote_repository_id != item.repository_remote_id))
}

fn inbox_repository(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    provider_account_id: &RecordId,
    claims: &mut PageRepositories,
    item: &PullRequestInboxObservation,
) -> Result<RecordId> {
    if let Some(registered) = claims.by_remote_id.get(&item.repository_remote_id) {
        return Ok(registered.clone());
    }
    let display_name = match provider_repository::find_by_account_and_remote_repository_id(
        snapshot,
        provider_account_id,
        &item.repository_remote_id,
    )? {
        Some(recorded) => recorded.display_name,
        None => item.repository_full_path.clone(),
    };
    let repository: ProviderRepositoryRecord = provider_repository::stage_register(
        snapshot,
        writes,
        provider_account_id,
        &item.repository_remote_id,
        &display_name,
        &item.repository_full_path,
        None,
    )?;
    claims.by_remote_id.insert(item.repository_remote_id.clone(), repository.id.clone());
    claims
        .claimed_paths
        .insert(item.repository_full_path.to_ascii_lowercase(), item.repository_remote_id.clone());
    Ok(repository.id)
}

fn sorted_reviewers(reviewers: &[PullRequestReviewer]) -> Vec<PullRequestReviewer> {
    let mut sorted = reviewers.to_vec();
    sorted.sort_by_cached_key(|reviewer| (reviewer.kind.to_string(), reviewer.login.clone()));
    sorted
}

fn stage_page(
    snapshot: &Snapshot,
    sweep: &PullRequestInboxSweep,
    items: &[PullRequestInboxObservation],
    observed_at: i64,
) -> Result<(WriteSet, StagedInboxPage)> {
    fence(snapshot, sweep)?;
    let mut writes = WriteSet::new();
    let mut revisions = StagedPullRequests::new();
    let mut effects = Vec::with_capacity(items.len());
    let mut claims =
        PageRepositories { by_remote_id: BTreeMap::new(), claimed_paths: BTreeMap::new() };
    let mut staged = StagedInboxPage {
        outcome: PullRequestInboxPageOutcome {
            applied: 0,
            skipped_stale: 0,
            skipped_path_conflict: 0,
            changed_remote_ids: Vec::new(),
        },
        changed_repositories: BTreeSet::new(),
    };
    let mut changed_remote_ids = BTreeSet::new();
    for item in items {
        if path_owned_by_other_remote(snapshot, &sweep.provider_account_id, &claims, item)? {
            staged.outcome.skipped_path_conflict += 1;
            continue;
        }
        let repository_id =
            inbox_repository(snapshot, &mut writes, &sweep.provider_account_id, &mut claims, item)?;
        let observation = &item.pull_request;
        let stored = pull_request::find_stored_by_remote_id(
            snapshot,
            &repository_id,
            &observation.remote_pull_request_id,
        )?;
        let (pull_request_id, fresh) = match &stored {
            Some(record) => (
                record.id.clone(),
                is_not_older(record.provider_updated_at, observation.provider_updated_at),
            ),
            None => (RecordId::generate()?, true),
        };
        let mut data_changed = stored.is_none() && fresh;
        if fresh {
            let previous_reviewers = match (&stored, &observation.reviewers) {
                (Some(_), Some(_)) => {
                    Some(pull_request_reviewer::list_for_pull_request(snapshot, &pull_request_id)?)
                }
                _ => None,
            };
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
            let change =
                stage_page_metadata(snapshot, &mut writes, &mut revisions, &record, stored)?;
            effects.push(ReviewAnalysisEffect {
                pull_request_id: record.id.clone(),
                inserted: change.inserted,
                invalidates_comparison: change.head_changed || change.base_changed,
            });
            data_changed |= change.data_changed;
            if let Some(reviewers) = &observation.reviewers {
                pull_request_reviewer::stage_replace_for_pull_request(
                    snapshot,
                    &mut writes,
                    &record.id,
                    reviewers,
                )?;
                if let Some(previous) = previous_reviewers {
                    data_changed |= previous != sorted_reviewers(reviewers);
                }
            }
        }
        let previous_entry = snapshot.get(
            &PULL_REQUEST_INBOX_ENTRIES,
            &entry_key(&sweep.provider_account_id, sweep.bucket, sweep.scope, &pull_request_id),
        )?;
        let membership_changed = previous_entry
            .as_ref()
            .is_none_or(|entry| fresh && entry.value.is_draft != item.is_draft);
        let is_draft = match (&previous_entry, fresh) {
            (Some(entry), false) => entry.value.is_draft,
            _ => item.is_draft,
        };
        writes.put(
            &PULL_REQUEST_INBOX_ENTRIES,
            &entry_key(&sweep.provider_account_id, sweep.bucket, sweep.scope, &pull_request_id),
            &StoredPullRequestInboxEntry {
                pull_request_id: pull_request_id.clone(),
                is_draft,
                sweep_generation: sweep.generation,
            },
        )?;
        if fresh {
            staged.outcome.applied += 1;
            staged.changed_repositories.insert(repository_id);
            if data_changed || membership_changed {
                changed_remote_ids.insert(item.repository_remote_id.clone());
            }
        } else {
            staged.outcome.skipped_stale += 1;
            if membership_changed {
                changed_remote_ids.insert(item.repository_remote_id.clone());
            }
        }
    }
    staged.outcome.changed_remote_ids = changed_remote_ids.into_iter().collect();
    for repository_id in &staged.changed_repositories {
        stage_recompute_stack_membership(snapshot, &mut writes, &mut revisions, repository_id)?;
    }
    stage_review_effects(snapshot, &mut writes, &effects, observed_at)?;
    Ok((writes, staged))
}

pub(crate) fn apply_pull_request_inbox_page(
    engine: &DurableEngine,
    sweep: &PullRequestInboxSweep,
    items: &[PullRequestInboxObservation],
    observed_at: i64,
) -> Result<PullRequestInboxPageOutcome> {
    require_non_negative(observed_at)?;
    require_positive_generation(sweep.generation)?;
    validate_page(items)?;
    let staged =
        engine.commit_optimistic(|snapshot| stage_page(snapshot, sweep, items, observed_at))?;
    Ok(staged.outcome)
}

pub(crate) fn finish_pull_request_inbox_sweep(
    engine: &DurableEngine,
    sweep: &PullRequestInboxSweep,
    outcome: PullRequestInboxSweepOutcome,
    finished_at: i64,
) -> Result<PullRequestInboxSweepFinish> {
    require_non_negative(finished_at)?;
    require_positive_generation(sweep.generation)?;
    engine.commit_optimistic(|snapshot| {
        let current = fence(snapshot, sweep)?;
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
        let mut writes = WriteSet::new();
        let mut changed_remote_ids = BTreeSet::new();
        let mut evicted = 0;
        if matches!(&outcome, PullRequestInboxSweepOutcome::Complete) {
            let prefix = state_key(&sweep.provider_account_id, sweep.bucket, sweep.scope);
            for (key, entry) in snapshot.scan_prefix(&PULL_REQUEST_INBOX_ENTRIES, &prefix)? {
                if entry.value.sweep_generation >= sweep.generation {
                    continue;
                }
                if let Some(stored) =
                    pull_request::find_view(snapshot, &entry.value.pull_request_id)?
                    && let Some(repository) =
                        provider_repository::find(snapshot, &stored.provider_repository_id)?
                {
                    changed_remote_ids.insert(repository.remote_repository_id);
                }
                writes.delete(&PULL_REQUEST_INBOX_ENTRIES, &key)?;
                evicted += 1;
            }
        }
        let state = PullRequestInboxState {
            provider_account_id: sweep.provider_account_id.clone(),
            bucket: sweep.bucket,
            sweep_generation: sweep.generation,
            status,
            failure,
            last_attempt_at: finished_at,
            last_complete_at,
        };
        stage_state(&mut writes, &state, sweep.scope)?;
        Ok((
            writes,
            PullRequestInboxSweepFinish {
                state,
                evicted,
                changed_remote_ids: changed_remote_ids.into_iter().collect(),
            },
        ))
    })
}

pub(crate) fn draft_states(snapshot: &Snapshot) -> Result<BTreeMap<RecordId, bool>> {
    Ok(snapshot
        .scan_prefix(&PULL_REQUEST_INBOX_ENTRIES, &RecordKey::new())?
        .into_iter()
        .map(|(_, entry)| (entry.value.pull_request_id, entry.value.is_draft))
        .collect())
}

struct InboxMatch {
    stored: PullRequestFilterView,
    repository: ProviderRepositoryRecord,
    buckets: BTreeSet<PullRequestInboxBucket>,
    scope: PrInboxStateScope,
}

fn matching_members(
    snapshot: &Snapshot,
    evaluator: &QueryEvaluator<'_>,
    accounts: &BTreeSet<RecordId>,
    filter: &PrInboxFilter,
) -> Result<Vec<InboxMatch>> {
    let mut memberships: BTreeMap<RecordId, BTreeSet<(PullRequestInboxBucket, PrInboxStateScope)>> =
        BTreeMap::new();
    for account in accounts {
        for bucket in BUCKETS {
            for scope in PR_INBOX_STATE_SCOPES {
                for (_, entry) in snapshot
                    .scan_prefix(&PULL_REQUEST_INBOX_ENTRIES, &state_key(account, bucket, scope))?
                {
                    if !entry.value.is_draft || filter.include_drafts {
                        memberships
                            .entry(entry.value.pull_request_id)
                            .or_default()
                            .insert((bucket, scope));
                    }
                }
            }
        }
    }
    let mut matched = Vec::new();
    for (pull_request_id, held) in memberships {
        let Some(stored) = pull_request::find_view(snapshot, &pull_request_id)? else {
            continue;
        };
        let scope = scope_of(stored.state);
        let buckets: BTreeSet<PullRequestInboxBucket> = held
            .into_iter()
            .filter(|(_, held_scope)| *held_scope == scope)
            .map(|(bucket, _)| bucket)
            .collect();
        if buckets.is_empty() {
            continue;
        }
        let Some(repository) = provider_repository::find(snapshot, &stored.provider_repository_id)?
        else {
            continue;
        };
        if !accounts.contains(&repository.provider_account_id) {
            continue;
        }
        let query_matches = match &filter.query {
            Some(query) => evaluator.matches(&repository, &stored, query)?,
            None => true,
        };
        if query_matches {
            matched.push(InboxMatch { stored, repository, buckets, scope });
        }
    }
    Ok(matched)
}

type AccountIdentity = (StoredProviderKind, ProviderHost);
type CountIdentity = (Option<AccountIdentity>, String, String, i32);

fn count_identities<'a>(
    matched: impl Iterator<Item = &'a InboxMatch>,
    identities: &BTreeMap<RecordId, AccountIdentity>,
) -> usize {
    let distinct: BTreeSet<CountIdentity> = matched
        .map(|member| {
            (
                identities.get(&member.repository.provider_account_id).cloned(),
                member.repository.remote_repository_id.clone(),
                member.repository.full_path.clone(),
                member.stored.number,
            )
        })
        .collect();
    distinct.len()
}

fn count_in_state(
    matched: &[InboxMatch],
    identities: &BTreeMap<RecordId, AccountIdentity>,
    state: PullRequestState,
) -> usize {
    count_identities(matched.iter().filter(|member| member.stored.state == state), identities)
}

pub fn list_pull_request_inbox(
    snapshot: &Snapshot,
    provider_account_ids: &[RecordId],
    bucket: PullRequestInboxBucket,
    state: &PrQueryState,
    filter: &PrInboxFilter,
    limit: u32,
) -> Result<PullRequestInboxListing> {
    if !(MIN_PR_INBOX_LIST_LIMIT..=PR_INBOX_LIST_LIMIT).contains(&limit) {
        return Err(Error::Validation { reason: format!("{LIMIT_OUT_OF_RANGE}: {limit}") });
    }
    let accounts: BTreeSet<RecordId> = provider_account_ids.iter().cloned().collect();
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
            state_counts: PrInboxStateCounts::default(),
            truncated: false,
            states: Vec::new(),
        });
    }
    let page = usize::try_from(limit)
        .map_err(|_| Error::Validation { reason: LIMIT_UNREPRESENTABLE.to_string() })?;
    let mut identities: BTreeMap<RecordId, AccountIdentity> = BTreeMap::new();
    for account in &accounts {
        if let Some(record) = provider_account::find(snapshot, account)? {
            identities.insert(account.clone(), (record.provider_kind, record.host));
        }
    }
    let evaluator = QueryEvaluator::new(snapshot);
    let mut matched = matching_members(snapshot, &evaluator, &accounts, filter)?;

    let state_counts = PrInboxStateCounts {
        open: count_in_state(&matched, &identities, PullRequestState::Open),
        closed: count_in_state(&matched, &identities, PullRequestState::Closed),
        merged: count_in_state(&matched, &identities, PullRequestState::Merged),
    };
    let requested_state = stored_pull_request_state(state);
    matched.retain(|member| member.stored.state == requested_state);

    let authored_count = count_identities(
        matched.iter().filter(|member| member.buckets.contains(&PullRequestInboxBucket::Authored)),
        &identities,
    );
    let review_requested_count = count_identities(
        matched
            .iter()
            .filter(|member| member.buckets.contains(&PullRequestInboxBucket::ReviewRequested)),
        &identities,
    );
    let all_count = count_identities(matched.iter(), &identities);

    matched.retain(|member| member.buckets.contains(&bucket));
    matched.sort_by(|left, right| {
        right
            .stored
            .provider_updated_at
            .cmp(&left.stored.provider_updated_at)
            .then_with(|| right.stored.id.cmp(&left.stored.id))
    });
    let truncated = matched.len() > page;
    matched.truncate(page);

    let mut rows = Vec::with_capacity(matched.len());
    for member in matched {
        let account_id = member.repository.provider_account_id;
        let (provider_kind, provider_host) =
            identities.get(&account_id).cloned().ok_or_else(|| Error::Validation {
                reason: format!("{ACCOUNT_MISSING}: {account_id}"),
            })?;
        let entry = snapshot
            .get(
                &PULL_REQUEST_INBOX_ENTRIES,
                &entry_key(&account_id, bucket, member.scope, &member.stored.id),
            )?
            .ok_or_else(|| Error::Validation {
                reason: format!("{ENTRY_MISSING}: {}", member.stored.id),
            })?;
        rows.push(PullRequestInboxRow {
            provider_account_id: account_id,
            provider_kind,
            provider_host,
            bucket,
            is_draft: entry.value.is_draft,
            repository_remote_id: member.repository.remote_repository_id,
            repository_full_path: member.repository.full_path,
            pull_request: pull_request::indexed(snapshot, &member.stored.id)?.into_record()?,
        });
    }

    let mut states = Vec::new();
    for account in &accounts {
        for state_bucket in BUCKETS {
            let open = find_state(snapshot, account, state_bucket, PrInboxStateScope::Open)?;
            let reported = if *state == PrQueryState::Open {
                open
            } else {
                let recent =
                    find_state(snapshot, account, state_bucket, PrInboxStateScope::Recent)?;
                worse_state(open, recent)
            };
            states.extend(reported);
        }
    }

    Ok(PullRequestInboxListing {
        rows,
        authored_count,
        review_requested_count,
        all_count,
        state_counts,
        truncated,
        states,
    })
}
