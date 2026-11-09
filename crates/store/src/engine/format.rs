use std::{
    fs,
    path::{Path, PathBuf},
};

use redb::{ConcurrencyMode, Database, DatabaseError, ReadableDatabase, WriteTransaction};
use shared_errors::Error;

use super::{
    committer::begin_immediate,
    keyspace::RecordKey,
    registry::FORMAT_VERSION,
    table::{ENGINE_RECORDS, ENGINE_SUBJECT, typed_record, write_format_version},
};
use crate::error::{store_err, store_failure};

pub const ENGINE_FORMAT: u32 = 1;

pub type MigrationStep = fn(&WriteTransaction) -> Result<(), Error>;

pub const MIGRATION_STEPS: &[MigrationStep] = &[];

pub fn backup_path(path: &Path, from_format: u32) -> PathBuf {
    path.with_extension(format!("v{from_format}.bak"))
}

pub(super) fn open_database(path: &Path, mode: ConcurrencyMode) -> Result<Database, Error> {
    Database::builder().set_concurrency_mode(mode).create(path).map_err(open_error)
}

fn open_error(error: DatabaseError) -> Error {
    match error {
        DatabaseError::DatabaseAlreadyOpen => {
            Error::StoreBusy { operation: "open", table: ENGINE_SUBJECT.to_owned() }
        }
        other => store_failure("open", ENGINE_SUBJECT, &other.to_string()),
    }
}

pub(super) fn refuse_newer_format(path: &Path, target: u32) -> Result<(), Error> {
    if !path.exists() {
        return Ok(());
    }
    match Database::builder().open_read_only(path) {
        Ok(database) => refuse_newer_stored(&database, target),
        Err(DatabaseError::RepairAborted) => Ok(()),
        Err(error) => Err(open_error(error)),
    }
}

fn refuse_newer_stored(database: &impl ReadableDatabase, target: u32) -> Result<(), Error> {
    match stored_format(database)? {
        Some(found) if found > target => {
            Err(Error::Migration { version_found: found, version_expected: target })
        }
        Some(_) | None => Ok(()),
    }
}

pub(super) fn stored_format(database: &impl ReadableDatabase) -> Result<Option<u32>, Error> {
    let transaction = database.begin_read().map_err(store_err("begin_read", ENGINE_SUBJECT))?;
    match transaction.open_table(ENGINE_RECORDS) {
        Ok(table) => {
            Ok(typed_record(&table, &FORMAT_VERSION, &RecordKey::new())?.map(|record| record.value))
        }
        Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
        Err(error) => Err(store_err("open_table", ENGINE_SUBJECT)(error)),
    }
}

pub(super) fn guard_format(database: &Database, target: u32) -> Result<(), Error> {
    match stored_format(database)? {
        Some(found) if found != target => {
            Err(Error::Migration { version_found: found, version_expected: target })
        }
        Some(_) | None => Ok(()),
    }
}

pub(super) fn migrate(
    path: &Path,
    database: Database,
    target: u32,
    steps: &[MigrationStep],
) -> Result<Database, Error> {
    drop(database);
    let exclusive = open_database(path, ConcurrencyMode::ExclusiveWriter)?;
    if let Some(from) = stored_format(&exclusive)?.filter(|stored| *stored < target) {
        fs::copy(path, backup_path(path, from)).map_err(store_err("backup", ENGINE_SUBJECT))?;
        let transaction = begin_immediate(&exclusive)?;
        for version in from..target {
            let index = version
                .checked_sub(1)
                .and_then(|index| usize::try_from(index).ok())
                .ok_or(Error::Migration { version_found: version, version_expected: target })?;
            let step = steps.get(index).ok_or_else(|| {
                store_failure("migrate", ENGINE_SUBJECT, "migration step missing")
            })?;
            step(&transaction)?;
        }
        {
            let mut table = transaction
                .open_table(ENGINE_RECORDS)
                .map_err(store_err("open_table", ENGINE_SUBJECT))?;
            write_format_version(&mut table, target)?;
        }
        transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))?;
    }
    drop(exclusive);
    open_database(path, ConcurrencyMode::MultiWriter)
}
