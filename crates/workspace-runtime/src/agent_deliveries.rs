use std::collections::BTreeSet;

use git_engine::{
    LocalPullRequest, LocalPullRequestId, LocalPullRequestState, OpenLocalPullRequestOutcome,
    RangeCommit, RevisionBlobSource,
};
use shared_errors::{Error, Result};
use store::{
    LocalDirectoryPath, PullRequestRecord, PullRequestState, RecordId, SqlStore,
    StoredAgentRunDelivery, StoredDeliveredPullRequest, StoredDeliveryMerge,
};

use crate::blocking::run_blocking;
use crate::local_review_quality::timestamp;

pub const UNSETTLED_DELIVERIES: &str = "the merges of agent runs could not be recorded";
const OPERATION: &str = "settle_agent_run_deliveries";
const MAX_RANGE_COMMITS: usize = 5_000;
const MILLIS_PER_SECOND: i64 = 1_000;
const LINK_WINDOW_SECONDS: i64 = 14 * 24 * 60 * 60;

pub async fn settle_linked_deliveries(
    store: &SqlStore,
    provider_repository_id: RecordId,
) -> Result<()> {
    let link =
        store.find_repository_provider_link_by_provider_repository(provider_repository_id).await?;
    let Some(link) = link else {
        return Ok(());
    };
    match store.find_repository(link.local_repository_id).await? {
        Some(repository) => settle_deliveries(store, repository.canonical_git_dir.as_str()).await,
        None => Ok(()),
    }
}

pub(crate) async fn settle_deliveries(store: &SqlStore, repository_id: &str) -> Result<()> {
    let linked_since = timestamp()?.saturating_sub(LINK_WINDOW_SECONDS);
    let known = store.list_agent_run_deliveries(repository_id.to_owned()).await?;
    if known.is_empty() {
        return Ok(());
    }
    let open = known.iter().filter(|delivery| is_open(delivery, linked_since));
    let mut pull_requests = match open.map(delivered_at).min() {
        Some(oldest) => linked_pull_requests(store, repository_id, oldest).await?,
        None => Vec::new(),
    };
    pull_requests.sort_by_key(|record| record.number);
    let path = repository_id.to_owned();
    let settled = run_blocking(OPERATION, move || {
        let mut settled = known.clone();
        settle_local_merges(&path, &mut settled)?;
        for record in &pull_requests {
            settle_pull_request(&path, record, &mut settled)?;
        }
        Ok(known.into_iter().zip(settled).filter(|(before, after)| before != after).collect())
    })
    .await?;
    store.settle_agent_run_deliveries(settled).await
}

fn delivered_at(delivery: &StoredAgentRunDelivery) -> i64 {
    delivery.delivered_at_ms / MILLIS_PER_SECOND
}

fn is_open(delivery: &StoredAgentRunDelivery, linked_since: i64) -> bool {
    let recent = delivered_at(delivery) >= linked_since;
    match delivery.pull_request.as_ref().map(|pull_request| &pull_request.merge) {
        Some(None) => true,
        Some(Some(merge)) => recent && merge.edited.is_none(),
        None => recent,
    }
}

async fn linked_pull_requests(
    store: &SqlStore,
    repository_id: &str,
    updated_since: i64,
) -> Result<Vec<PullRequestRecord>> {
    let directory = LocalDirectoryPath::parse(repository_id)?;
    let Some(repository) = store.find_repository_by_canonical_git_dir(directory).await? else {
        return Ok(Vec::new());
    };
    let link = store.find_repository_provider_link_by_local_repository(repository.id).await?;
    let Some(link) = link else {
        return Ok(Vec::new());
    };
    let mut records = store.list_pull_requests(link.provider_repository_id).await?;
    records.retain(|record| record.provider_updated_at.is_none_or(|at| at >= updated_since));
    Ok(records)
}

fn commits_in(path: &str, base: &str, head: &str) -> Result<Option<Vec<RangeCommit>>> {
    match git_engine::commits_between(path, base, head, MAX_RANGE_COMMITS) {
        Err(Error::RevisionNotFound { .. }) => Ok(None),
        commits => commits,
    }
}

