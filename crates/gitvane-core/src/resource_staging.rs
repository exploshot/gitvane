use std::future::Future;
use std::sync::Arc;

use shared_errors::RemoteConnectError;
use shared_types::remote_consent::ResourceBundleStatus;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::AbortHandle;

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
    pub fn spawn<Staging>(runtime: &Handle, host: String, staging: Staging) -> Self
    where
        Staging: Future<Output = Result<ResourceBundleStatus, RemoteConnectError>> + Send + 'static,
    {
        let (publisher, outcome) = watch::channel(None);
        let task = runtime.spawn(async move {
            publisher.send_replace(Some(staging.await.map_err(Arc::new)));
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
