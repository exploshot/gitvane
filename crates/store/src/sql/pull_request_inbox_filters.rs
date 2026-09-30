// see NGG-329
use std::collections::BTreeSet;

use diesel::prelude::*;
use shared_errors::{Error, Result, SavedPrViewRejection};
use shared_types::PrInboxFilter;

use crate::sql::db_models::{DbPrInboxLastUsedFilter, DbSavedPrInboxFilter};
use crate::sql::error::{
    bounded_value, map_backend_error, unwrap_transaction, SqlTransactionError,
};
use crate::sql::filter::{
    parse_persisted_filter, unsupported_predicate, validate_supported, SavedPrViewDefect,
    SavedPrViewFailure,
};
use crate::sql::limits::SAVED_PR_INBOX_FILTER_LIST_LIMIT;
use crate::sql::records::{validate_text_field, MAX_TEXT_FIELD_BYTES};
use crate::sql::schema::pr_inbox_last_used_filter::dsl as last_used_dsl;
use crate::sql::schema::saved_pr_inbox_filter::dsl as saved_dsl;
use crate::sql::tables::{PR_INBOX_LAST_USED_FILTER_TABLE, SAVED_PR_INBOX_FILTER_TABLE};
use crate::sql::types::{PullRequestInboxBucket, RecordId};

pub const UPSERT_SAVED_INBOX_FILTER_OPERATION: &str = "saved_pr_inbox_filter_upsert";
pub const LOAD_SAVED_INBOX_FILTERS_OPERATION: &str = "saved_pr_inbox_filter_load";
pub const DELETE_SAVED_INBOX_FILTER_OPERATION: &str = "saved_pr_inbox_filter_delete";
pub const REORDER_SAVED_INBOX_FILTERS_OPERATION: &str = "saved_pr_inbox_filter_reorder";
pub const GET_LAST_USED_INBOX_FILTER_OPERATION: &str = "pr_inbox_last_used_filter_get";
pub const SET_LAST_USED_INBOX_FILTER_OPERATION: &str = "pr_inbox_last_used_filter_set";
pub const LAST_USED_INBOX_FILTER_SLOT: i32 = 1;

const NEGATIVE_TIMESTAMP: &str = "inbox filter timestamp must not be negative";
const NAME_OWNED_ELSEWHERE: &str = "saved inbox filter name is already recorded against another id";
const SAVED_FILTER_NOT_FOUND: &str = "saved inbox filter was not found";
const ORDER_POSITION_UNREPRESENTABLE: &str = "saved inbox filter order position exceeds the column";
const STORED_COUNT_UNREPRESENTABLE: &str = "saved inbox filter count is unrepresentable as usize";
const LIST_LIMIT_UNREPRESENTABLE: &str = "saved inbox filter page bound is unrepresentable";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPrInboxFilterRecord {
    pub id: RecordId,
    pub name: String,
    pub filter: PrInboxFilter,
    pub sort_order: i32,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPrInboxFilterLoad {
    pub filters: Vec<SavedPrInboxFilterRecord>,
    pub rejected: Vec<SavedPrViewFailure>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrInboxLastUsedFilterRecord {
    pub bucket: PullRequestInboxBucket,
    pub filter: PrInboxFilter,
    pub saved_filter_id: Option<RecordId>,
    pub updated_at: i64,
}

impl SavedPrInboxFilterRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.name, MAX_TEXT_FIELD_BYTES)?;
        require_non_negative(self.updated_at)?;
        validate_inbox_filter(&self.filter)
    }
}

impl PrInboxLastUsedFilterRecord {
    pub fn validated(&self) -> Result<()> {
        require_non_negative(self.updated_at)?;
        validate_inbox_filter(&self.filter)
    }
}

impl DbSavedPrInboxFilter {
    fn from_record(record: &SavedPrInboxFilterRecord) -> Result<Self> {
        Ok(Self {
            id: record.id.clone(),
            name: record.name.clone(),
            validated_filter_json: encode_query(&record.filter)?,
            include_drafts: record.filter.include_drafts,
            sort_order: record.sort_order,
            updated_at: record.updated_at,
        })
    }

