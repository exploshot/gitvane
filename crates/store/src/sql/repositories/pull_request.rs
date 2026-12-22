use std::collections::{HashMap, HashSet};

use shared_errors::{Error, Result};

use crate::engine::{
    PULL_REQUEST_CACHE_REVISIONS, PULL_REQUEST_REFRESH_FACTS, PULL_REQUESTS,
    PULL_REQUESTS_BY_REMOTE_ID, PULL_REQUESTS_BY_REPOSITORY, RecordKey, Snapshot, WriteSet,
};
use crate::sql::db_models::{PullRequestFilterView, PullRequestRefreshFacts, StoredPullRequest};
use crate::sql::error::{bounded_value, list_limit_exceeded};
use crate::sql::limits::PULL_REQUEST_LIST_LIMIT;
use crate::sql::records::PullRequestRecord;
use crate::sql::repositories::review_draft::{self, DraftReconciliation};
use crate::sql::subjects::{PULL_REQUEST_CACHE_REVISION_TABLE, PULL_REQUEST_TABLE};
use crate::sql::types::{CommitOid, PullRequestState, RecordId};

const LIST_OPERATION: &str = "pull_request_list";
const KEY_OWNED_ELSEWHERE: &str =
    "pull request natural key is already recorded against another record";
const UNKNOWN_PULL_REQUEST: &str = "pull request does not exist";
const DANGLING_INDEX: &str = "pull request index entry has no record";
const MISSING_CACHE_REVISION: &str = "pull request cache revision is not recorded";
pub(crate) const REGISTERED_CACHE_REVISION: i64 = 0;
const REVISION_OVERFLOW: &str = "pull request cache revision overflowed";
const AMBIGUOUS_PULL_REQUEST_NUMBER: &str =
    "provider repository has multiple pull requests with the requested number";
const REVIEW_IDENTITY_NUMBER_MISMATCH: &str =
    "provider pull request identity has a different number";

fn merged_fact<T>(fetched: bool, incoming: Option<T>, stored: Option<T>) -> Option<T> {
    if fetched || incoming.is_some() { incoming } else { stored }
}

fn pull_request_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

fn remote_key(provider_repository_id: &RecordId, remote_pull_request_id: &str) -> RecordKey {
    RecordKey::new().text(provider_repository_id.as_str()).text(remote_pull_request_id)
}

fn repository_prefix(provider_repository_id: &RecordId) -> RecordKey {
    RecordKey::new().text(provider_repository_id.as_str())
}

fn number_prefix(provider_repository_id: &RecordId, number: i32) -> RecordKey {
    repository_prefix(provider_repository_id).i64(i64::from(number))
}

fn repository_key(stored: &StoredPullRequest) -> RecordKey {
    number_prefix(&stored.provider_repository_id, stored.number).text(stored.id.as_str())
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
    pub head_changed: bool,
    pub data_changed: bool,
    pub observation_changed: bool,
    pub previous_repository_id: Option<RecordId>,
    pub drafts: DraftReconciliation,
}

#[derive(Default)]
pub(crate) struct StagedPullRequests {
    staged: HashMap<RecordId, i64>,
    rows: HashMap<RecordId, StoredPullRequest>,
}

impl StagedPullRequests {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn bump(
        &mut self,
        snapshot: &Snapshot,
        writes: &mut WriteSet,
        provider_repository_id: &RecordId,
    ) -> Result<()> {
        let current = match self.staged.get(provider_repository_id) {
            Some(staged) => *staged,
            None if writes.stages_put(
                &PULL_REQUEST_CACHE_REVISIONS,
                &repository_prefix(provider_repository_id),
            ) =>
            {
                REGISTERED_CACHE_REVISION
            }
            None => cache_revision(snapshot, provider_repository_id)?,
        };
        let next = current
            .checked_add(1)
            .ok_or_else(|| Error::Validation { reason: REVISION_OVERFLOW.to_owned() })?;
        writes.put(
            &PULL_REQUEST_CACHE_REVISIONS,
            &repository_prefix(provider_repository_id),
            &next,
        )?;
        self.staged.insert(provider_repository_id.clone(), next);
        Ok(())
    }

    fn record_row(&mut self, row: &StoredPullRequest) {
        self.rows.insert(row.id.clone(), row.clone());
    }

