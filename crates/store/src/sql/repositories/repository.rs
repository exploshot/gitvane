use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::DbRepository;
use crate::sql::error::{bounded_value, list_limit_exceeded, map_backend_error};
use crate::sql::limits::{LIST_OVERFLOW_PROBE_ROWS, REPOSITORY_LIST_LIMIT};
use crate::sql::records::RepositoryRecord;
use crate::sql::tables::REPOSITORY_TABLE;
use crate::sql::types::{LocalDirectoryPath, RecordId};

const UPSERT_OPERATION: &str = "repository_upsert";
const INSERT_IF_ABSENT_OPERATION: &str = "repository_insert_if_absent";
const LIST_OPERATION: &str = "repository_list";
const FIND_OPERATION: &str = "repository_find";
const KEY_OWNED_ELSEWHERE: &str =
    "canonical git dir is already recorded against another repository";

pub(crate) struct RepositoryRepository;

impl RepositoryRepository {
    pub(crate) fn insert_if_absent(
        conn: &mut SqliteConnection,
        record: &RepositoryRecord,
    ) -> Result<()> {
        use crate::sql::schema::repository::dsl as repository_dsl;

        record.validated()?;
        diesel::insert_into(repository_dsl::repository)
            .values(DbRepository::from_record(record))
            .on_conflict(repository_dsl::canonical_git_dir)
            .do_nothing()
            .execute(conn)
            .map_err(|error| {
                map_backend_error(INSERT_IF_ABSENT_OPERATION, REPOSITORY_TABLE, error)
            })?;
        Ok(())
    }

    pub(crate) fn upsert(conn: &mut SqliteConnection, record: &RepositoryRecord) -> Result<()> {
        use crate::sql::schema::repository::dsl as repository_dsl;

        record.validated()?;
        let owner: Option<RecordId> = repository_dsl::repository
            .filter(repository_dsl::canonical_git_dir.eq(&record.canonical_git_dir))
            .select(repository_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(UPSERT_OPERATION, REPOSITORY_TABLE, error))?;
        if owner.is_some_and(|existing| existing != record.id) {
            return Err(Error::Validation {
                reason: format!(
                    "{KEY_OWNED_ELSEWHERE}: {}",
                    bounded_value(record.canonical_git_dir.as_str())
                ),
            });
        }

        let updated = diesel::update(repository_dsl::repository.find(&record.id))
            .set((
                repository_dsl::canonical_git_dir.eq(&record.canonical_git_dir),
                repository_dsl::display_name.eq(&record.display_name),
                repository_dsl::last_opened_at.eq(record.last_opened_at),
                repository_dsl::pinned_rank.eq(record.pinned_rank),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, REPOSITORY_TABLE, error))?;
        if updated == 0 {
            diesel::insert_into(repository_dsl::repository)
                .values(DbRepository::from_record(record))
                .execute(conn)
                .map_err(|error| map_backend_error(UPSERT_OPERATION, REPOSITORY_TABLE, error))?;
        }
        Ok(())
    }

    pub(crate) fn list(conn: &mut SqliteConnection) -> Result<Vec<RepositoryRecord>> {
        use crate::sql::schema::repository::dsl as repository_dsl;

        let rows: Vec<DbRepository> = repository_dsl::repository
            .select(DbRepository::as_select())
            .order(repository_dsl::last_opened_at.desc())
            .limit(REPOSITORY_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, REPOSITORY_TABLE, error))?;
        if rows.len() > REPOSITORY_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(
                LIST_OPERATION,
                REPOSITORY_TABLE,
                REPOSITORY_LIST_LIMIT,
            ));
        }
        Ok(rows.into_iter().map(DbRepository::into_record).collect())
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<RepositoryRecord>> {
        use crate::sql::schema::repository::dsl as repository_dsl;

        let row: Option<DbRepository> = repository_dsl::repository
            .find(id)
            .select(DbRepository::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, REPOSITORY_TABLE, error))?;
        Ok(row.map(DbRepository::into_record))
    }

    pub(crate) fn find_by_canonical_git_dir(
        conn: &mut SqliteConnection,
        canonical_git_dir: &LocalDirectoryPath,
    ) -> Result<Option<RepositoryRecord>> {
        use crate::sql::schema::repository::dsl as repository_dsl;

        let row: Option<DbRepository> = repository_dsl::repository
            .filter(repository_dsl::canonical_git_dir.eq(canonical_git_dir))
            .select(DbRepository::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, REPOSITORY_TABLE, error))?;
        Ok(row.map(DbRepository::into_record))
    }
}