    fn into_record_allowing_unsupported(self) -> Result<SavedPrInboxFilterRecord> {
        Ok(SavedPrInboxFilterRecord {
            id: self.id,
            name: self.name,
            filter: PrInboxFilter {
                query: decode_query(self.validated_filter_json.as_deref())?,
                include_drafts: self.include_drafts,
            },
            sort_order: self.sort_order,
            updated_at: self.updated_at,
        })
    }
}

fn require_non_negative(timestamp: i64) -> Result<()> {
    if timestamp < 0 {
        return Err(Error::Validation { reason: format!("{NEGATIVE_TIMESTAMP}: {timestamp}") });
    }
    Ok(())
}

fn validate_inbox_filter(filter: &PrInboxFilter) -> Result<()> {
    match &filter.query {
        Some(query) => {
            query.validated()?;
            validate_supported(query)
        }
        None => Ok(()),
    }
}

fn encode_query(filter: &PrInboxFilter) -> Result<Option<String>> {
    match &filter.query {
        Some(query) => query.to_validated_json().map(Some),
        None => Ok(None),
    }
}

fn decode_query(raw: Option<&str>) -> Result<Option<shared_types::PrQuery>> {
    match raw {
        Some(stored) => parse_persisted_filter(stored).map(Some),
        None => Ok(None),
    }
}

pub fn upsert_saved_pr_inbox_filter(
    connection: &mut SqliteConnection,
    record: &SavedPrInboxFilterRecord,
) -> Result<()> {
    record.validated()?;
    let encoded = DbSavedPrInboxFilter::from_record(record)?;
    unwrap_transaction(
        UPSERT_SAVED_INBOX_FILTER_OPERATION,
        SAVED_PR_INBOX_FILTER_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            upsert_saved(conn, &encoded)?;
            Ok(())
        }),
    )
}

pub fn load_saved_pr_inbox_filters(
    connection: &mut SqliteConnection,
) -> Result<SavedPrInboxFilterLoad> {
    let page = usize::try_from(SAVED_PR_INBOX_FILTER_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: LIST_LIMIT_UNREPRESENTABLE.to_string() })?;
    let mut rows: Vec<DbSavedPrInboxFilter> = saved_dsl::saved_pr_inbox_filter
        .select(DbSavedPrInboxFilter::as_select())
        .order(saved_dsl::sort_order.asc())
        .then_order_by(saved_dsl::id.asc())
        .limit(SAVED_PR_INBOX_FILTER_LIST_LIMIT + 1)
        .load(connection)
        .map_err(|error| {
            map_backend_error(
                LOAD_SAVED_INBOX_FILTERS_OPERATION,
                SAVED_PR_INBOX_FILTER_TABLE,
                error,
            )
        })?;
    let truncated = rows.len() > page;
    if truncated {
        rows.truncate(page);
    }

    let mut filters = Vec::with_capacity(rows.len());
    let mut rejected = Vec::new();
    for row in rows {
        let id = row.id.to_string();
        let name = row.name.clone();
        let sort_order = row.sort_order;
        let filter_json = row.validated_filter_json.clone();
        match row.into_record_allowing_unsupported() {
            Ok(record) => match record.filter.query.as_ref().and_then(unsupported_predicate) {
                Some(predicate) => rejected.push(SavedPrViewFailure {
                    id,
                    name,
                    sort_order,
                    filter_json,
                    defect: SavedPrViewDefect::UnsupportedPredicate { predicate },
                }),
                None => filters.push(record),
            },
            Err(error) => rejected.push(SavedPrViewFailure {
                id,
                name,
                sort_order,
                filter_json,
                defect: SavedPrViewDefect::Undecodable { detail: error.to_string() },
            }),
        }
    }
    Ok(SavedPrInboxFilterLoad { filters, rejected, truncated })
}

pub fn delete_saved_pr_inbox_filter(
    connection: &mut SqliteConnection,
    id: &RecordId,
) -> Result<()> {
    let deleted = diesel::delete(saved_dsl::saved_pr_inbox_filter.find(id))
        .execute(connection)
        .map_err(|error| {
            map_backend_error(
                DELETE_SAVED_INBOX_FILTER_OPERATION,
                SAVED_PR_INBOX_FILTER_TABLE,
                error,
            )
        })?;
    if deleted == 0 {
        return Err(not_found(id));
    }
    Ok(())
}

