use std::future::Future;

use shared_errors::{Error, Result};
use shared_types::repository_insights::RepositoryActivity;
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};

use super::{RuntimeFuture, run_read_on};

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

pub fn activity_pending(activity: &RepositoryActivity) -> bool {
    matches!(
        activity,
        RepositoryActivity::Building | RepositoryActivity::Ready { is_complete: false, .. }
    )
}

pub async fn read_indexed<T, F: Future<Output = Result<T>>>(
    mut progress: Option<watch::Receiver<u64>>,
    mut read: impl FnMut() -> F,
    waiting: impl Fn(&T) -> bool,
) -> Result<T> {
    loop {
        let value = read().await?;
        if !waiting(&value) {
            return Ok(value);
        }
        progress
            .as_mut()
            .ok_or(Error::HistoryIndexCancelled)?
            .changed()
            .await
            .map_err(|_| Error::HistoryIndexCancelled)?;
    }
}
