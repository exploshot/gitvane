use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepositoryAgentChoice {
    NotAllowed,
    OnThisComputer,
    InMicroVm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredRepositoryAgentChoice {
    pub choice: RepositoryAgentChoice,
    pub directory_identity: String,
    pub set_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredForkRunConfirmation {
    pub directory_identity: String,
    pub confirmed_at_ms: i64,
}