    fn members(
        &self,
        snapshot: &Snapshot,
        provider_repository_id: &RecordId,
    ) -> Result<Vec<StoredPullRequest>> {
        let mut members: Vec<StoredPullRequest> =
            stored_for_provider_repository(snapshot, provider_repository_id)?
                .into_iter()
                .filter_map(|stored| match self.rows.get(&stored.id) {
                    Some(row) if row.provider_repository_id != *provider_repository_id => None,
                    Some(row) => Some(row.clone()),
                    None => Some(stored),
                })
                .collect();
        let known: HashSet<RecordId> = members.iter().map(|member| member.id.clone()).collect();
        members.extend(
            self.rows
                .values()
                .filter(|row| row.provider_repository_id == *provider_repository_id)
                .filter(|row| !known.contains(&row.id))
                .cloned(),
        );
        Ok(members)
    }
}

pub(crate) fn cache_revision(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<i64> {
    Ok(snapshot
        .get(&PULL_REQUEST_CACHE_REVISIONS, &repository_prefix(provider_repository_id))?
        .ok_or_else(|| Error::RecordNotFound {
            table: PULL_REQUEST_CACHE_REVISION_TABLE,
            detail: MISSING_CACHE_REVISION.to_owned(),
        })?
        .value)
}

fn stage_put(writes: &mut WriteSet, row: &StoredPullRequest) -> Result<()> {
    writes.put(&PULL_REQUESTS, &pull_request_key(&row.id), row)?;
    let facts = PullRequestRefreshFacts::from(row);
    writes.put(&PULL_REQUEST_REFRESH_FACTS, &facts.key(), &facts)?;
    Ok(())
}

fn stage_store(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    previous: Option<&StoredPullRequest>,
    next: &StoredPullRequest,
) -> Result<()> {
    if let Some(previous) = previous {
        writes.delete(
            &PULL_REQUESTS_BY_REMOTE_ID,
            &remote_key(&previous.provider_repository_id, &previous.remote_pull_request_id),
        )?;
        writes.delete(&PULL_REQUESTS_BY_REPOSITORY, &repository_key(previous))?;
        writes
            .delete(&PULL_REQUEST_REFRESH_FACTS, &PullRequestRefreshFacts::from(previous).key())?;
    }
    stage_put(writes, next)?;
    revisions.record_row(next);
    writes.put(
        &PULL_REQUESTS_BY_REMOTE_ID,
        &remote_key(&next.provider_repository_id, &next.remote_pull_request_id),
        &next.id,
    )?;
    writes.put(&PULL_REQUESTS_BY_REPOSITORY, &repository_key(next), &next.id)?;
    let ordering_changed = previous.is_none_or(|stored| {
        stored.provider_updated_at != next.provider_updated_at
            || stored.state != next.state
            || stored.provider_repository_id != next.provider_repository_id
    });
    if ordering_changed {
        revisions.bump(snapshot, writes, &next.provider_repository_id)?;
    }
    if let Some(previous) = previous
        && previous.provider_repository_id != next.provider_repository_id
    {
        revisions.bump(snapshot, writes, &previous.provider_repository_id)?;
    }
    Ok(())
}

pub(crate) fn indexed(snapshot: &Snapshot, id: &RecordId) -> Result<StoredPullRequest> {
    find_stored(snapshot, id)?.ok_or_else(|| Error::RecordNotFound {
        table: PULL_REQUEST_TABLE,
        detail: format!("{DANGLING_INDEX}: {id}"),
    })
}

pub(crate) fn find_stored(snapshot: &Snapshot, id: &RecordId) -> Result<Option<StoredPullRequest>> {
    Ok(snapshot.get(&PULL_REQUESTS, &pull_request_key(id))?.map(|record| record.value))
}

pub(crate) fn find_view(
    snapshot: &Snapshot,
    id: &RecordId,
) -> Result<Option<PullRequestFilterView>> {
    Ok(snapshot.get_projected(&PULL_REQUESTS, &pull_request_key(id))?.map(|record| record.value))
}

pub(crate) fn find_stored_by_remote_id(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
    remote_pull_request_id: &str,
) -> Result<Option<StoredPullRequest>> {
    match owner_of(snapshot, provider_repository_id, remote_pull_request_id)? {
        Some(owner) => indexed(snapshot, &owner).map(Some),
        None => Ok(None),
    }
}

pub(crate) fn refresh_facts_for_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<PullRequestRefreshFacts>> {
    Ok(snapshot
        .scan_prefix(
            &PULL_REQUEST_REFRESH_FACTS,
            &PullRequestRefreshFacts::repository_prefix(provider_repository_id),
        )?
        .into_iter()
        .map(|(_, entry)| entry.value)
        .collect())
}

pub(crate) fn any_refresh_facts_for_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
    predicate: impl FnMut(&PullRequestRefreshFacts) -> bool,
) -> Result<bool> {
    snapshot.any_in_prefix(
        &PULL_REQUEST_REFRESH_FACTS,
        &PullRequestRefreshFacts::repository_prefix(provider_repository_id),
        predicate,
    )
}

