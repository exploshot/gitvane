mod committer;
mod filesystem;
mod format;
mod keyspace;
mod registry;
mod snapshot;
mod table;
mod transfer;
mod write_set;

use std::{
    path::Path,
    sync::{Arc, mpsc},
    thread::JoinHandle,
};

use redb::{ConcurrencyMode, Database, ReadableTableMetadata, StorageBackend};
use shared_errors::Error;
use tokio::sync::watch;

#[cfg(feature = "test-support")]
pub use self::registry::{PROBE_RELAXED, PROBE_SYNCED};
pub use self::{
    committer::{CommitLimits, DEFAULT_COMMIT_LIMITS, MAX_BATCH_DELAY, PendingCommit},
    filesystem::{
        NETWORK_FILESYSTEM_MAGICS, NETWORK_FILESYSTEM_TYPE_NAMES, network_filesystem_magic,
        network_filesystem_type_name,
    },
    format::{ENGINE_FORMAT, MIGRATION_STEPS, MigrationStep, backup_path},
    keyspace::{
        DurabilityClass, Keyspace, KeyspacePrefix, PrefixCollision, Record, RecordKey,
        RecordVersion, prefix_collisions,
    },
    registry::{
        AGENT_EGRESS_HOST_APPROVALS, COMMIT_COUNTER, FLOW_DEFINITIONS, FLOW_EXECUTION_RUNS,
        FLOW_EXECUTIONS, FLOW_EXECUTIONS_BY_FLOW, FLOW_EXECUTIONS_BY_MULTIPLAN_PR,
        FLOW_RUNNING_EXECUTIONS, FLOW_SIMULATIONS, FLOW_VERSIONS, FORMAT_VERSION,
        MCP_APPROVAL_BOUNDARIES, MCP_APPROVAL_POLICY_DIGESTS, MCP_APPROVAL_SCOPE,
        MCP_SERVER_ACTIVATIONS, MCP_TOOL_APPROVALS, MULTIPLAN_ENTITY_OWNERS,
        MULTIPLAN_REPOSITORY_PRS, MULTIPLANS, PR_INBOX_LAST_USED_FILTER, PREVIEW_CAPACITY_GUARD,
        PREVIEW_MAPPINGS, PREVIEW_SESSIONS, PREVIEW_SETTINGS, PREVIEW_VM_OWNERSHIP,
        PROVIDER_PROFILE_GENERATION, PROVIDER_PROFILES, REGISTERED_PREFIXES,
        REPOSITORY_COMMAND_OPTIONS, REPOSITORY_SETTINGS, REVIEW_MARK_HEADS, REVIEW_MARKS,
        SAVED_PR_INBOX_FILTER_GENERATION, SAVED_PR_INBOX_FILTERS, STACK_BRANCH_OWNERS,
        STACK_DROPPED_CHANGE_SEQUENCE, STACK_DROPPED_CHANGES, STACK_GROUP_IMPORTS,
        STACK_IDENTITIES, STACK_OPERATION_GATES, STACK_OPERATION_RESTORE_EDGES, STACK_OPERATIONS,
        STACK_RECORDED_RESOLUTIONS, STACK_RECORDS, STACK_REVISIONS,
    },
    snapshot::Snapshot,
    transfer::{EXPORT_FORMAT, EXPORT_MAGIC},
    write_set::WriteSet,
};
use self::{
    committer::{QueuedWrite, begin_immediate},
    filesystem::refuse_network_filesystem,
    format::{guard_format, migrate, open_database, refuse_newer_format, stored_format},
    table::{
        ENGINE_RECORDS, ENGINE_SUBJECT, typed_record, write_commit_counter, write_format_version,
    },
};
use crate::error::{store_err, store_failure};

const OPTIMISTIC_ATTEMPTS: usize = 32;

pub struct Engine {
    database: Arc<Database>,
    queue: mpsc::Sender<QueuedWrite>,
    committer: JoinHandle<()>,
    published: watch::Receiver<RecordVersion>,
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

    pub fn commit_optimistic<T>(
        &self,
        mut stage: impl FnMut(&Snapshot) -> Result<(WriteSet, T), Error>,
    ) -> Result<T, Error> {
        let mut remaining = OPTIMISTIC_ATTEMPTS;
        loop {
            let (writes, staged) = stage(&self.snapshot()?)?;
            if writes.is_empty() {
                return Ok(staged);
            }
            match self.submit(writes)?.wait() {
                Ok(_) => return Ok(staged),
                Err(Error::StoreWriteConflict { .. }) if remaining > 1 => remaining -= 1,
                Err(error) => return Err(error),
            }
        }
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
