use providers::contract::time::Clock;
use shared_errors::{Error, SavedPrViewRejection};
use shared_types::pr_query::PrQuery;
use shared_types::saved_pr_view_ipc::{
    SAVED_PR_VIEW_LIST_LIMIT, SAVED_PR_VIEW_MATCH_LIMIT, SavedPrViewDto, SavedPrViewInput,
    SavedPrViewMatchPreview, SavedPrViewOrigin, SavedPrViewPage, SavedPrViewRejectionDto,
    SavedPrViewResultRow, SavedPrViewResults,
};

use crate::inbox_filters::rejection_reason;

const _: () = assert!(SAVED_PR_VIEW_LIST_LIMIT as i64 == store::SAVED_PR_VIEW_LIST_LIMIT);
const _: () = assert!(SAVED_PR_VIEW_MATCH_LIMIT as i64 == store::PULL_REQUEST_LIST_LIMIT);

const PRESET_SLOTS: [u8; store::DEFAULT_PRESET_COUNT] = [
    store::PRESET_ASSIGNED_TO_ME_SLOT,
    store::PRESET_REVIEW_REQUESTED_SLOT,
    store::PRESET_FAILING_CI_SLOT,
    store::PRESET_STACKED_ON_MY_BRANCHES_SLOT,
];

const UNKNOWN_PROVIDER_ACCOUNT: &str = "provider account is not registered in this store";
const MATCH_COUNT_UNREPRESENTABLE: &str = "saved view match count is unrepresentable as u32";
const STORED_VIEW_UNSCOPED: &str = "stored saved view carries no provider account";
const ORDER_LIMIT_UNREPRESENTABLE: &str = "saved view order bound is unrepresentable as usize";
const RESULT_REPOSITORY_MISMATCH: &str = "saved view rows lost repository identity";

fn preset_ids(account_id: &store::RecordId) -> Result<Vec<store::RecordId>, Error> {
    let mut ids = Vec::with_capacity(PRESET_SLOTS.len());
    for slot in PRESET_SLOTS {
        ids.push(store::preset_id(account_id, slot)?);
    }
    Ok(ids)
}

fn origin(presets: &[store::RecordId], id: &store::RecordId) -> SavedPrViewOrigin {
    if presets.contains(id) { SavedPrViewOrigin::Preset } else { SavedPrViewOrigin::Custom }
}

fn saved_view_dto(
    record: store::SavedPrViewRecord,
    presets: &[store::RecordId],
) -> Result<SavedPrViewDto, Error> {
    let provider_account_id = match &record.provider_account_id {
        Some(owner) => owner.as_str().to_string(),
        None => {
            return Err(Error::Validation {
                reason: format!("{STORED_VIEW_UNSCOPED}: {}", record.id.as_str()),
            });
        }
    };
    let marker = origin(presets, &record.id);
    Ok(SavedPrViewDto {
        id: record.id.as_str().to_string(),
        provider_account_id,
        name: record.name,
        filter: record.filter,
        sort_order: record.sort_order,
        updated_at: record.updated_at,
        origin: marker,
    })
}

fn rejection_dto(
    failure: store::SavedPrViewFailure,
    presets: &[store::RecordId],
) -> Result<SavedPrViewRejectionDto, Error> {
    let id = store::RecordId::parse(&failure.id)?;
    let marker = origin(presets, &id);
    Ok(SavedPrViewRejectionDto {
        id: failure.id,
        name: failure.name,
        sort_order: failure.sort_order,
        origin: marker,
        filter_json: failure.filter_json,
        reason: rejection_reason(failure.defect),
    })
}

fn page(
    load: store::SavedPrViewLoad,
    presets: &[store::RecordId],
) -> Result<SavedPrViewPage, Error> {
    let truncated = load.truncated;
    let mut views = Vec::with_capacity(load.views.len());
    for record in load.views {
        views.push(saved_view_dto(record, presets)?);
    }
    let mut rejected = Vec::with_capacity(load.rejected.len());
    for failure in load.rejected {
        rejected.push(rejection_dto(failure, presets)?);
    }
    Ok(SavedPrViewPage { views, rejected, limit: SAVED_PR_VIEW_LIST_LIMIT, truncated })
}

async fn resolve_account(
    store: &store::SqlStore,
    provider_account_id: &str,
) -> Result<store::ProviderAccountRecord, Error> {
    let account_id = store::RecordId::parse(provider_account_id)?;
    match store.find_provider_account(account_id).await? {
        Some(account) => Ok(account),
        None => Err(Error::Validation {
            reason: format!("{UNKNOWN_PROVIDER_ACCOUNT}: {provider_account_id}"),
        }),
    }
}

fn validated_filter(filter: &PrQuery) -> Result<(), Error> {
    filter.validated()?;
    store::validate_supported(filter)
}

