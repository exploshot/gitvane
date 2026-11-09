use std::{
    fs::{self, File},
    io,
    path::{self, Path, PathBuf},
};

use redb::{ConcurrencyMode, Database, DatabaseError, ReadableDatabase, WriteTransaction};
use shared_errors::Error;

use super::{
    committer::begin_immediate,
    keyspace::RecordKey,
    registry::FORMAT_VERSION,
    table::{ENGINE_RECORDS, ENGINE_SUBJECT, typed_record, write_format_version},
};
use crate::{
    error::{store_err, store_failure},
    sql::network_mount::is_local_filesystem,
};

pub const ENGINE_FORMAT: u32 = 1;

pub type MigrationStep = fn(&WriteTransaction) -> Result<(), Error>;

pub(super) const MIGRATION_STEPS: &[MigrationStep] = &[];

pub fn backup_path(path: &Path, from_format: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".v{from_format}.bak"));
    PathBuf::from(name)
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

pub(super) fn refuse_network_filesystem(path: &Path) -> Result<(), Error> {
    let location = resolved_location(path).map_err(store_err("resolve", ENGINE_SUBJECT))?;
    if is_local_filesystem(&location).map_err(store_err("statfs", ENGINE_SUBJECT))? {
        Ok(())
    } else {
        Err(Error::StoreNetworkFilesystem { path: location.display().to_string() })
    }
}

fn resolved_location(path: &Path) -> io::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(_) => fs::canonicalize(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::canonicalize(containing_directory(path)?)
        }
        Err(error) => Err(error),
    }
}

fn containing_directory(path: &Path) -> io::Result<PathBuf> {
    path::absolute(path)?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

pub(super) fn refuse_newer_format(path: &Path, target: u32) -> Result<(), Error> {
    if !path.try_exists().map_err(store_err("open", ENGINE_SUBJECT))? {
        return Ok(());
    }
    let probe = Database::builder()
        .set_concurrency_mode(ConcurrencyMode::MultiWriter)
        .open_read_only(path)
        .map_err(open_error)?;
    match stored_format(&probe)? {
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
    database.close().map_err(store_err("close", ENGINE_SUBJECT))?;
    let exclusive = open_database(path, ConcurrencyMode::ExclusiveWriter)?;
    if let Some(from) = stored_format(&exclusive)?.filter(|stored| *stored < target) {
        write_backup(path, &backup_path(path, from))?;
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
    exclusive.close().map_err(store_err("close", ENGINE_SUBJECT))?;
    open_database(path, ConcurrencyMode::MultiWriter)
}

fn write_backup(path: &Path, backup: &Path) -> Result<(), Error> {
    fs::copy(path, backup).map_err(store_err("backup", ENGINE_SUBJECT))?;
    let directory = containing_directory(backup).map_err(store_err("backup", ENGINE_SUBJECT))?;
    for written in [backup, directory.as_path()] {
        File::open(written)
            .and_then(|file| file.sync_all())
            .map_err(store_err("backup", ENGINE_SUBJECT))?;
    }
    Ok(())
}
