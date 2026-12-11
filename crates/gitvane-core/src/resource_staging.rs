use std::future::Future;
use std::sync::Arc;

use providers_remote::{ResourceStagedObserver, StagedFiles};
use shared_errors::{RemoteConnectError, RemoteConnectPhase};
use shared_types::remote_consent::ResourceBundleStatus;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::AbortHandle;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceStagingEvent {
    Progress(StagedFiles),
    Completed(ResourceBundleStatus),
    Failed { host: String, phase: RemoteConnectPhase },
    Cancelled,
}

pub type ResourceStagingSink = Arc<dyn Fn(ResourceStagingEvent) + Send + Sync>;

type Outcome = Result<ResourceBundleStatus, Arc<RemoteConnectError>>;

struct StagingTask {
    host: String,
    outcome: watch::Receiver<Option<Outcome>>,
    abort: AbortHandle,
}

impl Drop for StagingTask {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

#[derive(Clone)]
pub struct ResourceStagingJob {
    task: Arc<StagingTask>,
}

impl ResourceStagingJob {
    pub fn spawn<Start, Staging>(
        runtime: &Handle,
        host: String,
        sink: ResourceStagingSink,
        start: Start,
    ) -> Self
    where
        Start: FnOnce(ResourceStagedObserver) -> Staging,
        Staging: Future<Output = Result<ResourceBundleStatus, RemoteConnectError>> + Send + 'static,
    {
        let (publisher, outcome) = watch::channel(None);
        let progress_sink = Arc::clone(&sink);
        let observer: ResourceStagedObserver =
            Arc::new(move |files| progress_sink(ResourceStagingEvent::Progress(files)));
        let staging = start(observer);
        let failed_host = host.clone();
        let task = runtime.spawn(async move {
            let outcome = staging.await.map_err(Arc::new);
            sink(match &outcome {
                Ok(status) => ResourceStagingEvent::Completed(*status),
                Err(source) if source.is_cancelled() => ResourceStagingEvent::Cancelled,
                Err(source) => {
                    ResourceStagingEvent::Failed { host: failed_host, phase: source.phase() }
                }
            });
            publisher.send_replace(Some(outcome));
        });
        Self { task: Arc::new(StagingTask { host, outcome, abort: task.abort_handle() }) }
    }

    pub fn host(&self) -> &str {
        &self.task.host
    }

    pub fn staged(&self) -> Option<ResourceBundleStatus> {
        match self.task.outcome.borrow().as_ref() {
            Some(Ok(status)) => Some(*status),
            _ => None,
        }
    }

    pub fn reusable(&self) -> bool {
        match self.task.outcome.borrow().as_ref() {
            None => true,
            Some(Ok(status)) => *status == ResourceBundleStatus::Available,
            Some(Err(_)) => false,
        }
    }

    pub async fn wait(&self) -> Result<ResourceBundleStatus, RemoteConnectError> {
        let mut outcome = self.task.outcome.clone();
        let published = outcome
            .wait_for(Option::is_some)
            .await
            .map_err(|_| RemoteConnectError::SupervisorStopped)?
            .clone();
        match published {
            Some(Ok(status)) => Ok(status),
            Some(Err(source)) => Err(RemoteConnectError::ResourceStagingFailed {
                host: self.task.host.clone(),
                phase: source.phase(),
                source,
            }),
            None => Err(RemoteConnectError::SupervisorStopped),
        }
    }
}
