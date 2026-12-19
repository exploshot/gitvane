use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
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
use crate::status_coalescer::StatusCoalescer;

const DASHBOARD_OPERATION: &str = "dashboard";
const UNEXPECTED_READ_RESULT: &str = "dashboard read returned an unexpected result";
const STATUS_MEMO_TTL: Duration = Duration::from_secs(30);

#[cfg(feature = "test-support")]
static STATUS_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(feature = "test-support")]
pub fn dashboard_status_reads_for_test() -> usize {
    STATUS_READS.load(std::sync::atomic::Ordering::Acquire)
}

type MemoToken = (u64, Option<u64>);

#[derive(Default)]
struct MemoState {
    epoch: u64,
    generations: HashMap<String, u64>,
    entries: HashMap<String, (MemoToken, Instant, RepositoryStatus)>,
}

impl MemoState {
    fn token(&self, path: &str) -> MemoToken {
        (self.epoch, self.generations.get(path).copied())
    }
}

#[derive(Default)]
pub struct StatusMemo {
    state: Mutex<MemoState>,
}

impl StatusMemo {
    fn locked(&self) -> Result<std::sync::MutexGuard<'_, MemoState>> {
        self.state.lock().map_err(|_| Error::DashboardStatusMemoPoisoned)
    }

    fn fresh(&self, path: &str) -> Result<Option<RepositoryStatus>> {
        let mut state = self.locked()?;
        state.entries.retain(|_, (_, read_at, _)| read_at.elapsed() < STATUS_MEMO_TTL);
        let token = state.token(path);
        Ok(state
            .entries
            .get(path)
            .filter(|(entry_token, _, _)| *entry_token == token)
            .map(|(_, _, status)| status.clone()))
    }

    fn token(&self, path: &str) -> Result<MemoToken> {
        Ok(self.locked()?.token(path))
    }

    fn remember(&self, token: MemoToken, path: &str, status: &RepositoryStatus) -> Result<()> {
        self.locked()?.entries.insert(path.to_owned(), (token, Instant::now(), status.clone()));
        Ok(())
    }

    fn invalidate(&self, path: &str) -> Result<()> {
        let mut state = self.locked()?;
        let next = state.generations.get(path).map_or(1, |generation| generation + 1);
        state.generations.insert(path.to_owned(), next);
        state.entries.remove(path);
        Ok(())
    }

    fn retain(&self, paths: &HashSet<&str>) -> Result<()> {
        let mut state = self.locked()?;
        let tracked = state.generations.len();
        state.generations.retain(|path, _| paths.contains(path.as_str()));
        if state.generations.len() != tracked {
            state.epoch += 1;
        }
        state.entries.retain(|path, _| paths.contains(path.as_str()));
        Ok(())
    }

    fn invalidate_all(&self) -> Result<()> {
        let mut state = self.locked()?;
        state.epoch += 1;
        state.entries.clear();
        Ok(())
    }
}

pub type RemoteSessionsProvider =
    Arc<dyn Fn() -> Result<(RemoteSessions, LiveLocations)> + Send + Sync>;

pub struct RuntimeDashboardSource {
    pub store: Arc<store::SqlStore>,
    pub scope: Arc<RepositoryScope>,
    pub scheduler: Arc<GitScheduler>,
    pub services: ReadServices,
    pub environment: GitEnvironmentPolicy,
    pub profile: RecentRepositoryProfile,
    pub grantee: store::DurableGrantee,
    pub sessions: RemoteSessionsProvider,
    pub restoration: watch::Receiver<GrantRestoration>,
    pub statuses: StatusMemo,
    pub flights: Arc<StatusCoalescer>,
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
        self.statuses.retain(&entries.iter().map(|entry| entry.path.as_str()).collect())?;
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

    fn invalidate_reads(&self) -> Result<()> {
        self.scheduler.invalidate_reads();
        self.statuses.invalidate_all()
    }

    fn invalidate_path(&self, path: &str) -> Result<()> {
        self.scheduler.invalidate_reads();
        self.statuses.invalidate(path)
    }

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        Box::pin(run_blocking(DASHBOARD_OPERATION, move || repository_path_exists(&path)))
    }

    fn status(&self, path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move {
            if let Some(status) = self.statuses.fresh(&path)? {
                return Ok(status);
            }
            let token = self.statuses.token(&path)?;
            let scope = Arc::clone(&self.scope);
            let scheduler = Arc::clone(&self.scheduler);
            let services = self.services.clone();
            let environment = self.environment;
            let location = PathBuf::from(&path);
            let status = self
                .flights
                .join_in_flight(location.clone(), move || async move {
                    execute_read_in_lane(
                        scope,
                        &scheduler,
                        services,
                        location,
                        LaneReadRequest {
                            operation: ReadOperation::Status {},
                            job: None,
                            environment,
                            lane: JobLane::Background,
                        },
                    )
                    .await?
                    .into_status()
                })
                .await?;
            #[cfg(feature = "test-support")]
            STATUS_READS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.statuses.remember(token, &path, &status)?;
            Ok(status)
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
