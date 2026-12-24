use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use shared_errors::{Error, Result};
use shared_types::PrQueryState;
use shared_types::companion::{
    CompanionDashboard, CompanionDashboardRow, CompanionInbox, CompanionInboxItem,
    CompanionInboxReason, CompanionReply, CompanionRepositoryState,
};
use shared_types::pull_request_inbox::PrInboxBucket;
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use workspace_runtime::dashboard::{DashboardRow, RepositoryReport, RowState};
use workspace_runtime::multiplan::now_ms;

use super::refresh::Claim;
use super::{CompanionHost, OpenRepository, file_name, text};
use crate::dashboard_pull_requests::{
    DashboardPullRequestRow, DashboardPullRequests, dashboard_default_filter,
    load_dashboard_pull_requests, sweep_dashboard_pull_requests,
};
use crate::pull_request_deferrals::{is_deferred, list_deferrals, pull_request_key};
use crate::repository_pull_requests::{RepositorySource, stored_repository};

const INBOX_PAGE: usize = 50;
const MAX_DASHBOARD_REPOSITORIES: usize = 100;
const SWEEP_WAIT: Duration = Duration::from_secs(20);
const SWEEP_LIMIT: Duration = Duration::from_secs(5 * 60);
const INBOX_REFRESH: &str = "inbox";
const MILLISECONDS_PER_SECOND: i64 = 1_000;

struct Waiting<'loaded> {
    bucket: PrInboxBucket,
    row: &'loaded DashboardPullRequestRow,
}

impl Waiting<'_> {
    fn failing_checks(&self) -> Option<u64> {
        let count = self.row.inbox_row.pull_request.display.ci_failure_count;
        count.map(|count| count.max(0).unsigned_abs())
    }
}

impl CompanionHost {
    pub(super) async fn inbox(&self, from: u32, refresh: bool) -> Result<CompanionReply> {
        let spent = refresh && self.sweep_inbox().await;
        let loaded = self.loaded_inbox().await?;
        let waiting = self.waiting(&loaded).await?;
        let open = self.stored_open_repositories().await?;
        let total = waiting.len();
        let start = usize::try_from(from).map_or(total, |from| from.min(total));
        let end = total.min(start.saturating_add(INBOX_PAGE));
        let store = self.session.store();
        let mut items = Vec::with_capacity(end - start);
        for waiting in waiting.iter().take(end).skip(start) {
            let pull_request = &waiting.row.inbox_row.pull_request;
            let number = waiting.row.number;
            let held = open.get(&pull_request.provider_repository_id);
            let stored = match held {
                Some(_) => {
                    let key = PullRequestSnapshotKey {
                        provider_repository_id: pull_request.provider_repository_id.clone(),
                        number,
                    };
                    store.read_pull_request_snapshot(key).await?.is_some()
                }
                None => false,
            };
            items.push(CompanionInboxItem {
                repository: held.map(|repository| repository.id.clone()),
                repository_name: text(&waiting.row.inbox_row.repository_full_path),
                number,
                title: text(&pull_request.title),
                author: pull_request.author.as_deref().map(text),
                reason: match waiting.bucket {
                    PrInboxBucket::ReviewRequested => CompanionInboxReason::ReviewRequested,
                    PrInboxBucket::Authored => CompanionInboxReason::Authored,
                },
                draft: waiting.row.inbox_row.is_draft,
                failing_checks: waiting.failing_checks(),
                updated_at_seconds: waiting.row.updated_at,
                stored,
            });
        }
        let next = u32::try_from(end).ok().filter(|_| end < total);
        let problem = loaded.groups.iter().any(|group| {
            group
                .notice
                .iter()
                .chain(group.account_notices.iter().map(|account| &account.notice))
                .any(|notice| !notice.is_informational())
        });
        let now = now_ms()? / MILLISECONDS_PER_SECOND;
        let stored_age = loaded
            .complete_since
            .map(|since| Duration::from_secs(now.saturating_sub(since).max(0).unsigned_abs()));
        let troubled = self.refreshes.troubled(INBOX_REFRESH, SWEEP_WAIT, stored_age).await;
        Ok(CompanionReply::Inbox {
            inbox: CompanionInbox {
                items,
                total,
                next,
                never_loaded: loaded.needs_initial_sweep,
                problem: problem || troubled || spent,
            },
        })
    }

