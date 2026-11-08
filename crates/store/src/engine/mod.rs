mod committer;
mod keyspace;
mod registry;
mod snapshot;
mod table;
mod write_set;

use std::{
    path::Path,
    sync::{Arc, mpsc},
    thread::JoinHandle,
};

use redb::{ConcurrencyMode, Database, ReadableTableMetadata};
use shared_errors::Error;
use tokio::sync::watch;

#[cfg(feature = "test-support")]
pub use self::registry::{PROBE_RELAXED, PROBE_SYNCED};
pub use self::{
    committer::{CommitLimits, DEFAULT_COMMIT_LIMITS, MAX_BATCH_DELAY, PendingCommit},
    keyspace::{
        DurabilityClass, Keyspace, KeyspacePrefix, PrefixCollision, Record, RecordKey,
        RecordVersion, prefix_collisions,
    },
    registry::{COMMIT_COUNTER, REGISTERED_PREFIXES},
    snapshot::Snapshot,
    write_set::WriteSet,
};
use self::{
    committer::{QueuedWrite, begin_immediate},
    table::{ENGINE_RECORDS, ENGINE_SUBJECT, typed_record, write_commit_counter},
};
use crate::error::{store_err, store_failure};

pub struct Engine {
    database: Arc<Database>,
    queue: mpsc::Sender<QueuedWrite>,
    committer: JoinHandle<()>,
    published: watch::Receiver<RecordVersion>,
}

impl Engine {
    pub fn open(path: &Path, limits: CommitLimits) -> Result<Self, Error> {
        if let Some(collision) = prefix_collisions(REGISTERED_PREFIXES).first() {
            let detail = format!("keyspaces {} and {} overlap", collision.first, collision.second);
            return Err(store_failure("open", ENGINE_SUBJECT, &detail));
        }
        if limits.max_batch_writes == 0 || limits.max_batch_delay > MAX_BATCH_DELAY {
            return Err(store_failure("open", ENGINE_SUBJECT, "commit limits out of range"));
        }
        let database = Arc::new(
            Database::builder()
                .set_concurrency_mode(ConcurrencyMode::MultiWriter)
                .create(path)
                .map_err(store_err("open", ENGINE_SUBJECT))?,
        );
        let counter = initialise(&database)?;
        let (published_sender, published) = watch::channel(counter);
        let (queue, inbox) = mpsc::channel();
        let committer = committer::spawn(Arc::clone(&database), inbox, published_sender, limits)?;
        Ok(Self { database, queue, committer, published })
    }

    pub fn submit(&self, set: WriteSet) -> Result<PendingCommit, Error> {
        let (completion, receipt) = mpsc::sync_channel(1);
        self.queue
            .send(QueuedWrite { set, completion })
            .map_err(store_err("submit", ENGINE_SUBJECT))?;
        Ok(PendingCommit::new(receipt))
    }

    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        Snapshot::begin(&self.database)
    }

    pub fn subscribe(&self) -> watch::Receiver<RecordVersion> {
        self.published.clone()
    }

    pub fn close(self) -> Result<(), Error> {
        let Self { queue, committer, .. } = self;
        drop(queue);
        committer
            .join()
            .map_err(|_panic| store_failure("close", ENGINE_SUBJECT, "committer thread panicked"))
    }
}

fn initialise(database: &Database) -> Result<RecordVersion, Error> {
    let transaction = begin_immediate(database)?;
    let counter = {
        let mut table = transaction
            .open_table(ENGINE_RECORDS)
            .map_err(store_err("open_table", ENGINE_SUBJECT))?;
        let fresh = table.is_empty().map_err(store_err("is_empty", ENGINE_SUBJECT))?;
        match typed_record(&table, &COMMIT_COUNTER, &RecordKey::new())? {
            Some(record) => record.version,
            None if fresh => {
                write_commit_counter(&mut table, RecordVersion::ABSENT)?;
                RecordVersion::ABSENT
            }
            None => {
                return Err(store_failure(
                    "open",
                    ENGINE_SUBJECT,
                    "records without commit counter",
                ));
            }
        }
    };
    transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))?;
    Ok(counter)
}
