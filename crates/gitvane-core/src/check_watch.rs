use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use providers::contract::dto::{CheckConclusion, CheckRun, CheckStatus};
use providers::transport::conditional::ConditionalFetch;
use providers::transport::pagination::{Page, PageCursor};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderKind;
use store::{LocalDirectoryPath, SqlStore};

use crate::notifications::{
    NotificationEvent, NotificationKind, NotificationTarget, PullRequestFact, PullRequestScan,
    folder_name,
};
use crate::provider_adapter::Adapter;
use crate::provider_commands::repository_identity_from_parts;
use crate::provider_service::ProviderService;

pub const PUSHED_HEAD_LIFETIME_SECONDS: i64 = 2 * 60 * 60;
const MAX_STATUS_PAGES: usize = 10;
const REPOSITORY_PATH_UNREADABLE: &str = "repository path is not valid text";
const STATUS_HISTORY_TOO_LONG: &str = "commit status history is longer than is read";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct HeadKey {
    pub provider_account_id: String,
    pub repository_remote_id: String,
    pub full_path: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadState {
    Open,
    Passed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Default)]
struct CachedChecks {
    validator: Option<String>,
    checks: Vec<CheckRun>,
}

#[derive(Debug, Clone, Default)]
pub struct HeadCache {
    runs: CachedChecks,
    statuses: CachedChecks,
}

#[derive(Debug, Clone)]
pub struct PushedHead {
    pub key: HeadKey,
    pub branch: String,
    pub common_directory: String,
}

#[derive(Debug, Clone)]
enum HeadOrigin {
    Pushed { pushed: PushedHead, expires_at: i64 },
    PullRequest { fact: PullRequestFact, announce: bool },
}

#[derive(Debug)]
struct WatchedHead {
    origin: HeadOrigin,
    cache: HeadCache,
    settled: bool,
}

#[derive(Debug, Default)]
pub struct HeadWatches {
    pushed: BTreeMap<HeadKey, WatchedHead>,
    pull_requests: BTreeMap<HeadKey, WatchedHead>,
    accounts: HashSet<String>,
    open: PullRequestScan,
}

fn pull_key(fact: &PullRequestFact) -> HeadKey {
    HeadKey {
        provider_account_id: fact.identity.provider_account_id.clone(),
        repository_remote_id: fact.identity.repository_remote_id.clone(),
        full_path: fact.repository.clone(),
        head_oid: fact.head_oid.clone(),
    }
}

impl HeadWatches {
    pub fn push(&mut self, pushed: PushedHead, now: i64) {
        let key = pushed.key.clone();
        let expires_at = now.saturating_add(PUSHED_HEAD_LIFETIME_SECONDS);
        let origin = HeadOrigin::Pushed { pushed, expires_at };
        self.pushed
            .insert(key, WatchedHead { origin, cache: HeadCache::default(), settled: false });
    }

    pub fn follow_pull_requests(&mut self, scan: PullRequestScan) {
        let followed: BTreeSet<_> = scan
            .facts
            .iter()
            .filter(|fact| fact.provider_kind == ProviderKind::Forgejo)
            .map(pull_key)
            .collect();
        self.pull_requests.retain(|key, _| followed.contains(key));
        for fact in &scan.facts {
            if fact.provider_kind != ProviderKind::Forgejo {
                continue;
            }
            let announce = self.accounts.contains(&fact.identity.provider_account_id);
            self.pull_requests.entry(pull_key(fact)).or_insert_with(|| WatchedHead {
                origin: HeadOrigin::PullRequest { fact: fact.clone(), announce },
                cache: HeadCache::default(),
                settled: false,
            });
        }
        self.accounts.extend(scan.synced_accounts.iter().cloned());
        self.open = scan;
    }

    pub fn due_pushed(&mut self, now: i64) -> Vec<(HeadKey, HeadCache)> {
        self.pushed.retain(|_, head| match &head.origin {
            HeadOrigin::Pushed { expires_at, .. } => now < *expires_at,
            HeadOrigin::PullRequest { .. } => false,
        });
        self.pushed.iter().map(|(key, head)| (key.clone(), head.cache.clone())).collect()
    }

