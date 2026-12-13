use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use git_engine::InProgressOperations;
use shared_errors::Result;
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::{BranchRef, RepositoryStatus};
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSource, RowPhase,
};
use workspace_runtime::dashboard_watch::DashboardWatches;
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};
use workspace_runtime::repository_watch_hub::RepositoryWatchHub;

const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
const RECONCILE_WINDOW: Duration = Duration::from_millis(300);
const REFRESHES: usize = 2;

struct PlainDirectory(PathBuf);

impl PlainDirectory {
    fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl DashboardSource for PlainDirectory {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>> {
        let entry = RecentRepositoryEntry {
            path: self.path(),
            opened_at: 1,
            availability: None,
            remote: None,
        };
        Box::pin(async move { Ok(vec![entry]) })
    }

    fn grants(&self) -> DashboardFuture<'_, RepositoryGrantList> {
        let path = self.path();
        Box::pin(async move {
            Ok(RepositoryGrantList {
                grants: vec![RepositoryGrantView {
                    identity: format!("identity:{path}"),
                    canonical_path: path,
                    granted_at_unix_seconds: 1,
                    active: true,
                    identity_changed: false,
                }],
                unreadable_count: 0,
            })
        })
    }

    fn invalidate_reads(&self) -> Result<()> {
        Ok(())
    }

    fn probe(&self, _path: String) -> DashboardFuture<'_, bool> {
        Box::pin(async move { Ok(true) })
    }

    fn status(&self, _path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move {
            Ok(RepositoryStatus {
                head: None,
                head_sha: None,
                detached: false,
                merge_state: None,
                entries: Vec::new(),
            })
        })
    }

    fn branches(&self, _path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn operations(&self, _path: String) -> DashboardFuture<'_, InProgressOperations> {
        Box::pin(async move { Ok(InProgressOperations::default()) })
    }
}

async fn settled(service: &DashboardService) {
    let mut updates = service.subscribe();
    let ready = updates.wait_for(|snapshot| {
        !snapshot.rows.is_empty()
            && !snapshot.refreshing
            && snapshot.rows.iter().all(|row| row.state.phase() == RowPhase::Ready)
    });
    tokio::time::timeout(SETTLE_TIMEOUT, ready).await.expect("settles").expect("channel open");
}

#[tokio::test(flavor = "multi_thread")]
async fn watch_failure_is_reported_once_across_refreshes() {
    let root = tempfile::tempdir().expect("root");
    let service = DashboardService::new(
        Arc::new(PlainDirectory(root.path().to_path_buf())),
        DashboardPolicy::STANDARD,
    );
    let watches = DashboardWatches::new(
        tokio::runtime::Handle::current(),
        service.clone(),
        RepositoryWatchHub::new(tokio::runtime::Handle::current()),
    );
    let mut updates = service.subscribe();
    let raised = Arc::new(AtomicUsize::new(0));
    let observer = tokio::spawn({
        let raised = Arc::clone(&raised);
        async move {
            let mut previous = false;
            while updates.changed().await.is_ok() {
                let failing = !updates.borrow().watch_failures.is_empty();
                raised.fetch_add(usize::from(failing && !previous), Ordering::SeqCst);
                previous = failing;
            }
        }
    });
    service.activate().await;
    for _ in 0..REFRESHES {
        settled(&service).await;
        watches.reconcile();
        tokio::time::sleep(RECONCILE_WINDOW).await;
        service.refresh().await;
    }
    settled(&service).await;
    watches.reconcile();
    tokio::time::sleep(RECONCILE_WINDOW).await;
    observer.abort();

    assert_eq!(raised.load(Ordering::SeqCst), 1);
}
