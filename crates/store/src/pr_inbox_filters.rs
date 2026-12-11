// see NGG-329
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::{PrInboxFilter, PrQuery};

use crate::SqlStore;
use crate::engine::{
    PR_INBOX_LAST_USED_FILTER, RecordKey, SAVED_PR_INBOX_FILTER_GENERATION, SAVED_PR_INBOX_FILTERS,
    WriteSet,
};
use crate::sql::error::bounded_value;
use crate::sql::{
    MAX_TEXT_FIELD_BYTES, PullRequestInboxBucket, RecordId, SAVED_PR_INBOX_FILTER_LIST_LIMIT,
    SavedPrViewDefect, SavedPrViewFailure, parse_persisted_filter, unsupported_predicate,
    validate_supported, validate_text_field,
};

const NEGATIVE_TIMESTAMP: &str = "inbox filter timestamp must not be negative";
const NAME_OWNED_ELSEWHERE: &str = "saved inbox filter name is already recorded against another id";
const SAVED_FILTER_NOT_FOUND: &str = "saved inbox filter was not found";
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSavedPrInboxFilter {
    pub id: String,
    pub name: String,
    pub filter_json: Option<String>,
    pub include_drafts: bool,
    pub sort_order: i32,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPrInboxLastUsedFilter {
    pub bucket: String,
    pub filter_json: Option<String>,
    pub include_drafts: bool,
    pub saved_filter_id: Option<String>,
    pub updated_at: i64,
}

impl SavedPrInboxFilterRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.name, MAX_TEXT_FIELD_BYTES)?;
        require_non_negative(self.updated_at)?;
        validate_inbox_filter(&self.filter)
    }

    fn to_stored(&self) -> Result<StoredSavedPrInboxFilter> {
        Ok(StoredSavedPrInboxFilter {
            id: self.id.as_str().to_owned(),
            name: self.name.clone(),
            filter_json: encode_query(&self.filter)?,
            include_drafts: self.filter.include_drafts,
            sort_order: self.sort_order,
            updated_at: self.updated_at,
        })
    }
}

impl StoredSavedPrInboxFilter {
    fn into_record(self) -> Result<SavedPrInboxFilterRecord> {
        Ok(SavedPrInboxFilterRecord {
            id: RecordId::parse(&self.id)?,
            name: self.name,
            filter: PrInboxFilter {
                query: decode_query(self.filter_json.as_deref())?,
                include_drafts: self.include_drafts,
            },
            sort_order: self.sort_order,
            updated_at: self.updated_at,
        })
    }
}

impl PrInboxLastUsedFilterRecord {
    pub fn validated(&self) -> Result<()> {
        require_non_negative(self.updated_at)?;
        validate_inbox_filter(&self.filter)
    }

    fn to_stored(&self) -> Result<StoredPrInboxLastUsedFilter> {
        Ok(StoredPrInboxLastUsedFilter {
            bucket: self.bucket.as_str().to_owned(),
            filter_json: encode_query(&self.filter)?,
            include_drafts: self.filter.include_drafts,
            saved_filter_id: self.saved_filter_id.as_ref().map(|id| id.as_str().to_owned()),
            updated_at: self.updated_at,
        })
    }
}

