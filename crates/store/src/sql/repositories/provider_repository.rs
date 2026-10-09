use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::{Bool, Text};
use shared_errors::{Error, Result};

use crate::sql::db_models::DbProviderRepository;
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::limits::PROVIDER_REPOSITORY_LIST_LIMIT;
use crate::sql::records::{
    ProviderRepositoryHistoryRecord, ProviderRepositoryListing, ProviderRepositoryRecord,
};
use crate::sql::tables::PROVIDER_REPOSITORY_TABLE;
use crate::sql::types::RecordId;

const UPSERT_OPERATION: &str = "provider_repository_upsert";
const LIST_OPERATION: &str = "provider_repository_list";
const FIND_OPERATION: &str = "provider_repository_find";
const FIND_HISTORY_OPERATION: &str = "provider_repository_find_history";
const FIND_BY_FULL_PATH_OPERATION: &str = "provider_repository_find_by_full_path";
const FIND_BY_ACCOUNTS_AND_FULL_PATH_OPERATION: &str =
    "provider_repository_find_by_accounts_and_full_path";
const SUPERSEDE_OPERATION: &str = "provider_repository_supersede";
const RENAME_TARGET_NOT_FOUND: &str = "provider repository to rename is not recorded";
const SUPERSEDE_TARGET_NOT_FOUND: &str = "provider repository to supersede is not active";
const KEY_OWNED_ELSEWHERE: &str =
    "provider repository natural key is already recorded against another record";
const FULL_PATH_OWNED_ELSEWHERE: &str =
    "provider repository full path is already recorded against another record";
const PAGE_LIMIT_UNREPRESENTABLE: &str = "provider repository page limit is unrepresentable";
const FULL_PATH_NOCASE_COMPARISON: &str = "provider_repository.full_path COLLATE NOCASE = ";
const ACTIVE_PROVIDER_REPOSITORY_SQL: &str = "provider_repository.superseded = 0";

pub(crate) fn active_provider_repository() -> diesel::expression::SqlLiteral<Bool> {
    sql::<Bool>(ACTIVE_PROVIDER_REPOSITORY_SQL)
}

pub(crate) struct ProviderRepositoryRepository;