pub(crate) fn filter_views_for_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<PullRequestFilterView>> {
    snapshot
        .scan_prefix(&PULL_REQUESTS_BY_REPOSITORY, &repository_prefix(provider_repository_id))?
        .into_iter()
        .map(|(_, entry)| {
            snapshot
                .get_projected(&PULL_REQUESTS, &pull_request_key(&entry.value))?
                .map(|record| record.value)
                .ok_or_else(|| Error::RecordNotFound {
                    table: PULL_REQUEST_TABLE,
                    detail: format!("{DANGLING_INDEX}: {}", entry.value),
                })
        })
        .collect()
}

pub(crate) fn open_numbers_for_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<i32>> {
    Ok(filter_views_for_provider_repository(snapshot, provider_repository_id)?
        .into_iter()
        .filter(|view| view.state == PullRequestState::Open)
        .map(|view| view.number)
        .collect())
}

pub(crate) fn stored_for_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<StoredPullRequest>> {
    snapshot
        .scan_prefix(&PULL_REQUESTS_BY_REPOSITORY, &repository_prefix(provider_repository_id))?
        .into_iter()
        .map(|(_, entry)| indexed(snapshot, &entry.value))
        .collect()
}

fn owner_of(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
    remote_pull_request_id: &str,
) -> Result<Option<RecordId>> {
    Ok(snapshot
        .get(
            &PULL_REQUESTS_BY_REMOTE_ID,
            &remote_key(provider_repository_id, remote_pull_request_id),
        )?
        .map(|record| record.value))
}

pub(crate) fn stage_insert_for_review_identity(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    record: &PullRequestRecord,
) -> Result<RecordId> {
    record.validated()?;
    match owner_of(snapshot, &record.provider_repository_id, &record.remote_pull_request_id)? {
        Some(owner) => {
            let existing = indexed(snapshot, &owner)?;
            if existing.number != record.number {
                return Err(Error::Validation {
                    reason: REVIEW_IDENTITY_NUMBER_MISMATCH.to_owned(),
                });
            }
            Ok(owner)
        }
        None => {
            let stored = StoredPullRequest::from_record(record)?;
            stage_store(snapshot, writes, revisions, None, &stored)?;
            Ok(stored.view.id)
        }
    }
}

pub(crate) fn stage_upsert_metadata(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    record: &PullRequestRecord,
) -> Result<PullRequestMetadataChange> {
    record.validated()?;
    let owner = owner_of(snapshot, &record.provider_repository_id, &record.remote_pull_request_id)?;
    if owner.is_some_and(|existing| existing != record.id) {
        return Err(Error::Validation {
            reason: format!(
                "{KEY_OWNED_ELSEWHERE}: {}",
                bounded_value(&record.remote_pull_request_id)
            ),
        });
    }
    let previous = find_stored(snapshot, &record.id)?;
    stage_metadata(snapshot, writes, revisions, record, previous, false)
}

pub(crate) fn stage_page_metadata(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    record: &PullRequestRecord,
    previous: Option<StoredPullRequest>,
) -> Result<PullRequestMetadataChange> {
    record.validated()?;
    stage_metadata(snapshot, writes, revisions, record, previous, true)
}

