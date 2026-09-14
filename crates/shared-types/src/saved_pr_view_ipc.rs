use specta::Type;

use crate::pr_query::PrQuery;
use crate::pull_request_ipc::PULL_REQUEST_LIST_LIMIT;

pub const SAVED_PR_VIEW_LIST_LIMIT: u32 = 256;
pub const SAVED_PR_VIEW_MATCH_LIMIT: u32 = PULL_REQUEST_LIST_LIMIT;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum SavedPrViewOrigin {
    Preset,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrViewDto {
    pub id: String,
    pub provider_account_id: String,
    pub name: String,
    pub filter: PrQuery,
    pub sort_order: i32,
    pub updated_at: i64,
    pub origin: SavedPrViewOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrViewRejectionDto {
    pub id: String,
    pub name: String,
    pub origin: SavedPrViewOrigin,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrViewPage {
    pub views: Vec<SavedPrViewDto>,
    pub rejected: Vec<SavedPrViewRejectionDto>,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrViewInput {
    pub id: Option<String>,
    pub name: String,
    pub filter: PrQuery,
    pub sort_order: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrViewMatchPreview {
    pub matched: u32,
    // see NGG-324: more rows match than the shared page bound can return
    pub truncated: bool,
    pub limit: u32,
}
