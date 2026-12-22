use std::fmt;
use std::fs::File;
use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

use redb::{Database, ReadableDatabase, ReadableTable, TableHandle, WriteTransaction};
use shared_errors::Error;

use crate::error::{store_err, store_failure};
use crate::schema::{
    ACCOUNT_EMAIL_LOGINS_CACHE_TABLE, AGENT_RUN_STATS_CACHE_TABLE,
    BRANCH_CLASSIFICATION_CACHE_TABLE, CACHE_IDENTITY_TABLE, CI_INSIGHTS_CACHE_TABLE,
    COMMIT_GRAPH_CACHE_TABLE, COMMIT_NODE_CACHE_TABLE, COUPLING_CACHE_TABLE,
    GRAPH_DATE_CACHE_TABLE, GRAPH_HEAT_CACHE_TABLE, ISSUE_CACHE_TABLE, ISSUE_FENCE_TABLE,
    META_TABLE, OWNERSHIP_GAPS_CACHE_TABLE, REGISTRY_RELEASE_CACHE_TABLE,
    REPOSITORY_ACTIVITY_LINE_META, REPOSITORY_ACTIVITY_LINE_STATS,
    RETIRED_BRANCH_HEALTH_CACHE_TABLE, SCHEMA_VERSION, SCHEMA_VERSION_KEY,
};

pub struct StoreHandle {
    opened: Database,
    compacted: OnceLock<Database>,
    writers: RwLock<()>,
    begun: AtomicU64,
}

impl StoreHandle {
    pub fn begin_write(&self) -> Result<WriteTransaction, redb::TransactionError> {
        self.begin_counted().map(|(write, _)| write)
    }

    pub fn writes_begun(&self) -> u64 {
        self.begun.load(Ordering::Acquire)
    }

    pub(crate) fn begin_counted(&self) -> Result<(WriteTransaction, u64), redb::TransactionError> {
        let _admitted = self.writers.read().map_err(|_| {
            redb::TransactionError::Storage(redb::StorageError::Io(std::io::Error::other(
                WRITER_GATE_POISONED,
            )))
        })?;
        let write = self.current().begin_write()?;
        Ok((write, self.begun.fetch_add(1, Ordering::AcqRel) + 1))
    }

    pub(crate) fn is_compacted(&self) -> bool {
        self.compacted.get().is_some()
    }

    pub(crate) fn replace_unless_written(
        &self,
        since: u64,
        publish: impl FnOnce() -> Result<Database, Error>,
    ) -> Result<bool, Error> {
        let refused = |detail| store_failure(REPLACE_OPERATION, META_TABLE.name(), detail);
        let _writers_wait = self.writers.write().map_err(|_| refused(WRITER_GATE_POISONED))?;
        if self.writes_begun() != since {
            return Ok(false);
        }
        self.compacted.set(publish()?).map_err(|_| refused(ALREADY_REPLACED))?;
        Ok(true)
    }

    fn current(&self) -> &Database {
        if let Some(compacted) = self.compacted.get() {
            return compacted;
        }
        &self.opened
    }
}

impl From<Database> for StoreHandle {
    fn from(opened: Database) -> Self {
        Self {
            opened,
            compacted: OnceLock::new(),
            writers: RwLock::new(()),
            begun: AtomicU64::new(0),
        }
    }
}

impl Deref for StoreHandle {
    type Target = Database;

    fn deref(&self) -> &Database {
        self.current()
    }
}

impl fmt::Debug for StoreHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoreHandle")
            .field("compacted", &self.is_compacted())
            .finish_non_exhaustive()
    }
}

pub(crate) enum CacheFileStatus {
    Open(StoreHandle),
    Active,
    Invalid,
    Outdated,
}

const REPLACE_OPERATION: &str = "replace_cache";
const WRITER_GATE_POISONED: &str = "a cache writer panicked";
const ALREADY_REPLACED: &str = "the cache was already compacted";
const LIST_TABLES_OPERATION: &str = "list_tables";
const MISSING_SCHEMA_OPERATION: &str = "missing_schema_version";
const MISSING_SCHEMA_DETAIL: &str =
    "nonempty store has no schema version; recovery requires review";

pub fn open_in_memory() -> Result<StoreHandle, Error> {
    let database = Database::builder()
        .create_with_backend(redb::backends::InMemoryBackend::new())
        .map_err(store_err("create_in_memory", META_TABLE.name()))?;
    ensure_schema_version(&database)?;
    Ok(database.into())
}

