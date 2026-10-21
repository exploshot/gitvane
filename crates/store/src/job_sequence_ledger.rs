use std::cell::RefCell;
use std::path::Path;

use diesel::prelude::*;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use shared_errors::Error;
use tempfile::TempDir;

use crate::error::store_err;
use crate::secure_fs::{
    create_private_directory, create_private_sqlite_file, restrict_existing_sqlite_file,
};
use crate::sql::error::write_transaction;

mod ledger_schema {
    diesel::table! {
        job_sequence_high_water (singleton) {
            singleton -> BigInt,
            sequence -> BigInt,
            rejection_floor -> BigInt,
        }
    }

    diesel::table! {
        job_sequence_marks (query_key) {
            query_key -> Text,
            sequence -> BigInt,
        }
    }

    diesel::table! {
        job_sequence_archived_marks (query_key) {
            query_key -> Text,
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
    history_job_sequence_high_water, history_job_sequences, job_sequence_archived_marks,
    job_sequence_high_water, job_sequence_marks,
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
pub const MAX_ADMITTED_QUERY_KEYS: i64 = 1_024;
const MAX_ARCHIVED_QUERY_KEYS: i64 = MAX_ADMITTED_QUERY_KEYS;
const MAX_JOB_QUERY_KEY_BYTES: usize = 256;
const REPOSITORY_SEQUENCE_SCOPE_BYTES: usize = "repository".len();
const SHA256_HEX_BYTES: usize = 64;
const MAX_QUERY_KEY_BYTES: usize =
    REPOSITORY_SEQUENCE_SCOPE_BYTES + SHA256_HEX_BYTES + 2 + MAX_JOB_QUERY_KEY_BYTES;
#[cfg(feature = "test-support")]
const INJECTED_WRITE_FAILURE: &str = "injected sequence write failure";
const CURRENT_MIGRATIONS: EmbeddedMigrations = embed_migrations!("ledger_migrations/current");
const HISTORY_MIGRATIONS: EmbeddedMigrations = embed_migrations!("ledger_migrations/history");

pub struct JobSequenceLedger {
    connection: RefCell<SqliteConnection>,
    issued_only: bool,
    #[cfg(feature = "test-support")]
    fail_next_write: bool,
    #[cfg(feature = "test-support")]
    fail_next_accept_write: bool,
    _owned_directory: Option<TempDir>,
}

impl JobSequenceLedger {
    pub fn new() -> Result<Self, Error> {
        let owned = tempfile::tempdir().map_err(store_err(OPEN, TABLE))?;
        let directory = owned.path().to_path_buf();
        Self::open_in(&directory, Some(owned), false)
    }

    pub fn open(app_data_dir: &Path) -> Result<Self, Error> {
        Self::open_in(&app_data_dir.join(LEDGER_DIRECTORY), None, true)
    }

    fn open_in(directory: &Path, owned: Option<TempDir>, issued_only: bool) -> Result<Self, Error> {
        create_private_directory(directory)?;
        let database_path = directory.join(DATABASE_FILE);
        let history_path = directory.join(HISTORY_FILE);
        let connection = crate::sql::with_migration_lock(&database_path, || {
            create_private_sqlite_file(&database_path)?;
            let mut connection = Self::establish(&database_path)?;
            restrict_existing_sqlite_file(&database_path)?;
            crate::sql::restrict_sidecars(&database_path)?;
            connection
                .run_pending_migrations(CURRENT_MIGRATIONS)
                .map_err(store_err(CREATE, TABLE))?;
            crate::sql::restrict_sidecars(&database_path)?;
            let history_exists = match std::fs::symlink_metadata(&history_path) {
                Ok(_) => true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => return Err(store_err(READ, TABLE)(error)),
            };
            if history_exists {
                restrict_existing_sqlite_file(&history_path)?;
                let mut history = Self::establish(&history_path)?;
                restrict_existing_sqlite_file(&history_path)?;
                crate::sql::restrict_sidecars(&history_path)?;
                history
                    .run_pending_migrations(HISTORY_MIGRATIONS)
                    .map_err(store_err(CREATE, TABLE))?;
                crate::sql::restrict_sidecars(&history_path)?;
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
                restrict_existing_sqlite_file(&history_path)?;
                std::fs::remove_file(&history_path).map_err(store_err(WRITE, TABLE))?;
            }
            Ok(connection)
        })?;
        Ok(Self {
            connection: RefCell::new(connection),
            issued_only,
            #[cfg(feature = "test-support")]
            fail_next_write: false,
            #[cfg(feature = "test-support")]
            fail_next_accept_write: false,
            _owned_directory: owned,
        })
    }

    fn establish(path: &Path) -> Result<SqliteConnection, Error> {
        let path = path.to_str().ok_or_else(|| Error::Validation {
            reason: "job sequence database path is not UTF-8".to_owned(),
        })?;
        let mut connection = SqliteConnection::establish(path).map_err(store_err(OPEN, TABLE))?;
        crate::sql::connection::apply_busy_timeout(&mut connection)?;
        Ok(connection)
    }

    fn advance_high_water(connection: &mut SqliteConnection, sequence: i64) -> Result<(), Error> {
        let (current, rejection_floor): (i64, i64) = job_sequence_high_water::table
            .filter(job_sequence_high_water::singleton.eq(HIGH_WATER_SINGLETON))
            .select((job_sequence_high_water::sequence, job_sequence_high_water::rejection_floor))
            .first(connection)
            .map_err(store_err(READ, TABLE))?;
        u32::try_from(current).map_err(store_err(READ, TABLE))?;
        u32::try_from(rejection_floor).map_err(store_err(READ, TABLE))?;
        if sequence > current || sequence > rejection_floor {
            diesel::update(job_sequence_high_water::table)
                .set((
                    job_sequence_high_water::sequence.eq(current.max(sequence)),
                    job_sequence_high_water::rejection_floor.eq(rejection_floor.max(sequence)),
                ))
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

    pub fn validate_issued(&self, sequence: u32) -> Result<(), Error> {
        if self.issued_only && (sequence == 0 || sequence > self.max_sequence()?) {
            return Err(Error::Validation {
                reason: "job sequence was not issued by this ledger".to_owned(),
            });
        }
        Ok(())
    }

    pub fn last_sequence(&self, query_key: &str) -> Result<Option<u32>, Error> {
        let mut connection = self.connection.try_borrow_mut().map_err(store_err(READ, TABLE))?;
        let sequence = Self::sequence_for_key(&mut connection, query_key)?;
        sequence.map(|value| u32::try_from(value).map_err(store_err(READ, TABLE))).transpose()
    }

    fn sequence_for_key(
        connection: &mut SqliteConnection,
        query_key: &str,
    ) -> Result<Option<i64>, Error> {
        let active: Option<i64> = job_sequence_marks::table
            .filter(job_sequence_marks::query_key.eq(query_key))
            .select(job_sequence_marks::sequence)
            .first(connection)
            .optional()
            .map_err(store_err(READ, TABLE))?;
        if active.is_some() {
            return Ok(active);
        }
        job_sequence_archived_marks::table
            .filter(job_sequence_archived_marks::query_key.eq(query_key))
            .select(job_sequence_archived_marks::sequence)
            .first(connection)
            .optional()
            .map_err(store_err(READ, TABLE))
    }

    pub fn accept(&mut self, query_key: &str, sequence: u32) -> Result<bool, Error> {
        if query_key.len() > MAX_QUERY_KEY_BYTES {
            return Err(Error::Validation {
                reason: "job sequence query key exceeds the maximum length".to_owned(),
            });
        }
        #[cfg(feature = "test-support")]
        let fail_write = std::mem::take(&mut self.fail_next_accept_write);
        let issued_only = self.issued_only;
        write_transaction(self.connection.get_mut(), WRITE, TABLE, |connection| {
            let (rejection_floor, high_water): (i64, i64) = job_sequence_high_water::table
                .filter(job_sequence_high_water::singleton.eq(HIGH_WATER_SINGLETON))
                .select((
                    job_sequence_high_water::rejection_floor,
                    job_sequence_high_water::sequence,
                ))
                .first(connection)
                .map_err(store_err(READ, TABLE))?;
            if issued_only && (sequence == 0 || i64::from(sequence) > high_water) {
                return Err(Error::Validation {
                    reason: "job sequence was not issued by this ledger".to_owned(),
                });
            }
            if i64::from(sequence) <= rejection_floor {
                return Ok(false);
            }
            let current = Self::sequence_for_key(connection, query_key)?;
            if current.is_some_and(|value| value >= i64::from(sequence)) {
                return Ok(false);
            }
            diesel::insert_into(job_sequence_marks::table)
                .values((
                    job_sequence_marks::query_key.eq(query_key),
                    job_sequence_marks::sequence.eq(i64::from(sequence)),
                ))
                .on_conflict(job_sequence_marks::query_key)
                .do_update()
                .set(job_sequence_marks::sequence.eq(i64::from(sequence)))
                .execute(connection)
                .map_err(store_err(WRITE, TABLE))?;
            diesel::delete(
                job_sequence_archived_marks::table
                    .filter(job_sequence_archived_marks::query_key.eq(query_key)),
            )
            .execute(connection)
            .map_err(store_err(WRITE, TABLE))?;
            #[cfg(feature = "test-support")]
            if fail_write {
                return Err(store_err(WRITE, TABLE)(INJECTED_WRITE_FAILURE));
            }
            let tracked: i64 = job_sequence_marks::table
                .count()
                .get_result(connection)
                .map_err(store_err(READ, TABLE))?;
            if tracked > MAX_ADMITTED_QUERY_KEYS {
                let (oldest_key, oldest_sequence): (String, i64) = job_sequence_marks::table
                    .order((
                        job_sequence_marks::sequence.asc(),
                        job_sequence_marks::query_key.asc(),
                    ))
                    .select((job_sequence_marks::query_key, job_sequence_marks::sequence))
                    .first(connection)
                    .map_err(store_err(READ, TABLE))?;
                diesel::insert_into(job_sequence_archived_marks::table)
                    .values((
                        job_sequence_archived_marks::query_key.eq(&oldest_key),
                        job_sequence_archived_marks::sequence.eq(oldest_sequence),
                    ))
                    .execute(connection)
                    .map_err(store_err(WRITE, TABLE))?;
                diesel::delete(
                    job_sequence_marks::table.filter(job_sequence_marks::query_key.eq(oldest_key)),
                )
                .execute(connection)
                .map_err(store_err(WRITE, TABLE))?;
                let archived: i64 = job_sequence_archived_marks::table
                    .count()
                    .get_result(connection)
                    .map_err(store_err(READ, TABLE))?;
                if archived > MAX_ARCHIVED_QUERY_KEYS {
                    let (expired_key, expired_sequence): (String, i64) =
                        job_sequence_archived_marks::table
                            .order((
                                job_sequence_archived_marks::sequence.asc(),
                                job_sequence_archived_marks::query_key.asc(),
                            ))
                            .select((
                                job_sequence_archived_marks::query_key,
                                job_sequence_archived_marks::sequence,
                            ))
                            .first(connection)
                            .map_err(store_err(READ, TABLE))?;
                    diesel::update(job_sequence_high_water::table)
                        .set(
                            job_sequence_high_water::rejection_floor
                                .eq(rejection_floor.max(expired_sequence)),
                        )
                        .execute(connection)
                        .map_err(store_err(WRITE, TABLE))?;
                    diesel::delete(
                        job_sequence_archived_marks::table
                            .filter(job_sequence_archived_marks::query_key.eq(expired_key)),
                    )
                    .execute(connection)
                    .map_err(store_err(WRITE, TABLE))?;
                }
            }
            Ok(true)
        })
    }

    pub fn reserve_next(&mut self, floor: u32) -> Result<u32, Error> {
        #[cfg(feature = "test-support")]
        if std::mem::take(&mut self.fail_next_write) {
            return Err(store_err(WRITE, TABLE)(INJECTED_WRITE_FAILURE));
        }
        write_transaction(self.connection.get_mut(), WRITE, TABLE, |connection| {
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

    #[cfg(feature = "test-support")]
    pub fn fail_next_accept_write(&mut self) {
        self.fail_next_accept_write = true;
    }
}
