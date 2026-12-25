use crate::remote_stacks::mark_stacks;
use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::PrTeamMembershipStatus;
use shared_types::pr_query::PrQueryState;
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrCacheFreshness, PrPageResponse, PrStaleReason, PrSyncStatus,
    PrSyncSummary,
};
use store::PULL_REQUEST_SYNC_STATE_TABLE;

const _: () =
    assert!(shared_types::PULL_REQUEST_LIST_LIMIT as i64 == store::PULL_REQUEST_LIST_LIMIT);
const _: () =
    assert!(shared_types::MAX_PULL_REQUEST_PAGE_SIZE as usize == store::MAX_PULL_REQUEST_PAGE_SIZE);

const WINDOW_ARITHMETIC_OVERFLOW: &str = "page window calculation overflowed";

pub fn stack_designation(
    name: Option<&str>,
    position: Option<i64>,
    size: Option<i64>,
) -> Option<String> {
    let place = position.map(|position| match size {
        Some(size) => format!("#{position} of {size}"),
        None => format!("#{position}"),
    });
    match (name, place) {
        (Some(name), Some(place)) => Some(format!("{name} · {place}")),
        (None, Some(place)) => Some(place),
        (Some(name), None) => Some(name.to_owned()),
        (None, None) => None,
    }
}

fn invalid_page_limit_message() -> String {
    format!(
        "page limit must be between {} and {}",
        shared_types::MIN_PULL_REQUEST_PAGE_SIZE,
        shared_types::MAX_PULL_REQUEST_PAGE_SIZE
    )
}

fn window_limit_exceeded_message() -> String {
    format!(
        "requested page window exceeds the store limit of {}",
        shared_types::PULL_REQUEST_LIST_LIMIT
    )
}

pub fn map_store_pr_state_to_filter(state: store::PullRequestState) -> PrQueryState {
    match state {
        store::PullRequestState::Open => PrQueryState::Open,
        store::PullRequestState::Merged => PrQueryState::Merged,
        store::PullRequestState::Closed => PrQueryState::Closed,
        store::PullRequestState::Locked => PrQueryState::Locked,
    }
}

pub fn map_sync_status(status: store::PullRequestSyncStatus) -> PrSyncStatus {
    match status {
        store::PullRequestSyncStatus::Partial => PrSyncStatus::Partial,
        store::PullRequestSyncStatus::Complete => PrSyncStatus::Complete,
        store::PullRequestSyncStatus::Failed => PrSyncStatus::Failed,
    }
}

pub fn normalize_pull_request(record: store::PullRequestRecord) -> NormalizedPullRequest {
    let mergeability = record.mergeability();
    let review_decision = record.shared_review_decision();
    NormalizedPullRequest {
        id: record.id.as_str().to_string(),
        provider_repository_id: record.provider_repository_id.as_str().to_string(),
        remote_pull_request_id: record.remote_pull_request_id,
        number: record.number,
        title: record.title,
        state: map_store_pr_state_to_filter(record.state),
        head_oid: record.head_oid.as_str().to_string(),
        fetched_at: record.fetched_at,
        base_oid: record.base_oid.map(|oid| oid.as_str().to_string()),
        author: record.author,
        labels: record.labels,
        review_decision,
        provider_updated_at: record.provider_updated_at,
        display: shared_types::PullRequestDisplay {
            head_branch: record.facts.head_ref_name.or(record.display.head_branch.clone()),
            base_branch: record.facts.base_ref_name.or(record.display.base_branch.clone()),
            ci_rollup: record.facts.ci_status.or(record.display.ci_rollup.clone()),
            additions: record.facts.additions.or(record.display.additions),
            deletions: record.facts.deletions.or(record.display.deletions),
            changed_file_count: record.facts.changes_count.or(record.display.changed_file_count),
            created_at: record.facts.created_at.or(record.display.created_at),
            closed_at: record.facts.closed_at.or(record.display.closed_at),
            mergeability,
            ..record.display
        },
    }
}

