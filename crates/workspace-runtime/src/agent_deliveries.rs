use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use git_engine::{
    LocalPullRequest, LocalPullRequestId, LocalPullRequestState, OpenLocalPullRequestOutcome,
    RangeCommit, RevisionBlobSource,
};
use shared_errors::{Error, Result};
use shared_types::agent_runtime::{AgentRun, IsolationClass};
use store::{
    ProviderRepositoryRecord, PullRequestRecord, PullRequestState, RecordId, RepositoryRecord,
    SqlStore, StoredAgentRunCommits, StoredAgentRunDelivery, StoredDeliveredPullRequest,
    StoredDeliveryMerge,
};

use crate::blocking::run_blocking;
use crate::local_review_quality::timestamp;
use crate::review_inventory::matching_remote_name;

pub const UNSETTLED_DELIVERIES: &str = "the merges of agent runs could not be recorded";
const UNRECORDED_DELIVERY: &str = "the pull request of an agent run could not be recorded";
const UNRECORDED_COMMITS: &str = "the commits of an agent run could not be recorded";
const OPERATION: &str = "settle_agent_run_deliveries";
const MAX_RANGE_COMMITS: usize = 5_000;
pub(crate) const MILLIS_PER_SECOND: i64 = 1_000;
const LINK_WINDOW_SECONDS: i64 = 14 * 24 * 60 * 60;

pub(crate) async fn record_delivery(
    store: &SqlStore,
    run: &AgentRun,
    delivery: StoredAgentRunDelivery,
) {
    if let Some(path) = &run.worktree_path
        && let Err(error) = record_written_commits(store, path.into(), run, &delivery).await
    {
        tracing::warn!(%error, "{UNRECORDED_COMMITS}");
    }
    if let Err(error) = store.record_agent_run_delivery(delivery).await {
        tracing::warn!(%error, "{UNRECORDED_DELIVERY}");
    }
}

async fn record_written_commits(
    store: &SqlStore,
    worktree: PathBuf,
    run: &AgentRun,
    delivery: &StoredAgentRunDelivery,
) -> Result<()> {
    let Some(range) = delivery.commits.clone() else {
        return Ok(());
    };
    let started = run.created_at_ms / MILLIS_PER_SECOND;
    let sandboxed = run.required_isolation == IsolationClass::MicroVm;
    let commits = run_blocking(OPERATION, move || {
        let (base, head) = (&range.base_oid, &range.head_oid);
        git_engine::worktree_created_commits(&worktree, base, head, started, sandboxed)
    })
    .await?;
    store
        .record_agent_run_commits(StoredAgentRunCommits {
            run_id: delivery.run_id.clone(),
            repository_id: delivery.repository_id.clone(),
            written_at_ms: delivery.delivered_at_ms,
            commits,
        })
        .await
}