fn stage_metadata(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    record: &PullRequestRecord,
    previous: Option<StoredPullRequest>,
    page_observation: bool,
) -> Result<PullRequestMetadataChange> {
    let previous = previous.as_ref();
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
        previous.and_then(|stored| stored.assignees_json.clone()),
    );
    let head_advanced = previous.is_some_and(|stored| stored.head_oid != record.head_oid);
    let ci_status = merged_fact(
        presence.ci_status || head_advanced,
        record.facts.ci_status.clone(),
        previous.and_then(|stored| stored.ci_status.clone()),
    );
    let head_ref_name = merged_fact(
        presence.head_ref_name,
        record.facts.head_ref_name.clone(),
        previous.and_then(|stored| stored.head_ref_name.clone()),
    );
    let base_ref_name = merged_fact(
        presence.base_ref_name,
        record.facts.base_ref_name.clone(),
        previous.and_then(|stored| stored.base_ref_name.clone()),
    );
    let conflict_target_changed = previous.is_some_and(|stored| {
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
        previous.and_then(|stored| stored.conflict_target_oid.clone()),
    );
    let has_conflict = merged_fact(
        presence.has_conflict || conflict_target_changed,
        record.facts.has_conflict,
        previous.and_then(|stored| stored.has_conflict),
    );
    let provider_is_stacked = if presence.is_stacked || previous.is_none() {
        record.facts.is_stacked
    } else {
        previous.and_then(|stored| stored.provider_is_stacked)
    };
    let repository_changed = previous
        .as_ref()
        .is_some_and(|stored| stored.provider_repository_id != record.provider_repository_id);
    let conflict_attempt_head_oid = if conflict_target_changed {
        record.facts.conflict_attempt_head_oid.clone()
    } else {
        record
            .facts
            .conflict_attempt_head_oid
            .clone()
            .or_else(|| previous.and_then(|stored| stored.conflict_attempt_head_oid.clone()))
    };
    let conflict_supplied = conflict_target_changed
        || record.facts.conflict_attempt_head_oid.is_some()
        || (presence.has_conflict && record.facts.has_conflict.is_some());
    let conflict_retry_after = if conflict_supplied {
        record.facts.conflict_retry_after
    } else {
        previous.and_then(|stored| stored.conflict_retry_after)
    };
    let conflict_attempts = match previous {
        Some(stored) if !conflict_supplied => stored.conflict_attempts,
        _ => record.facts.conflict_attempts,
    };
    let change_size_fetched = record.facts.change_size_status.is_some();
    let change_size_head_oid = if repository_changed || change_size_fetched {
        record.facts.change_size_head_oid.clone()
    } else {
        record
            .facts
            .change_size_head_oid
            .clone()
            .or_else(|| previous.and_then(|stored| stored.change_size_head_oid.clone()))
    };
    let change_size_base_oid = if repository_changed || change_size_fetched {
        record.facts.change_size_base_oid.clone()
    } else {
        record
            .facts
            .change_size_base_oid
            .clone()
            .or_else(|| previous.and_then(|stored| stored.change_size_base_oid.clone()))
    };
    let change_size_key_changed = previous.is_some_and(|stored| {
        stored.head_oid != record.head_oid || stored.base_oid != record.base_oid
    });
    let change_size_status = if repository_changed || change_size_key_changed || change_size_fetched
    {
        record.facts.change_size_status.map(|status| status.as_str().to_owned())
    } else {
        previous.and_then(|stored| stored.change_size_status.clone())
    };
    let change_size_changed = change_size_fetched
        || record.facts.change_size_head_oid.is_some()
        || record.facts.change_size_base_oid.is_some()
        || record.facts.change_size_status.is_some()
        || previous.is_some_and(|stored| stored.head_oid != record.head_oid)
        || previous.is_some_and(|stored| stored.base_oid != record.base_oid)
        || repository_changed;
    let additions = merged_fact(
        presence.additions || change_size_changed,
        record.facts.additions,
        previous.and_then(|stored| stored.additions),
    );
    let deletions = merged_fact(
        presence.deletions || change_size_changed,
        record.facts.deletions,
        previous.and_then(|stored| stored.deletions),
    );
    let changes_count = merged_fact(
        presence.changes_count,
        record.facts.changes_count,
        previous.and_then(|stored| stored.changes_count),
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
        previous.and_then(|stored| stored.facts_refreshed_at),
    );
    let created_at = record.facts.created_at.or(previous.and_then(|row| row.created_at));
    let closed_at = if record.state == PullRequestState::Open {
        None
    } else {
        record.facts.closed_at.or(previous.and_then(|row| row.closed_at))
    };
    let first_review_at =
        record.facts.first_review_at.or(previous.and_then(|row| row.first_review_at));
    let review_rounds = record.facts.review_rounds.or(previous.and_then(|row| row.review_rounds));
    let facts_refreshed_at = if page_observation {
        let pending =
            pending_conflict && conflict_attempt_head_oid.as_ref() != Some(&record.head_oid);
        (!pending).then_some(record.fetched_at)
    } else {
        facts_refreshed_at
    };
    let next = StoredPullRequest {
        view: PullRequestFilterView {
            id: record.id.clone(),
            provider_repository_id: record.provider_repository_id.clone(),
            remote_pull_request_id: record.remote_pull_request_id.clone(),
            number: record.number,
            title: record.title.clone(),
            state: record.state,
            head_oid: record.head_oid.clone(),
            fetched_at: record.fetched_at,
            base_oid: record.base_oid.clone(),
            author: record.author.clone(),
            labels_json,
            review_decision: record.review_decision,
            provider_updated_at: record.provider_updated_at,
            assignees_json,
            ci_status,
            has_conflict,
            conflict_target_oid,
            conflict_attempt_head_oid,
            conflict_retry_after,
            is_stacked: provider_is_stacked,
            provider_is_stacked,
            additions,
            deletions,
            change_size_head_oid,
            change_size_base_oid,
            change_size_status,
            changes_count,
            facts_refreshed_at,
            head_ref_name,
            base_ref_name,
        },
        created_at,
        closed_at,
        first_review_at,
        review_rounds,
        display_json: Some(display_json),
        conflict_attempts,
    };
    stage_store(snapshot, writes, revisions, previous, &next)?;
    let head_changed = previous.is_some_and(|stored| stored.head_oid != record.head_oid);
    let drafts = if head_changed {
        review_draft::stage_reconcile_head(
            snapshot,
            writes,
            &record.id,
            &record.head_oid,
            record.fetched_at,
        )?
    } else {
        DraftReconciliation::default()
    };
    let change = PullRequestMetadataChange {
        inserted: previous.is_none(),
        base_changed: previous.is_some_and(|stored| stored.base_oid != record.base_oid),
        head_changed,
        data_changed: previous.is_none_or(|stored| differs(stored, &next, true)),
        observation_changed: previous.is_none_or(|stored| differs(stored, &next, false)),
        previous_repository_id: previous.and_then(|stored| {
            (stored.provider_repository_id != record.provider_repository_id)
                .then(|| stored.provider_repository_id.clone())
        }),
        drafts,
    };
    Ok(change)
}

