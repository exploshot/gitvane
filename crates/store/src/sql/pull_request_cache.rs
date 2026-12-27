use shared_errors::{Error, Result};
use std::collections::{BTreeMap, btree_map::Entry};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::durable_engine::DurableEngine;
use crate::engine::{Snapshot, WriteSet};
use crate::sql::db_models::{PullRequestFilterView, PullRequestRefreshFacts};
use crate::sql::error::bounded_value;
use crate::sql::limits::{PROVIDER_REPOSITORY_LIST_LIMIT, PULL_REQUEST_LIST_LIMIT};
use crate::sql::pull_request_sync::{self, PullRequestSyncScope, PullRequestSyncState};
use crate::sql::records::{
    MAX_TEXT_FIELD_BYTES, ProviderAccountRecord, ProviderRepositoryRecord, PullRequestRecord,
    fold_login, validate_provider_account_fields, validate_text_field,
};
use crate::sql::repositories::{provider_account, provider_repository, pull_request};
use crate::sql::types::{
    CredentialReference, ProviderHost, PullRequestState, RecordId, StoredDeployment,
    StoredProviderKind,
};

const DEPLOYMENT_MISMATCH: &str = "provider account deployment mismatch";
const CREDENTIAL_REFERENCE_MISMATCH: &str = "provider account credential reference mismatch";
const ACCOUNT_NOT_FOUND: &str = "provider account not found";
const REBIND_RECORD_MISMATCH: &str = "provider account expected record mismatch";
const CURSOR_SCOPE_MISMATCH: &str = "pull request cache cursor scope mismatch";
const CURSOR_REVISION_MISMATCH: &str = "pull request cache cursor revision changed";
const CURSOR_EMPTY_PAGE: &str = "pull request cache page returned no items to anchor cursor";
const PAGE_LIMIT_UNREPRESENTABLE: &str = "pull request cache page limit is not representable";
const CURRENT_TIME_UNAVAILABLE: &str = "pull request cache clock is unavailable";

fn current_unix_seconds() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: CURRENT_TIME_UNAVAILABLE.to_owned() })?;
    i64::try_from(elapsed.as_secs())
        .map_err(|_| Error::Validation { reason: CURRENT_TIME_UNAVAILABLE.to_owned() })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCacheRegistration {
    pub provider_kind: StoredProviderKind,
    pub deployment: StoredDeployment,
    pub host: ProviderHost,
    pub origin: String,
    pub remote_account_id: String,
    pub credential_reference: CredentialReference,
    pub login: Option<String>,
    pub remote_repository_id: String,
    pub display_name: String,
    pub full_path: String,
}

impl PullRequestCacheRegistration {
    pub fn validated(&self) -> Result<()> {
        self.account().validated()?;
        validate_text_field(&self.remote_repository_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.display_name, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.full_path, MAX_TEXT_FIELD_BYTES)
    }