pub fn open_or_create(path: &Path) -> Result<StoreHandle, Error> {
    let database = Database::create(path).map_err(store_err("create", META_TABLE.name()))?;
    ensure_schema_version(&database)?;
    Ok(database.into())
}

pub(crate) fn open_file(file: File) -> Result<StoreHandle, Error> {
    create_from_file(file).map(StoreHandle::from).map_err(store_err("open", META_TABLE.name()))
}

fn create_from_file(file: File) -> Result<Database, redb::DatabaseError> {
    let backend = redb::backends::FileBackend::new(file)?;
    Database::builder().create_with_backend(backend)
}

pub(crate) fn try_open_file(file: File) -> Result<CacheFileStatus, Error> {
    match create_from_file(file) {
        Ok(database) => match stored_schema_version(&database)? {
            StoredSchema::Version(found) if found == SCHEMA_VERSION => {
                Ok(CacheFileStatus::Open(database.into()))
            }
            StoredSchema::Version(_) => Ok(CacheFileStatus::Outdated),
            StoredSchema::Missing if table_count(&database)? == 0 => {
                Ok(CacheFileStatus::Open(database.into()))
            }
            StoredSchema::Missing => Ok(CacheFileStatus::Outdated),
            StoredSchema::Unreadable => Ok(CacheFileStatus::Invalid),
        },
        Err(redb::DatabaseError::DatabaseAlreadyOpen) => Ok(CacheFileStatus::Active),
        Err(redb::DatabaseError::Storage(redb::StorageError::Corrupted(_))) => {
            Ok(CacheFileStatus::Invalid)
        }
        Err(redb::DatabaseError::UpgradeRequired(_)) => Ok(CacheFileStatus::Outdated),
        Err(redb::DatabaseError::Storage(redb::StorageError::Io(error)))
            if is_foreign_content(&error) =>
        {
            Ok(CacheFileStatus::Invalid)
        }
        Err(error) => Err(store_err("open", META_TABLE.name())(error)),
    }
}

enum StoredSchema {
    Missing,
    Version(u32),
    Unreadable,
}

fn stored_schema_version(database: &Database) -> Result<StoredSchema, Error> {
    let read = database.begin_read().map_err(store_err("begin_read", META_TABLE.name()))?;
    let table = match read.open_table(META_TABLE) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(StoredSchema::Missing),
        Err(
            redb::TableError::TableTypeMismatch { .. }
            | redb::TableError::TableIsMultimap(_)
            | redb::TableError::TableIsNotMultimap(_),
        ) => return Ok(StoredSchema::Unreadable),
        Err(error) => return Err(store_err("open_table", META_TABLE.name())(error)),
    };
    let found = table.get(SCHEMA_VERSION_KEY).map_err(store_err("get", META_TABLE.name()))?;
    Ok(found.map_or(StoredSchema::Missing, |guard| StoredSchema::Version(guard.value())))
}

fn table_count(database: &Database) -> Result<usize, Error> {
    let read = database.begin_read().map_err(store_err("begin_read", META_TABLE.name()))?;
    Ok(read.list_tables().map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?.count()
        + read
            .list_multimap_tables()
            .map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?
            .count())
}

fn count_tables(write_txn: &WriteTransaction) -> Result<usize, Error> {
    Ok(write_txn
        .list_tables()
        .map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?
        .count()
        + write_txn
            .list_multimap_tables()
            .map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?
            .count())
}

fn is_foreign_content(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof)
}

pub(crate) fn open_cache_file(file: File) -> Result<StoreHandle, Error> {
    let database = open_file(file)?;
    ensure_schema_version(&database)?;
    Ok(database)
}

pub(crate) fn ensure_cache_schema(database: &Database) -> Result<(), Error> {
    ensure_schema_version(database)
}

