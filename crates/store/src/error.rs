use std::fmt::Display;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::{Error, Result};

pub(crate) fn store_err<E: Display>(
    operation: &'static str,
    table: &str,
) -> impl FnOnce(E) -> Error + use<E> {
    let table = table.to_owned();
    move |error| Error::Store { operation, table, detail: error.to_string() }
}

pub(crate) fn store_failure(operation: &'static str, table: &str, detail: &str) -> Error {
    Error::Store { operation, table: table.to_owned(), detail: detail.to_owned() }
}

pub(crate) fn current_unix_seconds(table: &str) -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(store_err("current_unix_seconds", table))?
        .as_secs();
    i64::try_from(elapsed).map_err(store_err("current_unix_seconds", table))
}
