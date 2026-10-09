use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::pull_request_change_size::ChangeSizeStatus;
use shared_types::{
    DurationSample, PrInsightsUnavailableReason, PrSizeBand, RepositoryPrInsights,
    RepositoryPrInsightsState, SizeReviewRounds,
};
use store::{
    LocalDirectoryPath, PullRequestRecord, PullRequestState, PullRequestSyncScope,
    PullRequestSyncStatus, SqlStore, StoreHandle,
};

const MEDIUM_PR_LINES: i64 = 200;
const LARGE_PR_LINES: i64 = 500;
const PERCENT: u64 = 100;
const MAX_INSIGHT_PAGES: usize = 100;
const INVALID_FLOW_FACTS: &str = "stored pull request flow facts are inconsistent";
const INVALID_REPOSITORY_PATH: &str = "pull request insight repository path is not UTF-8";

fn unavailable(reason: PrInsightsUnavailableReason) -> RepositoryPrInsightsState {
    RepositoryPrInsightsState::Unavailable { reason }
}

fn duration_sample(mut seconds: Vec<u64>) -> DurationSample {
    seconds.sort_unstable();
    let count = seconds.len() as u64;
    let median_seconds = if seconds.is_empty() {
        None
    } else {
        let middle = seconds.len() / 2;
        if seconds.len() % 2 == 0 {
            Some(((u128::from(seconds[middle - 1]) + u128::from(seconds[middle])) / 2) as u64)
        } else {
            Some(seconds[middle])
        }
    };
    DurationSample { count, median_seconds }
}

fn size_band(record: &PullRequestRecord) -> Option<PrSizeBand> {
    if record.facts.change_size_status == Some(ChangeSizeStatus::TooLarge) {
        return Some(PrSizeBand::Large);
    }
    let lines = record.facts.additions?.checked_add(record.facts.deletions?)?;
    Some(if lines >= LARGE_PR_LINES {
        PrSizeBand::Large
    } else if lines >= MEDIUM_PR_LINES {
        PrSizeBand::Medium
    } else {
        PrSizeBand::Small
    })
}

pub fn compute(
    provider_repository_id: &str,
    records: &[PullRequestRecord],
) -> Result<RepositoryPrInsights> {
    let mut first_reviews = Vec::new();
    let mut open_times = Vec::new();
    let mut size_review_rounds = [
        SizeReviewRounds {
            size: PrSizeBand::Small,
            pull_requests: 0,
            reviewed_pull_requests: 0,
            review_rounds: 0,
        },
        SizeReviewRounds {
            size: PrSizeBand::Medium,
            pull_requests: 0,
            reviewed_pull_requests: 0,
            review_rounds: 0,
        },
        SizeReviewRounds {
            size: PrSizeBand::Large,
            pull_requests: 0,
            reviewed_pull_requests: 0,
            review_rounds: 0,
        },
    ];
    let mut as_of = 0;
    let mut merged = 0;
    let mut closed = 0;
    let mut open = 0;
    let mut open_large = 0;
    for record in records {
        if record.provider_repository_id.as_str() != provider_repository_id
            || record.fetched_at < 0
            || record.facts.created_at.is_some_and(|created| created > record.fetched_at)
            || record.facts.closed_at.is_some_and(|closed| closed > record.fetched_at)
            || record.facts.first_review_at.is_some_and(|reviewed| reviewed > record.fetched_at)
        {
            return Err(Error::Validation { reason: INVALID_FLOW_FACTS.to_owned() });
        }
        record.validated()?;
        as_of = as_of.max(record.fetched_at);
        let is_open = matches!(record.state, PullRequestState::Open | PullRequestState::Locked);
        match record.state {
            PullRequestState::Merged => merged += 1,
            PullRequestState::Closed => closed += 1,
            PullRequestState::Open | PullRequestState::Locked => open += 1,
        }
        if let Some(created) = record.facts.created_at {
            if let Some(reviewed) = record.facts.first_review_at {
                first_reviews
                    .push(u64::try_from(reviewed - created).map_err(|_| Error::Validation {
                        reason: INVALID_FLOW_FACTS.to_owned(),
                    })?);
            }
            let end = if is_open { Some(record.fetched_at) } else { record.facts.closed_at };
            if let Some(end) = end.filter(|end| *end >= created) {
                open_times
                    .push(u64::try_from(end - created).map_err(|_| Error::Validation {
                        reason: INVALID_FLOW_FACTS.to_owned(),
                    })?);
            }
        }
        if let Some(band) = size_band(record) {
            let index = match band {
                PrSizeBand::Small => 0,
                PrSizeBand::Medium => 1,
                PrSizeBand::Large => 2,
            };
            let bucket = &mut size_review_rounds[index];
            bucket.pull_requests += 1;
            if let Some(rounds) = record.facts.review_rounds {
                if rounds > 0 {
                    bucket.reviewed_pull_requests += 1;
                }
                let rounds = u64::try_from(rounds)
                    .map_err(|_| Error::Validation { reason: INVALID_FLOW_FACTS.to_owned() })?;
                bucket.review_rounds = bucket
                    .review_rounds
                    .checked_add(rounds)
                    .ok_or_else(|| Error::Validation { reason: INVALID_FLOW_FACTS.to_owned() })?;
            }
            if band == PrSizeBand::Large && is_open {
                open_large += 1;
            }
        }
    }
    let sized: u64 = size_review_rounds.iter().map(|bucket| bucket.pull_requests).sum();
    let large = size_review_rounds[2].pull_requests;
    let large_share_percent =
        if sized > 0 { Some(((large * PERCENT) / sized) as u8) } else { None };
    Ok(RepositoryPrInsights {
        provider_repository_id: provider_repository_id.to_owned(),
        as_of,
        medium_pr_lines: MEDIUM_PR_LINES as u64,
        large_pr_lines: LARGE_PR_LINES as u64,
        pull_requests: records.len() as u64,
        merged_pull_requests: merged,
        closed_pull_requests: closed,
        open_pull_requests: open,
        time_to_first_review: duration_sample(first_reviews),
        time_open: duration_sample(open_times),
        size_review_rounds: size_review_rounds.into(),
        sized_pull_requests: sized,
        large_pull_requests: large,
        open_large_pull_requests: open_large,
        large_share_percent,
        suggest_split_into_stack: open_large > 0,
    })
}