    pub fn due_pull_requests(&self) -> Vec<(HeadKey, HeadCache)> {
        self.pull_requests
            .iter()
            .filter(|(_, head)| !head.settled)
            .map(|(key, head)| (key.clone(), head.cache.clone()))
            .collect()
    }

    fn has_pull_request(&self, pushed: &PushedHead) -> bool {
        self.open.facts.iter().any(|fact| {
            fact.identity.provider_account_id == pushed.key.provider_account_id
                && fact.identity.repository_remote_id == pushed.key.repository_remote_id
                && (fact.head_oid == pushed.key.head_oid
                    || fact.head_branch.as_ref() == Some(&pushed.branch))
        })
    }

    pub fn settle_pushed(
        &mut self,
        key: &HeadKey,
        cache: HeadCache,
        state: HeadState,
    ) -> Option<NotificationEvent> {
        let kind = match state {
            HeadState::Open => {
                if let Some(head) = self.pushed.get_mut(key) {
                    head.cache = cache;
                }
                return None;
            }
            HeadState::Passed => Some(NotificationKind::ChecksPassed),
            HeadState::Failed => Some(NotificationKind::ChecksFailed),
            HeadState::Cancelled => None,
        };
        let HeadOrigin::Pushed { pushed, .. } = self.pushed.remove(key)?.origin else {
            return None;
        };
        if self.has_pull_request(&pushed) {
            return None;
        }
        Some(NotificationEvent {
            kind: kind?,
            repository: folder_name(&pushed.key.full_path),
            number: None,
            title: Some(pushed.branch),
            target: NotificationTarget::Repository { repository: pushed.common_directory },
        })
    }

    pub fn settle_pull_request(
        &mut self,
        key: &HeadKey,
        cache: HeadCache,
        state: HeadState,
    ) -> Option<NotificationEvent> {
        let head = self.pull_requests.get_mut(key)?;
        head.cache = cache;
        let HeadOrigin::PullRequest { fact, announce } = &mut head.origin else {
            return None;
        };
        let kind = match state {
            HeadState::Open => {
                *announce = true;
                return None;
            }
            HeadState::Passed => Some(NotificationKind::ChecksPassed),
            HeadState::Failed => Some(NotificationKind::ChecksFailed),
            HeadState::Cancelled => None,
        };
        head.settled = true;
        kind.filter(|_| *announce).map(|kind| fact.event(kind))
    }
}

pub async fn pushed_head(
    store: &SqlStore,
    common_directory: &Path,
    head_oid: String,
    branch: String,
) -> Result<Option<PushedHead>> {
    let common = common_directory
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_UNREADABLE.to_owned() })?;
    let directory = LocalDirectoryPath::parse(common)?;
    let Some(local) = store.find_repository_by_canonical_git_dir(directory).await? else {
        return Ok(None);
    };
    let Some(link) = store.find_repository_provider_link_by_local_repository(local.id).await?
    else {
        return Ok(None);
    };
    let Some(remote) = store.find_provider_repository(link.provider_repository_id).await? else {
        return Ok(None);
    };
    Ok(Some(PushedHead {
        key: HeadKey {
            provider_account_id: remote.provider_account_id.as_str().to_owned(),
            repository_remote_id: remote.remote_repository_id,
            full_path: remote.full_path,
            head_oid,
        },
        branch,
        common_directory: common.to_owned(),
    }))
}

fn store_page(cached: &mut CachedChecks, page: Page<CheckRun>, validator: Option<String>) {
    cached.validator = validator.filter(|_| page.next.is_none());
    cached.checks = page.items;
}