pub fn derive_freshness(
    state: Option<&store::PullRequestSyncState>,
    now: i64,
) -> Result<PrCacheFreshness, Error> {
    let state = match state {
        None => return Ok(PrCacheFreshness::Offline),
        Some(state) => state,
    };

    match state.status {
        store::PullRequestSyncStatus::Complete => match state.last_complete_at {
            Some(fetched_at)
                if now.saturating_sub(fetched_at)
                    > crate::pull_request_sync::COMPLETE_SYNC_TTL_SECONDS =>
            {
                Ok(PrCacheFreshness::Stale {
                    fetched_at: Some(fetched_at),
                    reason: PrStaleReason::Expired,
                })
            }
            Some(fetched_at) => Ok(PrCacheFreshness::Fresh { fetched_at }),
            None => Err(Error::Store {
                operation: "derive_freshness",
                table: PULL_REQUEST_SYNC_STATE_TABLE.to_string(),
                detail: "complete sync state missing last_complete_at".to_string(),
            }),
        },
        store::PullRequestSyncStatus::Partial => {
            let reason =
                if crate::pull_request_sync::partial_sync_in_progress(state.last_attempt_at, now) {
                    PrStaleReason::RefreshInProgress
                } else {
                    PrStaleReason::RefreshStalled
                };
            Ok(PrCacheFreshness::Stale { fetched_at: state.last_page_at, reason })
        }
        store::PullRequestSyncStatus::Failed => match state.failure.as_ref() {
            Some(store::PullRequestSyncFailure::Offline) => Ok(PrCacheFreshness::Offline),
            Some(store::PullRequestSyncFailure::Authentication) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::Authentication,
            }),
            Some(store::PullRequestSyncFailure::RateLimited { .. }) => {
                Ok(PrCacheFreshness::Stale {
                    fetched_at: state.last_complete_at,
                    reason: PrStaleReason::RateLimited,
                })
            }
            Some(store::PullRequestSyncFailure::Provider(_)) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::Provider,
            }),
            Some(store::PullRequestSyncFailure::InvalidPage) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::InvalidPage,
            }),
            Some(store::PullRequestSyncFailure::PageCap) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::PageCap,
            }),
            None => Err(Error::Store {
                operation: "derive_freshness",
                table: PULL_REQUEST_SYNC_STATE_TABLE.to_string(),
                detail: "failed sync state missing failure reason".to_string(),
            }),
        },
    }
}

pub fn validate_page_bounds(page: u32, limit: u32) -> Result<(), Error> {
    if !(shared_types::MIN_PULL_REQUEST_PAGE_SIZE..=shared_types::MAX_PULL_REQUEST_PAGE_SIZE)
        .contains(&limit)
    {
        return Err(Error::Validation { reason: invalid_page_limit_message() });
    }
    let window_start = match (page as u64).checked_mul(limit as u64) {
        Some(product) => product,
        None => return Err(Error::Validation { reason: WINDOW_ARITHMETIC_OVERFLOW.to_string() }),
    };
    if window_start > shared_types::PULL_REQUEST_LIST_LIMIT as u64 {
        return Err(Error::Validation { reason: window_limit_exceeded_message() });
    }
    Ok(())
}

pub fn process_cache_snapshot(
    snapshot: store::PullRequestCacheSnapshot,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
    now: i64,
    provider_account_id: String,
) -> Result<PrPageResponse, Error> {
    let freshness = derive_freshness(snapshot.state.as_ref(), now)?;
    let truncated = snapshot.next_cursor.is_some();
    let offset = (page as usize) * (limit as usize);
    let mut remaining = snapshot
        .items
        .into_iter()
        .filter(|item| match &state_filter {
            Some(filter) => map_store_pr_state_to_filter(item.state) == *filter,
            None => true,
        })
        .skip(offset);
    let items: Vec<NormalizedPullRequest> =
        remaining.by_ref().take(limit as usize).map(normalize_pull_request).collect();
    let returned = items.len();
    let has_more = remaining.next().is_some();

    Ok(PrPageResponse {
        items,
        page,
        limit,
        returned,
        has_more,
        truncated,
        freshness,
        provider_account_id,
        needs_fact_refresh: snapshot.needs_fact_refresh,
    })
}