    pub fn account(&self) -> ProviderAccountRegistration {
        ProviderAccountRegistration {
            provider_kind: self.provider_kind,
            deployment: self.deployment,
            host: self.host.clone(),
            origin: self.origin.clone(),
            remote_account_id: self.remote_account_id.clone(),
            credential_reference: self.credential_reference.clone(),
            login: self.login.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountRegistration {
    pub provider_kind: StoredProviderKind,
    pub deployment: StoredDeployment,
    pub host: ProviderHost,
    pub origin: String,
    pub remote_account_id: String,
    pub credential_reference: CredentialReference,
    pub login: Option<String>,
}

impl ProviderAccountRegistration {
    pub fn validated(&self) -> Result<()> {
        validate_provider_account_fields(
            &self.host,
            &self.origin,
            &self.remote_account_id,
            self.login.as_deref(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredPullRequestCache {
    pub account: ProviderAccountRecord,
    pub repository: ProviderRepositoryRecord,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCacheCursor {
    scope: PullRequestSyncScope,
    observed_generation: Option<i64>,
    observed_revision: Option<i64>,
    observed_sort_revision: Option<i64>,
    last_provider_updated_at: Option<i64>,
    last_id: RecordId,
}

impl PullRequestCacheCursor {
    pub(crate) fn new(
        scope: PullRequestSyncScope,
        observed: Option<(i64, i64)>,
        observed_sort_revision: Option<i64>,
        last_provider_updated_at: Option<i64>,
        last_id: RecordId,
    ) -> Self {
        Self {
            scope,
            observed_generation: observed.map(|(generation, _)| generation),
            observed_revision: observed.map(|(_, revision)| revision),
            observed_sort_revision,
            last_provider_updated_at,
            last_id,
        }
    }

    pub fn scope(&self) -> &PullRequestSyncScope {
        &self.scope
    }

    pub fn observed_generation(&self) -> Option<i64> {
        self.observed_generation
    }

    pub fn observed_revision(&self) -> Option<i64> {
        self.observed_revision
    }

    pub fn last_id(&self) -> &RecordId {
        &self.last_id
    }

    pub fn last_provider_updated_at(&self) -> Option<i64> {
        self.last_provider_updated_at
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCacheSnapshot {
    pub scope: PullRequestSyncScope,
    pub items: Vec<PullRequestRecord>,
    pub state: Option<PullRequestSyncState>,
    pub next_cursor: Option<PullRequestCacheCursor>,
    pub needs_fact_refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCacheTarget {
    pub provider_account_id: RecordId,
    pub provider_repository_id: RecordId,
    pub provider_kind: StoredProviderKind,
    pub deployment: StoredDeployment,
    pub host: ProviderHost,
    pub remote_account_id: String,
    pub remote_repository_id: String,
    pub display_name: String,
    pub full_path: String,
    pub needs_fact_refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCacheTargetCursor {
    after_id: RecordId,
}

impl PullRequestCacheTargetCursor {
    pub(crate) fn new(after_id: RecordId) -> Self {
        Self { after_id }
    }

    pub fn after_id(&self) -> &RecordId {
        &self.after_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCacheTargets {
    pub targets: Vec<PullRequestCacheTarget>,
    pub next_cursor: Option<PullRequestCacheTargetCursor>,
}

fn row_needs_fact_refresh(
    row: &PullRequestRefreshFacts,
    provider_kind: StoredProviderKind,
    now: i64,
) -> bool {
    let open = row.state == PullRequestState::Open;
    let conflict_unknown = row.has_conflict.is_none();
    let attempt_stale = row.conflict_attempt_head_oid.as_ref() != Some(&row.head_oid)
        || row.conflict_retry_after.is_none_or(|retry| retry <= now);
    match provider_kind {
        StoredProviderKind::Forgejo => open && row.facts_refreshed_at.is_none(),
        StoredProviderKind::GitHub => {
            open && (row.facts_refreshed_at.is_none()
                || (conflict_unknown && row.conflict_attempt_head_oid.is_some() && attempt_stale))
        }
        StoredProviderKind::GitLab => {
            open && (row.facts_refreshed_at.is_none()
                || row.change_size_status.is_none()
                || row.change_size_head_oid.as_ref() != Some(&row.head_oid)
                || row.change_size_base_oid != row.base_oid
                || (conflict_unknown && (row.conflict_attempt_head_oid.is_none() || attempt_stale)))
        }
    }
}

fn repository_needs_fact_refresh(
    snapshot: &Snapshot,
    repository_id: &RecordId,
    provider_kind: StoredProviderKind,
    now: i64,
) -> Result<bool> {
    let refresh_pending = pull_request_sync::find_stored_state(snapshot, repository_id)?
        .is_some_and(|state| state.fact_refresh_pending);
    if refresh_pending {
        return Ok(true);
    }
    pull_request::any_refresh_facts_for_provider_repository(snapshot, repository_id, |row| {
        row_needs_fact_refresh(row, provider_kind, now)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictRetrySchedule {
    pub deadline: i64,
    pub attempts: u32,
}

pub fn next_conflict_retry_after(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
) -> Result<Option<ConflictRetrySchedule>> {
    let mut earliest: Option<ConflictRetrySchedule> = None;
    let mut unscheduled = false;
    for repository in provider_repository::all_for_account(snapshot, provider_account_id)? {
        for row in pull_request::refresh_facts_for_provider_repository(snapshot, &repository.id)? {
            let waiting = row.state == PullRequestState::Open
                && row.has_conflict.is_none()
                && row.conflict_attempt_head_oid.as_ref() == Some(&row.head_oid);
            if !waiting {
                continue;
            }
            match row.conflict_retry_after {
                Some(deadline) => {
                    if earliest.is_none_or(|current| deadline < current.deadline) {
                        let attempts = row.conflict_attempts;
                        earliest = Some(ConflictRetrySchedule { deadline, attempts });
                    }
                }
                None => unscheduled = true,
            }
        }
    }
    if unscheduled {
        return Ok(Some(ConflictRetrySchedule { deadline: current_unix_seconds()?, attempts: 0 }));
    }
    Ok(earliest)
}

pub(crate) fn register_provider_account(
    engine: &DurableEngine,
    registration: &ProviderAccountRegistration,
) -> Result<ProviderAccountRecord> {
    registration.validated()?;
    engine.update(|snapshot, writes| stage_register_account(snapshot, writes, registration))
}

pub(crate) fn adopt_credential_reference(
    engine: &DurableEngine,
    registration: &ProviderAccountRegistration,
    former: &CredentialReference,
) -> Result<()> {
    registration.validated()?;
    engine.update(|snapshot, writes| {
        let existing = provider_account::find_by_natural_key(
            snapshot,
            registration.provider_kind,
            &registration.host,
            &registration.origin,
            &registration.remote_account_id,
        )?;
        if let Some(existing) = existing.filter(|record| record.credential_reference == *former) {
            let renamed = ProviderAccountRecord {
                credential_reference: registration.credential_reference.clone(),
                ..existing
            };
            provider_account::stage_upsert(snapshot, writes, &renamed)?;
        }
        Ok(())
    })
}

fn stage_register_account(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    registration: &ProviderAccountRegistration,
) -> Result<ProviderAccountRecord> {
    let connected = registration.login.as_deref().map(fold_login);
    match provider_account::find_by_natural_key(
        snapshot,
        registration.provider_kind,
        &registration.host,
        &registration.origin,
        &registration.remote_account_id,
    )? {
        Some(existing) => {
            if existing.deployment != registration.deployment {
                return Err(Error::Validation {
                    reason: format!(
                        "{DEPLOYMENT_MISMATCH}: existing {:?}, requested {:?}",
                        existing.deployment, registration.deployment
                    ),
                });
            }
            if existing.credential_reference != registration.credential_reference {
                return Err(Error::Validation {
                    reason: format!(
                        "{CREDENTIAL_REFERENCE_MISMATCH}: existing {}, requested {}",
                        bounded_value(&existing.credential_reference.to_string()),
                        bounded_value(&registration.credential_reference.to_string()),
                    ),
                });
            }
            let mut recorded = existing;
            // Backfills a row written before migration 15,
            // which holds no login for a reviewer filter to compare.
            if connected.is_some() && recorded.login != connected {
                recorded.login = connected;
                provider_account::stage_upsert(snapshot, writes, &recorded)?;
            }
            Ok(recorded)
        }
        None => {
            let new_account = ProviderAccountRecord {
                id: RecordId::generate()?,
                provider_kind: registration.provider_kind,
                deployment: registration.deployment,
                host: registration.host.clone(),
                origin: registration.origin.clone(),
                remote_account_id: registration.remote_account_id.clone(),
                credential_reference: registration.credential_reference.clone(),
                login: connected,
            };
            provider_account::stage_upsert(snapshot, writes, &new_account)?;
            Ok(new_account)
        }
    }
}

pub(crate) fn register_pull_request_cache(
    engine: &DurableEngine,
    registration: &PullRequestCacheRegistration,
) -> Result<RegisteredPullRequestCache> {
    registration.validated()?;
    let account_registration = registration.account();
    engine.update(|snapshot, writes| {
        let account = stage_register_account(snapshot, writes, &account_registration)?;
        let repository = provider_repository::stage_register(
            snapshot,
            writes,
            &account.id,
            &registration.remote_repository_id,
            &registration.display_name,
            &registration.full_path,
            None,
        )?;
        Ok(RegisteredPullRequestCache { account, repository })
    })
}

// Composition must revoke and join account before calling rebind
pub(crate) fn rebind_pull_request_cache_account(
    engine: &DurableEngine,
    expected: &ProviderAccountRecord,
    replacement: &CredentialReference,
) -> Result<ProviderAccountRecord> {
    expected.validated()?;
    engine.commit_optimistic(|snapshot| {
        let actual = provider_account::find(snapshot, &expected.id)?.ok_or_else(|| {
            Error::Validation { reason: format!("{ACCOUNT_NOT_FOUND}: {}", expected.id) }
        })?;
        if actual != *expected {
            return Err(Error::Validation {
                reason: format!("{REBIND_RECORD_MISMATCH}: id {}", expected.id),
            });
        }
        let rebound = ProviderAccountRecord { credential_reference: replacement.clone(), ..actual };
        let mut writes = WriteSet::new();
        provider_account::stage_upsert(snapshot, &mut writes, &rebound)?;
        Ok((writes, rebound))
    })
}

pub fn read_pull_request_cache(
    snapshot: &Snapshot,
    scope: &PullRequestSyncScope,
    after: Option<&PullRequestCacheCursor>,
) -> Result<PullRequestCacheSnapshot> {
    read_pull_request_cache_filtered(snapshot, scope, None, after)
}

fn cache_order(left: &PullRequestFilterView, right: &PullRequestFilterView) -> std::cmp::Ordering {
    right.provider_updated_at.cmp(&left.provider_updated_at).then_with(|| left.id.cmp(&right.id))
}

fn after_cursor(row: &PullRequestFilterView, cursor: &PullRequestCacheCursor) -> bool {
    match cursor.last_provider_updated_at {
        Some(updated_at) => match row.provider_updated_at {
            Some(row_updated_at) => {
                row_updated_at < updated_at
                    || (row_updated_at == updated_at && row.id > cursor.last_id)
            }
            None => true,
        },
        None => row.provider_updated_at.is_none() && row.id > cursor.last_id,
    }
}

fn validate_cursor(
    cursor: &PullRequestCacheCursor,
    scope: &PullRequestSyncScope,
    current_observed: Option<(i64, i64)>,
    current_sort_revision: Option<i64>,
) -> Result<()> {
    if cursor.scope != *scope {
        return Err(Error::Validation {
            reason: format!(
                "{CURSOR_SCOPE_MISMATCH}: cursor {:?}, requested {:?}",
                cursor.scope, scope
            ),
        });
    }
    let cursor_observed = match (cursor.observed_generation, cursor.observed_revision) {
        (Some(generation), Some(revision)) => Some((generation, revision)),
        (None, None) => None,
        _ => return Err(Error::Validation { reason: CURSOR_REVISION_MISMATCH.to_owned() }),
    };
    if cursor_observed != current_observed || cursor.observed_sort_revision != current_sort_revision
    {
        return Err(Error::Validation {
            reason: format!(
                "{CURSOR_REVISION_MISMATCH}: cursor {cursor_observed:?}, current {current_observed:?}"
            ),
        });
    }
    Ok(())
}

pub fn read_pull_request_cache_filtered(
    snapshot: &Snapshot,
    scope: &PullRequestSyncScope,
    state: Option<PullRequestState>,
    after: Option<&PullRequestCacheCursor>,
) -> Result<PullRequestCacheSnapshot> {
    let now = current_unix_seconds()?;
    pull_request_sync::verify_ownership(snapshot, scope)?;
    let sync_state = pull_request_sync::find_state(snapshot, scope)?;
    let current_observed = sync_state.as_ref().map(|state| (state.generation, state.revision));
    let current_sort_revision = match sync_state {
        Some(_) => None,
        None => Some(pull_request::cache_revision(snapshot, &scope.provider_repository_id)?),
    };
    if let Some(cursor) = after {
        validate_cursor(cursor, scope, current_observed, current_sort_revision)?;
    }
    let page_rows = usize::try_from(PULL_REQUEST_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_owned() })?;
    let all_rows = pull_request::filter_views_for_provider_repository(
        snapshot,
        &scope.provider_repository_id,
    )?;
    let mut rows: Vec<&PullRequestFilterView> = all_rows
        .iter()
        .filter(|row| state.is_none_or(|wanted| row.state == wanted))
        .filter(|row| after.is_none_or(|cursor| after_cursor(row, cursor)))
        .collect();
    rows.sort_by(|left, right| cache_order(left, right));
    let has_more = rows.len() > page_rows;
    rows.truncate(page_rows);
    let next_cursor = if has_more {
        let last = rows
            .last()
            .ok_or_else(|| Error::Validation { reason: CURSOR_EMPTY_PAGE.to_owned() })?;
        Some(PullRequestCacheCursor::new(
            scope.clone(),
            current_observed,
            current_sort_revision,
            last.provider_updated_at,
            last.id.clone(),
        ))
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|row| pull_request::indexed(snapshot, &row.id)?.into_record())
        .collect::<Result<Vec<_>>>()?;
    let provider_kind = provider_account::find(snapshot, &scope.provider_account_id)?
        .ok_or_else(|| Error::Validation {
            reason: format!("{ACCOUNT_NOT_FOUND}: {}", scope.provider_account_id),
        })?
        .provider_kind;
    let needs_fact_refresh =
        repository_needs_fact_refresh(snapshot, &scope.provider_repository_id, provider_kind, now)?;
    Ok(PullRequestCacheSnapshot {
        scope: scope.clone(),
        items,
        state: sync_state,
        next_cursor,
        needs_fact_refresh,
    })
}

pub fn list_pull_request_cache_targets(
    snapshot: &Snapshot,
    after: Option<&PullRequestCacheTargetCursor>,
) -> Result<PullRequestCacheTargets> {
    let now = current_unix_seconds()?;
    let page_rows = usize::try_from(PROVIDER_REPOSITORY_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_owned() })?;
    let mut repositories: Vec<ProviderRepositoryRecord> =
        provider_repository::list_active(snapshot)?
            .into_iter()
            .filter(|repository| after.is_none_or(|cursor| repository.id > cursor.after_id))
            .collect();
    repositories.sort_by(|left, right| left.id.cmp(&right.id));
    let has_more = repositories.len() > page_rows;
    repositories.truncate(page_rows);
    let next_cursor = if has_more {
        let last = repositories
            .last()
            .ok_or_else(|| Error::Validation { reason: CURSOR_EMPTY_PAGE.to_owned() })?;
        Some(PullRequestCacheTargetCursor::new(last.id.clone()))
    } else {
        None
    };
    let mut accounts: BTreeMap<RecordId, ProviderAccountRecord> = BTreeMap::new();
    let targets = repositories
        .into_iter()
        .map(|repository| {
            let account = match accounts.entry(repository.provider_account_id.clone()) {
                Entry::Occupied(cached) => cached.into_mut(),
                Entry::Vacant(slot) => slot.insert(
                    provider_account::find(snapshot, &repository.provider_account_id)?.ok_or_else(
                        || Error::Validation {
                            reason: format!(
                                "{ACCOUNT_NOT_FOUND}: {}",
                                repository.provider_account_id
                            ),
                        },
                    )?,
                ),
            }
            .clone();
            let needs_fact_refresh = repository_needs_fact_refresh(
                snapshot,
                &repository.id,
                account.provider_kind,
                now,
            )?;
            Ok(PullRequestCacheTarget {
                provider_account_id: account.id,
                provider_repository_id: repository.id,
                provider_kind: account.provider_kind,
                deployment: account.deployment,
                host: account.host,
                remote_account_id: account.remote_account_id,
                remote_repository_id: repository.remote_repository_id,
                display_name: repository.display_name,
                full_path: repository.full_path,
                needs_fact_refresh,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(PullRequestCacheTargets { targets, next_cursor })
}
