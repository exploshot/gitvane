use std::collections::BTreeSet;

use diesel::prelude::*;
use shared_errors::{Error, Result, SavedPrViewRejection};

use crate::sql::db_models::DbSavedPrView;
use crate::sql::error::{bounded_value, map_backend_error};
use crate::sql::filter::{
    unsupported_predicate, SavedPrViewDefect, SavedPrViewFailure, SavedPrViewLoad,
    SavedPrViewRecord,
};
use crate::sql::limits::SAVED_PR_VIEW_LIST_LIMIT;
use crate::sql::tables::SAVED_PR_VIEW_TABLE;
use crate::sql::types::RecordId;

const UPSERT_OPERATION: &str = "saved_pr_view_upsert";
const LIST_OPERATION: &str = "saved_pr_view_list";
const FIND_OPERATION: &str = "saved_pr_view_find";
const DELETE_OPERATION: &str = "saved_pr_view_delete";
const REORDER_OPERATION: &str = "saved_pr_view_reorder";
const COUNT_OPERATION: &str = "saved_pr_view_count";
const KEY_OWNED_ELSEWHERE: &str = "saved view name is already recorded against another record";
const ORDER_POSITION_UNREPRESENTABLE: &str = "saved view order position exceeds the stored column";
const OWNED_COUNT_UNREPRESENTABLE: &str = "saved view ownership count is unrepresentable as usize";
const LIST_LIMIT_UNREPRESENTABLE: &str = "saved view page bound is unrepresentable as usize";

pub(crate) struct SavedPrViewRepository;

impl SavedPrViewRepository {
    pub(crate) fn upsert(conn: &mut SqliteConnection, record: &SavedPrViewRecord) -> Result<()> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        record.validated()?;
        let encoded = DbSavedPrView::from_record(record)?;

        let mut owner_query = saved_pr_view_dsl::saved_pr_view
            .filter(saved_pr_view_dsl::name.eq(&record.name))
            .into_boxed();

        match &record.provider_account_id {
            Some(account_id) => {
                owner_query = owner_query
                    .filter(saved_pr_view_dsl::provider_account_id.eq(account_id.as_str()));
            }
            None => {
                owner_query = owner_query.filter(saved_pr_view_dsl::provider_account_id.is_null());
            }
        }

