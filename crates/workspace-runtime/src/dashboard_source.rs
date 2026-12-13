use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use git_engine::GitEnvironmentPolicy;
use shared_errors::{Error, Result};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::{BranchRef, RepositoryStatus};
use tokio::sync::watch;

use crate::blocking::run_blocking;
use crate::dashboard::{DashboardFuture, DashboardSource};
use crate::grant_restoration::GrantRestoration;
use crate::jobs::GitScheduler;
use crate::jobs::JobLane;
use crate::operational_repository::{RepositoryGrantList, list_scoped_repository_grants};
use crate::path_probe::repository_path_exists;
use crate::reads::{
    InProgressOperations, LaneReadRequest, ReadOperation, ReadResult, ReadServices, execute_read,
    execute_read_in_lane,
};
use crate::recent_repositories::{self, LiveLocations, RemoteSessions};
use crate::repository_scope::RepositoryScope;

const DASHBOARD_OPERATION: &str = "dashboard";
const UNEXPECTED_READ_RESULT: &str = "dashboard read returned an unexpected result";
const STATUS_MEMO_POISONED: &str = "dashboard status memo lock poisoned";
const STATUS_MEMO_TTL: Duration = Duration::from_secs(30);

#[cfg(feature = "test-support")]
static STATUS_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(feature = "test-support")]
pub fn dashboard_status_reads_for_test() -> usize {
    STATUS_READS.load(std::sync::atomic::Ordering::Acquire)
}

type MemoEntries = HashMap<String, (u64, Instant, RepositoryStatus)>;

#[derive(Default)]
pub struct StatusMemo {
    generation: AtomicU64,
    entries: Mutex<MemoEntries>,
}

impl StatusMemo {
    fn locked(&self) -> Result<std::sync::MutexGuard<'_, MemoEntries>> {
        self.entries.lock().map_err(|_| dashboard_error(None, STATUS_MEMO_POISONED))
    }

    fn fresh(&self, path: &str) -> Result<Option<RepositoryStatus>> {
        let generation = self.generation.load(Ordering::Acquire);
        let mut entries = self.locked()?;
        entries.retain(|_, (_, read_at, _)| read_at.elapsed() < STATUS_MEMO_TTL);
        Ok(entries
            .get(path)
            .filter(|(entry_generation, _, _)| *entry_generation == generation)
            .map(|(_, _, status)| status.clone()))
    }

    fn remember(&self, generation: u64, path: &str, status: &RepositoryStatus) -> Result<()> {
        self.locked()?.insert(path.to_owned(), (generation, Instant::now(), status.clone()));
        Ok(())
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

fn dashboard_error(path: Option<PathBuf>, detail: &str) -> Error {
    Error::Repo { operation: DASHBOARD_OPERATION, path, detail: detail.to_owned() }
}

impl RuntimeDashboardSource {
    async fn read(&self, path: String, operation: ReadOperation) -> Result<ReadResult> {
        execute_read(
            Arc::clone(&self.scope),
            &self.scheduler,
            self.services.clone(),
            PathBuf::from(path),
            operation,
            None,
            self.environment,
        )
        .await
    }

    async fn classified_recent(&self) -> Result<Vec<RecentRepositoryEntry>> {
        let mut entries = recent_repositories::list(&self.store, self.profile).await?;
        let store = Arc::clone(&self.store);
        let grantee = self.grantee;
        let recorded = run_blocking(DASHBOARD_OPERATION, move || {
            recent_repositories::recorded_identities(&store, grantee)
        })
        .await?;
        let (sessions, live_locations) = (self.sessions)()?;
        recent_repositories::classify_with_locations(
            &mut entries,
            &recorded,
            &sessions,
            &live_locations,
        )?;
        Ok(entries)
    }

    async fn read_background(&self, path: &str, operation: ReadOperation) -> Result<ReadResult> {
        execute_read_in_lane(
            Arc::clone(&self.scope),
            &self.scheduler,
            self.services.clone(),
            PathBuf::from(path),
            LaneReadRequest {
                operation,
                job: None,
                environment: self.environment,
                lane: JobLane::Background,
            },
        )
        .await
    }
}

impl DashboardSource for RuntimeDashboardSource {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>> {
        Box::pin(self.classified_recent())
    }

    fn grants(&self) -> DashboardFuture<'_, RepositoryGrantList> {
        let store = Arc::clone(&self.store);
        let scope = Arc::clone(&self.scope);
        Box::pin(run_blocking(DASHBOARD_OPERATION, move || {
            list_scoped_repository_grants(&store, &scope)
        }))
    }

    fn restoration(&self) -> GrantRestoration {
        self.restoration.borrow().clone()
    }

    fn invalidate_reads(&self) {
        self.statuses.invalidate();
        self.scheduler.invalidate_reads();
    }

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        Box::pin(run_blocking(DASHBOARD_OPERATION, move || repository_path_exists(&path)))
    }

    fn status(&self, path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move {
            if let Some(status) = self.statuses.fresh(&path)? {
                return Ok(status);
            }
            let generation = self.statuses.generation();
            match self.read_background(&path, ReadOperation::Status {}).await? {
                ReadResult::Status(status) => {
                    #[cfg(feature = "test-support")]
                    STATUS_READS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    self.statuses.remember(generation, &path, &status)?;
                    Ok(status)
                }
                _ => Err(dashboard_error(Some(PathBuf::from(path)), UNEXPECTED_READ_RESULT)),
            }
        })
    }

    fn branches(&self, path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        Box::pin(async move {
            let source = PathBuf::from(&path);
            match self.read(path, ReadOperation::Branches {}).await? {
                ReadResult::Branches(branches) => Ok(branches),
                _ => Err(dashboard_error(Some(source), UNEXPECTED_READ_RESULT)),
            }
        })
    }

    fn operations(&self, path: String) -> DashboardFuture<'_, InProgressOperations> {
        Box::pin(async move {
            match self.read_background(&path, ReadOperation::InProgressOperations {}).await? {
                ReadResult::InProgressOperations(operations) => Ok(operations),
                _ => Err(dashboard_error(Some(PathBuf::from(path)), UNEXPECTED_READ_RESULT)),
            }
        })
    }
}
