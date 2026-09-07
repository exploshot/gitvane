use rusqlite::Connection;
use shared_errors::{Error, Result};

use crate::sql::error::{sql_err, sql_failure};
use crate::sql::schema::{INITIAL_STATEMENTS, SQL_MIGRATION_SUBJECT};

pub const SQL_SCHEMA_VERSION: u32 = 1;

const INITIAL_SQL_SCHEMA_VERSION: u32 = 1;
const EMPTY_SQL_SCHEMA_VERSION: u32 = 0;
const USER_VERSION_QUERY: &str = "PRAGMA user_version";
const USER_VERSION_PRAGMA: &str = "user_version";
const READ_VERSION_OPERATION: &str = "sql_read_schema_version";
const SEQUENCE_OPERATION: &str = "sql_migration_sequence";
const APPLY_OPERATION: &str = "sql_migration_apply";
const COMMIT_OPERATION: &str = "sql_migration_commit";
const NEGATIVE_VERSION: &str = "on-disk schema version is not a supported unsigned value";
const NON_ASCENDING_SEQUENCE: &str = "migration versions must ascend from 1 without repetition";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
    pub version: u32,
    pub statements: &'static [&'static str],
}

pub const MIGRATIONS: &[Migration] =
    &[Migration { version: INITIAL_SQL_SCHEMA_VERSION, statements: INITIAL_STATEMENTS }];

pub(crate) fn apply(connection: &mut Connection, migrations: &[Migration]) -> Result<u32> {
    let target = expected_version(migrations)?;
    let found = read_schema_version(connection)?;
    if found > target {
        return Err(Error::Migration { version_found: found, version_expected: target });
    }
    for migration in migrations.iter().filter(|migration| migration.version > found) {
        apply_one(connection, migration)?;
    }
    Ok(target)
}

fn expected_version(migrations: &[Migration]) -> Result<u32> {
    let mut previous = EMPTY_SQL_SCHEMA_VERSION;
    for migration in migrations {
        if migration.version != previous + 1 {
            return Err(sql_failure(
                SEQUENCE_OPERATION,
                SQL_MIGRATION_SUBJECT,
                format!("{NON_ASCENDING_SEQUENCE}: {previous} then {}", migration.version),
            ));
        }
        previous = migration.version;
    }
    Ok(previous)
}

fn read_schema_version(connection: &Connection) -> Result<u32> {
    let raw: i64 = connection
        .query_row(USER_VERSION_QUERY, [], |row| row.get(0))
        .map_err(sql_err(READ_VERSION_OPERATION, SQL_MIGRATION_SUBJECT))?;
    u32::try_from(raw).map_err(|_| {
        sql_failure(
            READ_VERSION_OPERATION,
            SQL_MIGRATION_SUBJECT,
            format!("{NEGATIVE_VERSION}: {raw}"),
        )
    })
}

fn apply_one(connection: &mut Connection, migration: &Migration) -> Result<()> {
    let transaction =
        connection.transaction().map_err(sql_err(APPLY_OPERATION, SQL_MIGRATION_SUBJECT))?;
    for statement in migration.statements {
        transaction
            .execute_batch(statement)
            .map_err(sql_err(APPLY_OPERATION, SQL_MIGRATION_SUBJECT))?;
    }
    transaction
        .pragma_update(None, USER_VERSION_PRAGMA, i64::from(migration.version))
        .map_err(sql_err(APPLY_OPERATION, SQL_MIGRATION_SUBJECT))?;
    transaction.commit().map_err(sql_err(COMMIT_OPERATION, SQL_MIGRATION_SUBJECT))
}
