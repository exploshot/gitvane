use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum OAuthSessionStartFailure {
    #[error("directory")]
    Directory,
    #[error("lock")]
    Lock,
    #[error("socket")]
    Socket,
    #[error("database")]
    Database,
    #[error("transport")]
    Transport,
    #[error("exited before signalling readiness")]
    Exited,
    #[error("initialization")]
    Initialization,
}
