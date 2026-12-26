use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gitvane_gpui::runtime::{DashboardRuntime, OpenFuture, RepositoryActions, RuntimeFuture};
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::{BranchRef, RepositoryStatus};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSource, RetryPolicy,
};
use workspace_runtime::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use workspace_runtime::dashboard_session::RemovedRecent;
use workspace_runtime::operational_repository::RepositoryGrantList;
use workspace_runtime::repository_watch_hub::RepositoryWatchHub;

struct EmptySource;

impl DashboardSource for EmptySource {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn grants(&self) -> DashboardFuture<'_, RepositoryGrantList> {
        Box::pin(async move { Ok(RepositoryGrantList { grants: Vec::new(), unreadable_count: 0 }) })
    }

    fn invalidate_reads(&self) -> shared_errors::Result<()> {
        Ok(())
    }

    fn probe(&self, _path: String) -> DashboardFuture<'_, bool> {
        Box::pin(async move { Ok(false) })
    }

    fn status(&self, _path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move { Err(Error::Validation { reason: "unused".to_owned() }) })
    }

    fn operations(&self, _path: String) -> DashboardFuture<'_, git_engine::InProgressOperations> {
        Box::pin(async move { Ok(git_engine::InProgressOperations::default()) })
    }

    fn branches(&self, _path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        Box::pin(async move { Ok(Vec::new()) })
    }
}

struct IdleReopener;

impl RemoteReopener for IdleReopener {
    fn connect(&self, _path: String) -> ConnectFuture<'_> {
        Box::pin(async move { Err(shared_errors::RemoteConnectError::Cancelled) })
    }

    fn open(&self, _endpoint: String) -> DashboardFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }
}

struct IdleActions;

impl RepositoryActions for IdleActions {
    fn open(&self, path: PathBuf) -> OpenFuture {
        Box::pin(async move { Ok((path, None)) })
    }

    fn remove(&self, path: String) -> RuntimeFuture<RemovedRecent> {
        Box::pin(async move {
            let entry =
                RecentRepositoryEntry { path, opened_at: 1, availability: None, remote: None };
            Ok(RemovedRecent { entry, answers_kept: None, places_kept: None })
        })
    }

    fn relocate(&self, _path: String, _to: PathBuf) -> RuntimeFuture<()> {
        Box::pin(async move { Ok(()) })
    }

    fn restore(&self, _entry: RecentRepositoryEntry) -> RuntimeFuture<Option<String>> {
        Box::pin(async move { Ok(None) })
    }

    fn pinned(&self) -> RuntimeFuture<HashSet<String>> {
        Box::pin(async move { Ok(HashSet::new()) })
    }

    fn set_pinned(&self, _path: String, _pinned: bool) -> RuntimeFuture<HashSet<String>> {
        Box::pin(async move { Ok(HashSet::new()) })
    }
}

pub fn idle_runtime(tokio: &Runtime) -> DashboardRuntime {
    let service = DashboardService::new(Arc::new(EmptySource), DashboardPolicy::STANDARD);
    let reopen = Arc::new(RemoteReopen::new(
        Arc::new(IdleReopener) as Arc<dyn RemoteReopener>,
        RetryPolicy::STANDARD,
    ));
    let hub = RepositoryWatchHub::new(tokio.handle().clone());
    DashboardRuntime::new(tokio.handle().clone(), service, reopen, Arc::new(IdleActions), hub)
}
