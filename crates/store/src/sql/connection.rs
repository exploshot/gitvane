use std::path::Path;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_errors::Result;

use crate::sql::error::{sql_err, sql_failure};
use crate::sql::tables::SQL_DATABASE_SUBJECT;

pub const BUSY_TIMEOUT_MILLISECONDS: u32 = 5_000;
pub const WAL_AUTOCHECKPOINT_PAGES: u32 = 1_000;
pub const SQL_READER_POOL_SIZE: usize = 4;

// see NGG-1951
const JOURNAL_MODE_PRAGMA: &str = "PRAGMA journal_mode = WAL;";
// see NGG-1951
const SYNCHRONOUS_PRAGMA: &str = "PRAGMA synchronous = NORMAL;";
// see NGG-1951, NGG-2199
const QUERY_ONLY_PRAGMA: &str = "PRAGMA query_only = ON;";
// see NGG-1951
const FOREIGN_KEYS_PRAGMA: &str = "PRAGMA foreign_keys = ON;";
// see NGG-1951
const BUSY_TIMEOUT_PRAGMA: &str = "PRAGMA busy_timeout";
// see NGG-1951
const WAL_AUTOCHECKPOINT_PRAGMA: &str = "PRAGMA wal_autocheckpoint";
// see NGG-1951
const CHECKPOINT_STATEMENT: &str = "PRAGMA wal_checkpoint(TRUNCATE);";

const ESTABLISH_OPERATION: &str = "sql_connection_establish";
const PRAGMA_OPERATION: &str = "sql_connection_pragmas";
const CHECKPOINT_OPERATION: &str = "sql_connection_checkpoint";
const NON_UTF8_PATH: &str = "database path is not valid utf-8";

fn connect(path: &Path) -> Result<SqliteConnection> {
    let rendered = path.to_str().ok_or_else(|| {
        sql_failure(ESTABLISH_OPERATION, SQL_DATABASE_SUBJECT, NON_UTF8_PATH.to_string())
    })?;
    SqliteConnection::establish(rendered)
        .map_err(sql_err(ESTABLISH_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn establish(path: &Path) -> Result<SqliteConnection> {
    let mut connection = connect(path)?;
    apply_pragmas(&mut connection)?;
    Ok(connection)
}

pub(crate) fn establish_reader(path: &Path) -> Result<SqliteConnection> {
    let mut connection = connect(path)?;
    apply_busy_timeout(&mut connection)?;
    connection
        .batch_execute(QUERY_ONLY_PRAGMA)
        .map_err(sql_err(PRAGMA_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(connection)
}

pub(crate) fn apply_pragmas(connection: &mut SqliteConnection) -> Result<()> {
    apply_busy_timeout(connection)?;
    let batch = format!(
        "{JOURNAL_MODE_PRAGMA}\n\
         {SYNCHRONOUS_PRAGMA}\n\
         {FOREIGN_KEYS_PRAGMA}\n\
         {WAL_AUTOCHECKPOINT_PRAGMA} = {WAL_AUTOCHECKPOINT_PAGES};"
    );
    connection.batch_execute(&batch).map_err(sql_err(PRAGMA_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn apply_busy_timeout(connection: &mut SqliteConnection) -> Result<()> {
    let pragma = format!("{BUSY_TIMEOUT_PRAGMA} = {BUSY_TIMEOUT_MILLISECONDS};");
    connection.batch_execute(&pragma).map_err(sql_err(PRAGMA_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn checkpoint(connection: &mut SqliteConnection) -> Result<()> {
    connection
        .batch_execute(CHECKPOINT_STATEMENT)
        .map_err(sql_err(CHECKPOINT_OPERATION, SQL_DATABASE_SUBJECT))
}
