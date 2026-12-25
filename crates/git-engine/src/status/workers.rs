use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use shared_errors::Error;

use super::STATUSES_OPERATION;

const MAX_WORKERS: usize = 8;
const ITEMS_PER_WORKER: usize = 512;
const CHECKPOINT_INTERVAL: Duration = Duration::from_millis(10);
const WORKER_FAILED: &str = "a status worker failed";

struct Failed {
    stopped_before: bool,
    error: Error,
}

pub(super) fn worker_count(items: usize) -> Result<usize, Error> {
    let available = std::thread::available_parallelism()
        .map_err(|error| Error::Git { operation: STATUSES_OPERATION, detail: error.to_string() })?;
    Ok(items.div_ceil(ITEMS_PER_WORKER).clamp(1, available.get().min(MAX_WORKERS)))
}

pub(super) fn run_workers<W: Send, T: Send>(
    workers: Vec<W>,
    cancelled: &AtomicBool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    run: impl Fn(W) -> Result<T, Error> + Sync,
) -> Result<Vec<T>, Error> {
    let run = &run;
    std::thread::scope(|scope| {
        let (running, ended) = mpsc::channel::<()>();
        let handles: Vec<_> = workers
            .into_iter()
            .map(|worker| {
                let running = running.clone();
                scope.spawn(move || {
                    let _running = running;
                    run(worker).map_err(|error| Failed {
                        stopped_before: cancelled.swap(true, Ordering::Relaxed),
                        error,
                    })
                })
            })
            .collect();
        drop(running);
        let mut stopped = Ok(());
        while matches!(ended.recv_timeout(CHECKPOINT_INTERVAL), Err(RecvTimeoutError::Timeout)) {
            if stopped.is_ok() {
                stopped = checkpoint();
                if stopped.is_err() {
                    cancelled.store(true, Ordering::Relaxed);
                }
            }
        }
        let outcomes: Vec<_> = handles
            .into_iter()
            .map(|handle| {
                handle.join().map_err(|_| Failed {
                    stopped_before: false,
                    error: Error::Git {
                        operation: STATUSES_OPERATION,
                        detail: WORKER_FAILED.to_owned(),
                    },
                })?
            })
            .collect();
        stopped?;
        let mut found = Vec::with_capacity(outcomes.len());
        let mut failures = Vec::new();
        for outcome in outcomes {
            match outcome {
                Ok(outcome) => found.push(outcome),
                Err(failed) => failures.push(failed),
            }
        }
        match failures.into_iter().min_by_key(|failed| failed.stopped_before) {
            Some(failed) => Err(failed.error),
            None => Ok(found),
        }
    })
}
