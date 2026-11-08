use std::{
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, SendError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use redb::{Database, Durability, WriteTransaction};
use shared_errors::Error;
use tokio::sync::watch;

use super::{
    keyspace::{DurabilityClass, RecordVersion},
    metrics::EngineMetrics,
    table::{
        ENGINE_RECORDS, ENGINE_SUBJECT, commit_counter, remove_metrics, write_commit_counter,
        write_metrics,
    },
    write_set::WriteSet,
};
use crate::error::store_err;

const COMMITTER_THREAD: &str = "gitvane-store-committer";

pub(super) type Completion = SyncSender<Result<RecordVersion, Error>>;

pub(super) struct QueuedWrite {
    pub(super) set: WriteSet,
    pub(super) completion: Completion,
    pub(super) enqueued: Instant,
}

pub struct PendingCommit {
    completion: Receiver<Result<RecordVersion, Error>>,
}

impl PendingCommit {
    pub(super) fn new(completion: Receiver<Result<RecordVersion, Error>>) -> Self {
        Self { completion }
    }

    pub fn wait(self) -> Result<RecordVersion, Error> {
        self.completion.recv().map_err(store_err("await_commit", ENGINE_SUBJECT))?
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitLimits {
    pub max_batch_writes: usize,
    pub max_batch_delay: Duration,
}

pub const DEFAULT_COMMIT_LIMITS: CommitLimits =
    CommitLimits { max_batch_writes: 256, max_batch_delay: Duration::from_millis(2) };

pub const MAX_BATCH_DELAY: Duration = Duration::from_secs(10);

type BatchOutcome = (RecordVersion, Vec<Result<(), Error>>);

pub(super) fn spawn(
    database: Arc<Database>,
    inbox: Receiver<QueuedWrite>,
    published: watch::Sender<RecordVersion>,
    limits: CommitLimits,
    metrics: Arc<EngineMetrics>,
) -> Result<JoinHandle<()>, Error> {
    thread::Builder::new()
        .name(COMMITTER_THREAD.to_owned())
        .spawn(move || run(&database, &inbox, &published, limits, &metrics))
        .map_err(store_err("spawn_committer", ENGINE_SUBJECT))
}

fn run(
    database: &Database,
    inbox: &Receiver<QueuedWrite>,
    published: &watch::Sender<RecordVersion>,
    limits: CommitLimits,
    metrics: &EngineMetrics,
) {
    while let Ok(first) = inbox.recv() {
        let batch = collect_batch(first, inbox, limits);
        batch.iter().for_each(|_| metrics.dequeued());
        let outcome = apply_batch(database, &batch, metrics);
        deliver(batch, outcome, published, metrics);
    }
    match retire_metrics(database) {
        Ok(()) => {}
        Err(_stale_record_remains) => {}
    }
}

fn retire_metrics(database: &Database) -> Result<(), Error> {
    let transaction = begin_immediate(database)?;
    {
        let mut table = transaction
            .open_table(ENGINE_RECORDS)
            .map_err(store_err("open_table", ENGINE_SUBJECT))?;
        remove_metrics(&mut table)?;
    }
    transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))
}

fn collect_batch(
    first: QueuedWrite,
    inbox: &Receiver<QueuedWrite>,
    limits: CommitLimits,
) -> Vec<QueuedWrite> {
    let deadline = Instant::now() + limits.max_batch_delay;
    let mut batch = vec![first];
    while batch.len() < limits.max_batch_writes {
        let linger = match batch_durability(&batch) {
            DurabilityClass::Synced => Duration::ZERO,
            DurabilityClass::Relaxed => deadline.saturating_duration_since(Instant::now()),
        };
        match inbox.recv_timeout(linger) {
            Ok(next) => batch.push(next),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
    batch
}

fn batch_durability(batch: &[QueuedWrite]) -> DurabilityClass {
    batch.iter().map(|write| write.set.durability()).fold(DurabilityClass::Relaxed, Ord::max)
}

pub(super) fn begin_immediate(database: &Database) -> Result<WriteTransaction, Error> {
    let mut transaction =
        database.begin_write().map_err(store_err("begin_write", ENGINE_SUBJECT))?;
    transaction
        .set_durability(Durability::Immediate)
        .map_err(store_err("set_durability", ENGINE_SUBJECT))?;
    Ok(transaction)
}

fn apply_batch(
    database: &Database,
    batch: &[QueuedWrite],
    metrics: &EngineMetrics,
) -> Result<BatchOutcome, Error> {
    let lock_requested = Instant::now();
    let transaction = begin_immediate(database)?;
    metrics.lock_waited(lock_requested.elapsed());
    let outcome = {
        let mut table = transaction
            .open_table(ENGINE_RECORDS)
            .map_err(store_err("open_table", ENGINE_SUBJECT))?;
        let sequence = commit_counter(&table)?.successor()?;
        let outcomes = batch
            .iter()
            .map(|write| write.set.apply(&mut table, sequence))
            .collect::<Result<Vec<_>, Error>>()?;
        write_commit_counter(&mut table, sequence)?;
        if metrics.publish_due() {
            write_metrics(&mut table, &metrics.snapshot(), sequence)?;
        }
        (sequence, outcomes)
    };
    transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))?;
    Ok(outcome)
}

fn deliver(
    batch: Vec<QueuedWrite>,
    outcome: Result<BatchOutcome, Error>,
    published: &watch::Sender<RecordVersion>,
    metrics: &EngineMetrics,
) {
    match outcome {
        Ok((sequence, outcomes)) => {
            published.send_replace(sequence);
            for (write, result) in batch.into_iter().zip(outcomes) {
                match &result {
                    Ok(()) => metrics.committed(write.enqueued.elapsed()),
                    Err(Error::StoreWriteConflict { .. }) => metrics.conflicted(),
                    Err(_) => {}
                }
                complete(&write.completion, result.map(|()| sequence));
            }
        }
        Err(error) => {
            for write in batch {
                complete(&write.completion, Err(error.clone()));
            }
        }
    }
}

fn complete(completion: &Completion, result: Result<RecordVersion, Error>) {
    match completion.send(result) {
        Ok(()) => {}
        Err(SendError(_abandoned_by_caller)) => {}
    }
}
