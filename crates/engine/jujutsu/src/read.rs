use std::error::Error as StdError;
use std::panic::{AssertUnwindSafe, catch_unwind};

use shared_errors::{Error, JujutsuRefusal};

const LIBRARY_STOPPED: &str = "the Jujutsu library stopped at unexpected content";
const CAUSE_SEPARATOR: &str = ": ";

pub(crate) fn refused(refusal: JujutsuRefusal, detail: impl Into<String>) -> Error {
    Error::Jujutsu { refusal, detail: detail.into() }
}

pub(crate) fn unreadable(error: impl StdError) -> Error {
    let mut detail = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        detail.push_str(CAUSE_SEPARATOR);
        detail.push_str(&next.to_string());
        cause = next.source();
    }
    refused(JujutsuRefusal::Unreadable, detail)
}

pub(crate) fn contained<T>(work: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    match catch_unwind(AssertUnwindSafe(|| pollster::block_on(work))) {
        Ok(outcome) => outcome,
        Err(_) => Err(refused(JujutsuRefusal::Unreadable, LIBRARY_STOPPED)),
    }
}
