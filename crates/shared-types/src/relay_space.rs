use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpaceRole {
    Admin,
    Writer,
    Recovery,
}

impl SpaceRole {
    pub fn is_admin(self) -> bool {
        matches!(self, Self::Admin | Self::Recovery)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaClaim {
    Normal,
    OwnerReserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationSpan {
    pub peer: u64,
    pub start: i32,
    pub end: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpaceDevice {
    pub device_id: String,
    pub member_id: String,
    pub role: SpaceRole,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpaceStatus {
    pub space_id: String,
    pub epoch: u64,
    pub record: String,
    pub devices: Vec<SpaceDevice>,
    pub removed_members: Vec<SpaceDevice>,
}