pub async fn load(
    path: &Path,
    sql: &SqlStore,
    cache: &StoreHandle,
) -> Result<RepositoryPrInsightsState> {
    let raw_path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_PATH.to_owned() })?;
    let canonical = match git_engine::repository_identity(raw_path) {
        Ok(canonical) => canonical,
        Err(Error::RepositoryNotFound { .. } | Error::RepositoryPathUnavailable { .. }) => {
            return Ok(unavailable(PrInsightsUnavailableReason::Repository));
        }
        Err(error) => return Err(error),
    };
    let raw_canonical = canonical
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_PATH.to_owned() })?;
    let git_dir = LocalDirectoryPath::parse(raw_canonical)?;
    let Some(repository) = sql.find_repository_by_canonical_git_dir(git_dir).await? else {
        return Ok(unavailable(PrInsightsUnavailableReason::ProviderLink));
    };
    let Some(link) = sql.find_repository_provider_link_by_local_repository(repository.id).await?
    else {
        return Ok(unavailable(PrInsightsUnavailableReason::ProviderLink));
    };
    let scope = PullRequestSyncScope {
        provider_account_id: match sql
            .find_provider_repository(link.provider_repository_id.clone())
            .await?
        {
            Some(provider_repository) => provider_repository.provider_account_id,
            None => return Ok(unavailable(PrInsightsUnavailableReason::ProviderLink)),
        },
        provider_repository_id: link.provider_repository_id,
    };
    let state = match sql.find_pull_request_sync_state(scope.clone()).await? {
        Some(state) => state,
        None => return Ok(unavailable(PrInsightsUnavailableReason::SyncedData)),
    };
    if state.status != PullRequestSyncStatus::Complete {
        return Ok(unavailable(PrInsightsUnavailableReason::IncompleteSync));
    }
    let repository_id = scope.provider_repository_id.as_str();
    if let Some(insights) =
        store::get_pr_flow_insights_cache(cache, repository_id, state.generation, state.revision)?
    {
        let current = sql.find_pull_request_sync_state(scope.clone()).await?;
        return Ok(match current {
            Some(current)
                if current.generation == state.generation
                    && current.revision == state.revision
                    && current.status == PullRequestSyncStatus::Complete =>
            {
                RepositoryPrInsightsState::Available { insights }
            }
            _ => unavailable(PrInsightsUnavailableReason::IncompleteSync),
        });
    }
    let mut records = Vec::new();
    let mut cursor = None;
    for _ in 0..MAX_INSIGHT_PAGES {
        let page = sql.read_pull_request_cache(scope.clone(), cursor).await?;
        if page.state.as_ref().is_none_or(|current| {
            current.generation != state.generation
                || current.revision != state.revision
                || current.status != PullRequestSyncStatus::Complete
        }) {
            return Ok(unavailable(PrInsightsUnavailableReason::IncompleteSync));
        }
        records.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => {
                cursor = None;
                break;
            }
        }
    }
    if cursor.is_some() {
        return Ok(unavailable(PrInsightsUnavailableReason::TooManyPullRequests));
    }
    match sql.find_pull_request_sync_state(scope.clone()).await? {
        Some(current)
            if current.generation == state.generation
                && current.revision == state.revision
                && current.status == PullRequestSyncStatus::Complete => {}
        _ => return Ok(unavailable(PrInsightsUnavailableReason::IncompleteSync)),
    }
    let mut insights = compute(repository_id, &records)?;
    if records.is_empty() {
        if let Some(completed_at) = state.last_complete_at {
            insights.as_of = completed_at;
        }
    }
    store::put_pr_flow_insights_cache(
        cache,
        repository_id,
        state.generation,
        state.revision,
        &insights,
    )?;
    Ok(RepositoryPrInsightsState::Available { insights })
}
