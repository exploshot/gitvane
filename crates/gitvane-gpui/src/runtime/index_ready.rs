use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::time::Duration;

use shared_errors::{Error, HistoryIndexRetry, Result};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};

use super::{RuntimeFuture, is_remote_path, run_read_on};

pub const INDEX_READ_INTERVAL: Duration = Duration::from_millis(300);
pub const INDEX_RETRY_INTERVAL: Duration = Duration::from_secs(1);
pub const INDEX_WAIT_LIMIT: Duration = Duration::from_secs(60);

pub type IndexSubscription = oneshot::Sender<()>;
pub type IndexRead<T> = (IndexSubscription, RuntimeFuture<T>);

pub fn subscribed<T: Send + 'static>(
    handle: &Handle,
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> IndexRead<T> {
    let (cancel, cancelled) = oneshot::channel();
    let work = run_read_on(handle, async move {
        tokio::select! {
            result = work => result,
            _ = cancelled => Err(Error::HistoryIndexCancelled),
        }
    });
    (cancel, work)
}

pub struct IndexWake {
    changes: Option<watch::Receiver<HashMap<String, u64>>>,
    repository: Option<String>,
    seen: Option<u64>,
}

impl IndexWake {
    pub fn new(
        changes: Option<watch::Receiver<HashMap<String, u64>>>,
        path: &Path,
    ) -> Result<Self> {
        let repository = if is_remote_path(path) {
            None
        } else {
            let canonical = path
                .canonicalize()
                .map_err(|_| Error::RepositoryPathUnavailable { path: path.to_owned() })?;
            canonical.to_str().map(str::to_owned)
        };
        Ok(Self { changes, repository, seen: None })
    }

    pub fn mark(&mut self) {
        self.seen = self
            .changes
            .as_ref()
            .zip(self.repository.as_ref())
            .and_then(|(changes, key)| changes.borrow().get(key).copied());
    }

    pub async fn wait(&mut self, budget: Duration) -> bool {
        let Self { changes, repository, seen } = self;
        let Some(changes) = changes else {
            tokio::time::sleep(budget).await;
            return false;
        };
        tokio::time::timeout(budget, async {
            changes
                .wait_for(|generations| {
                    repository.as_ref().and_then(|key| generations.get(key).copied()) != *seen
                })
                .await
                .map(drop)
        })
        .await
        .is_ok()
    }
}

pub async fn read_indexed<T, F: Future<Output = Result<T>>>(
    mut progress: Option<watch::Receiver<HashMap<String, u64>>>,
    path: &Path,
    mut read: impl FnMut() -> F,
    waiting: impl Fn(&T) -> bool,
    mut publish: impl FnMut(&T) -> Result<()>,
) -> Result<T> {
    let remote = is_remote_path(path);
    let mut partial = None;
    let work = async {
        loop {
            let next_read = tokio::time::Instant::now() + INDEX_READ_INTERVAL;
            let retry = match read().await {
                Err(Error::HistoryIndexRetry { reason }) => Some(reason),
                outcome => {
                    let value = outcome?;
                    if !waiting(&value) {
                        return Ok::<T, Error>(value);
                    }
                    publish(&value)?;
                    partial = Some(value);
                    None
                }
            };
            if remote || retry == Some(HistoryIndexRetry::ReferencesChanged) {
                tokio::time::sleep(INDEX_RETRY_INTERVAL).await;
            } else if let Some(receiver) = progress.as_mut() {
                receiver.changed().await.map_err(|_| Error::HistoryIndexServiceStopped)?;
                tokio::time::sleep_until(next_read).await;
                receiver.borrow_and_update();
            } else {
                return Err(Error::HistoryIndexServiceStopped);
            }
        }
    };
    if remote {
        match tokio::time::timeout(INDEX_WAIT_LIMIT, work).await {
            Ok(outcome) => outcome,
            Err(_) => partial.ok_or(Error::HistoryIndexTimeout),
        }
    } else {
        work.await
    }
}

pub async fn forward_updates<T>(
    reading: impl Future<Output = Result<T>>,
    mut updates: tokio::sync::mpsc::UnboundedReceiver<T>,
    mut apply: impl FnMut(T) -> Result<()>,
) -> Result<T> {
    tokio::pin!(reading);
    loop {
        tokio::select! {
            biased;
            Some(value) = updates.recv() => apply(value)?,
            outcome = &mut reading => return outcome,
        }
    }
}
