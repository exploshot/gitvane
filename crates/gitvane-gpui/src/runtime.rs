use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::Result;
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};
use workspace_runtime::dashboard::{DashboardService, DashboardSnapshot};
use workspace_runtime::dashboard_reopen::{RemoteReopen, ReopenOutcome};
use workspace_runtime::dashboard_session::DashboardSession;

pub type OpenFuture = Pin<Box<dyn Future<Output = Result<PathBuf>> + Send>>;

pub trait RepositoryOpener: Send + Sync + 'static {
    fn open(&self, path: PathBuf) -> OpenFuture;
}

pub struct SessionOpener(pub Arc<DashboardSession>);

impl RepositoryOpener for SessionOpener {
    fn open(&self, path: PathBuf) -> OpenFuture {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.open_repository(path).await })
    }
}

#[derive(Clone)]
pub struct DashboardRuntime {
    handle: Handle,
    service: DashboardService,
    reopen: Arc<RemoteReopen>,
    opener: Arc<dyn RepositoryOpener>,
}

impl DashboardRuntime {
    pub fn new(
        handle: Handle,
        service: DashboardService,
        reopen: Arc<RemoteReopen>,
        opener: Arc<dyn RepositoryOpener>,
    ) -> Self {
        Self { handle, service, reopen, opener }
    }

    pub fn from_session(handle: Handle, session: Arc<DashboardSession>) -> Self {
        Self::new(
            handle,
            session.service().clone(),
            session.reopen(),
            Arc::new(SessionOpener(session)),
        )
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

    pub fn refresh(&self) {
        let service = self.service.clone();
        self.handle.spawn(async move {
            service.refresh().await;
        });
    }

    pub fn reopen_remote(&self, path: String) -> oneshot::Receiver<ReopenOutcome> {
        let (sender, receiver) = oneshot::channel();
        let reopen = Arc::clone(&self.reopen);
        self.handle.spawn(async move {
            let outcome = reopen.reopen(&path).await;
            sender.send(outcome).ok();
        });
        receiver
    }

    pub fn open_repository(&self, path: PathBuf) -> oneshot::Receiver<Result<PathBuf>> {
        let (sender, receiver) = oneshot::channel();
        let opening = self.opener.open(path);
        self.handle.spawn(async move {
            sender.send(opening.await).ok();
        });
        receiver
    }
}