fn differs(stored: &StoredPullRequest, next: &StoredPullRequest, ignore_fetched_at: bool) -> bool {
    let mut comparable = stored.clone();
    comparable.facts_refreshed_at = next.facts_refreshed_at;
    comparable.is_stacked = next.is_stacked;
    if ignore_fetched_at {
        comparable.fetched_at = next.fetched_at;
    }
    comparable != *next
}

pub(crate) fn stage_recompute_stack_membership(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    provider_repository_id: &RecordId,
) -> Result<()> {
    let members = revisions.members(snapshot, provider_repository_id)?;
    let open_heads: HashSet<(&RecordId, &str)> = members
        .iter()
        .filter(|member| member.state == PullRequestState::Open)
        .filter_map(|member| member.head_ref_name.as_deref().map(|head| (&member.id, head)))
        .collect();
    for member in &members {
        if member.provider_is_stacked.is_none()
            && member.base_ref_name.is_none()
            && member.is_stacked.is_none()
        {
            continue;
        }
        let stacked = match (member.provider_is_stacked, member.base_ref_name.as_deref()) {
            (Some(true), _) => Some(true),
            (stored, None) => stored,
            (_, Some(base)) => {
                Some(open_heads.iter().any(|(id, head)| *id != &member.id && *head == base))
            }
        };
        if stacked != member.is_stacked {
            let mut updated = member.clone();
            updated.is_stacked = stacked;
            stage_put(writes, &updated)?;
            revisions.record_row(&updated);
            revisions.bump(snapshot, writes, &updated.provider_repository_id)?;
        }
    }
    Ok(())
}

