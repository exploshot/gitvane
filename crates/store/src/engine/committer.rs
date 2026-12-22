use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SendError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use redb::{Database, Durability, WriteTransaction};
use shared_errors::Error;

use super::{
    keyspace::{DurabilityClass, RecordVersion},
    metrics::EngineMetrics,
    peer_metrics::PeerEnrollment,
    published::PublishedCounter,
    table::{ENGINE_RECORDS, ENGINE_SUBJECT, commit_counter, write_commit_counter},
    write_set::WriteSet,
};
use crate::error::store_err;

const COMMITTER_THREAD: &str = "gitvane-store-committer";

pub(super) type Completion = SyncSender<Result<RecordVersion, Error>>;

pub(super) struct QueuedWrite {
    pub(super) set: WriteSet,
    pub(super) completion: Completion,
    pub(super) enqueued: Instant,
    pub(super) claim: WriteClaim,
}

#[derive(Clone, Default)]
pub(super) struct WriteClaim(Arc<AtomicBool>);

impl WriteClaim {
    fn take(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

pub struct PendingCommit {
    completion: Receiver<Result<RecordVersion, Error>>,
    claim: WriteClaim,
}

impl PendingCommit {
    pub(super) fn new(
        completion: Receiver<Result<RecordVersion, Error>>,
        claim: WriteClaim,
    ) -> Self {
        Self { completion, claim }
    }

    pub fn wait(self) -> Result<RecordVersion, Error> {
        self.completion.recv().map_err(store_err("await_commit", ENGINE_SUBJECT))?
    }

    pub fn wait_within(self, limit: Duration) -> Result<RecordVersion, Error> {
        match self.completion.recv_timeout(limit) {
            Ok(outcome) => outcome,
            Err(RecvTimeoutError::Timeout) if self.claim.take() => Err(Error::StoreBusy {
                operation: "await_commit",
                table: ENGINE_SUBJECT.to_owned(),
            }),
            Err(RecvTimeoutError::Timeout) => self.wait(),
            Err(error @ RecvTimeoutError::Disconnected) => {
                Err(store_err("await_commit", ENGINE_SUBJECT)(error))
            }
        }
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
    published: Arc<PublishedCounter>,
    limits: CommitLimits,
    metrics: Arc<EngineMetrics>,
    peers: Option<PeerEnrollment>,
) -> Result<JoinHandle<Result<(), Error>>, Error> {
    thread::Builder::new()
        .name(COMMITTER_THREAD.to_owned())
        .spawn(move || run(&database, &inbox, &published, limits, &metrics, peers.as_ref()))
        .map_err(store_err("spawn_committer", ENGINE_SUBJECT))
}

fn run(
    database: &Database,
    inbox: &Receiver<QueuedWrite>,
    published: &PublishedCounter,
    limits: CommitLimits,
    metrics: &EngineMetrics,
    peers: Option<&PeerEnrollment>,
) -> Result<(), Error> {
    let mut peer_outcome = peers.map_or(Ok(()), |enrollment| enrollment.announced.clone());
    let mut publish_outcome = Ok(());
    while let Ok(first) = inbox.recv() {
        let mut batch = collect_batch(first, inbox, limits);
        batch.iter().for_each(|_| metrics.dequeued());
        let outcome = apply_batch(database, &mut batch, metrics);
        publish_outcome = publish_outcome.and(deliver(batch, outcome, published, metrics));
        if let Some(peers) = peers.filter(|_| metrics.publish_due()) {
            peer_outcome = peer_outcome.and(peers.directory.publish(&metrics.snapshot()));
        }
    }
    publish_outcome
        .and(peer_outcome)
        .and(peers.map_or(Ok(()), |enrollment| enrollment.directory.retire()))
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
    batch: &mut Vec<QueuedWrite>,
    metrics: &EngineMetrics,
) -> Result<BatchOutcome, Error> {
    let lock_requested = Instant::now();
    let transaction = begin_immediate(database)?;
    metrics.lock_waited(lock_requested.elapsed());
    batch.retain(|write| write.claim.take());
    let outcome = {
        let mut table = transaction
            .open_table(ENGINE_RECORDS)
            .map_err(store_err("open_table", ENGINE_SUBJECT))?;
        let mut latest = commit_counter(&table)?;
        let sequence = latest.successor()?;
        let outcomes = batch
            .iter()
            .map(|write| {
                let applied = write.set.apply(&mut table, latest, sequence);
                latest = sequence;
                applied
            })
            .collect::<Result<Vec<_>, Error>>()?;
        write_commit_counter(&mut table, sequence)?;
        (sequence, outcomes)
    };
    transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))?;
    Ok(outcome)
}

fn deliver(
    batch: Vec<QueuedWrite>,
    outcome: Result<BatchOutcome, Error>,
    published: &PublishedCounter,
    metrics: &EngineMetrics,
) -> Result<(), Error> {
    match outcome {
        Ok((sequence, outcomes)) => {
            let published_outcome = published.advance(sequence);
            for (write, result) in batch.into_iter().zip(outcomes) {
                match &result {
                    Ok(()) => metrics.committed(write.enqueued.elapsed()),
                    Err(Error::StoreWriteConflict { .. }) => metrics.conflicted(),
                    Err(_) => {}
                }
                complete(&write.completion, result.map(|()| sequence));
            }
            published_outcome
        }
        Err(error) => {
            for write in batch {
                complete(&write.completion, Err(error.clone()));
            }
            Ok(())
        }
    }
}

fn complete(completion: &Completion, result: Result<RecordVersion, Error>) {
    match completion.send(result) {
        Ok(()) => {}
        Err(SendError(_abandoned_by_caller)) => {}
    }
}

#[cfg(test)]
#[path = "../../tests/unit/committer.rs"]
mod tests;