pub fn is_gitlab_change_size_too_large(
    provider_kind: store::StoredProviderKind,
    facts: &store::PullRequestFacts,
    head_oid: &store::CommitOid,
    base_oid: Option<&store::CommitOid>,
) -> bool {
    provider_kind == store::StoredProviderKind::GitLab
        && facts.change_size_status
            == Some(shared_types::pull_request_change_size::ChangeSizeStatus::TooLarge)
        && facts.change_size_head_oid.as_ref() == Some(head_oid)
        && facts.change_size_base_oid.as_ref() == base_oid
}

pub async fn cached_open_pull_requests(
    store: &store::SqlStore,
    scope: store::PullRequestSyncScope,
) -> Result<Vec<NormalizedPullRequest>, Error> {
    let open = Some(store::PullRequestState::Open);
    let snapshot = store.read_pull_request_cache_filtered(scope, open, None).await?;
    Ok(snapshot.items.into_iter().map(normalize_pull_request).collect())
}

pub async fn list_cached_pull_requests_for_scope(
    store: &store::SqlStore,
    scope: store::PullRequestSyncScope,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
    clock: &dyn Clock,
) -> Result<PrPageResponse, Error> {
    validate_page_bounds(page, limit)?;
    let provider_account_id = scope.provider_account_id.as_str().to_string();
    let snapshot = store
        .read_pull_request_cache_filtered(
            scope.clone(),
            state_filter.as_ref().map(|state| match state {
                PrQueryState::Open => store::PullRequestState::Open,
                PrQueryState::Merged => store::PullRequestState::Merged,
                PrQueryState::Closed => store::PullRequestState::Closed,
                PrQueryState::Locked => store::PullRequestState::Locked,
            }),
            None,
        )
        .await?;
    let now = clock.unix_seconds()?;
    let mut response =
        process_cache_snapshot(snapshot, state_filter, page, limit, now, provider_account_id)?;
    mark_stacks(&mut response.items, &cached_open_pull_requests(store, scope).await?);
    Ok(response)
}

pub async fn list_cached_pull_requests_impl(
    store: &store::SqlStore,
    scope: store::PullRequestSyncScope,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
) -> Result<PrPageResponse, Error> {
    list_cached_pull_requests_for_scope(store, scope, state_filter, page, limit, &SystemClock).await
}

pub fn sync_pull_requests_impl(
    scope: &store::PullRequestSyncScope,
    state: &store::PullRequestSyncState,
    pages_walked: usize,
    skipped: usize,
    team_membership: PrTeamMembershipStatus,
) -> PrSyncSummary {
    PrSyncSummary::Synced {
        pages_walked,
        status: map_sync_status(state.status),
        provider_account_id: scope.provider_account_id.as_str().to_string(),
        team_membership,
        skipped,
    }
}

pub async fn get_pull_request_details_impl(
    store: &store::SqlStore,
    pr_id: String,
) -> Result<NormalizedPullRequest, Error> {
    let id = store::RecordId::parse(&pr_id)?;
    let found = store.find_pull_request(id).await?;
    match found {
        Some(record) => {
            let scope = store::PullRequestSyncScope {
                provider_account_id: store
                    .find_provider_repository(record.provider_repository_id.clone())
                    .await?
                    .ok_or_else(|| Error::RecordNotFound {
                        table: store::PULL_REQUEST_TABLE,
                        detail: format!("repository of pull request {pr_id} not found"),
                    })?
                    .provider_account_id,
                provider_repository_id: record.provider_repository_id.clone(),
            };
            let mut found = normalize_pull_request(record);
            mark_stacks([&mut found], &cached_open_pull_requests(store, scope).await?);
            Ok(found)
        }
        None => Err(Error::RecordNotFound {
            table: store::PULL_REQUEST_TABLE,
            detail: format!("pull request {pr_id} not found"),
        }),
    }
}
