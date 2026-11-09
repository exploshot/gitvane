mod committer;
mod compaction;
mod filesystem;
mod format;
mod inspect;
mod keyspace;
mod metrics;
mod registry;
mod retention;
mod snapshot;
mod table;
mod transfer;
mod write_set;

use std::{
    path::Path,
    sync::{Arc, mpsc},
    thread::JoinHandle,
    time::Instant,
};

use redb::{ConcurrencyMode, Database, ReadableTableMetadata, StorageBackend};
use shared_errors::Error;
use tokio::sync::watch;

#[cfg(feature = "test-support")]
pub use self::registry::{PROBE_INDEX, PROBE_INDEXED_SOURCE, PROBE_RELAXED, PROBE_SYNCED};
pub use self::{
    committer::{CommitLimits, DEFAULT_COMMIT_LIMITS, MAX_BATCH_DELAY, PendingCommit},
    compaction::{EngineCompaction, compact_exclusive},
    filesystem::{
        NETWORK_FILESYSTEM_MAGICS, NETWORK_FILESYSTEM_TYPE_NAMES, network_filesystem_magic,
        network_filesystem_type_name,
    },
    format::{ENGINE_FORMAT, MIGRATION_STEPS, MigrationStep, backup_path},
    inspect::{EngineInspection, KeyspaceReport, RecordSample, VerifyFinding},
    keyspace::{
        DurabilityClass, Keyspace, KeyspaceDescriptor, KeyspacePrefix, PrefixCollision, Record,
        RecordKey, RecordVersion, prefix_collisions,
    },
    metrics::{LatencyPercentiles, METRIC_SAMPLE_WINDOW, MetricsSnapshot, PeerMetrics},
    registry::{
        AGENT_LOG, COMMIT_COUNTER, ENGINE_METRICS, FORMAT_VERSION, HISTORY_SIZE_REPORT,
        LEASE_LEDGER, PROVIDER_PROFILES, REGISTERED_PREFIXES, REPOSITORY_COMMAND_OPTIONS,
        REPOSITORY_SETTINGS,
    },
    retention::{AGENT_LOG_MAX_BYTES, AGENT_LOG_MAX_RECORDS, AgentLogTrim},
    snapshot::Snapshot,
    transfer::{EXPORT_FORMAT, EXPORT_MAGIC},
    write_set::WriteSet,
};
use self::{
    committer::{QueuedWrite, begin_immediate},
    filesystem::refuse_network_filesystem,
    format::{guard_format, migrate, open_database, refuse_newer_format, stored_format},
    metrics::EngineMetrics,
    table::{
        ENGINE_RECORDS, ENGINE_SUBJECT, typed_record, write_commit_counter, write_format_version,
    },
};
use crate::error::{store_err, store_failure};

pub struct Engine {
    database: Arc<Database>,
    queue: mpsc::Sender<QueuedWrite>,
    committer: JoinHandle<()>,
    published: watch::Receiver<RecordVersion>,
    metrics: Arc<EngineMetrics>,
}

impl Engine {
    pub fn open(path: &Path, limits: CommitLimits) -> Result<Self, Error> {
        Self::open_at(path, limits, ENGINE_FORMAT, MIGRATION_STEPS)
    }

    pub fn open_at(
        path: &Path,
        limits: CommitLimits,
        target_format: u32,
        steps: &[MigrationStep],
    ) -> Result<Self, Error> {
        validate(limits)?;
        refuse_network_filesystem(path)?;
        refuse_newer_format(path, target_format)?;
        let mut database = open_database(path, ConcurrencyMode::MultiWriter)?;
        if stored_format(&database)?.is_some_and(|stored| stored < target_format) {
            database = migrate(path, database, target_format, steps)?;
        }
        Self::start(database, limits, target_format)
    }

    pub fn open_on_backend(
        backend: impl StorageBackend,
        limits: CommitLimits,
    ) -> Result<Self, Error> {
        validate(limits)?;
        let database = Database::builder()
            .create_with_backend(backend)
            .map_err(store_err("open", ENGINE_SUBJECT))?;
        Self::start(database, limits, ENGINE_FORMAT)
    }

