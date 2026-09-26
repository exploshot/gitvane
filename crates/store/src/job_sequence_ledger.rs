use rusqlite::{params, Connection, OptionalExtension};
use shared_errors::Error;
use tempfile::TempDir;

const TABLE: &str = "job_sequences";
const OPEN: &str = "open";
const CREATE: &str = "create";
const READ: &str = "read";
const WRITE: &str = "write";
const DATABASE_FILE: &str = "sequences.sqlite";
const CREATE_TABLE: &str =
    "CREATE TABLE job_sequences (query_key TEXT PRIMARY KEY, sequence INTEGER NOT NULL) WITHOUT ROWID";
const TEMPORARY_LEDGER_PRAGMAS: &str =
    "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA cache_size=-1024; PRAGMA mmap_size=0";
const READ_SEQUENCE: &str = "SELECT sequence FROM job_sequences WHERE query_key = ?1";
const WRITE_SEQUENCE: &str = "INSERT INTO job_sequences (query_key, sequence) VALUES (?1, ?2) ON CONFLICT(query_key) DO UPDATE SET sequence = excluded.sequence";

pub struct JobSequenceLedger {
    connection: Connection,
    _directory: TempDir,
}

impl JobSequenceLedger {
    pub fn new() -> Result<Self, Error> {
        let directory = tempfile::tempdir().map_err(|error| failure(OPEN, error))?;
        let connection = Connection::open(directory.path().join(DATABASE_FILE))
            .map_err(|error| failure(OPEN, error))?;
        connection
            .execute_batch(TEMPORARY_LEDGER_PRAGMAS)
            .map_err(|error| failure(CREATE, error))?;
        connection.execute_batch(CREATE_TABLE).map_err(|error| failure(CREATE, error))?;
        Ok(Self { connection, _directory: directory })
    }

    pub fn get(&self, query_key: &str) -> Result<Option<u32>, Error> {
        let sequence: Option<i64> = self
            .connection
            .query_row(READ_SEQUENCE, params![query_key], |row| row.get(0))
            .optional()
            .map_err(|error| failure(READ, error))?;
        sequence.map(u32::try_from).transpose().map_err(|error| failure(READ, error))
    }

    pub fn put(&mut self, query_key: &str, sequence: u32) -> Result<(), Error> {
        self.connection
            .execute(WRITE_SEQUENCE, params![query_key, i64::from(sequence)])
            .map_err(|error| failure(WRITE, error))?;
        Ok(())
    }
}

fn failure(operation: &'static str, error: impl std::fmt::Display) -> Error {
    Error::Store { operation, table: TABLE.to_owned(), detail: error.to_string() }
}
