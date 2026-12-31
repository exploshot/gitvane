use std::io::ErrorKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WebviewHelperFailure {
    #[error("the web page processes cannot be isolated on this system")]
    SandboxUnavailable,
    #[error("the network access of the web page could not be restricted")]
    RestrictionsUnavailable,
    #[error("the web page left the address of the preview")]
    LeftPreview,
    #[error("the web engine failed: {what}")]
    Engine { what: &'static str },
    #[error("the app broke the page view protocol: {what}")]
    Protocol { what: &'static str },
    #[error("{what} failed: {kind}")]
    System { what: &'static str, kind: ErrorKind },
}
