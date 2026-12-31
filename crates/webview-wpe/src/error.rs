use std::io;

use shared_errors::WebviewHelperFailure;
pub use shared_errors::{Error, Result};

pub fn engine_error(what: &'static str) -> Error {
    Error::WebviewHelper { reason: WebviewHelperFailure::Engine { what } }
}

pub fn protocol_error(what: &'static str) -> Error {
    Error::WebviewHelper { reason: WebviewHelperFailure::Protocol { what } }
}

pub fn system_error<E: Into<io::Error>>(what: &'static str) -> impl Fn(E) -> Error {
    move |source| {
        let kind = source.into().kind();
        Error::WebviewHelper { reason: WebviewHelperFailure::System { what, kind } }
    }
}
