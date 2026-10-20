use std::cell::RefCell;
use std::path::{Path, PathBuf};

use diesel::connection::SimpleConnection;
use diesel::dsl::case_when;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::upsert::excluded;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use shared_errors::Error;
use tempfile::TempDir;

use crate::error::store_err;
use crate::sql::error::transaction;

mod ledger_schema {
    diesel::table! {
        job_sequences (query_key) {
            query_key -> Text,
            rowid -> BigInt,
            sequence -> BigInt,
        }
    }

    diesel::table! {
        #[sql_name = "job_sequences"]
        history.history_job_sequences (query_key) {
            query_key -> Text,
            rowid -> BigInt,
            sequence -> BigInt,
        }
    }

    diesel::table! {
        #[sql_name = "job_sequence_high_water"]
        history.history_job_sequence_high_water (singleton) {
            singleton -> BigInt,
            sequence -> BigInt,
        }
    }
}

use ledger_schema::{history_job_sequence_high_water, history_job_sequences, job_sequences};

const TABLE: &str = "job_sequences";
const OPEN: &str = "open";
const CREATE: &str = "create";
const READ: &str = "read";
const WRITE: &str = "write";
#[cfg(feature = "test-support")]
const INJECTED_WRITE_FAILURE: &str = "injected ledger failure";
const DATABASE_FILE: &str = "sequences.sqlite";
const HISTORY_FILE: &str = "sequence_history.sqlite";
const LEDGER_DIRECTORY: &str = "job-sequences";
const MARK_CAPACITY: usize = 131_072;
const MAX_JOB_QUERY_KEY_BYTES: usize = 256;
const REPOSITORY_SEQUENCE_SCOPE: &str = "repository:";
const SHA256_HEX_BYTES: usize = 64;
const MAX_QUERY_KEY_BYTES: usize =
    REPOSITORY_SEQUENCE_SCOPE.len() + SHA256_HEX_BYTES + 1 + MAX_JOB_QUERY_KEY_BYTES;
const HIGH_WATER_SINGLETON: i64 = 1;
const DATABASE_PAGE_BYTES: i64 = 4_096;
const MAX_DATABASE_PAGES: i64 = 32_768;
const CURRENT_MIGRATIONS: EmbeddedMigrations = embed_migrations!("ledger_migrations/current");
const HISTORY_MIGRATIONS: EmbeddedMigrations = embed_migrations!("ledger_migrations/history");
// see NGG-1951
const PAGE_SIZE_PRAGMA: &str = "PRAGMA page_size";
// see NGG-1951
const MAX_PAGE_COUNT_PRAGMA: &str = "PRAGMA max_page_count";
// see NGG-1951
const HISTORY_PAGE_SIZE_PRAGMA: &str = "PRAGMA history.page_size";
// see NGG-1951
const HISTORY_MAX_PAGE_COUNT_PRAGMA: &str = "PRAGMA history.max_page_count";
// see NGG-1951
const ATTACH_HISTORY: &str = "ATTACH DATABASE ?1 AS history";
// see NGG-1951
const TEMPORARY_LEDGER_PRAGMAS: &str = "PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF; PRAGMA cache_size=-1024; PRAGMA mmap_size=0";

#[derive(QueryableByName)]
struct MaxPageCount {
    #[diesel(sql_type = BigInt)]
    max_page_count: i64,
}

pub struct JobSequenceLedger {
    connection: RefCell<SqliteConnection>,
    capacity: i64,
    marks: i64,
    history_capacity: i64,
    history_marks: i64,
    #[cfg(feature = "test-support")]
    fail_next_write: bool,
    #[cfg(feature = "test-fixtures")]
    directory: PathBuf,
    _owned_directory: Option<TempDir>,
}