pub(crate) fn stage_reconcile_head(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    revisions: &mut StagedPullRequests,
    pull_request_id: &RecordId,
    head_oid: &CommitOid,
    observed_at: i64,
) -> Result<HeadReconciliation> {
    let previous = find_stored(snapshot, pull_request_id)?.ok_or_else(|| Error::Validation {
        reason: format!("{UNKNOWN_PULL_REQUEST}: {pull_request_id}"),
    })?;
    let head_changed = previous.head_oid != *head_oid;
    let mut updated = previous;
    updated.head_oid = head_oid.clone();
    updated.fetched_at = observed_at;
    stage_put(writes, &updated)?;
    revisions.bump(snapshot, writes, &updated.provider_repository_id)?;
    let drafts = if head_changed {
        review_draft::stage_reconcile_head(
            snapshot,
            writes,
            pull_request_id,
            head_oid,
            observed_at,
        )?
    } else {
        DraftReconciliation::default()
    };
    Ok(HeadReconciliation {
        advanced_drafts: drafts.advanced_drafts,
        staled_comments: drafts.staled_comments,
        head_changed,
    })
}

pub(crate) fn list_for_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<PullRequestRecord>> {
    let entries = snapshot
        .scan_prefix(&PULL_REQUESTS_BY_REPOSITORY, &repository_prefix(provider_repository_id))?;
    let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT).map_err(|_| {
        list_limit_exceeded(LIST_OPERATION, PULL_REQUEST_TABLE, PULL_REQUEST_LIST_LIMIT)
    })?;
    if entries.len() > limit {
        return Err(list_limit_exceeded(
            LIST_OPERATION,
            PULL_REQUEST_TABLE,
            PULL_REQUEST_LIST_LIMIT,
        ));
    }
    entries
        .into_iter()
        .rev()
        .map(|(_, entry)| indexed(snapshot, &entry.value)?.into_record())
        .collect()
}

pub(crate) fn updated_since_for_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
    since: i64,
) -> Result<Vec<PullRequestRecord>> {
    let mut updated = Vec::new();
    for (_, entry) in snapshot
        .scan_prefix(&PULL_REQUESTS_BY_REPOSITORY, &repository_prefix(provider_repository_id))?
    {
        let record = indexed(snapshot, &entry.value)?.into_record()?;
        if record.provider_updated_at.is_none_or(|at| at >= since) {
            updated.push(record);
        }
    }
    Ok(updated)
}

pub(crate) fn identities_for_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Vec<(RecordId, i32)>> {
    snapshot
        .scan_prefix(&PULL_REQUESTS_BY_REPOSITORY, &repository_prefix(provider_repository_id))?
        .into_iter()
        .map(|(_, entry)| Ok((entry.value.clone(), indexed(snapshot, &entry.value)?.number)))
        .collect()
}

pub(crate) fn find(snapshot: &Snapshot, id: &RecordId) -> Result<Option<PullRequestRecord>> {
    find_stored(snapshot, id)?.map(StoredPullRequest::into_record).transpose()
}

pub(crate) fn find_by_provider_repository_and_remote_id(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
    remote_pull_request_id: &str,
) -> Result<Option<PullRequestRecord>> {
    match owner_of(snapshot, provider_repository_id, remote_pull_request_id)? {
        Some(owner) => indexed(snapshot, &owner)?.into_record().map(Some),
        None => Ok(None),
    }
}

pub(crate) fn find_by_provider_repository_and_number(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
    number: i32,
) -> Result<Option<PullRequestRecord>> {
    let mut entries = snapshot.scan_prefix(
        &PULL_REQUESTS_BY_REPOSITORY,
        &number_prefix(provider_repository_id, number),
    )?;
    if entries.len() > 1 {
        return Err(Error::Validation {
            reason: format!("{AMBIGUOUS_PULL_REQUEST_NUMBER}: {number}"),
        });
    }
    match entries.pop() {
        Some((_, entry)) => indexed(snapshot, &entry.value)?.into_record().map(Some),
        None => Ok(None),
    }
}
