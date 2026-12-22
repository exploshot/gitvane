use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use shared_errors::{Error, HistoryIndexRetry, Result};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};
use workspace_runtime::dashboard_session::DashboardSession;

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

pub type RemoteWait = Box<dyn Fn(Option<u64>) -> RuntimeFuture<Option<u64>> + Send + Sync>;

pub enum IndexSignal {
    Local(Option<watch::Receiver<HashMap<String, u64>>>),
    Remote(RemoteWait),
}

impl IndexSignal {
    pub fn of(session: &Arc<DashboardSession>, path: &Path) -> Self {
        if !is_remote_path(path) {
            return Self::Local(session.index_progress());
        }
        let session = Arc::clone(session);
        let path = path.to_owned();
        Self::Remote(Box::new(move |seen| {
            let session = Arc::clone(&session);
            let path = path.clone();
            Box::pin(async move { session.remote_index_progress(&path, seen).await })
        }))
    }
}

pub struct IndexWake {
    signal: IndexSignal,
    repository: String,
    seen: Option<u64>,
}

impl IndexWake {
    pub fn new(signal: IndexSignal, path: &Path) -> Result<Self> {
        let unavailable = || Error::RepositoryPathUnavailable { path: path.to_owned() };
        let key = match &signal {
            IndexSignal::Local(_) => path.canonicalize().map_err(|_| unavailable())?,
            IndexSignal::Remote(_) => path.to_owned(),
        };
        let repository = key.to_str().ok_or_else(unavailable)?.to_owned();
        Ok(Self { signal, repository, seen: None })
    }

    pub fn mark(&mut self) {
        if let IndexSignal::Local(Some(changes)) = &self.signal {
            self.seen = changes.borrow().get(&self.repository).copied();
        }
    }

    pub async fn wait(&mut self, budget: Duration) -> Result<bool> {
        let Self { signal, repository, seen } = self;
        let changed = async {
            match signal {
                IndexSignal::Local(None) => Err(Error::HistoryIndexServiceStopped),
                IndexSignal::Local(Some(changes)) => changes
                    .wait_for(|generations| generations.get(repository.as_str()).copied() != *seen)
                    .await
                    .map(drop)
                    .map_err(|_| Error::HistoryIndexServiceStopped),
                IndexSignal::Remote(wait) => loop {
                    let current = wait(*seen).await?;
                    if current != *seen {
                        *seen = current;
                        return Ok::<(), Error>(());
                    }
                    tokio::time::sleep(INDEX_READ_INTERVAL).await;
                },
            }
        };
        match tokio::time::timeout(budget, changed).await {
            Ok(outcome) => outcome?,
            Err(_) => return Ok(false),
        }
        tokio::time::sleep(INDEX_READ_INTERVAL).await;
        Ok(true)
    }
}

pub async fn read_indexed<T, F: Future<Output = Result<T>>>(
    mut signal: IndexSignal,
    mut read: impl FnMut() -> F,
    waiting: impl Fn(&T) -> bool,
    mut publish: impl FnMut(&T) -> Result<()>,
) -> Result<T> {
    let remote = matches!(signal, IndexSignal::Remote(_));
    let mut partial = None;
    let mut seen = None;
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
            if retry == Some(HistoryIndexRetry::ReferencesChanged) {
                tokio::time::sleep(INDEX_RETRY_INTERVAL).await;
                continue;
            }
            match &mut signal {
                IndexSignal::Local(None) => return Err(Error::HistoryIndexServiceStopped),
                IndexSignal::Local(Some(receiver)) => {
                    receiver.changed().await.map_err(|_| Error::HistoryIndexServiceStopped)?;
                    tokio::time::sleep_until(next_read).await;
                    receiver.borrow_and_update();
                }
                IndexSignal::Remote(wait) => {
                    seen = wait(seen).await?;
                    tokio::time::sleep_until(next_read).await;
                }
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