    pub(super) async fn dashboard(&self, refresh: bool) -> Result<CompanionReply> {
        let service = self.session.service();
        if refresh {
            service.refresh().await;
        }
        let snapshot = service.snapshot();
        let scope = self.session.repository_scope();
        let mut rows = BTreeMap::new();
        for row in snapshot.rows.iter().filter(|row| !row.is_remote()) {
            match scope.granted_common_for_path(Path::new(row.path())) {
                Ok(Some(common)) => {
                    rows.insert(common, row);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(code = error.code(), "a dashboard row has no repository");
                }
            }
        }
        let loaded = self.loaded_inbox().await?;
        let waiting = self.waiting(&loaded).await?;
        let stored = self.stored_open_repositories().await?;
        let mut failing = BTreeMap::<&str, usize>::new();
        let mut reviews = BTreeMap::<&str, usize>::new();
        for waiting in &waiting {
            let id = &waiting.row.inbox_row.pull_request.provider_repository_id;
            let Some(repository) = stored.get(id) else { continue };
            match waiting.bucket {
                PrInboxBucket::ReviewRequested => {
                    *reviews.entry(&repository.id).or_default() += 1;
                }
                PrInboxBucket::Authored if waiting.failing_checks() > Some(0) => {
                    *failing.entry(&repository.id).or_default() += 1;
                }
                PrInboxBucket::Authored => {}
            }
        }
        let open = self.repositories()?;
        let more = open.len() > MAX_DASHBOARD_REPOSITORIES;
        let repositories = open
            .iter()
            .take(MAX_DASHBOARD_REPOSITORIES)
            .map(|repository| {
                let mut shown = dashboard_row(repository, rows.get(&repository.common).copied());
                if let Some(count) = failing.get(repository.id.as_str()) {
                    shown.failing_checks = *count;
                }
                if let Some(count) = reviews.get(repository.id.as_str()) {
                    shown.waiting_reviews = *count;
                }
                shown
            })
            .collect();
        Ok(CompanionReply::Dashboard { dashboard: CompanionDashboard { repositories, more } })
    }

    async fn loaded_inbox(&self) -> Result<DashboardPullRequests> {
        load_dashboard_pull_requests(
            &self.providers,
            &PrQueryState::Open,
            &dashboard_default_filter(),
            [0; 2],
        )
        .await
    }

    async fn waiting<'loaded>(
        &self,
        loaded: &'loaded DashboardPullRequests,
    ) -> Result<Vec<Waiting<'loaded>>> {
        let now = now_ms()?;
        let deferred = list_deferrals(&self.session.store())
            .await?
            .into_iter()
            .filter(|deferral| is_deferred(deferral, now))
            .map(|deferral| deferral.pull_request_key)
            .collect::<HashSet<_>>();
        let mut waiting = Vec::new();
        for group in &loaded.groups {
            let mut rows = group
                .rows
                .iter()
                .filter(|row| {
                    let key = pull_request_key(
                        &row.inbox_row.connection_id,
                        &row.inbox_row.pull_request.id,
                    );
                    !deferred.contains(&key)
                })
                .collect::<Vec<_>>();
            rows.sort_by_key(|row| Reverse(row.number));
            waiting.extend(rows.into_iter().map(|row| Waiting { bucket: group.bucket, row }));
        }
        Ok(waiting)
    }

    async fn stored_open_repositories(&self) -> Result<BTreeMap<String, OpenRepository>> {
        let store = self.session.store();
        let mut stored = BTreeMap::new();
        for repository in self.repositories()? {
            let source = RepositorySource::Local(PathBuf::from(&repository.path));
            match stored_repository(&store, &source).await {
                Ok(Some(record)) => {
                    stored.insert(record.id.as_str().to_owned(), repository);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(code = error.code(), "an open repository was not matched");
                }
            }
        }
        Ok(stored)
    }

    async fn sweep_inbox(&self) -> bool {
        let turn = match self.refreshes.turn(INBOX_REFRESH).await {
            Claim::Turn(turn) => turn,
            Claim::Recent => return false,
            Claim::Spent => return true,
        };
        let providers = Arc::clone(&self.providers);
        let sweep = tokio::spawn(async move {
            let work = async {
                providers.provider().restore_once().await?;
                sweep_dashboard_pull_requests(&providers, Arc::new(|_| Ok(()))).await?;
                Ok::<(), Error>(())
            };
            let failed = match tokio::time::timeout(SWEEP_LIMIT, work).await {
                Ok(Ok(())) => false,
                Ok(Err(error)) => {
                    tracing::warn!(code = error.code(), "a phone could not refresh the inbox");
                    true
                }
                Err(_) => {
                    tracing::warn!("the inbox refresh for a phone took too long");
                    true
                }
            };
            turn.finish(failed);
        });
        if let Ok(Err(error)) = tokio::time::timeout(SWEEP_WAIT, sweep).await {
            tracing::warn!(%error, "the inbox refresh for a phone stopped");
        }
        false
    }
}

fn dashboard_row(repository: &OpenRepository, row: Option<&DashboardRow>) -> CompanionDashboardRow {
    let (state, report): (_, Option<&RepositoryReport>) = match row.map(|row| &row.state) {
        None => (CompanionRepositoryState::Loading, None),
        Some(state @ RowState::Loading { .. }) => {
            (CompanionRepositoryState::Loading, state.report())
        }
        Some(state @ RowState::Ready(_)) => (CompanionRepositoryState::Ready, state.report()),
        Some(state @ RowState::Stale { .. }) => (CompanionRepositoryState::Stale, state.report()),
        Some(RowState::Unavailable(_) | RowState::Remote { .. }) => {
            (CompanionRepositoryState::Unavailable, None)
        }
    };
    let summary = report.map(|report| &report.summary);
    CompanionDashboardRow {
        repository: repository.id.clone(),
        name: file_name(&repository.path),
        state,
        branch: summary.and_then(|summary| summary.head.as_deref()).map(text),
        changed: summary.map_or(0, |summary| summary.dirty),
        conflicted: summary.map_or(0, |summary| summary.conflicts),
        ahead: summary.and_then(|summary| summary.ahead),
        behind: summary.and_then(|summary| summary.behind),
        failing_checks: 0,
        waiting_reviews: 0,
    }
}
