use std::error::Error as StdError;

use shared_errors::Error;

pub const REJECTED_VALUE_PREFIX_CHARS: usize = 32;

const REDACTED_CHARACTER: char = '?';

pub(crate) fn sql_err<E: StdError + 'static>(
    operation: &'static str,
    subject: &'static str,
) -> impl FnOnce(E) -> Error + use<E> {
    move |error| Error::Store {
        operation,
        table: subject.to_string(),
        detail: bounded_value(&error.to_string()),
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
