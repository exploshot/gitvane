use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::DbRepositoryProviderLink;
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::records::RepositoryProviderLinkRecord;
use crate::sql::tables::REPOSITORY_PROVIDER_LINK_TABLE;
use crate::sql::types::RecordId;

const UPSERT_OPERATION: &str = "repository_provider_link_upsert";
const FIND_OPERATION: &str = "repository_provider_link_find";
const LOCAL_KEY_OWNED_ELSEWHERE: &str =
    "local repository is already linked to a different provider repository";
const PROVIDER_KEY_OWNED_ELSEWHERE: &str =
    "provider repository is already linked to a different local repository";
const DELETE_OPERATION: &str = "repository_provider_link_delete";
#[cfg(feature = "test-support")]
const TEST_DELETE_OPERATION: &str = "repository_provider_link_test_delete";

pub(crate) struct RepositoryProviderLinkRepository;

impl RepositoryProviderLinkRepository {
    #[cfg(feature = "test-support")]
    pub(crate) fn delete_by_local_repository(
        conn: &mut SqliteConnection,
        local_repository_id: &RecordId,
    ) -> Result<usize> {
        use crate::sql::schema::repository_provider_link::dsl as link_dsl;

        diesel::delete(
            link_dsl::repository_provider_link
                .filter(link_dsl::local_repository_id.eq(local_repository_id)),
        )
        .execute(conn)
        .map_err(|error| {
            map_backend_error(TEST_DELETE_OPERATION, REPOSITORY_PROVIDER_LINK_TABLE, error)
        })
    }

    pub(crate) fn delete_by_provider_repository(
        conn: &mut SqliteConnection,
        provider_repository_id: &RecordId,
        link_id: &RecordId,
        local_repository_id: &RecordId,
    ) -> Result<usize> {
        use crate::sql::schema::repository_provider_link::dsl as link_dsl;

        diesel::delete(
            link_dsl::repository_provider_link
                .filter(link_dsl::provider_repository_id.eq(provider_repository_id))
                .filter(link_dsl::id.eq(link_id))
                .filter(link_dsl::local_repository_id.eq(local_repository_id)),
        )
        .execute(conn)
        .map_err(|error| map_backend_error(DELETE_OPERATION, REPOSITORY_PROVIDER_LINK_TABLE, error))
    }

    pub(crate) fn upsert(
        conn: &mut SqliteConnection,
        record: &RepositoryProviderLinkRecord,
    ) -> Result<()> {
        use crate::sql::schema::repository_provider_link::dsl as link_dsl;

        record.validated()?;

        let local_owner: Option<RecordId> = link_dsl::repository_provider_link
            .filter(link_dsl::local_repository_id.eq(&record.local_repository_id))
            .select(link_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, REPOSITORY_PROVIDER_LINK_TABLE, error)
            })?;
        if local_owner.is_some_and(|existing| existing != record.id) {
            return Err(Error::Validation {
                reason: format!(
                    "{LOCAL_KEY_OWNED_ELSEWHERE}: {}",
                    bounded_value(record.local_repository_id.as_str())
                ),
            });
        }

        let provider_owner: Option<RecordId> = link_dsl::repository_provider_link
            .filter(link_dsl::provider_repository_id.eq(&record.provider_repository_id))
            .select(link_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, REPOSITORY_PROVIDER_LINK_TABLE, error)
            })?;
        if provider_owner.is_some_and(|existing| existing != record.id) {
            return Err(Error::Validation {
                reason: format!(
                    "{PROVIDER_KEY_OWNED_ELSEWHERE}: {}",
                    bounded_value(record.provider_repository_id.as_str())
                ),
            });
        }

        let updated = diesel::update(link_dsl::repository_provider_link.find(&record.id))
            .set((
                link_dsl::local_repository_id.eq(&record.local_repository_id),
                link_dsl::provider_repository_id.eq(&record.provider_repository_id),
                link_dsl::updated_at.eq(record.updated_at),
            ))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, REPOSITORY_PROVIDER_LINK_TABLE, error)
            })?;
        if updated == 0 {
            diesel::insert_into(link_dsl::repository_provider_link)
                .values(DbRepositoryProviderLink::from_record(record))
                .execute(conn)
                .map_err(|error| {
                    map_backend_error(UPSERT_OPERATION, REPOSITORY_PROVIDER_LINK_TABLE, error)
                })?;
        }
        Ok(())
    }

    pub(crate) fn find_by_local_repository(
        conn: &mut SqliteConnection,
        local_repository_id: &RecordId,
    ) -> Result<Option<RepositoryProviderLinkRecord>> {
        use crate::sql::schema::repository_provider_link::dsl as link_dsl;

        let row: Option<DbRepositoryProviderLink> = link_dsl::repository_provider_link
            .filter(link_dsl::local_repository_id.eq(local_repository_id))
            .select(DbRepositoryProviderLink::as_select())
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(FIND_OPERATION, REPOSITORY_PROVIDER_LINK_TABLE, error)
            })?;
        Ok(row.map(DbRepositoryProviderLink::into_record))
    }

    pub(crate) fn find_by_provider_repository(
        conn: &mut SqliteConnection,
        provider_repository_id: &RecordId,
    ) -> Result<Option<RepositoryProviderLinkRecord>> {
        use crate::sql::schema::repository_provider_link::dsl as link_dsl;

        let row: Option<DbRepositoryProviderLink> = link_dsl::repository_provider_link
            .filter(link_dsl::provider_repository_id.eq(provider_repository_id))
            .select(DbRepositoryProviderLink::as_select())
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(FIND_OPERATION, REPOSITORY_PROVIDER_LINK_TABLE, error)
            })?;
        Ok(row.map(DbRepositoryProviderLink::into_record))
    }
}
