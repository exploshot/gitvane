use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shared_errors::{DispatchPhase, Error, Result};
use shared_types::provider::{
    ProviderIssueCommentOutcome, ProviderIssueCommentRequest, ProviderIssuePage,
    ProviderIssueState, ProviderKind, ProviderRepository,
};
use shared_types::{
    RepositoryTrackerBinding, TrackerConnection, TrackerIssueListFailure, TrackerIssueListOutcome,
    TrackerIssueOutcome, TrackerSource,
};
use store::issue_cache::{self, CacheKey, IssuePage, MarkScope};

use super::{
    AdmittedFailure, IssueCursor, IssueIntake, IssueListing, IssueScope, IssueSource,
    PROVIDER_ISSUE_PREFIX, STORAGE_TASK_FAILED, SourceFailure, SourceFailureReason,
    list_connections_impl, sources, work_reference,
};
use crate::issue_trackers::{bound_connections, issue_prefix, preview_admission_holds};
use crate::provider_commands::{list_provider_issues_impl, post_provider_issue_comment_impl};
use crate::provider_environment::ProviderEnvironment;
use crate::repository_pull_requests::cached_repository;

const ACCOUNT_CHANGED: &str = "Issue account changed during refresh";
const INVALID_PAGE: &str = "Invalid cached issue page";
const INVALID_TARGET: &str = "Issue account is no longer linked to this repository";

const CLOCK_UNAVAILABLE: &str = "System clock is unavailable";

#[derive(Serialize, Deserialize)]
struct StoredIssueOutcome {
    outcome: TrackerIssueOutcome,
    fetched_at_millis: i64,
}

impl IssuePage for StoredIssueOutcome {
    fn next(&self, key: &CacheKey) -> Result<Option<String>> {
        match key {
            CacheKey::Tracker { .. } => Ok(None),
            CacheKey::Forge { .. } => Err(invalid(INVALID_PAGE)),
        }
    }
}

fn now_millis() -> Result<i64> {
    workspace_runtime::unix_millis::now().map_err(|_| invalid(CLOCK_UNAVAILABLE))
}

pub type IssueMarks = BTreeMap<(String, String), i64>;

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn access_denied(error: &Error) -> bool {
    matches!(
        error,
        Error::Authentication { .. }
            | Error::ProviderPermissionDenied { .. }
            | Error::ProviderAppBlocked { .. }
            | Error::ProviderSignOnRequired { .. }
            | Error::ProviderResponse { status_code: 401 | 403, .. }
    )
}

pub async fn refresh_provider_issue_page(
    environment: &ProviderEnvironment,
    repository: ProviderRepository,
    cursor: Option<String>,
    state: ProviderIssueState,
) -> Result<ProviderIssuePage> {
    let service = environment.provider();
    let connection = repository.connection_id.clone();
    let (_, account) = service.registered_connected_account_identity(&connection).await?;
    let key = CacheKey::Forge {
        account: account.as_str().to_owned(),
        remote_id: repository.remote_id.clone(),
        state,
        cursor: cursor.clone(),
    };
    let result = list_provider_issues_impl(service.as_ref(), repository, cursor, state).await;
    if service.connected_account_id(&connection).await.as_deref() != Some(account.as_str()) {
        return Err(invalid(ACCOUNT_CHANGED));
    }
    match &result {
        Ok(page) => issue_cache::save(environment.store(), &key, page).await?,
        Err(error) if access_denied(error) => {
            issue_cache::invalidate(environment.store(), &key).await?
        }
        Err(_) => {}
    }
    result
}

async fn forget_issue_pages(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
) -> Result<()> {
    let service = environment.provider();
    let (_, account) =
        service.registered_connected_account_identity(&repository.connection_id).await?;
    for state in [ProviderIssueState::Open, ProviderIssueState::Closed] {
        let key = CacheKey::Forge {
            account: account.as_str().to_owned(),
            remote_id: repository.remote_id.clone(),
            state,
            cursor: None,
        };
        issue_cache::invalidate(environment.store(), &key).await?;
    }
    Ok(())
}

