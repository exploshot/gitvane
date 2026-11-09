use std::collections::BTreeSet;

use shared_errors::{Error, Result, SavedPrViewRejection};

use crate::engine::{RecordKey, SAVED_PR_VIEWS, Snapshot, WriteSet};
use crate::sql::db_models::StoredSavedPrView;
use crate::sql::error::bounded_value;
use crate::sql::filter::{
    SavedPrViewDefect, SavedPrViewFailure, SavedPrViewLoad, SavedPrViewRecord,
    unsupported_predicate,
};
use crate::sql::limits::SAVED_PR_VIEW_LIST_LIMIT;
use crate::sql::types::RecordId;

const KEY_OWNED_ELSEWHERE: &str = "saved view name is already recorded against another record";
const ORDER_POSITION_UNREPRESENTABLE: &str = "saved view order position exceeds the stored column";
const LIST_LIMIT_UNREPRESENTABLE: &str = "saved view page bound is unrepresentable as usize";

fn view_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

fn all_stored(snapshot: &Snapshot) -> Result<Vec<StoredSavedPrView>> {
    Ok(snapshot
        .scan_prefix(&SAVED_PR_VIEWS, &RecordKey::new())?
        .into_iter()
        .map(|(_, entry)| entry.value)
        .collect())
}

fn owned_by(account_id: &RecordId, view: &StoredSavedPrView) -> bool {
    view.provider_account_id.as_ref() == Some(account_id)
}

fn visible_in(scope: Option<&RecordId>, view: &StoredSavedPrView) -> bool {
    match scope {
        Some(account_id) => {
            view.provider_account_id.as_ref().is_none_or(|owner| owner == account_id)
        }
        None => true,
    }
}

fn owned_stored(snapshot: &Snapshot, account_id: &RecordId) -> Result<Vec<StoredSavedPrView>> {
    Ok(all_stored(snapshot)?.into_iter().filter(|view| owned_by(account_id, view)).collect())
}

pub(crate) fn stage_upsert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &SavedPrViewRecord,
) -> Result<()> {
    record.validated()?;
    let encoded = StoredSavedPrView::from_record(record)?;
    let owner_elsewhere = all_stored(snapshot)?.into_iter().any(|view| {
        view.name == record.name
            && view.provider_account_id == record.provider_account_id
            && view.id != record.id
    });
    if owner_elsewhere {
        return Err(Error::Validation {
            reason: format!("{KEY_OWNED_ELSEWHERE}: {}", bounded_value(&record.name)),
        });
    }
    writes.put(&SAVED_PR_VIEWS, &view_key(&record.id), &encoded)?;
    Ok(())
}

fn page(mut views: Vec<StoredSavedPrView>) -> Result<SavedPrViewLoad> {
    views.sort_by(|left, right| {
        left.sort_order.cmp(&right.sort_order).then_with(|| left.id.cmp(&right.id))
    });
    let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: LIST_LIMIT_UNREPRESENTABLE.to_string() })?;
    let truncated = views.len() > limit;
    views.truncate(limit);
    Ok(collect(truncated, views))
}

pub(crate) fn load(snapshot: &Snapshot, scope: Option<&RecordId>) -> Result<SavedPrViewLoad> {
    page(all_stored(snapshot)?.into_iter().filter(|view| visible_in(scope, view)).collect())
}

pub(crate) fn load_owned(snapshot: &Snapshot, account_id: &RecordId) -> Result<SavedPrViewLoad> {
    page(owned_stored(snapshot, account_id)?)
}

pub(crate) fn count_owned(snapshot: &Snapshot, account_id: &RecordId) -> Result<usize> {
    Ok(owned_stored(snapshot, account_id)?.len())
}

pub(crate) fn name_owned(snapshot: &Snapshot, account_id: &RecordId, name: &str) -> Result<bool> {
    Ok(owned_stored(snapshot, account_id)?.iter().any(|view| view.name == name))
}

pub(crate) fn exists_owned(
    snapshot: &Snapshot,
    account_id: &RecordId,
    id: &RecordId,
) -> Result<bool> {
    Ok(find_stored_view(snapshot, id)?.is_some_and(|view| owned_by(account_id, &view)))
}

pub(crate) fn owned_elsewhere(
    snapshot: &Snapshot,
    account_id: &RecordId,
    id: &RecordId,
) -> Result<bool> {
    Ok(find_stored_view(snapshot, id)?.is_some_and(|view| !owned_by(account_id, &view)))
}

pub(crate) fn stage_delete_owned(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    account_id: &RecordId,
    id: &RecordId,
) -> Result<()> {
    if !exists_owned(snapshot, account_id, id)? {
        return Err(not_owned(id));
    }
    writes.delete(&SAVED_PR_VIEWS, &view_key(id))?;
    Ok(())
}

pub(crate) fn stage_reorder_owned(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    account_id: &RecordId,
    ordered_ids: &[RecordId],
    updated_at: i64,
) -> Result<()> {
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
    let owned = owned_stored(snapshot, account_id)?;
    if ordered_ids.len() != owned.len() {
        return Err(Error::SavedPrView {
            reason: SavedPrViewRejection::OrderIncomplete {
                requested: ordered_ids.len(),
                owned: owned.len(),
            },
        });
    }
    for (position, candidate) in ordered_ids.iter().enumerate() {
        let sort_order = i32::try_from(position).map_err(|_| Error::Validation {
            reason: ORDER_POSITION_UNREPRESENTABLE.to_string(),
        })?;
        let current =
            owned.iter().find(|view| view.id == *candidate).ok_or_else(|| not_owned(candidate))?;
        let reordered = StoredSavedPrView { sort_order, updated_at, ..current.clone() };
        writes.put(&SAVED_PR_VIEWS, &view_key(candidate), &reordered)?;
    }
    Ok(())
}

pub(crate) fn find(
    snapshot: &Snapshot,
    scope: Option<&RecordId>,
    id: &RecordId,
) -> Result<Option<SavedPrViewRecord>> {
    match find_stored_view(snapshot, id)?.filter(|view| visible_in(scope, view)) {
        Some(found) => found.into_record().map(Some),
        None => Ok(None),
    }
}

pub(crate) fn find_stored(snapshot: &Snapshot, id: &RecordId) -> Result<Option<SavedPrViewRecord>> {
    match find_stored_view(snapshot, id)? {
        Some(found) => found.into_record_allowing_unsupported().map(Some),
        None => Ok(None),
    }
}

fn find_stored_view(snapshot: &Snapshot, id: &RecordId) -> Result<Option<StoredSavedPrView>> {
    Ok(snapshot.get(&SAVED_PR_VIEWS, &view_key(id))?.map(|record| record.value))
}

fn collect(truncated: bool, rows: Vec<StoredSavedPrView>) -> SavedPrViewLoad {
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