pub async fn list_saved_pr_views_impl(
    store: &store::SqlStore,
    provider_account_id: String,
    clock: &dyn Clock,
) -> Result<SavedPrViewPage, Error> {
    let account = resolve_account(store, &provider_account_id).await?;
    let account_id = account.id.clone();
    let presets = preset_ids(&account_id)?;

    store.seed_default_presets_once(account, clock.unix_seconds()?).await?;
    let load = store.load_saved_pr_views_owned_by_account(account_id).await?;
    page(load, &presets)
}

pub async fn upsert_saved_pr_view_impl(
    store: &store::SqlStore,
    provider_account_id: String,
    view: SavedPrViewInput,
    clock: &dyn Clock,
) -> Result<SavedPrViewDto, Error> {
    let account = resolve_account(store, &provider_account_id).await?;
    let account_id = account.id;
    validated_filter(&view.filter)?;

    let id = match &view.id {
        Some(raw) => store::RecordId::parse(raw)?,
        None => store::RecordId::generate()?,
    };
    let record = store::SavedPrViewRecord {
        id,
        provider_account_id: Some(account_id.clone()),
        name: view.name,
        filter: view.filter,
        sort_order: view.sort_order,
        updated_at: clock.unix_seconds()?,
    };
    let stored = record.clone();
    store.upsert_saved_pr_view_for_account(account_id.clone(), record).await?;

    let presets = preset_ids(&account_id)?;
    saved_view_dto(stored, &presets)
}

pub async fn delete_saved_pr_view_impl(
    store: &store::SqlStore,
    provider_account_id: String,
    view_id: String,
) -> Result<(), Error> {
    let account = resolve_account(store, &provider_account_id).await?;
    let id = store::RecordId::parse(&view_id)?;
    store.delete_saved_pr_view(account.id, id).await
}

pub async fn reorder_saved_pr_views_impl(
    store: &store::SqlStore,
    provider_account_id: String,
    ordered_ids: Vec<String>,
    clock: &dyn Clock,
) -> Result<(), Error> {
    let account = resolve_account(store, &provider_account_id).await?;
    let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: ORDER_LIMIT_UNREPRESENTABLE.to_string() })?;
    if ordered_ids.len() > limit {
        return Err(Error::SavedPrView {
            reason: SavedPrViewRejection::OrderTooLarge { requested: ordered_ids.len(), limit },
        });
    }
    let mut ordered = Vec::with_capacity(ordered_ids.len());
    for raw in &ordered_ids {
        ordered.push(store::RecordId::parse(raw)?);
    }
    let reordered_at = clock.unix_seconds()?;
    store.reorder_saved_pr_views(account.id, ordered, reordered_at).await
}

pub async fn preview_saved_pr_view_matches_impl(
    store: &store::SqlStore,
    provider_account_id: String,
    filter: PrQuery,
) -> Result<SavedPrViewMatchPreview, Error> {
    let account = resolve_account(store, &provider_account_id).await?;
    validated_filter(&filter)?;
    let count =
        store.count_pull_requests_matching_filter_for_accounts(vec![account.id], filter).await?;
    let matched = u32::try_from(count.matched)
        .map_err(|_| Error::Validation { reason: MATCH_COUNT_UNREPRESENTABLE.to_string() })?;
    Ok(SavedPrViewMatchPreview {
        matched,
        truncated: count.truncated,
        limit: SAVED_PR_VIEW_MATCH_LIMIT,
    })
}

async fn matches_for_accounts(
    store: &store::SqlStore,
    account_ids: Vec<store::RecordId>,
    filter: PrQuery,
) -> Result<SavedPrViewResults, Error> {
    validated_filter(&filter)?;
    let matches =
        store.list_pull_requests_matching_filter_for_accounts(account_ids, filter).await?;
    if matches.pull_requests.len() != matches.repositories.len() {
        return Err(Error::Validation { reason: RESULT_REPOSITORY_MISMATCH.to_string() });
    }
    let rows = matches
        .pull_requests
        .into_iter()
        .zip(matches.repositories)
        .map(|(pull_request, repository)| SavedPrViewResultRow {
            pull_request: crate::pull_requests::normalize_pull_request(pull_request),
            repository_remote_id: repository.remote_id,
            repository_full_path: repository.full_path,
        })
        .collect();
    Ok(SavedPrViewResults { rows, truncated: matches.truncated })
}

pub async fn list_saved_pr_view_matches_impl(
    store: &store::SqlStore,
    provider_account_id: String,
    filter: PrQuery,
) -> Result<SavedPrViewResults, Error> {
    let account = resolve_account(store, &provider_account_id).await?;
    matches_for_accounts(store, vec![account.id], filter).await
}

pub async fn search_pull_requests_impl(
    store: &store::SqlStore,
    provider_account_id: Option<String>,
    filter: PrQuery,
) -> Result<SavedPrViewResults, Error> {
    let account_ids = match provider_account_id {
        Some(id) => vec![resolve_account(store, &id).await?.id],
        None => {
            store.list_provider_accounts().await?.into_iter().map(|account| account.id).collect()
        }
    };
    matches_for_accounts(store, account_ids, filter).await
}
