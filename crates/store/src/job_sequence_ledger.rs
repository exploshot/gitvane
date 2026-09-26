use rusqlite::{params, Connection, OptionalExtension};
use shared_errors::Error;
use tempfile::TempDir;

const TABLE: &str = "job_sequences";
const OPEN: &str = "open";
const CREATE: &str = "create";
const READ: &str = "read";
const WRITE: &str = "write";
const DATABASE_FILE: &str = "sequences.sqlite";
const HISTORY_FILE: &str = "sequence_history.sqlite";
const MARK_CAPACITY: usize = 131_072;
const DATABASE_PAGE_BYTES: i64 = 4_096;
const MAX_DATABASE_PAGES: i64 = 32_768;
const PAGE_SIZE_PRAGMA: &str = "page_size";
const MAX_PAGE_COUNT_PRAGMA: &str = "max_page_count";
const CREATE_TABLE: &str =
    "CREATE TABLE job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL)";
const CREATE_HISTORY_TABLE: &str = "CREATE TABLE history.job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL)";
const ATTACH_HISTORY: &str = "ATTACH DATABASE ?1 AS history";
const TEMPORARY_LEDGER_PRAGMAS: &str =
    "PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF; PRAGMA cache_size=-1024; PRAGMA mmap_size=0";
const READ_SEQUENCE: &str = "SELECT sequence FROM job_sequences WHERE query_key = ?1";
const READ_HISTORY_SEQUENCE: &str =
    "SELECT sequence FROM history.job_sequences WHERE query_key = ?1";
const READ_OLDEST_MARK: &str =
    "SELECT query_key, sequence FROM job_sequences ORDER BY rowid LIMIT 1";
const DELETE_OLDEST_MARK: &str =
    "DELETE FROM job_sequences WHERE rowid = (SELECT rowid FROM job_sequences ORDER BY rowid LIMIT 1)";
const WRITE_SEQUENCE: &str = "INSERT INTO job_sequences (query_key, sequence) VALUES (?1, ?2) ON CONFLICT(query_key) DO UPDATE SET sequence = excluded.sequence";
const WRITE_HISTORY_SEQUENCE: &str = "INSERT INTO history.job_sequences (query_key, sequence) VALUES (?1, ?2) ON CONFLICT(query_key) DO UPDATE SET sequence = MAX(sequence, excluded.sequence)";

pub struct JobSequenceLedger {
    connection: Connection,
    capacity: i64,
    marks: i64,
    #[cfg(feature = "test-support")]
    fail_next_write: bool,
    _directory: TempDir,
}

impl JobSequenceLedger {
    pub fn new() -> Result<Self, Error> {
        Self::with_capacity(MARK_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Result<Self, Error> {
        if capacity == 0 {
            return Err(Error::Validation {
                reason: "job sequence capacity must be positive".to_owned(),
            });
        }
        let capacity = i64::try_from(capacity).map_err(|error| failure(CREATE, error))?;
        let directory = tempfile::tempdir().map_err(|error| failure(OPEN, error))?;
        let connection = Connection::open(directory.path().join(DATABASE_FILE))
            .map_err(|error| failure(OPEN, error))?;
        connection
            .execute_batch(TEMPORARY_LEDGER_PRAGMAS)
            .map_err(|error| failure(CREATE, error))?;
        connection
            .pragma_update(None, PAGE_SIZE_PRAGMA, DATABASE_PAGE_BYTES)
            .map_err(|error| failure(CREATE, error))?;
        let pages: i64 = connection
            .pragma_update_and_check(None, MAX_PAGE_COUNT_PRAGMA, MAX_DATABASE_PAGES, |row| {
                row.get(0)
            })
            .map_err(|error| failure(CREATE, error))?;
        if pages != MAX_DATABASE_PAGES {
            return Err(Error::Validation {
                reason: "job sequence database page limit was not applied".to_owned(),
            });
        }
        connection.execute_batch(CREATE_TABLE).map_err(|error| failure(CREATE, error))?;
        let history_file = directory.path().join(HISTORY_FILE);
        let history_path = history_file.to_str().ok_or_else(|| Error::Validation {
            reason: "job sequence history path is not UTF-8".to_owned(),
        })?;
        connection
            .execute(ATTACH_HISTORY, params![history_path])
            .map_err(|error| failure(CREATE, error))?;
        connection.execute_batch(CREATE_HISTORY_TABLE).map_err(|error| failure(CREATE, error))?;
        Ok(Self {
            connection,
            capacity,
            marks: 0,
            #[cfg(feature = "test-support")]
            fail_next_write: false,
            _directory: directory,
        })
    }

    pub fn get(&self, query_key: &str) -> Result<Option<u32>, Error> {
        let sequence: Option<i64> = self
            .connection
            .query_row(READ_SEQUENCE, params![query_key], |row| row.get(0))
            .optional()
            .map_err(|error| failure(READ, error))?;
        let history: Option<i64> = self
            .connection
            .query_row(READ_HISTORY_SEQUENCE, params![query_key], |row| row.get(0))
            .optional()
            .map_err(|error| failure(READ, error))?;
        match sequence.into_iter().chain(history).max() {
            Some(sequence) => {
                u32::try_from(sequence).map(Some).map_err(|error| failure(READ, error))
            }
            None => Ok(None),
        }
    }

    pub fn put(&mut self, query_key: &str, sequence: u32) -> Result<(), Error> {
        #[cfg(feature = "test-support")]
        if std::mem::take(&mut self.fail_next_write) {
            return Err(failure(WRITE, "injected ledger failure"));
        }
        let transaction = self.connection.transaction().map_err(|error| failure(WRITE, error))?;
        let existing: Option<i64> = transaction
            .query_row(READ_SEQUENCE, params![query_key], |row| row.get(0))
            .optional()
            .map_err(|error| failure(WRITE, error))?;
        let new_mark = existing.is_none();
        let evict = new_mark && self.marks >= self.capacity;
        let removed_mark = if evict {
            Some(
                transaction
                    .query_row(READ_OLDEST_MARK, [], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                    })
                    .map_err(|error| failure(WRITE, error))?,
            )
        } else {
            None
        };
        if evict {
            let (key, sequence) = removed_mark.as_ref().ok_or_else(|| Error::Validation {
                reason: "job sequence eviction mark is missing".to_owned(),
            })?;
            transaction
                .execute(WRITE_HISTORY_SEQUENCE, params![key, sequence])
                .map_err(|error| failure(WRITE, error))?;
            let removed = transaction
                .execute(DELETE_OLDEST_MARK, [])
                .map_err(|error| failure(WRITE, error))?;
            if removed != 1 {
                return Err(Error::Validation {
                    reason: "job sequence ledger is inconsistent".to_owned(),
                });
            }
        }
        transaction
            .execute(WRITE_SEQUENCE, params![query_key, i64::from(sequence)])
            .map_err(|error| failure(WRITE, error))?;
        transaction.commit().map_err(|error| failure(WRITE, error))?;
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
        let file = self._directory.path().join(DATABASE_FILE);
        let metadata = file.metadata().map_err(|error| failure(READ, error))?;
        Ok(metadata.len())
    }
}

fn failure(operation: &'static str, error: impl std::fmt::Display) -> Error {
    Error::Store { operation, table: TABLE.to_owned(), detail: error.to_string() }
}
