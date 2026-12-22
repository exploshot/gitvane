use std::future::Future;
use std::path::Path;
use std::time::Duration;

use shared_errors::{Error, Result};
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

pub async fn read_indexed<T, F: Future<Output = Result<T>>>(
    mut progress: Option<watch::Receiver<Option<String>>>,
    path: &Path,
    mut read: impl FnMut() -> F,
    waiting: impl Fn(&T) -> bool,
    mut publish: impl FnMut(&T) -> Result<()>,
) -> Result<T> {
    tokio::time::timeout(INDEX_WAIT_LIMIT, async {
        loop {
            let next_read = tokio::time::Instant::now() + INDEX_READ_INTERVAL;
            match read().await {
                Err(Error::HistoryIndexRetry { .. }) => {}
                outcome => {
                    let value = outcome?;
                    if !waiting(&value) {
                        return Ok(value);
                    }
                    publish(&value)?;
                }
            }
            if !is_remote_path(path) && progress.is_none() {
                return Err(Error::HistoryIndexServiceStopped);
            }
            let changed = async {
                let receiver = match progress.as_mut() {
                    Some(receiver) if !is_remote_path(path) => receiver,
                    _ => return std::future::pending().await,
                };
                loop {
                    receiver.changed().await.map_err(|_| Error::HistoryIndexServiceStopped)?;
                    if receiver.borrow_and_update().as_deref().map(Path::new) == Some(path) {
                        return Ok(());
                    }
                }
            };
            tokio::select! {
                result = changed => result?,
                _ = tokio::time::sleep(INDEX_RETRY_INTERVAL) => {},
            }
            tokio::time::sleep_until(next_read).await;
            if let Some(receiver) = progress.as_mut() {
                receiver.borrow_and_update();
            }
        }
    })
    .await
    .map_err(|_| Error::HistoryIndexTimeout)?
}
