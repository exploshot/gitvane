use diesel::prelude::*;
use shared_errors::Result;

use crate::sql::db_models::DbWorktree;
use crate::sql::error::{list_limit_exceeded, map_backend_error};
use crate::sql::limits::{LIST_OVERFLOW_PROBE_ROWS, WORKTREE_LIST_LIMIT};
use crate::sql::records::WorktreeRecord;
use crate::sql::tables::WORKTREE_TABLE;
use crate::sql::types::RecordId;

const UPSERT_OPERATION: &str = "worktree_upsert";
const LIST_OPERATION: &str = "worktree_list";
const FIND_OPERATION: &str = "worktree_find";

pub(crate) struct WorktreeRepository;

impl WorktreeRepository {
    pub(crate) fn upsert(conn: &mut SqliteConnection, record: &WorktreeRecord) -> Result<()> {
        use crate::sql::schema::worktree::dsl as worktree_dsl;

        let updated = diesel::update(worktree_dsl::worktree.find(&record.id))
            .set((
                worktree_dsl::repository_id.eq(&record.repository_id),
                worktree_dsl::last_known_path.eq(&record.last_known_path),
                worktree_dsl::last_seen_at.eq(record.last_seen_at),
                worktree_dsl::presence.eq(record.presence),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, WORKTREE_TABLE, error))?;
        if updated == 0 {
            diesel::insert_into(worktree_dsl::worktree)
                .values(DbWorktree::from_record(record))
                .execute(conn)
                .map_err(|error| map_backend_error(UPSERT_OPERATION, WORKTREE_TABLE, error))?;
        }
        Ok(())
    }

    pub(crate) fn list_for_repository(
        conn: &mut SqliteConnection,
        repository_id: &RecordId,
    ) -> Result<Vec<WorktreeRecord>> {
        use crate::sql::schema::worktree::dsl as worktree_dsl;

        let rows: Vec<DbWorktree> = worktree_dsl::worktree
            .filter(worktree_dsl::repository_id.eq(repository_id))
            .select(DbWorktree::as_select())
            .order(worktree_dsl::last_seen_at.desc())
            .limit(WORKTREE_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, WORKTREE_TABLE, error))?;
        if rows.len() > WORKTREE_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(LIST_OPERATION, WORKTREE_TABLE, WORKTREE_LIST_LIMIT));
        }
        Ok(rows.into_iter().map(DbWorktree::into_record).collect())
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<WorktreeRecord>> {
        use crate::sql::schema::worktree::dsl as worktree_dsl;

        let row: Option<DbWorktree> = worktree_dsl::worktree
            .find(id)
            .select(DbWorktree::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, WORKTREE_TABLE, error))?;
        Ok(row.map(DbWorktree::into_record))
    }
}
