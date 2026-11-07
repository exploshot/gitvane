use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_engine::GitEnvironmentPolicy;
use shared_errors::{Error, RemoteConnectError, Result};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};

use crate::dashboard::{DashboardFuture, DashboardPolicy, DashboardService};
use crate::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use crate::dashboard_source::RuntimeDashboardSource;
use crate::jobs::GitScheduler;
use crate::operational_repository::{open_repository, restore_repository_grant_with_store};
use crate::recent_repositories::{self, RemoteSessions};
use crate::repository_scope::RepositoryScope;
use crate::unix_millis;

const SESSION_OPERATION: &str = "dashboard_session";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const UNIX_CLOCK_UNAVAILABLE: &str = "wall clock is before the unix epoch";
const BLOCKING_TASK_FAILED: &str = "dashboard session blocking task did not complete";

pub struct UnsupportedRemoteReopener;

impl RemoteReopener for UnsupportedRemoteReopener {
    fn connect(&self, _path: String) -> ConnectFuture<'_> {
        Box::pin(async { Err(RemoteConnectError::UnsupportedHost) })
    }

    fn open(&self, _endpoint: String) -> DashboardFuture<'_, ()> {
        Box::pin(async {
            Err(Error::Validation { reason: RemoteConnectError::UnsupportedHost.to_string() })
        })
    }
}

pub struct DashboardSession {
    store: Arc<store::SqlStore>,
    scope: Arc<RepositoryScope>,
    profile: RecentRepositoryProfile,
    service: DashboardService,
    reopen: Arc<RemoteReopen>,
}

pub fn seed_scope(store: &store::SqlStore, scope: &RepositoryScope) -> Result<()> {
    let load = store::load_authorized_repositories(store, store::DurableGrantee::Gui)?;
    for grant in load.grants {
        let canonical = PathBuf::from(&grant.canonical_path);
        restore_repository_grant_with_store(store, scope, &grant.identity, &canonical)?;
    }
    Ok(())
}

async fn blocking<T, F>(task: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(task).await.map_err(|_| Error::Repo {
        operation: SESSION_OPERATION,
        path: None,
        detail: BLOCKING_TASK_FAILED.to_owned(),
    })?
}

impl DashboardSession {
    pub fn open_in_app_data(
        profile: RecentRepositoryProfile,
        reopener: Arc<dyn RemoteReopener>,
    ) -> Result<Self> {
        let directory = crate::app_data::app_data_dir()?;
        Self::open(Arc::new(store::open_app_sql_store(&directory)?), profile, reopener)
    }

    pub fn open(
        store: Arc<store::SqlStore>,
        profile: RecentRepositoryProfile,
        reopener: Arc<dyn RemoteReopener>,
    ) -> Result<Self> {
        let scope = Arc::new(RepositoryScope::default());
        seed_scope(&store, &scope)?;
        let source = RuntimeDashboardSource {
            store: Arc::clone(&store),
            scope: Arc::clone(&scope),
            scheduler: Arc::new(GitScheduler::new(Default::default())?),
            services: Default::default(),
            environment: GitEnvironmentPolicy::ScrubInherited,
            profile,
            grantee: store::DurableGrantee::Gui,
            sessions: Arc::new(|| Ok(RemoteSessions::process_without_sessions())),
        };
        let service = DashboardService::new(Arc::new(source), DashboardPolicy::STANDARD);
        let reopen = Arc::new(RemoteReopen::new(reopener, DashboardPolicy::STANDARD.retry));
        Ok(Self { store, scope, profile, service, reopen })
    }

    pub fn service(&self) -> &DashboardService {
        &self.service
    }

    pub fn reopen(&self) -> Arc<RemoteReopen> {
        Arc::clone(&self.reopen)
    }

    pub async fn open_repository(&self, path: PathBuf) -> Result<PathBuf> {
        let store = Arc::clone(&self.store);
        let scope = Arc::clone(&self.scope);
        let canonical =
            blocking(move || open_repository(store.as_ref(), scope.as_ref(), path.as_path()))
                .await?;
        self.record_recent(&canonical).await?;
        Ok(canonical)
    }

    async fn record_recent(&self, canonical: &Path) -> Result<()> {
        let path = canonical
            .to_str()
            .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?
            .to_owned();
        let opened_at = unix_millis::now()
            .map_err(|_| Error::Validation { reason: UNIX_CLOCK_UNAVAILABLE.to_owned() })?;
        let mut entries = recent_repositories::list(&self.store, self.profile).await?;
        entries.retain(|entry| entry.path != path);
        entries
            .insert(0, RecentRepositoryEntry { path, opened_at, availability: None, remote: None });
        entries.truncate(store::RECENT_REPOSITORY_LIMIT);
        recent_repositories::replace(&self.store, self.profile, entries).await
    }
}