pub async fn settle_linked_deliveries(
    store: &SqlStore,
    provider_repository_id: RecordId,
) -> Result<()> {
    let recent = timestamp()?.saturating_sub(LINK_WINDOW_SECONDS);
    let mut waiting = Vec::new();
    for repository in store.list_repositories().await? {
        let path = repository.canonical_git_dir.as_str().to_owned();
        let known = store.list_agent_run_deliveries(path).await?;
        if known.iter().any(|delivery| is_open(delivery, recent)) {
            waiting.push((repository, known));
        }
    }
    let known = waiting.iter().flat_map(|(_, known)| known);
    let Some(oldest) = oldest_open(known, recent) else {
        return Ok(());
    };
    let Some(remote) = store.find_provider_repository(provider_repository_id.clone()).await? else {
        return Ok(());
    };
    let mut requests =
        store.list_pull_requests_updated_since(provider_repository_id, oldest).await?;
    requests.sort_by_key(|record| record.number);
    let requests = Arc::new(requests);
    for (repository, known) in waiting {
        let settled = match is_checkout_of(store, &repository, &remote).await {
            Ok(false) => continue,
            Ok(true) => {
                let path = repository.canonical_git_dir.as_str().to_owned();
                settle_checkout(store, path, known, recent, Arc::clone(&requests)).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = settled {
            tracing::warn!(%error, "{UNSETTLED_DELIVERIES}");
        }
    }
    Ok(())
}

pub(crate) async fn settle_local_deliveries(store: &SqlStore, repository_id: &str) -> Result<()> {
    let known = store.list_agent_run_deliveries(repository_id.to_owned()).await?;
    if known.iter().all(|delivery| delivery.local_merge.is_some()) {
        return Ok(());
    }
    settle_checkout(store, repository_id.to_owned(), known, i64::MIN, Arc::default()).await
}

pub(crate) async fn is_checkout_of(
    store: &SqlStore,
    repository: &RepositoryRecord,
    remote: &ProviderRepositoryRecord,
) -> Result<bool> {
    let linked =
        store.find_repository_provider_link_by_local_repository(repository.id.clone()).await?;
    if let Some(link) = linked {
        return Ok(link.provider_repository_id == remote.id);
    }
    let account = store.find_provider_account(remote.provider_account_id.clone()).await?;
    let Some(account) = account else {
        return Ok(false);
    };
    let path = repository.canonical_git_dir.as_str().to_owned();
    let url = format!("https://{}/{}", account.host.as_str(), remote.full_path);
    let remote_name =
        run_blocking(OPERATION, move || matching_remote_name(&checkout_path(&path)?, &url)).await?;
    Ok(remote_name.is_some())
}

fn checkout_path(git_dir: &str) -> Result<String> {
    git_engine::checkout_of_git_directory(git_dir)?
        .into_os_string()
        .into_string()
        .map_err(|path| Error::RepositoryPathUnavailable { path: path.into() })
}

async fn settle_checkout(
    store: &SqlStore,
    path: String,
    known: Vec<StoredAgentRunDelivery>,
    since: i64,
    requests: Arc<Vec<PullRequestRecord>>,
) -> Result<()> {
    let settled = run_blocking(OPERATION, move || {
        let Some(oldest) = oldest_open(&known, since) else {
            return Ok(Vec::new());
        };
        let path = checkout_path(&path)?;
        let source = RevisionBlobSource::open(&path)?;
        let mut settled = known.clone();
        settle_local_merges(&path, &source, since, &mut settled)?;
        let is_current =
            |record: &&PullRequestRecord| record.provider_updated_at.is_none_or(|at| at >= oldest);
        for record in requests.iter().filter(is_current) {
            settle_pull_request(&source, record, since, &mut settled)?;
        }
        Ok(known.into_iter().zip(settled).filter(|(before, after)| before != after).collect())
    })
    .await?;
    store.settle_agent_run_deliveries(settled).await
}

fn delivered_at(delivery: &StoredAgentRunDelivery) -> i64 {
    delivery.delivered_at_ms / MILLIS_PER_SECOND
}

fn oldest_open<'a>(
    known: impl IntoIterator<Item = &'a StoredAgentRunDelivery>,
    since: i64,
) -> Option<i64> {
    known.into_iter().filter(|delivery| is_open(delivery, since)).map(delivered_at).min()
}

fn is_open(delivery: &StoredAgentRunDelivery, since: i64) -> bool {
    let recent = delivered_at(delivery) >= since;
    match delivery.pull_request.as_ref().map(|pull_request| &pull_request.merge) {
        Some(None) => true,
        Some(Some(merge)) => recent && merge.edited.is_none(),
        None => recent,
    }
}

struct Proposal<'a> {
    source: &'a RevisionBlobSource,
    base: &'a str,
    head: &'a str,
    commits: Vec<RangeCommit>,
}

impl<'a> Proposal<'a> {
    fn read(source: &'a RevisionBlobSource, base: &'a str, head: &'a str) -> Result<Option<Self>> {
        let commits = source.commits_beyond(&[base], head, MAX_RANGE_COMMITS)?;
        Ok(commits.map(|commits| Self { source, base, head, commits }))
    }

    fn holds(&self, delivery: &StoredAgentRunDelivery) -> bool {
        let head = delivery.commits.as_ref().map(|commits| &commits.head_oid);
        let tip = delivery.local_merge.as_ref().map(|merge| &merge.oid).or(head);
        tip.is_some_and(|tip| self.commits.iter().any(|commit| commit.sha == *tip))
    }

    fn delivered(
        &self,
        deliveries: &[&StoredAgentRunDelivery],
    ) -> Result<Option<BTreeSet<String>>> {
        let mut delivered = BTreeSet::new();
        for delivery in deliveries {
            let Some(own) = delivery.commits.as_ref().filter(|_| self.holds(delivery)) else {
                return Ok(None);
            };
            let range =
                self.source.commits_beyond(&[&own.base_oid], &own.head_oid, MAX_RANGE_COMMITS)?;
            let Some(range) = range else {
                return Ok(None);
            };
            delivered.extend(range.into_iter().map(|commit| commit.sha));
            delivered.extend(delivery.local_merge.as_ref().map(|merge| merge.oid.clone()));
        }
        Ok(Some(delivered))
    }

