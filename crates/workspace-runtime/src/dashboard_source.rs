use std::path::PathBuf;
use std::sync::Arc;

use git_engine::{GitEnvironmentPolicy, InProgressOperations};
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
    LaneReadRequest, ReadOperation, ReadResult, ReadServices, execute_read, execute_read_in_lane,
};
use crate::recent_repositories::{self, LiveLocations, RemoteSessions};
use crate::repository_scope::RepositoryScope;

const DASHBOARD_OPERATION: &str = "dashboard";
const UNEXPECTED_READ_RESULT: &str = "dashboard read returned an unexpected result";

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
        self.scheduler.invalidate_reads();
    }

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        Box::pin(run_blocking(DASHBOARD_OPERATION, move || repository_path_exists(&path)))
    }

    fn status(&self, path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move {
            let source = PathBuf::from(&path);
            let read = execute_read_in_lane(
                Arc::clone(&self.scope),
                &self.scheduler,
                self.services.clone(),
                source.clone(),
                LaneReadRequest {
                    operation: ReadOperation::Status {},
                    job: None,
                    environment: self.environment,
                    lane: JobLane::Background,
                },
            )
            .await?;
            match read {
                ReadResult::Status(status) => Ok(status),
                _ => Err(dashboard_error(Some(source), UNEXPECTED_READ_RESULT)),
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
            let source = PathBuf::from(&path);
            let read = execute_read_in_lane(
                Arc::clone(&self.scope),
                &self.scheduler,
                self.services.clone(),
                source.clone(),
                LaneReadRequest {
                    operation: ReadOperation::InProgressOperations {},
                    job: None,
                    environment: self.environment,
                    lane: JobLane::Background,
                },
            )
            .await?;
            match read {
                ReadResult::InProgressOperations(operations) => Ok(operations),
                _ => Err(dashboard_error(Some(source), UNEXPECTED_READ_RESULT)),
            }
        })
    }
}