impl JobSequenceLedger {
    pub fn new() -> Result<Self, Error> {
        Self::with_capacity(MARK_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Result<Self, Error> {
        let owned = tempfile::tempdir().map_err(store_err(OPEN, TABLE))?;
        let directory = owned.path().to_path_buf();
        Self::open_in(directory, capacity, MARK_CAPACITY, Some(owned))
    }

    pub fn open(app_data_dir: &Path) -> Result<Self, Error> {
        Self::open_in(app_data_dir.join(LEDGER_DIRECTORY), MARK_CAPACITY, MARK_CAPACITY, None)
    }

    #[cfg(feature = "test-fixtures")]
    pub fn open_with_history_capacity(
        app_data_dir: &Path,
        capacity: usize,
        history_capacity: usize,
    ) -> Result<Self, Error> {
        Self::open_in(app_data_dir.join(LEDGER_DIRECTORY), capacity, history_capacity, None)
    }

    fn open_in(
        directory: PathBuf,
        capacity: usize,
        history_capacity: usize,
        owned: Option<TempDir>,
    ) -> Result<Self, Error> {
        if capacity == 0 || history_capacity == 0 {
            return Err(Error::Validation {
                reason: "job sequence capacity must be positive".to_owned(),
            });
        }
        let capacity = i64::try_from(capacity).map_err(store_err(CREATE, TABLE))?;
        let history_capacity = i64::try_from(history_capacity).map_err(store_err(CREATE, TABLE))?;
        std::fs::create_dir_all(&directory).map_err(store_err(OPEN, TABLE))?;
        let database_path = directory.join(DATABASE_FILE);
        let history_path = directory.join(HISTORY_FILE);
        let (connection, marks, history_marks) =
            crate::sql::with_migration_lock(&database_path, || {
                Self::open_databases(
                    &database_path,
                    &history_path,
                    history_capacity,
                    owned.is_some(),
                )
            })?;
        Ok(Self {
            connection: RefCell::new(connection),
            capacity,
            marks,
            history_capacity,
            history_marks,
            #[cfg(feature = "test-support")]
            fail_next_write: false,
            #[cfg(feature = "test-fixtures")]
            directory,
            _owned_directory: owned,
        })
    }

    fn open_databases(
        database_path: &Path,
        history_path: &Path,
        history_capacity: i64,
        temporary: bool,
    ) -> Result<(SqliteConnection, i64, i64), Error> {
        let mut connection = Self::establish(database_path)?;
        let mut history_connection = Self::establish(history_path)?;
        if temporary {
            connection.batch_execute(TEMPORARY_LEDGER_PRAGMAS).map_err(store_err(CREATE, TABLE))?;
            history_connection
                .batch_execute(TEMPORARY_LEDGER_PRAGMAS)
                .map_err(store_err(CREATE, TABLE))?;
        }
        connection
            .batch_execute(&format!("{PAGE_SIZE_PRAGMA} = {DATABASE_PAGE_BYTES}"))
            .map_err(store_err(CREATE, TABLE))?;
        connection
            .batch_execute(&format!("{MAX_PAGE_COUNT_PRAGMA} = {MAX_DATABASE_PAGES}"))
            .map_err(store_err(CREATE, TABLE))?;
        let pages = diesel::sql_query(MAX_PAGE_COUNT_PRAGMA)
            .get_result::<MaxPageCount>(&mut connection)
            .map_err(store_err(CREATE, TABLE))?
            .max_page_count;
        if pages != MAX_DATABASE_PAGES {
            return Err(Error::Validation {
                reason: "job sequence database page limit was not applied".to_owned(),
            });
        }
        history_connection
            .batch_execute(&format!("{PAGE_SIZE_PRAGMA} = {DATABASE_PAGE_BYTES}"))
            .map_err(store_err(CREATE, TABLE))?;
        history_connection
            .batch_execute(&format!("{MAX_PAGE_COUNT_PRAGMA} = {MAX_DATABASE_PAGES}"))
            .map_err(store_err(CREATE, TABLE))?;
        connection.run_pending_migrations(CURRENT_MIGRATIONS).map_err(store_err(CREATE, TABLE))?;
        history_connection
            .run_pending_migrations(HISTORY_MIGRATIONS)
            .map_err(store_err(CREATE, TABLE))?;
        drop(history_connection);
        let history_path = history_path.to_str().ok_or_else(|| Error::Validation {
            reason: "job sequence history path is not UTF-8".to_owned(),
        })?;
        diesel::sql_query(ATTACH_HISTORY)
            .bind::<Text, _>(history_path)
            .execute(&mut connection)
            .map_err(store_err(CREATE, TABLE))?;
        connection
            .batch_execute(&format!("{HISTORY_PAGE_SIZE_PRAGMA} = {DATABASE_PAGE_BYTES}"))
            .map_err(store_err(CREATE, TABLE))?;
        connection
            .batch_execute(&format!("{HISTORY_MAX_PAGE_COUNT_PRAGMA} = {MAX_DATABASE_PAGES}"))
            .map_err(store_err(CREATE, TABLE))?;
        let history_pages = diesel::sql_query(HISTORY_MAX_PAGE_COUNT_PRAGMA)
            .get_result::<MaxPageCount>(&mut connection)
            .map_err(store_err(CREATE, TABLE))?
            .max_page_count;
        if history_pages != MAX_DATABASE_PAGES {
            return Err(Error::Validation {
                reason: "job sequence history page limit was not applied".to_owned(),
            });
        }
        Self::seed_high_water(&mut connection)?;
        let marks = job_sequences::table
            .count()
            .get_result(&mut connection)
            .map_err(store_err(READ, TABLE))?;
        let mut history_marks = history_job_sequences::table
            .count()
            .get_result(&mut connection)
            .map_err(store_err(READ, TABLE))?;
        if history_marks > history_capacity {
            let excess = history_marks - history_capacity;
            let removed = transaction(&mut connection, WRITE, TABLE, |connection| {
                let cutoff: i64 = history_job_sequences::table
                    .order(history_job_sequences::rowid.asc())
                    .select(history_job_sequences::rowid)
                    .limit(1)
                    .offset(excess - 1)
                    .first(connection)
                    .map_err(store_err(WRITE, TABLE))?;
                let removed = diesel::delete(
                    history_job_sequences::table.filter(history_job_sequences::rowid.le(cutoff)),
                )
                .execute(connection)
                .map_err(store_err(WRITE, TABLE))?;
                i64::try_from(removed).map_err(store_err(WRITE, TABLE))
            })?;
            if removed != excess {
                return Err(Error::Validation {
                    reason: "job sequence history pruning is inconsistent".to_owned(),
                });
            }
            history_marks -= removed;
        }
        Ok((connection, marks, history_marks))
    }

    fn establish(path: &Path) -> Result<SqliteConnection, Error> {
        let path = path.to_str().ok_or_else(|| Error::Validation {
            reason: "job sequence database path is not UTF-8".to_owned(),
        })?;
        SqliteConnection::establish(path).map_err(store_err(OPEN, TABLE))
    }

    fn seed_high_water(connection: &mut SqliteConnection) -> Result<(), Error> {
        let current: Option<i64> = job_sequences::table
            .select(diesel::dsl::max(job_sequences::sequence))
            .first(connection)
            .map_err(store_err(READ, TABLE))?;
        let history: Option<i64> = history_job_sequences::table
            .select(diesel::dsl::max(history_job_sequences::sequence))
            .first(connection)
            .map_err(store_err(READ, TABLE))?;
        let maximum = current.into_iter().chain(history).fold(0, i64::max);
        Self::advance_high_water(connection, maximum)
    }

    fn advance_high_water(connection: &mut SqliteConnection, sequence: i64) -> Result<(), Error> {
        diesel::insert_into(history_job_sequence_high_water::table)
            .values((
                history_job_sequence_high_water::singleton.eq(HIGH_WATER_SINGLETON),
                history_job_sequence_high_water::sequence.eq(sequence),
            ))
            .on_conflict(history_job_sequence_high_water::singleton)
            .do_update()
            .set(
                history_job_sequence_high_water::sequence.eq(case_when(
                    history_job_sequence_high_water::sequence
                        .lt(excluded(history_job_sequence_high_water::sequence)),
                    excluded(history_job_sequence_high_water::sequence),
                )
                .otherwise(history_job_sequence_high_water::sequence)),
            )
            .execute(connection)
            .map_err(store_err(WRITE, TABLE))?;
        Ok(())
    }

    pub fn max_sequence(&self) -> Result<u32, Error> {
        let mut connection = self.connection.try_borrow_mut().map_err(store_err(READ, TABLE))?;
        let sequence: i64 = history_job_sequence_high_water::table
            .filter(history_job_sequence_high_water::singleton.eq(HIGH_WATER_SINGLETON))
            .select(history_job_sequence_high_water::sequence)
            .first(&mut *connection)
            .map_err(store_err(READ, TABLE))?;
        u32::try_from(sequence).map_err(store_err(READ, TABLE))
    }

    pub fn get(&self, query_key: &str) -> Result<Option<u32>, Error> {
        let mut borrowed = self.connection.try_borrow_mut().map_err(store_err(READ, TABLE))?;
        let connection = &mut *borrowed;
        let sequence: Option<i64> = job_sequences::table
            .filter(job_sequences::query_key.eq(query_key))
            .select(job_sequences::sequence)
            .first(connection)
            .optional()
            .map_err(store_err(READ, TABLE))?;
        let history: Option<i64> = history_job_sequences::table
            .filter(history_job_sequences::query_key.eq(query_key))
            .select(history_job_sequences::sequence)
            .first(connection)
            .optional()
            .map_err(store_err(READ, TABLE))?;
        match sequence.into_iter().chain(history).max() {
            Some(sequence) => u32::try_from(sequence).map(Some).map_err(store_err(READ, TABLE)),
            None => Ok(None),
        }
    }

    pub fn put(&mut self, query_key: &str, sequence: u32) -> Result<(), Error> {
        if query_key.len() > MAX_QUERY_KEY_BYTES {
            return Err(Error::Validation {
                reason: "job sequence query key exceeds the maximum length".to_owned(),
            });
        }
        #[cfg(feature = "test-support")]
        if std::mem::take(&mut self.fail_next_write) {
            return Err(store_err(WRITE, TABLE)(INJECTED_WRITE_FAILURE));
        }
        let marks = self.marks;
        let capacity = self.capacity;
        let history_marks = self.history_marks;
        let history_capacity = self.history_capacity;
        let (new_mark, evict, new_history_mark, pruned_history_mark) =
            transaction(self.connection.get_mut(), WRITE, TABLE, |connection| {
                let existing: Option<i64> = job_sequences::table
                    .filter(job_sequences::query_key.eq(query_key))
                    .select(job_sequences::sequence)
                    .first(connection)
                    .optional()
                    .map_err(store_err(WRITE, TABLE))?;
                let new_mark = existing.is_none();
                let evict = new_mark && marks >= capacity;
                let mut new_history_mark = false;
                let mut pruned_history_mark = false;
                if evict {
                    // see NGG-1951
                    let (key, previous_sequence): (String, i64) = job_sequences::table
                        .order(job_sequences::rowid.asc())
                        .select((job_sequences::query_key, job_sequences::sequence))
                        .first(connection)
                        .map_err(store_err(WRITE, TABLE))?;
                    let historical_sequence: Option<i64> = history_job_sequences::table
                        .filter(history_job_sequences::query_key.eq(&key))
                        .select(history_job_sequences::sequence)
                        .first(connection)
                        .optional()
                        .map_err(store_err(WRITE, TABLE))?;
                    new_history_mark = historical_sequence.is_none();
                    if new_history_mark && history_marks >= history_capacity {
                        let oldest_history_key: String = history_job_sequences::table
                            .order(history_job_sequences::rowid.asc())
                            .select(history_job_sequences::query_key)
                            .first(connection)
                            .map_err(store_err(WRITE, TABLE))?;
                        let removed = diesel::delete(
                            history_job_sequences::table
                                .filter(history_job_sequences::query_key.eq(oldest_history_key)),
                        )
                        .execute(connection)
                        .map_err(store_err(WRITE, TABLE))?;
                        if removed != 1 {
                            return Err(Error::Validation {
                                reason: "job sequence history is inconsistent".to_owned(),
                            });
                        }
                        pruned_history_mark = true;
                    }
                    diesel::insert_into(history_job_sequences::table)
                        .values((
                            history_job_sequences::query_key.eq(&key),
                            history_job_sequences::sequence.eq(previous_sequence),
                        ))
                        .on_conflict(history_job_sequences::query_key)
                        .do_update()
                        .set(
                            history_job_sequences::sequence.eq(case_when(
                                history_job_sequences::sequence
                                    .lt(excluded(history_job_sequences::sequence)),
                                excluded(history_job_sequences::sequence),
                            )
                            .otherwise(history_job_sequences::sequence)),
                        )
                        .execute(connection)
                        .map_err(store_err(WRITE, TABLE))?;
                    let removed = diesel::delete(
                        job_sequences::table.filter(job_sequences::query_key.eq(&key)),
                    )
                    .execute(connection)
                    .map_err(store_err(WRITE, TABLE))?;
                    if removed != 1 {
                        return Err(Error::Validation {
                            reason: "job sequence ledger is inconsistent".to_owned(),
                        });
                    }
                }
                Self::advance_high_water(connection, i64::from(sequence))?;
                diesel::insert_into(job_sequences::table)
                    .values((
                        job_sequences::query_key.eq(query_key),
                        job_sequences::sequence.eq(i64::from(sequence)),
                    ))
                    .on_conflict(job_sequences::query_key)
                    .do_update()
                    .set(job_sequences::sequence.eq(excluded(job_sequences::sequence)))
                    .execute(connection)
                    .map_err(store_err(WRITE, TABLE))?;
                Ok((new_mark, evict, new_history_mark, pruned_history_mark))
            })?;
        if new_mark && !evict {
            self.marks += 1;
        }
        if new_history_mark {
            self.history_marks += 1;
        }
        if pruned_history_mark {
            self.history_marks -= 1;
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_write(&mut self) {
        self.fail_next_write = true;
    }

    #[cfg(feature = "test-fixtures")]
    pub fn allocated_bytes(&self) -> Result<u64, Error> {
        let file = self.directory.join(DATABASE_FILE);
        let metadata = file.metadata().map_err(store_err(READ, TABLE))?;
        Ok(metadata.len())
    }

    #[cfg(feature = "test-fixtures")]
    pub fn history_page_limit(&self) -> Result<i64, Error> {
        diesel::sql_query(HISTORY_MAX_PAGE_COUNT_PRAGMA)
            .get_result::<MaxPageCount>(
                &mut *self.connection.try_borrow_mut().map_err(store_err(READ, TABLE))?,
            )
            .map(|value| value.max_page_count)
            .map_err(store_err(READ, TABLE))
    }

    #[cfg(feature = "test-fixtures")]
    pub fn history_mark_count(&self) -> Result<i64, Error> {
        history_job_sequences::table
            .count()
            .get_result(&mut *self.connection.try_borrow_mut().map_err(store_err(READ, TABLE))?)
            .map_err(store_err(READ, TABLE))
    }
}