impl StoredPrInboxLastUsedFilter {
    fn into_record(self) -> Result<PrInboxLastUsedFilterRecord> {
        let record = PrInboxLastUsedFilterRecord {
            bucket: PullRequestInboxBucket::parse(&self.bucket)?,
            filter: PrInboxFilter {
                query: decode_query(self.filter_json.as_deref())?,
                include_drafts: self.include_drafts,
            },
            saved_filter_id: self.saved_filter_id.as_deref().map(RecordId::parse).transpose()?,
            updated_at: self.updated_at,
        };
        record.validated()?;
        Ok(record)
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

fn decode_query(raw: Option<&str>) -> Result<Option<PrQuery>> {
    match raw {
        Some(stored) => parse_persisted_filter(stored).map(Some),
        None => Ok(None),
    }
}

fn saved_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn not_found(id: &str) -> Error {
    Error::Validation { reason: format!("{SAVED_FILTER_NOT_FOUND}: {}", bounded_value(id)) }
}

pub fn upsert_saved_pr_inbox_filter(
    store: &SqlStore,
    record: &SavedPrInboxFilterRecord,
) -> Result<()> {
    record.validated()?;
    let stored = record.to_stored()?;
    let key = saved_key(&stored.id);
    store.durable().commit_optimistic(|snapshot| {
        let name_owned_elsewhere = snapshot
            .scan_prefix(&SAVED_PR_INBOX_FILTERS, &RecordKey::new())?
            .into_iter()
            .any(|(_, existing)| {
                existing.value.name == stored.name && existing.value.id != stored.id
            });
        if name_owned_elsewhere {
            return Err(Error::Validation {
                reason: format!("{NAME_OWNED_ELSEWHERE}: {}", bounded_value(&stored.name)),
            });
        }
        let generation = snapshot.version(&SAVED_PR_INBOX_FILTER_GENERATION, &RecordKey::new())?;
        let mut writes = WriteSet::new();
        writes.put_if(&SAVED_PR_INBOX_FILTER_GENERATION, &RecordKey::new(), generation, &())?;
        writes.put(&SAVED_PR_INBOX_FILTERS, &key, &stored)?;
        Ok((writes, ()))
    })
}

pub fn load_saved_pr_inbox_filters(store: &SqlStore) -> Result<SavedPrInboxFilterLoad> {
    let page = usize::try_from(SAVED_PR_INBOX_FILTER_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: LIST_LIMIT_UNREPRESENTABLE.to_owned() })?;
    let mut rows: Vec<StoredSavedPrInboxFilter> = store
        .durable()
        .scan(&SAVED_PR_INBOX_FILTERS)?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect();
    rows.sort_by(|left, right| {
        left.sort_order.cmp(&right.sort_order).then_with(|| left.id.cmp(&right.id))
    });
    let truncated = rows.len() > page;
    rows.truncate(page);

    let mut filters = Vec::with_capacity(rows.len());
    let mut rejected = Vec::new();
    for row in rows {
        let id = row.id.clone();
        let name = row.name.clone();
        let sort_order = row.sort_order;
        let filter_json = row.filter_json.clone();
        match row.into_record() {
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

pub fn delete_saved_pr_inbox_filter(store: &SqlStore, id: &RecordId) -> Result<()> {
    let durable = store.durable();
    let snapshot = durable.snapshot()?;
    let key = saved_key(id.as_str());
    let Some(saved) = snapshot.get(&SAVED_PR_INBOX_FILTERS, &key)? else {
        return Err(not_found(id.as_str()));
    };
    let mut writes = WriteSet::new();
    writes.delete_if(&SAVED_PR_INBOX_FILTERS, &key, saved.version)?;
    let last_used_key = RecordKey::new();
    if let Some(last_used) = snapshot.get(&PR_INBOX_LAST_USED_FILTER, &last_used_key)?
        && last_used.value.saved_filter_id.as_deref() == Some(id.as_str())
    {
        let unlinked = StoredPrInboxLastUsedFilter { saved_filter_id: None, ..last_used.value };
        writes.put_if(&PR_INBOX_LAST_USED_FILTER, &last_used_key, last_used.version, &unlinked)?;
    }
    durable.commit(writes)
}

pub fn get_pr_inbox_last_used_filter(
    store: &SqlStore,
) -> Result<Option<PrInboxLastUsedFilterRecord>> {
    store
        .durable()
        .get(&PR_INBOX_LAST_USED_FILTER, &RecordKey::new())?
        .map(|record| record.value.into_record())
        .transpose()
}

pub fn set_pr_inbox_last_used_filter(
    store: &SqlStore,
    record: &PrInboxLastUsedFilterRecord,
) -> Result<()> {
    record.validated()?;
    let stored = record.to_stored()?;
    if let Some(saved_filter_id) = &stored.saved_filter_id
        && store.durable().get(&SAVED_PR_INBOX_FILTERS, &saved_key(saved_filter_id))?.is_none()
    {
        return Err(not_found(saved_filter_id));
    }
    store.durable().put(&PR_INBOX_LAST_USED_FILTER, &RecordKey::new(), &stored)
}
