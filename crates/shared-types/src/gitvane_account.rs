use serde::{Deserialize, Serialize};

pub const MIN_POLL_INTERVAL_SECONDS: u64 = 5;
pub const SLOW_DOWN_INCREMENT_SECONDS: u64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitVaneConnectionState {
    Unconfigured,
    Disconnected,
    Pending,
    Connected,
    Revoked,
    Denied,
    Expired,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitVaneEnrollment {
    pub attempt_id: String,
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_seconds: u32,
    pub poll_interval_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitVaneEndpointStatus {
    Bound,
    Unbound { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitVaneAccountStatus {
    pub state: GitVaneConnectionState,
    pub device_id: Option<String>,
    pub enrollment: Option<GitVaneEnrollment>,
    pub endpoint: Option<GitVaneEndpointStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitVaneEnrollmentPoll {
    Pending,
    SlowDown,
    Denied,
    Expired,
    Approved { device_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryHint {
    pub kind: crate::provider::ProviderKind,
    pub remote_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayWatchEvent {
    Watching,
    Hint(RepositoryHint),
    Lagged,
}
