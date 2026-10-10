// see NGG-226
use diesel::prelude::*;
use shared_errors::{Error, Result};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::sql::db_models::{
    DbProviderAccount, DbProviderRepository, DbPullRequest, DbPullRequestSyncState,
};
use crate::sql::error::{
    SqlTransactionError, bounded_value, list_limit_exceeded, unwrap_transaction,
};
use crate::sql::limits::{
    PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_REPOSITORY_LIST_LIMIT, PULL_REQUEST_LIST_LIMIT,
};
use crate::sql::pull_request_sync::{self, PullRequestSyncScope, PullRequestSyncState};
use crate::sql::records::{
    MAX_TEXT_FIELD_BYTES, ProviderAccountRecord, ProviderRepositoryRecord, PullRequestRecord,
    fold_login, validate_login, validate_provider_origin, validate_text_field,
};
use crate::sql::repositories::provider_repository::{
    ProviderRepositoryRepository, active_provider_repository,
};
use crate::sql::tables::{PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_TABLE};
use crate::sql::types::{
    CredentialReference, ProviderHost, PullRequestState, RecordId, StoredDeployment,
    StoredProviderKind,
};

pub const REGISTER_CACHE_OPERATION: &str = "pull_request_cache_register";
pub const REGISTER_ACCOUNT_OPERATION: &str = "provider_account_register";
pub const REBIND_ACCOUNT_OPERATION: &str = "pull_request_cache_rebind_account";
pub const READ_CACHE_OPERATION: &str = "pull_request_cache_read";
pub const LIST_TARGETS_OPERATION: &str = "pull_request_cache_list_targets";
pub const NEXT_CONFLICT_RETRY_OPERATION: &str = "pull_request_cache_next_conflict_retry";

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
        validate_provider_origin(&self.host, &self.origin)?;
        validate_text_field(&self.remote_account_id, MAX_TEXT_FIELD_BYTES)?;
        match &self.login {
            Some(login) => validate_login(login),
            None => Ok(()),
        }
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

fn repository_needs_fact_refresh(
    conn: &mut SqliteConnection,
    repository_id: &RecordId,
    provider_kind: StoredProviderKind,
    now: i64,
) -> diesel::QueryResult<bool> {
    use crate::sql::schema::pull_request::dsl as pr_dsl;

    let mut query =
        pr_dsl::pull_request.filter(pr_dsl::provider_repository_id.eq(repository_id)).into_boxed();
    query = match provider_kind {
        StoredProviderKind::GitHub => query.filter(
            pr_dsl::facts_refreshed_at.is_null().or(pr_dsl::state.eq(PullRequestState::Open).and(
                pr_dsl::has_conflict.is_null().and(
                    pr_dsl::conflict_attempt_head_oid.is_not_null().and(
                        pr_dsl::conflict_attempt_head_oid
                            .ne(pr_dsl::head_oid.nullable())
                            .or(pr_dsl::conflict_retry_after.is_null())
                            .or(pr_dsl::conflict_retry_after.le(now)),
                    ),
                ),
            )),
        ),
        StoredProviderKind::GitLab => {
            let open = pr_dsl::state.eq(PullRequestState::Open);
            let needs_refresh = pr_dsl::facts_refreshed_at
                .is_null()
                .or(pr_dsl::change_size_status.is_null())
                .or(pr_dsl::change_size_head_oid
                    .is_null()
                    .or(pr_dsl::change_size_head_oid.ne(pr_dsl::head_oid.nullable())))
                .or(pr_dsl::change_size_base_oid.is_null().and(pr_dsl::base_oid.is_not_null()))
                .or(pr_dsl::change_size_base_oid.is_not_null().and(pr_dsl::base_oid.is_null()))
                .or(pr_dsl::change_size_base_oid.ne(pr_dsl::base_oid))
                .or(pr_dsl::has_conflict.is_null().and(
                    pr_dsl::conflict_attempt_head_oid
                        .is_null()
                        .or(pr_dsl::conflict_attempt_head_oid.ne(pr_dsl::head_oid.nullable()))
                        .or(pr_dsl::conflict_retry_after.is_null())
                        .or(pr_dsl::conflict_retry_after.le(now)),
                ));
            query.filter(open.and(needs_refresh))
        }
    };
    diesel::select(diesel::dsl::exists(query)).get_result(conn)
}

