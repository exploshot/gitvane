use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::recent_repositories::RecentRepositoryEntry;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use workspace_runtime::dashboard::{DashboardService, DashboardSnapshot, RowFailureSource};
use workspace_runtime::dashboard_reopen::{RemoteReopen, ReopenOutcome};
use workspace_runtime::dashboard_session::DashboardSession;

const RUNTIME_TASK_FAILED: &str = "dashboard runtime task did not complete";

pub type RuntimeFuture<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;
pub type OpenFuture = RuntimeFuture<PathBuf>;

pub trait RepositoryActions: Send + Sync + 'static {
    fn open(&self, path: PathBuf) -> OpenFuture;
    fn remove(&self, path: String) -> RuntimeFuture<RecentRepositoryEntry>;
    fn restore(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<()>;
}

pub struct SessionActions(pub Arc<DashboardSession>);

impl RepositoryActions for SessionActions {
    fn open(&self, path: PathBuf) -> OpenFuture {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.open_repository(path).await })
    }

    fn remove(&self, path: String) -> RuntimeFuture<RecentRepositoryEntry> {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.remove_recent(&path).await })
    }

    fn restore(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.restore_recent(entry).await })
    }
}

pub fn run_on<T: Send + 'static>(
    handle: &Handle,
    task: impl Future<Output = Result<T>> + Send + 'static,
) -> RuntimeFuture<T> {
    let joined = handle.spawn(task);
    Box::pin(async move {
        joined
            .await
            .map_err(|error| Error::Ipc { detail: format!("{RUNTIME_TASK_FAILED}: {error}") })?
    })
}

#[derive(Clone)]
pub struct DashboardRuntime {
    handle: Handle,
    service: DashboardService,
    reopen: Arc<RemoteReopen>,
    actions: Arc<dyn RepositoryActions>,
}

impl DashboardRuntime {
    pub fn new(
        handle: Handle,
        service: DashboardService,
        reopen: Arc<RemoteReopen>,
        actions: Arc<dyn RepositoryActions>,
    ) -> Self {
        Self { handle, service, reopen, actions }
    }

    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    pub fn from_session(handle: Handle, session: Arc<DashboardSession>) -> Self {
        Self::new(
            handle,
            session.service().clone(),
            session.reopen(),
            Arc::new(SessionActions(session)),
        )
    }

    fn run<T: Send + 'static>(
        &self,
        task: impl Future<Output = Result<T>> + Send + 'static,
    ) -> RuntimeFuture<T> {
        run_on(&self.handle, task)
    }

    pub fn subscribe(&self) -> watch::Receiver<DashboardSnapshot> {
        self.service.subscribe()
    }

    pub fn activate(&self) {
        let service = self.service.clone();
        self.handle.spawn(async move {
            service.activate().await;
        });
    }

    pub fn deactivate(&self) -> JoinHandle<()> {
        let service = self.service.clone();
        self.handle.spawn(async move {
            service.deactivate().await;
        })
    }

    pub fn refresh(&self) {
        let service = self.service.clone();
        self.handle.spawn(async move {
            service.refresh().await;
        });
    }

    pub fn reopen_remote(&self, path: String) -> RuntimeFuture<ReopenOutcome> {
        let reopen = Arc::clone(&self.reopen);
        self.run(async move { Ok(reopen.reopen(&path).await) })
    }

    pub fn open_repository(&self, path: PathBuf) -> OpenFuture {
        self.run(self.actions.open(path))
    }

    pub fn remove_recent(&self, path: String) -> RuntimeFuture<RecentRepositoryEntry> {
        self.run(self.actions.remove(path))
    }

    pub fn restore_recent(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<()> {
        self.run(self.actions.restore(entry))
    }

    pub fn report_row_failure(&self, path: &str, source: RowFailureSource, error: &Error) {
        self.service.report_row_failure(path, source, error);
    }

    pub fn clear_row_failure(&self, path: &str) -> bool {
        self.service.clear_row_failure(path)
    }
}
