use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::{DbNewProviderRepository, DbProviderRepository};
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::limits::PROVIDER_REPOSITORY_LIST_LIMIT;
use crate::sql::records::ProviderRepositoryRecord;
use crate::sql::tables::PROVIDER_REPOSITORY_TABLE;
use crate::sql::types::RecordId;

const UPSERT_OPERATION: &str = "provider_repository_upsert";
const LIST_OPERATION: &str = "provider_repository_list";
const FIND_OPERATION: &str = "provider_repository_find";
const KEY_OWNED_ELSEWHERE: &str =
    "provider repository natural key is already recorded against another record";

pub(crate) struct ProviderRepositoryRepository;

impl ProviderRepositoryRepository {
    pub(crate) fn upsert(
        conn: &mut SqliteConnection,
        record: &ProviderRepositoryRecord,
    ) -> Result<()> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        record.validated()?;
        let owner: Option<RecordId> = provider_repository_dsl::provider_repository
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

        let updated = diesel::update(provider_repository_dsl::provider_repository.find(&record.id))
            .set((
                provider_repository_dsl::provider_account_id.eq(&record.provider_account_id),
                provider_repository_dsl::remote_repository_id.eq(&record.remote_repository_id),
                provider_repository_dsl::display_name.eq(&record.display_name),
            ))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
            })?;
        if updated == 0 {
            diesel::insert_into(provider_repository_dsl::provider_repository)
                .values(DbNewProviderRepository::from_record(record))
                .execute(conn)
                .map_err(|error| {
                    map_backend_error(UPSERT_OPERATION, PROVIDER_REPOSITORY_TABLE, error)
                })?;
        }
        Ok(())
    }

    pub(crate) fn list_for_account(
        conn: &mut SqliteConnection,
        provider_account_id: &RecordId,
    ) -> Result<Vec<ProviderRepositoryRecord>> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        let rows: Vec<DbProviderRepository> = provider_repository_dsl::provider_repository
            .filter(provider_repository_dsl::provider_account_id.eq(provider_account_id))
            .select(DbProviderRepository::as_select())
            .order(provider_repository_dsl::display_name.asc())
            .limit(PROVIDER_REPOSITORY_LIST_LIMIT)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, PROVIDER_REPOSITORY_TABLE, error))?;
        Ok(rows.into_iter().map(DbProviderRepository::into_record).collect())
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;

        let row: Option<DbProviderRepository> = provider_repository_dsl::provider_repository
            .find(id)
            .select(DbProviderRepository::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, PROVIDER_REPOSITORY_TABLE, error))?;
        Ok(row.map(DbProviderRepository::into_record))
    }
}
