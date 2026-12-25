use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use providers::contract::dto::{CheckConclusion, CheckRun, CheckStatus};
use providers::transport::conditional::ConditionalFetch;
use providers::transport::pagination::{Page, PageCursor};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderKind;
use store::SqlStore;
use workspace_runtime::blocking::run_blocking;

use crate::notifications::{
    NotificationEvent, NotificationKind, NotificationTarget, PullRequestFact, PullRequestScan,
    folder_name,
};
use crate::provider_adapter::Adapter;
use crate::provider_commands::repository_identity_from_parts;
use crate::provider_service::ProviderService;
use crate::repository_provider_links::{ports_match, provider_origin_port};

pub const PUSHED_HEAD_LIFETIME_SECONDS: i64 = 2 * 60 * 60;
const HEAD_RETRY_BASE_SECONDS: i64 = 60;
const HEAD_RETRY_DOUBLINGS: u32 = 4;
const RATE_LIMIT_WAIT_SECONDS: i64 = 15 * 60;
const PUSH_REMOTE_OPERATION: &str = "resolve_pushed_remote";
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
    failures: u32,
    retry_at: i64,
}

impl WatchedHead {
    fn new(origin: HeadOrigin) -> Self {
        Self { origin, cache: HeadCache::default(), settled: false, failures: 0, retry_at: 0 }
    }

    fn keep(&mut self, cache: HeadCache) {
        self.cache = cache;
        self.failures = 0;
        self.retry_at = 0;
    }
}

#[derive(Debug, Default)]
pub struct HeadWatches {
    pushed: BTreeMap<HeadKey, WatchedHead>,
    pull_requests: BTreeMap<HeadKey, WatchedHead>,
    accounts: HashSet<String>,
    open: PullRequestScan,
    limited_until: HashMap<String, i64>,
}

fn has_pull_request(open: &PullRequestScan, pushed: &PushedHead) -> bool {
    open.facts.iter().any(|fact| {
        fact.identity.provider_account_id == pushed.key.provider_account_id
            && fact.identity.repository_remote_id == pushed.key.repository_remote_id
            && (fact.head_oid == pushed.key.head_oid
                || fact.head_branch.as_ref() == Some(&pushed.branch))
    })
}

fn same_branch(left: &PushedHead, right: &PushedHead) -> bool {
    left.key.provider_account_id == right.key.provider_account_id
        && left.key.repository_remote_id == right.key.repository_remote_id
        && left.branch == right.branch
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
        self.pushed.retain(|_, head| match &head.origin {
            HeadOrigin::Pushed { pushed: earlier, .. } => !same_branch(earlier, &pushed),
            HeadOrigin::PullRequest { .. } => false,
        });
        let origin = HeadOrigin::Pushed { pushed, expires_at };
        self.pushed.insert(key, WatchedHead::new(origin));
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
            self.pull_requests.entry(pull_key(fact)).or_insert_with(|| {
                WatchedHead::new(HeadOrigin::PullRequest { fact: fact.clone(), announce })
            });
        }
        self.accounts.extend(scan.synced_accounts.iter().cloned());
        self.open = scan;
    }

    pub fn is_limited(&self, key: &HeadKey, now: i64) -> bool {
        self.limited_until.get(&key.provider_account_id).is_some_and(|until| now < *until)
    }

    pub fn due_pushed(&mut self, now: i64) -> Vec<(HeadKey, HeadCache)> {
        let open = &self.open;
        self.pushed.retain(|_, head| match &head.origin {
            HeadOrigin::Pushed { pushed, expires_at } => {
                now < *expires_at && !has_pull_request(open, pushed)
            }
            HeadOrigin::PullRequest { .. } => false,
        });
        self.due(&self.pushed, now)
    }

    pub fn due_pull_requests(&self, now: i64) -> Vec<(HeadKey, HeadCache)> {
        self.due(&self.pull_requests, now)
    }

    fn due(&self, heads: &BTreeMap<HeadKey, WatchedHead>, now: i64) -> Vec<(HeadKey, HeadCache)> {
        heads
            .iter()
            .filter(|(key, head)| {
                !head.settled && head.retry_at <= now && !self.is_limited(key, now)
            })
            .map(|(key, head)| (key.clone(), head.cache.clone()))
            .collect()
    }

    pub fn fail(&mut self, key: &HeadKey, error: &Error, now: i64) {
        if let Error::RateLimited { reset_at, .. } = error {
            let until = match reset_at {
                Some(reset_at) => *reset_at,
                None => now.saturating_add(RATE_LIMIT_WAIT_SECONDS),
            };
            self.limited_until.insert(key.provider_account_id.clone(), until);
            return;
        }
        for head in
            [self.pushed.get_mut(key), self.pull_requests.get_mut(key)].into_iter().flatten()
        {
            let wait = HEAD_RETRY_BASE_SECONDS << head.failures.min(HEAD_RETRY_DOUBLINGS);
            head.failures = head.failures.saturating_add(1);
            head.retry_at = now.saturating_add(wait);
        }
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
                    head.keep(cache);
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
        if has_pull_request(&self.open, &pushed) {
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
        head.keep(cache);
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
    remote_name: &str,
    head_oid: String,
    branch: String,
) -> Result<Option<PushedHead>> {
    let common = common_directory
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_UNREADABLE.to_owned() })?
        .to_owned();
    let repository = common.clone();
    let remotes =
        run_blocking(PUSH_REMOTE_OPERATION, move || git_engine::list_remote_push_urls(&repository))
            .await?;
    let Some(remote) = remotes.into_iter().find(|remote| remote.name == remote_name) else {
        return Ok(None);
    };
    let identity = providers::parse_remote_repository_identity(&remote.sanitized_url)?;
    let full_path = identity.full_path();
    for account in store.list_provider_accounts().await? {
        let port = provider_origin_port(&account.origin)?;
        if !account.host.as_str().eq_ignore_ascii_case(identity.host())
            || !ports_match(identity.port(), port, identity.is_ssh())
        {
            continue;
        }
        let found = store
            .find_provider_repository_by_full_path(account.id.clone(), full_path.clone())
            .await?;
        if let Some(found) = found {
            return Ok(Some(PushedHead {
                key: HeadKey {
                    provider_account_id: account.id.as_str().to_owned(),
                    repository_remote_id: found.remote_repository_id,
                    full_path: found.full_path,
                    head_oid,
                },
                branch,
                common_directory: common,
            }));
        }
    }
    Ok(None)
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
