use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use shared_errors::{Error, Result};
use shared_types::RepositoryStatus;

const COALESCER_OPERATION: &str = "status_coalescer";
const COALESCER_POISONED: &str = "status coalescer lock poisoned";
const CHAIN_WAIT_DEADLINE: Duration = Duration::from_secs(60);
const STATUS_TASK_FAILED: &str = "status read task failed";

type Flight = Shared<BoxFuture<'static, Result<RepositoryStatus>>>;

struct FollowUp {
    id: u64,
    flight: Flight,
}

struct Entry {
    id: u64,
    current: Flight,
    next: Option<FollowUp>,
}

#[derive(Default)]
struct Inner {
    entries: Mutex<HashMap<PathBuf, Entry>>,
    ids: AtomicU64,
}

impl Inner {
    fn locked(&self) -> Result<MutexGuard<'_, HashMap<PathBuf, Entry>>> {
        self.entries.lock().map_err(|_| Error::Git {
            operation: COALESCER_OPERATION,
            detail: COALESCER_POISONED.to_owned(),
        })
    }

    fn next_id(&self) -> u64 {
        self.ids.fetch_add(1, Ordering::Relaxed)
    }

    fn finish(&self, path: &Path, id: u64) -> Result<()> {
        let mut entries = self.locked()?;
        let Some(entry) = entries.get_mut(path) else {
            return Ok(());
        };
        if entry.id != id {
            return Ok(());
        }
        match entry.next.take() {
            Some(follow_up) => {
                entry.id = follow_up.id;
                entry.current = follow_up.flight;
            }
            None => {
                entries.remove(path);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct StatusCoalescer {
    inner: Arc<Inner>,
}

fn launch<Read, Reading>(
    inner: &Arc<Inner>,
    path: PathBuf,
    id: u64,
    after: Option<Flight>,
    read: Read,
) -> Flight
where
    Read: FnOnce() -> Reading + Send + 'static,
    Reading: Future<Output = Result<RepositoryStatus>> + Send + 'static,
{
    let inner = Arc::clone(inner);
    let task = tokio::spawn(async move {
        if let Some(previous) = after {
            tokio::time::timeout(CHAIN_WAIT_DEADLINE, previous).await.ok();
        }
        let result = read().await;
        inner.finish(&path, id)?;
        result
    });
    async move {
        task.await
            .map_err(|error| Error::Ipc { detail: format!("{STATUS_TASK_FAILED}: {error}") })?
    }
    .boxed()
    .shared()
}

impl StatusCoalescer {
    pub async fn join<Read, Reading>(&self, path: PathBuf, read: Read) -> Result<RepositoryStatus>
    where
        Read: FnOnce() -> Reading + Send + 'static,
        Reading: Future<Output = Result<RepositoryStatus>> + Send + 'static,
    {
        let flight = {
            let mut entries = self.inner.locked()?;
            let id = self.inner.next_id();
            match entries.get_mut(&path) {
                Some(entry) => match &entry.next {
                    Some(follow_up) => follow_up.flight.clone(),
                    None => {
                        let flight =
                            launch(&self.inner, path, id, Some(entry.current.clone()), read);
                        entry.next = Some(FollowUp { id, flight: flight.clone() });
                        flight
                    }
                },
                None => {
                    let flight = launch(&self.inner, path.clone(), id, None, read);
                    entries.insert(path, Entry { id, current: flight.clone(), next: None });
                    flight
                }
            }
        };
        flight.await
    }

    pub async fn join_in_flight<Read, Reading>(
        &self,
        path: PathBuf,
        read: Read,
    ) -> Result<RepositoryStatus>
    where
        Read: FnOnce() -> Reading + Send + 'static,
        Reading: Future<Output = Result<RepositoryStatus>> + Send + 'static,
    {
        let running = {
            let entries = self.inner.locked()?;
            entries.get(&path).map(|entry| match &entry.next {
                Some(follow_up) => follow_up.flight.clone(),
                None => entry.current.clone(),
            })
        };
        match running {
            Some(flight) => flight.await,
            None => self.join(path, read).await,
        }
    }

    pub fn forget(&self) -> Result<()> {
        self.inner.locked()?.clear();
        Ok(())
    }
}