async fn read_runs(
    adapter: &Adapter,
    repository: &providers::contract::identity::RepositoryIdentity,
    head_oid: &str,
    cached: &mut CachedChecks,
) -> Result<()> {
    let Adapter::GitHub(github) = adapter else {
        return Ok(());
    };
    let validator = cached.validator.as_deref();
    let ConditionalFetch::Fresh { value, validator, .. } =
        github.check_runs_if_changed(repository, head_oid, validator).await?
    else {
        return Ok(());
    };
    for (workflow, error) in &value.errors {
        tracing::warn!(%workflow, code = error.code(), "a check run stays without its workflow");
    }
    let mut next = value.page.cursor();
    store_page(cached, value.page, validator);
    for _ in 0..MAX_STATUS_PAGES {
        let Some(cursor) = next else {
            return Ok(());
        };
        let page = github.check_runs(repository, head_oid, cursor).await?.page;
        next = page.cursor();
        cached.checks.extend(page.items);
    }
    Err(Error::Validation { reason: STATUS_HISTORY_TOO_LONG.to_owned() })
}

async fn read_statuses(
    adapter: &Adapter,
    repository: &providers::contract::identity::RepositoryIdentity,
    head_oid: &str,
    cached: &mut CachedChecks,
) -> Result<()> {
    let validator = cached.validator.as_deref();
    let fetched = match adapter {
        Adapter::GitHub(adapter) => {
            adapter.commit_statuses_if_changed(repository, head_oid, validator).await?
        }
        Adapter::GitLab(adapter) => {
            adapter.commit_statuses_if_changed(repository, head_oid, validator).await?
        }
        Adapter::Forgejo(adapter) => {
            adapter.rest().commit_statuses_if_changed(repository, head_oid, validator).await?
        }
    };
    let ConditionalFetch::Fresh { value, validator, .. } = fetched else {
        return Ok(());
    };
    let mut next: Option<PageCursor> = value.cursor();
    store_page(cached, value, validator);
    for _ in 0..MAX_STATUS_PAGES {
        let Some(cursor) = next else {
            return Ok(());
        };
        let page = match adapter {
            Adapter::GitHub(adapter) => adapter.commit_statuses(repository, head_oid, cursor).await,
            Adapter::GitLab(adapter) => adapter.commit_statuses(repository, head_oid, cursor).await,
            Adapter::Forgejo(adapter) => {
                adapter.rest().commit_statuses(repository, head_oid, cursor).await
            }
        }?;
        next = page.cursor();
        cached.checks.extend(page.items);
    }
    Err(Error::Validation { reason: STATUS_HISTORY_TOO_LONG.to_owned() })
}

pub fn head_state(runs: &[CheckRun], statuses: &[CheckRun]) -> HeadState {
    let mut named = HashSet::new();
    let latest: Vec<_> = runs
        .iter()
        .chain(statuses.iter().filter(|status| named.insert(status.name.as_str())))
        .filter(|check| check.status != CheckStatus::Manual)
        .collect();
    if latest.is_empty() || latest.iter().any(|check| check.status != CheckStatus::Completed) {
        return HeadState::Open;
    }
    let failed = |check: &&CheckRun| {
        matches!(
            check.conclusion,
            Some(
                CheckConclusion::Failure
                    | CheckConclusion::TimedOut
                    | CheckConclusion::ActionRequired
            )
        )
    };
    if latest.iter().any(failed) {
        HeadState::Failed
    } else if latest.iter().any(|check| check.conclusion == Some(CheckConclusion::Cancelled)) {
        HeadState::Cancelled
    } else {
        HeadState::Passed
    }
}

pub async fn read_head_checks(
    service: &ProviderService,
    head: &HeadKey,
    mut cache: HeadCache,
) -> Result<(HeadCache, HeadState)> {
    let connection = service.connection_for_account(&head.provider_account_id).await?;
    let repository = repository_identity_from_parts(
        connection.adapter.scope(),
        &head.repository_remote_id,
        &head.full_path,
    )?;
    read_runs(&connection.adapter, &repository, &head.head_oid, &mut cache.runs).await?;
    read_statuses(&connection.adapter, &repository, &head.head_oid, &mut cache.statuses).await?;
    let state = head_state(&cache.runs.checks, &cache.statuses.checks);
    Ok((cache, state))
}
