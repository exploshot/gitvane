use std::path::Path;

use shared_errors::Result;

use crate::secure_fs::{create_private_file, restrict_existing_file};
use crate::sql::error::sql_err;
use crate::sql::tables::SQL_DATABASE_SUBJECT;

const BACKUP_OPERATION: &str = "sql_database_backup";
const RESTORE_OPERATION: &str = "sql_database_restore";

type BackupProgress = fn(rusqlite::backup::Progress);

pub(crate) fn backup_to(source_path: &Path, destination_path: &Path) -> Result<()> {
    create_private_file(destination_path)?;
    let source = rusqlite::Connection::open(source_path)
        .map_err(sql_err(BACKUP_OPERATION, SQL_DATABASE_SUBJECT))?;
    source
        .backup(rusqlite::MAIN_DB, destination_path, None::<BackupProgress>)
        .map_err(sql_err(BACKUP_OPERATION, SQL_DATABASE_SUBJECT))?;
    restrict_existing_file(destination_path)
}

pub(crate) fn restore_from(destination_path: &Path, source_path: &Path) -> Result<()> {
    create_private_file(destination_path)?;
    let mut destination = rusqlite::Connection::open(destination_path)
        .map_err(sql_err(RESTORE_OPERATION, SQL_DATABASE_SUBJECT))?;
    destination
        .restore(rusqlite::MAIN_DB, source_path, None::<BackupProgress>)
        .map_err(sql_err(RESTORE_OPERATION, SQL_DATABASE_SUBJECT))?;
    restrict_existing_file(destination_path)
}
