use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::{DbNewProviderAccount, DbProviderAccount};
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::limits::PROVIDER_ACCOUNT_LIST_LIMIT;
use crate::sql::records::ProviderAccountRecord;
use crate::sql::tables::PROVIDER_ACCOUNT_TABLE;
use crate::sql::types::{RecordId, StoredProviderKind};

const UPSERT_OPERATION: &str = "provider_account_upsert";
const LIST_OPERATION: &str = "provider_account_list";
const FIND_OPERATION: &str = "provider_account_find";
const KEY_OWNED_ELSEWHERE: &str =
    "provider account natural key is already recorded against another record";

pub(crate) struct ProviderAccountRepository;

impl ProviderAccountRepository {
    pub(crate) fn upsert(
        conn: &mut SqliteConnection,
        record: &ProviderAccountRecord,
    ) -> Result<()> {
        use crate::sql::schema::provider_account::dsl as provider_account_dsl;

        record.validated()?;
        let owner: Option<RecordId> = provider_account_dsl::provider_account
            .filter(provider_account_dsl::provider_kind.eq(record.provider_kind))
            .filter(provider_account_dsl::host.eq(&record.host))
            .filter(provider_account_dsl::remote_account_id.eq(&record.remote_account_id))
            .select(provider_account_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        if owner.is_some_and(|existing| existing != record.id) {
            return Err(Error::Validation {
                reason: format!("{KEY_OWNED_ELSEWHERE}: {}", bounded_value(&record.host)),
            });
        }

        let updated = diesel::update(provider_account_dsl::provider_account.find(&record.id))
            .set((
                provider_account_dsl::provider_kind.eq(record.provider_kind),
                provider_account_dsl::deployment.eq(record.deployment),
                provider_account_dsl::host.eq(&record.host),
                provider_account_dsl::remote_account_id.eq(&record.remote_account_id),
                provider_account_dsl::credential_reference.eq(&record.credential_reference),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        if updated == 0 {
            diesel::insert_into(provider_account_dsl::provider_account)
                .values(DbNewProviderAccount::from_record(record))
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
            .limit(PROVIDER_ACCOUNT_LIST_LIMIT)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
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

    pub(crate) fn find_by_natural_key(
        conn: &mut SqliteConnection,
        provider_kind: StoredProviderKind,
        host: &str,
        remote_account_id: &str,
    ) -> Result<Option<ProviderAccountRecord>> {
        use crate::sql::schema::provider_account::dsl as provider_account_dsl;

        let row: Option<DbProviderAccount> = provider_account_dsl::provider_account
            .filter(provider_account_dsl::provider_kind.eq(provider_kind))
            .filter(provider_account_dsl::host.eq(host))
            .filter(provider_account_dsl::remote_account_id.eq(remote_account_id))
            .select(DbProviderAccount::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?;
        Ok(row.map(DbProviderAccount::into_record))
    }
}