pub fn next_conflict_retry_after(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
) -> Result<Option<i64>> {
    use crate::sql::schema::provider_repository::dsl as repo_dsl;
    use crate::sql::schema::pull_request::dsl as pr_dsl;

    let retry = pr_dsl::pull_request
        .inner_join(repo_dsl::provider_repository)
        .filter(active_provider_repository())
        .filter(repo_dsl::provider_account_id.eq(provider_account_id))
        .filter(pr_dsl::state.eq(PullRequestState::Open))
        .filter(pr_dsl::has_conflict.is_null())
        .filter(pr_dsl::conflict_attempt_head_oid.eq(pr_dsl::head_oid.nullable()))
        .order(pr_dsl::conflict_retry_after.asc())
        .select(pr_dsl::conflict_retry_after)
        .first::<Option<i64>>(connection)
        .optional()
        .map_err(|error| {
            crate::sql::error::map_backend_error(
                NEXT_CONFLICT_RETRY_OPERATION,
                PULL_REQUEST_TABLE,
                error,
            )
        })?;
    match retry {
        Some(Some(deadline)) => Ok(Some(deadline)),
        None => Ok(None),
        Some(None) => Ok(Some(current_unix_seconds()?)),
    }
}

pub fn register_provider_account(
    connection: &mut SqliteConnection,
    registration: &ProviderAccountRegistration,
) -> Result<ProviderAccountRecord> {
    registration.validated()?;
    unwrap_transaction(
        REGISTER_ACCOUNT_OPERATION,
        PROVIDER_ACCOUNT_TABLE,
        connection.transaction::<ProviderAccountRecord, SqlTransactionError, _>(|conn| {
            register_account(conn, registration)
        }),
    )
}

fn register_account(
    conn: &mut SqliteConnection,
    registration: &ProviderAccountRegistration,
) -> std::result::Result<ProviderAccountRecord, SqlTransactionError> {
    use crate::sql::schema::provider_account::dsl as account_dsl;

    let existing_account: Option<DbProviderAccount> = account_dsl::provider_account
        .filter(account_dsl::provider_kind.eq(registration.provider_kind))
        .filter(account_dsl::host.eq(&registration.host))
        .filter(account_dsl::origin.eq(&registration.origin))
        .filter(account_dsl::remote_account_id.eq(&registration.remote_account_id))
        .select(DbProviderAccount::as_select())
        .first(conn)
        .optional()?;
    let connected = registration.login.as_deref().map(fold_login);

    match existing_account {
        Some(existing) => {
            if existing.deployment != registration.deployment {
                return Err(SqlTransactionError::Domain(Error::Validation {
                    reason: format!(
                        "{DEPLOYMENT_MISMATCH}: existing {:?}, requested {:?}",
                        existing.deployment, registration.deployment
                    ),
                }));
            }
            if existing.credential_reference != registration.credential_reference {
                return Err(SqlTransactionError::Domain(Error::Validation {
                    reason: format!(
                        "{CREDENTIAL_REFERENCE_MISMATCH}: existing {}, requested {}",
                        bounded_value(&existing.credential_reference.to_string()),
                        bounded_value(&registration.credential_reference.to_string()),
                    ),
                }));
            }
            let mut recorded = existing.into_record();
            // see NGG-339: backfills a row written before migration 15,
            // which holds no login for a reviewer filter to compare.
            if connected.is_some() && recorded.login != connected {
                diesel::update(account_dsl::provider_account.find(&recorded.id))
                    .set(account_dsl::login.eq(connected.as_deref()))
                    .execute(conn)?;
                recorded.login = connected;
            }
            Ok(recorded)
        }
        None => {
            let account_count: i64 = account_dsl::provider_account.count().get_result(conn)?;
            if account_count >= PROVIDER_ACCOUNT_LIST_LIMIT {
                return Err(SqlTransactionError::Domain(list_limit_exceeded(
                    REGISTER_ACCOUNT_OPERATION,
                    PROVIDER_ACCOUNT_TABLE,
                    PROVIDER_ACCOUNT_LIST_LIMIT,
                )));
            }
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
            diesel::insert_into(account_dsl::provider_account)
                .values(DbProviderAccount::from_record(&new_account))
                .execute(conn)?;
            Ok(new_account)
        }
    }
}

