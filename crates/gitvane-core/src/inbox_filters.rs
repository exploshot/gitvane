use providers::contract::time::Clock;
use shared_errors::Error;
use shared_types::pr_query::PrQuery;
use shared_types::pull_request_inbox::{
    PrInboxLastUsedFilter, SavedPrInboxFilterDto, SavedPrInboxFilterInput, SavedPrInboxFilterPage,
    SavedPrInboxFilterRejectionDto,
};
use shared_types::saved_pr_view_ipc::{SavedPrViewOrigin, SavedPrViewRejectionReason};

const FILTER_LIMIT_UNREPRESENTABLE: &str = "saved inbox filter bound is unrepresentable as u32";

pub fn validated_query(query: &PrQuery) -> Result<(), Error> {
    query.validated()?;
    store::validate_supported(query)
}

pub fn rejection_reason(defect: store::SavedPrViewDefect) -> SavedPrViewRejectionReason {
    match defect {
        store::SavedPrViewDefect::UnsupportedPredicate { predicate } => {
            SavedPrViewRejectionReason::UnsupportedPredicate {
                predicate: predicate.name().to_string(),
            }
        }
        store::SavedPrViewDefect::Undecodable { detail } => {
            SavedPrViewRejectionReason::Undecodable { detail }
        }
    }
}

fn saved_filter_dto(record: store::SavedPrInboxFilterRecord) -> SavedPrInboxFilterDto {
    SavedPrInboxFilterDto {
        id: record.id.as_str().to_string(),
        name: record.name,
        filter: record.filter,
        sort_order: record.sort_order,
        updated_at: record.updated_at,
        origin: SavedPrViewOrigin::Custom,
    }
}

pub async fn list_saved_pr_inbox_filters_impl(
    store: &store::SqlStore,
) -> Result<SavedPrInboxFilterPage, Error> {
    let load = store.load_saved_pr_inbox_filters().await?;
    let limit = u32::try_from(store::SAVED_PR_INBOX_FILTER_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: FILTER_LIMIT_UNREPRESENTABLE.to_string() })?;
    let filters = load.filters.into_iter().map(saved_filter_dto).collect();
    let rejected = load
        .rejected
        .into_iter()
        .map(|failure| SavedPrInboxFilterRejectionDto {
            id: failure.id,
            name: failure.name,
            sort_order: failure.sort_order,
            origin: SavedPrViewOrigin::Custom,
            reason: rejection_reason(failure.defect),
        })
        .collect();
    Ok(SavedPrInboxFilterPage { filters, rejected, limit, truncated: load.truncated })
}

pub async fn upsert_saved_pr_inbox_filter_impl(
    store: &store::SqlStore,
    input: SavedPrInboxFilterInput,
    clock: &dyn Clock,
) -> Result<SavedPrInboxFilterDto, Error> {
    if let Some(query) = &input.filter.query {
        validated_query(query)?;
    }
    let id = match &input.id {
        Some(raw) => store::RecordId::parse(raw)?,
        None => store::RecordId::generate()?,
    };
    let record = store::SavedPrInboxFilterRecord {
        id,
        name: input.name,
        filter: input.filter,
        sort_order: input.sort_order,
        updated_at: clock.unix_seconds()?,
    };
    store.upsert_saved_pr_inbox_filter(record.clone()).await?;
    Ok(saved_filter_dto(record))
}

pub async fn delete_saved_pr_inbox_filter_impl(
    store: &store::SqlStore,
    filter_id: String,
) -> Result<(), Error> {
    store.delete_saved_pr_inbox_filter(store::RecordId::parse(&filter_id)?).await
}

pub async fn reorder_saved_pr_inbox_filters_impl(
    store: &store::SqlStore,
    ordered_ids: Vec<String>,
    clock: &dyn Clock,
) -> Result<(), Error> {
    let ordered =
        ordered_ids.iter().map(|raw| store::RecordId::parse(raw)).collect::<Result<Vec<_>, _>>()?;
    store.reorder_saved_pr_inbox_filters(ordered, clock.unix_seconds()?).await
}

pub async fn get_pr_inbox_last_used_filter_impl(
    store: &store::SqlStore,
) -> Result<Option<PrInboxLastUsedFilter>, Error> {
    let Some(record) = store.get_pr_inbox_last_used_filter().await? else {
        return Ok(None);
    };
    Ok(Some(PrInboxLastUsedFilter {
        bucket: record.bucket.into(),
        filter: record.filter,
        saved_filter_id: record.saved_filter_id.map(|id| id.as_str().to_string()),
        updated_at: record.updated_at,
    }))
}

pub async fn set_pr_inbox_last_used_filter_impl(
    store: &store::SqlStore,
    last_used: PrInboxLastUsedFilter,
    clock: &dyn Clock,
) -> Result<PrInboxLastUsedFilter, Error> {
    if let Some(query) = &last_used.filter.query {
        validated_query(query)?;
    }
    let saved_filter_id = match &last_used.saved_filter_id {
        Some(raw) => Some(store::RecordId::parse(raw)?),
        None => None,
    };
    let updated_at = clock.unix_seconds()?;
    store
        .set_pr_inbox_last_used_filter(store::PrInboxLastUsedFilterRecord {
            bucket: last_used.bucket.into(),
            filter: last_used.filter.clone(),
            saved_filter_id,
            updated_at,
        })
        .await?;
    Ok(PrInboxLastUsedFilter { updated_at, ..last_used })
}
