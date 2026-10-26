use std::error::Error as StdError;

use diesel::result::DatabaseErrorKind;
use diesel::{Connection, SqliteConnection};
use shared_errors::Error;

pub const REJECTED_VALUE_PREFIX_CHARS: usize = 32;

const REDACTED_CHARACTER: char = '?';
const RECORD_NOT_FOUND: &str = "no row matched the requested key";
const FOREIGN_KEY_VIOLATION: &str = "row references a parent that does not exist";
const UNIQUE_VIOLATION: &str = "row violates a uniqueness constraint";
const CHECK_VIOLATION: &str = "row violates a column check constraint";
const NOT_NULL_VIOLATION: &str = "row leaves a required column null";
const DATABASE_FAILURE: &str = "database operation failed";
const SQLITE_BUSY_CODE: &str = "SQLITE_BUSY";
const SQLITE_LOCKED_CODE: &str = "SQLITE_LOCKED";
const DATABASE_BUSY: &str = "database is locked";
const TABLE_LOCKED: &str = "database table is locked";
const SCHEMA_LOCKED: &str = "database schema is locked";

fn is_sqlite_busy(error: &(dyn StdError + 'static)) -> bool {
    let busy_message = |message: &str| {
        [SQLITE_BUSY_CODE, SQLITE_LOCKED_CODE, DATABASE_BUSY, TABLE_LOCKED, SCHEMA_LOCKED]
            .iter()
            .any(|form| message.contains(form))
    };
    let mut current = Some(error);
    while let Some(cause) = current {
        if let Some(diesel::result::Error::DatabaseError(_, information)) =
            cause.downcast_ref::<diesel::result::Error>()
        {
            if busy_message(information.message()) {
                return true;
            }
        }
        if let Some(rusqlite::Error::SqliteFailure(sqlite, _)) =
            cause.downcast_ref::<rusqlite::Error>()
        {
            if matches!(
                sqlite.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) {
                return true;
            }
        }
        if busy_message(&cause.to_string()) {
            return true;
        }
        current = cause.source();
    }
    false
}

pub(crate) fn sql_err<E: StdError + 'static>(
    operation: &'static str,
    subject: &'static str,
) -> impl FnOnce(E) -> Error + use<E> {
    move |error| map_sql_error(operation, subject, &error)
}

pub(crate) fn sql_boxed_err(
    operation: &'static str,
    subject: &'static str,
) -> impl FnOnce(Box<dyn StdError + Send + Sync>) -> Error {
    move |error| map_sql_error(operation, subject, error.as_ref())
}

fn map_sql_error(
    operation: &'static str,
    subject: &'static str,
    error: &(dyn StdError + 'static),
) -> Error {
    if is_sqlite_busy(error) {
        Error::StoreBusy { operation, table: subject.to_string() }
    } else {
        Error::Store {
            operation,
            table: subject.to_string(),
            detail: bounded_value(&error.to_string()),
        }
    }
}

pub(crate) fn sql_failure(operation: &'static str, subject: &'static str, detail: String) -> Error {
    Error::Store { operation, table: subject.to_string(), detail }
}

pub(crate) fn list_limit_exceeded(
    operation: &'static str,
    subject: &'static str,
    limit: i64,
) -> Error {
    sql_failure(operation, subject, format!("list exceeds {limit} records"))
}

pub(crate) fn bounded_value(value: &str) -> String {
    let prefix: String = value
        .chars()
        .take(REJECTED_VALUE_PREFIX_CHARS)
        .map(|character| {
            if character.is_ascii_graphic() || character == ' ' {
                character
            } else {
                REDACTED_CHARACTER
            }
        })
        .collect();
    format!("{} bytes beginning {prefix}", value.len())
}

pub(crate) fn map_backend_error(
    operation: &'static str,
    subject: &'static str,
    error: diesel::result::Error,
) -> Error {
    if is_sqlite_busy(&error) {
        return Error::StoreBusy { operation, table: subject.to_string() };
    }
    match error {
        diesel::result::Error::NotFound => {
            sql_failure(operation, subject, RECORD_NOT_FOUND.to_string())
        }
        diesel::result::Error::DatabaseError(kind, information) => {
            let reason = match kind {
                DatabaseErrorKind::ForeignKeyViolation => FOREIGN_KEY_VIOLATION,
                DatabaseErrorKind::UniqueViolation => UNIQUE_VIOLATION,
                DatabaseErrorKind::CheckViolation => CHECK_VIOLATION,
                DatabaseErrorKind::NotNullViolation => NOT_NULL_VIOLATION,
                _ => DATABASE_FAILURE,
            };
            sql_failure(
                operation,
                subject,
                format!("{reason}: {}", bounded_value(information.message())),
            )
        }
        other => sql_failure(operation, subject, bounded_value(&other.to_string())),
    }
}

pub(crate) enum SqlTransactionError {
    Domain(Error),
    Backend(diesel::result::Error),
}

impl From<diesel::result::Error> for SqlTransactionError {
    fn from(error: diesel::result::Error) -> Self {
        Self::Backend(error)
    }
}

impl From<Error> for SqlTransactionError {
    fn from(error: Error) -> Self {
        Self::Domain(error)
    }
}

pub(crate) fn unwrap_transaction<T>(
    operation: &'static str,
    subject: &'static str,
    outcome: core::result::Result<T, SqlTransactionError>,
) -> shared_errors::Result<T> {
    match outcome {
        Ok(value) => Ok(value),
        Err(SqlTransactionError::Domain(error)) => Err(error),
        Err(SqlTransactionError::Backend(error)) => {
            Err(map_backend_error(operation, subject, error))
        }
    }
}

pub(crate) fn transaction<T>(
    connection: &mut SqliteConnection,
    operation: &'static str,
    subject: &'static str,
    work: impl FnOnce(&mut SqliteConnection) -> shared_errors::Result<T>,
) -> shared_errors::Result<T> {
    unwrap_transaction(
        operation,
        subject,
        connection.transaction::<T, SqlTransactionError, _>(|connection| {
            work(connection).map_err(SqlTransactionError::Domain)
        }),
    )
}

pub(crate) fn write_transaction<T>(
    connection: &mut SqliteConnection,
    operation: &'static str,
    subject: &'static str,
    work: impl FnOnce(&mut SqliteConnection) -> shared_errors::Result<T>,
) -> shared_errors::Result<T> {
    unwrap_transaction(
        operation,
        subject,
        connection.immediate_transaction::<T, SqlTransactionError, _>(|connection| {
            work(connection).map_err(SqlTransactionError::Domain)
        }),
    )
}
