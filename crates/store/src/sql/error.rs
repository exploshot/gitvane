use std::fmt::Display;

use shared_errors::Error;

pub(crate) fn sql_err<E: Display>(
    operation: &'static str,
    subject: &'static str,
) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: subject.to_string(),
        detail: error.to_string(),
    }
}

pub(crate) fn sql_failure(operation: &'static str, subject: &'static str, detail: String) -> Error {
    Error::Store { operation, table: subject.to_string(), detail }
}
