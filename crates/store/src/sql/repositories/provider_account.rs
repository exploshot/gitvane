use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::DbProviderAccount;
use crate::sql::error::{bounded_value, list_limit_exceeded, map_backend_error, write_transaction};
use crate::sql::limits::{
    LIST_OVERFLOW_PROBE_ROWS, PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_PER_HOST_LIMIT,
};
use crate::sql::records::{ProviderAccountRecord, fold_login, validate_provider_origin};
use crate::sql::tables::PROVIDER_ACCOUNT_TABLE;
use crate::sql::types::{ProviderHost, RecordId, StoredProviderKind};

const UPSERT_OPERATION: &str = "provider_account_upsert";
const LIST_OPERATION: &str = "provider_account_list";
const FIND_OPERATION: &str = "provider_account_find";
const CONFORMANCE_OPERATION: &str = "provider_account_host_conformance";
const KEY_OWNED_ELSEWHERE: &str =
    "provider account natural key is already recorded against another record";
const HOST_NOT_NORMALIZED: &str = "stored provider account host is not normalized";
const ACCOUNT_LIMIT_EXCEEDED: &str = "provider account count exceeds configured limit";

pub(crate) struct ProviderAccountRepository;

impl ProviderAccountRepository {
    // see NGG-344: the host column predates ProviderHost, so a row the type
    // cannot hold is named here instead of failing every read of the table.
    pub(crate) fn verify_host_conformance(conn: &mut SqliteConnection) -> Result<()> {
        use crate::sql::schema::provider_account::dsl as provider_account_dsl;

        let stored = provider_account_dsl::provider_account
            .select((
                provider_account_dsl::id,
                provider_account_dsl::host,
                provider_account_dsl::origin,
            ))
            .load_iter::<(RecordId, String, String), _>(conn)
            .map_err(|error| {
                map_backend_error(CONFORMANCE_OPERATION, PROVIDER_ACCOUNT_TABLE, error)
            })?;
        for row in stored {
            let (id, host, origin) = row.map_err(|error| {
                map_backend_error(CONFORMANCE_OPERATION, PROVIDER_ACCOUNT_TABLE, error)
            })?;
            let normalized = ProviderHost::parse(&host)
                .map_err(|error| non_conforming_host(&id, &host, &error.to_string()))?;
            if normalized.as_str() != host {
                return Err(non_conforming_host(&id, &host, HOST_NOT_NORMALIZED));
            }
            validate_provider_origin(&normalized, &origin)
                .map_err(|error| non_conforming_host(&id, &host, &error.to_string()))?;
        }
        Ok(())
    }

    pub(crate) fn upsert(
        conn: &mut SqliteConnection,
        record: &ProviderAccountRecord,
    ) -> Result<()> {
        record.validated()?;
        let record = ProviderAccountRecord {
            login: record.login.as_deref().map(fold_login),
            ..record.clone()
        };
        write_transaction(conn, UPSERT_OPERATION, PROVIDER_ACCOUNT_TABLE, |conn| {
            Self::upsert_in_transaction(conn, &record)
        })
    }

