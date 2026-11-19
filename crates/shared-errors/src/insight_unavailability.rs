use crate::{Error, TransportCause};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsightUnavailability {
    Repository,
    RemoteSession,
}

impl InsightUnavailability {
    pub fn from_error(error: &Error) -> Option<Self> {
        let error = error.root_cause();
        match error {
            Error::Transport { cause: TransportCause::RepositoryNotFound, .. } => {
                Some(Self::Repository)
            }
            _ if error.is_repository_unavailable() => Some(Self::Repository),
            Error::RemotePeerClosed | Error::RemoteSessionUnavailable => Some(Self::RemoteSession),
            Error::RemoteCall { code, .. } => Self::from_remote_code(code),
            Error::Dispatch { source, .. } => Self::from_error(source),
            _ => None,
        }
    }

    pub fn from_remote_code(code: &str) -> Option<Self> {
        match code {
            "repository_not_found"
            | "repository_path_unavailable"
            | "transport_repository_not_found" => Some(Self::Repository),
            "remote_peer_closed" | "remote_session_unavailable" => Some(Self::RemoteSession),
            _ => None,
        }
    }
}
