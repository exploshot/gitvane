use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RepositoryUnavailableReason {
    Missing,
    InvalidRepository,
    PermissionDenied,
}

impl RepositoryUnavailableReason {
    pub fn classify(error: &shared_errors::Error) -> Option<Self> {
        match error {
            shared_errors::Error::RepositoryNotFound { .. }
            | shared_errors::Error::RepositoryPathUnavailable { .. } => Some(Self::Missing),
            shared_errors::Error::PreviewSourceUnavailable {
                reason: shared_errors::PreviewSourceUnavailableReason::PermissionDenied,
                ..
            } => Some(Self::PermissionDenied),
            shared_errors::Error::Validation { .. } => Some(Self::InvalidRepository),
            _ => None,
        }
    }
}

impl From<RepositoryUnavailableReason> for crate::WorktreeUnavailableReason {
    fn from(reason: RepositoryUnavailableReason) -> Self {
        match reason {
            RepositoryUnavailableReason::Missing => Self::Missing,
            RepositoryUnavailableReason::InvalidRepository => Self::InvalidRepository,
            RepositoryUnavailableReason::PermissionDenied => Self::PermissionDenied,
        }
    }
}
