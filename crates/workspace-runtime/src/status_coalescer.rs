use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use shared_errors::{Error, Result};
use shared_types::RepositoryStatus;

const COALESCER_OPERATION: &str = "status_coalescer";
const COALESCER_POISONED: &str = "status coalescer lock poisoned";
const STATUS_TASK_FAILED: &str = "status read task failed";

type Flight = Shared<BoxFuture<'static, Result<RepositoryStatus>>>;
type Flights = Arc<Mutex<HashMap<PathBuf, Flight>>>;

#[derive(Default)]
pub struct StatusCoalescer {
    flights: Flights,
}

fn locked(
    flights: &Mutex<HashMap<PathBuf, Flight>>,
) -> Result<MutexGuard<'_, HashMap<PathBuf, Flight>>> {
    flights.lock().map_err(|_| Error::Git {
        operation: COALESCER_OPERATION,
        detail: COALESCER_POISONED.to_owned(),
    })
}

impl StatusCoalescer {
    pub async fn join<Read, Reading>(&self, path: PathBuf, read: Read) -> Result<RepositoryStatus>
    where
        Read: FnOnce() -> Reading,
        Reading: Future<Output = Result<RepositoryStatus>> + Send + 'static,
    {
        let flight = {
            let mut flights = locked(&self.flights)?;
            match flights.get(&path) {
                Some(flight) => flight.clone(),
                None => {
                    let released = Arc::clone(&self.flights);
                    let key = path.clone();
                    let reading = read();
                    let task = tokio::spawn(async move {
                        let result = reading.await;
                        if let Ok(mut flights) = locked(&released) {
                            flights.remove(&key);
                        }
                        result
                    });
                    let flight = async move {
                        task.await.map_err(|error| Error::Ipc {
                            detail: format!("{STATUS_TASK_FAILED}: {error}"),
                        })?
                    }
                    .boxed()
                    .shared();
                    flights.insert(path, flight.clone());
                    flight
                }
            }
        };
        flight.await
    }

    pub fn forget(&self) -> Result<()> {
        locked(&self.flights)?.clear();
        Ok(())
    }
}
