use std::cell::RefCell;
use std::path::{Path, PathBuf};

use diesel::connection::SimpleConnection;
use diesel::dsl::case_when;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::upsert::excluded;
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
            sequence -> BigInt,
        }
    }
}

use ledger_schema::{history_job_sequences, job_sequences};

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
const DATABASE_PAGE_BYTES: i64 = 4_096;
const MAX_DATABASE_PAGES: i64 = 32_768;
// see NGG-1951
const PAGE_SIZE_PRAGMA: &str = "PRAGMA page_size";
// see NGG-1951
const MAX_PAGE_COUNT_PRAGMA: &str = "PRAGMA max_page_count";
// see NGG-1951
const HISTORY_PAGE_SIZE_PRAGMA: &str = "PRAGMA history.page_size";
// see NGG-1951
const HISTORY_MAX_PAGE_COUNT_PRAGMA: &str = "PRAGMA history.max_page_count";
#[cfg(feature = "test-fixtures")]
// see NGG-1951
const HISTORY_PAGE_COUNT_PRAGMA: &str = "PRAGMA history.page_count";
// see NGG-1951
const CREATE_TABLE: &str =
    "CREATE TABLE job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL)";
// see NGG-1951
const CREATE_HISTORY_TABLE: &str = "CREATE TABLE history.job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL)";
// see NGG-1951
const ATTACH_HISTORY: &str = "ATTACH DATABASE ?1 AS history";
// see NGG-1951
const TEMPORARY_LEDGER_PRAGMAS: &str = "PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF; PRAGMA cache_size=-1024; PRAGMA mmap_size=0";

#[derive(QueryableByName)]
struct MaxPageCount {
    #[diesel(sql_type = BigInt)]
    max_page_count: i64,
}

#[cfg(feature = "test-fixtures")]
#[derive(QueryableByName)]
struct PageCount {
    #[diesel(sql_type = BigInt)]
    page_count: i64,
}

pub struct JobSequenceLedger {
    connection: RefCell<SqliteConnection>,
    capacity: i64,
    marks: i64,
    #[cfg(feature = "test-support")]
    fail_next_write: bool,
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
        Self::open_in(directory, capacity, Some(owned))
    }

    pub fn open(app_data_dir: &Path) -> Result<Self, Error> {
        Self::open_in(app_data_dir.join(LEDGER_DIRECTORY), MARK_CAPACITY, None)
    }

    fn open_in(directory: PathBuf, capacity: usize, owned: Option<TempDir>) -> Result<Self, Error> {
        if capacity == 0 {
            return Err(Error::Validation {
                reason: "job sequence capacity must be positive".to_owned(),
            });
        }
        let capacity = i64::try_from(capacity).map_err(store_err(CREATE, TABLE))?;
        std::fs::create_dir_all(&directory).map_err(store_err(OPEN, TABLE))?;
        let database_path = directory.join(DATABASE_FILE);
        let database_exists = database_path.try_exists().map_err(store_err(OPEN, TABLE))?;
        let database_path = database_path.to_str().ok_or_else(|| Error::Validation {
            reason: "job sequence database path is not UTF-8".to_owned(),
        })?;
        let mut connection =
            SqliteConnection::establish(database_path).map_err(store_err(OPEN, TABLE))?;
        if owned.is_some() {
            connection.batch_execute(TEMPORARY_LEDGER_PRAGMAS).map_err(store_err(CREATE, TABLE))?;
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
        if !database_exists {
            connection.batch_execute(CREATE_TABLE).map_err(store_err(CREATE, TABLE))?;
        }
        let history_file = directory.join(HISTORY_FILE);
        let history_exists = history_file.try_exists().map_err(store_err(OPEN, TABLE))?;
        let history_path = history_file.to_str().ok_or_else(|| Error::Validation {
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
        if !history_exists {
            connection.batch_execute(CREATE_HISTORY_TABLE).map_err(store_err(CREATE, TABLE))?;
        }
        let marks = job_sequences::table
            .count()
            .get_result(&mut connection)
            .map_err(store_err(READ, TABLE))?;
        Ok(Self {
            connection: RefCell::new(connection),
            capacity,
            marks,
            #[cfg(feature = "test-support")]
            fail_next_write: false,
            directory,
            _owned_directory: owned,
        })
    }

    pub fn max_sequence(&self) -> Result<u32, Error> {
        let mut connection = self.connection.try_borrow_mut().map_err(store_err(READ, TABLE))?;
        let current: Option<i64> = job_sequences::table
            .select(diesel::dsl::max(job_sequences::sequence))
            .first(&mut *connection)
            .map_err(store_err(READ, TABLE))?;
        let history: Option<i64> = history_job_sequences::table
            .select(diesel::dsl::max(history_job_sequences::sequence))
            .first(&mut *connection)
            .map_err(store_err(READ, TABLE))?;
        match current.into_iter().chain(history).max() {
            Some(sequence) => u32::try_from(sequence).map_err(store_err(READ, TABLE)),
            None => Ok(0),
        }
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
        #[cfg(feature = "test-support")]
        if std::mem::take(&mut self.fail_next_write) {
            return Err(store_err(WRITE, TABLE)(INJECTED_WRITE_FAILURE));
        }
        let marks = self.marks;
        let capacity = self.capacity;
        let (new_mark, evict) =
            transaction(self.connection.get_mut(), WRITE, TABLE, |connection| {
                let existing: Option<i64> = job_sequences::table
                    .filter(job_sequences::query_key.eq(query_key))
                    .select(job_sequences::sequence)
                    .first(connection)
                    .optional()
                    .map_err(store_err(WRITE, TABLE))?;
                let new_mark = existing.is_none();
                let evict = new_mark && marks >= capacity;
                if evict {
                    // see NGG-1951
                    let (key, previous_sequence): (String, i64) = job_sequences::table
                        .order(job_sequences::rowid.asc())
                        .select((job_sequences::query_key, job_sequences::sequence))
                        .first(connection)
                        .map_err(store_err(WRITE, TABLE))?;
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
                Ok((new_mark, evict))
            })?;
        if new_mark && !evict {
            self.marks += 1;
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
    pub fn history_page_count(&self) -> Result<i64, Error> {
        diesel::sql_query(HISTORY_PAGE_COUNT_PRAGMA)
            .get_result::<PageCount>(
                &mut *self.connection.try_borrow_mut().map_err(store_err(READ, TABLE))?,
            )
            .map(|value| value.page_count)
            .map_err(store_err(READ, TABLE))
    }

    #[cfg(feature = "test-fixtures")]
    pub fn set_history_page_limit(&self, pages: i64) -> Result<i64, Error> {
        let mut borrowed = self.connection.try_borrow_mut().map_err(store_err(WRITE, TABLE))?;
        let connection = &mut *borrowed;
        connection
            .batch_execute(&format!("{HISTORY_MAX_PAGE_COUNT_PRAGMA} = {pages}"))
            .map_err(store_err(WRITE, TABLE))?;
        diesel::sql_query(HISTORY_MAX_PAGE_COUNT_PRAGMA)
            .get_result::<MaxPageCount>(connection)
            .map(|value| value.max_page_count)
            .map_err(store_err(WRITE, TABLE))
    }
}