pub fn register_pull_request_cache(
    connection: &mut SqliteConnection,
    registration: &PullRequestCacheRegistration,
) -> Result<RegisteredPullRequestCache> {
    registration.validated()?;
    let account_registration = registration.account();
    unwrap_transaction(
        REGISTER_CACHE_OPERATION,
        PROVIDER_ACCOUNT_TABLE,
        connection.immediate_transaction::<RegisteredPullRequestCache, SqlTransactionError, _>(
            |conn| {
                let account = register_account(conn, &account_registration)?;
                let repository = register_account_repository(
                    conn,
                    &account.id,
                    &registration.remote_repository_id,
                    &registration.display_name,
                    &registration.full_path,
                )?;

                Ok(RegisteredPullRequestCache { account, repository })
            },
        ),
    )
}

pub(crate) fn register_account_repository(
    conn: &mut SqliteConnection,
    account_id: &RecordId,
    remote_repository_id: &str,
    display_name: &str,
    full_path: &str,
) -> std::result::Result<ProviderRepositoryRecord, SqlTransactionError> {
    use crate::sql::schema::provider_repository::dsl as repo_dsl;

    let recorded_repository_id: Option<RecordId> = repo_dsl::provider_repository
        .filter(active_provider_repository())
        .filter(repo_dsl::provider_account_id.eq(account_id))
        .filter(repo_dsl::remote_repository_id.eq(remote_repository_id))
        .select(repo_dsl::id)
        .first(conn)
        .optional()?;

    // see NGG-344: one code path enforces both natural keys, so a
    // full_path owned elsewhere refuses in the domain, not the backend.
    let repository = ProviderRepositoryRecord {
        id: match recorded_repository_id {
            Some(recorded) => recorded,
            None => RecordId::generate()?,
        },
        provider_account_id: account_id.clone(),
        remote_repository_id: remote_repository_id.to_string(),
        display_name: display_name.to_string(),
        full_path: full_path.to_string(),
    };
    ProviderRepositoryRepository::upsert(conn, &repository)?;
    Ok(repository)
}

// see NGG-226: composition must revoke and join account before calling rebind
pub fn rebind_pull_request_cache_account(
    connection: &mut SqliteConnection,
    expected: &ProviderAccountRecord,
    replacement: &CredentialReference,
) -> Result<ProviderAccountRecord> {
    expected.validated()?;
    unwrap_transaction(
        REBIND_ACCOUNT_OPERATION,
        PROVIDER_ACCOUNT_TABLE,
        connection.transaction::<ProviderAccountRecord, SqlTransactionError, _>(|conn| {
            use crate::sql::schema::provider_account::dsl as account_dsl;

            let existing: Option<DbProviderAccount> = account_dsl::provider_account
                .find(&expected.id)
                .select(DbProviderAccount::as_select())
                .first(conn)
                .optional()?;

            let actual = match existing {
                Some(row) => row.into_record(),
                None => {
                    return Err(SqlTransactionError::Domain(Error::Validation {
                        reason: format!("{ACCOUNT_NOT_FOUND}: {}", expected.id),
                    }));
                }
            };

            if actual != *expected {
                return Err(SqlTransactionError::Domain(Error::Validation {
                    reason: format!("{REBIND_RECORD_MISMATCH}: id {}", expected.id),
                }));
            }

            diesel::update(account_dsl::provider_account.find(&expected.id))
                .set(account_dsl::credential_reference.eq(replacement))
                .execute(conn)?;

            let mut rebound = actual;
            rebound.credential_reference = replacement.clone();
            Ok(rebound)
        }),
    )
}

pub fn read_pull_request_cache(
    connection: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
    after: Option<&PullRequestCacheCursor>,
) -> Result<PullRequestCacheSnapshot> {
    read_pull_request_cache_filtered(connection, scope, None, after)
}

