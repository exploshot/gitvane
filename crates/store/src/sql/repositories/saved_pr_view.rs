use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::{DbNewSavedPrView, DbSavedPrView};
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::filter::{SavedPrViewFailure, SavedPrViewLoad, SavedPrViewRecord};
use crate::sql::limits::SAVED_PR_VIEW_LIST_LIMIT;
use crate::sql::tables::SAVED_PR_VIEW_TABLE;
use crate::sql::types::RecordId;

const UPSERT_OPERATION: &str = "saved_pr_view_upsert";
const LIST_OPERATION: &str = "saved_pr_view_list";
const FIND_OPERATION: &str = "saved_pr_view_find";
const KEY_OWNED_ELSEWHERE: &str = "saved view name is already recorded against another record";

pub(crate) struct SavedPrViewRepository;

impl SavedPrViewRepository {
    pub(crate) fn upsert(conn: &mut SqliteConnection, record: &SavedPrViewRecord) -> Result<()> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        record.validated()?;
        let encoded = DbNewSavedPrView::from_record(record)?;
        let owner: Option<RecordId> = saved_pr_view_dsl::saved_pr_view
            .filter(saved_pr_view_dsl::name.eq(&record.name))
            .select(saved_pr_view_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(UPSERT_OPERATION, SAVED_PR_VIEW_TABLE, error))?;
        if owner.is_some_and(|existing| existing != record.id) {
            return Err(Error::Validation {
                reason: format!("{KEY_OWNED_ELSEWHERE}: {}", bounded_value(&record.name)),
            });
        }

        let updated = diesel::update(saved_pr_view_dsl::saved_pr_view.find(&record.id))
            .set((
                saved_pr_view_dsl::name.eq(&encoded.name),
                saved_pr_view_dsl::validated_filter_json.eq(&encoded.validated_filter_json),
                saved_pr_view_dsl::sort_order.eq(encoded.sort_order),
                saved_pr_view_dsl::updated_at.eq(encoded.updated_at),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, SAVED_PR_VIEW_TABLE, error))?;
        if updated == 0 {
            diesel::insert_into(saved_pr_view_dsl::saved_pr_view)
                .values(encoded)
                .execute(conn)
                .map_err(|error| map_backend_error(UPSERT_OPERATION, SAVED_PR_VIEW_TABLE, error))?;
        }
        Ok(())
    }

    pub(crate) fn load(conn: &mut SqliteConnection) -> Result<SavedPrViewLoad> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let rows: Vec<DbSavedPrView> = saved_pr_view_dsl::saved_pr_view
            .select(DbSavedPrView::as_select())
            .order(saved_pr_view_dsl::sort_order.asc())
            .limit(SAVED_PR_VIEW_LIST_LIMIT)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        let mut views = Vec::with_capacity(rows.len());
        let mut rejected = Vec::new();
        for row in rows {
            let identifier = row.id.to_string();
            match row.into_record() {
                Ok(record) => views.push(record),
                Err(error) => rejected.push(SavedPrViewFailure { id: identifier, error }),
            }
        }
        Ok(SavedPrViewLoad { views, rejected })
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<SavedPrViewRecord>> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let row: Option<DbSavedPrView> = saved_pr_view_dsl::saved_pr_view
            .find(id)
            .select(DbSavedPrView::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, SAVED_PR_VIEW_TABLE, error))?;
        match row {
            Some(found) => found.into_record().map(Some),
            None => Ok(None),
        }
    }
}