impl ProviderRepositoryRepository {
    pub(crate) fn upsert(
        conn: &mut SqliteConnection,
        record: &ProviderRepositoryRecord,
    ) -> Result<()> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        record.validated()?;
        let prior_superseded: Option<bool> = provider_repository_dsl::provider_repository
            .find(&record.id)
            .select(provider_repository_dsl::superseded)
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?;
        if prior_superseded == Some(true) {
            return Err(Error::ProviderRepositoryIdentityChanged {
                full_path: record.full_path.clone(),
            });
        }
        let owner: Option<RecordId> = provider_repository_dsl::provider_repository
            .filter(active_provider_repository())
            .filter(provider_repository_dsl::provider_account_id.eq(&record.provider_account_id))
            .filter(provider_repository_dsl::remote_repository_id.eq(&record.remote_repository_id))
            .select(provider_repository_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?;
        if owner.is_some_and(|existing| existing != record.id) {
            return Err(Error::Validation {
                reason: format!(
                    "{KEY_OWNED_ELSEWHERE}: {}",
                    bounded_value(&record.remote_repository_id)
                ),
            });
        }

        let full_path_owners: Vec<RecordId> = provider_repository_dsl::provider_repository
            .filter(active_provider_repository())
            .filter(provider_repository_dsl::provider_account_id.eq(&record.provider_account_id))
            .filter(sql::<Bool>(FULL_PATH_NOCASE_COMPARISON).bind::<Text, _>(&record.full_path))
            .select(provider_repository_dsl::id)
            .load(conn)
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?;
        if full_path_owners.iter().any(|existing| existing != &record.id) {
            return Err(Error::Validation {
                reason: format!(
                    "{FULL_PATH_OWNED_ELSEWHERE}: {}",
                    bounded_value(&record.full_path)
                ),
            });
        }

        let updated = diesel::update(provider_repository_dsl::provider_repository.find(&record.id))
            .set((
                provider_repository_dsl::provider_account_id.eq(&record.provider_account_id),
                provider_repository_dsl::remote_repository_id.eq(&record.remote_repository_id),
                provider_repository_dsl::display_name.eq(&record.display_name),
                provider_repository_dsl::full_path.eq(&record.full_path),
            ))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?;
        if updated == 0 {
            diesel::insert_into(provider_repository_dsl::provider_repository)
                .values(DbProviderRepository::from_record(record))
                .execute(conn)
                .map_err(|error| {
                    map_backend_error(UPSERT_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
                })?;
        }
        Ok(())
    }

    pub(crate) fn rename(
        conn: &mut SqliteConnection,
        provider_account_id: &RecordId,
        remote_repository_id: &str,
        full_path: &str,
    ) -> Result<ProviderRepositoryRecord> {
        let recorded = Self::find_by_account_and_remote_repository_id(
            conn,
            provider_account_id,
            remote_repository_id,
        )?
        .ok_or_else(|| Error::RecordNotFound {
            table: PROVIDER_REPOSITORY_TABLE,
            detail: format!("{RENAME_TARGET_NOT_FOUND}: {}", bounded_value(remote_repository_id)),
        })?;
        let renamed = ProviderRepositoryRecord {
            display_name: full_path.to_owned(),
            full_path: full_path.to_owned(),
            ..recorded
        };
        Self::upsert(conn, &renamed)?;
        Ok(renamed)
    }

    pub(crate) fn supersede(conn: &mut SqliteConnection, id: &RecordId) -> Result<()> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        let updated = diesel::update(
            provider_repository_dsl::provider_repository
                .filter(provider_repository_dsl::id.eq(id))
                .filter(active_provider_repository()),
        )
        .set(provider_repository_dsl::superseded.eq(true))
        .execute(conn)
        .map_err(|error| {
            map_backend_error(SUPERSEDE_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
        })?;
        if updated == 0 {
            return Err(Error::RecordNotFound {
                table: PROVIDER_REPOSITORY_TABLE,
                detail: SUPERSEDE_TARGET_NOT_FOUND.to_owned(),
            });
        }
        Ok(())
    }

    pub(crate) fn list_for_account(
        conn: &mut SqliteConnection,
        provider_account_id: &RecordId,
    ) -> Result<ProviderRepositoryListing> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        let page_rows = usize::try_from(PROVIDER_REPOSITORY_LIST_LIMIT)
            .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_owned() })?;
        let mut rows: Vec<DbProviderRepository> = provider_repository_dsl::provider_repository
            .filter(active_provider_repository())
            .filter(provider_repository_dsl::provider_account_id.eq(provider_account_id))
            .select(DbProviderRepository::as_select())
            .order(provider_repository_dsl::display_name.asc())
            .limit(PROVIDER_REPOSITORY_LIST_LIMIT + 1)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, PROVIDER_REPOSITORY_TABLE, error))?;
        let has_more = rows.len() > page_rows;
        if has_more {
            rows.truncate(page_rows);
        }
        Ok(ProviderRepositoryListing {
            repositories: rows.into_iter().map(DbProviderRepository::into_record).collect(),
            has_more,
        })
    }

    pub(crate) fn find_by_account_and_full_path(
        conn: &mut SqliteConnection,
        provider_account_id: &RecordId,
        full_path: &str,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        let mut rows: Vec<DbProviderRepository> = provider_repository_dsl::provider_repository
            .filter(active_provider_repository())
            .filter(provider_repository_dsl::provider_account_id.eq(provider_account_id))
            .filter(sql::<Bool>(FULL_PATH_NOCASE_COMPARISON).bind::<Text, _>(full_path))
            .select(DbProviderRepository::as_select())
            .limit(2)
            .load(conn)
            .map_err(|error| {
                map_backend_error(FIND_BY_FULL_PATH_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?;
        if rows.len() == 1 {
            Ok(rows.pop().map(DbProviderRepository::into_record))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn find_by_accounts_and_full_path(
        conn: &mut SqliteConnection,
        provider_account_ids: &[RecordId],
        full_path: &str,
    ) -> Result<Vec<ProviderRepositoryRecord>> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        if provider_account_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<DbProviderRepository> = provider_repository_dsl::provider_repository
            .filter(active_provider_repository())
            .filter(provider_repository_dsl::provider_account_id.eq_any(provider_account_ids))
            .filter(sql::<Bool>(FULL_PATH_NOCASE_COMPARISON).bind::<Text, _>(full_path))
            .select(DbProviderRepository::as_select())
            .load(conn)
            .map_err(|error| {
                map_backend_error(
                    FIND_BY_ACCOUNTS_AND_FULL_PATH_OPERATION,
                    PROVIDER_REPOSITORY_TABLE,
                    error,
                )
            })?;
        Ok(rows.into_iter().map(DbProviderRepository::into_record).collect())
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        let row: Option<DbProviderRepository> = provider_repository_dsl::provider_repository
            .find(id)
            .filter(active_provider_repository())
            .select(DbProviderRepository::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, PROVIDER_REPOSITORY_TABLE, error))?;
        Ok(row.map(DbProviderRepository::into_record))
    }

    pub(crate) fn find_history(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<ProviderRepositoryHistoryRecord>> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        let row: Option<DbProviderRepository> = provider_repository_dsl::provider_repository
            .find(id)
            .select(DbProviderRepository::as_select())
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(FIND_HISTORY_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?;
        Ok(row.map(|row| ProviderRepositoryHistoryRecord {
            superseded: row.superseded,
            repository: row.into_record(),
        }))
    }

    pub(crate) fn find_by_account_and_remote_repository_id(
        conn: &mut SqliteConnection,
        provider_account_id: &RecordId,
        remote_repository_id: &str,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        const FIND_BY_REMOTE_ID_OPERATION: &str = "provider_repository_find_by_remote_id";
        let row: Option<DbProviderRepository> = provider_repository_dsl::provider_repository
            .filter(active_provider_repository())
            .filter(provider_repository_dsl::provider_account_id.eq(provider_account_id))
            .filter(provider_repository_dsl::remote_repository_id.eq(remote_repository_id))
            .select(DbProviderRepository::as_select())
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(FIND_BY_REMOTE_ID_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?;
        Ok(row.map(DbProviderRepository::into_record))
    }
}