        let owner: Option<RecordId> = owner_query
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
                saved_pr_view_dsl::provider_account_id
                    .eq(encoded.provider_account_id.as_ref().map(RecordId::as_str)),
                saved_pr_view_dsl::name.eq(&encoded.name),
                saved_pr_view_dsl::validated_filter_json.eq(&encoded.validated_filter_json),
                saved_pr_view_dsl::sort_order.eq(encoded.sort_order),
                saved_pr_view_dsl::updated_at.eq(encoded.updated_at),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        if updated == 0 {
            diesel::insert_into(saved_pr_view_dsl::saved_pr_view)
                .values(&encoded)
                .execute(conn)
                .map_err(|error| map_backend_error(UPSERT_OPERATION, SAVED_PR_VIEW_TABLE, error))?;
        }
        Ok(())
    }

    pub(crate) fn load(
        conn: &mut SqliteConnection,
        scope: Option<&RecordId>,
    ) -> Result<SavedPrViewLoad> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let mut query = saved_pr_view_dsl::saved_pr_view.into_boxed();
        if let Some(account_id) = scope {
            query = query.filter(
                saved_pr_view_dsl::provider_account_id
                    .eq(account_id.as_str())
                    .or(saved_pr_view_dsl::provider_account_id.is_null()),
            );
        }

        let mut rows: Vec<DbSavedPrView> = query
            .select(DbSavedPrView::as_select())
            .order(saved_pr_view_dsl::sort_order.asc())
            .then_order_by(saved_pr_view_dsl::id.asc())
            .limit(SAVED_PR_VIEW_LIST_LIMIT + 1)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        let truncated = truncate_to_page(&mut rows)?;
        Ok(collect(truncated, rows))
    }

    pub(crate) fn load_owned(
        conn: &mut SqliteConnection,
        account_id: &RecordId,
    ) -> Result<SavedPrViewLoad> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let mut rows: Vec<DbSavedPrView> = saved_pr_view_dsl::saved_pr_view
            .filter(saved_pr_view_dsl::provider_account_id.eq(account_id.as_str()))
            .select(DbSavedPrView::as_select())
            .order(saved_pr_view_dsl::sort_order.asc())
            .then_order_by(saved_pr_view_dsl::id.asc())
            .limit(SAVED_PR_VIEW_LIST_LIMIT + 1)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        let truncated = truncate_to_page(&mut rows)?;
        Ok(collect(truncated, rows))
    }

    pub(crate) fn count_owned(conn: &mut SqliteConnection, account_id: &RecordId) -> Result<usize> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let owned: i64 = saved_pr_view_dsl::saved_pr_view
            .filter(saved_pr_view_dsl::provider_account_id.eq(account_id.as_str()))
            .count()
            .get_result(conn)
            .map_err(|error| map_backend_error(COUNT_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        usize::try_from(owned)
            .map_err(|_| Error::Validation { reason: OWNED_COUNT_UNREPRESENTABLE.to_string() })
    }

    pub(crate) fn exists_owned(
        conn: &mut SqliteConnection,
        account_id: &RecordId,
        id: &RecordId,
    ) -> Result<bool> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let found: Option<RecordId> = saved_pr_view_dsl::saved_pr_view
            .filter(saved_pr_view_dsl::id.eq(id.as_str()))
            .filter(saved_pr_view_dsl::provider_account_id.eq(account_id.as_str()))
            .select(saved_pr_view_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        Ok(found.is_some())
    }

    pub(crate) fn owned_elsewhere(
        conn: &mut SqliteConnection,
        account_id: &RecordId,
        id: &RecordId,
    ) -> Result<bool> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let owner: Option<Option<RecordId>> = saved_pr_view_dsl::saved_pr_view
            .filter(saved_pr_view_dsl::id.eq(id.as_str()))
            .filter(
                saved_pr_view_dsl::provider_account_id
                    .ne(account_id.as_str())
                    .or(saved_pr_view_dsl::provider_account_id.is_null()),
            )
            .select(saved_pr_view_dsl::provider_account_id)
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        Ok(owner.is_some())
    }

    pub(crate) fn delete_owned(
        conn: &mut SqliteConnection,
        account_id: &RecordId,
        id: &RecordId,
    ) -> Result<()> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let deleted = diesel::delete(
            saved_pr_view_dsl::saved_pr_view
                .filter(saved_pr_view_dsl::id.eq(id.as_str()))
                .filter(saved_pr_view_dsl::provider_account_id.eq(account_id.as_str())),
        )
        .execute(conn)
        .map_err(|error| map_backend_error(DELETE_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        if deleted == 0 {
            return Err(not_owned(id));
        }
        Ok(())
    }

    pub(crate) fn reorder_owned(
        conn: &mut SqliteConnection,
        account_id: &RecordId,
        ordered_ids: &[RecordId],
        updated_at: i64,
    ) -> Result<()> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let mut distinct = BTreeSet::new();
        for candidate in ordered_ids {
            if !distinct.insert(candidate.clone()) {
                return Err(Error::SavedPrView {
                    reason: SavedPrViewRejection::DuplicateInOrder {
                        view_id: candidate.as_str().to_string(),
                    },
                });
            }
        }

        let owned = Self::count_owned(conn, account_id)?;

        if ordered_ids.len() != owned {
            return Err(Error::SavedPrView {
                reason: SavedPrViewRejection::OrderIncomplete {
                    requested: ordered_ids.len(),
                    owned,
                },
            });
        }

        for (position, candidate) in ordered_ids.iter().enumerate() {
            let sort_order = i32::try_from(position).map_err(|_| Error::Validation {
                reason: ORDER_POSITION_UNREPRESENTABLE.to_string(),
            })?;
            let updated = diesel::update(
                saved_pr_view_dsl::saved_pr_view
                    .filter(saved_pr_view_dsl::id.eq(candidate.as_str()))
                    .filter(saved_pr_view_dsl::provider_account_id.eq(account_id.as_str())),
            )
            .set((
                saved_pr_view_dsl::sort_order.eq(sort_order),
                saved_pr_view_dsl::updated_at.eq(updated_at),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(REORDER_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

            if updated != 1 {
                return Err(not_owned(candidate));
            }
        }
        Ok(())
    }

    pub(crate) fn find(
        conn: &mut SqliteConnection,
        scope: Option<&RecordId>,
        id: &RecordId,
    ) -> Result<Option<SavedPrViewRecord>> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let mut query = saved_pr_view_dsl::saved_pr_view
            .filter(saved_pr_view_dsl::id.eq(id.as_str()))
            .into_boxed();

        if let Some(account_id) = scope {
            query = query.filter(
                saved_pr_view_dsl::provider_account_id
                    .eq(account_id.as_str())
                    .or(saved_pr_view_dsl::provider_account_id.is_null()),
            );
        }

        let row: Option<DbSavedPrView> = query
            .select(DbSavedPrView::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        match row {
            Some(found) => found.into_record().map(Some),
            None => Ok(None),
        }
    }

    pub(crate) fn find_stored(
        conn: &mut SqliteConnection,
        id: &RecordId,
    ) -> Result<Option<SavedPrViewRecord>> {
        use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;

        let row: Option<DbSavedPrView> = saved_pr_view_dsl::saved_pr_view
            .filter(saved_pr_view_dsl::id.eq(id.as_str()))
            .select(DbSavedPrView::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, SAVED_PR_VIEW_TABLE, error))?;

        match row {
            Some(found) => found.into_record_allowing_unsupported().map(Some),
            None => Ok(None),
        }
    }
}

fn truncate_to_page(rows: &mut Vec<DbSavedPrView>) -> Result<bool> {
    let page = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: LIST_LIMIT_UNREPRESENTABLE.to_string() })?;
    let truncated = rows.len() > page;
    if truncated {
        rows.truncate(page);
    }
    Ok(truncated)
}

fn collect(truncated: bool, rows: Vec<DbSavedPrView>) -> SavedPrViewLoad {
    let mut views = Vec::with_capacity(rows.len());
    let mut rejected = Vec::new();
    for row in rows {
        let identifier = row.id.to_string();
        let name = row.name.clone();
        let sort_order = row.sort_order;
        let filter_json = Some(row.validated_filter_json.clone());
        match row.into_record_allowing_unsupported() {
            Ok(record) => match unsupported_predicate(&record.filter) {
                Some(predicate) => rejected.push(SavedPrViewFailure {
                    id: identifier,
                    name,
                    sort_order,
                    filter_json,
                    defect: SavedPrViewDefect::UnsupportedPredicate { predicate },
                }),
                None => views.push(record),
            },
            Err(error) => rejected.push(SavedPrViewFailure {
                id: identifier,
                name,
                sort_order,
                filter_json,
                defect: SavedPrViewDefect::Undecodable { detail: error.to_string() },
            }),
        }
    }
    SavedPrViewLoad { views, rejected, truncated }
}

fn not_owned(id: &RecordId) -> Error {
    Error::SavedPrView {
        reason: SavedPrViewRejection::NotOwnedByAccount { view_id: id.as_str().to_string() },
    }
}