fn settle_local_merges(path: &str, deliveries: &mut [StoredAgentRunDelivery]) -> Result<()> {
    let waiting: BTreeSet<String> = deliveries
        .iter()
        .filter(|delivery| delivery.local_merge.is_none())
        .map(|delivery| delivery.local_pull_request_id.clone())
        .collect();
    for id in waiting {
        let opened = git_engine::open_local_pull_request(path, &LocalPullRequestId::parse(&id)?)?;
        let OpenLocalPullRequestOutcome::Found(LocalPullRequest {
            state: LocalPullRequestState::Merged,
            base_oid,
            head_oid,
            merge_oid: Some(oid),
            ..
        }) = opened
        else {
            continue;
        };
        let Some(merged_at) = RevisionBlobSource::open(path)?.commit_time(&oid)? else {
            continue;
        };
        let of_pull_request =
            |delivery: &StoredAgentRunDelivery| delivery.local_pull_request_id == id;
        let edited = match commits_in(path, &base_oid, &head_oid)? {
            Some(commits) => {
                edited(path, &commits, deliveries.iter().filter(|it| of_pull_request(it)))?
            }
            None => None,
        };
        let merge = StoredDeliveryMerge {
            oid,
            merged_at_ms: merged_at.saturating_mul(MILLIS_PER_SECOND),
            edited,
        };
        for delivery in deliveries.iter_mut().filter(|it| of_pull_request(it)) {
            delivery.local_merge = Some(merge.clone());
        }
    }
    Ok(())
}

fn delivered_tip(delivery: &StoredAgentRunDelivery) -> Option<&String> {
    let head = delivery.commits.as_ref().map(|commits| &commits.head_oid);
    delivery.local_merge.as_ref().map(|merge| &merge.oid).or(head)
}

fn holds(commits: &[RangeCommit], delivery: &StoredAgentRunDelivery) -> bool {
    delivered_tip(delivery).is_some_and(|tip| commits.iter().any(|commit| commit.sha == *tip))
}

fn settle_pull_request(
    path: &str,
    record: &PullRequestRecord,
    deliveries: &mut [StoredAgentRunDelivery],
) -> Result<()> {
    let is_linked = |delivery: &StoredAgentRunDelivery| {
        delivery.pull_request.as_ref().is_some_and(|linked| {
            linked.remote_id == record.remote_pull_request_id
                && linked.provider_repository_id == record.provider_repository_id.as_str()
        })
    };
    if record.state == PullRequestState::Closed {
        for delivery in deliveries.iter_mut().filter(|it| is_linked(it)) {
            delivery.pull_request = None;
        }
        return Ok(());
    }
    if !deliveries.iter().any(|it| it.pull_request.is_none() || is_linked(it)) {
        return Ok(());
    }
    let commits = match &record.base_oid {
        Some(base) => commits_in(path, base.as_str(), record.head_oid.as_str())?,
        None => None,
    };
    for delivery in deliveries.iter_mut().filter(|it| it.pull_request.is_none()) {
        if commits.as_ref().is_some_and(|commits| holds(commits, delivery)) {
            delivery.pull_request = Some(StoredDeliveredPullRequest {
                provider_repository_id: record.provider_repository_id.as_str().to_owned(),
                remote_id: record.remote_pull_request_id.clone(),
                number: record.number,
                merge: None,
            });
        }
    }
    let (PullRequestState::Merged, Some(merged_at)) = (record.state, record.facts.closed_at) else {
        return Ok(());
    };
    let edited = match &commits {
        Some(commits) => edited(path, commits, deliveries.iter().filter(|it| is_linked(it)))?,
        None => None,
    };
    for delivery in deliveries.iter_mut().filter(|it| is_linked(it)) {
        if let Some(linked) = &mut delivery.pull_request {
            linked.merge = Some(StoredDeliveryMerge {
                oid: record.head_oid.as_str().to_owned(),
                merged_at_ms: merged_at.saturating_mul(MILLIS_PER_SECOND),
                edited,
            });
        }
    }
    Ok(())
}

fn edited<'a>(
    path: &str,
    commits: &[RangeCommit],
    deliveries: impl Iterator<Item = &'a StoredAgentRunDelivery>,
) -> Result<Option<bool>> {
    let mut delivered = BTreeSet::new();
    let mut edited_before = Some(false);
    for delivery in deliveries {
        let Some(own) = &delivery.commits else {
            return Ok(None);
        };
        if !holds(commits, delivery) {
            return Ok(None);
        }
        let Some(range) = commits_in(path, &own.base_oid, &own.head_oid)? else {
            return Ok(None);
        };
        delivered.extend(range.into_iter().map(|commit| commit.sha));
        if let Some(merge) = &delivery.local_merge {
            delivered.insert(merge.oid.clone());
            edited_before = either_edited(edited_before, merge.edited);
        }
    }
    let foreign = commits.iter().any(|commit| !commit.is_merge && !delivered.contains(&commit.sha));
    Ok(either_edited(edited_before, Some(foreign)))
}

fn either_edited(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    match (left, right) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}