    pub fn import(source: &Path, destination: &Path) -> Result<(), Error> {
        transfer::import(source, destination)
    }

    pub fn export(&self, destination: &Path) -> Result<(), Error> {
        transfer::export(&self.database, destination)
    }

    fn start(database: Database, limits: CommitLimits, format: u32) -> Result<Self, Error> {
        guard_format(&database, format)?;
        let database = Arc::new(database);
        let counter = initialise(&database, format)?;
        let (published_sender, published) = watch::channel(counter);
        let (queue, inbox) = mpsc::channel();
        let metrics = Arc::new(EngineMetrics::new());
        let committer = committer::spawn(
            Arc::clone(&database),
            inbox,
            published_sender,
            limits,
            Arc::clone(&metrics),
        )?;
        Ok(Self { database, queue, committer, published, metrics })
    }

    pub fn submit(&self, set: WriteSet) -> Result<PendingCommit, Error> {
        let (completion, receipt) = mpsc::sync_channel(1);
        self.metrics.enqueued();
        self.queue.send(QueuedWrite { set, completion, enqueued: Instant::now() }).map_err(
            |error| {
                self.metrics.dequeued();
                store_err("submit", ENGINE_SUBJECT)(error)
            },
        )?;
        Ok(PendingCommit::new(receipt))
    }

    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }

    pub fn peer_metrics(&self) -> Result<Vec<PeerMetrics>, Error> {
        self.snapshot()?
            .scan_prefix(&ENGINE_METRICS, &RecordKey::new())?
            .into_iter()
            .map(|(key, record)| {
                let process_id = <[u8; size_of::<u32>()]>::try_from(key.as_bytes())
                    .map(u32::from_be_bytes)
                    .map_err(store_err("decode_metrics_key", ENGINE_METRICS.name()))?;
                Ok(PeerMetrics { process_id, metrics: record.value })
            })
            .collect()
    }

    pub fn inspect(
        &self,
        only: Option<&str>,
        sample_limit: usize,
    ) -> Result<EngineInspection, Error> {
        inspect::inspect(&self.snapshot()?, only, sample_limit)
    }

    pub fn verify(&self) -> Result<Vec<VerifyFinding>, Error> {
        inspect::verify(&self.snapshot()?)
    }

    pub fn trim_agent_log(&self) -> Result<AgentLogTrim, Error> {
        retention::trim_agent_log(self)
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

fn validate(limits: CommitLimits) -> Result<(), Error> {
    if let Some(collision) = prefix_collisions(REGISTERED_PREFIXES).first() {
        let detail = format!("keyspaces {} and {} overlap", collision.first, collision.second);
        return Err(store_failure("open", ENGINE_SUBJECT, &detail));
    }
    if limits.max_batch_writes == 0 || limits.max_batch_delay > MAX_BATCH_DELAY {
        return Err(store_failure("open", ENGINE_SUBJECT, "commit limits out of range"));
    }
    Ok(())
}

fn initialise(database: &Database, format: u32) -> Result<RecordVersion, Error> {
    let transaction = begin_immediate(database)?;
    let counter = {
        let mut table = transaction
            .open_table(ENGINE_RECORDS)
            .map_err(store_err("open_table", ENGINE_SUBJECT))?;
        let fresh = table.is_empty().map_err(store_err("is_empty", ENGINE_SUBJECT))?;
        match typed_record(&table, &COMMIT_COUNTER, &RecordKey::new())? {
            Some(record) => {
                typed_record(&table, &FORMAT_VERSION, &RecordKey::new())?.ok_or_else(|| {
                    store_failure("open", ENGINE_SUBJECT, "records without format version")
                })?;
                record.version
            }
            None if fresh => {
                write_commit_counter(&mut table, RecordVersion::ABSENT)?;
                write_format_version(&mut table, format)?;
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
