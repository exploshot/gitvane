use std::path::PathBuf;
use std::sync::Arc;

use git_engine::GitEnvironmentPolicy;
use shared_errors::{Error, Result};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::{BranchRef, RepositoryStatus};

use crate::dashboard::{DashboardFuture, DashboardSource};
use crate::jobs::GitScheduler;
use crate::operational_repository::{RepositoryGrantList, list_repository_grants};
use crate::path_probe::repository_path_exists;
use crate::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use crate::recent_repositories::{self, RemoteSessions};
use crate::repository_scope::RepositoryScope;

const DASHBOARD_OPERATION: &str = "dashboard";
const BLOCKING_TASK_FAILED: &str = "dashboard blocking task did not complete";
const UNEXPECTED_READ_RESULT: &str = "dashboard read returned an unexpected result";

pub type RemoteSessionsProvider = Arc<dyn Fn() -> Result<RemoteSessions> + Send + Sync>;

pub struct RuntimeDashboardSource {
    pub store: Arc<store::SqlStore>,
    pub scope: Arc<RepositoryScope>,
    pub scheduler: Arc<GitScheduler>,
    pub services: ReadServices,
    pub environment: GitEnvironmentPolicy,
    pub profile: RecentRepositoryProfile,
    pub grantee: store::DurableGrantee,
    pub sessions: RemoteSessionsProvider,
}

fn dashboard_error(path: Option<PathBuf>, detail: &str) -> Error {
    Error::Repo { operation: DASHBOARD_OPERATION, path, detail: detail.to_owned() }
}

async fn blocking<T, F>(task: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|_| dashboard_error(None, BLOCKING_TASK_FAILED))?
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
        let recorded =
            blocking(move || recent_repositories::recorded_identities(&store, grantee)).await?;
        let sessions = (self.sessions)()?;
        recent_repositories::classify(&mut entries, &recorded, &sessions)?;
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
        Box::pin(blocking(move || list_repository_grants(&store, &scope)))
    }

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        Box::pin(blocking(move || repository_path_exists(&path)))
    }

    fn status(&self, path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move {
            let source = PathBuf::from(&path);
            match self.read(path, ReadOperation::Status {}).await? {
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
}