    fn edited_after(
        &self,
        delivery: &StoredAgentRunDelivery,
        delivered: &BTreeSet<String>,
    ) -> Result<Option<bool>> {
        let start = delivery.commits.as_ref().map(|commits| &commits.base_oid);
        let start = delivery.local_merge.as_ref().map(|merge| &merge.oid).or(start);
        let Some(start) = start else {
            return Ok(None);
        };
        let later =
            self.source.commits_beyond(&[self.base, start], self.head, MAX_RANGE_COMMITS)?;
        let edited = later.map(|later| {
            later.iter().any(|commit| !commit.is_merge && !delivered.contains(&commit.sha))
        });
        Ok(match &delivery.local_merge {
            Some(merge) => either_edited(merge.edited, edited),
            None => edited,
        })
    }
}

fn edited_afterwards(
    proposal: Option<&Proposal<'_>>,
    deliveries: &[&StoredAgentRunDelivery],
) -> Result<Vec<Option<bool>>> {
    let unknown = vec![None; deliveries.len()];
    let Some(proposal) = proposal else {
        return Ok(unknown);
    };
    let Some(delivered) = proposal.delivered(deliveries)? else {
        return Ok(unknown);
    };
    deliveries.iter().map(|delivery| proposal.edited_after(delivery, &delivered)).collect()
}

fn either_edited(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    match (left, right) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}

fn settle_local_merges(
    path: &str,
    source: &RevisionBlobSource,
    since: i64,
    deliveries: &mut [StoredAgentRunDelivery],
) -> Result<()> {
    let waiting: BTreeSet<String> = deliveries
        .iter()
        .filter(|delivery| delivery.local_merge.is_none() && delivered_at(delivery) >= since)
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
        let Some(merged_at) = source.commit_time(&oid)? else {
            continue;
        };
        let is_unsettled = |delivery: &StoredAgentRunDelivery| {
            delivery.local_pull_request_id == id && delivery.local_merge.is_none()
        };
        let proposal = Proposal::read(source, &base_oid, &head_oid)?;
        let merged: Vec<_> = deliveries.iter().filter(|it| is_unsettled(it)).collect();
        let answers = edited_afterwards(proposal.as_ref(), &merged)?;
        let merged = deliveries.iter_mut().filter(|it| is_unsettled(it));
        for (delivery, edited) in merged.zip(answers) {
            delivery.local_merge = Some(StoredDeliveryMerge {
                oid: oid.clone(),
                merged_at_ms: merged_at.saturating_mul(MILLIS_PER_SECOND),
                edited,
            });
        }
    }
    Ok(())
}

fn settle_pull_request(
    source: &RevisionBlobSource,
    record: &PullRequestRecord,
    since: i64,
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
    let is_waiting = |delivery: &StoredAgentRunDelivery| {
        is_open(delivery, since) && (delivery.pull_request.is_none() || is_linked(delivery))
    };
    if !deliveries.iter().any(is_waiting) {
        return Ok(());
    }
    let proposal = match &record.base_oid {
        Some(base) => Proposal::read(source, base.as_str(), record.head_oid.as_str())?,
        None => None,
    };
    let unlinked = deliveries.iter_mut().filter(|it| it.pull_request.is_none() && is_waiting(it));
    for delivery in unlinked {
        if proposal.as_ref().is_some_and(|proposal| proposal.holds(delivery)) {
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
    let merged: Vec<_> = deliveries.iter().filter(|it| is_linked(it)).collect();
    let answers = edited_afterwards(proposal.as_ref(), &merged)?;
    let merged = deliveries.iter_mut().filter(|it| is_linked(it));
    for (linked, edited) in merged.filter_map(|it| it.pull_request.as_mut()).zip(answers) {
        let known = linked.merge.as_ref().and_then(|merge| merge.edited);
        linked.merge = Some(StoredDeliveryMerge {
            oid: record.head_oid.as_str().to_owned(),
            merged_at_ms: merged_at.saturating_mul(MILLIS_PER_SECOND),
            edited: edited.or(known),
        });
    }
    Ok(())
}
