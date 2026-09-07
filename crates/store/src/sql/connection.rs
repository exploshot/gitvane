use std::path::Path;
use std::time::Duration;

use rusqlite::Connection;
use shared_errors::Result;

use crate::sql::error::{sql_err, sql_failure};
use crate::sql::schema::SQL_CONNECTION_SUBJECT;

pub const SQL_BUSY_TIMEOUT_MS: u64 = 5_000;
pub const SQL_WAL_CHECKPOINT_WRITE_INTERVAL: u32 = 64;

const FOREIGN_KEYS_PRAGMA: &str = "foreign_keys";
const SYNCHRONOUS_PRAGMA: &str = "synchronous";
const WAL_AUTOCHECKPOINT_PRAGMA: &str = "wal_autocheckpoint";
const FOREIGN_KEYS_QUERY: &str = "PRAGMA foreign_keys";
const JOURNAL_MODE_QUERY: &str = "PRAGMA journal_mode = WAL";
const CHECKPOINT_QUERY: &str = "PRAGMA wal_checkpoint(TRUNCATE)";
const FOREIGN_KEYS_ENABLED: i64 = 1;
const SYNCHRONOUS_FULL: i64 = 3;
const WAL_AUTOCHECKPOINT_MANUAL: i64 = 0;
const WAL_JOURNAL_MODE: &str = "wal";

const OPEN_OPERATION: &str = "sql_open";
const PRAGMA_OPERATION: &str = "sql_pragma";
const CHECKPOINT_OPERATION: &str = "sql_checkpoint";
const JOURNAL_MODE_REFUSED: &str = "sqlite refused write-ahead logging";
const FOREIGN_KEYS_REFUSED: &str = "sqlite refused foreign key enforcement";

pub(crate) fn open(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path).map_err(sql_err(OPEN_OPERATION, SQL_CONNECTION_SUBJECT))?;
    connection
        .busy_timeout(Duration::from_millis(SQL_BUSY_TIMEOUT_MS))
        .map_err(sql_err(PRAGMA_OPERATION, SQL_CONNECTION_SUBJECT))?;
    connection
        .pragma_update(None, FOREIGN_KEYS_PRAGMA, FOREIGN_KEYS_ENABLED)
        .map_err(sql_err(PRAGMA_OPERATION, SQL_CONNECTION_SUBJECT))?;
    let foreign_keys: i64 = connection
        .query_row(FOREIGN_KEYS_QUERY, [], |row| row.get(0))
        .map_err(sql_err(PRAGMA_OPERATION, SQL_CONNECTION_SUBJECT))?;
    if foreign_keys != FOREIGN_KEYS_ENABLED {
        return Err(sql_failure(
            PRAGMA_OPERATION,
            SQL_CONNECTION_SUBJECT,
            format!("{FOREIGN_KEYS_REFUSED}: {foreign_keys}"),
        ));
    }
    let journal_mode: String = connection
        .query_row(JOURNAL_MODE_QUERY, [], |row| row.get(0))
        .map_err(sql_err(PRAGMA_OPERATION, SQL_CONNECTION_SUBJECT))?;
    if !journal_mode.eq_ignore_ascii_case(WAL_JOURNAL_MODE) {
        return Err(sql_failure(
            PRAGMA_OPERATION,
            SQL_CONNECTION_SUBJECT,
            format!("{JOURNAL_MODE_REFUSED}: {journal_mode}"),
        ));
    }
    connection
        .pragma_update(None, SYNCHRONOUS_PRAGMA, SYNCHRONOUS_FULL)
        .map_err(sql_err(PRAGMA_OPERATION, SQL_CONNECTION_SUBJECT))?;
    connection
        .pragma_update(None, WAL_AUTOCHECKPOINT_PRAGMA, WAL_AUTOCHECKPOINT_MANUAL)
        .map_err(sql_err(PRAGMA_OPERATION, SQL_CONNECTION_SUBJECT))?;
    Ok(connection)
}

pub(crate) fn checkpoint(connection: &Connection) -> Result<()> {
    connection
        .query_row(CHECKPOINT_QUERY, [], |row| row.get::<_, i64>(0))
        .map(|_| ())
        .map_err(sql_err(CHECKPOINT_OPERATION, SQL_CONNECTION_SUBJECT))
}