fn ensure_schema_version(database: &Database) -> Result<(), Error> {
    let write_txn = database.begin_write().map_err(store_err("begin_write", META_TABLE.name()))?;

    let existing_tables = count_tables(&write_txn)?;

    let version_found = {
        let table =
            write_txn.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
        table
            .get(SCHEMA_VERSION_KEY)
            .map_err(store_err("get", META_TABLE.name()))?
            .map(|guard| guard.value())
    };

    match version_found {
        None if existing_tables == 0 => set_schema_version(&write_txn, SCHEMA_VERSION)?,
        None => {
            return Err(Error::Store {
                operation: MISSING_SCHEMA_OPERATION,
                table: META_TABLE.name().to_string(),
                detail: MISSING_SCHEMA_DETAIL.to_string(),
            });
        }
        Some(found) if found == SCHEMA_VERSION => {}
        Some(found) => {
            return Err(Error::Migration {
                version_found: found,
                version_expected: SCHEMA_VERSION,
            });
        }
    }

    write_txn
        .open_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    write_txn
        .open_table(COMMIT_NODE_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_NODE_CACHE_TABLE.name()))?;
    write_txn
        .open_table(CI_INSIGHTS_CACHE_TABLE)
        .map_err(store_err("open_table", CI_INSIGHTS_CACHE_TABLE.name()))?;
    write_txn
        .delete_table(RETIRED_BRANCH_HEALTH_CACHE_TABLE)
        .map_err(store_err("delete_table", RETIRED_BRANCH_HEALTH_CACHE_TABLE.name()))?;
    write_txn
        .open_table(BRANCH_CLASSIFICATION_CACHE_TABLE)
        .map_err(store_err("open_table", BRANCH_CLASSIFICATION_CACHE_TABLE.name()))?;
    write_txn
        .open_table(REGISTRY_RELEASE_CACHE_TABLE)
        .map_err(store_err("open_table", REGISTRY_RELEASE_CACHE_TABLE.name()))?;
    write_txn
        .open_table(ACCOUNT_EMAIL_LOGINS_CACHE_TABLE)
        .map_err(store_err("open_table", ACCOUNT_EMAIL_LOGINS_CACHE_TABLE.name()))?;
    write_txn
        .open_table(ISSUE_CACHE_TABLE)
        .map_err(store_err("open_table", ISSUE_CACHE_TABLE.name()))?;
    write_txn
        .open_table(ISSUE_FENCE_TABLE)
        .map_err(store_err("open_table", ISSUE_FENCE_TABLE.name()))?;
    write_txn
        .open_table(OWNERSHIP_GAPS_CACHE_TABLE)
        .map_err(store_err("open_table", OWNERSHIP_GAPS_CACHE_TABLE.name()))?;
    write_txn
        .open_table(COUPLING_CACHE_TABLE)
        .map_err(store_err("open_table", COUPLING_CACHE_TABLE.name()))?;
    write_txn
        .open_table(GRAPH_DATE_CACHE_TABLE)
        .map_err(store_err("open_table", GRAPH_DATE_CACHE_TABLE.name()))?;
    write_txn
        .open_table(GRAPH_HEAT_CACHE_TABLE)
        .map_err(store_err("open_table", GRAPH_HEAT_CACHE_TABLE.name()))?;
    write_txn
        .open_table(CACHE_IDENTITY_TABLE)
        .map_err(store_err("open_table", CACHE_IDENTITY_TABLE.name()))?;
    write_txn
        .open_table(AGENT_RUN_STATS_CACHE_TABLE)
        .map_err(store_err("open_table", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_LINE_META)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_META.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_LINE_STATS)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_STATS.name()))?;
    write_txn
        .open_table(crate::schema::REPOSITORY_ACTIVITY_RANK)
        .map_err(store_err("open_table", crate::schema::REPOSITORY_ACTIVITY_RANK.name()))?;
    write_txn
        .open_table(crate::schema::COMMIT_INDEX_ROW_ORDER)
        .map_err(store_err("open_table", crate::schema::COMMIT_INDEX_ROW_ORDER.name()))?;
    for table in [crate::schema::CODE_SYMBOLS_CACHE_TABLE, crate::schema::CODE_POSTINGS_CACHE_TABLE]
    {
        write_txn.open_table(table).map_err(store_err("open_table", table.name()))?;
    }
    write_txn
        .open_table(crate::schema::CODE_INDEX_RECENCY_TABLE)
        .map_err(store_err("open_table", crate::schema::CODE_INDEX_RECENCY_TABLE.name()))?;
    crate::cache_retention::initialize(&write_txn)?;
    write_txn.commit().map_err(store_err("commit", META_TABLE.name()))?;
    Ok(())
}

fn set_schema_version(write_txn: &WriteTransaction, version: u32) -> Result<(), Error> {
    let mut table =
        write_txn.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
    table.insert(SCHEMA_VERSION_KEY, version).map_err(store_err("insert", META_TABLE.name()))?;
    Ok(())
}
