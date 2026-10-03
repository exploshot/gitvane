use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RepositoryUnavailableReason {
    Missing,
    InvalidRepository,
    PermissionDenied,
}
