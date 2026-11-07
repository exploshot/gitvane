use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_engine::GitEnvironmentPolicy;
use shared_errors::{Error, RemoteConnectError, Result};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};

use crate::blocking::run_blocking;
use crate::dashboard::{DashboardFuture, DashboardPolicy, DashboardService};
use crate::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use crate::dashboard_source::RuntimeDashboardSource;
use crate::jobs::GitScheduler;
use crate::operational_repository::{
    open_repository, restore_repository_grant_with_store, revoke_repository_grant,
};
use crate::recent_repositories::{self, RemoteSessions};
use crate::repository_scope::RepositoryScope;
use crate::unix_millis;

const SESSION_OPERATION: &str = "dashboard_session";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const UNIX_CLOCK_UNAVAILABLE: &str = "wall clock is before the unix epoch";
const RECENT_NOT_LISTED: &str = "repository is not in the recent list";
const GRANT_ROLLBACK_FAILED: &str = "repository grant rollback failed";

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

struct OpenedRepository {
    canonical: PathBuf,
    created_grant: Option<String>,
}

fn utf8_path(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })
}

fn gui_grants(store: &store::SqlStore) -> Result<Vec<store::AuthorizedRepositoryGrant>> {
    Ok(store::load_authorized_repositories(store, store::DurableGrantee::Gui)?.grants)
}

fn open_tracking_grant(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    path: &Path,
) -> Result<OpenedRepository> {
    let before = gui_grants(store)?;
    let canonical = open_repository(store, scope, path)?;
    let text = utf8_path(&canonical)?;
    let created_grant = if before.iter().any(|grant| grant.canonical_path == text) {
        None
    } else {
        gui_grants(store)?
            .into_iter()
            .find(|grant| grant.canonical_path == text)
            .map(|grant| grant.identity)
    };
    Ok(OpenedRepository { canonical, created_grant })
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
        let opened = run_blocking(SESSION_OPERATION, move || {
            open_tracking_grant(store.as_ref(), scope.as_ref(), path.as_path())
        })
        .await?;
        let entry = RecentRepositoryEntry {
            path: utf8_path(&opened.canonical)?.to_owned(),
            opened_at: 0,
            availability: None,
            remote: None,
        };
        match self.record_front(entry).await {
            Ok(()) => Ok(opened.canonical),
            Err(error) => Err(self.roll_back_grant(opened, error).await),
        }
    }

    pub async fn remove_recent(&self, path: &str) -> Result<RecentRepositoryEntry> {
        let mut entries = recent_repositories::list(&self.store, self.profile).await?;
        let position = entries
            .iter()
            .position(|entry| entry.path == path)
            .ok_or_else(|| Error::Validation { reason: RECENT_NOT_LISTED.to_owned() })?;
        let removed = entries.remove(position);
        recent_repositories::replace(&self.store, self.profile, entries).await?;
        self.service.clear_row_failure(path);
        self.service.refresh().await;
        Ok(removed)
    }

    pub async fn restore_recent(&self, entry: RecentRepositoryEntry) -> Result<()> {
        self.record_front(entry).await?;
        self.service.refresh().await;
        Ok(())
    }

    async fn roll_back_grant(&self, opened: OpenedRepository, error: Error) -> Error {
        let Some(identity) = opened.created_grant else {
            return error;
        };
        let store = Arc::clone(&self.store);
        let scope = Arc::clone(&self.scope);
        let rollback = run_blocking(SESSION_OPERATION, move || {
            revoke_repository_grant(store.as_ref(), scope.as_ref(), &identity)
        })
        .await;
        match rollback {
            Ok(_) => error,
            Err(rollback) => Error::Repo {
                operation: SESSION_OPERATION,
                path: Some(opened.canonical),
                detail: format!("{error}; {GRANT_ROLLBACK_FAILED}: {rollback}"),
            },
        }
    }

    async fn record_front(&self, entry: RecentRepositoryEntry) -> Result<()> {
        let now = unix_millis::now()
            .map_err(|_| Error::Validation { reason: UNIX_CLOCK_UNAVAILABLE.to_owned() })?;
        let mut entries = recent_repositories::list(&self.store, self.profile).await?;
        entries.retain(|existing| existing.path != entry.path);
        let opened_at = entries.iter().map(|existing| existing.opened_at).fold(now, i64::max);
        entries.insert(0, RecentRepositoryEntry { opened_at, ..entry });
        entries.truncate(store::RECENT_REPOSITORY_LIMIT);
        recent_repositories::replace(&self.store, self.profile, entries).await
    }
}