pub async fn post_provider_issue_comment(
    environment: &ProviderEnvironment,
    request: ProviderIssueCommentRequest,
) -> Result<ProviderIssueCommentOutcome> {
    let service = environment.provider();
    forget_issue_pages(environment, &request.repository)
        .await
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    post_provider_issue_comment_impl(service.as_ref(), request).await
}

pub(crate) async fn drop_cached_provider_issue(
    environment: &ProviderEnvironment,
    account: &str,
    remote_id: &str,
    state: ProviderIssueState,
    number: u64,
) -> Result<()> {
    let mut cursor = None;
    let mut seen = HashSet::new();
    while seen.insert(cursor.clone()) {
        let key = CacheKey::Forge {
            account: account.to_owned(),
            remote_id: remote_id.to_owned(),
            state,
            cursor,
        };
        let next =
            issue_cache::revise(environment.store(), &key, move |page: &mut ProviderIssuePage| {
                let held = page.items.len();
                page.items.retain(|issue| issue.number != number);
                if page.items.len() == held {
                    return false;
                }
                page.records = page.items.iter().map(providers::issue_sources::provider).collect();
                true
            })
            .await?;
        let Some(Some(next)) = next else { break };
        cursor = Some(next);
    }
    Ok(())
}

pub async fn cached_provider_issue_page(
    environment: &ProviderEnvironment,
    path: PathBuf,
    mut cursor: Option<String>,
    state: ProviderIssueState,
) -> Result<Option<(ProviderRepository, ProviderIssuePage, ProviderKind)>> {
    let Some(cached) = cached_repository(environment, &path.into()).await? else { return Ok(None) };
    let mut pages = HashSet::new();
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    loop {
        let key = CacheKey::Forge {
            account: cached.account.clone(),
            remote_id: cached.repository.remote_id.clone(),
            state,
            cursor: cursor.clone(),
        };
        let Some(page) = issue_cache::load::<ProviderIssuePage>(environment.store(), &key).await?
        else {
            if pages.is_empty() {
                return Ok(None);
            }
            break;
        };
        pages.insert(cursor);
        items.extend(page.items.into_iter().filter(|issue| seen.insert(issue.number)));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
        if pages.contains(&cursor) {
            return Err(invalid(INVALID_PAGE));
        }
    }
    let records = items.iter().map(providers::issue_sources::provider).collect();
    Ok(Some((
        cached.repository,
        ProviderIssuePage { items, records, next_cursor: cursor },
        cached.kind,
    )))
}

impl IssueIntake {
    pub(crate) async fn drop_cached_tracker_issue(
        &self,
        repo_path: &str,
        connection: &TrackerConnection,
        prefix: &str,
        issue_id: &str,
    ) -> Result<()> {
        let version = self.cache_version(connection).await?;
        for assigned in [false, true] {
            let mut position = 0;
            loop {
                let key = CacheKey::Tracker {
                    connection: connection.clone(),
                    repository: repo_path.to_owned(),
                    prefix: prefix.to_owned(),
                    assigned,
                    offset: position,
                    version,
                };
                let moved = issue_id.to_owned();
                let next = issue_cache::revise(
                    &self.store,
                    &key,
                    move |page: &mut TrackerIssueListOutcome| {
                        let TrackerIssueListOutcome::Fresh { issues, .. } = page else {
                            return false;
                        };
                        let held = issues.len();
                        issues.retain(|issue| issue.issue_id != moved);
                        issues.len() < held
                    },
                )
                .await?;
                let Some(Some(next)) = next else { break };
                let next = next.parse::<u32>().map_err(|_| invalid(INVALID_PAGE))?;
                if next <= position || next > providers::issue_tracker::ISSUE_MAX_OFFSET {
                    return Err(invalid(INVALID_PAGE));
                }
                position = next;
            }
        }
        Ok(())
    }