pub fn reorder_saved_pr_inbox_filters(
    connection: &mut SqliteConnection,
    ordered_ids: &[RecordId],
    updated_at: i64,
) -> Result<()> {
    require_non_negative(updated_at)?;
    let mut distinct = BTreeSet::new();
    for candidate in ordered_ids {
        if !distinct.insert(candidate) {
            return Err(Error::SavedPrView {
                reason: SavedPrViewRejection::DuplicateInOrder {
                    view_id: candidate.as_str().to_string(),
                },
            });
        }
    }
    unwrap_transaction(
        REORDER_SAVED_INBOX_FILTERS_OPERATION,
        SAVED_PR_INBOX_FILTER_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            reorder_saved(conn, ordered_ids, updated_at)?;
            Ok(())
        }),
    )
}

pub fn get_pr_inbox_last_used_filter(
    connection: &mut SqliteConnection,
) -> Result<Option<PrInboxLastUsedFilterRecord>> {
    let row: Option<DbPrInboxLastUsedFilter> = last_used_dsl::pr_inbox_last_used_filter
        .find(LAST_USED_INBOX_FILTER_SLOT)
        .select(DbPrInboxLastUsedFilter::as_select())
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(
                GET_LAST_USED_INBOX_FILTER_OPERATION,
                PR_INBOX_LAST_USED_FILTER_TABLE,
                error,
            )
        })?;
    match row {
        Some(stored) => {
            let record = PrInboxLastUsedFilterRecord {
                bucket: stored.bucket,
                filter: PrInboxFilter {
                    query: decode_query(stored.validated_filter_json.as_deref())?,
                    include_drafts: stored.include_drafts,
                },
                saved_filter_id: stored.saved_filter_id,
                updated_at: stored.updated_at,
            };
            record.validated()?;
            Ok(Some(record))
        }
        None => Ok(None),
    }
}

pub fn set_pr_inbox_last_used_filter(
    connection: &mut SqliteConnection,
    record: &PrInboxLastUsedFilterRecord,
) -> Result<()> {
    record.validated()?;
    let encoded = DbPrInboxLastUsedFilter {
        slot: LAST_USED_INBOX_FILTER_SLOT,
        bucket: record.bucket,
        validated_filter_json: encode_query(&record.filter)?,
        include_drafts: record.filter.include_drafts,
        saved_filter_id: record.saved_filter_id.clone(),
        updated_at: record.updated_at,
    };
    unwrap_transaction(
        SET_LAST_USED_INBOX_FILTER_OPERATION,
        PR_INBOX_LAST_USED_FILTER_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            set_last_used(conn, &encoded)?;
            Ok(())
        }),
    )
}

fn upsert_saved(conn: &mut SqliteConnection, encoded: &DbSavedPrInboxFilter) -> Result<()> {
    let owner: Option<RecordId> = saved_dsl::saved_pr_inbox_filter
        .filter(saved_dsl::name.eq(&encoded.name))
        .select(saved_dsl::id)
        .first(conn)
        .optional()
        .map_err(|error| {
            map_backend_error(
                UPSERT_SAVED_INBOX_FILTER_OPERATION,
                SAVED_PR_INBOX_FILTER_TABLE,
                error,
            )
        })?;
    if owner.is_some_and(|existing| existing != encoded.id) {
        return Err(Error::Validation {
            reason: format!("{NAME_OWNED_ELSEWHERE}: {}", bounded_value(&encoded.name)),
        });
    }

    let updated = diesel::update(saved_dsl::saved_pr_inbox_filter.find(&encoded.id))
        .set((
            saved_dsl::name.eq(&encoded.name),
            saved_dsl::validated_filter_json.eq(&encoded.validated_filter_json),
            saved_dsl::include_drafts.eq(encoded.include_drafts),
            saved_dsl::sort_order.eq(encoded.sort_order),
            saved_dsl::updated_at.eq(encoded.updated_at),
        ))
        .execute(conn)
        .map_err(|error| {
            map_backend_error(
                UPSERT_SAVED_INBOX_FILTER_OPERATION,
                SAVED_PR_INBOX_FILTER_TABLE,
                error,
            )
        })?;
    if updated == 0 {
        diesel::insert_into(saved_dsl::saved_pr_inbox_filter)
            .values(encoded)
            .execute(conn)
            .map_err(|error| {
                map_backend_error(
                    UPSERT_SAVED_INBOX_FILTER_OPERATION,
                    SAVED_PR_INBOX_FILTER_TABLE,
                    error,
                )
            })?;
    }
    Ok(())
}

