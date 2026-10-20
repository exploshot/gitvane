use std::cell::RefCell;
use std::path::Path;

use diesel::prelude::*;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use shared_errors::Error;
use tempfile::TempDir;

use crate::error::store_err;
use crate::sql::error::transaction;

mod ledger_schema {
    diesel::table! {
        job_sequence_high_water (singleton) {
            singleton -> BigInt,
            sequence -> BigInt,
        }
    }

    diesel::table! {
        #[sql_name = "job_sequences"]
        history_job_sequences (query_key) {
            query_key -> Text,
            sequence -> BigInt,
        }
    }

    diesel::table! {
        #[sql_name = "job_sequence_high_water"]
        history_job_sequence_high_water (singleton) {
            singleton -> BigInt,
            sequence -> BigInt,
        }
    }
}

use ledger_schema::{
    history_job_sequence_high_water, history_job_sequences, job_sequence_high_water,
};

const TABLE: &str = "job_sequence_high_water";
const OPEN: &str = "open";
const CREATE: &str = "create";
const READ: &str = "read";
const WRITE: &str = "write";
const DATABASE_FILE: &str = "sequences.sqlite";
const HISTORY_FILE: &str = "sequence_history.sqlite";
const LEDGER_DIRECTORY: &str = "job-sequences";
const HIGH_WATER_SINGLETON: i64 = 1;
const JOB_SEQUENCE_EXHAUSTED: &str = "job sequence is exhausted";
#[cfg(feature = "test-support")]
const INJECTED_WRITE_FAILURE: &str = "injected sequence write failure";
const CURRENT_MIGRATIONS: EmbeddedMigrations = embed_migrations!("ledger_migrations/current");
const HISTORY_MIGRATIONS: EmbeddedMigrations = embed_migrations!("ledger_migrations/history");

pub struct JobSequenceLedger {
    connection: RefCell<SqliteConnection>,
    #[cfg(feature = "test-support")]
    fail_next_write: bool,
    _owned_directory: Option<TempDir>,
}

impl JobSequenceLedger {
    pub fn new() -> Result<Self, Error> {
        let owned = tempfile::tempdir().map_err(store_err(OPEN, TABLE))?;
        let directory = owned.path().to_path_buf();
        Self::open_in(&directory, Some(owned))
    }

    pub fn open(app_data_dir: &Path) -> Result<Self, Error> {
        Self::open_in(&app_data_dir.join(LEDGER_DIRECTORY), None)
    }

    fn open_in(directory: &Path, owned: Option<TempDir>) -> Result<Self, Error> {
        std::fs::create_dir_all(directory).map_err(store_err(OPEN, TABLE))?;
        let database_path = directory.join(DATABASE_FILE);
        let history_path = directory.join(HISTORY_FILE);
        let connection = crate::sql::with_migration_lock(&database_path, || {
            let mut connection = Self::establish(&database_path)?;
            connection
                .run_pending_migrations(CURRENT_MIGRATIONS)
                .map_err(store_err(CREATE, TABLE))?;
            if history_path.try_exists().map_err(store_err(READ, TABLE))? {
                let mut history = Self::establish(&history_path)?;
                history
                    .run_pending_migrations(HISTORY_MIGRATIONS)
                    .map_err(store_err(CREATE, TABLE))?;
                let archived: Option<i64> = history_job_sequences::table
                    .select(diesel::dsl::max(history_job_sequences::sequence))
                    .first(&mut history)
                    .map_err(store_err(READ, TABLE))?;
                let prior: Option<i64> = history_job_sequence_high_water::table
                    .filter(history_job_sequence_high_water::singleton.eq(HIGH_WATER_SINGLETON))
                    .select(history_job_sequence_high_water::sequence)
                    .first(&mut history)
                    .optional()
                    .map_err(store_err(READ, TABLE))?;
                let maximum = archived.into_iter().chain(prior).fold(0, i64::max);
                Self::advance_high_water(&mut connection, maximum)?;
                drop(history);
                std::fs::remove_file(&history_path).map_err(store_err(WRITE, TABLE))?;
            }
            Ok(connection)
        })?;
        Ok(Self {
            connection: RefCell::new(connection),
            #[cfg(feature = "test-support")]
            fail_next_write: false,
            _owned_directory: owned,
        })
    }

    fn establish(path: &Path) -> Result<SqliteConnection, Error> {
        let path = path.to_str().ok_or_else(|| Error::Validation {
            reason: "job sequence database path is not UTF-8".to_owned(),
        })?;
        SqliteConnection::establish(path).map_err(store_err(OPEN, TABLE))
    }

    fn advance_high_water(connection: &mut SqliteConnection, sequence: i64) -> Result<(), Error> {
        let current: i64 = job_sequence_high_water::table
            .filter(job_sequence_high_water::singleton.eq(HIGH_WATER_SINGLETON))
            .select(job_sequence_high_water::sequence)
            .first(connection)
            .map_err(store_err(READ, TABLE))?;
        u32::try_from(current).map_err(store_err(READ, TABLE))?;
        if sequence > current {
            diesel::update(job_sequence_high_water::table)
                .set(job_sequence_high_water::sequence.eq(sequence))
                .execute(connection)
                .map_err(store_err(WRITE, TABLE))?;
        }
        Ok(())
    }

    pub fn max_sequence(&self) -> Result<u32, Error> {
        let mut connection = self.connection.try_borrow_mut().map_err(store_err(READ, TABLE))?;
        let sequence: i64 = job_sequence_high_water::table
            .filter(job_sequence_high_water::singleton.eq(HIGH_WATER_SINGLETON))
            .select(job_sequence_high_water::sequence)
            .first(&mut *connection)
            .map_err(store_err(READ, TABLE))?;
        u32::try_from(sequence).map_err(store_err(READ, TABLE))
    }

    pub fn reserve_next(&mut self, floor: u32) -> Result<u32, Error> {
        #[cfg(feature = "test-support")]
        if std::mem::take(&mut self.fail_next_write) {
            return Err(store_err(WRITE, TABLE)(INJECTED_WRITE_FAILURE));
        }
        transaction(self.connection.get_mut(), WRITE, TABLE, |connection| {
            let current: i64 = job_sequence_high_water::table
                .filter(job_sequence_high_water::singleton.eq(HIGH_WATER_SINGLETON))
                .select(job_sequence_high_water::sequence)
                .first(connection)
                .map_err(store_err(READ, TABLE))?;
            u32::try_from(current).map_err(store_err(READ, TABLE))?;
            let next = current
                .max(i64::from(floor))
                .checked_add(1)
                .ok_or_else(|| Error::Validation { reason: JOB_SEQUENCE_EXHAUSTED.to_owned() })?;
            let issued = u32::try_from(next)
                .map_err(|_| Error::Validation { reason: JOB_SEQUENCE_EXHAUSTED.to_owned() })?;
            diesel::update(job_sequence_high_water::table)
                .set(job_sequence_high_water::sequence.eq(next))
                .execute(connection)
                .map_err(store_err(WRITE, TABLE))?;
            Ok(issued)
        })
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_write(&mut self) {
        self.fail_next_write = true;
    }
}
