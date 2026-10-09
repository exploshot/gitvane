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
        match record.state {
            PullRequestState::Merged => merged += 1,
            PullRequestState::Closed => closed += 1,
            PullRequestState::Open => open += 1,
            PullRequestState::Locked => {}
        }
        if let Some(created) = record.facts.created_at {
            if let Some(reviewed) = record.facts.first_review_at {
                first_reviews
                    .push(u64::try_from(reviewed - created).map_err(|_| Error::Validation {
                        reason: INVALID_FLOW_FACTS.to_owned(),
                    })?);
            }
            let end = if record.state == PullRequestState::Open {
                Some(record.fetched_at)
            } else {
                record.facts.closed_at
            };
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
            if band == PrSizeBand::Large && record.state == PullRequestState::Open {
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

pub async fn load(path: &Path, sql: &SqlStore, cache: &StoreHandle) -> RepositoryPrInsightsState {
    let Some(raw_path) = path.to_str() else {
        return unavailable(PrInsightsUnavailableReason::Repository);
    };
    let Ok(canonical) = git_engine::repository_identity(raw_path) else {
        return unavailable(PrInsightsUnavailableReason::Repository);
    };
    let Some(raw_canonical) = canonical.to_str() else {
        return unavailable(PrInsightsUnavailableReason::Repository);
    };
    let Ok(git_dir) = LocalDirectoryPath::parse(raw_canonical) else {
        return unavailable(PrInsightsUnavailableReason::Repository);
    };
    let repository = match sql.find_repository_by_canonical_git_dir(git_dir).await {
        Ok(Some(repository)) => repository,
        Ok(None) => return unavailable(PrInsightsUnavailableReason::ProviderLink),
        Err(_) => return unavailable(PrInsightsUnavailableReason::Store),
    };
    let link = match sql.find_repository_provider_link_by_local_repository(repository.id).await {
        Ok(Some(link)) => link,
        Ok(None) => return unavailable(PrInsightsUnavailableReason::ProviderLink),
        Err(_) => return unavailable(PrInsightsUnavailableReason::Store),
    };
    let scope = PullRequestSyncScope {
        provider_account_id: match sql
            .find_provider_repository(link.provider_repository_id.clone())
            .await
        {
            Ok(Some(provider_repository)) => provider_repository.provider_account_id,
            Ok(None) => return unavailable(PrInsightsUnavailableReason::ProviderLink),
            Err(_) => return unavailable(PrInsightsUnavailableReason::Store),
        },
        provider_repository_id: link.provider_repository_id,
    };
    let state = match sql.find_pull_request_sync_state(scope.clone()).await {
        Ok(Some(state)) => state,
        Ok(None) => return unavailable(PrInsightsUnavailableReason::SyncedData),
        Err(_) => return unavailable(PrInsightsUnavailableReason::Store),
    };
    if state.status != PullRequestSyncStatus::Complete {
        return unavailable(PrInsightsUnavailableReason::IncompleteSync);
    }
    let repository_id = scope.provider_repository_id.as_str();
    match store::get_pr_flow_insights_cache(cache, repository_id, state.generation, state.revision)
    {
        Ok(Some(insights)) => {
            let current = sql.find_pull_request_sync_state(scope.clone()).await;
            return match current {
                Ok(Some(current))
                    if current.generation == state.generation
                        && current.revision == state.revision
                        && current.status == PullRequestSyncStatus::Complete =>
                {
                    RepositoryPrInsightsState::Available { insights }
                }
                Ok(_) => unavailable(PrInsightsUnavailableReason::IncompleteSync),
                Err(_) => unavailable(PrInsightsUnavailableReason::Store),
            };
        }
        Ok(None) => {}
        Err(_) => return unavailable(PrInsightsUnavailableReason::Store),
    }
    let mut records = Vec::new();
    let mut cursor = None;
    for _ in 0..MAX_INSIGHT_PAGES {
        let page = match sql.read_pull_request_cache(scope.clone(), cursor).await {
            Ok(page) => page,
            Err(_) => return unavailable(PrInsightsUnavailableReason::Store),
        };
        if page.state.as_ref().is_none_or(|current| {
            current.generation != state.generation
                || current.revision != state.revision
                || current.status != PullRequestSyncStatus::Complete
        }) {
            return unavailable(PrInsightsUnavailableReason::IncompleteSync);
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
        return unavailable(PrInsightsUnavailableReason::TooManyPullRequests);
    }
    match sql.find_pull_request_sync_state(scope.clone()).await {
        Ok(Some(current))
            if current.generation == state.generation
                && current.revision == state.revision
                && current.status == PullRequestSyncStatus::Complete => {}
        Ok(_) => return unavailable(PrInsightsUnavailableReason::IncompleteSync),
        Err(_) => return unavailable(PrInsightsUnavailableReason::Store),
    }
    let mut insights = match compute(repository_id, &records) {
        Ok(insights) => insights,
        Err(_) => return unavailable(PrInsightsUnavailableReason::Store),
    };
    if records.is_empty() {
        if let Some(completed_at) = state.last_complete_at {
            insights.as_of = completed_at;
        }
    }
    if store::put_pr_flow_insights_cache(
        cache,
        repository_id,
        state.generation,
        state.revision,
        &insights,
    )
    .is_err()
    {
        return unavailable(PrInsightsUnavailableReason::Store);
    }
    RepositoryPrInsightsState::Available { insights }
}