pub fn read_pull_request_cache_filtered(
    connection: &mut SqliteConnection,
    scope: &PullRequestSyncScope,
    state: Option<PullRequestState>,
    after: Option<&PullRequestCacheCursor>,
) -> Result<PullRequestCacheSnapshot> {
    let now = current_unix_seconds()?;
    unwrap_transaction(
        READ_CACHE_OPERATION,
        PULL_REQUEST_TABLE,
        connection.transaction::<PullRequestCacheSnapshot, SqlTransactionError, _>(|conn| {
            use crate::sql::schema::provider_account::dsl as account_dsl;
            use crate::sql::schema::pull_request::dsl as pr_dsl;
            use crate::sql::schema::pull_request_sync_state::dsl as sync_dsl;

            pull_request_sync::verify_ownership(conn, READ_CACHE_OPERATION, scope)?;

            let sync_state: Option<PullRequestSyncState> = sync_dsl::pull_request_sync_state
                .filter(sync_dsl::provider_repository_id.eq(&scope.provider_repository_id))
                .select(DbPullRequestSyncState::as_select())
                .first(conn)
                .optional()?
                .map(DbPullRequestSyncState::into_record)
                .transpose()
                .map_err(SqlTransactionError::Domain)?;

            let current_observed =
                sync_state.as_ref().map(|state| (state.generation, state.revision));
            let current_sort_revision = if sync_state.is_none() {
                Some(sort_key_revision(conn, &scope.provider_repository_id)?)
            } else {
                None
            };

            if let Some(cursor) = after {
                if cursor.scope != *scope {
                    return Err(SqlTransactionError::Domain(Error::Validation {
                        reason: format!(
                            "{CURSOR_SCOPE_MISMATCH}: cursor {:?}, requested {:?}",
                            cursor.scope, scope
                        ),
                    }));
                }
                let cursor_observed = match (cursor.observed_generation, cursor.observed_revision) {
                    (Some(generation), Some(revision)) => Some((generation, revision)),
                    (None, None) => None,
                    _ => {
                        return Err(SqlTransactionError::Domain(Error::Validation {
                            reason: CURSOR_REVISION_MISMATCH.to_string(),
                        }));
                    }
                };
                if cursor_observed != current_observed
                    || cursor.observed_sort_revision != current_sort_revision
                {
                    return Err(SqlTransactionError::Domain(Error::Validation {
                        reason: format!(
                            "{CURSOR_REVISION_MISMATCH}: cursor {:?}, current {:?}",
                            cursor_observed, current_observed
                        ),
                    }));
                }
            }

            let page_rows = usize::try_from(PULL_REQUEST_LIST_LIMIT).map_err(|_| {
                SqlTransactionError::Domain(Error::Validation {
                    reason: PAGE_LIMIT_UNREPRESENTABLE.to_owned(),
                })
            })?;
            let query_limit = PULL_REQUEST_LIST_LIMIT + 1;
            let mut query = pr_dsl::pull_request
                .filter(pr_dsl::provider_repository_id.eq(&scope.provider_repository_id))
                .into_boxed();

            if let Some(state) = state {
                query = query.filter(pr_dsl::state.eq(state));
            }

            if let Some(cursor) = after {
                query = match cursor.last_provider_updated_at {
                    Some(updated_at) => query.filter(
                        pr_dsl::provider_updated_at
                            .lt(Some(updated_at))
                            .or(pr_dsl::provider_updated_at
                                .eq(Some(updated_at))
                                .and(pr_dsl::id.gt(&cursor.last_id)))
                            .or(pr_dsl::provider_updated_at.is_null()),
                    ),
                    None => query.filter(
                        pr_dsl::provider_updated_at.is_null().and(pr_dsl::id.gt(&cursor.last_id)),
                    ),
                };
            }

            let mut rows: Vec<DbPullRequest> = query
                .order(pr_dsl::provider_updated_at.desc())
                .then_order_by(pr_dsl::id.asc())
                .limit(query_limit)
                .select(DbPullRequest::as_select())
                .load(conn)?;

            let has_more = rows.len() > page_rows;
            if has_more {
                rows.truncate(page_rows);
            }

            let next_cursor = if has_more {
                let last = rows.last().ok_or_else(|| {
                    SqlTransactionError::Domain(Error::Validation {
                        reason: CURSOR_EMPTY_PAGE.to_string(),
                    })
                })?;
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

            let mut items = Vec::with_capacity(rows.len());
            for row in rows {
                let record = row.into_record().map_err(SqlTransactionError::Domain)?;
                items.push(record);
            }

            let provider_kind: StoredProviderKind = account_dsl::provider_account
                .find(&scope.provider_account_id)
                .select(account_dsl::provider_kind)
                .first(conn)?;
            let needs_fact_refresh = repository_needs_fact_refresh(
                conn,
                &scope.provider_repository_id,
                provider_kind,
                now,
            )?;
            let refresh_pending: bool = diesel::select(diesel::dsl::exists(
                sync_dsl::pull_request_sync_state
                    .filter(sync_dsl::provider_repository_id.eq(&scope.provider_repository_id))
                    .filter(sync_dsl::fact_refresh_pending.eq(true)),
            ))
            .get_result(conn)?;

            Ok(PullRequestCacheSnapshot {
                scope: scope.clone(),
                items,
                state: sync_state,
                next_cursor,
                needs_fact_refresh: needs_fact_refresh || refresh_pending,
            })
        }),
    )
}

fn sort_key_revision(
    conn: &mut SqliteConnection,
    provider_repository_id: &RecordId,
) -> std::result::Result<i64, SqlTransactionError> {
    use crate::sql::schema::pull_request_cache_revision::dsl as revision_dsl;

    let revision: i64 = revision_dsl::pull_request_cache_revision
        .find(provider_repository_id)
        .select(revision_dsl::revision)
        .first(conn)?;
    Ok(revision)
}

pub fn list_pull_request_cache_targets(
    connection: &mut SqliteConnection,
    after: Option<&PullRequestCacheTargetCursor>,
) -> Result<PullRequestCacheTargets> {
    let now = current_unix_seconds()?;
    unwrap_transaction(
        LIST_TARGETS_OPERATION,
        PROVIDER_REPOSITORY_TABLE,
        connection.transaction::<PullRequestCacheTargets, SqlTransactionError, _>(|conn| {
            use crate::sql::schema::provider_account::dsl as account_dsl;
            use crate::sql::schema::provider_repository::dsl as repo_dsl;
            use crate::sql::schema::pull_request_sync_state::dsl as sync_dsl;

            let page_rows = usize::try_from(PROVIDER_REPOSITORY_LIST_LIMIT).map_err(|_| {
                SqlTransactionError::Domain(Error::Validation {
                    reason: PAGE_LIMIT_UNREPRESENTABLE.to_owned(),
                })
            })?;
            let query_limit = PROVIDER_REPOSITORY_LIST_LIMIT + 1;
            let mut query = repo_dsl::provider_repository
                .inner_join(account_dsl::provider_account)
                .filter(active_provider_repository())
                .into_boxed();

            if let Some(cursor) = after {
                query = query.filter(repo_dsl::id.gt(&cursor.after_id));
            }

            let mut rows: Vec<(DbProviderRepository, DbProviderAccount)> = query
                .order(repo_dsl::id.asc())
                .limit(query_limit)
                .select((DbProviderRepository::as_select(), DbProviderAccount::as_select()))
                .load(conn)?;

            let has_more = rows.len() > page_rows;
            if has_more {
                rows.truncate(page_rows);
            }

            let next_cursor = if has_more {
                let last = rows.last().ok_or_else(|| {
                    SqlTransactionError::Domain(Error::Validation {
                        reason: CURSOR_EMPTY_PAGE.to_string(),
                    })
                })?;
                Some(PullRequestCacheTargetCursor::new(last.0.id.clone()))
            } else {
                None
            };

            let targets = rows
                .into_iter()
                .map(|(repo, account)| {
                    let needs_fact_refresh =
                        repository_needs_fact_refresh(conn, &repo.id, account.provider_kind, now)?;
                    let refresh_pending: bool = diesel::select(diesel::dsl::exists(
                        sync_dsl::pull_request_sync_state
                            .filter(sync_dsl::provider_repository_id.eq(&repo.id))
                            .filter(sync_dsl::fact_refresh_pending.eq(true)),
                    ))
                    .get_result(conn)?;
                    Ok(PullRequestCacheTarget {
                        provider_account_id: account.id,
                        provider_repository_id: repo.id,
                        provider_kind: account.provider_kind,
                        deployment: account.deployment,
                        host: account.host,
                        remote_account_id: account.remote_account_id,
                        remote_repository_id: repo.remote_repository_id,
                        display_name: repo.display_name,
                        full_path: repo.full_path,
                        needs_fact_refresh: needs_fact_refresh || refresh_pending,
                    })
                })
                .collect::<std::result::Result<Vec<_>, diesel::result::Error>>()?;

            Ok(PullRequestCacheTargets { targets, next_cursor })
        }),
    )
}
