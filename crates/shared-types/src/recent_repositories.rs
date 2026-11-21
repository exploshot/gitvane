use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RecentRepositoryProfile {
    Release,
    Development,
    #[serde(rename = "e2e")]
    E2e,
}

impl RecentRepositoryProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Development => "development",
            Self::E2e => "e2e",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecentRepositoryEntry {
    pub path: String,
    pub opened_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub availability: Option<RecentRepositoryAvailability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub remote: Option<RecentRemoteRepository>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecentRemoteRepository {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub port: Option<u16>,
    pub remote_path: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub live_endpoint: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RecentRepositoryAvailability {
    Available,
    Missing,
    InvalidRepository,
    PermissionDenied,
    IdentityChanged,
    RemoteSessionExpired,
    RemoteHostUnreachable,
}
