use std::error::Error as StdError;

use diesel::connection::TransactionManager;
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
const BUSY_MESSAGE: &str = "database is locked";
const TABLE_LOCKED_MESSAGE: &str = "database table is locked";
const SCHEMA_LOCKED_MESSAGE: &str = "database schema is locked";
const LOCK_SUBJECT_SEPARATOR: &str = ": ";
const MIGRATION_FAILURE_PREFIX: &str = "Failed to run ";
const MIGRATION_FAILURE_SEPARATOR: &str = " with: ";

pub(crate) fn is_sqlite_lock_message(message: &str) -> bool {
    message == BUSY_MESSAGE
        || lock_message_with_subject(message, TABLE_LOCKED_MESSAGE)
        || lock_message_with_subject(message, SCHEMA_LOCKED_MESSAGE)
}

fn lock_message_with_subject(message: &str, form: &str) -> bool {
    match message.strip_prefix(form) {
        Some("") => true,
        Some(rest) => {
            rest.strip_prefix(LOCK_SUBJECT_SEPARATOR).is_some_and(|subject| !subject.is_empty())
        }
        None => false,
    }
}

pub(crate) fn is_migration_harness_lock_message(message: &str) -> bool {
    message
        .strip_prefix(MIGRATION_FAILURE_PREFIX)
        .and_then(|rest| rest.split_once(MIGRATION_FAILURE_SEPARATOR))
        .is_some_and(|(_, failure)| is_sqlite_lock_message(failure))
}

fn is_busy_backend(error: &diesel::result::Error) -> bool {
    match error {
        diesel::result::Error::DatabaseError(DatabaseErrorKind::Unknown, information) => {
            is_sqlite_lock_message(information.message())
        }
        diesel::result::Error::RollbackErrorOnCommit { rollback_error, commit_error } => {
            is_busy_backend(commit_error) || is_busy_backend(rollback_error)
        }
        _ => false,
    }
}

fn is_busy_connection(error: &diesel::ConnectionError) -> bool {
    match error {
        diesel::ConnectionError::BadConnection(message) => is_sqlite_lock_message(message),
        diesel::ConnectionError::CouldntSetupConfiguration(error) => is_busy_backend(error),
        _ => false,
    }
}

fn is_busy_rusqlite(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(sqlite, _)
            if matches!(
                sqlite.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

fn is_sqlite_busy(error: &(dyn StdError + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(cause) = current {
        let busy = cause.downcast_ref::<diesel::result::Error>().is_some_and(is_busy_backend)
            || cause.downcast_ref::<diesel::ConnectionError>().is_some_and(is_busy_connection)
            || cause.downcast_ref::<rusqlite::Error>().is_some_and(is_busy_rusqlite);
        if busy {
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
    move |error| map_sql_error(operation, subject, &error, is_sqlite_busy(&error))
}

pub(crate) fn sql_boxed_err(
    operation: &'static str,
    subject: &'static str,
) -> impl FnOnce(Box<dyn StdError + Send + Sync>) -> Error {
    move |error| {
        let busy =
            is_sqlite_busy(error.as_ref()) || is_migration_harness_lock_message(&error.to_string());
        map_sql_error(operation, subject, error.as_ref(), busy)
    }
}

fn map_sql_error(
    operation: &'static str,
    subject: &'static str,
    error: &(dyn StdError + 'static),
    busy: bool,
) -> Error {
    if busy {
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
        immediate_transaction::<T, SqlTransactionError, _>(connection, |connection| {
            work(connection).map_err(SqlTransactionError::Domain)
        }),
    )
}

pub(crate) fn immediate_transaction<T, E, F>(
    connection: &mut SqliteConnection,
    work: F,
) -> core::result::Result<T, E>
where
    F: FnOnce(&mut SqliteConnection) -> core::result::Result<T, E>,
    E: From<diesel::result::Error>,
{
    let depth =
        <SqliteConnection as Connection>::TransactionManager::transaction_manager_status_mut(
            connection,
        )
        .transaction_depth()?;
    match depth {
        Some(_) => connection.transaction(work),
        None => connection.immediate_transaction(work),
    }
}