fn reorder_saved(
    conn: &mut SqliteConnection,
    ordered_ids: &[RecordId],
    updated_at: i64,
) -> Result<()> {
    let stored: i64 =
        saved_dsl::saved_pr_inbox_filter.count().get_result(conn).map_err(|error| {
            map_backend_error(
                REORDER_SAVED_INBOX_FILTERS_OPERATION,
                SAVED_PR_INBOX_FILTER_TABLE,
                error,
            )
        })?;
    let stored = usize::try_from(stored)
        .map_err(|_| Error::Validation { reason: STORED_COUNT_UNREPRESENTABLE.to_string() })?;
    if ordered_ids.len() != stored {
        return Err(Error::SavedPrView {
            reason: SavedPrViewRejection::OrderIncomplete {
                requested: ordered_ids.len(),
                owned: stored,
            },
        });
    }

    for (position, candidate) in ordered_ids.iter().enumerate() {
        let sort_order = i32::try_from(position).map_err(|_| Error::Validation {
            reason: ORDER_POSITION_UNREPRESENTABLE.to_string(),
        })?;
        let updated = diesel::update(saved_dsl::saved_pr_inbox_filter.find(candidate))
            .set((saved_dsl::sort_order.eq(sort_order), saved_dsl::updated_at.eq(updated_at)))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(
                    REORDER_SAVED_INBOX_FILTERS_OPERATION,
                    SAVED_PR_INBOX_FILTER_TABLE,
                    error,
                )
            })?;
        if updated != 1 {
            return Err(not_found(candidate));
        }
    }
    Ok(())
}

fn set_last_used(conn: &mut SqliteConnection, encoded: &DbPrInboxLastUsedFilter) -> Result<()> {
    if let Some(saved_filter_id) = &encoded.saved_filter_id {
        let found: Option<RecordId> = saved_dsl::saved_pr_inbox_filter
            .find(saved_filter_id)
            .select(saved_dsl::id)
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(
                    SET_LAST_USED_INBOX_FILTER_OPERATION,
                    SAVED_PR_INBOX_FILTER_TABLE,
                    error,
                )
            })?;
        if found.is_none() {
            return Err(not_found(saved_filter_id));
        }
    }

    let updated = diesel::update(last_used_dsl::pr_inbox_last_used_filter.find(encoded.slot))
        .set((
            last_used_dsl::bucket.eq(encoded.bucket),
            last_used_dsl::validated_filter_json.eq(&encoded.validated_filter_json),
            last_used_dsl::include_drafts.eq(encoded.include_drafts),
            last_used_dsl::saved_filter_id
                .eq(encoded.saved_filter_id.as_ref().map(RecordId::as_str)),
            last_used_dsl::updated_at.eq(encoded.updated_at),
        ))
        .execute(conn)
        .map_err(|error| {
            map_backend_error(
                SET_LAST_USED_INBOX_FILTER_OPERATION,
                PR_INBOX_LAST_USED_FILTER_TABLE,
                error,
            )
        })?;
    if updated == 0 {
        diesel::insert_into(last_used_dsl::pr_inbox_last_used_filter)
            .values(encoded)
            .execute(conn)
            .map_err(|error| {
                map_backend_error(
                    SET_LAST_USED_INBOX_FILTER_OPERATION,
                    PR_INBOX_LAST_USED_FILTER_TABLE,
                    error,
                )
            })?;
    }
    Ok(())
}

fn not_found(id: &RecordId) -> Error {
    Error::Validation {
        reason: format!("{SAVED_FILTER_NOT_FOUND}: {}", bounded_value(id.as_str())),
    }
}
