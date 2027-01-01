mod agent_records_migration;
mod agent_run_choice_migration;
mod automatic_fetch_choice_migration;
mod automatic_review_migration;
mod bus_thread_index_migration;
mod committer;
mod compaction;
mod confirmed_lfs_addresses_migration;
mod confirmed_lore_hosts_migration;
mod dependency_inventory_migration;
mod dependency_policy_migration;
mod flow_execution_runs_migration;
mod foreign_commits;
mod format;
mod inspect;
mod issue_cache_migration;
mod jira_progress_window_migration;
mod keyspace;
mod late_review_delivery_migration;
mod mcp_approval_time_migration;
mod metrics;
mod multiplan_goal_migration;
mod peer_metrics;
mod preview_place_migration;
mod preview_setup_migration;
mod published;
mod pull_request_conflict_attempts_migration;
mod pull_request_refresh_facts_migration;
mod pull_request_snapshot_body_bytes_migration;
mod pull_request_snapshot_checks_migration;
mod pull_request_snapshot_manifest_migration;
mod read_set;
mod registry;
mod repository_settings_migration;
mod resilient;
mod retention;
mod shared;
mod snapshot;
mod table;
mod team_trusted_devices_migration;
mod transfer;
mod write_set;

use std::{
    path::Path,
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use redb::{ConcurrencyMode, Database, ReadableTableMetadata, StorageError, TransactionError};
use shared_errors::Error;
use tokio::sync::watch;

pub(crate) use self::format::format_marker_path;
pub(crate) use self::registry::{ISSUE_MARKS, JIRA_PROGRESS, JIRA_QUEUE, REGISTRY_RELEASES};
pub(crate) use self::resilient::ResilientEngine;
pub(crate) use self::shared::open_shared;
pub use self::{
    committer::{CommitLimits, DEFAULT_COMMIT_LIMITS, MAX_BATCH_DELAY, PendingCommit},
    compaction::{EngineCompaction, compact_exclusive},
    format::{
        ENGINE_FORMAT, FileFormat, MigrationBackup, MigrationStep, backup_path,
        backup_staging_path, stored_engine_format,
    },
    inspect::{EngineInspection, KeyspaceReport, RecordSample, VerifyFinding},
    keyspace::{
        DurabilityClass, Keyspace, KeyspaceDescriptor, KeyspacePrefix, MAX_RECORD_BYTES,
        PrefixCollision, Record, RecordKey, RecordVersion, prefix_collisions,
    },
    metrics::{LatencyPercentiles, METRIC_SAMPLE_WINDOW, MetricsSnapshot, PeerMetrics},
    peer_metrics::PeerDirectory,
    registry::{
        ADVISORY_PACKAGES, ADVISORY_POINTER, ADVISORY_PROVENANCE, ADVISORY_REJECTED,
        AGENT_ARTIFACTS, AGENT_ARTIFACTS_BY_RUN, AGENT_EGRESS_ALLOWED,
        AGENT_EGRESS_ALLOWED_OVERFLOW, AGENT_EGRESS_DENIAL_OVERFLOW, AGENT_EGRESS_DENIALS,
        AGENT_EGRESS_HOST_APPROVALS, AGENT_LOG, AGENT_RUN_CHOICES, AGENT_RUN_COMMITS,
        AGENT_RUN_DELIVERIES, AGENT_RUN_EVENT_CLOCK, AGENT_RUN_FORK_CONFIRMATIONS,
        AGENT_RUN_INBOX_WAKES, AGENT_RUN_INJECTED_CREDENTIALS, AGENT_RUN_PROCESS_IDENTITY,
        AGENT_RUN_PROVENANCE, AGENT_RUN_SPENDING, AGENT_RUN_STEPS, AGENT_RUN_STEPS_BY_RUN,
        AGENT_RUN_UNREAD_OUTPUT, AGENT_RUN_USAGE, AGENT_RUN_USER_LAYERS, AGENT_RUNS,
        AGENT_RUNS_BY_GROUP, AGENT_RUNS_BY_SESSION, AGENT_TOOL_CALLS, AI_HELP_CONSENT,
        AI_HELP_PAID_USE, AI_HELP_SETTINGS, APP_SETTINGS, AUTHORIZED_REPOSITORIES,
        AUTOMATIC_FETCH_CHOICES, AUTOMATIC_REVIEW_DEFAULTS, AUTOMATIC_REVIEW_REPOSITORIES,
        AUTOMATIC_REVIEWS, BRANCH_REVIEW_ROOTS, BUS_CLOCK_STATE, BUS_DELIVERIES,
        BUS_DELIVERIES_BY_LEASE_EXPIRY, BUS_DELIVERIES_BY_MESSAGE,
        BUS_DELIVERIES_BY_RECIPIENT_STATE, BUS_GRANTS, BUS_GRANTS_BY_RECIPIENT, BUS_MAILBOXES,
        BUS_MESSAGES, BUS_MESSAGES_BY_ID, BUS_MESSAGES_BY_IDEMPOTENCY, BUS_MESSAGES_BY_PARENT,
        BUS_MESSAGES_BY_SENT_AT, BUS_MESSAGES_BY_THREAD, BUS_PRINCIPALS, BUS_PRINCIPALS_BY_RUN,
        BUS_PRINCIPALS_BY_SESSION, BUS_RETENTION_CURSOR, BUS_THREADS, CODE_EMBEDDING_MODELS,
        CODE_EMBEDDINGS, CODE_INDEX_FILES, CODE_INDEX_MANIFESTS, CODE_INDEX_POSTINGS,
        CODE_INDEX_SEGMENTS, CODE_INDEX_SHARING, CODE_INDEX_USES, CODE_MEANING_CHOICE,
        COMMIT_COUNTER, COMMIT_DRAFTS, COMPANION_ACTIONS, COMPANION_DEVICES,
        CONDITIONAL_REQUEST_VALIDATORS, CONFIRMED_LFS_ADDRESSES, CONFIRMED_LORE_HOSTS,
        CONFLICT_AGENT_DRAFT_BY_OPERATION, CONFLICT_AGENT_DRAFTS, CONFLICT_CHOICES,
        DEPENDENCY_INVENTORY, DEPENDENCY_POLICIES, DRAFT_COMMENT_OWNERS, DRAFT_COMMENTS,
        DURABLE_ACCOUNT_REGISTRY, EXPLAIN_ANSWER_LAST_USE, EXPLAIN_ANSWER_USES, EXPLAIN_ANSWERS,
        FIT_SUGGESTIONS, FLOW_DEFINITIONS, FLOW_EXECUTION_RUNS, FLOW_EXECUTIONS,
        FLOW_EXECUTIONS_BY_FLOW, FLOW_EXECUTIONS_BY_MULTIPLAN_PR, FLOW_RUNNING_EXECUTIONS,
        FLOW_SIMULATIONS, FLOW_VERSIONS, FORMAT_VERSION, HISTORY_SIZE_REPORT, LEASE_LEDGER,
        LEDGER_ARCHIVED_MARKS, LEDGER_HIGH_WATER, LEDGER_MARKS, LOCAL_AGENT_REPORTS_BY_SCOPE,
        LOCAL_AGENT_REVIEW_REPORTS, LOCAL_AGENT_SUGGESTION_RUNS, LOCAL_CHECK_DEFINITIONS,
        LOCAL_CHECK_RUNS, LOCAL_TASK_LAUNCH_PROFILE, MCP_APPROVAL_BOUNDARIES,
        MCP_APPROVAL_POLICY_DIGESTS, MCP_APPROVAL_SCOPE, MCP_SERVER_ACTIVATIONS,
        MCP_TOOL_APPROVALS, MICROVM_RESIDUE, MICROVM_SESSIONS, MICROVM_SESSIONS_BY_RUN,
        MODEL_ACCOUNT_POOL_STATE, MODEL_POOL_BINDINGS, MODEL_POOL_BINDINGS_BY_ACCOUNT,
        MODEL_POOL_BINDINGS_BY_RELEASE, MODEL_POOL_CAPACITY_SAMPLES, MULTIPLAN_ENTITY_OWNERS,
        MULTIPLAN_PR_HEADS, MULTIPLAN_REPOSITORY_PRS, MULTIPLAN_REVISIONS, MULTIPLANS,
        OUTBOX_OPERATIONS, OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY, PINNED_REPOSITORIES,
        POOL_HISTORY_RETENTION, PR_INBOX_LAST_USED_FILTER, PREVIEW_CAPACITY_GUARD,
        PREVIEW_MAPPINGS, PREVIEW_PLACES, PREVIEW_SESSIONS, PREVIEW_SETTINGS, PREVIEW_SETUPS,
        PREVIEW_VM_OWNERSHIP, PROVIDER_ACCOUNT_TEAM_REFRESHES, PROVIDER_ACCOUNT_TEAMS,
        PROVIDER_ACCOUNTS, PROVIDER_ACCOUNTS_BY_HOST, PROVIDER_ACCOUNTS_BY_NATURAL_KEY,
        PROVIDER_PROFILE_GENERATION, PROVIDER_PROFILES, PROVIDER_REPOSITORIES,
        PROVIDER_REPOSITORIES_BY_FULL_PATH, PROVIDER_REPOSITORIES_BY_REMOTE_ID,
        PULL_REQUEST_CACHE_REVISIONS, PULL_REQUEST_DEFER_LAST_MINUTES, PULL_REQUEST_DEFERRALS,
        PULL_REQUEST_INBOX_ENTRIES, PULL_REQUEST_INBOX_STATES, PULL_REQUEST_ISSUE_LINKS,
        PULL_REQUEST_REFRESH_FACTS, PULL_REQUEST_REVIEWERS, PULL_REQUEST_SNAPSHOT_BODY_BYTES,
        PULL_REQUEST_SNAPSHOT_CHECKS, PULL_REQUEST_SNAPSHOT_COMMENTS,
        PULL_REQUEST_SNAPSHOT_COMMITS, PULL_REQUEST_SNAPSHOT_FILES,
        PULL_REQUEST_SNAPSHOT_MANIFESTS, PULL_REQUEST_SYNC_STATES, PULL_REQUESTS,
        PULL_REQUESTS_BY_REMOTE_ID, PULL_REQUESTS_BY_REPOSITORY, RECENT_REPOSITORIES,
        REGISTERED_PREFIXES, REMOTE_DEPLOYMENT_CONSENT, REPOSITORIES, REPOSITORY_BY_GIT_DIR,
        REPOSITORY_COMMAND_OPTIONS, REPOSITORY_CONFIGURATION, REPOSITORY_PROVIDER_LINKS,
        REPOSITORY_PROVIDER_LINKS_BY_LOCAL, REPOSITORY_PROVIDER_LINKS_BY_PROVIDER,
        REPOSITORY_SETTINGS, REVIEW_ANALYSES, REVIEW_ANALYSIS_CHUNKS, REVIEW_ANALYSIS_FILE_INDEX,
        REVIEW_ANALYSIS_NODE_EXPANSIONS, REVIEW_ANALYSIS_SECTIONS, REVIEW_ANALYSIS_SETTINGS,
        REVIEW_ANALYSIS_TEAMMATES, REVIEW_COMPARISONS, REVIEW_DRAFTS,
        REVIEW_DRAFTS_BY_PULL_REQUEST, REVIEW_MARK_HEADS, REVIEW_MARKS, REVIEW_PUBLICATION_STATES,
        SAVED_PR_INBOX_FILTER_GENERATION, SAVED_PR_INBOX_FILTERS, SAVED_PR_VIEW_PRESET_SEEDS,
        SAVED_PR_VIEWS, STACK_BRANCH_OWNERS, STACK_DROPPED_CHANGE_SEQUENCE, STACK_DROPPED_CHANGES,
        STACK_GROUP_IMPORTS, STACK_IDENTITIES, STACK_LANDINGS, STACK_OPERATION_GATES,
        STACK_OPERATION_RESTORE_EDGES, STACK_OPERATIONS, STACK_PLAN_DRAFTS, STACK_PLAN_TITLES,
        STACK_RECORDED_RESOLUTIONS, STACK_RECORDS, STACK_REVISIONS, TEAM_CHANGE_LOG,
        TEAM_DOCUMENT_BINDINGS, TEAM_DOCUMENT_CONTESTS, TEAM_DOCUMENT_GENERATIONS,
        TEAM_DOCUMENT_PEERS, TEAM_DOCUMENTS, TEAM_PEER_ADDRESSES, TEAM_REPOSITORY_IDS,
        TEAM_SPACE_DOCUMENTS, TEAM_SPACE_ENTRIES, TEAM_SPACE_LINKS, TEAM_SPACES,
        TEAM_TRUSTED_DEVICES, TRACKER_BINDINGS, TRACKER_CONNECTIONS, WORKSPACE_SESSION,
        WORKTREE_VIEW_STATE, WORKTREES, WORKTREES_BY_REPOSITORY,
    },
    retention::{AGENT_LOG_MAX_BYTES, AGENT_LOG_MAX_RECORDS, AgentLogTrim},
    snapshot::Snapshot,
    transfer::{EXPORT_FORMAT, EXPORT_MAGIC},
    write_set::WriteSet,
};
use self::{
    committer::{QueuedWrite, WriteClaim, begin_immediate},
    foreign_commits::ForeignCommitWatch,
    format::{
        MIGRATION_STEPS, migrate, open_database, record_format_marker, refuse_network_filesystem,
        refuse_newer_format, relabel, stored_format,
    },
    metrics::EngineMetrics,
    published::PublishedCounter,
    table::{
        ENGINE_RECORDS, ENGINE_SUBJECT, typed_record, write_commit_counter, write_format_version,
    },
};
use crate::error::{store_err, store_failure};

const OPTIMISTIC_ATTEMPTS: u32 = 32;
const OPTIMISTIC_PAUSE: Duration = Duration::from_millis(1);

pub struct Engine {
    database: Arc<Database>,
    queue: Option<mpsc::Sender<QueuedWrite>>,
    committer: Option<JoinHandle<Result<(), Error>>>,
    published: watch::Receiver<RecordVersion>,
    metrics: Arc<EngineMetrics>,
    peers: Option<PeerDirectory>,
    foreign_commits: Option<ForeignCommitWatch>,
}

impl Engine {
    pub fn open(path: &Path, limits: CommitLimits) -> Result<Self, Error> {
        Self::open_in_format(path, limits, FileFormat::exact(ENGINE_FORMAT))
    }

    pub(crate) fn open_in_format(
        path: &Path,
        limits: CommitLimits,
        format: FileFormat,
    ) -> Result<Self, Error> {
        Self::open_with(path, limits, format, MIGRATION_STEPS, MigrationBackup::Retain)
    }

    pub fn open_rebuildable(path: &Path, limits: CommitLimits) -> Result<Self, Error> {
        let format = FileFormat::exact(ENGINE_FORMAT);
        Self::open_with(path, limits, format, MIGRATION_STEPS, MigrationBackup::Skip)
    }

    pub fn open_on_backend(
        backend: impl redb::StorageBackend,
        limits: CommitLimits,
    ) -> Result<Self, Error> {
        validate(limits)?;
        let database = Database::builder()
            .create_with_backend(backend)
            .map_err(store_err("open", ENGINE_SUBJECT))?;
        Self::start(database, limits, ENGINE_FORMAT, None)
    }

    pub(crate) fn is_damaged(&self) -> bool {
        matches!(
            self.database.try_begin_write(),
            Err(TransactionError::Storage(StorageError::PreviousIo | StorageError::Corrupted(_)))
        )
    }

    fn open_with(
        path: &Path,
        limits: CommitLimits,
        format: FileFormat,
        steps: &[MigrationStep],
        backup: MigrationBackup,
    ) -> Result<Self, Error> {
        validate(limits)?;
        refuse_network_filesystem(path)?;
        refuse_newer_format(path, format)?;
        let mut database = open_database(path, ConcurrencyMode::MultiWriter)?;
        transfer::sweep_staging(&backup_staging_path(path))?;
        match stored_format(&database)? {
            Some(stored) if stored < format.number => {
                database = migrate(path, database, format.number, steps, backup)?;
            }
            Some(stored) if stored > format.number && stored <= format.same_layout_through => {
                relabel(&database, format)?;
            }
            Some(_) | None => {}
        }
        let engine = Self::start(database, limits, format.number, Some(path))?;
        record_format_marker(path, format.number)?;
        Ok(engine)
    }

    pub fn import(source: &Path, destination: &Path) -> Result<(), Error> {
        transfer::import(source, destination)
    }

    pub fn copy_to(&self, destination: &Path) -> Result<(), Error> {
        let staging = backup_staging_path(destination);
        transfer::sweep_staging(&staging)?;
        transfer::backup(&self.database, &staging, destination)
    }

    pub fn export(&self, destination: &Path) -> Result<(), Error> {
        transfer::export(&self.database, destination)
    }

    fn start(
        database: Database,
        limits: CommitLimits,
        format: u32,
        path: Option<&Path>,
    ) -> Result<Self, Error> {
        let peers = path.map(PeerDirectory::beside);
        let counter = initialise(&database, format)?;
        let metrics = Arc::new(EngineMetrics::new());
        let enrollment = peers.as_ref().map(|peers| peers.enroll(&metrics.snapshot()));
        let database = Arc::new(database);
        let (published_sender, published) = watch::channel(counter);
        let published_sender = Arc::new(PublishedCounter::new(published_sender));
        let foreign_commits = path
            .map(|path| {
                ForeignCommitWatch::start(
                    path,
                    Arc::clone(&database),
                    Arc::clone(&published_sender),
                )
            })
            .transpose()?;
        let (queue, inbox) = mpsc::channel();
        let committer = committer::spawn(
            Arc::clone(&database),
            inbox,
            Arc::clone(&published_sender),
            limits,
            Arc::clone(&metrics),
            enrollment,
        )?;
        Ok(Self {
            database,
            queue: Some(queue),
            committer: Some(committer),
            published,
            metrics,
            peers,
            foreign_commits,
        })
    }

    pub fn submit(&self, set: WriteSet) -> Result<PendingCommit, Error> {
        let (completion, receipt) = mpsc::sync_channel(1);
        let queue = self
            .queue
            .as_ref()
            .ok_or_else(|| store_failure("submit", ENGINE_SUBJECT, "engine closed"))?;
        self.metrics.enqueued();
        let claim = WriteClaim::default();
        queue
            .send(QueuedWrite { set, completion, enqueued: Instant::now(), claim: claim.clone() })
            .map_err(|error| {
                self.metrics.dequeued();
                store_err("submit", ENGINE_SUBJECT)(error)
            })?;
        Ok(PendingCommit::new(receipt, claim))
    }

    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }

    pub fn peer_metrics(&self) -> Result<Vec<PeerMetrics>, Error> {
        self.peers.as_ref().map_or_else(|| Ok(Vec::new()), PeerDirectory::read)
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

    pub(crate) fn update<T>(
        &self,
        mut stage: impl FnMut(&Snapshot, &mut WriteSet) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let value = stage(snapshot, &mut writes)?;
            Ok((writes, value))
        })
    }

    pub fn commit_optimistic<T>(
        &self,
        mut stage: impl FnMut(&Snapshot) -> Result<(WriteSet, T), Error>,
    ) -> Result<T, Error> {
        let mut attempt = 1;
        loop {
            let snapshot = self.snapshot()?;
            let (writes, staged) = stage(&snapshot)?;
            if writes.is_empty() {
                return Ok(staged);
            }
            match self.submit(writes.depending_on(snapshot.into_reads()?))?.wait() {
                Ok(_) => return Ok(staged),
                Err(Error::StoreWriteConflict { .. }) if attempt < OPTIMISTIC_ATTEMPTS => {
                    thread::sleep(OPTIMISTIC_PAUSE * attempt);
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<RecordVersion> {
        self.published.clone()
    }

    pub fn close(mut self) -> Result<(), Error> {
        self.shutdown()?;
        let database = Arc::clone(&self.database);
        drop(self);
        Arc::into_inner(database)
            .ok_or_else(|| store_failure("close", ENGINE_SUBJECT, "database still shared"))?
            .close()
            .map_err(store_err("close", ENGINE_SUBJECT))
    }

    fn shutdown(&mut self) -> Result<(), Error> {
        drop(self.queue.take());
        let committed = match self.committer.take() {
            Some(committer) => committer.join().map_err(|_panic| {
                store_failure("close", ENGINE_SUBJECT, "committer thread panicked")
            })?,
            None => Ok(()),
        };
        let observed = self.foreign_commits.take().map_or(Ok(()), ForeignCommitWatch::stop);
        committed.and(observed)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        drop(self.shutdown());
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
        let stored = typed_record(&table, &registry::FORMAT_VERSION, &RecordKey::new())?;
        let counter = typed_record(&table, &registry::COMMIT_COUNTER, &RecordKey::new())?;
        match (stored.map(|record| record.value), counter.map(|record| record.version)) {
            (Some(found), _) if found != format => {
                return Err(Error::Migration { version_found: found, version_expected: format });
            }
            (Some(_), Some(counter)) => counter,
            (None, None) if table.is_empty().map_err(store_err("is_empty", ENGINE_SUBJECT))? => {
                write_commit_counter(&mut table, RecordVersion::ABSENT)?;
                write_format_version(&mut table, format)?;
                RecordVersion::ABSENT
            }
            (Some(_), None) | (None, _) => {
                return Err(store_failure("open", ENGINE_SUBJECT, "engine records incomplete"));
            }
        }
    };
    transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))?;
    Ok(counter)
}