    pub async fn preview_sources(
        &self,
        repo_path: &str,
        issue_id: &str,
        configured: Vec<RepositoryTrackerBinding>,
    ) -> Result<Vec<TrackerIssueOutcome>> {
        let prefix = issue_prefix(issue_id)?;
        let ids = bound_connections(&configured, prefix)?;
        let connections = list_connections_impl(&self.service).await?;
        let ttl = i64::try_from(providers::issue_tracker::PREVIEW_CACHE_TTL.as_millis())
            .map_err(|_| invalid(CLOCK_UNAVAILABLE))?;
        let mut outcomes = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(connection) = connections.iter().find(|known| known.connection_id == id)
            else {
                outcomes.push(self.preview(repo_path, &id, issue_id, configured.clone()).await?);
                continue;
            };
            let key = CacheKey::Tracker {
                connection: connection.clone(),
                repository: repo_path.to_owned(),
                prefix: issue_id.to_owned(),
                assigned: false,
                offset: 0,
                version: self.cache_version(connection).await?,
            };
            let stored = match issue_cache::load::<StoredIssueOutcome>(&self.store, &key).await {
                Ok(stored) => stored,
                Err(primary) => {
                    return Err(match issue_cache::invalidate(&self.store, &key).await {
                        Ok(()) => primary,
                        Err(cleanup) => Error::PrimaryCleanup {
                            primary: Box::new(primary),
                            cleanup: Box::new(cleanup),
                        },
                    });
                }
            };
            let now = now_millis()?;
            if let Some(entry) = &stored
                && (0..ttl).contains(&(now - entry.fetched_at_millis))
                && self.admission_holds(repo_path, &id, prefix, configured.clone()).await?
            {
                outcomes.push(entry.outcome.clone());
                continue;
            }
            let outcome = match self.preview(repo_path, &id, issue_id, configured.clone()).await? {
                outcome @ TrackerIssueOutcome::Found { .. } => {
                    let entry = StoredIssueOutcome {
                        outcome: outcome.clone(),
                        fetched_at_millis: now_millis()?,
                    };
                    issue_cache::save(&self.store, &key, &entry).await?;
                    outcome
                }
                outcome => {
                    issue_cache::invalidate(&self.store, &key).await?;
                    outcome
                }
            };
            outcomes.push(outcome);
        }
        Ok(outcomes)
    }

    async fn admission_holds(
        &self,
        repo_path: &str,
        connection_id: &str,
        prefix: &str,
        configured: Vec<RepositoryTrackerBinding>,
    ) -> Result<bool> {
        preview_admission_holds(
            &self.service,
            repo_path.to_owned(),
            connection_id.to_owned(),
            prefix,
            move |_, _| async move { Ok::<_, AdmittedFailure>(configured) },
        )
        .await
        .map_err(|AdmittedFailure(error)| error)
    }

    async fn mark_scopes(
        &self,
        repository: &str,
        environment: Option<&ProviderEnvironment>,
    ) -> Result<Vec<(String, MarkScope)>> {
        let mut scopes = Vec::new();
        for connection in list_connections_impl(&self.service).await? {
            scopes.push((
                connection.connection_id.clone(),
                MarkScope::Tracker { connection, repository: repository.to_owned() },
            ));
        }
        if let Some(environment) = environment
            && let Some(cached) =
                cached_repository(environment, &PathBuf::from(repository).into()).await?
        {
            scopes.push((
                cached.repository.connection_id,
                MarkScope::Forge {
                    account: cached.account,
                    remote_id: cached.repository.remote_id,
                },
            ));
        }
        Ok(scopes)
    }

    pub async fn issue_marks(
        &self,
        repository: &str,
        environment: Option<&ProviderEnvironment>,
    ) -> Result<IssueMarks> {
        let mut marks = IssueMarks::new();
        for (id, scope) in self.mark_scopes(repository, environment).await? {
            for (key, timestamp) in issue_cache::marks(&self.store, &scope).await? {
                marks.insert((id.clone(), key), timestamp);
            }
        }
        Ok(marks)
    }

    pub async fn mark_issue(
        &self,
        repository: &str,
        environment: Option<&ProviderEnvironment>,
        connection_id: String,
        key: String,
        observed_update: Option<i64>,
    ) -> Result<()> {
        work_reference(&key)?;
        let forge = key.starts_with(PROVIDER_ISSUE_PREFIX);
        let source = if forge { environment } else { None };
        let (_, scope) = self
            .mark_scopes(repository, source)
            .await?
            .into_iter()
            .find(|(id, scope)| {
                *id == connection_id && matches!(scope, MarkScope::Forge { .. }) == forge
            })
            .ok_or_else(|| invalid(INVALID_TARGET))?;
        issue_cache::mark(&self.store, &scope, key, observed_update).await
    }

    async fn cache_version(
        &self,
        connection: &TrackerConnection,
    ) -> Result<store::TrackerPreviewVersion> {
        let store = Arc::clone(&self.store);
        let id = connection.connection_id.clone();
        tokio::task::spawn_blocking(move || store::tracker_preview_version(&store, &id))
            .await
            .map_err(|_| invalid(STORAGE_TASK_FAILED))??
            .ok_or_else(|| invalid(ACCOUNT_CHANGED))
    }

    pub(super) async fn read_listing(
        &self,
        repo_path: &str,
        scope: IssueScope,
        cursor: &IssueCursor,
        configured: Vec<RepositoryTrackerBinding>,
        refresh: Option<&IssueCursor>,
    ) -> Result<IssueListing> {
        let connections = list_connections_impl(&self.service).await?;
        let mut listing = IssueListing {
            issues: Vec::new(),
            connections,
            linked: !configured.is_empty(),
            failures: Vec::new(),
            stale: false,
            cursor: IssueCursor::new(),
        };
        let mut versions = BTreeMap::new();
        for (source, offset) in sources(&configured, cursor) {
            let (id, prefix) = &source;
            let Some(connection) =
                listing.connections.iter().find(|connection| connection.connection_id == *id)
            else {
                continue;
            };
            if !cursor.is_empty()
                && !configured.iter().any(|binding| {
                    binding.connection_id == *id && binding.prefixes.contains(prefix)
                })
            {
                continue;
            }
            let version = match versions.get(id) {
                Some(version) => *version,
                None => {
                    let version = self.cache_version(connection).await?;
                    versions.insert(id.clone(), version);
                    version
                }
            };
            let key = CacheKey::Tracker {
                connection: connection.clone(),
                repository: repo_path.to_owned(),
                prefix: prefix.clone(),
                assigned: scope == IssueScope::Assigned,
                offset,
                version,
            };
            if let Some(depth) = refresh {
                let mut position = offset;
                let mut pages = Vec::new();
                let live = loop {
                    let result = self
                        .list_source(repo_path, scope, source.clone(), position, configured.clone())
                        .await;
                    let Ok(page @ TrackerIssueListOutcome::Fresh { .. }) = result else {
                        break result;
                    };
                    let next = match &page {
                        TrackerIssueListOutcome::Fresh { next_offset: Some(next), .. }
                            if cursor.is_empty()
                                && depth.get(&source).is_some_and(|limit| next < limit) =>
                        {
                            *next
                        }
                        _ => break Ok(page),
                    };
                    if next <= position || next > providers::issue_tracker::ISSUE_MAX_OFFSET {
                        return Err(invalid(INVALID_PAGE));
                    }
                    pages.push((position, page));
                    position = next;
                };
                match live {
                    Ok(page @ TrackerIssueListOutcome::Fresh { .. }) => {
                        pages.push((position, page));
                        let mut page_key = key;
                        for (start, page) in pages {
                            if let CacheKey::Tracker { offset, .. } = &mut page_key {
                                *offset = start;
                            }
                            issue_cache::save(&self.store, &page_key, &page).await?;
                            listing.cursor.remove(&source);
                            listing.absorb(source.clone(), page);
                        }
                        continue;
                    }
                    Ok(page @ TrackerIssueListOutcome::Stale { .. }) => {
                        if !listing.restore(&self.store, &source, key).await? {
                            listing.absorb(source, page);
                        }
                        continue;
                    }
                    Ok(page) => {
                        let expired = matches!(
                            &page,
                            TrackerIssueListOutcome::MissingMapping { .. }
                                | TrackerIssueListOutcome::Unavailable {
                                    reason: TrackerIssueListFailure::PermissionDenied
                                        | TrackerIssueListFailure::SignInRequired,
                                    ..
                                }
                        );
                        listing.absorb(source.clone(), page);
                        if expired {
                            issue_cache::invalidate(&self.store, &key).await?;
                            continue;
                        }
                    }
                    Err(error @ Error::JobCancelled { .. }) => return Err(error),
                    Err(error) => {
                        listing.failures.push(SourceFailure {
                            connection_id: id.clone(),
                            reason: SourceFailureReason::Read(error.to_string()),
                        });
                        if access_denied(&error) {
                            issue_cache::invalidate(&self.store, &key).await?;
                            continue;
                        }
                    }
                }
            }
            listing.restore(&self.store, &source, key).await?;
        }
        let mut seen = HashSet::new();
        listing
            .issues
            .retain(|issue| seen.insert((issue.connection_id.clone(), issue.issue_id.clone())));
        self.enrich_jira(&mut listing).await?;
        Ok(listing)
    }

    async fn enrich_jira(&self, listing: &mut IssueListing) -> Result<()> {
        for connection in
            listing.connections.iter().filter(|connection| connection.source == TrackerSource::Jira)
        {
            let mut rows: BTreeMap<_, _> = listing
                .issues
                .iter_mut()
                .filter(|issue| {
                    issue.connection_id == connection.connection_id
                        && issue.updated_at_millis.is_some()
                })
                .map(|issue| (issue.issue_id.clone(), issue))
                .collect();
            if rows.is_empty() {
                continue;
            }
            for view in
                store::jira_triage::load(Arc::clone(&self.store), connection.clone()).await?
            {
                for issue in view.issues {
                    if issue.connection_id == connection.connection_id
                        && issue.details.is_some()
                        && rows
                            .get(&issue.issue_id)
                            .is_some_and(|row| row.updated_at_millis == issue.updated_at_millis)
                        && let Some(row) = rows.remove(&issue.issue_id)
                    {
                        row.details = issue.details;
                    }
                }
            }
        }
        Ok(())
    }
}

impl IssueListing {
    async fn restore(
        &mut self,
        store: &store::SqlStore,
        source: &IssueSource,
        mut key: CacheKey,
    ) -> Result<bool> {
        let mut found = false;
        while let Some(page) = issue_cache::load::<TrackerIssueListOutcome>(store, &key).await? {
            let TrackerIssueListOutcome::Fresh { issues, next_offset, .. } = page else {
                return Err(invalid(INVALID_PAGE));
            };
            found = true;
            self.stale = true;
            self.issues.extend(issues);
            let Some(next) = next_offset else {
                self.cursor.remove(source);
                break;
            };
            let CacheKey::Tracker { offset, .. } = &mut key else {
                return Err(invalid(INVALID_PAGE));
            };
            if next <= *offset || next > providers::issue_tracker::ISSUE_MAX_OFFSET {
                return Err(invalid(INVALID_PAGE));
            }
            self.cursor.insert(source.clone(), next);
            *offset = next;
        }
        Ok(found)
    }
}