    fn upsert_in_transaction(
        conn: &mut SqliteConnection,
        record: &ProviderAccountRecord,
    ) -> Result<()> {
        use crate::sql::schema::provider_account::dsl as provider_account_dsl;

        let owner: Option<RecordId> = provider_account_dsl::provider_account
            .filter(provider_account_dsl::provider_kind.eq(record.provider_kind))
            .filter(provider_account_dsl::host.eq(&record.host))
            .filter(provider_account_dsl::origin.eq(&record.origin))
            .filter(provider_account_dsl::remote_account_id.eq(&record.remote_account_id))
            .select(provider_account_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        if owner.is_some_and(|existing| existing != record.id) {
            return Err(Error::Validation {
                reason: format!("{KEY_OWNED_ELSEWHERE}: {}", bounded_value(record.host.as_str())),
            });
        }

        let updated = diesel::update(provider_account_dsl::provider_account.find(&record.id))
            .set((
                provider_account_dsl::provider_kind.eq(record.provider_kind),
                provider_account_dsl::deployment.eq(record.deployment),
                provider_account_dsl::host.eq(&record.host),
                provider_account_dsl::origin.eq(&record.origin),
                provider_account_dsl::remote_account_id.eq(&record.remote_account_id),
                provider_account_dsl::credential_reference.eq(&record.credential_reference),
                provider_account_dsl::login.eq(record.login.as_deref()),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        if updated == 0 {
            let account_count: i64 =
                provider_account_dsl::provider_account.count().get_result(conn).map_err(
                    |error| map_backend_error(UPSERT_OPERATION, PROVIDER_ACCOUNT_TABLE, error),
                )?;
            if account_count >= PROVIDER_ACCOUNT_LIST_LIMIT {
                return Err(Error::Store {
                    operation: UPSERT_OPERATION,
                    table: PROVIDER_ACCOUNT_TABLE.to_string(),
                    detail: ACCOUNT_LIMIT_EXCEEDED.to_string(),
                });
            }
            diesel::insert_into(provider_account_dsl::provider_account)
                .values(DbProviderAccount::from_record(record))
                .execute(conn)
                .map_err(|error| {
                    map_backend_error(UPSERT_OPERATION, PROVIDER_ACCOUNT_TABLE, error)
                })?;
        }
        Ok(())
    }

    pub(crate) fn list(conn: &mut SqliteConnection) -> Result<Vec<ProviderAccountRecord>> {
        use crate::sql::schema::provider_account::dsl as provider_account_dsl;

        let rows: Vec<DbProviderAccount> = provider_account_dsl::provider_account
            .select(DbProviderAccount::as_select())
            .order(provider_account_dsl::host.asc())
            .limit(PROVIDER_ACCOUNT_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        if rows.len() > PROVIDER_ACCOUNT_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(
                LIST_OPERATION,
                PROVIDER_ACCOUNT_TABLE,
                PROVIDER_ACCOUNT_LIST_LIMIT,
            ));
        }
        Ok(rows.into_iter().map(DbProviderAccount::into_record).collect())
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<ProviderAccountRecord>> {
        use crate::sql::schema::provider_account::dsl as provider_account_dsl;

        let row: Option<DbProviderAccount> = provider_account_dsl::provider_account
            .find(id)
            .select(DbProviderAccount::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        Ok(row.map(DbProviderAccount::into_record))
    }

    // see NGG-344: multiple accounts share UNIQUE(provider_kind, host,
    // remote_account_id), so a host may resolve to several connected
    // accounts; callers must treat more than one as ambiguous, never pick.
    pub(crate) fn find_all_by_host(
        conn: &mut SqliteConnection,
        host: &ProviderHost,
    ) -> Result<Vec<ProviderAccountRecord>> {
        use crate::sql::schema::provider_account::dsl as provider_account_dsl;

        let rows: Vec<DbProviderAccount> = provider_account_dsl::provider_account
            .filter(provider_account_dsl::host.eq(host))
            .select(DbProviderAccount::as_select())
            .order(provider_account_dsl::id.asc())
            .limit(PROVIDER_ACCOUNT_PER_HOST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| map_backend_error(FIND_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        if rows.len() > PROVIDER_ACCOUNT_PER_HOST_LIMIT as usize {
            return Err(list_limit_exceeded(
                FIND_OPERATION,
                PROVIDER_ACCOUNT_TABLE,
                PROVIDER_ACCOUNT_PER_HOST_LIMIT,
            ));
        }
        Ok(rows.into_iter().map(DbProviderAccount::into_record).collect())
    }

    pub(crate) fn find_by_natural_key(
        conn: &mut SqliteConnection,
        provider_kind: StoredProviderKind,
        host: &ProviderHost,
        origin: &str,
        remote_account_id: &str,
    ) -> Result<Option<ProviderAccountRecord>> {
        use crate::sql::schema::provider_account::dsl as provider_account_dsl;

        let row: Option<DbProviderAccount> = provider_account_dsl::provider_account
            .filter(provider_account_dsl::provider_kind.eq(provider_kind))
            .filter(provider_account_dsl::host.eq(host))
            .filter(provider_account_dsl::origin.eq(origin))
            .filter(provider_account_dsl::remote_account_id.eq(remote_account_id))
            .select(DbProviderAccount::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        Ok(row.map(DbProviderAccount::into_record))
    }
}

fn non_conforming_host(id: &RecordId, host: &str, detail: &str) -> Error {
    Error::Validation { reason: format!("{detail}: id {id}, host {}", bounded_value(host)) }
}
