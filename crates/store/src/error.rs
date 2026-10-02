use std::fmt::Display;

use shared_errors::Error;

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
